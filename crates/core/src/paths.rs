//! Where config, cache and state live (ADR 0010).
//!
//! Linux and macOS follow XDG, as gh, atuin and helix do. Windows uses the
//! known folders. `GIC_CONFIG_DIR`, `GIC_CACHE_DIR` and `GIC_STATE_DIR`
//! override each one. The environment is passed in so tests stay pure.

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gic_proto::{AccountId, Host};

use crate::name::COMMAND as APP;
use crate::{Error, Result};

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
        // our own overrides so a stray `GIC_CACHE_DIR=.` cannot scatter files.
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
                config: pick("GIC_CONFIG_DIR", abs("APPDATA"), &[APP])?,
                cache: pick("GIC_CACHE_DIR", local.clone(), &[APP, "cache"])?,
                state: pick("GIC_STATE_DIR", local, &[APP, "state"])?,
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
                    "GIC_CONFIG_DIR",
                    xdg("XDG_CONFIG_HOME", &[".config"]),
                    &[APP],
                )?,
                cache: pick("GIC_CACHE_DIR", xdg("XDG_CACHE_HOME", &[".cache"]), &[APP])?,
                state: pick(
                    "GIC_STATE_DIR",
                    xdg("XDG_STATE_HOME", &[".local", "state"]),
                    &[APP],
                )?,
            })
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.toml")
    }

    /// An error when another user owns the cache or the state folder
    /// (#1022): that user can replace each folder in it, also one that gic
    /// made. Call it before the first write. A config can be a file that
    /// someone else keeps: only a write to its folder checks it.
    pub fn check_owner(&self) -> Result<()> {
        #[cfg(unix)]
        self.check_owner_as(me())?;
        Ok(())
    }

    #[cfg(unix)]
    fn check_owner_as(&self, me: u32) -> Result<()> {
        for dir in [&self.cache, &self.state] {
            if std::fs::metadata(dir).is_ok_and(|m| foreign(&m, me)) {
                return Err(not_mine(dir));
            }
        }
        Ok(())
    }
}

/// Create `dir` and its parents. New directories are private (0700) on Unix,
/// because the cache and logs hold private repo data (ADR 0010). One that
/// another user owns is refused: that user can replace what gic keeps
/// there (#1022). `gic doctor` warns about more ([`folder_problem`]).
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
        .map_err(|e| Error::io(format!("cannot create {}", dir.display()), e))?;
    #[cfg(unix)]
    if std::fs::metadata(dir).is_ok_and(|m| foreign(&m, me())) {
        return Err(not_mine(dir));
    }
    Ok(())
}

#[cfg(unix)]
fn not_mine(dir: &Path) -> Error {
    Error::io(
        format!("cannot use {}", dir.display()),
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "another user owns this folder; GIC_CACHE_DIR, GIC_STATE_DIR and GIC_CONFIG_DIR name \
             other folders",
        ),
    )
}

#[cfg(unix)]
fn me() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// Whether a user that `me` does not trust owns the folder. root is
/// trusted: it reads and writes every folder anyway. And root itself
/// takes every folder: in a container it often works in a mounted one of
/// the user outside.
#[cfg(unix)]
fn foreign(meta: &std::fs::Metadata, me: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    me != 0 && meta.uid() != me && meta.uid() != 0
}

/// Whether another user can write to the folder. Many Linux systems give
/// each user a group of their own, with the user's number, and make new
/// folders group-writable (umask 002): nobody else is in that group.
#[cfg(unix)]
fn open_to_others(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let own_group = meta.gid() == meta.uid();
    meta.mode() & 0o002 != 0 || (meta.mode() & 0o020 != 0 && !own_group)
}

/// Why `dir`, one of gic's own folders, is not safe, or `None`. It is
/// also `None` for a folder that does not exist. Unix only.
pub fn folder_problem(dir: &Path) -> Option<&'static str> {
    #[cfg(unix)]
    {
        let meta = std::fs::metadata(dir).ok()?;
        if foreign(&meta, me()) {
            return Some("another user owns it");
        }
        open_to_others(&meta).then_some("other users can write to it")
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

/// The name of `account`'s file in a state directory, without an
/// extension: `<host>-<user_db_id>`, such as `ghe.corp_8443-7`. Every
/// state file uses it, so a name means the same account everywhere.
/// The host goes through [`host_name`]: a port's `:` becomes `_`, as it
/// has since each file came (on NTFS, `a:b` names a stream, not a file).
pub fn account_name(account: &AccountId) -> String {
    format!("{}-{}", host_name(&account.host), account.user_db_id)
}

/// `host` as one safe path component (also the cache's directory): an
/// ASCII letter, digit, `.`, `-` or `_` stays; every other character
/// (`:`, `/`, `\`, a Windows reserved character) becomes `_`, and a
/// leading `.` does too. A Windows reserved device name (`con`, `nul`,
/// also as `con.corp`) is not mapped yet. So a host can never name a parent directory, a hidden file
/// or a path with more than one part. `Host::parse` already refuses all
/// of these but `:`; this is the second wall.
pub fn host_name(host: &Host) -> String {
    safe_component(host.domain())
}

fn safe_component(text: &str) -> String {
    let mut out: String = text
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '_',
        })
        .collect();
    if out.is_empty() {
        out.push('_');
    } else if out.starts_with('.') {
        out.replace_range(..1, "_");
    }
    out
}

/// How long a writer waits for another gic to free a state file's lock.
/// A holder only reads and writes one small file, so a longer wait means
/// something is wrong: the writer then fails with a clear error and the
/// session goes on.
pub const LOCK_WAIT: Duration = Duration::from_secs(2);

/// Run `edit` while this process holds the write lock of `target`: an
/// advisory lock on the file `<target>.lock` (0600), never on `target`
/// itself, so a reader never waits. Two gic processes that read, change
/// and write one file take turns, and neither loses the other's change.
/// The lock is tried again every few milliseconds for [`LOCK_WAIT`].
/// The system frees it when the process ends, also after a crash.
/// A file system with no locks (FUSE, NFS without lockd) runs `edit`
/// without one, logged once: two windows there can lose a change, as
/// before locks came.
/// Blocks on disk I/O and on the other process: call it from a worker.
pub fn locked<T>(target: &Path, edit: impl FnOnce() -> Result<T>) -> Result<T> {
    // The unit tests run dozens of writers at once beside the whole
    // suite, where one flush to the disk can take 100 ms or more. They
    // test that no change is lost, not the disk's speed.
    let wait = if cfg!(test) {
        LOCK_WAIT * 15
    } else {
        LOCK_WAIT
    };
    locked_within(target, wait, edit)
}

fn locked_within<T>(target: &Path, wait: Duration, edit: impl FnOnce() -> Result<T>) -> Result<T> {
    let mut lock = target.as_os_str().to_owned();
    lock.push(".lock");
    let lock = PathBuf::from(lock);
    if let Some(dir) = lock.parent().filter(|d| !d.as_os_str().is_empty()) {
        ensure_private_dir(dir)?;
    }
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts
        .open(&lock)
        .map_err(|e| Error::io(format!("cannot lock {}", target.display()), e))?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if start.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(TryLockError::WouldBlock) => {
                return Err(Error::io(
                    format!("another gic window holds {}", target.display()),
                    io::Error::new(io::ErrorKind::TimedOut, "try again"),
                ));
            }
            Err(TryLockError::Error(e)) => {
                go_unlocked(e)
                    .map_err(|e| Error::io(format!("cannot lock {}", target.display()), e))?;
                break;
            }
        }
    }
    // Closing the file frees the lock, also when `edit` panics.
    let done = edit();
    #[cfg(test)]
    EDITED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(target.to_owned());
    done
}

/// The files whose edit ran, failed edits too: a test that waits for a save
/// that fails has nothing else to see.
#[cfg(test)]
pub(crate) static EDITED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// A lock that failed with `e`: `Ok` when the file system has no locks
/// (`Unsupported`: `ENOSYS`, `ENOTSUP`; or `ENOLCK`: NFS without lockd),
/// so the edit runs without one (logged once per run); else the error.
fn go_unlocked(e: io::Error) -> io::Result<()> {
    static TOLD: AtomicBool = AtomicBool::new(false);
    // `ENOLCK`, which std has no kind for.
    let no_locks = if cfg!(any(target_os = "linux", target_os = "android")) {
        Some(37)
    } else if cfg!(any(target_vendor = "apple", target_os = "freebsd")) {
        Some(77)
    } else {
        None
    };
    if e.kind() != io::ErrorKind::Unsupported
        && (no_locks.is_none() || e.raw_os_error() != no_locks)
    {
        return Err(e);
    }
    if !TOLD.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            "this file system has no file locks ({e}): two gic windows can lose each \
             other's changes to a state file"
        );
    }
    Ok(())
}

/// A state file's contents, read again under its lock ([`locked`]) to
/// change them. No file gives `T::default()`. A file that does not parse
/// is kept beside it as `<file>.bad-<ms>` (logged), and the change
/// starts from `T::default()`: each view already read it as that, and no
/// byte is lost. A file that cannot be read (`EIO`, too many open
/// files) is an error, and nothing may be written over it: it may hold
/// every other entry. `what` names the file in the log.
pub fn read_to_change<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
    what: &str,
) -> Result<T> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(Error::io(format!("cannot read {}", path.display()), e)),
    };
    let e = match serde_json::from_str(&text) {
        Ok(stored) => return Ok(stored),
        Err(e) => e,
    };
    let mut aside = path.as_os_str().to_owned();
    aside.push(format!(".bad-{}", crate::time::now_ms()));
    let aside = PathBuf::from(aside);
    std::fs::rename(path, &aside)
        .map_err(|e| Error::io(format!("cannot move {} aside", path.display()), e))?;
    // Not `{e}`: it can quote a stored text, such as a repo's name.
    tracing::warn!(
        "cannot read the {what} {} (line {} column {}): kept as {}",
        path.display(),
        e.line(),
        e.column(),
        aside.display()
    );
    Ok(T::default())
}

/// Replace `target` with `text`, so a reader or a crash never sees half a
/// file. The text goes to a new temporary file beside it (0600 on Unix,
/// a name of its own per process and write, so two writers never share
/// one), is flushed to the disk, and is renamed over `target`; then the
/// directory is flushed, so the rename survives a crash too. A failed
/// write removes its temporary file. Two writers that read the file
/// first must also hold [`locked`].
pub fn write_private(target: &Path, text: &str) -> Result<()> {
    let fail = |e| Error::io(format!("cannot write {}", target.display()), e);
    let (tmp, mut file) = new_temp(target).map_err(fail)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        // Windows cannot rename a file that is still open.
        .and_then(|()| {
            drop(file);
            std::fs::rename(&tmp, target)
        });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(fail(e));
    }
    // The text is saved: a rename that may not survive a crash is no
    // reason to report it lost.
    if let Err(e) = sync_dir(target) {
        tracing::warn!("cannot flush the folder of {}: {e}", target.display());
    }
    Ok(())
}

/// A new file `<target>.<pid>.<random>.tmp`, created only if no file has
/// that name.
fn new_temp(target: &Path) -> io::Result<(PathBuf, File)> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut taken = None;
    for _ in 0..4 {
        // `RandomState` keys are random per process; the count makes
        // each write's key its own.
        let random = RandomState::new().hash_one(WRITES.fetch_add(1, Ordering::Relaxed));
        let mut name = target.as_os_str().to_owned();
        name.push(format!(".{}.{random:016x}.tmp", std::process::id()));
        let tmp = PathBuf::from(name);
        match opts.open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => taken = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(taken.unwrap_or_else(|| io::ErrorKind::AlreadyExists.into()))
}

/// Flush the directory of `target`, so a rename in it is on the disk.
/// A file system that cannot flush a directory is not an error.
#[cfg(unix)]
fn sync_dir(target: &Path) -> io::Result<()> {
    let dir = match target.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    match File::open(dir).and_then(|d| d.sync_all()) {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
            ) =>
        {
            Ok(())
        }
        other => other,
    }
}

/// Windows has no handle to flush a directory with; NTFS logs the rename.
#[cfg(not(unix))]
fn sync_dir(_target: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Run `change(writer, round)` from `writers` threads at once, as
    /// that many gic windows would: the two-writer tests of each file.
    pub(crate) fn writers_at_once(
        writers: usize,
        rounds: usize,
        change: impl Fn(usize, usize) + Sync,
    ) {
        let change = &change;
        std::thread::scope(|s| {
            for w in 0..writers {
                s.spawn(move || (0..rounds).for_each(|r| change(w, r)));
            }
        });
    }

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
        assert_eq!(d.config, abs(&["home", "u", ".config", "gic"]));
        assert_eq!(d.cache, abs(&["home", "u", ".cache", "gic"]));
        assert_eq!(d.state, abs(&["home", "u", ".local", "state", "gic"]));
    }

    #[test]
    fn xdg_vars_and_overrides_win_in_order() {
        let d = Dirs::resolve(
            env(&[
                ("HOME", &var(&["home", "u"])),
                ("XDG_CACHE_HOME", &var(&["x", "cache"])),
                ("GIC_STATE_DIR", &var(&["o", "state"])),
            ]),
            false,
        )
        .unwrap();
        assert_eq!(d.cache, abs(&["x", "cache", "gic"]));
        assert_eq!(d.state, abs(&["o", "state"]));
        assert_eq!(d.config, abs(&["home", "u", ".config", "gic"]));
    }

    #[test]
    fn relative_paths_are_ignored() {
        let d = Dirs::resolve(
            env(&[
                ("HOME", &var(&["home", "u"])),
                ("XDG_CONFIG_HOME", "rel"),
                ("GIC_CACHE_DIR", "."),
            ]),
            false,
        )
        .unwrap();
        assert_eq!(d.config, abs(&["home", "u", ".config", "gic"]));
        assert_eq!(d.cache, abs(&["home", "u", ".cache", "gic"]));
    }

    #[test]
    fn no_home_is_a_clear_error() {
        let err = Dirs::resolve(env(&[]), false).unwrap_err();
        assert!(err.to_string().contains("GIC_CONFIG_DIR"), "{err}");
    }

    #[test]
    fn windows_uses_known_folders() {
        let d = Dirs::resolve(
            env(&[
                ("APPDATA", r"C:\Users\u\AppData\Roaming"),
                ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
                ("GIC_STATE_DIR", r"C:\o\state"),
                ("GIC_CACHE_DIR", "."),
            ]),
            true,
        );
        // Windows paths are not absolute on Unix hosts; only check on Windows.
        if cfg!(windows) {
            let d = d.unwrap();
            assert_eq!(d.config, PathBuf::from(r"C:\Users\u\AppData\Roaming\gic"));
            assert_eq!(
                d.cache,
                PathBuf::from(r"C:\Users\u\AppData\Local\gic\cache")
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
                PathBuf::from(r"C:\Users\u\AppData\Local\gic\state")
            );
        }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gic-paths-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Writers at once each use a temporary file of their own: every
    /// write succeeds, the file is one writer's whole text, and no
    /// temporary file stays. With one shared `<file>.tmp`, a rename
    /// found its file gone or published another writer's half.
    #[test]
    fn writers_at_once_never_share_a_temp_file() {
        let d = temp("writers");
        let target = d.join("state.json");
        let texts: Vec<String> = (0..12u8)
            .map(|i| char::from(b'a' + i).to_string().repeat(256 * 1024))
            .collect();
        std::thread::scope(|s| {
            for text in &texts {
                let target = &target;
                s.spawn(move || {
                    for _ in 0..5 {
                        write_private(target, text).unwrap();
                    }
                });
            }
        });
        let stored = std::fs::read_to_string(&target).unwrap();
        assert!(texts.contains(&stored), "a whole text, never a mix");
        assert_eq!(names(&d), ["state.json"], "no temporary file stays");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A write that fails removes its temporary file.
    #[test]
    fn a_failed_write_leaves_no_temp_file() {
        let d = temp("failed");
        // A file cannot be renamed over a directory.
        std::fs::create_dir(d.join("state.json")).unwrap();
        assert!(write_private(&d.join("state.json"), "x").is_err());
        assert_eq!(names(&d), ["state.json"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A lock another gic holds makes a writer wait; one it keeps too
    /// long is a clear error, and the data file was never locked.
    #[test]
    fn a_held_lock_waits_then_fails_clearly() {
        let d = temp("lock");
        let target = d.join("state.json");
        write_private(&target, "before").unwrap();
        locked(&target, || Ok(())).unwrap();
        let other = File::options()
            .write(true)
            .open(d.join("state.json.lock"))
            .unwrap();
        other.lock().unwrap();
        let err = locked_within(&target, Duration::from_millis(50), || -> Result<()> {
            panic!("ran without the lock")
        })
        .unwrap_err();
        assert!(
            err.to_string()
                .starts_with(&format!("another gic window holds {}", target.display())),
            "{err}"
        );
        assert!(
            err.remediation()
                .is_some_and(|r| r.starts_with("Another gic window is saving")),
            "{:?}",
            err.remediation()
        );
        // Readers never wait: the data file itself is not locked.
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "before");
        let freed = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            drop(other);
        });
        locked(&target, || write_private(&target, "after")).unwrap();
        freed.join().unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "after");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A file system with no locks (FUSE, NFS without lockd) runs the
    /// edit without one; any other lock error stops it.
    #[test]
    fn a_file_system_without_locks_goes_unlocked() {
        assert!(go_unlocked(io::ErrorKind::Unsupported.into()).is_ok());
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        {
            let enolck = if cfg!(target_os = "linux") { 37 } else { 77 };
            let e = io::Error::from_raw_os_error(enolck);
            assert!(e.to_string().contains("lock"), "{e}: ENOLCK");
            assert!(go_unlocked(e).is_ok());
        }
        for kind in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::Other,
            io::ErrorKind::InvalidInput,
        ] {
            assert_eq!(go_unlocked(kind.into()).unwrap_err().kind(), kind);
        }
    }

    /// A change reads the file again under its lock. A file that does not
    /// parse is kept aside, byte for byte, and the change starts empty; a
    /// file that cannot be read is an error and stays as it is.
    #[test]
    fn a_change_never_writes_over_a_file_it_could_not_read() {
        type Map = std::collections::BTreeMap<String, String>;
        let d = temp("change");
        let path = d.join("snoozes.json");
        assert_eq!(read_to_change::<Map>(&path, "test").unwrap(), Map::new());
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(read_to_change::<Map>(&path, "test").unwrap(), Map::new());
        let kept: Vec<String> = names(&d);
        assert!(
            matches!(&kept[..], [one] if one.starts_with("snoozes.json.bad-")),
            "{kept:?}"
        );
        assert_eq!(
            std::fs::read_to_string(d.join(&kept[0])).unwrap(),
            "{not json"
        );
        // A path that cannot be read as a file: an error, and it stays.
        std::fs::create_dir(&path).unwrap();
        assert!(read_to_change::<Map>(&path, "test").is_err());
        assert!(path.is_dir());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// One name per account for every state file, safe on Windows: a
    /// port's `:` is `_`, as each file has written it since it came, so
    /// files saved before are still read.
    #[test]
    fn state_file_names_are_safe_and_keep_their_names() {
        let account = AccountId {
            host: Host::parse("GHE.example:8443").unwrap(),
            user_db_id: 12,
        };
        assert_eq!(account_name(&account), "ghe.example_8443-12");
        let d = Path::new("state");
        for (file, want) in [
            (
                crate::seen::file(d, &account),
                "seen/ghe.example_8443-12.json",
            ),
            (
                crate::prefs::file(d, &account),
                "prefs/ghe.example_8443-12.json",
            ),
            (
                crate::next::snooze::file(d, &account),
                "snoozes/ghe.example_8443-12.json",
            ),
            (
                crate::history::file(d, &account),
                "history/ghe.example_8443-12",
            ),
            (
                crate::events::looked::file(d, &account),
                "looked/ghe.example_8443-12",
            ),
            (
                crate::events::looked::landed_file(d, &account),
                "looked-landed/ghe.example_8443-12",
            ),
            (
                crate::cache::Cache::file_path(d, &account),
                "ghe.example_8443/12/cache.db",
            ),
        ] {
            assert_eq!(file, d.join(want), "{want}");
        }
    }

    /// No host puts a separator, a parent directory or a Windows stream
    /// into a state path: `Host::parse` refuses it, and the name maps
    /// what gets past to one plain component.
    #[test]
    fn a_host_cannot_leave_the_state_dir() {
        for bad in ["..", "../etc", "a/b", r"a\b", ".hidden", "a b", "c:/x"] {
            assert!(Host::parse(bad).is_err(), "{bad}");
        }
        for bad in [
            "..",
            ".",
            "../../etc",
            "a/b",
            r"a\b",
            "c:",
            "",
            "a\0b",
            "x?*|<>\"",
        ] {
            let name = safe_component(bad);
            let parts: Vec<_> = Path::new(&name).components().collect();
            assert!(
                matches!(parts[..], [std::path::Component::Normal(_)]),
                "{bad:?} -> {name:?}"
            );
            assert!(
                !name.starts_with('.')
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')),
                "{bad:?} -> {name:?}"
            );
            let root = Path::new("state").join("seen");
            assert_eq!(root.join(&name).parent(), Some(root.as_path()));
        }
    }

    #[cfg(unix)]
    #[test]
    fn new_directories_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("gic-paths-{}", std::process::id()));
        let dir = base.join("a/b");
        ensure_private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(mode, 0o700);
    }

    /// #1022: a user who can write to gic's folder can replace its files.
    #[cfg(unix)]
    #[test]
    fn a_folder_of_another_user_is_refused_and_an_open_one_is_named() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = std::env::temp_dir().join(format!("gic-paths-open-{}", std::process::id()));
        assert_eq!(folder_problem(&dir), None, "no folder, no problem");
        ensure_private_dir(&dir).unwrap();
        assert_eq!(folder_problem(&dir), None);
        let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
        // Others can read: the files in it are 0600.
        mode(0o755);
        assert_eq!(folder_problem(&dir), None);
        mode(0o757);
        assert_eq!(folder_problem(&dir), Some("other users can write to it"));
        mode(0o775);
        let meta = std::fs::metadata(&dir).unwrap();
        let shared = meta.gid() != meta.uid();
        // The check at the start finds the root folder, and takes one that
        // is not there yet.
        let dirs = |cache: &Path, state: &Path| Dirs {
            config: dir.clone(),
            cache: cache.into(),
            state: state.into(),
        };
        let none = dir.join("none");
        let other = meta.uid() + 1;
        for d in [dirs(&dir, &none), dirs(&none, &dir)] {
            assert!(d.check_owner().is_ok());
            assert_eq!(d.check_owner_as(other).is_err(), meta.uid() != 0);
        }
        assert!(dirs(&none, &none).check_owner_as(other).is_ok());
        assert_eq!(
            folder_problem(&dir).is_some(),
            shared,
            "a group of one is safe"
        );
        std::fs::remove_dir_all(&dir).unwrap();
        // A test cannot give a folder away: it asks as another user.
        let owner = meta.uid();
        assert!(!foreign(&meta, owner));
        assert!(!foreign(&meta, 0), "root takes a mounted folder");
        assert_eq!(foreign(&meta, owner + 1), owner != 0);
    }
}
