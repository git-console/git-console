//! The changes the user chose to follow, and the PRs of theirs they muted
//! (NEX-438, ADR 0036, `docs/specs/follow.md`, section 2). These are the
//! user's choices: one file per account in the state directory, merged per
//! key under a lock, as snoozes are. A cache rebuild cannot lose them.
//! The user's own PRs are followed by themselves: they are no entry here,
//! unless muted.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ngt_proto::{AccountId, IssueId, PrId};
use serde::{Deserialize, Serialize};

use crate::standing::Follow;
use crate::{Result, paths};

/// By key: a `PrId` or an `IssueId` as text, the entries this build can
/// read.
pub type Choices = BTreeMap<String, Choice>;

/// The version of the file this build writes. A file of a newer one is
/// read, entry by entry, and never written.
pub const VERSION: u64 = 1;

/// The file as stored: each entry and each field as written, so that what
/// a newer build wrote (another `how`, a field more, a key ngt cannot
/// read) stays word for word when this one changes another entry.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default = "first")]
    version: u64,
    #[serde(default)]
    follows: BTreeMap<String, serde_json::Value>,
    #[serde(flatten)]
    rest: serde_json::Map<String, serde_json::Value>,
}

fn first() -> u64 {
    VERSION
}

impl Stored {
    /// The entries this build can read; the others are left out.
    fn choices(&self) -> Choices {
        (self.follows.iter())
            .filter_map(|(k, v)| Some((k.clone(), Choice::deserialize(v).ok()?)))
            .collect()
    }
}

/// One choice, and when it was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub how: How,
    /// When it was chosen, on ngt's clock. A fact is news only after the
    /// follow began (ADR 0036).
    pub at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// Follow a change that is not followed by itself.
    Follow,
    /// Do not follow one of mine.
    Mute,
}

/// A followed change, by its stable ID.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Pr(PrId),
    Issue(IssueId),
}

impl Ord for Key {
    /// PRs first, then by host, repo and number: the same on every read.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let parts = |k: &Self| match k {
            Self::Pr(id) => (0, id.host.domain().to_owned(), id.repo_db_id, id.number),
            Self::Issue(id) => (1, id.host.domain().to_owned(), id.repo_db_id, id.number),
        };
        parts(self).cmp(&parts(other))
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Key {
    /// `None`: a key ngt cannot read.
    pub fn parse(text: &str) -> Option<Self> {
        if let Ok(id) = text.parse() {
            return Some(Self::Pr(id));
        }
        text.parse().ok().map(Self::Issue)
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pr(id) => id.fmt(f),
            Self::Issue(id) => id.fmt(f),
        }
    }
}

/// The follow file of `account` under `state_dir`.
pub fn file(state_dir: &Path, account: &AccountId) -> PathBuf {
    state_dir
        .join("follows")
        .join(format!("{}.json", paths::account_name(account)))
}

/// The choices this build can read. A missing file is none. A file that
/// cannot be read is an error, never "none": the caller says why, and
/// follows my PRs alone. An entry this build cannot read is left out.
pub fn load(path: &Path) -> Result<Choices> {
    let fail = |e| crate::Error::io("cannot read the follow file", e);
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<Stored>(&text)
            .map(|s| s.choices())
            .map_err(|e| fail(std::io::Error::new(std::io::ErrorKind::InvalidData, e))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Choices::new()),
        Err(e) => Err(fail(e)),
    }
}

/// `load`, on the blocking pool (NEX-440: `ngt status`). A read that did
/// not end is an error too, never "none chosen".
pub async fn read(path: PathBuf) -> Result<Choices> {
    tokio::task::spawn_blocking(move || load(&path))
        .await
        .map_err(|e| crate::Error::stopped("reading the follow file", &e))?
}

/// Save the file. Blocks on disk I/O: call it from a worker.
fn save(path: &Path, stored: &Stored) -> Result<()> {
    if let Some(dir) = path.parent() {
        paths::ensure_private_dir(dir)?;
    }
    let text = serde_json::to_string_pretty(stored).expect("the follow file serializes");
    paths::write_private(path, &text)
}

/// Set or drop one choice: read, change, save, under the file's lock. A
/// choice another ngt made in between is kept. A file that does not parse
/// is kept beside it, and one that cannot be read is not written over
/// (`paths::read_to_change`). Blocks on disk I/O.
pub fn choose(path: &Path, key: &Key, choice: Option<Choice>) -> Result<()> {
    paths::locked(path, || {
        let mut stored: Stored = paths::read_to_change(path, "follows")?;
        if stored.version > VERSION {
            let newer = std::io::Error::other(format!(
                "a newer ngt wrote it (version {}); update ngt to change it",
                stored.version
            ));
            return Err(crate::Error::io("cannot change the follow file", newer));
        }
        stored.version = VERSION;
        match choice {
            Some(c) => {
                let value = serde_json::to_value(c).expect("a choice serializes");
                stored.follows.insert(key.to_string(), value)
            }
            None => stored.follows.remove(&key.to_string()),
        };
        save(path, &stored)
    })
}

/// `*` on one change (NEX-438), decided against the file under its lock,
/// so a press never acts on an old read: mine (followed by itself) is
/// muted, and a mute is dropped; another's is followed, and a follow is
/// dropped. Returns the choice it leaves (`None`: none). A file that
/// cannot be read, an entry for `key` this build cannot read, or a file of
/// a newer version is refused, and the file stays as it is: a toggle must
/// not lose every other choice. Blocks on disk I/O.
pub fn toggle(path: &Path, key: &Key, mine: bool, at_ms: i64) -> Result<Option<How>> {
    let refuse =
        |why: String| crate::Error::io("cannot change the follow file", std::io::Error::other(why));
    paths::locked(path, || {
        let mut stored: Stored = match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| refuse(format!("it cannot be read ({e}); it stays as it is")))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Stored::default(),
            Err(e) => return Err(crate::Error::io("cannot read the follow file", e)),
        };
        if stored.version > VERSION {
            return Err(refuse(format!(
                "a newer ngt wrote it (version {}); update ngt to change it",
                stored.version
            )));
        }
        let name = key.to_string();
        let now = match stored.follows.get(&name) {
            Some(v) => Some(
                Choice::deserialize(v)
                    .map_err(|_| refuse("a newer ngt wrote this entry".to_owned()))?
                    .how,
            ),
            None => None,
        };
        let next = after_toggle(mine, now);
        stored.version = VERSION;
        match next {
            Some(how) => {
                let value =
                    serde_json::to_value(Choice { how, at_ms }).expect("a choice serializes");
                stored.follows.insert(name, value)
            }
            None => stored.follows.remove(&name),
        };
        save(path, &stored)?;
        Ok(next)
    })
}

/// The choice `*` leaves, from the one it finds: mine is muted, and a mute
/// is dropped; another's is followed, and a follow is dropped.
pub fn after_toggle(mine: bool, now: Option<How>) -> Option<How> {
    match (mine, now) {
        (true, Some(How::Mute)) | (false, Some(How::Follow)) => None,
        (true, _) => Some(How::Mute),
        (false, _) => Some(How::Follow),
    }
}

/// What is followed and how: each PR of `mine` by itself unless muted,
/// and each change chosen. A mute of a PR that is not mine is no choice
/// (it would hide nothing). Keys ngt cannot read are left out. In key
/// order, so two reads of the same facts give the same rows.
pub fn set(mine: &[PrId], choices: &Choices) -> Vec<(Key, Follow, Option<i64>)> {
    let mut out: BTreeMap<Key, (Follow, Option<i64>)> = mine
        .iter()
        .map(|id| (Key::Pr(id.clone()), (Follow::Auto, None)))
        .collect();
    for (text, choice) in choices {
        let Some(key) = Key::parse(text) else {
            continue;
        };
        let at = Some(choice.at_ms);
        match (choice.how, out.get_mut(&key)) {
            (How::Mute, Some(row)) => *row = (Follow::Muted, at),
            (How::Mute, None) => {}
            // Mine is followed by itself; a follow adds nothing to it.
            (How::Follow, Some(_)) => {}
            (How::Follow, None) => {
                out.insert(key, (Follow::Chosen, at));
            }
        }
    }
    out.into_iter().map(|(k, (f, at))| (k, f, at)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_proto::Host;

    fn pr(n: u64) -> PrId {
        PrId {
            host: Host::github_com(),
            repo_db_id: 1,
            number: n,
        }
    }

    fn issue(n: u64) -> IssueId {
        IssueId {
            host: Host::github_com(),
            repo_db_id: 1,
            number: n,
        }
    }

    fn choice(how: How, at_ms: i64) -> Choice {
        Choice { how, at_ms }
    }

    /// Mine by itself, a mute of mine, a chosen PR and issue; a mute of
    /// another's PR, a follow of mine and a key ngt cannot read change
    /// nothing.
    #[test]
    fn mine_is_followed_by_itself_and_the_file_adds_or_mutes() {
        let mut c = Choices::new();
        c.insert(pr(2).to_string(), choice(How::Mute, 20));
        c.insert(pr(3).to_string(), choice(How::Follow, 30));
        c.insert(issue(4).to_string(), choice(How::Follow, 40));
        c.insert(pr(5).to_string(), choice(How::Mute, 50));
        c.insert(pr(1).to_string(), choice(How::Follow, 10));
        c.insert("pr:zz:not-an-id".into(), choice(How::Follow, 60));
        let got = set(&[pr(1), pr(2)], &c);
        assert_eq!(
            got,
            vec![
                (Key::Pr(pr(1)), Follow::Auto, None),
                (Key::Pr(pr(2)), Follow::Muted, Some(20)),
                (Key::Pr(pr(3)), Follow::Chosen, Some(30)),
                (Key::Issue(issue(4)), Follow::Chosen, Some(40)),
            ]
        );
    }

    /// A choice round-trips through the file, 0600; another process's
    /// choice in between is kept; a missing file is none; a file that
    /// does not parse is an error to read, and a change keeps it aside.
    #[test]
    fn the_file_keeps_each_choice_and_never_writes_over_a_bad_one() {
        let dir = std::env::temp_dir().join(format!(
            "ngt-follows-{}-{}",
            std::process::id(),
            crate::time::now_ms()
        ));
        let account = AccountId {
            host: Host::github_com(),
            user_db_id: 7,
        };
        let path = file(&dir, &account);
        assert!(path.ends_with("follows/github.com-7.json"), "{path:?}");
        assert_eq!(load(&path).unwrap(), Choices::new(), "missing is none");
        choose(&path, &Key::Pr(pr(3)), Some(choice(How::Follow, 30))).unwrap();
        // Another ngt, in between.
        choose(&path, &Key::Issue(issue(4)), Some(choice(How::Follow, 40))).unwrap();
        let both = load(&path).unwrap();
        assert_eq!(both.len(), 2);
        assert_eq!(both[&pr(3).to_string()], choice(How::Follow, 30));
        choose(&path, &Key::Pr(pr(3)), None).unwrap();
        assert_eq!(load(&path).unwrap().len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(&path, "{ not json").unwrap();
        assert!(load(&path).is_err(), "a bad file is no empty one");
        choose(&path, &Key::Pr(pr(9)), Some(choice(How::Follow, 90))).unwrap();
        assert_eq!(load(&path).unwrap().len(), 1);
        let aside = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".bad-"))
            .count();
        assert_eq!(aside, 1, "the bad file is kept beside it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a newer build wrote stays word for word: an entry this build
    /// cannot read, a field more, a field of the file. A file of a newer
    /// version is read and never written.
    #[test]
    fn a_newer_builds_entries_stay_and_its_file_is_not_written() {
        let dir = std::env::temp_dir().join(format!(
            "ngt-follows-newer-{}-{}",
            std::process::id(),
            crate::time::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("follows.json");
        let (a, b) = (pr(1).to_string(), pr(2).to_string());
        let text = format!(
            r#"{{"version":1,"later":true,"follows":{{"{a}":{{"how":"follow","at_ms":1,"note":"x"}},"{b}":{{"how":"snooze","at_ms":2}}}}}}"#
        );
        std::fs::write(&path, &text).unwrap();
        assert_eq!(
            load(&path).unwrap().into_iter().collect::<Vec<_>>(),
            vec![(a.clone(), choice(How::Follow, 1))],
            "the entry it cannot read is left out"
        );
        choose(&path, &Key::Pr(pr(3)), Some(choice(How::Mute, 3))).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["later"], serde_json::json!(true));
        assert_eq!(v["follows"][&a]["note"], serde_json::json!("x"));
        assert_eq!(v["follows"][&b]["how"], serde_json::json!("snooze"));
        assert_eq!(
            v["follows"][pr(3).to_string()]["how"],
            serde_json::json!("mute")
        );
        // A newer version: read, never written.
        let newer = format!(r#"{{"version":2,"follows":{{"{a}":{{"how":"follow","at_ms":1}}}}}}"#);
        std::fs::write(&path, &newer).unwrap();
        assert_eq!(load(&path).unwrap().len(), 1);
        assert!(choose(&path, &Key::Pr(pr(4)), Some(choice(How::Follow, 4))).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `*` decides against the file: mine mutes and unmutes, another's
    /// follows and unfollows, whatever an old read said; a file that
    /// cannot be read, or of a newer version, is refused and stays as it
    /// is (review of #857, 2 to 4).
    #[test]
    fn a_toggle_decides_against_the_file_and_refuses_what_it_cannot_read() {
        let dir = std::env::temp_dir().join(format!(
            "ngt-follows-toggle-{}-{}",
            std::process::id(),
            crate::time::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("follows.json");
        let (mine, theirs) = (Key::Pr(pr(1)), Key::Pr(pr(2)));
        assert_eq!(toggle(&path, &mine, true, 1).unwrap(), Some(How::Mute));
        assert_eq!(toggle(&path, &mine, true, 2).unwrap(), None);
        assert_eq!(toggle(&path, &theirs, false, 3).unwrap(), Some(How::Follow));
        assert_eq!(toggle(&path, &theirs, false, 4).unwrap(), None);
        assert_eq!(toggle(&path, &mine, true, 5).unwrap(), Some(How::Mute));
        assert_eq!(load(&path).unwrap().len(), 1);
        // A file that cannot be read stays: no `.bad-` copy, no fresh file.
        std::fs::write(&path, "{ not json").unwrap();
        assert!(toggle(&path, &theirs, false, 6).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
        let aside = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".bad-"))
            .count();
        assert_eq!(aside, 0, "nothing moved aside");
        let newer = r#"{"version":2,"follows":{}}"#;
        std::fs::write(&path, newer).unwrap();
        assert!(toggle(&path, &theirs, false, 7).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each key reads back as what it was.
    #[test]
    fn a_key_reads_back() {
        for key in [Key::Pr(pr(3)), Key::Issue(issue(4))] {
            assert_eq!(Key::parse(&key.to_string()), Some(key));
        }
        assert_eq!(Key::parse("x"), None);
    }
}
