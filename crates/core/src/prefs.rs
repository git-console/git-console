//! How the user set up the views, one file per account (NEX-159): today
//! only whether the PR list hides drafts.
//!
//! It lives in the state directory, next to the command-bar history: the
//! cache can be rebuilt from the host, these choices cannot. The file is
//! keyed by the account's stable ID, never its login, and is private
//! (0600). Unknown keys are ignored and missing keys take their default,
//! so an older or newer ngt reads the file it finds.

use std::path::{Path, PathBuf};

use ngt_proto::AccountId;
use serde::{Deserialize, Serialize};

use crate::{Result, paths};

/// One account's view choices. The default is how ngt starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// The PR list hides drafts (Ctrl-D). Default: drafts show.
    pub hide_drafts: bool,
}

/// The file of `account` under `state_dir` (`Dirs::state`).
pub fn file(state_dir: &Path, account: &AccountId) -> PathBuf {
    // `:` (a port) is not valid in Windows file names.
    let host = account.host.domain().replace(':', "_");
    state_dir
        .join("prefs")
        .join(format!("{host}-{}.json", account.user_db_id))
}

/// The saved choices. A missing file gives the defaults; a file that
/// cannot be read or parsed is logged and gives the defaults too: a view
/// choice must never stop the TUI. Blocks on disk I/O.
pub fn load(path: &Path) -> Prefs {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("cannot read the view choices {}: {e}", path.display());
            Prefs::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Prefs::default(),
        Err(e) => {
            tracing::warn!("cannot read the view choices {}: {e}", path.display());
            Prefs::default()
        }
    }
}

/// Save the choices. Blocks on disk I/O: call it from a worker, and await
/// one save before the next.
pub fn save(path: &Path, prefs: Prefs) -> Result<()> {
    if let Some(dir) = path.parent() {
        paths::ensure_private_dir(dir)?;
    }
    let text = serde_json::to_string(&prefs).expect("a bool serializes");
    paths::write_private(path, &format!("{text}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_proto::Host;

    #[test]
    fn choices_survive_a_restart_and_bad_files_give_defaults() {
        let d = std::env::temp_dir().join(format!("ngt-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let account = AccountId {
            host: Host::parse("ghe.corp:8443").unwrap(),
            user_db_id: 7,
        };
        let path = file(&d, &account);
        assert!(path.ends_with("prefs/ghe.corp_8443-7.json"), "{path:?}");
        assert_eq!(load(&path), Prefs::default(), "no file yet");
        save(&path, Prefs { hide_drafts: true }).unwrap();
        assert_eq!(load(&path), Prefs { hide_drafts: true });
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // A newer ngt's keys are ignored; a broken file is not an error.
        std::fs::write(&path, r#"{"hide_drafts":true,"sort":"size"}"#).unwrap();
        assert_eq!(load(&path), Prefs { hide_drafts: true });
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(load(&path), Prefs::default());
        let other = AccountId {
            host: Host::github_com(),
            user_db_id: 7,
        };
        assert_ne!(file(&d, &other), path, "one file per account");
        let _ = std::fs::remove_dir_all(&d);
    }
}
