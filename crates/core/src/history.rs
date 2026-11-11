//! Command-bar history, one file per account (NEX-42).
//!
//! It lives in the state directory, not the cache: the cache can be deleted
//! and rebuilt from the host, the history cannot. The file is keyed by the
//! account's stable ID, never its login. One line per entry, oldest first;
//! a line used again moves to the end, so no line appears twice.
//!
//! Lines are what the user typed into the bar: commands, repo names and PR
//! numbers. The file is private (0600), like the cache.

use std::path::{Path, PathBuf};

use ngt_proto::AccountId;

use crate::{Result, paths};

/// Lines kept per account.
pub const MAX_LINES: usize = 500;

/// The history file of `account` under `state_dir` (`Dirs::state`).
pub fn file(state_dir: &Path, account: &AccountId) -> PathBuf {
    state_dir.join("history").join(paths::account_name(account))
}

/// The history, newest first. A missing file is an empty history; a file
/// that cannot be read is logged and treated as empty, since history is a
/// convenience and must never stop the TUI.
pub fn load(path: &Path) -> Vec<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => text
            .lines()
            .rev()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            tracing::warn!("cannot read the command history {}: {e}", path.display());
            Vec::new()
        }
    }
}

/// Add `line` as the newest entry: drop an earlier copy, keep the newest
/// `MAX_LINES`. Under the file's lock (`paths::locked`), so a line
/// another ngt added in between is kept. Blocks on disk I/O: call it
/// from a worker.
pub fn add(path: &Path, line: &str) -> Result<()> {
    // One line per entry: a newline would split it into two.
    let line: String = line
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = line.trim();
    if line.is_empty() {
        return Ok(());
    }
    paths::locked(path, || {
        let mut lines = load(path);
        lines.retain(|l| l != line);
        lines.insert(0, line.to_owned());
        lines.truncate(MAX_LINES);
        let mut text = lines.into_iter().rev().collect::<Vec<_>>().join("\n");
        text.push('\n');
        paths::write_private(path, &text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_proto::Host;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ngt-history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn newest_first_without_duplicates_and_capped() {
        let d = dir("cap");
        let account = AccountId {
            host: Host::github_com(),
            user_db_id: 42,
        };
        let path = file(&d, &account);
        assert!(load(&path).is_empty());
        for line in ["sync", "pr list", "sync", " pr\nshow o/r#1 "] {
            add(&path, line).unwrap();
        }
        assert_eq!(load(&path), ["pr show o/r#1", "sync", "pr list"]);
        // A full file in one write: each `add` flushes to the disk, and
        // 500 of them took 3 to 4 s (NEX-360). The five adds after it
        // each go over the cap.
        let full: String = (1..=MAX_LINES)
            .map(|n| format!("pr show o/r#{n}\n"))
            .collect();
        std::fs::write(&path, full).unwrap();
        for n in MAX_LINES..MAX_LINES + 5 {
            add(&path, &format!("pr show o/r#{}", n + 1)).unwrap();
        }
        let lines = load(&path);
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines[0], format!("pr show o/r#{}", MAX_LINES + 5));
        assert_eq!(lines[MAX_LINES - 1], "pr show o/r#6", "the oldest go");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn accounts_have_their_own_file() {
        let d = Path::new("/s");
        let a = |host: &str, id| AccountId {
            host: Host::parse(host).unwrap(),
            user_db_id: id,
        };
        assert_ne!(file(d, &a("github.com", 1)), file(d, &a("github.com", 2)));
        assert_eq!(
            file(d, &a("ghe.corp:8443", 7)),
            Path::new("/s/history/ghe.corp_8443-7")
        );
    }
}
