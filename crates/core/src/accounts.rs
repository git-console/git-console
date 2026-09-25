//! The account the last session used (ADR 0010), so the next start can paint
//! its cache before any network call. The file holds no secret.
//!
//! Format: four lines, `host`, `user_db_id`, `login`, `scopes`. A missing or
//! unreadable file means "no last account"; it is never an error.

use std::path::{Path, PathBuf};

use ngt_proto::{AccountId, Host};

use crate::cache::Owner;
use crate::{Result, paths};

fn file(state_dir: &Path) -> PathBuf {
    state_dir.join("last_account")
}

/// The account of the last session, if the file is present and well formed.
pub fn last(state_dir: &Path) -> Option<Owner> {
    let text = std::fs::read_to_string(file(state_dir)).ok()?;
    let mut lines = text.lines();
    let host = Host::parse(lines.next()?).ok()?;
    let user_db_id = lines.next()?.parse::<u64>().ok().filter(|id| *id > 0)?;
    let login = lines.next()?.to_owned();
    let scopes = lines.next()?.to_owned();
    if login.is_empty() || lines.next().is_some() {
        return None;
    }
    Some(Owner {
        account: AccountId { host, user_db_id },
        login,
        scopes,
    })
}

/// Remember `owner` for the next start. Written to a temporary file first and
/// renamed, so a crash never leaves half a file.
pub fn remember(state_dir: &Path, owner: &Owner) -> Result<()> {
    paths::ensure_private_dir(state_dir)?;
    let text = format!(
        "{}\n{}\n{}\n{}\n",
        owner.account.host, owner.account.user_db_id, owner.login, owner.scopes
    );
    paths::write_private(&file(state_dir), &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ngt-accounts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn owner() -> Owner {
        Owner {
            account: AccountId {
                host: Host::github_com(),
                user_db_id: 583_231,
            },
            login: "octocat".into(),
            scopes: "read:org,repo".into(),
        }
    }

    #[test]
    fn round_trip() {
        let d = dir("roundtrip");
        assert_eq!(last(&d), None);
        remember(&d, &owner()).unwrap();
        assert_eq!(last(&d), Some(owner()));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_damaged_file_means_no_last_account() {
        let d = dir("damaged");
        std::fs::create_dir_all(&d).unwrap();
        for bad in [
            "",
            "github.com\n",
            "github.com\n0\nx\nrepo\n",
            "github.com\nabc\nx\nrepo\n",
            "bad host\n1\nx\nrepo\n",
            "github.com\n1\nx\nrepo\nextra\n",
        ] {
            std::fs::write(file(&d), bad).unwrap();
            assert_eq!(last(&d), None, "{bad:?}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("perm");
        remember(&d, &owner()).unwrap();
        let mode = std::fs::metadata(file(&d)).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(mode, 0o600);
    }
}
