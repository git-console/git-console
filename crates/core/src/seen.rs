//! The hunks of a PR's diff the user has seen (NEX-258, round 2 mockup 5):
//! local state in the state directory, one file per account, never sent
//! to the host. A hunk is known by a hash of its file and its lines, so a
//! hunk that changes is new again, and one that only moves stays seen.
//!
//! Each PR also keeps the head of the diff the user last opened (NEX-261,
//! founder 2026-11-02: "since you looked"): `:next` says when the PR's
//! head moved since, and `i` compares the two heads.
//!
//! And the PR view's last visit (NEX-315): what GitHub had when the user
//! last left the PR view, so the next visit marks what came after.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use gic_proto::AccountId;
use serde::{Deserialize, Serialize};

use crate::{Result, paths};

/// PRs whose seen hunks are kept: the oldest go first.
pub const PRS_KEPT: usize = 200;

/// Seen hunks kept per PR, at most: a diff shows at most this many.
pub const HUNKS_KEPT: usize = 20_000;

/// PRs whose last visit of the PR view is kept (NEX-315), apart from
/// `PRS_KEPT`: opening many PRs never drops a diff's seen hunks. The
/// oldest visits go first; a PR whose visit went opens as a first visit,
/// which marks nothing. About 150 bytes each.
pub const OPENED_KEPT: usize = 500;

/// One PR's seen hunks and when they last grew, and the head of the
/// diff the user last opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub at_ms: i64,
    pub hunks: BTreeSet<u64>,
    /// Absent in files written before NEX-261.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looked: Option<Looked>,
    /// The PR view's last visit (NEX-315). Absent in files written
    /// before; an older gic reads the file and leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<Opened>,
}

impl Entry {
    /// It holds a diff's state: seen hunks or the head looked at.
    fn has_diff(&self) -> bool {
        !self.hunks.is_empty() || self.looked.is_some()
    }
}

/// The head of a PR's diff when the user opened it (NEX-261).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Looked {
    pub head: String,
    pub at_ms: i64,
}

/// The user's last visit of a PR's view (NEX-315). Two clocks: `at_ms`
/// is gic's, for "since you looked 2h ago"; `data_ms` is how new the
/// newest detail the view showed was (`data_of`). GitHub had every
/// comment and review made before it, so what GitHub dates after it is
/// new (`is_new`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    /// When the user last left the PR view.
    pub at_ms: i64,
    /// `data_of` the newest detail on screen then.
    pub data_ms: i64,
    /// The PR's head on screen then; `None`: not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

impl Opened {
    /// Something GitHub dates `at_ms`, written by `by`, is new since the
    /// visit: GitHub dates it after the data the view showed, and the
    /// viewer (`me`) did not write it. A time not known is never new.
    pub fn is_new(&self, at_ms: Option<i64>, by: Option<&str>, me: Option<&str>) -> bool {
        crate::review::is_new(at_ms, by, self.data_ms, me)
    }

    /// The head moved since the visit: both heads known, and not the
    /// same.
    pub fn head_changed(&self, head: Option<&str>) -> bool {
        matches!((self.head.as_deref(), head), (Some(was), Some(now)) if was != now)
    }

    /// Of `commits` (oldest first, after `from`), how many come before
    /// the first one new since the visit: the place after the head seen.
    /// `None` when the head seen is neither `from` nor in the list (a
    /// force push, or a head older than `from`): gic cannot place it, so
    /// no commit is called new.
    pub fn first_new_commit(&self, from: &str, commits: &[&str]) -> Option<usize> {
        let head = self.head.as_deref()?;
        if head == from {
            return Some(0);
        }
        commits.iter().position(|c| *c == head).map(|at| at + 1)
    }
}

/// What is new in a PR's detail since a visit (NEX-315), as the PR view
/// marks it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct News {
    /// Conversation comments, reviews, threads and replies.
    pub count: usize,
    /// The count may be short: the host cut the conversation and its
    /// oldest comment shown is after the visit (by anyone, the viewer
    /// too), or cut the threads, or a thread's comments, so new ones may
    /// be left out.
    pub more: bool,
}

/// What is new in `detail` since `opened` (NEX-315), by `is_new`: each
/// conversation comment, each reviewer's review the view shows
/// (`PrDetailView::reviews_shown`), each thread started and each reply
/// in an older thread (`review::thread_news`). The viewer's own (`me`)
/// do not count.
pub fn news(opened: &Opened, detail: &crate::cache::PrDetailView, me: Option<&str>) -> News {
    let mut out = News::default();
    if let Some(c) = &detail.conversation {
        let new = |c: &crate::cache::ConversationComment| {
            opened.is_new(Some(c.created_at_ms), c.author_login.as_deref(), me)
        };
        out.count += c.comments.iter().filter(|c| new(c)).count();
        // By the date alone: the viewer's own comments can push another's
        // new one out of those shown.
        out.more = c.total > c.comments.len() as u64
            && c.comments
                .first()
                .is_some_and(|c| c.created_at_ms > opened.data_ms);
    }
    out.count += detail
        .reviews_shown()
        .iter()
        .filter(|r| opened.is_new(r.submitted_at_ms, r.author_login.as_deref(), me))
        .count();
    let (threads, replies) = crate::review::activity_since(&detail.threads, opened.data_ms, me);
    out.count += threads + replies;
    out.more |= detail.threads_total > detail.threads.len() as u64
        || detail
            .threads
            .iter()
            .any(|th| th.comments_total > th.comments.len() as u64);
    out
}

/// What a detail shows is GitHub's as of this time (NEX-315): the start
/// of its fetch, or the newest time GitHub gave a comment or review in
/// it, if later. GitHub reads its answer after the request starts (a
/// wait in the lane, more pages of threads), so a comment dated after
/// the start can be in it. A visit that showed the detail saw all that.
pub fn data_of(detail: &crate::cache::PrDetailView) -> i64 {
    let comments = detail
        .conversation
        .iter()
        .flat_map(|c| &c.comments)
        .map(|c| c.created_at_ms);
    // When GitHub sent each review comment (NEX-318), as `is_new` reads.
    let threads = detail
        .threads
        .iter()
        .flat_map(|th| &th.comments)
        .map(crate::cache::CommentRecord::sent_at_ms);
    let opinions = detail.opinions.iter().flat_map(|o| &o.reviews);
    let reviews = detail
        .reviews
        .iter()
        .chain(opinions)
        .filter_map(|r| r.submitted_at_ms);
    comments
        .chain(threads)
        .chain(reviews)
        .fold(detail.fetched_at_ms, i64::max)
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
/// lock (`paths::locked`), so another gic's change in between is kept.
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
    let (stored, looked, opened) = seen
        .remove(pr)
        .map(|e| (e.hunks, e.looked, e.opened))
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
    if kept.is_empty() && looked.is_none() && opened.is_none() {
        return;
    }
    seen.insert(
        pr.to_owned(),
        Entry {
            at_ms: now_ms,
            hunks: kept,
            looked,
            opened,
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

/// The user left PR `pr`'s view at `now_ms` (NEX-315), with the detail
/// GitHub sent from a fetch that started at `data_ms` on screen, at head
/// `head`. A visit that showed older data than the one kept (another
/// window saw newer) keeps the kept data: a visit never moves the mark
/// back. Its diff's state stays.
pub fn open(seen: &mut Seen, pr: &str, now_ms: i64, data_ms: i64, head: Option<&str>) {
    let entry = seen.entry(pr.to_owned()).or_default();
    let at_ms = entry
        .opened
        .as_ref()
        .map_or(now_ms, |o| o.at_ms.max(now_ms));
    entry.opened = Some(match entry.opened.take() {
        Some(kept) if kept.data_ms > data_ms => Opened { at_ms, ..kept },
        _ => Opened {
            at_ms,
            data_ms,
            head: head.map(str::to_owned),
        },
    });
    keep_newest(seen);
}

/// At most `PRS_KEPT` PRs' diff state, the ones seen or opened last, and
/// at most `OPENED_KEPT` PRs' last visit, the latest. A PR with neither
/// goes.
fn keep_newest(seen: &mut Seen) {
    let oldest = |mut keys: Vec<(i64, String)>, keep: usize| {
        keys.sort();
        keys.truncate(keys.len().saturating_sub(keep));
        keys.into_iter().map(|(_, k)| k)
    };
    let diffs = seen
        .iter()
        .filter(|(_, e)| e.has_diff())
        .map(|(k, e)| (e.at_ms, k.clone()))
        .collect();
    for k in oldest(diffs, PRS_KEPT) {
        if let Some(e) = seen.get_mut(&k) {
            e.hunks.clear();
            e.looked = None;
        }
    }
    let visits = seen
        .iter()
        .filter_map(|(k, e)| e.opened.as_ref().map(|o| (o.at_ms, k.clone())))
        .collect();
    for k in oldest(visits, OPENED_KEPT) {
        if let Some(e) = seen.get_mut(&k) {
            e.opened = None;
        }
    }
    seen.retain(|_, e| e.has_diff() || e.opened.is_some());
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
        let d = std::env::temp_dir().join(format!("gic-seen-race-{}", std::process::id()));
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
        let d = std::env::temp_dir().join(format!("gic-seen-halves-{}", std::process::id()));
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

    /// NEX-315: a visit keeps the newest data shown, never moves the mark
    /// back, and leaves the diff's state alone; a put keeps the visit. A
    /// file from before NEX-315 reads with no visit, and one written now
    /// reads back the same.
    #[test]
    fn a_visit_keeps_the_newest_data_and_the_diffs_state() {
        let old: Seen = serde_json::from_str(
            r#"{"pr":{"at_ms":1,"hunks":[5],"looked":{"head":"aaa","at_ms":1}}}"#,
        )
        .unwrap();
        assert_eq!(old["pr"].opened, None, "no visit before NEX-315");
        let mut s = old;
        open(&mut s, "pr", 10, 8, Some("bbb"));
        let want = Opened {
            at_ms: 10,
            data_ms: 8,
            head: Some("bbb".into()),
        };
        assert_eq!(s["pr"].opened, Some(want.clone()));
        assert_eq!(s["pr"].hunks, [5].into(), "the diff's marks stay");
        assert!(s["pr"].looked.is_some());
        // Another window showed older data later: the newer data stays,
        // the time moves.
        open(&mut s, "pr", 12, 4, Some("aaa"));
        assert_eq!(s["pr"].opened, Some(Opened { at_ms: 12, ..want }));
        // A put of no hunks keeps the visit.
        put(&mut s, "pr", "aaa", &[], &[], 13);
        put(&mut s, "other", "h", &[], &[], 13);
        assert!(s["pr"].opened.is_some() && !s.contains_key("other"));
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Seen>(&text).unwrap(), s);
        // A file written now still reads in a gic that knows no visits:
        // serde leaves the field out.
        #[derive(Deserialize)]
        struct OldEntry {
            #[allow(dead_code)]
            hunks: BTreeSet<u64>,
        }
        let _: BTreeMap<String, OldEntry> = serde_json::from_str(&text).unwrap();
    }

    /// NEX-315: visits and a diff's state have their own caps, so opening
    /// many PRs never drops a diff's seen hunks, and many diffs never drop
    /// a visit. The oldest of each go first.
    #[test]
    fn visits_and_seen_hunks_are_kept_apart() {
        let mut s = Seen::new();
        put(&mut s, "diff", "h", &[1], &[1], 1);
        for i in 0..=OPENED_KEPT as i64 {
            open(&mut s, &format!("pr{i}"), 10 + i, 0, None);
        }
        assert_eq!(s["diff"].hunks, [1].into(), "seen hunks stay");
        assert!(!s.contains_key("pr0"), "the oldest visit went");
        assert_eq!(
            s.values().filter(|e| e.opened.is_some()).count(),
            OPENED_KEPT
        );
        let last = format!("pr{OPENED_KEPT}");
        put(&mut s, &last, "h", &[1], &[1], 2);
        for i in 0..PRS_KEPT as i64 {
            put(&mut s, &format!("d{i}"), "h", &[1], &[1], 100 + i);
        }
        assert!(s[&last].hunks.is_empty(), "its old hunks went");
        assert!(s[&last].opened.is_some(), "its visit stays");
        assert!(!s.contains_key("diff"));
        assert_eq!(s.values().filter(|e| e.has_diff()).count(), PRS_KEPT);
    }

    /// NEX-315: what the PR view calls new. GitHub's time after the data
    /// shown, not the viewer's own, and only a time that is known; a head
    /// that moved; commits after the head seen, when it can be placed.
    #[test]
    fn what_is_new_since_a_visit() {
        let v = Opened {
            at_ms: 100,
            data_ms: 50,
            head: Some("c2".into()),
        };
        assert!(v.is_new(Some(51), Some("lena"), Some("me")));
        assert!(
            !v.is_new(Some(50), Some("lena"), Some("me")),
            "in the data shown"
        );
        assert!(
            !v.is_new(Some(51), Some("me"), Some("me")),
            "the viewer's own"
        );
        assert!(
            !v.is_new(None, Some("lena"), Some("me")),
            "a time not known"
        );
        assert!(v.is_new(Some(51), None, Some("me")), "an unknown author");
        assert!(v.head_changed(Some("c3")));
        assert!(!v.head_changed(Some("c2")) && !v.head_changed(None));
        let unknown = Opened {
            head: None,
            ..v.clone()
        };
        assert!(!unknown.head_changed(Some("c3")));
        let commits = ["c1", "c2", "c3", "c4"];
        assert_eq!(v.first_new_commit("c0", &commits), Some(2));
        assert_eq!(
            v.first_new_commit("c2", &commits),
            Some(0),
            "seen at the review"
        );
        assert_eq!(v.first_new_commit("c0", &["x", "y"]), None, "not placed");
        assert_eq!(unknown.first_new_commit("c0", &commits), None);
    }

    /// A detail fetched at `fetched_at_ms` with nothing in it.
    fn detail(fetched_at_ms: i64) -> crate::cache::PrDetailView {
        crate::cache::PrDetailView {
            pending_review: None,
            asks: None,
            base_oid: None,
            fetched_at_ms,
            pr_updated_at_ms: None,
            checks_at_ms: fetched_at_ms,
            head_sha: None,
            ci_state: None,
            checks: Vec::new(),
            check_medians: Vec::new(),
            run_again: Vec::new(),
            checks_total: 0,
            events_known: true,
            merge: None,
            reviews: Vec::new(),
            opinions: None,
            requested_reviewers: Vec::new(),
            requested_total: 0,
            threads: Vec::new(),
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: None,
            stack_layers: None,
            conversation: None,
            life: None,
        }
    }

    /// Review of #468: a detail is GitHub's as of its fetch start, or of
    /// the newest time in it if later: a conversation comment, a thread
    /// comment, a review or an opinion.
    #[test]
    fn a_details_data_time_is_its_newest_item() {
        use crate::cache::{CommentRecord, PrDetailView, ReviewRecord, ThreadRecord};
        let review = |at| ReviewRecord {
            author_login: Some("lena".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: "COMMENTED".into(),
            submitted_at_ms: at,
            body: None,
            commit: None,
        };
        let comment = |at| CommentRecord {
            db_id: 1,
            author_login: Some("sam".into()),
            author_kind: gic_proto::AuthorKind::User,
            body: String::new(),
            created_at_ms: at,
            published_at_ms: None,
            diff_hunk: String::new(),
            author_association: None,
            state: None,
            minimized: None,
            minimized_reason: None,
        };
        let mut d = PrDetailView {
            asks: None,
            reviews: vec![review(Some(90)), review(None)],
            threads: vec![ThreadRecord {
                node_id: "T".into(),
                path: "a.rs".into(),
                line: None,
                original_line: None,
                start_line: None,
                diff_side: None,
                is_resolved: false,
                is_outdated: false,
                comments: vec![comment(80)],
                comments_total: 1,
                viewer_can_resolve: None,
                viewer_can_unresolve: None,
            }],
            threads_total: 1,
            ..detail(100)
        };
        assert_eq!(data_of(&d), 100, "the fetch start");
        d.threads[0].comments.push(comment(130));
        assert_eq!(data_of(&d), 130, "a thread comment");
        // NEX-318: when GitHub sent it, not when it was drafted.
        d.threads[0].comments[1].published_at_ms = Some(135);
        assert_eq!(data_of(&d), 135, "a thread comment, sent later");
        d.reviews.push(review(Some(140)));
        assert_eq!(data_of(&d), 140, "a review");
        d.opinions = Some(crate::cache::Opinionated {
            reviews: vec![review(Some(150))],
            total: 1,
        });
        assert_eq!(data_of(&d), 150, "an opinion");
    }

    /// Third review of #468: after the visit, sam comments, then the
    /// viewer writes 50 comments. GitHub sends the last 50: sam's is cut,
    /// and the oldest shown is the viewer's own. The count may be short:
    /// never "nothing new".
    #[test]
    fn a_cut_conversation_may_hide_news_behind_own_comments() {
        use crate::cache::{Conversation, ConversationComment};
        let said = |who: &str, at| ConversationComment {
            db_id: at as u64,
            author_login: Some(who.into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            body: String::new(),
            created_at_ms: at,
            minimized: false,
            minimized_reason: None,
        };
        let visit = Opened {
            at_ms: 100,
            data_ms: 100,
            head: None,
        };
        let mut d = detail(200);
        d.conversation = Some(Conversation {
            comments: (0..50).map(|i| said("me", 120 + i)).collect(),
            total: 51,
            reviews: None,
        });
        let got = news(&visit, &d, Some("me"));
        assert_eq!(
            got,
            News {
                count: 0,
                more: true
            }
        );
        // The oldest shown is from before the visit: nothing was cut
        // since.
        d.conversation.as_mut().unwrap().comments[0].created_at_ms = 90;
        assert_eq!(news(&visit, &d, Some("me")), News::default());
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
