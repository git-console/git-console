//! The hunks of a PR's diff the user has seen (NEX-258, round 2 mockup 5):
//! local state in the state directory, one file per account, never sent
//! to the host. A hunk is known by a hash of its file and its lines, so a
//! hunk that changes is new again, and one that only moves stays seen.
//!
//! Each PR also keeps the head of the diff the user last opened (NEX-261,
//! founder 2026-11-02: "since you looked"): `:next` says when the PR's
//! head moved since, and `i` compares the two heads.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use ngt_proto::AccountId;
use serde::{Deserialize, Serialize};

use crate::{Result, paths};

/// PRs whose seen hunks are kept: the oldest go first.
pub const PRS_KEPT: usize = 200;

/// Seen hunks kept per PR, at most: a diff shows at most this many.
pub const HUNKS_KEPT: usize = 20_000;

/// One PR's seen hunks and when they last grew, and the head of the
/// diff the user last opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub at_ms: i64,
    pub hunks: BTreeSet<u64>,
    /// Absent in files written before NEX-261.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looked: Option<Looked>,
}

/// The head of a PR's diff when the user opened it (NEX-261).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Looked {
    pub head: String,
    pub at_ms: i64,
}

/// Every PR's seen hunks, by the PR's ID (`PrId`'s text).
pub type Seen = BTreeMap<String, Entry>;

/// The seen file of `account` under `state_dir`.
pub fn file(state_dir: &Path, account: &AccountId) -> PathBuf {
    state_dir
        .join("seen")
        .join(format!("{}.json", paths::account_name(account)))
}

/// The seen hunks. A missing file is none; a file that cannot be read is
/// logged and read as none: every hunk shows as not seen, never the
/// other way round.
pub fn load(path: &Path) -> Seen {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("cannot read the seen hunks {}: {e}", path.display());
            Seen::new()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Seen::new(),
        Err(e) => {
            tracing::warn!("cannot read the seen hunks {}: {e}", path.display());
            Seen::new()
        }
    }
}

/// [`load`] off the async loop, for a caller that may not block.
pub async fn load_async(path: PathBuf) -> Seen {
    tokio::task::spawn_blocking(move || load(&path))
        .await
        .unwrap_or_default()
}

/// Save the seen hunks. Blocks on disk I/O: call it from a worker.
pub fn save(path: &Path, seen: &Seen) -> Result<()> {
    if let Some(dir) = path.parent() {
        paths::ensure_private_dir(dir)?;
    }
    let text = serde_json::to_string(seen).expect("numbers serialize");
    paths::write_private(path, &text)
}

/// Change the stored seen hunks: read, `change`, save, under the file's
/// lock (`paths::locked`), so another ngt's change in between is kept.
/// Each change sets one PR's entry, so two windows that change two PRs
/// both keep theirs; for one PR, [`put`] merges. A file that cannot be
/// read is not written over: a save would lose every PR's marks
/// (`paths::read_to_change`). Blocks on disk I/O: call it from a worker.
pub fn update(path: &Path, change: impl FnOnce(&mut Seen)) -> Result<()> {
    paths::locked(path, || {
        let mut seen = paths::read_to_change(path, "seen hunks")?;
        change(&mut seen);
        save(path, &seen)
    })
}

/// PR `pr`'s diff at `head` shows the hunks `shown`, and the user has
/// seen `hunks` of them, at `now_ms`. They join the stored marks, so two
/// windows on one PR keep each other's. A stored hunk the diff does not
/// show goes (a push replaced it), but only when `head` is the head the
/// user opened last (`looked`), or none is kept: a window still on an
/// older head keeps the newer head's marks. That is the only way a mark
/// goes: the diff has no unmark. Keep at most `HUNKS_KEPT` per PR (this
/// diff's first) and `PRS_KEPT` PRs, the ones seen last. None left
/// removes the PR.
pub fn put(seen: &mut Seen, pr: &str, head: &str, shown: &[u64], hunks: &[u64], now_ms: i64) {
    let (stored, looked) = seen
        .remove(pr)
        .map(|e| (e.hunks, e.looked))
        .unwrap_or_default();
    let newest = looked.as_ref().is_none_or(|l| l.head == head);
    let shown: HashSet<u64> = shown.iter().copied().collect();
    let mut kept: BTreeSet<u64> = hunks.iter().copied().take(HUNKS_KEPT).collect();
    for h in stored {
        if kept.len() >= HUNKS_KEPT {
            break;
        }
        if !newest || shown.contains(&h) {
            kept.insert(h);
        }
    }
    if kept.is_empty() && looked.is_none() {
        return;
    }
    seen.insert(
        pr.to_owned(),
        Entry {
            at_ms: now_ms,
            hunks: kept,
            looked,
        },
    );
    keep_newest(seen);
}

/// The user opened PR `pr`'s diff at `head`, at `now_ms` (NEX-261). Its
/// seen hunks stay.
pub fn look(seen: &mut Seen, pr: &str, head: &str, now_ms: i64) {
    let entry = seen.entry(pr.to_owned()).or_default();
    entry.at_ms = now_ms;
    entry.looked = Some(Looked {
        head: head.to_owned(),
        at_ms: now_ms,
    });
    keep_newest(seen);
}

/// At most `PRS_KEPT` PRs: the ones seen or opened last.
fn keep_newest(seen: &mut Seen) {
    while seen.len() > PRS_KEPT {
        let Some(oldest) = seen
            .iter()
            .min_by_key(|(k, e)| (e.at_ms, (*k).clone()))
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        seen.remove(&oldest);
    }
}

/// A hunk's identity: FNV-1a over its file's path and each line's sign
/// and text, so it is the same in every run and build.
pub fn hunk_hash<'a>(path: &str, lines: impl IntoIterator<Item = (char, &'a str)>) -> u64 {
    const BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = BASIS;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(PRIME);
        }
    };
    eat(path.as_bytes());
    for (sign, text) in lines {
        eat(&[0xff]);
        let mut buf = [0u8; 4];
        eat(sign.encode_utf8(&mut buf).as_bytes());
        eat(text.as_bytes());
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two windows on one account mark hunks of different PRs and open
    /// diffs at once: every window's change stays. Without the lock, the
    /// last writer saved the file it read before the other's change.
    #[test]
    fn windows_at_once_keep_each_others_marks() {
        let d = std::env::temp_dir().join(format!("ngt-seen-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = d.join("seen").join("github.com-1.json");
        crate::paths::tests::writers_at_once(4, 10, |w, r| {
            let pr = format!("pr{w}-{r}");
            update(&path, |s| put(s, &pr, "head", &[r as u64], &[r as u64], 1)).unwrap();
            update(&path, |s| look(s, &pr, "head", 2)).unwrap();
        });
        let seen = load(&path);
        assert_eq!(seen.len(), 40, "{:?}", seen.keys());
        assert!(seen.values().all(|e| e.looked.is_some()));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Two windows on one PR at one head: each saves the marks it made,
    /// and both halves stay. Before, each save replaced the PR's entry
    /// with its window's set, and the last one won.
    #[test]
    fn two_windows_on_one_pr_keep_both_halves() {
        let d = std::env::temp_dir().join(format!("ngt-seen-halves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = d.join("seen").join("github.com-1.json");
        let shown = [1, 2, 3, 4];
        update(&path, |s| look(s, "pr", "h1", 1)).unwrap();
        update(&path, |s| put(s, "pr", "h1", &shown, &[1, 2], 2)).unwrap();
        update(&path, |s| put(s, "pr", "h1", &shown, &[3], 3)).unwrap();
        assert_eq!(load(&path)["pr"].hunks, [1, 2, 3].into());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A push replaced hunk 2: the window at the new head drops it. A
    /// window still on the old head keeps the new head's marks (and adds
    /// its own), and no mark the user made comes back unasked: the diff
    /// has no unmark, so a stored mark only goes with its hunk.
    #[test]
    fn a_push_drops_replaced_hunks_and_an_old_window_keeps_new_marks() {
        let mut s = Seen::new();
        look(&mut s, "pr", "h1", 1);
        put(&mut s, "pr", "h1", &[1, 2], &[1, 2], 2);
        // The push: hunk 2 became hunk 5, opened at the new head.
        look(&mut s, "pr", "h2", 3);
        put(&mut s, "pr", "h2", &[1, 5, 6], &[1, 5], 4);
        assert_eq!(s["pr"].hunks, [1, 5].into(), "2 was replaced");
        // A window still on h1 saves: h2's 5 stays.
        put(&mut s, "pr", "h1", &[1, 2], &[1, 2], 5);
        assert_eq!(s["pr"].hunks, [1, 2, 5].into());
        // The next save at h2 drops 2 again, and keeps 5 without a new
        // mark: a save never takes back a mark of its own head.
        put(&mut s, "pr", "h2", &[1, 5, 6], &[6], 6);
        assert_eq!(s["pr"].hunks, [1, 5, 6].into());
    }

    /// The hash is stable (a value saved by one build is read by the
    /// next), depends on the path and on each line, not on where the
    /// lines sit.
    #[test]
    fn a_hunk_hash_is_stable_and_follows_its_text() {
        let h = hunk_hash("a.rs", [('-', "x"), ('+', "y")]);
        assert_eq!(
            h, 0xf5fe35f1cf244604,
            "a saved hash must mean the same hunk later"
        );
        assert_eq!(h, hunk_hash("a.rs", [('-', "x"), ('+', "y")]));
        assert_ne!(h, hunk_hash("b.rs", [('-', "x"), ('+', "y")]));
        assert_ne!(h, hunk_hash("a.rs", [('-', "x"), ('+', "z")]));
        assert_ne!(h, hunk_hash("a.rs", [('+', "x"), ('+', "y")]));
        // A line break between lines matters: "xy" is not "x", "y".
        assert_ne!(
            hunk_hash("a.rs", [(' ', "xy")]),
            hunk_hash("a.rs", [(' ', "x"), (' ', "y")])
        );
    }

    /// A put keeps at most `PRS_KEPT` PRs, the ones seen last.
    #[test]
    fn the_oldest_prs_go_first() {
        let mut s = Seen::new();
        for i in 0..=PRS_KEPT as i64 {
            put(&mut s, &format!("pr{i}"), "h", &[1], &[1], i);
        }
        assert_eq!(s.len(), PRS_KEPT);
        assert!(!s.contains_key("pr0") && s.contains_key("pr1"));
        // A hunk the diff no longer shows goes with it.
        put(&mut s, "pr1", "h", &[2, 3], &[2, 3], 999);
        assert_eq!(s["pr1"].hunks, [2, 3].into());
        put(&mut s, "pr1", "h", &[4], &[], 1000);
        assert!(!s.contains_key("pr1"));
    }

    /// NEX-261: opening a diff keeps its head with the seen hunks; a put
    /// of no hunks keeps the head, and the newest head wins. A file from
    /// before NEX-261 reads with no head.
    #[test]
    fn a_looked_head_stays_with_the_hunks() {
        let mut s = Seen::new();
        put(&mut s, "pr", "aaa", &[1], &[1], 1);
        look(&mut s, "pr", "aaa", 2);
        assert_eq!(s["pr"].hunks, [1].into());
        put(&mut s, "pr", "aaa", &[2], &[], 3);
        let looked = s["pr"].looked.clone().expect("kept");
        assert_eq!((looked.head.as_str(), looked.at_ms), ("aaa", 2));
        look(&mut s, "pr", "bbb", 4);
        assert_eq!(
            s["pr"].looked.as_ref().map(|l| l.head.as_str()),
            Some("bbb")
        );
        let old: Seen = serde_json::from_str(r#"{"pr":{"at_ms":1,"hunks":[5]}}"#).unwrap();
        assert_eq!(old["pr"].looked, None);
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Seen>(&text).unwrap(), s);
    }
}
