//! Where config, cache and state live (ADR 0010).
//!
//! Linux and macOS follow XDG, as gh, atuin and helix do. Windows uses the
//! known folders. `NGT_CONFIG_DIR`, `NGT_CACHE_DIR` and `NGT_STATE_DIR`
//! override each one. The environment is passed in so tests stay pure.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::{Error, Result};

const APP: &str = "ngt";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirs {
    pub config: PathBuf,
    pub cache: PathBuf,
    pub state: PathBuf,
}

impl Dirs {
    /// Resolve from the real process environment.
    pub fn from_env() -> Result<Self> {
        Self::resolve(|key| std::env::var_os(key), cfg!(windows))
    }

    /// Resolve with an injected environment lookup.
    pub fn resolve(env: impl Fn(&str) -> Option<OsString>, windows: bool) -> Result<Self> {
        // XDG says relative paths must be ignored; we apply the same rule to
        // our own overrides so a stray `NGT_CACHE_DIR=.` cannot scatter files.
        let abs = |key: &str| env(key).map(PathBuf::from).filter(|p| p.is_absolute());

        let pick = |own: &str, base: Option<PathBuf>, tail: &[&str]| -> Result<PathBuf> {
            if let Some(dir) = abs(own) {
                return Ok(dir);
            }
            let mut dir = base.ok_or_else(|| {
                Error::Usage(format!(
                    "cannot find a home directory; set {own} to an absolute path"
                ))
            })?;
            for part in tail {
                dir.push(part);
            }
            Ok(dir)
        };

        if windows {
            let local = abs("LOCALAPPDATA");
            Ok(Self {
                config: pick("NGT_CONFIG_DIR", abs("APPDATA"), &[APP])?,
                cache: pick("NGT_CACHE_DIR", local.clone(), &[APP, "cache"])?,
                state: pick("NGT_STATE_DIR", local, &[APP, "state"])?,
            })
        } else {
            let home = abs("HOME");
            let xdg = |key: &str, fallback: &[&str]| {
                abs(key).or_else(|| {
                    home.clone().map(|mut h| {
                        h.extend(fallback);
                        h
                    })
                })
            };
            Ok(Self {
                config: pick(
                    "NGT_CONFIG_DIR",
                    xdg("XDG_CONFIG_HOME", &[".config"]),
                    &[APP],
                )?,
                cache: pick("NGT_CACHE_DIR", xdg("XDG_CACHE_HOME", &[".cache"]), &[APP])?,
                state: pick(
                    "NGT_STATE_DIR",
                    xdg("XDG_STATE_HOME", &[".local", "state"]),
                    &[APP],
                )?,
            })
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.toml")
    }
}

/// Create `dir` and its parents. New directories are private (0700) on Unix,
/// because the cache and logs hold private repo data (ADR 0010).
pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .map_err(|e| Error::io(format!("cannot create {}", dir.display()), e))
}

/// Replace `target` with `text`: written to `<target>.tmp` (0600 on Unix)
/// and renamed, so a crash never leaves half a file.
pub fn write_private(target: &Path, text: &str) -> Result<()> {
    let mut tmp = target.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write = |f: &mut std::fs::File| std::io::Write::write_all(f, text.as_bytes());
    opts.open(&tmp)
        .and_then(|mut f| write(&mut f))
        .and_then(|()| std::fs::rename(&tmp, target))
        .map_err(|e| Error::io(format!("cannot write {}", target.display()), e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
            .collect();
        move |k| map.get(k).cloned()
    }

    /// An absolute path on this system: `/home/u`, or `C:\home\u` on
    /// Windows, where a path without a drive is not absolute (NEX-165).
    fn abs(parts: &[&str]) -> PathBuf {
        let mut p = PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" });
        p.extend(parts);
        p
    }

    fn var(parts: &[&str]) -> String {
        abs(parts).display().to_string()
    }

    #[test]
    fn unix_defaults_follow_xdg_fallbacks() {
        let home = var(&["home", "u"]);
        let d = Dirs::resolve(env(&[("HOME", &home)]), false).unwrap();
        assert_eq!(d.config, abs(&["home", "u", ".config", "ngt"]));
        assert_eq!(d.cache, abs(&["home", "u", ".cache", "ngt"]));
        assert_eq!(d.state, abs(&["home", "u", ".local", "state", "ngt"]));
    }

    #[test]
    fn xdg_vars_and_overrides_win_in_order() {
        let d = Dirs::resolve(
            env(&[
                ("HOME", &var(&["home", "u"])),
                ("XDG_CACHE_HOME", &var(&["x", "cache"])),
                ("NGT_STATE_DIR", &var(&["o", "state"])),
            ]),
            false,
        )
        .unwrap();
        assert_eq!(d.cache, abs(&["x", "cache", "ngt"]));
        assert_eq!(d.state, abs(&["o", "state"]));
        assert_eq!(d.config, abs(&["home", "u", ".config", "ngt"]));
    }

    #[test]
    fn relative_paths_are_ignored() {
        let d = Dirs::resolve(
            env(&[
                ("HOME", &var(&["home", "u"])),
                ("XDG_CONFIG_HOME", "rel"),
                ("NGT_CACHE_DIR", "."),
            ]),
            false,
        )
        .unwrap();
        assert_eq!(d.config, abs(&["home", "u", ".config", "ngt"]));
        assert_eq!(d.cache, abs(&["home", "u", ".cache", "ngt"]));
    }

    #[test]
    fn no_home_is_a_clear_error() {
        let err = Dirs::resolve(env(&[]), false).unwrap_err();
        assert!(err.to_string().contains("NGT_CONFIG_DIR"), "{err}");
    }

    #[test]
    fn windows_uses_known_folders() {
        let d = Dirs::resolve(
            env(&[
                ("APPDATA", r"C:\Users\u\AppData\Roaming"),
                ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
                ("NGT_STATE_DIR", r"C:\o\state"),
                ("NGT_CACHE_DIR", "."),
            ]),
            true,
        );
        // Windows paths are not absolute on Unix hosts; only check on Windows.
        if cfg!(windows) {
            let d = d.unwrap();
            assert_eq!(d.config, PathBuf::from(r"C:\Users\u\AppData\Roaming\ngt"));
            assert_eq!(
                d.cache,
                PathBuf::from(r"C:\Users\u\AppData\Local\ngt\cache")
            );
            assert_eq!(d.state, PathBuf::from(r"C:\o\state"), "the override wins");
            // Without the override, the state is under the local folder.
            let d = Dirs::resolve(
                env(&[
                    ("APPDATA", r"C:\Users\u\AppData\Roaming"),
                    ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
                ]),
                true,
            )
            .unwrap();
            assert_eq!(
                d.state,
                PathBuf::from(r"C:\Users\u\AppData\Local\ngt\state")
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn new_directories_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("ngt-paths-{}", std::process::id()));
        let dir = base.join("a/b");
        ensure_private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(mode, 0o700);
    }
}
