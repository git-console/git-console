//! Line to PR (NEX-234 part 2): why a line of a PR's diff is there. The
//! blame of the line at the diff's merge base names a commit, the commit
//! its merged PR, and the PR its review threads on the file.
//!
//! Founder decision (2026-11-24, mockup `launch-ux.html`, 5 A): a card
//! under the line, read only when the user asks. Measured on 2026-11-25
//! (cli/cli): the blame of a 186-range file costs 1 point and 1.2 s, the
//! PRs of a commit (REST) 0.7 s. GitHub has no line range for a blame, so
//! one read answers every line of a file at a commit, and it is kept in
//! memory ([`Keep`]): a commit does not change.
//!
//! Each part has its own read time and its own "not read" and "failed":
//! a failed read never takes the place of one that worked, and nothing is
//! filled in. Nothing is stored here but the PR's detail, as opening it
//! stores it.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use gic_proto::{AuthorKind, PrId};

use crate::cache::Cache;
use crate::landed::{Placement, RevertLink};
use crate::session::Clock;
use crate::{Error, Result};

/// A line on the old side of a PR's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub id: PrId,
    /// The diff's head, and its base branch's tip at the read: the old
    /// side is their merge base.
    pub head: String,
    pub base: String,
    /// The file's path on the old side. Host text.
    pub path: String,
    /// The line's number on the old side, from 1.
    pub line: u32,
}

/// A commit a blame names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameCommit {
    pub oid: String,
    /// The first line of its message: host text.
    pub headline: String,
    /// The GitHub login, else the git author's name: host text.
    pub author: Option<String>,
    pub committed_at_ms: i64,
}

/// Lines `from` to `to` of a file and the commit that last changed them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameRange {
    pub from: u32,
    pub to: u32,
    pub commit: BlameCommit,
}

/// The blame of a file at a commit. No range: the host gave none, which
/// it does for a path that is not there, a folder, a binary file and a
/// submodule alike.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blame {
    pub ranges: Vec<BlameRange>,
    pub fetched_at_ms: i64,
}

/// A PR that holds a commit, as the host or the cache says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitPr {
    pub number: u64,
    /// Host text; `None`: not stored.
    pub title: Option<String>,
    pub author: Option<String>,
    pub author_kind: AuthorKind,
    pub merged: bool,
    /// `None`: not merged, or the time is not stored.
    pub merged_at_ms: Option<i64>,
    /// The merge commit; `None`: not merged, or not known.
    pub merge_oid: Option<String>,
}

/// The PRs of a commit, in its repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitPrs {
    pub prs: Vec<CommitPr>,
    /// The host has more than it sent.
    pub more: bool,
}

/// The one PR a landing stored for its commit, or that it has none. Not
/// a list: the landed sync keeps the first merged PR into the default
/// branch that holds the commit, else the PR whose merge commit it is. A
/// PR merged into another branch is in neither.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Linked {
    Pr { number: u64, title: Option<String> },
    None,
}

/// What the cache holds about a commit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StoredCommit {
    /// The merged PRs whose merge commit it is, and when they were read.
    pub prs: Option<(CommitPrs, i64)>,
    /// What its landing links, and when that was read.
    pub linked: Option<(Linked, i64)>,
    /// Where it stands. `None`: it is not among the landed commits stored.
    pub stands: Option<Stands>,
}

/// Where a landed commit stands, by the one rule (#662): its release, or
/// that it was reverted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stands {
    pub placement: Placement,
    pub reverted_by: RevertLink,
    /// When the repo's releases were read.
    pub releases_at_ms: Option<i64>,
}

/// What [`Stands`] is said of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandsOf {
    /// The commit the line came with.
    Commit,
    /// The PR that holds it, by its merge commit. A squash puts another
    /// commit on the branch: what holds that does not hold this one.
    Pr(u64),
}

/// What a blame says of one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blamed {
    Commit(BlameCommit),
    /// The host gave no blame for the path ([`Blame`]).
    NoBlame,
    /// The blame has no range for the line.
    NotCovered,
}

/// A review thread of the PR on the line's file, for one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub author: Option<String>,
    pub author_kind: AuthorKind,
    /// The first line of words of its first comment, cleaned and cut.
    /// `None`: it has none.
    pub text: Option<String>,
    /// GitHub hid the comment.
    pub hidden: bool,
    pub resolved: bool,
}

/// The PR's threads on the line's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Threads {
    /// Open ones first, then in the host's order.
    pub on_path: Vec<Thread>,
    /// The PR's threads read, and how many the host counts.
    pub read: usize,
    pub total: u64,
}

/// One part of the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part<T> {
    /// Not read yet: it is read next, or waits for the part before it.
    Wait,
    /// Read, and when.
    Known(T, i64),
    /// The read failed: why, in words that can hold host text.
    Failed(String),
}

impl<T> Part<T> {
    pub fn known(&self) -> Option<&T> {
        match self {
            Self::Known(t, _) => Some(t),
            _ => None,
        }
    }
}

/// Why a line is there, as far as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub ask: Ask,
    /// The merge base the line is blamed at.
    pub base: Part<String>,
    pub blamed: Part<Blamed>,
    pub prs: Part<CommitPrs>,
    /// What the stored landing links, for when `prs` was not read.
    pub linked: Option<(Linked, i64)>,
    /// The threads of [`Origin::pr`].
    pub threads: Part<Threads>,
    pub stands: Option<(StandsOf, Stands)>,
}

impl Origin {
    pub fn new(ask: Ask) -> Self {
        Self {
            ask,
            base: Part::Wait,
            blamed: Part::Wait,
            prs: Part::Wait,
            linked: None,
            threads: Part::Wait,
            stands: None,
        }
    }

    pub fn commit(&self) -> Option<&BlameCommit> {
        match self.blamed.known()? {
            Blamed::Commit(c) => Some(c),
            _ => None,
        }
    }

    /// The merged PRs that hold the commit.
    pub fn merged(&self) -> &[CommitPr] {
        // `read_prs` puts the merged ones first.
        self.prs.known().map_or(&[], |p| {
            &p.prs[..p.prs.iter().take_while(|p| p.merged).count()]
        })
    }

    /// The one PR the line came with: the PR whose merge commit the
    /// commit is, else the only merged PR that holds it. `None`: none, or
    /// several and nothing says which.
    pub fn pr(&self) -> Option<&CommitPr> {
        let oid = &self.commit()?.oid;
        let merged = self.merged();
        let landed = merged.iter().find(|p| p.merge_oid.as_ref() == Some(oid));
        let only = || match (merged, self.prs.known()?.more) {
            ([one], false) => Some(one),
            _ => None,
        };
        landed.or_else(only)
    }

    /// Which part is read next; `None`: every part that can be is.
    fn next(&self) -> Option<Step> {
        Some(match (&self.base, &self.blamed, &self.prs, &self.threads) {
            (Part::Wait, ..) => Step::Base,
            (Part::Known(..), Part::Wait, ..) => Step::Blame,
            (_, Part::Known(Blamed::Commit(_), _), Part::Wait, _) => Step::Prs,
            (_, _, Part::Known(..), Part::Wait) if self.pr().is_some() => Step::Threads,
            _ => return None,
        })
    }

    /// Another [`step`] has something to read.
    pub fn reading(&self) -> bool {
        self.next().is_some()
    }
}

enum Step {
    Base,
    Blame,
    Prs,
    Threads,
}

/// The answers kept in memory: a blame, a merge base and the PR whose
/// merge commit a commit is do not change. Every key holds the cache's path, so an
/// account's answers stay its own.
#[derive(Debug, Default)]
pub struct Keep(Mutex<Kept>);

/// One kind of kept answer: newest first, the oldest goes.
type Kind<K, V> = VecDeque<(K, V)>;

#[derive(Debug, Default)]
struct Kept {
    bases: Kind<(PathBuf, u64, String, String), (String, i64)>,
    blames: Kind<(PathBuf, u64, String, String), Arc<Blame>>,
    prs: Kind<(PathBuf, u64, String), (CommitPrs, i64)>,
}

/// Blames kept: a file of 2,746 lines has some hundred ranges.
const BLAMES: usize = 16;
const SMALL: usize = 256;

fn get<K: PartialEq, V: Clone>(kept: &Kind<K, V>, key: &K) -> Option<V> {
    kept.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn put<K: PartialEq, V>(kept: &mut Kind<K, V>, key: K, value: V, most: usize) {
    kept.retain(|(k, _)| *k != key);
    kept.push_front((key, value));
    kept.truncate(most);
}

impl Keep {
    fn with<T>(&self, f: impl FnOnce(&mut Kept) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn host<P>(provider: Option<&P>) -> Result<&P> {
    provider.ok_or_else(|| Error::Internal("not connected to the host".into()))
}

/// What the host did not find, as the card says it: GitHub answers the
/// same for what is not there and for what the token may not see.
fn not_found(what: &str) -> String {
    format!("GitHub has no {what} in this repo, or the token cannot see it")
}

/// `e` as the card says it: what the host does not have is in words.
fn said(e: &Error, gone: impl FnOnce() -> String) -> String {
    match e {
        Error::NotFound { .. } => gone(),
        e => e.to_string(),
    }
}

pub fn short(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

/// Read the next part of `o`: at most one request to the host, and none
/// while a stored rate limit holds the account. The error is for the log:
/// the part says it too.
pub async fn step<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &Cache,
    keep: &Keep,
    mut o: Origin,
    clock: Clock,
) -> (Origin, Option<Error>) {
    let failed = match o.next() {
        None => None,
        Some(Step::Base) => {
            let read = read_base(provider, cache, keep, &o.ask, clock).await;
            set(&mut o.base, read, |e| {
                said(e, || not_found("commit of this diff's base or head"))
            })
        }
        Some(Step::Blame) => {
            let base = o.base.known().cloned().unwrap_or_default();
            let read = read_blame(provider, cache, keep, &o.ask, &base, clock).await;
            let gone = || not_found(&format!("commit {}", short(&base)));
            let line = o.ask.line;
            let read = read.map(|b| (blamed(&b, line), b.fetched_at_ms));
            set(&mut o.blamed, read, |e| said(e, gone))
        }
        Some(Step::Prs) => {
            let oid = o.commit().map(|c| c.oid.clone()).unwrap_or_default();
            let gone = || not_found(&format!("commit {}", short(&oid)));
            let repo = o.ask.id.repo_db_id;
            let read = match cache.stored_commit(repo, oid.clone()).await {
                Err(e) => Err(e),
                Ok(stored) => {
                    o.stands = stored.stands.map(|s| (StandsOf::Commit, s));
                    o.linked = stored.linked;
                    read_prs(provider, cache, keep, &o.ask, &oid, stored.prs, clock).await
                }
            };
            let failed = set(&mut o.prs, read, |e| said(e, gone));
            // No landing of its own: its PR's, said of the PR.
            let merge = o.pr().and_then(|p| Some((p.number, p.merge_oid.clone()?)));
            match merge.filter(|_| o.stands.is_none()) {
                None => failed,
                Some((number, merge)) => match cache.stored_commit(repo, merge).await {
                    Ok(stored) => {
                        o.stands = stored.stands.map(|s| (StandsOf::Pr(number), s));
                        failed
                    }
                    Err(e) => Some(e),
                },
            }
        }
        Some(Step::Threads) => {
            let pr = o.pr().cloned();
            match pr {
                None => None,
                Some(pr) => {
                    let read = read_threads(provider, cache, &o.ask, &pr, clock).await;
                    let read = match read {
                        Err(e) => Err(e),
                        Ok(view) => {
                            learn(&mut o, &pr, &view);
                            // It reads the comments' markdown.
                            let path = o.ask.path.clone();
                            tokio::task::spawn_blocking(move || threads_on(&view, &path))
                                .await
                                .unwrap_or_else(|e| Err(Error::stopped("the thread worker", &e)))
                        }
                    };
                    set(&mut o.threads, read, |e| {
                        said(e, || not_found(&format!("#{}", pr.number)))
                    })
                }
            }
        }
    };
    (o, failed)
}

fn set<T>(
    part: &mut Part<T>,
    read: Result<(T, i64)>,
    words: impl FnOnce(&Error) -> String,
) -> Option<Error> {
    match read {
        Ok((value, at_ms)) => {
            *part = Part::Known(value, at_ms);
            None
        }
        Err(e) => {
            *part = Part::Failed(words(&e));
            Some(e)
        }
    }
}

/// What `blame` says of `line`.
pub fn blamed(blame: &Blame, line: u32) -> Blamed {
    if blame.ranges.is_empty() {
        return Blamed::NoBlame;
    }
    blame
        .ranges
        .iter()
        .find(|r| (r.from..=r.to).contains(&line))
        .map_or(Blamed::NotCovered, |r| Blamed::Commit(r.commit.clone()))
}

async fn read_base<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &Cache,
    keep: &Keep,
    ask: &Ask,
    clock: Clock,
) -> Result<(String, i64)> {
    let key = (
        cache.path().to_owned(),
        ask.id.repo_db_id,
        ask.base.clone(),
        ask.head.clone(),
    );
    if let Some(kept) = keep.with(|k| get(&k.bases, &key)) {
        return Ok(kept);
    }
    let provider = host(provider)?;
    crate::events::not_held(cache, clock).await?;
    let at_ms = clock();
    let base = provider
        .merge_base(ask.id.repo_db_id, &ask.base, &ask.head)
        .await?;
    keep.with(|k| put(&mut k.bases, key, (base.clone(), at_ms), SMALL));
    Ok((base, at_ms))
}

async fn read_blame<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &Cache,
    keep: &Keep,
    ask: &Ask,
    base: &str,
    clock: Clock,
) -> Result<Arc<Blame>> {
    let key = (
        cache.path().to_owned(),
        ask.id.repo_db_id,
        base.to_owned(),
        ask.path.clone(),
    );
    if let Some(kept) = keep.with(|k| get(&k.blames, &key)) {
        return Ok(kept);
    }
    let provider = host(provider)?;
    crate::events::not_held(cache, clock).await?;
    let repo = full_name(cache, &ask.id).await?;
    let blame = Arc::new(provider.blame(&repo, base, &ask.path, clock()).await?);
    keep.with(|k| put(&mut k.blames, key, Arc::clone(&blame), BLAMES));
    Ok(blame)
}

/// A PR the cache lost while the card was open: no fact of the host.
fn not_stored() -> Error {
    Error::Internal("the PR is not in the cache".into())
}

/// The repo's name now, as the cache has it.
async fn full_name(cache: &Cache, id: &PrId) -> Result<String> {
    let pr = cache.get_pr_summary(id.clone()).await?;
    Ok(pr.ok_or_else(not_stored)?.pr_ref.full_name)
}

/// The PRs of commit `oid`: the stored ones whose merge commit it is, else
/// as the host says. A landing's link is one choice of several, so it is
/// never the answer (`Linked`).
async fn read_prs<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &Cache,
    keep: &Keep,
    ask: &Ask,
    oid: &str,
    stored: Option<(CommitPrs, i64)>,
    clock: Clock,
) -> Result<(CommitPrs, i64)> {
    let repo = ask.id.repo_db_id;
    if let Some(stored) = stored {
        return Ok(stored);
    }
    let key = (cache.path().to_owned(), repo, oid.to_owned());
    if let Some(kept) = keep.with(|k| get(&k.prs, &key)) {
        return Ok(kept);
    }
    let provider = host(provider)?;
    crate::events::not_held(cache, clock).await?;
    let at = clock();
    let mut prs = provider.prs_of_commit(repo, oid).await?;
    // The merged ones first (`Origin::merged`), each part in the host's
    // order.
    prs.prs.sort_by_key(|p| !p.merged);
    // Another PR that holds the commit can still merge: only the PR whose
    // merge commit it is stays the answer.
    if prs.prs.iter().any(|p| p.merge_oid.as_deref() == Some(oid)) {
        keep.with(|k| put(&mut k.prs, key, (prs.clone(), at), SMALL));
    }
    Ok((prs, at))
}

/// The PR with its threads: as stored when it was read after it merged,
/// else from the host, stored as opening it stores it.
async fn read_threads<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &Cache,
    ask: &Ask,
    pr: &CommitPr,
    clock: Clock,
) -> Result<crate::cache::PrView> {
    let id = PrId {
        number: pr.number,
        ..ask.id.clone()
    };
    let whole = |v: &crate::cache::PrView| {
        let end = |d: &crate::cache::PrDetailView| {
            (d.life.as_ref().and_then(|l| l.merged_at_ms)).or(pr.merged_at_ms)
        };
        v.summary.state == gic_proto::PrState::Merged
            && (v.detail.as_ref()).is_some_and(|d| end(d).is_some_and(|at| d.fetched_at_ms >= at))
    };
    if let Some(view) = cache.get_pr(id.clone()).await?.filter(whole) {
        return Ok(view);
    }
    let provider = host(provider)?;
    let repo = full_name(cache, &ask.id).await?;
    let got = crate::session::fetch_by_number(provider, cache, clock, &repo, pr.number).await?;
    if got != id {
        return Err(Error::NotFound {
            what: format!("pull request #{} in this repository", pr.number),
        });
    }
    cache.get_pr(id).await?.ok_or_else(not_stored)
}

/// What the PR's stored facts add: its title, author and merge time when
/// they were not known.
fn learn(o: &mut Origin, pr: &CommitPr, view: &crate::cache::PrView) {
    let life = view.detail.as_ref().and_then(|d| d.life.as_ref());
    if let Part::Known(prs, _) = &mut o.prs
        && let Some(p) = prs.prs.iter_mut().find(|p| p.number == pr.number)
    {
        if p.title.is_none() {
            p.title = Some(view.summary.title.clone());
            p.author = view.summary.author_login.clone();
            p.author_kind = view.summary.author_kind;
        }
        p.merged_at_ms = p.merged_at_ms.or(life.and_then(|l| l.merged_at_ms));
    }
}

/// The threads of `view` on `path`.
pub(crate) fn threads_on(view: &crate::cache::PrView, path: &str) -> Result<(Threads, i64)> {
    // Not read is not "0 of 0".
    let d = (view.detail.as_ref())
        .ok_or_else(|| Error::Internal("the PR's threads are not in the cache".into()))?;
    let mut on_path: Vec<Thread> = d
        .threads
        .iter()
        .filter(|t| t.path == path)
        .map(|t| {
            let first = t.comments.first();
            Thread {
                author: first.and_then(|c| c.author_login.clone()),
                author_kind: first.map_or(AuthorKind::Unknown, |c| c.author_kind),
                text: first.and_then(|c| words(&c.body)),
                hidden: first.is_some_and(|c| c.minimized == Some(true)),
                resolved: t.is_resolved,
            }
        })
        .collect();
    on_path.sort_by_key(|t| t.resolved);
    let threads = Threads {
        on_path,
        read: d.threads.len(),
        total: d.threads_total,
    };
    Ok((threads, d.fetched_at_ms))
}

/// Chars of a comment the card can show.
const WORDS: usize = 200;

/// The first line of words of a comment, as its markdown reads: not a
/// heading of a fold, a code block, a quote or an HTML comment.
fn words(body: &str) -> Option<String> {
    use crate::markdown::{Doc, Kind, Mark};
    Doc::parse(body).lines.iter().find_map(|l| {
        if l.kind != Kind::Text || l.hidden_by.is_some() || l.lead.contains('>') {
            return None;
        }
        let shown = l.spans.iter().filter(|s| s.mark != Mark::Comment);
        let text: String = shown.map(|s| s.text.as_str()).collect();
        let cut: String = text.trim().chars().take(WORDS).collect();
        (!cut.is_empty()).then_some(cut)
    })
}
