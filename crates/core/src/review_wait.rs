//! The review wait in place (#891 item 5, #669 item 5, doc 70 part 1):
//! beside a PR that waits for review, how long the repo's merged PRs
//! usually waited for a first review, with the spread. It answers "slow?
//! ping?". A number about one repo, never about a person: no reviewer
//! names, no ranking, no score.
//!
//! The rule, in one place for the views and the records (the coordinating
//! agents' review of #891, not the founder's):
//! - The samples are the repo's PRs merged into the base branch, as one
//!   background read stored them (`review_wait_prs`): the newest
//!   `MAX_PRS` merged in the `WINDOW_DAYS` before the read, read at most
//!   once a day (`READ_EVERY_MS`). Only merged PRs: that is
//!   survivorship (doc 72 section 4), so the words say whose waits these
//!   are ("merged PRs here") and promise nothing. No 90th percentile.
//! - The wait runs from ready for review to the first review by a person
//!   who is not the author: `journey`'s ready rule (the creation of a PR
//!   opened ready, else its first "ready for review") and its first
//!   review rule (`life::first_of`: never the author, never a bot,
//!   NEX-237).
//! - A PR whose events or reviews GitHub holds more of than the read
//!   lists is cut: it is left out as not known (`Measure::unknown`), never
//!   placed from part of its facts, never "no wait".
//! - A PR merged with no review by a person is left out and counted apart
//!   (`no_person_review`): never "no wait", never "waited forever". A
//!   person's review given before ready (while a draft) is left out and
//!   counted apart too (`reviewed_as_draft`).
//! - Under `SAMPLES` waits: too few. A read that failed or did not get
//!   every page leaves the window not whole: no number from part of it.

use std::collections::BTreeMap;

use gic_proto::AuthorKind;

use crate::journey::{self, Kind, State};
use crate::life::{Item, ItemKind, JourneyFacts, Life};
use crate::stats::{Measure, MixedRepos, Rule, Sample};

/// Waits the number needs (doc 72 section 3: review numbers need n ≥ 40).
pub const SAMPLES: u64 = 40;

/// The median, the 25th and the 75th percentile from `SAMPLES` waits; no
/// 90th percentile: the number promises nothing.
pub const RULE: Rule = Rule {
    name: "review_wait",
    value_from: SAMPLES,
    spread_from: SAMPLES,
    p90_from: u64::MAX,
};

/// The merged PRs one read takes at most: the newest.
pub const MAX_PRS: u64 = 100;

/// The window, in days before the read.
pub const WINDOW_DAYS: i64 = 30;

/// A repo is read at most this often.
pub const READ_EVERY_MS: i64 = DAY_MS;

/// Reviews one PR lists: a PR with more is cut.
pub const REVIEWS_LISTED: u64 = 25;

/// Ready and draft events one PR lists: a PR with more is cut.
pub const SWITCHES_LISTED: u64 = 10;

/// Where the samples come from.
pub const SOURCE: &str = "merged_prs_here";

/// The words for `SOURCE`.
pub const SOURCE_WORDS: &str = "merged PRs here";

/// Why a merged PR is left out, as the record says it.
pub const NO_PERSON_REVIEW: &str = "no_person_review";
pub const REVIEWED_AS_DRAFT: &str = "reviewed_as_draft";

const DAY_MS: i64 = 86_400_000;

/// A review as the read gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    /// `None`: GitHub gave no account.
    pub login: Option<String>,
    pub kind: AuthorKind,
    /// GitHub's state, verbatim.
    pub state: String,
    pub at_ms: Option<i64>,
}

/// A "ready for review" (`ready`) or a "converted to draft" event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switch {
    pub ready: bool,
    pub at_ms: i64,
}

/// A merged PR with what its review wait needs, as the read gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedPr {
    pub number: u64,
    pub created_at_ms: i64,
    pub merged_at_ms: i64,
    pub author: Option<String>,
    /// Its first ready and draft events, oldest first, and how many GitHub
    /// holds.
    pub switches: Vec<Switch>,
    pub switches_total: u64,
    /// Its first reviews (not pending), oldest first, and how many GitHub
    /// holds.
    pub reviews: Vec<Review>,
    pub reviews_total: u64,
}

impl MergedPr {
    /// GitHub holds more events or reviews than the read lists.
    pub fn cut(&self) -> bool {
        self.switches_total > self.switches.len() as u64
            || self.reviews_total > self.reviews.len() as u64
    }
}

/// One search page of merged PRs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub prs: Vec<MergedPr>,
    /// The results the search counts for the whole query.
    pub count: u64,
    /// The results this page listed, PRs or not: fewer than the page
    /// should hold is a partial page.
    pub listed: u64,
    /// The cursor of the next page; `None` on the last.
    pub next: Option<String>,
}

/// A stored merged PR of a repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPr {
    pub repo_db_id: u64,
    pub pr: MergedPr,
}

/// A repo's last read, as `review_wait_reads` holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub branch: String,
    /// The window the last whole read covered. `None`: none was whole.
    pub window: Option<crate::stats::Window>,
    /// The last read was whole: every page, no error.
    pub whole: bool,
    /// When the last read started.
    pub read_ms: i64,
}

/// One PR's wait, or why it has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum One {
    Waited(i64),
    /// Cut: not known.
    Cut,
    /// Left out and counted apart, with its reason.
    LeftOut(&'static str),
}

/// The wait of one merged PR, by `journey`'s rules.
pub fn one(pr: &MergedPr) -> One {
    if pr.cut() {
        return One::Cut;
    }
    let reviews = pr
        .reviews
        .iter()
        .map(|r| crate::cache::ReviewRecord {
            author_login: r.login.clone(),
            author_kind: r.kind,
            author_association: None,
            state: r.state.clone(),
            submitted_at_ms: r.at_ms,
            body: None,
            commit: None,
        })
        .collect();
    let items = pr
        .switches
        .iter()
        .map(|s| Item {
            kind: if s.ready {
                ItemKind::Ready
            } else {
                ItemKind::Draft
            },
            at_ms: s.at_ms,
        })
        .collect();
    let life = Life {
        merged_at_ms: Some(pr.merged_at_ms),
        closed_at_ms: None,
        reviews,
        reviews_total: pr.reviews_total,
        journey: Some(JourneyFacts {
            draft: false,
            items,
            items_total: pr.switches_total,
            ..Default::default()
        }),
    };
    let j = journey::of(&journey::Input {
        created_at_ms: pr.created_at_ms,
        state: gic_proto::PrState::Merged,
        author: pr.author.as_deref(),
        life: Some(&life),
        landing: None,
        base: None,
        merged_at_ms: None,
        now_ms: pr.merged_at_ms,
    });
    let ready = j.stage(Kind::Ready);
    let ready_ms = match (ready.state, ready.at_ms) {
        // Opened ready: it waits from its creation.
        (State::None, _) => pr.created_at_ms,
        (State::Done, Some(at)) => at,
        _ => return One::Cut,
    };
    let first = j.stage(Kind::FirstReview);
    match (first.state, first.at_ms) {
        (State::Done, Some(at)) if at < ready_ms => One::LeftOut(REVIEWED_AS_DRAFT),
        (State::Done, Some(at)) => One::Waited(at - ready_ms),
        (State::None, _) => One::LeftOut(NO_PERSON_REVIEW),
        _ => One::Cut,
    }
}

/// What gic can say about how long the repo's merged PRs waited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wait {
    /// The repo's merged PRs into this branch were never read.
    NotRead,
    /// The last read failed or did not get every page: no number from
    /// part of the window.
    NotWhole,
    /// Under `SAMPLES` waits.
    TooFew(Measure),
    Usual(Usual),
}

impl Wait {
    /// The record's word for why there is no number; `None` for a number.
    pub fn unknown_code(&self) -> Option<&'static str> {
        match self {
            Self::Usual(_) => None,
            Self::NotRead => Some("not_read"),
            Self::NotWhole => Some("not_whole"),
            Self::TooFew(_) => Some("too_few"),
        }
    }

    /// The rule over a repo's stored merged PRs, in any order, and its
    /// last read: those merged in the read's window into `branch` count.
    /// PRs of two repos are refused.
    pub fn of(prs: &[StoredPr], read: Option<&Read>, branch: &str) -> Result<Self, MixedRepos> {
        if let Some(first) = prs.first()
            && let Some(other) = prs.iter().find(|p| p.repo_db_id != first.repo_db_id)
        {
            return Err(MixedRepos {
                first: first.repo_db_id,
                other: other.repo_db_id,
            });
        }
        let Some(read) = read.filter(|r| r.branch == branch) else {
            return Ok(Self::NotRead);
        };
        let Some(window) = read.window.filter(|_| read.whole) else {
            return Ok(Self::NotWhole);
        };
        let mut samples = Vec::new();
        let mut cut = 0;
        let mut left_out: BTreeMap<&'static str, u64> = BTreeMap::new();
        let mut total = 0;
        for p in prs
            .iter()
            .filter(|p| p.pr.merged_at_ms >= window.from_ms && p.pr.merged_at_ms <= window.to_ms)
        {
            total += 1;
            match one(&p.pr) {
                One::Waited(ms) => samples.push(Sample {
                    repo_db_id: p.repo_db_id,
                    value: ms,
                }),
                One::Cut => cut += 1,
                One::LeftOut(why) => *left_out.entry(why).or_default() += 1,
            }
        }
        let m = Measure::of(RULE, SOURCE, samples)?
            .with_unknown(cut)
            .with_excluded(left_out)
            .in_window(window, Some(window.from_ms));
        let (Some(p25_ms), Some(p50_ms), Some(p75_ms)) = (m.p25, m.value, m.p75) else {
            return Ok(Self::TooFew(m));
        };
        Ok(Self::Usual(Usual {
            p25_ms,
            p50_ms,
            p75_ms,
            total,
            measure: m,
        }))
    }
}

/// Whether a PR at `stage` waits for review: in review, and neither
/// approved nor sent back with changes requested (then it waits on its
/// author).
pub fn waits(stage: crate::standing::Stage, decision: Option<gic_proto::ReviewDecision>) -> bool {
    use gic_proto::ReviewDecision as D;
    stage == crate::standing::Stage::Review
        && !matches!(decision, Some(D::Approved | D::ChangesRequested))
}

/// How long the repo's merged PRs waited for a first review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usual {
    pub p25_ms: i64,
    pub p50_ms: i64,
    pub p75_ms: i64,
    /// The merged PRs in the window, the measured ones and those left out
    /// or cut.
    pub total: u64,
    /// What the number rests on: the count, the PRs left out and cut, the
    /// window and the source.
    pub measure: Measure,
}

impl Usual {
    /// PRs left out for `why`.
    pub fn left_out(&self, why: &str) -> u64 {
        self.measure.excluded.get(why).copied().unwrap_or(0)
    }

    /// The days of the window: at least 1.
    pub fn days(&self) -> i64 {
        self.measure
            .window
            .map_or(1, |w| ((w.to_ms - w.from_ms + DAY_MS / 2) / DAY_MS).max(1))
    }

    /// `merged PRs here: half within 6h, 1 in 4 over 23h (93 of 101, 6
    /// had no person review, 30 d, merged PRs here)`. Times round up, so
    /// they stay true (`up`).
    pub fn words(&self, fit: Fit) -> String {
        format!(
            "{SOURCE_WORDS}: half within {}, 1 in 4 over {} {}",
            up(self.p50_ms),
            up(self.p75_ms),
            self.basis(fit)
        )
    }

    /// What the number rests on, as much as `fit` holds.
    pub fn basis(&self, fit: Fit) -> String {
        let mut parts = vec![format!("{} of {}", self.measure.n, self.total)];
        let none = self.left_out(NO_PERSON_REVIEW);
        if none > 0 && fit != Fit::CountOnly {
            parts.push(format!("{none} had no person review"));
        }
        if matches!(fit, Fit::Whole | Fit::NoSource) {
            parts.push(format!("{} d", self.days()));
        }
        if fit == Fit::Whole {
            parts.push(SOURCE_WORDS.to_owned());
        }
        format!("({})", parts.join(", "))
    }
}

/// How much of the sentence fits (doc 70: at 80 columns the source goes
/// first, then the window; the count stays). The count of PRs with no
/// person review goes last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Whole,
    NoSource,
    NoWindow,
    CountOnly,
}

impl Fit {
    pub const ALL: [Self; 4] = [Self::Whole, Self::NoSource, Self::NoWindow, Self::CountOnly];
}

/// A wait "within", up to the next whole minute under an hour, else
/// the next whole hour, so it stays true and short: `40m`, `6h`, `23h`,
/// `2d 3h`.
fn up(ms: i64) -> String {
    let m = ((ms.max(0) + 59_999) / 60_000).max(1);
    let h = (m + 59) / 60;
    match m {
        m if m < 60 => format!("{m}m"),
        _ if h < 48 => format!("{h}h"),
        _ => match h % 24 {
            0 => format!("{}d", h / 24),
            r => format!("{}d {r}h", h / 24),
        },
    }
}

/// What one read did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    /// Search pages read.
    pub pages: usize,
    /// The window was read whole and stored.
    pub whole: bool,
    /// The host error that ended the read; what was stored before stays.
    pub error: Option<crate::ErrorCode>,
    /// With a rate limit: how long the host asked to wait.
    pub retry_after_secs: Option<u64>,
}

/// Searches a read tries before it gives up on a window over `MAX_PRS`.
const NARROW_TRIES: usize = 3;

/// A narrowed window aims at this many PRs, below `MAX_PRS`, as merges
/// are not even over the days.
const NARROW_AIM: u64 = 80;

/// Results one search page holds.
pub const PAGE_SIZE: u64 = 50;

/// A partial or failed read: no window from it.
const PARTIAL: &str = "partial";

/// Read the repo's merged PRs into `branch` once: the newest `MAX_PRS`
/// merged in the `WINDOW_DAYS` before now, whole or not at all. A window
/// with more PRs narrows to the newest days. A read that fails, or that
/// gets a page with fewer results than it should hold, stores no PR and
/// marks the window not whole; the PRs stored before stay.
pub async fn read<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo_db_id: u64,
    full_name: &str,
    branch: &str,
    clock: crate::session::Clock,
) -> crate::Result<Outcome> {
    let started = clock();
    let mut out = Outcome::default();
    let to_ms = started;
    let mut from_ms = to_ms - WINDOW_DAYS * DAY_MS;
    for _ in 0..NARROW_TRIES {
        let first = match provider
            .merged_review_waits(full_name, branch, from_ms, to_ms, None)
            .await
        {
            Ok(page) => page,
            Err(e) => return failed(cache, repo_db_id, branch, e, started, out).await,
        };
        out.pages += 1;
        if first.count > MAX_PRS {
            // The newest days only: about `NARROW_AIM` PRs, if merges were
            // even over the window.
            let span = u64::try_from(to_ms - from_ms).unwrap_or(0);
            let narrow = span.saturating_mul(NARROW_AIM) / first.count;
            from_ms = to_ms - i64::try_from(narrow.max(1)).unwrap_or(1);
            continue;
        }
        let count = first.count;
        let mut prs = Vec::new();
        let mut listed = 0;
        let mut page = first;
        loop {
            let expected = PAGE_SIZE.min(count.saturating_sub(listed));
            let wants_more = page.next.is_some();
            listed += page.listed;
            prs.extend(page.prs);
            if page.listed < expected || (wants_more && page.listed < PAGE_SIZE) {
                return partial(cache, repo_db_id, branch, started, out).await;
            }
            let Some(after) = page.next.filter(|_| listed < count) else {
                break;
            };
            page = match provider
                .merged_review_waits(full_name, branch, from_ms, to_ms, Some(after))
                .await
            {
                Ok(page) => page,
                Err(e) => return failed(cache, repo_db_id, branch, e, started, out).await,
            };
            out.pages += 1;
        }
        if listed < count {
            return partial(cache, repo_db_id, branch, started, out).await;
        }
        cache
            .record_review_waits(
                repo_db_id,
                crate::cache::ReviewWaitRead {
                    branch: branch.to_owned(),
                    from_ms,
                    to_ms,
                    prs,
                    fetched_at_ms: started,
                },
            )
            .await?;
        out.whole = true;
        return Ok(out);
    }
    partial(cache, repo_db_id, branch, started, out).await
}

async fn partial(
    cache: &crate::cache::Cache,
    repo_db_id: u64,
    branch: &str,
    started: i64,
    out: Outcome,
) -> crate::Result<Outcome> {
    tracing::info!("review wait: the merged PRs were not read whole");
    cache
        .record_review_waits_failed(repo_db_id, branch.to_owned(), PARTIAL, started)
        .await?;
    Ok(out)
}

async fn failed(
    cache: &crate::cache::Cache,
    repo_db_id: u64,
    branch: &str,
    e: crate::Error,
    started: i64,
    mut out: Outcome,
) -> crate::Result<Outcome> {
    if e.code() == crate::ErrorCode::Cache {
        return Err(e);
    }
    tracing::warn!("review wait read failed: {}", e.log_text());
    if let crate::Error::RateLimited {
        retry_after_secs, ..
    } = &e
    {
        out.retry_after_secs = Some(*retry_after_secs);
    }
    let code = e.code();
    cache
        .record_review_waits_failed(repo_db_id, branch.to_owned(), code.as_str(), started)
        .await?;
    out.error = Some(code);
    Ok(out)
}

#[cfg(test)]
mod tests;
