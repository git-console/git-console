//! `:xray pr` (NEX-33): one PR as a tree of commits, files and review
//! threads, each node with its open threads.
//!
//! Founder decisions (2026-10-23): the PR's commits come from one GraphQL
//! read (about 1 point), stored with their read time. A commit's files
//! are read only when the user unfolds it (REST, up to 10 pages of 300)
//! and kept for good: a commit never changes. Each thread shows under the commit it was
//! written on, the first comment's `originalCommit`, under its file. A
//! thread whose commit is no longer in the PR (a force push) shows under
//! its own node; the tree never guesses another commit for it.
//!
//! What is not known stays apart from "none": a thread stored before ngt
//! asked for its commit, a commit list that was never read, and a commit
//! that is not in a list GitHub cut are all "not known".

use std::collections::BTreeMap;

use crate::cache::ThreadRecord;
use crate::{Error, Result};

pub mod codeowners;
pub mod commit_diff;
pub mod compare;
pub mod compare_diff;
pub mod interdiff;
pub mod line;
pub mod pair;
pub mod path;
pub mod since;
pub mod version_diff;
pub mod versions;

pub use versions::{CommitFacts, Versions};

/// GitHub lists at most 250 commits of a PR.
pub const MAX_COMMITS: u64 = 250;

/// Commits per page of the commit list.
pub const COMMIT_PAGE: u64 = 100;

/// GitHub lists at most 3,000 files of a commit, 300 a page.
pub const MAX_COMMIT_FILES: usize = 3_000;
pub const COMMIT_FILE_PAGES: u32 = 10;

/// One commit of a PR, as GitHub lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub oid: String,
    /// The first line of its message: host text.
    pub headline: String,
    /// The git author's name and, when GitHub links one, their login.
    pub author_name: Option<String>,
    pub author_login: Option<String>,
    pub authored_at_ms: Option<i64>,
    pub committed_at_ms: i64,
    pub additions: u64,
    pub deletions: u64,
    /// `None`: GitHub did not count them (`changedFilesIfAvailable` is
    /// `null`); not known, never 0.
    pub changed_files: Option<u64>,
    /// Its CI and parents (NEX-233); `None`: stored before ngt read them.
    pub facts: Option<CommitFacts>,
}

/// A PR's commits, oldest first, as one read got them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitList {
    /// The PR's head when the list was read.
    pub head_oid: String,
    pub commits: Vec<Commit>,
    /// The commits GitHub counts. More than `commits.len()` when GitHub
    /// cut the list (at `MAX_COMMITS`).
    pub total: u64,
    /// When the read started.
    pub fetched_at_ms: i64,
    /// What the read tells about the PR's versions (NEX-233); `None`:
    /// stored before ngt read them.
    pub versions: Option<versions::Facts>,
}

impl CommitList {
    /// Every commit GitHub counts is in the list.
    pub fn complete(&self) -> bool {
        self.commits.len() as u64 >= self.total
    }

    pub fn position(&self, oid: &str) -> Option<usize> {
        self.commits.iter().position(|c| c.oid == oid)
    }

    /// The PR's base when the list was read (`baseRefOid`); `None`: stored
    /// before ngt read versions (NEX-233).
    pub fn base_oid(&self) -> Option<&str> {
        self.versions.as_ref().map(|v| v.base_oid.as_str())
    }

    /// How the list stands against the PR's `head` as last read and the
    /// `base` its detail saw (NEX-382). GitHub's list follows the base
    /// too: a retarget with no push changes it under the same head
    /// (j178/prek#3014). Of two bases, the one read later is the PR's: a
    /// list read after the detail names the newer base. A base not known
    /// on one side (stored before ngt read it) is judged by the head
    /// alone. `None`: no difference known.
    pub fn against(&self, head: Option<&str>, base: Option<SeenBase<'_>>) -> Option<Differs> {
        if head.is_some_and(|h| h != self.head_oid) {
            return Some(Differs::OlderHead);
        }
        let (seen, read) = (base?, self.base_oid()?);
        if seen.oid == read {
            None
        } else if self.fetched_at_ms > seen.at_ms {
            Some(Differs::NewerBase)
        } else {
            Some(Differs::OlderBase)
        }
    }

    /// The list is for an older head or base than the PR's: read it
    /// again (`against`).
    pub fn older(&self, head: Option<&str>, base: Option<SeenBase<'_>>) -> bool {
        self.against(head, base).is_some_and(Differs::is_older)
    }
}

/// The PR's base commit as a detail read saw it, and the start of that
/// read (NEX-382).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeenBase<'a> {
    pub oid: &'a str,
    pub at_ms: i64,
}

/// How a commit list differs from the PR as last read (NEX-382).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Differs {
    /// Read for an older head.
    OlderHead,
    /// Read for another base before the detail saw the PR's.
    OlderBase,
    /// Read for another base after the detail: the list is the newer
    /// word, and the detail's next read tells.
    NewerBase,
}

impl Differs {
    pub fn is_older(self) -> bool {
        self != Self::NewerBase
    }
}

/// One file a commit changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub status: crate::diff::FileStatus,
    /// `None`: GitHub gave no count (NEX-244). A binary, and a diff too
    /// large to show, come with no patch and 0 added, 0 removed: that is
    /// not "no change". So is a rename or a copy with no patch and 0/0: a
    /// renamed binary that changed reads the same (review of #294).
    pub lines: Option<LineCounts>,
    /// GitHub's patch of the file in this commit (NEX-258, commit steps).
    /// `None`: GitHub sent none (a binary, a diff too large), or the list
    /// was read without patches (`CommitFiles::patches`).
    pub patch: Option<String>,
}

/// Lines added and removed, as the host counted them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineCounts {
    pub additions: u64,
    pub deletions: u64,
}

/// A commit's files, as one read got them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitFiles {
    pub files: Vec<CommitFile>,
    /// Every page was read. `false`: GitHub's cap (`MAX_COMMIT_FILES`)
    /// cut the list; what it leaves out is not known.
    pub complete: bool,
    pub fetched_at_ms: i64,
    /// Each file's patch was kept (NEX-258). `false`: a list stored
    /// before ngt kept them, or read without them; `patch` then says
    /// nothing.
    pub patches: bool,
}

/// Where an agent stopped reading a PR's commits (`xray pr --after`,
/// NEX-228): the last position it read, the commit there, the head the
/// list is for, and when the PR's detail (the threads) was read. Any of
/// them changed means the pages no longer fit together: a push, a list
/// that grew at its start under the same head (a retarget), or threads
/// read again since. The cursor is gone then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    /// From 1: a cursor comes only after a page with commits.
    pub position: usize,
    pub head: String,
    /// The oid at `position`.
    pub last: String,
    /// The detail's read time; `None`: no detail was stored.
    pub detail_at_ms: Option<i64>,
}

impl Cursor {
    pub fn encode(&self) -> String {
        let detail = self
            .detail_at_ms
            .map_or_else(|| "-".to_owned(), |ms| ms.to_string());
        format!("x1.{}.{}.{}.{detail}", self.position, self.head, self.last)
    }

    /// A cursor that is not one `xray pr` gave is a usage error.
    pub fn parse(text: &str) -> Result<Self> {
        let hex = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit());
        let parsed = text.strip_prefix("x1.").and_then(|rest| {
            let mut parts = rest.split('.');
            let position: usize = parts.next()?.parse().ok().filter(|&p| p >= 1)?;
            let head = parts.next().filter(|h| hex(h))?.to_owned();
            let last = parts.next().filter(|l| hex(l))?.to_owned();
            let detail_at_ms = match parts.next()? {
                "-" => None,
                ms => Some(ms.parse().ok()?),
            };
            parts.next().is_none().then_some(Self {
                position,
                head,
                last,
                detail_at_ms,
            })
        });
        parsed.ok_or_else(|| {
            Error::Usage(format!(
                "`{}` is not a cursor `xray pr` gave; pass the `next` of its `end` record",
                crate::text::clean(text)
            ))
        })
    }

    /// The first commit after the cursor, by its place in `list`, with
    /// the detail read at `detail_at_ms`.
    pub fn start_in(&self, list: &CommitList, detail_at_ms: Option<i64>) -> Result<usize> {
        let same_list = self.head == list.head_oid
            && self
                .position
                .checked_sub(1)
                .and_then(|i| list.commits.get(i))
                .is_some_and(|c| c.oid == self.last);
        if !same_list {
            return Err(Error::CursorGone(
                "the PR's commits changed since that page (a push, a force push or a new base)"
                    .into(),
            ));
        }
        if self.detail_at_ms != detail_at_ms {
            return Err(Error::CursorGone(
                "the PR's threads were read again since that page".into(),
            ));
        }
        Ok(self.position)
    }
}

/// What the cache holds for a PR's tree, besides the PR itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stored {
    /// `None`: never read.
    pub commits: Option<CommitList>,
    /// The files read so far, by commit oid.
    pub files: BTreeMap<String, CommitFiles>,
    /// The PR's versions, built from the stored list (NEX-233). `None`:
    /// no list, or one stored before ngt read versions.
    pub versions: Option<Versions>,
    /// What each version changed since the one before it, from their
    /// stored compares, by the two heads (NEX-346). A pair not here is
    /// not compared.
    pub steps: BTreeMap<(String, String), compare::Step>,
    /// The commits that left the PR at a base change (NEX-427), by
    /// GitHub's event ID, as full oids in the order of the list before.
    /// Empty: none left. A base change not here: not known (no whole
    /// list from just before it under the same head).
    pub left: BTreeMap<String, Vec<String>>,
}

/// Why a thread's commit is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Unknown {
    /// The commit list was not read yet.
    NoList,
    /// Stored before ngt asked GitHub for a thread's commit: the next
    /// read of the PR tells.
    NotAsked,
    /// GitHub named no commit for the thread.
    NoCommit,
    /// The commit is not among the commits ngt read, and GitHub cut the
    /// list: it may be one of the others.
    BeyondList,
    /// The commit is not among the commits ngt read, and they were read
    /// for another head than the PR's (or its head is not known): a
    /// commit pushed since is not in them, so the thread may be on it.
    OldList,
}

impl Unknown {
    /// The word the records print.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoList => "commits_not_read",
            Self::NotAsked => "not_read",
            Self::NoCommit => "no_commit",
            Self::BeyondList => "beyond_list",
            Self::OldList => "old_list",
        }
    }

    /// Why, for people.
    pub fn why(self) -> &'static str {
        match self {
            Self::NoList => "the commits are not read yet",
            Self::NotAsked => "stored before ngt read thread commits; the next read tells",
            Self::NoCommit => "GitHub names no commit",
            Self::BeyondList => "GitHub listed only the first 250 commits",
            Self::OldList => "the commits were read for an older head or base",
        }
    }
}

/// What a group of the tree holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A commit of the list, by its place in it.
    Commit(usize),
    /// A commit that threads name and that is no longer in the PR (a
    /// force push). Only when the list is whole.
    Gone(String),
    /// Threads whose commit is not known.
    NotKnown(Unknown),
}

/// A file under a group, with its threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileNode {
    pub path: String,
    /// Its place in the commit's files. `None`: only a thread names the
    /// path; the commit did not change it, or its files are not read.
    pub file: Option<usize>,
    /// The threads on it, by their place in the PR's threads.
    pub threads: Vec<usize>,
    pub open: usize,
}

/// A top node of the tree: a commit, a commit that is gone, or threads
/// whose commit is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub kind: Kind,
    /// For a commit whose files were read: each file, in GitHub's order,
    /// then the paths only threads name. Otherwise the paths of its
    /// threads.
    pub files: Vec<FileNode>,
    pub threads: usize,
    pub open: usize,
}

/// The tree of one PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    /// The commits in the list's order (oldest first), then the commits
    /// that are gone, then the threads whose commit is not known.
    pub groups: Vec<Group>,
    pub threads: usize,
    pub open: usize,
}

/// Read a PR's commits from the host and store them (NEX-33). A failed
/// read stores nothing; a stored newer list stays, and so does a longer
/// one for the same head and base. Returns whether the read was stored.
pub async fn read_commits<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    id: &ngt_proto::PrId,
    node_id: &str,
    clock: crate::session::Clock,
) -> crate::Result<bool> {
    let started = clock();
    let list = provider.pr_commits(node_id, started).await?;
    cache.record_pr_commits(id.clone(), list).await
}

/// Read one commit's files from the host and store them (NEX-33): the
/// commit of PR `id`, in its repo `full_name`.
pub async fn read_files<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    id: &ngt_proto::PrId,
    full_name: &str,
    oid: &str,
    clock: crate::session::Clock,
) -> crate::Result<bool> {
    let started = clock();
    let files = provider.commit_files(full_name, oid, started).await?;
    cache
        .record_commit_files(id.repo_db_id, oid.to_owned(), files)
        .await
}

/// A thread is open while it is not resolved, outdated or not.
pub fn is_open(t: &ThreadRecord) -> bool {
    !t.is_resolved
}

/// Where a thread goes: its commit `oid` as the detail stored it
/// (`None`: not asked; `Some(None)`: GitHub named none). A commit is
/// gone only when the list is whole and for the PR's `head` and `base`:
/// a list read before a push or a retarget (NEX-382) can lack a commit
/// of the PR, which is not gone.
fn kind_of(
    oid: Option<&Option<String>>,
    list: Option<&CommitList>,
    (head, base): (Option<&str>, Option<SeenBase<'_>>),
) -> Kind {
    match oid {
        None => Kind::NotKnown(Unknown::NotAsked),
        Some(None) => Kind::NotKnown(Unknown::NoCommit),
        Some(Some(oid)) => match list {
            None => Kind::NotKnown(Unknown::NoList),
            Some(l) => match l.position(oid) {
                Some(i) => Kind::Commit(i),
                None if head.is_none() || l.older(head, base) => Kind::NotKnown(Unknown::OldList),
                None if l.complete() => Kind::Gone(oid.clone()),
                None => Kind::NotKnown(Unknown::BeyondList),
            },
        },
    }
}

impl Tree {
    /// Build the tree. `commits_of`: each thread's commit by its node ID,
    /// as the detail stored it; `head`: the PR's head as last read
    /// (`None`: not known); `base`: its base commit as the detail last
    /// saw it (NEX-382; `None`: not known). Every thread lands in
    /// exactly one group.
    pub fn build(
        threads: &[ThreadRecord],
        commits_of: &BTreeMap<String, Option<String>>,
        list: Option<&CommitList>,
        files: &BTreeMap<String, CommitFiles>,
        head: Option<&str>,
        base: Option<SeenBase<'_>>,
    ) -> Self {
        // Threads per group, by path, in their stored order.
        let mut by_kind: Vec<(Kind, BTreeMap<String, Vec<usize>>)> = Vec::new();
        if let Some(l) = list {
            for i in 0..l.commits.len() {
                by_kind.push((Kind::Commit(i), BTreeMap::new()));
            }
        }
        let mut gone: Vec<(String, i64)> = Vec::new();
        for (t, th) in threads.iter().enumerate() {
            let kind = kind_of(commits_of.get(&th.node_id), list, (head, base));
            let at = match &kind {
                Kind::Commit(i) => *i,
                _ => match by_kind.iter().position(|(k, _)| *k == kind) {
                    Some(p) => p,
                    None => {
                        if let Kind::Gone(oid) = &kind {
                            let first = th.comments.iter().map(|c| c.created_at_ms).min();
                            gone.push((oid.clone(), first.unwrap_or(i64::MAX)));
                        }
                        by_kind.push((kind, BTreeMap::new()));
                        by_kind.len() - 1
                    }
                },
            };
            by_kind[at].1.entry(th.path.clone()).or_default().push(t);
        }
        // Gone commits by their first comment, then the unknown ones.
        gone.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
        let rank = |k: &Kind| match k {
            Kind::Commit(i) => (0, *i),
            Kind::Gone(oid) => (1, gone.iter().position(|(o, _)| o == oid).unwrap_or(0)),
            Kind::NotKnown(u) => (2, *u as usize),
        };
        by_kind.sort_by_key(|(k, _)| rank(k));
        let open_of = |ids: &[usize]| ids.iter().filter(|&&t| is_open(&threads[t])).count();
        let mut tree = Self {
            groups: Vec::with_capacity(by_kind.len()),
            threads: threads.len(),
            open: threads.iter().filter(|t| is_open(t)).count(),
        };
        for (kind, mut paths) in by_kind {
            let mut nodes = Vec::new();
            let read = match (&kind, list) {
                (Kind::Commit(i), Some(l)) => files.get(&l.commits[*i].oid),
                _ => None,
            };
            if let Some(read) = read {
                for (f, file) in read.files.iter().enumerate() {
                    let ids = paths.remove(&file.path).unwrap_or_default();
                    nodes.push(FileNode {
                        path: file.path.clone(),
                        file: Some(f),
                        open: open_of(&ids),
                        threads: ids,
                    });
                }
            }
            for (path, ids) in paths {
                nodes.push(FileNode {
                    path,
                    file: None,
                    open: open_of(&ids),
                    threads: ids,
                });
            }
            let count = nodes.iter().map(|n| n.threads.len()).sum();
            let open = nodes.iter().map(|n| n.open).sum();
            tree.groups.push(Group {
                kind,
                files: nodes,
                threads: count,
                open,
            });
        }
        tree
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn commit(c: char) -> Commit {
        Commit {
            oid: oid(c),
            headline: format!("commit {c}"),
            author_name: Some("Lena".into()),
            author_login: Some("lena".into()),
            authored_at_ms: Some(1),
            committed_at_ms: 2,
            additions: 3,
            deletions: 4,
            changed_files: Some(1),
            facts: None,
        }
    }

    fn list(cs: &[char], total: u64) -> CommitList {
        CommitList {
            head_oid: oid(*cs.last().unwrap()),
            commits: cs.iter().map(|c| commit(*c)).collect(),
            total,
            fetched_at_ms: 5,
            versions: None,
        }
    }

    fn thread(id: &str, path: &str, resolved: bool, at: i64) -> ThreadRecord {
        ThreadRecord {
            node_id: id.into(),
            path: path.into(),
            line: Some(1),
            original_line: Some(1),
            start_line: None,
            diff_side: Some("RIGHT".into()),
            is_resolved: resolved,
            is_outdated: false,
            comments: vec![crate::cache::CommentRecord {
                db_id: 1,
                author_login: Some("sam".into()),
                author_kind: ngt_proto::AuthorKind::User,
                body: "x".into(),
                created_at_ms: at,
                published_at_ms: None,
                diff_hunk: String::new(),
                author_association: None,
                state: None,
                minimized: None,
                minimized_reason: None,
            }],
            comments_total: 1,
            viewer_can_resolve: None,
            viewer_can_unresolve: None,
        }
    }

    fn file(path: &str) -> CommitFile {
        CommitFile {
            path: path.into(),
            previous_path: None,
            status: crate::diff::FileStatus::Modified,
            lines: Some(LineCounts {
                additions: 1,
                deletions: 0,
            }),
            patch: None,
        }
    }

    /// Each thread is under its commit and file; a commit with no thread
    /// is still a node; counts add up; a gone commit and every kind of
    /// "not known" are their own nodes, never another commit.
    #[test]
    fn every_thread_goes_under_its_commit_or_says_why_not() {
        let threads = vec![
            thread("T1", "b.rs", false, 10),
            thread("T2", "a.rs", true, 11),
            thread("T3", "a.rs", false, 12),
            thread("T4", "c.rs", false, 13),
            thread("T5", "c.rs", true, 14),
            thread("T6", "d.rs", false, 15),
        ];
        let commits_of: BTreeMap<String, Option<String>> = [
            ("T1", Some(oid('a'))),
            ("T2", Some(oid('b'))),
            ("T3", Some(oid('b'))),
            ("T4", Some(oid('9'))),
            ("T5", None),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let l = list(&['a', 'b', 'c'], 3);
        let mut files = BTreeMap::new();
        files.insert(
            oid('b'),
            CommitFiles {
                files: vec![file("z.rs"), file("a.rs")],
                complete: true,
                fetched_at_ms: 1,
                patches: false,
            },
        );
        let tree = Tree::build(
            &threads,
            &commits_of,
            Some(&l),
            &files,
            Some(&l.head_oid),
            None,
        );
        let kinds: Vec<&Kind> = tree.groups.iter().map(|g| &g.kind).collect();
        assert_eq!(
            kinds,
            [
                &Kind::Commit(0),
                &Kind::Commit(1),
                &Kind::Commit(2),
                &Kind::Gone(oid('9')),
                &Kind::NotKnown(Unknown::NotAsked),
                &Kind::NotKnown(Unknown::NoCommit),
            ]
        );
        assert_eq!((tree.threads, tree.open), (6, 4));
        let b = &tree.groups[1];
        assert_eq!((b.threads, b.open), (2, 1));
        // The commit's files first, in GitHub's order, with their threads.
        let paths: Vec<(&str, Option<usize>, usize)> = b
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.file, f.threads.len()))
            .collect();
        assert_eq!(paths, [("z.rs", Some(0), 0), ("a.rs", Some(1), 2)]);
        assert!(tree.groups[2].files.is_empty());
        let sum: usize = tree.groups.iter().map(|g| g.threads).sum();
        assert_eq!(sum, threads.len(), "every thread once");
        // T6 was stored before ngt asked; T5's commit GitHub did not name.
        assert_eq!(tree.groups[4].files[0].threads, [5]);
        assert_eq!(tree.groups[5].files[0].threads, [4]);
    }

    /// A commit that is not in a cut list may be one of the others: not
    /// known, never "no longer in the PR". Without a list, nothing is
    /// placed under a commit.
    #[test]
    fn a_cut_or_missing_list_never_says_gone() {
        let threads = vec![thread("T1", "a.rs", false, 1)];
        let commits_of: BTreeMap<String, Option<String>> =
            [("T1".to_owned(), Some(oid('9')))].into();
        let cut = list(&['a'], 300);
        let tree = Tree::build(
            &threads,
            &commits_of,
            Some(&cut),
            &BTreeMap::new(),
            Some(&cut.head_oid),
            None,
        );
        assert_eq!(
            tree.groups.last().unwrap().kind,
            Kind::NotKnown(Unknown::BeyondList)
        );
        let tree = Tree::build(&threads, &commits_of, None, &BTreeMap::new(), None, None);
        assert_eq!(
            tree.groups
                .iter()
                .map(|g| g.kind.clone())
                .collect::<Vec<_>>(),
            [Kind::NotKnown(Unknown::NoList)]
        );
    }

    /// A cursor round-trips; a bad one is a usage error. It is gone for
    /// another head, past the list, when the list grew at its start
    /// under the same head (a retarget), and when the threads were read
    /// again (NEX-228).
    #[test]
    fn a_cursor_is_for_one_list_and_one_read_of_the_threads() {
        let l = list(&['a', 'b', 'c'], 3);
        let c = Cursor {
            position: 2,
            head: l.head_oid.clone(),
            last: oid('b'),
            detail_at_ms: Some(9),
        };
        assert_eq!(Cursor::parse(&c.encode()).unwrap(), c);
        let none = Cursor {
            detail_at_ms: None,
            ..c.clone()
        };
        assert_eq!(Cursor::parse(&none.encode()).unwrap(), none);
        assert_eq!(c.start_in(&l, Some(9)).unwrap(), 2);
        let (h, b) = (oid('c'), oid('b'));
        for bad in [
            String::new(),
            "x1.".into(),
            format!("x1.2.{h}.{b}"),
            format!("x1.0.{h}.{b}.9"),
            format!("x1.-1.{h}.{b}.9"),
            format!("x1.2.zz.{b}.9"),
            format!("x1.2.{h}.{b}.x"),
            format!("x1.2.{h}.{b}.9.9"),
            format!("t1.2.{h}.{b}.9"),
        ] {
            assert_eq!(
                Cursor::parse(&bad).unwrap_err().code(),
                crate::ErrorCode::Usage,
                "{bad}"
            );
        }
        let gone = |r: Result<usize>| r.unwrap_err().code() == crate::ErrorCode::CursorGone;
        assert!(
            gone(c.start_in(&list(&['a', 'b', 'c', 'd'], 4), Some(9))),
            "a push"
        );
        let past = Cursor {
            position: 4,
            ..c.clone()
        };
        assert!(gone(past.start_in(&l, Some(9))), "past the list");
        // A new base: the same head, one more commit at the start.
        assert!(
            gone(c.start_in(&list(&['z', 'a', 'b', 'c'], 4), Some(9))),
            "a retarget"
        );
        assert!(gone(c.start_in(&l, Some(10))), "threads read again");
        assert!(gone(c.start_in(&l, None)), "threads gone");
    }

    /// Two gone commits come in the order of their first comment.
    #[test]
    fn gone_commits_come_by_their_first_comment() {
        let threads = vec![
            thread("T1", "a.rs", false, 50),
            thread("T2", "a.rs", false, 10),
        ];
        let commits_of: BTreeMap<String, Option<String>> = [
            ("T1".to_owned(), Some(oid('8'))),
            ("T2".to_owned(), Some(oid('9'))),
        ]
        .into();
        let tree = Tree::build(
            &threads,
            &commits_of,
            Some(&list(&['a'], 1)),
            &BTreeMap::new(),
            Some(&oid('a')),
            None,
        );
        let gone: Vec<&Kind> = tree.groups[1..].iter().map(|g| &g.kind).collect();
        assert_eq!(gone, [&Kind::Gone(oid('9')), &Kind::Gone(oid('8'))]);
    }

    /// NEX-382: a list read at 5 for base `f`, against the PR's head and
    /// the base a detail saw. The later read names the PR's base: a list
    /// read before the detail is for an older base, one read after it
    /// for a newer one, which is not read again. A base not known on one
    /// side is judged by the head alone.
    #[test]
    fn a_list_differs_by_head_then_by_the_later_base() {
        let mut l = list(&['a', 'b'], 2);
        fn base(oid: &str, at_ms: i64) -> Option<SeenBase<'_>> {
            Some(SeenBase { oid, at_ms })
        }
        let (f, e, b) = (oid('f'), oid('e'), oid('b'));
        assert_eq!(l.against(Some(&b), base(&e, 9)), None, "no base read");
        l.versions = Some(versions::Facts {
            base_oid: f.clone(),
            base_ref: None,
            opened_at_ms: 1,
            events: Vec::new(),
            events_listed: 0,
            events_total: 0,
            reviews: Vec::new(),
            reviews_listed: 0,
            reviews_total: 0,
        });
        let cases = [
            (Some(oid('c')), base(&f, 9), Some(Differs::OlderHead)),
            (Some(b.clone()), base(&f, 9), None),
            (Some(b.clone()), None, None),
            (Some(b.clone()), base(&e, 5), Some(Differs::OlderBase)),
            (Some(b.clone()), base(&e, 9), Some(Differs::OlderBase)),
            (Some(b.clone()), base(&e, 4), Some(Differs::NewerBase)),
        ];
        for (head, seen, want) in cases {
            assert_eq!(l.against(head.as_deref(), seen), want, "{head:?} {seen:?}");
            assert_eq!(
                l.older(head.as_deref(), seen),
                want.is_some_and(Differs::is_older)
            );
        }
    }

    /// A plain push of commit c and a comment on it, with the commits
    /// read before the push: the thread's commit is not in that list, but
    /// it is not gone either. The same when the PR's head is not known.
    #[test]
    fn a_list_for_an_older_head_never_says_gone() {
        let threads = vec![thread("T1", "a.rs", false, 1)];
        let commits_of: BTreeMap<String, Option<String>> =
            [("T1".to_owned(), Some(oid('c')))].into();
        let old = list(&['a', 'b'], 2);
        for head in [Some(oid('c')), None] {
            let tree = Tree::build(
                &threads,
                &commits_of,
                Some(&old),
                &BTreeMap::new(),
                head.as_deref(),
                None,
            );
            assert_eq!(
                tree.groups.last().unwrap().kind,
                Kind::NotKnown(Unknown::OldList),
                "{head:?}"
            );
        }
    }
}
