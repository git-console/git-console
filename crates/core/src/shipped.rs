//! Shipped (NEX-440; `docs/specs/follow.md` section 5, doc 72): the PRs
//! I opened, merged and closed in a window, what came of each, and
//! counts that keep their rows.
//!
//! The read is a census: four GitHub searches for my PRs (merged,
//! closed without a merge, created in the window, and still open from
//! before it) by date, light fields only. A search is complete only when
//! its rows equal GitHub's `issueCount` and none is hidden from the
//! token; else it says "312 of 340 read". It is complete for what this
//! token can see: GitHub leaves out of the rows and the count the repos a
//! token cannot reach. A window that holds more than the search lists
//! (1,000) is read in halves.
//!
//! What came of a merged PR is its standing (`standing::of`): release,
//! revert and main CI come from Landed for repos in my world; for other
//! repos they are not known, and the row says why. gic never guesses who
//! typed the code and never estimates cost.

use gic_proto::{PrId, PrState};

use crate::cache::RepoRecord;
use crate::standing::{Off, Stage, Standing, Track, Unknown};
use crate::{Error, Result};

/// The windows `gic shipped --since` takes, in days.
pub const SINCE_DAYS: [u32; 3] = [7, 30, 90];
/// The default window, in days.
pub const DEFAULT_DAYS: u32 = 30;
/// GitHub lists at most this many results for one search.
pub const SEARCH_CAP: u64 = 1_000;
/// The pages of one search slice: `SEARCH_CAP` rows at 100 a page, and
/// one more.
const MAX_PAGES: u32 = 11;
/// A slice this short that still holds more than `SEARCH_CAP` rows is
/// read as far as the search lists, and is not complete.
const MIN_SLICE_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;

/// One of the four searches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// My PRs merged in the window.
    Merged,
    /// My PRs closed without a merge in the window.
    Closed,
    /// My PRs opened in the window.
    Created,
    /// My PRs still open that were opened before the window: what waits
    /// covers them too.
    OpenBefore,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Merged, Self::Closed, Self::Created, Self::OpenBefore];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::Created => "created",
            Self::OpenBefore => "open_before",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == text)
    }
}

/// One PR as a census search lists it: state, times, branches, merge
/// commit, repo and URL. No title, body, review or timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CensusPr {
    pub repo: RepoRecord,
    pub number: u64,
    pub node_id: String,
    pub url: String,
    pub state: PrState,
    pub is_draft: bool,
    pub created_at_ms: i64,
    pub merged_at_ms: Option<i64>,
    pub closed_at_ms: Option<i64>,
    /// Host text. `None`: GitHub gave none (a deleted fork's branch).
    pub head_ref: Option<String>,
    pub base_ref: Option<String>,
    /// 40 or 64 lower-case hex digits; anything else is `None`.
    pub merge_oid: Option<String>,
    /// The label names, host text.
    pub labels: Vec<String>,
    /// `labels` holds every label: none was hidden and GitHub listed them
    /// all. Else a label filter cannot say that the row lacks a label.
    pub labels_whole: bool,
}

/// One page of a census search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CensusPage {
    pub prs: Vec<CensusPr>,
    /// GitHub's `issueCount` for the whole query.
    pub count: u64,
    /// Rows GitHub listed as `null`: hidden from this token (an
    /// organization's SAML or IP rule).
    pub hidden: u64,
    /// The cursor of the next page.
    pub next: Option<String>,
}

/// What one search read over the whole window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindRead {
    pub kind: Kind,
    /// The sum of each slice's `issueCount`.
    pub total: u64,
    pub hidden: u64,
    /// Each PR once.
    pub prs: Vec<CensusPr>,
}

impl KindRead {
    /// The rows equal GitHub's count, and none is hidden.
    pub fn complete(&self) -> bool {
        self.hidden == 0 && self.prs.len() as u64 == self.total
    }
}

/// A whole census, as one read gave it. It is stored only whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Census {
    pub days: u32,
    pub from_ms: i64,
    pub to_ms: i64,
    /// When the read started (gic's clock).
    pub read_at_ms: i64,
    pub kinds: Vec<KindRead>,
}

/// The window of `days` that ends at `now_ms`, in whole seconds: GitHub's
/// date ranges are inclusive and count in seconds.
pub fn window(days: u32, now_ms: i64) -> (i64, i64) {
    let to = now_ms.div_euclid(1_000) * 1_000;
    (to - i64::from(days) * DAY_MS, to)
}

/// `7d`, `30d` or `90d` as days.
pub fn parse_since(text: &str) -> std::result::Result<u32, String> {
    let days = text
        .strip_suffix('d')
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|d| SINCE_DAYS.contains(d));
    days.ok_or_else(|| "use 7d, 30d or 90d".to_owned())
}

/// Read the census of the `days` that end at `now_ms`: each search over
/// the whole window, a slice that holds more than the search lists in
/// halves. A failed page fails the read: nothing of it is stored.
pub async fn read<P: crate::provider::Provider>(
    provider: &P,
    days: u32,
    now_ms: i64,
) -> Result<Census> {
    read_with(
        |kind, a, b, after| provider.census_page(kind, a, b, after),
        days,
        now_ms,
    )
    .await
}

/// `read`, with the page read as a function (tests pass their own).
pub(crate) async fn read_with<F, Fut>(page: F, days: u32, now_ms: i64) -> Result<Census>
where
    F: Fn(Kind, i64, i64, Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<CensusPage>>,
{
    let (from_ms, to_ms) = window(days, now_ms);
    let mut kinds = Vec::new();
    for kind in Kind::ALL {
        // Still open, opened before the window: from the start of time to
        // the second before it.
        let (a, b) = match kind {
            Kind::OpenBefore => (0, from_ms - 1_000),
            _ => (from_ms, to_ms),
        };
        kinds.push(read_kind(&page, kind, a, b).await?);
    }
    Ok(Census {
        days,
        from_ms,
        to_ms,
        read_at_ms: now_ms,
        kinds,
    })
}

async fn read_kind<F, Fut>(page: &F, kind: Kind, from_ms: i64, to_ms: i64) -> Result<KindRead>
where
    F: Fn(Kind, i64, i64, Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<CensusPage>>,
{
    let mut read = KindRead {
        kind,
        total: 0,
        hidden: 0,
        prs: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    // Newest slice first; both ends are inclusive, in whole seconds.
    let mut todo = vec![(from_ms, to_ms)];
    while let Some((a, b)) = todo.pop() {
        let first = page(kind, a, b, None).await?;
        if first.count > SEARCH_CAP && b - a > MIN_SLICE_MS {
            let mid = a + (b - a) / 2_000 * 1_000;
            todo.push((a, mid - 1_000));
            todo.push((mid, b));
            continue;
        }
        read.total += first.count;
        // GitHub's search gives at most `SEARCH_CAP` rows, so at most
        // `MAX_PAGES` pages: a host that sends `next` past that is broken,
        // and the read stops (#925). The count then stays above the rows,
        // so the search reads as not complete.
        let mut pages = 0;
        let mut next = Some(first);
        while let Some(p) = next.take() {
            pages += 1;
            read.hidden += p.hidden;
            for pr in p.prs {
                if seen.insert((pr.repo.db_id, pr.number)) {
                    read.prs.push(pr);
                }
            }
            if let Some(after) = p.next.filter(|_| pages < MAX_PAGES) {
                next = Some(page(kind, a, b, Some(after)).await?);
            }
        }
    }
    Ok(read)
}

/// `gic shipped --sync`: read the census of `days` from the host and
/// store it whole. A stored rate limit sends nothing; a limit the read
/// meets holds the account; a failed read keeps the stored census.
pub async fn sync<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    days: u32,
    clock: crate::session::Clock,
) -> Result<()> {
    crate::events::not_held(cache, clock).await?;
    let census = match read(provider, days, clock()).await {
        Ok(c) => c,
        Err(e) => {
            crate::events::hold_rate_limit(cache, &e, clock).await;
            return Err(e);
        }
    };
    tracing::info!(
        complete = census.kinds.iter().all(KindRead::complete),
        "the census of my PRs read for a command"
    );
    cache.record_census(census).await
}

/// How each search of a stored census ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    pub kind: Kind,
    pub total: u64,
    pub read: u64,
    pub hidden: u64,
}

impl Search {
    pub fn complete(&self) -> bool {
        self.hidden == 0 && self.read == self.total
    }
}

/// Which searches listed a PR.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Listed {
    pub merged: bool,
    pub closed: bool,
    pub created: bool,
    pub open_before: bool,
}

/// A stored census row, with where it stands now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: PrId,
    pub pr: CensusPr,
    pub listed: Listed,
    /// For a merged PR, from its landing; for an open one, from its
    /// stored row and detail; for one closed without a merge, `closed`.
    /// `None`: not known, an open PR gic holds no row of (`not_held`).
    pub standing: Option<Standing>,
    /// A merged PR's landing does not place its release (the placement's
    /// unknown reasons: not placed, a revert of a revert, …), whatever
    /// its track says. Then whether a release holds it is not known.
    pub release_unknown: bool,
    /// The title of the PR gic holds, for the Shipped tab (host text).
    /// `None`: gic holds no row of it; the census does not read titles.
    pub title: Option<String>,
    /// The stored row of an open PR, which `standing` rests on: its review
    /// says whether it is approved, as Following says it. `None`: merged,
    /// closed, or gic holds no open row of it.
    pub open_row: Option<Box<crate::cache::PrSummary>>,
}

/// Whether a merged PR's landing leaves its release not known: its tip's
/// placement says so, among the stable releases (#904). The one rule for
/// `Row::release_unknown`.
pub fn release_unknown(landing: &crate::landed::PrLanding) -> bool {
    landing
        .commits
        .first()
        .is_some_and(|tip| tip.stable_placement().unknown().is_some())
}

/// A stored census, as the read of the cache gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub days: u32,
    pub from_ms: i64,
    pub to_ms: i64,
    pub read_at_ms: i64,
    /// The token's scopes as GitHub gave them, comma-joined; empty when it
    /// named none (a fine-grained token, an app's user token or a classic
    /// token with no scope: which one is not known). What the searches
    /// could see.
    pub scopes: String,
    pub searches: Vec<Search>,
    pub rows: Vec<Row>,
}

impl Stored {
    pub fn search(&self, kind: Kind) -> Option<&Search> {
        self.searches.iter().find(|s| s.kind == kind)
    }

    /// The census of this many days, or why the cache cannot answer.
    pub fn of_days(stored: Option<Self>, days: u32) -> Result<Self> {
        match stored {
            Some(s) if s.days == days => Ok(s),
            Some(s) => Err(Error::not_cached(format!(
                "my PRs of the last {days} days (the cache holds the last {} days)",
                s.days
            ))),
            None => Err(Error::not_cached(format!("my PRs of the last {days} days"))),
        }
    }
}

/// Which rows count: by repo, head branch prefix, or label. Agents use
/// these to tell their own PRs apart; gic never guesses who typed the
/// code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// `owner/name`, any case.
    pub repo: Option<String>,
    /// The start of the head branch's name, as typed.
    pub head_prefix: Option<String>,
    /// A label's name, any case.
    pub label: Option<String>,
    /// Leave out PRs of private repos (`--public`).
    pub public: bool,
}

impl Filter {
    /// Whether the row passes. `None`: not known. A row with no head
    /// branch name is not known to start with a prefix, and a row whose
    /// labels were not read whole is not known to lack a label: such a
    /// row is in no count, and `meta.filter.not_known` counts it.
    pub fn holds(&self, pr: &CensusPr) -> Option<bool> {
        let repo = (self.repo.as_deref())
            .is_none_or(|r| r.eq_ignore_ascii_case(&pr.repo.full_name))
            && !(self.public && pr.repo.is_private);
        let head = match (self.head_prefix.as_deref(), pr.head_ref.as_deref()) {
            (None, _) => Some(true),
            (Some(p), Some(h)) => Some(h.starts_with(p)),
            (Some(_), None) => None,
        };
        let label = match self.label.as_deref() {
            None => Some(true),
            Some(l) if pr.labels.iter().any(|n| n.eq_ignore_ascii_case(l)) => Some(true),
            Some(_) if pr.labels_whole => Some(false),
            Some(_) => None,
        };
        // A known miss decides; else a part not known leaves it not known.
        match (repo, head, label) {
            (false, _, _) | (_, Some(false), _) | (_, _, Some(false)) => Some(false),
            (true, Some(true), Some(true)) => Some(true),
            _ => None,
        }
    }
}

/// The counts, in the order they are said. Each count keeps its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Word {
    /// Listed by the created search.
    Opened,
    /// Listed by the merged search. It is the sum of `Released`,
    /// `Prereleased`, `NotSeenInRelease`, `MergedElsewhere` and
    /// `ReleaseNotKnown`.
    Merged,
    /// Merged, and a stable release holds it (#904); in a repo that has
    /// only ever published prereleases, a prerelease does (#949).
    Released,
    /// Merged, and a stored commit reverts it.
    Reverted,
    /// Merged, released or with no release to wait for, and whether a
    /// commit reverted it later is not known.
    RevertNotKnown,
    /// Merged into the default branch, CI settled, and no release holds
    /// it: not seen in a release (or the repo makes none).
    NotSeenInRelease,
    /// Merged into a branch that is not the default.
    MergedElsewhere,
    /// Merged, and whether a release holds it is not known: the repo is
    /// not in my world, not read, its CI on main has not settled, or its
    /// landing does not place its release. This follows the standing: a
    /// landing with no release yet whose revert is not known
    /// (`RevertNotKnown` with `NotYet`) counts here too, though no
    /// release holds it yet. That under-claims, never over-claims.
    ReleaseNotKnown,
    /// Listed by the closed search: closed without a merge.
    Closed,
    /// Listed by the created search, and open.
    Open,
    /// Open, not a draft, and off its path for a reason that is mine to
    /// act on: failing checks, changes requested, a conflict, or it left
    /// the merge queue.
    WaitingOnYou,
    /// Open, not a draft, and whether it waits on me is not known (also
    /// when its facts are old).
    WaitingNotKnown,
    /// Listed by the open-before search: still open, opened before the
    /// window.
    OpenBefore,
    /// `WaitingOnYou`, of `OpenBefore`.
    WaitingOnYouBefore,
    /// `WaitingNotKnown`, of `OpenBefore`.
    WaitingNotKnownBefore,
    /// Merged, and a prerelease holds it, no stable release yet (#904):
    /// never in a repo of prereleases only, where that is `Released`
    /// (#949). Old Landed facts make it `ReleaseNotKnown`, as "not seen
    /// in a release": a stable release since the read is not seen yet.
    /// Last in the order (review of #924).
    Prereleased,
}

impl Word {
    pub const ALL: [Self; 16] = [
        Self::Opened,
        Self::Merged,
        Self::Released,
        Self::Reverted,
        Self::RevertNotKnown,
        Self::NotSeenInRelease,
        Self::MergedElsewhere,
        Self::ReleaseNotKnown,
        Self::Closed,
        Self::Open,
        Self::WaitingOnYou,
        Self::WaitingNotKnown,
        Self::OpenBefore,
        Self::WaitingOnYouBefore,
        Self::WaitingNotKnownBefore,
        // Last: JSON is additive only, and a consumer may read the
        // counts by place (review of #924).
        Self::Prereleased,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Merged => "merged",
            Self::Released => "released",
            Self::Prereleased => "prereleased",
            Self::Reverted => "reverted",
            Self::RevertNotKnown => "revert_not_known",
            Self::NotSeenInRelease => "not_seen_in_release",
            Self::MergedElsewhere => "merged_elsewhere",
            Self::ReleaseNotKnown => "release_not_known",
            Self::Closed => "closed",
            Self::Open => "open",
            Self::WaitingOnYou => "waiting_on_you",
            Self::WaitingNotKnown => "waiting_not_known",
            Self::OpenBefore => "open_before",
            Self::WaitingOnYouBefore => "waiting_on_you_before",
            Self::WaitingNotKnownBefore => "waiting_not_known_before",
        }
    }

    /// The search whose rows this count is of: the count is complete when
    /// that search is.
    pub fn search(self) -> Kind {
        match self {
            Self::Opened | Self::Open | Self::WaitingOnYou | Self::WaitingNotKnown => Kind::Created,
            Self::Closed => Kind::Closed,
            Self::Merged
            | Self::Released
            | Self::Prereleased
            | Self::Reverted
            | Self::RevertNotKnown
            | Self::NotSeenInRelease
            | Self::MergedElsewhere
            | Self::ReleaseNotKnown => Kind::Merged,
            Self::OpenBefore | Self::WaitingOnYouBefore | Self::WaitingNotKnownBefore => {
                Kind::OpenBefore
            }
        }
    }
}

/// The counts a row is in.
pub fn words(row: &Row) -> Vec<Word> {
    let mut out = Vec::new();
    if row.listed.created {
        out.push(Word::Opened);
    }
    if row.listed.merged {
        out.push(Word::Merged);
        out.extend(merged_words(row.standing.as_ref(), row.release_unknown));
    }
    if row.listed.closed {
        out.push(Word::Closed);
    }
    let open = row.pr.state == PrState::Open;
    if row.listed.created && open {
        out.push(Word::Open);
        out.extend(waits(row).map(|known| match known {
            true => Word::WaitingOnYou,
            false => Word::WaitingNotKnown,
        }));
    }
    if row.listed.open_before && open {
        out.push(Word::OpenBefore);
        out.extend(waits(row).map(|known| match known {
            true => Word::WaitingOnYouBefore,
            false => Word::WaitingNotKnownBefore,
        }));
    }
    out
}

/// Whether an open PR waits on me: `Some(true)` it does, `Some(false)`
/// not known, `None` it does not. A draft never does: its author marked
/// it not ready. Old facts say nothing of now: not known.
fn waits(row: &Row) -> Option<bool> {
    if row.pr.is_draft {
        return None;
    }
    let Some(s) = row.standing.as_ref() else {
        return Some(false);
    };
    if s.old_ms.is_some() {
        return Some(false);
    }
    match &s.track {
        Track::Off(
            Off::ChecksFail(_) | Off::ChangesRequested | Off::Conflict | Off::LeftQueue(_),
        ) => Some(true),
        // On its path, or held by others (auto-merge waits on a blocker):
        // it does not wait on me.
        Track::On | Track::Off(_) => None,
        Track::Unknown(_) => Some(false),
    }
}

/// What came of a merged PR: one of the five parts of `Merged`, and
/// whether it was reverted. A release is known only where the standing
/// names one; else a landing that does not place the release
/// (`release_unknown`) makes it not known, whatever the track says (a
/// failing CI on main comes before the placement in the track).
fn merged_words(standing: Option<&Standing>, release_unknown: bool) -> Vec<Word> {
    let Some(s) = standing else {
        return vec![Word::ReleaseNotKnown];
    };
    let part = match (s.stage, &s.track) {
        (Stage::Released, _) => Word::Released,
        (Stage::MergedElsewhere, _) => Word::MergedElsewhere,
        _ if release_unknown => Word::ReleaseNotKnown,
        // A revert is known, and what came of it is not.
        (
            Stage::Unreleased | Stage::Landed | Stage::Prereleased,
            Track::Unknown(Unknown::ReleaseNotKnown),
        ) => Word::ReleaseNotKnown,
        // Old Landed facts (review of #854): a release since the read is
        // not seen yet, so "not seen in a release" is not known now. A
        // release that holds it stays released: it does not go away.
        (Stage::Unreleased | Stage::Landed | Stage::Prereleased, _) if s.old_ms.is_some() => {
            Word::ReleaseNotKnown
        }
        // In a prerelease, and no stable release holds it yet (#904). In
        // a repo of prereleases only the standing is `Released` (#949).
        (Stage::Prereleased, _) => Word::Prereleased,
        (Stage::Unreleased | Stage::Landed, _) => Word::NotSeenInRelease,
        _ => Word::ReleaseNotKnown,
    };
    let mut out = vec![part];
    match &s.track {
        Track::Off(Off::Reverted(_)) => out.push(Word::Reverted),
        // The branch lost its commit (#902): what came of its change on
        // the branch is not known, a revert too.
        Track::Unknown(Unknown::RevertNotKnown | Unknown::Rewritten) => {
            out.push(Word::RevertNotKnown)
        }
        _ => {}
    }
    out
}

/// Where a row shows in the Shipped tab: one outcome each, so the
/// groups add up to the rows. The order is the tab's.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Outcome {
    /// Merged, and this release holds it (`released`): by repo and tag.
    /// The tag is `None` when the standing names none. `pre`: the tag is
    /// a prerelease of a repo that publishes only prereleases (#949).
    Released {
        repo: String,
        tag: Option<String>,
        pre: bool,
    },
    /// In a prerelease, no stable release yet (#904).
    Prereleased {
        repo: String,
        tag: Option<String>,
    },
    NotSeenInRelease,
    MergedElsewhere,
    ReleaseNotKnown,
    /// Open, and it waits on me (of the window or from before it).
    WaitsOnYou,
    /// Open, and whether it waits on me is not known.
    WaitsNotKnown,
    /// Open, and it does not wait on me (drafts too).
    Open,
    /// Closed without a merge.
    Closed,
    /// Listed only as opened: no count of an outcome holds it (a search
    /// that did not read every row).
    OnlyOpened,
}

impl Outcome {
    /// The words of its group's head.
    pub fn words(&self) -> String {
        let tag = |t: &Option<String>| t.as_deref().map_or("?".into(), crate::text::clean);
        match self {
            Self::Released { repo, tag: t, pre } => format!(
                "released in {}{} \u{b7} {}",
                tag(t),
                if *pre { " (pre)" } else { "" },
                crate::text::clean(repo)
            ),
            Self::Prereleased { repo, tag: t } => format!(
                "in a prerelease, no stable yet: {} \u{b7} {}",
                tag(t),
                crate::text::clean(repo)
            ),
            Self::NotSeenInRelease => "not seen in a release".into(),
            Self::MergedElsewhere => "merged into another branch".into(),
            Self::ReleaseNotKnown => "merged, release not known".into(),
            Self::WaitsOnYou => "open, waits on you".into(),
            Self::WaitsNotKnown => "open, whether it waits on you is not known".into(),
            Self::Open => "open".into(),
            Self::Closed => "closed without a merge".into(),
            Self::OnlyOpened => "opened, outcome not read".into(),
        }
    }

    /// Where a row shows: the part of `merged` it is in, else its wait,
    /// else its state's count.
    pub fn of(row: &Row) -> Self {
        let words = words(row);
        let has = |w| words.contains(&w);
        let repo = || row.pr.repo.full_name.clone();
        let s = row.standing.as_ref();
        if has(Word::Released) {
            let tag = s.and_then(|s| s.release.clone());
            let pre = s.is_some_and(Standing::pre_release);
            return Self::Released {
                repo: repo(),
                tag,
                pre,
            };
        }
        if has(Word::Prereleased) {
            let tag = s.and_then(|s| s.prerelease.as_ref().map(|p| p.name.clone()));
            return Self::Prereleased { repo: repo(), tag };
        }
        let order = [
            (Word::NotSeenInRelease, Self::NotSeenInRelease),
            (Word::MergedElsewhere, Self::MergedElsewhere),
            (Word::ReleaseNotKnown, Self::ReleaseNotKnown),
            (Word::WaitingOnYou, Self::WaitsOnYou),
            (Word::WaitingOnYouBefore, Self::WaitsOnYou),
            (Word::WaitingNotKnown, Self::WaitsNotKnown),
            (Word::WaitingNotKnownBefore, Self::WaitsNotKnown),
            (Word::Open, Self::Open),
            (Word::OpenBefore, Self::Open),
            (Word::Closed, Self::Closed),
        ];
        (order.into_iter())
            .find(|(w, _)| has(*w))
            .map_or(Self::OnlyOpened, |(_, o)| o)
    }

    /// The filter word (`is:`) of the count it is in, for the tab's `f`.
    pub fn is(&self) -> &'static str {
        match self {
            Self::Released { .. } => "released",
            Self::Prereleased { .. } => "prereleased",
            Self::NotSeenInRelease => "not-seen-in-release",
            Self::MergedElsewhere => "merged-elsewhere",
            Self::ReleaseNotKnown => "release-not-known",
            Self::WaitsOnYou => "waiting-on-you",
            Self::WaitsNotKnown => "waiting-not-known",
            Self::Open => "open",
            Self::Closed => "closed",
            Self::OnlyOpened => "opened",
        }
    }
}

/// When a row was merged, closed, else opened: the order of rows whose
/// standing says no time, or the same one (a release's).
fn age_ms(row: &Row) -> i64 {
    (row.pr.merged_at_ms)
        .or(row.pr.closed_at_ms)
        .unwrap_or(row.pr.created_at_ms)
}

/// Rows by outcome, in the tab's order; the newest first in each, by the
/// time the tab shows (`Standing::since_ms`; not known is last),
/// then by `age_ms`, repo and number. Each row is in one group. `T` names a row for the
/// caller (its index, or the row).
pub fn groups<'a, T: Copy>(rows: &[(T, &'a Row)]) -> Vec<(Outcome, Vec<T>)> {
    let mut by: std::collections::BTreeMap<Outcome, Vec<(T, &'a Row)>> = Default::default();
    for &(t, row) in rows {
        by.entry(Outcome::of(row)).or_default().push((t, row));
    }
    (by.into_iter())
        .map(|(outcome, mut rows)| {
            let since = |r: &Row| r.standing.as_ref().and_then(|s| s.since_ms);
            rows.sort_by_key(|(_, r)| {
                let newest = std::cmp::Reverse((since(r), age_ms(r)));
                (newest, r.pr.repo.db_id, r.pr.number)
            });
            (outcome, rows.into_iter().map(|(t, _)| t).collect())
        })
        .collect()
}

/// Each count with its rows, in `Word::ALL`'s order.
pub fn counts<'a>(rows: &[&'a Row]) -> Vec<(Word, Vec<&'a Row>)> {
    let mut out: Vec<(Word, Vec<&Row>)> = Word::ALL.iter().map(|w| (*w, Vec::new())).collect();
    for row in rows {
        for w in words(row) {
            if let Some((_, list)) = out.iter_mut().find(|(x, _)| *x == w) {
                list.push(row);
            }
        }
    }
    out
}

/// The rows a filter keeps, and how complete each count of them is: the
/// one selection the records, `--format md` and `--receipt` read.
pub struct View<'a> {
    pub stored: &'a Stored,
    /// The rows that pass, in the stored order (newest opened first).
    pub rows: Vec<&'a Row>,
    /// Rows the filter cannot decide (`Filter::holds` is `None`).
    pub not_known: u64,
    /// The searches that listed such a row: their counts are floors.
    undecided: std::collections::HashSet<Kind>,
    /// The filter it passed: the texts to share say it.
    pub filter: Filter,
}

impl<'a> View<'a> {
    pub fn of(stored: &'a Stored, filter: &Filter) -> Self {
        let rows = (stored.rows.iter())
            .filter(|row| filter.holds(&row.pr) == Some(true))
            .collect();
        let open: Vec<&Row> = (stored.rows.iter())
            .filter(|row| filter.holds(&row.pr).is_none())
            .collect();
        let undecided = (open.iter())
            .flat_map(|row| {
                let l = row.listed;
                [
                    (l.merged, Kind::Merged),
                    (l.closed, Kind::Closed),
                    (l.created, Kind::Created),
                    (l.open_before, Kind::OpenBefore),
                ]
                .into_iter()
                .filter(|(listed, _)| *listed)
                .map(|(_, k)| k)
            })
            .collect();
        Self {
            stored,
            rows,
            not_known: open.len() as u64,
            undecided,
            filter: filter.clone(),
        }
    }

    /// A count of this search is complete: the search is, and the filter
    /// left none of its rows out as not known. Else the count is a floor.
    pub fn complete(&self, kind: Kind) -> bool {
        self.stored.search(kind).is_some_and(Search::complete) && !self.undecided.contains(&kind)
    }

    pub fn counts(&self) -> Vec<(Word, Vec<&'a Row>)> {
        counts(&self.rows)
    }
}

/// Fields of `shipped` records that hold host text.
pub const UNTRUSTED: &[&str] = &[
    "repo", "head_ref", "base_ref", "labels", "release", "filter", "url", "prs",
    // A prerelease's tag.
    "standing",
];

/// The records of `gic shipped`: meta, each count with its rows, each PR
/// that passes the filter, end.
pub fn records(
    stored: &Stored,
    filter: &Filter,
    account: &str,
    now_ms: i64,
    vis: &crate::records::Visibility,
) -> Vec<serde_json::Value> {
    use crate::records::{self as r, OrUnknown, ShippedRecord, Trust, value};
    use crate::text::clean;
    let view = View::of(stored, filter);
    let rows = &view.rows;
    let not_known = view.not_known;
    let scopes: Vec<String> = (stored.scopes.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(clean)
        .collect();
    let trust_of = |row: &Row| vis.host_text([row.pr.repo.full_name.as_str()]);
    // A PR's link is built from the account's host, the repo and the
    // number (`web::url`), never printed as the host sent it: a host's URL
    // could hold control characters or name another site (#925). A repo
    // name that does not pass the check keeps the host's URL, cleaned.
    let host = (account.rsplit_once('@'))
        .and_then(|(_, h)| gic_proto::Host::parse(h).ok())
        .unwrap_or_else(gic_proto::Host::github_com);
    let link = |row: &Row| {
        let page = crate::web::Page::Pr {
            repo: row.pr.repo.full_name.clone(),
            number: row.pr.number,
            files: false,
        };
        crate::web::url(&page, &host).unwrap_or_else(|| clean(&row.pr.url))
    };
    let complete = |kind| view.complete(kind);
    let mut out = vec![value(ShippedRecord::Meta(Box::new(r::ShippedMeta {
        schema: crate::agent::SCHEMA,
        command: "shipped",
        account: account.to_owned(),
        read_at_ms: now_ms,
        census_read_at_ms: stored.read_at_ms,
        since_days: stored.days,
        from_ms: stored.from_ms,
        to_ms: stored.to_ms,
        filter: r::ShippedFilter {
            repo: filter.repo.as_deref().map(clean),
            head_prefix: filter.head_prefix.as_deref().map(clean),
            label: filter.label.as_deref().map(clean),
            public: filter.public,
            not_known,
        },
        // No scopes is no proof of a fine-grained token: a classic token
        // with no scopes and a GitHub App's user token send none too.
        reach: r::ShippedReach {
            token: if scopes.is_empty() {
                "unknown"
            } else {
                "classic"
            },
            private_repos: if scopes.is_empty() {
                OrUnknown::UNKNOWN
            } else {
                OrUnknown::Known(scopes.iter().any(|s| s == "repo"))
            },
            scopes,
        },
        searches: Kind::ALL
            .iter()
            .map(|k| {
                let s = stored.search(*k);
                r::ShippedSearch {
                    search: k.as_str(),
                    complete: s.is_some_and(Search::complete),
                    read: s.map_or(0, |s| s.read),
                    total: s.map_or(0, |s| s.total),
                    hidden: s.map_or(0, |s| s.hidden),
                }
            })
            .collect(),
        untrusted_fields: UNTRUSTED,
        trust: Trust::strictest(rows.iter().map(|row| trust_of(row))),
    })))];
    for (word, list) in view.counts() {
        out.push(value(ShippedRecord::Count(r::ShippedCount {
            word: word.as_str(),
            count: list.len() as u64,
            complete: complete(word.search()),
            prs: list.iter().map(|row| link(row)).collect(),
        })));
    }
    for row in rows {
        let pr = &row.pr;
        out.push(value(ShippedRecord::Pr(Box::new(r::ShippedPr {
            id: row.id.to_string(),
            url: link(row),
            repo: clean(&pr.repo.full_name),
            number: pr.number,
            state: match pr.state {
                PrState::Open => "open",
                PrState::Closed => "closed",
                PrState::Merged => "merged",
            },
            draft: pr.is_draft,
            created_at_ms: pr.created_at_ms,
            merged_at_ms: pr.merged_at_ms,
            closed_at_ms: pr.closed_at_ms,
            head_ref: pr.head_ref.as_deref().map(clean),
            base_ref: pr.base_ref.as_deref().map(clean),
            merge_commit: pr.merge_oid.clone(),
            labels: pr.labels.iter().map(|l| clean(l)).collect(),
            labels_whole: pr.labels_whole,
            standing_unknown: row.standing.is_none().then_some("not_held"),
            standing: match &row.standing {
                Some(s) => OrUnknown::Known(crate::agent::standing_record_of(
                    s,
                    // Shipped does not read when main CI is usually done:
                    // `not_read` at that stage, left out at the others.
                    match s.stage {
                        crate::standing::Stage::MainCi => {
                            (Some(OrUnknown::UNKNOWN), Some(Some("not_read")))
                        }
                        _ => (None, None),
                    },
                )),
                None => OrUnknown::UNKNOWN,
            },
            counts: words(row).into_iter().map(Word::as_str).collect(),
            trust: trust_of(row),
        }))));
    }
    out.push(value(ShippedRecord::End(r::ShippedEnd {
        prs: rows.len() as u64,
        complete: Kind::ALL.into_iter().all(complete),
    })));
    out
}

pub mod text;

#[cfg(test)]
mod tests;
