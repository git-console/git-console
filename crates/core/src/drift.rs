//! Base drift (NEX-387, doc 59 part c): did the base move under my PR?
//! The commits and PRs that landed on the PR's base branch since its
//! merge base, and which of those PRs touch the PR's files.
//!
//! One host read gives the facts: GitHub's compare of the base branch
//! and the PR's head (REST, page 2, one commit per page: about 0.65 s,
//! 11 to 30 KB, no GraphQL point). It names the branch tip now, the
//! merge base and GitHub's count of base commits since it. GitHub's count
//! also holds the commits inside merged branches (rust-lang/rust#161950:
//! 197 commits, 31 PRs), so the count of first-parent commits comes from
//! the stored chain of the default branch (`main_chain`) when it holds
//! both the merge base and the tip. Else the count is GitHub's, and says
//! so ("merges included").
//!
//! The PRs come from the store of merged PRs with their files that
//! `:xray path` fills (rule 48): all PRs merged into the default branch
//! since the merge base, at most `WINDOW_MS` back, read in the background
//! lane. Until the read is complete, the PRs not read yet are "not
//! checked yet", never "do not touch". A base that is not the default
//! branch (a stacked PR) has commits only: the store holds no other
//! branch.

use std::collections::HashSet;

use crate::{Error, Result};

const DAY_MS: i64 = 24 * 3_600_000;

/// The oldest merge base whose PRs are read: the merged-PR store keeps
/// 30 days (founder decision 2026-11-14).
pub const WINDOW_MS: i64 = 30 * DAY_MS;

/// `pr status --sync` reads drift again only when the stored read is
/// older than this (NEX-410): an agent that asks each minute costs two
/// REST calls and a search page each time otherwise.
pub const FRESH_MS: i64 = 10 * 60_000;

/// What the host said about a PR's head and its base branch now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeBase {
    /// The repo's default branch.
    pub default_branch: String,
    /// The base branch's tip now, and its committer time.
    pub tip_oid: String,
    pub tip_at_ms: Option<i64>,
    /// The best common ancestor of the tip and the head.
    pub merge_base_oid: String,
    pub merge_base_at_ms: Option<i64>,
    /// Commits on the base since the merge base, as the host counts them:
    /// the commits of merged branches too.
    pub host_commits: u64,
}

/// The stored facts of the last good read, for one head and base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub head_oid: String,
    pub base_ref: String,
    pub read: MergeBase,
    /// When the read started.
    pub fetched_at_ms: i64,
}

/// How a read ended: its error code (`ErrorCode::as_str`, or
/// `not_found`) and when it started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: String,
    pub at_ms: i64,
}

/// A PR's base drift as stored now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drift {
    /// Not read for the PR's head and base yet.
    NotRead { failed: Option<Failure> },
    /// Read: what moved.
    Read(Box<Moved>),
}

/// What moved on the base since the PR's merge base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub base: String,
    /// The base is the repo's default branch, as this read said.
    pub base_is_default: bool,
    pub tip_oid: String,
    pub merge_base_oid: String,
    pub merge_base_at_ms: Option<i64>,
    pub read_at_ms: i64,
    /// Commits on the base since the merge base.
    pub commits: u64,
    /// `true`: first-parent commits from the stored chain. `false`:
    /// GitHub's count, merged branches' commits included.
    pub first_parent: bool,
    /// GitHub's count (`behind_by`), merged branches' commits included:
    /// `commits` when not `first_parent`.
    pub host_commits: u64,
    /// First-parent commits that no PR landed; `None`: not known.
    pub without_pr: Option<u64>,
    pub prs: Prs,
    /// A later read failed; these facts are from the read before.
    pub failed: Option<Failure>,
    /// The read of the merged PRs failed after these facts were read
    /// (NEX-410): the commits are fresh, the PRs partial.
    pub prs_failed: Option<Failure>,
}

/// Why the PRs since the merge base are not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotKnown {
    /// The base is not the repo's default branch (a stacked PR).
    NotDefaultBranch,
    /// The merge base is older than `WINDOW_MS`, or has no time.
    Old,
    /// Not all read yet, and no stored chain counts them.
    NotChecked,
}

impl NotKnown {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotDefaultBranch => "not_default_branch",
            Self::Old => "older_than_window",
            Self::NotChecked => "not_checked",
        }
    }
}

/// The PRs merged into the base since the merge base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prs {
    /// How many; `None`: not known (`not_known` says why).
    pub total: Option<u64>,
    pub not_known: Option<NotKnown>,
    /// Those read with their files: touching first, then newest first.
    pub checked: Vec<DriftPr>,
    /// Every PR since the merge base is in `checked`.
    pub complete: bool,
    /// The PR's own file list is stored for its head: else no PR's
    /// `touch` is known.
    pub own_files: bool,
}

impl Prs {
    /// PRs merged since the merge base that are not read yet; `None`:
    /// not known how many.
    pub fn not_checked(&self) -> Option<u64> {
        if self.complete {
            return Some(0);
        }
        self.total
            .map(|t| t.saturating_sub(self.checked.len() as u64))
    }

    pub fn touching(&self) -> impl Iterator<Item = &DriftPr> {
        self.checked
            .iter()
            .filter(|p| matches!(p.touch, Touch::Yes(_)))
    }

    pub fn may_touch(&self) -> impl Iterator<Item = &DriftPr> {
        self.checked.iter().filter(|p| p.touch == Touch::Maybe)
    }

    fn unknown(why: NotKnown) -> Self {
        Self {
            total: None,
            not_known: Some(why),
            checked: Vec::new(),
            complete: false,
            own_files: false,
        }
    }
}

/// Whether a merged PR touches the PR's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Touch {
    /// It changed these files of the PR's.
    Yes(Vec<String>),
    /// No listed file is shared, but a list is cut (its own, or the PR's):
    /// it may touch them (rule 48).
    Maybe,
    No,
    /// The PR's own files are not known.
    NotKnown,
}

/// A merged PR since the merge base, as the merged-PR store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftPr {
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub author_kind: gic_proto::AuthorKind,
    pub merged_at_ms: i64,
    pub merge_oid: Option<String>,
    pub touch: Touch,
}

/// The first-parent chain between the merge base and the tip, when the
/// stored chain holds both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainRange {
    pub commits: u64,
    /// The numbers of the PRs that landed them; `None`: a commit's PR is
    /// not known (no landed row, or its link is unknown).
    pub prs: Option<Vec<u64>>,
    /// Commits with no PR; `None` as `prs`.
    pub without_pr: Option<u64>,
}

/// A stored merged PR with its listed files that are the PR's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPr {
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub author_kind: gic_proto::AuthorKind,
    pub merged_at_ms: i64,
    pub merge_oid: Option<String>,
    /// Its file list is cut.
    pub cut: bool,
    /// Its listed files that the PR changes too.
    pub shared: Vec<String>,
}

/// The PR's own files for its head: `complete` is false for a cut list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Own {
    pub known: bool,
    pub complete: bool,
}

/// The merge times of the PRs since the merge base: after the merge of
/// the merge base's own PR when `stored` holds it, else after the merge
/// base's committer time; up to the merge of the tip's own PR when
/// `stored` holds it (the tip landed then), else up to the read. A merge
/// queue or bors makes a merge commit before it lands (rust-lang/rust
/// 29a5d06: committed 11:25, its PR #165856 merged 14:31), so a
/// committer time can be early; the merge of its PR is when it landed.
/// `None`: the merge base has no time.
pub fn range(facts: &Facts, stored: &[StoredPr]) -> Option<(i64, i64)> {
    let merged = |oid: &str| {
        stored
            .iter()
            .find(|p| p.merge_oid.as_deref() == Some(oid))
            .map(|p| p.merged_at_ms)
    };
    let from = merged(&facts.read.merge_base_oid).or(facts.read.merge_base_at_ms)?;
    let to = merged(&facts.read.tip_oid).unwrap_or(facts.fetched_at_ms);
    Some((from, to.max(from)))
}

/// Whether a stored merged PR landed after the merge base and by the
/// tip (`range`). The merge base's own PR never does.
pub fn in_range(pr: &StoredPr, facts: &MergeBase, (from, to): (i64, i64)) -> bool {
    pr.merge_oid.as_deref() != Some(facts.merge_base_oid.as_str())
        && pr.merged_at_ms > from
        && pr.merged_at_ms <= to
}

/// Whether the PRs of a read are known, and why not. `default` is the
/// stored default branch.
pub fn not_known(facts: &Facts) -> Option<NotKnown> {
    if facts.base_ref != facts.read.default_branch {
        return Some(NotKnown::NotDefaultBranch);
    }
    match facts.read.merge_base_at_ms {
        Some(at) if at >= facts.fetched_at_ms - WINDOW_MS => None,
        _ => Some(NotKnown::Old),
    }
}

/// Build what moved from the stored facts. `chain`: the stored chain
/// range, when it holds both ends. `window`: the merge times the stored
/// merged PRs of the default branch cover whole. `stored`: the stored
/// merged PRs from the merge base's commit time on, the merge base's
/// and the tip's own, and those `chain` names.
pub fn moved(
    facts: &Facts,
    chain: Option<ChainRange>,
    window: Option<(i64, i64)>,
    stored: Vec<StoredPr>,
    own: Own,
    failed: Option<Failure>,
) -> Moved {
    let (commits, first_parent) = match &chain {
        Some(c) => (c.commits, true),
        None => (facts.read.host_commits, false),
    };
    let without_pr = chain.as_ref().and_then(|c| c.without_pr);
    let prs = match not_known(facts) {
        // No commit since the merge base: no PR since it either, on any
        // base and with nothing read (review of #579).
        _ if commits == 0 => Prs {
            total: Some(0),
            not_known: None,
            checked: Vec::new(),
            complete: true,
            own_files: own.known,
        },
        Some(why) => Prs::unknown(why),
        None => {
            let chain_prs = chain.as_ref().and_then(|c| c.prs.as_ref());
            let times = range(facts, &stored);
            let window_complete = matches!(
                (window, times),
                (Some((a, b)), Some((from, to))) if a <= from && b >= to
            );
            let mut checked: Vec<DriftPr> = stored
                .into_iter()
                .filter(|p| match (chain_prs, times) {
                    (Some(numbers), _) if !window_complete => numbers.contains(&p.number),
                    (_, Some(t)) => in_range(p, &facts.read, t),
                    (_, None) => false,
                })
                .map(|p| drift_pr(p, own))
                .collect();
            sort(&mut checked);
            let (total, complete) = if window_complete {
                (Some(checked.len() as u64), true)
            } else if let Some(numbers) = chain_prs {
                let n = numbers.iter().collect::<HashSet<_>>().len() as u64;
                (Some(n), checked.len() as u64 >= n)
            } else {
                (None, false)
            };
            Prs {
                total,
                not_known: total.is_none().then_some(NotKnown::NotChecked),
                checked,
                complete,
                own_files: own.known,
            }
        }
    };
    Moved {
        base: facts.base_ref.clone(),
        base_is_default: facts.base_ref == facts.read.default_branch,
        tip_oid: facts.read.tip_oid.clone(),
        merge_base_oid: facts.read.merge_base_oid.clone(),
        merge_base_at_ms: facts.read.merge_base_at_ms,
        read_at_ms: facts.fetched_at_ms,
        commits,
        first_parent,
        host_commits: facts.read.host_commits,
        without_pr,
        prs,
        failed,
        prs_failed: None,
    }
}

fn drift_pr(p: StoredPr, own: Own) -> DriftPr {
    let touch = if !own.known {
        Touch::NotKnown
    } else if !p.shared.is_empty() {
        Touch::Yes(p.shared)
    } else if p.cut || !own.complete {
        Touch::Maybe
    } else {
        Touch::No
    };
    DriftPr {
        number: p.number,
        title: p.title,
        author: p.author,
        author_kind: p.author_kind,
        merged_at_ms: p.merged_at_ms,
        merge_oid: p.merge_oid,
        touch,
    }
}

/// Touching first, then those that may touch, each newest first (the
/// mockup's order); a tie by number.
fn sort(prs: &mut [DriftPr]) {
    let rank = |t: &Touch| match t {
        Touch::Yes(_) => 0,
        Touch::Maybe => 1,
        Touch::No | Touch::NotKnown => 2,
    };
    prs.sort_by(|a, b| {
        rank(&a.touch)
            .cmp(&rank(&b.touch))
            .then(b.merged_at_ms.cmp(&a.merged_at_ms))
            .then(b.number.cmp(&a.number))
    });
}

/// The PR a read is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub id: gic_proto::PrId,
    pub full_name: String,
    pub base_ref: String,
    pub head_oid: String,
}

impl Target {
    /// The open PR's head and base as stored; `None`: not open, or not
    /// known.
    pub fn of(pr: &crate::cache::PrSummary) -> Option<Self> {
        if pr.state != gic_proto::PrState::Open {
            return None;
        }
        let d = pr.details.as_ref()?;
        Some(Self {
            id: pr.id.clone(),
            full_name: pr.pr_ref.full_name.clone(),
            base_ref: d.base_ref.clone()?,
            head_oid: d.head_sha.clone()?,
        })
    }
}

/// What one read did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Search pages of merged PRs read.
    pub pages: usize,
    /// Every merge time from the merge base on is stored whole.
    pub complete: bool,
    /// The host error that ended the read early; what came before it is
    /// stored.
    pub error: Option<crate::ErrorCode>,
    /// With a rate limit: how long the host asked to wait. The caller
    /// holds the account's reads that long (review of #580).
    pub retry_after_secs: Option<u64>,
}

/// Read a PR's base drift from the host and store it: the merge base
/// (one REST compare), then the PRs merged since it into the default
/// branch, at most `xray::path::PAGE_BUDGET` search pages (1 point each).
/// A host error is stored with the PR (the facts read before stay) and
/// given in `Outcome::error`; only a cache error is an `Err`. The PRs
/// are read only while the GraphQL budget allows background reads. No
/// slice of them starts after `limit`: what is not read then stays not
/// known, and the next read goes on from the stored slices (#1054).
pub async fn read<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    target: &Target,
    clock: crate::session::Clock,
    limit: Option<std::time::Duration>,
) -> Result<Outcome> {
    let started = clock();
    let mut out = Outcome {
        pages: 0,
        complete: false,
        error: None,
        retry_after_secs: None,
    };
    let repo = target.id.repo_db_id;
    let answer = provider
        .branch_merge_base(repo, &target.base_ref, &target.head_oid)
        .await;
    let read = match answer {
        Ok(Some(read)) => read,
        Ok(None) => {
            cache
                .record_drift_failed(
                    target.id.clone(),
                    "not_found",
                    started,
                    &target.head_oid,
                    &target.base_ref,
                )
                .await?;
            out.error = Some(crate::ErrorCode::NotFound);
            return Ok(out);
        }
        Err(e) => return failed(cache, target, e, started, out, Part::Whole).await,
    };
    let facts = Facts {
        head_oid: target.head_oid.clone(),
        base_ref: target.base_ref.clone(),
        read,
        fetched_at_ms: started,
    };
    let wanted = not_known(&facts).is_none();
    let from = facts.read.merge_base_at_ms;
    let branch = facts.read.default_branch.clone();
    cache.record_drift(target.id.clone(), facts).await?;
    let Some(from) = from.filter(|_| wanted) else {
        out.complete = true;
        return Ok(out);
    };
    if provider
        .graphql_budget()
        .is_some_and(|b| !b.allows_background(clock()))
    {
        tracing::info!("base drift: merged PRs not read, the GraphQL budget is low");
        return Ok(out);
    }
    match crate::xray::path::read_merged(
        provider,
        cache,
        repo,
        &target.full_name,
        &branch,
        from..started,
        limit,
    )
    .await
    {
        Ok(read) => {
            out.pages = read.pages;
            out.complete = read.complete;
            Ok(out)
        }
        Err(e) => failed(cache, target, e, started, out, Part::Prs).await,
    }
}

/// What a failed read leaves unknown (NEX-410).
enum Part {
    /// The compare: the facts are from the read before, if any.
    Whole,
    /// The merged PRs, after a good compare: the facts are fresh.
    Prs,
}

async fn failed(
    cache: &crate::cache::Cache,
    target: &Target,
    e: Error,
    started: i64,
    mut out: Outcome,
    part: Part,
) -> Result<Outcome> {
    if e.code() == crate::ErrorCode::Cache {
        return Err(e);
    }
    let code = e.code();
    tracing::warn!("base drift read failed: {}", e.log_text());
    if let Error::RateLimited {
        retry_after_secs, ..
    } = &e
    {
        out.retry_after_secs = Some(*retry_after_secs);
    }
    match part {
        Part::Whole => {
            cache
                .record_drift_failed(
                    target.id.clone(),
                    code.as_str(),
                    started,
                    &target.head_oid,
                    &target.base_ref,
                )
                .await?;
        }
        Part::Prs => {
            cache
                .record_drift_prs_failed(target.id.clone(), code.as_str(), started)
                .await?;
        }
    }
    out.error = Some(code);
    Ok(out)
}

#[cfg(test)]
mod tests;
