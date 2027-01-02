//! `:next` (NEX-64, founder's decisions of 2026-09-26 and 2026-09-30):
//! the PRs that wait on me, one row per PR, each with its reasons.
//!
//! Derived from stored facts only, never from notifications. Three
//! built-in searches feed it; a reason that gic cannot know stays out,
//! and the queue counts what it could not tell. Order, others first:
//! review requested; re-review; mine with changes requested or failing
//! CI, or my unsent review on any PR (#676); mine blocked by something I
//! can act on; review threads that wait on my reply (NEX-343), or a
//! comment that asks me since my last word (NEX-372); mine ready to
//! merge or in the merge queue. A PR I follow that is off track after its
//! merge, or left the merge queue, is a row too (NEX-438). A PR
//! of mine that waits only on others (reviews to come, checks that run)
//! is not in the queue. The rows show in lanes (`Lane`); within a lane,
//! the order of `derive` (NEX-341).

use crate::cache::{PrDetailView, PrDetailsView, PrSummary, SyncStatus};

pub mod asks;
pub mod issues;
use crate::merge::{Blocker, QueueEntry, Verdict};
use crate::review::{Opinions, ReviewNow};
use crate::session::Section;
use crate::standing::{MainCi, Off, Stage, Standing, Track};
use gic_proto::{CiState, ReviewDecision};
pub use issues::{IssueRow, IssueSource, IssueUnknown};

/// Merge facts older than this are marked stale, even outside the TUI.
pub const STALE_MS: i64 = 5 * 60 * 1000;

/// Most details a `:next` sync reads: my open PRs, 1 point each.
pub const DETAILS: usize = 30;

/// Which PR details a sync of `:next` reads, after its searches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Details {
    /// The searches alone: what alerts need (NEX-132).
    None,
    /// The view is open and refreshes itself: the details that can have
    /// changed (`Cache::details_due`). It read all of them every 30 s,
    /// 5,000 to 7,000 points an hour of the token's 5,000 (#1018).
    Due,
    /// The user or a command asked: every one.
    All,
}

/// A detail with nothing new in the searches is read again after this
/// long: a resolved thread and a base that moved do not change a PR's
/// update time. Under `STALE_MS`, so an open view's merge facts do not
/// become stale.
pub const DETAIL_EVERY: std::time::Duration = std::time::Duration::from_secs(4 * 60);

/// Most details of others' PRs I reviewed or commented on that a `:next`
/// sync reads for their threads (NEX-343) and words (NEX-372), 1 point
/// each: only PRs that changed since their last read, with a thread that
/// waits on me, or with no reviews' text stored.
pub const REVIEWED_DETAILS: usize = 20;

/// A PR that waits on my review and had no activity for this long is
/// stale (NEX-341, founder 2026-11-10): it goes to its lane's end.
pub const STALE_REQUEST_MS: i64 = 14 * 24 * 60 * 60 * 1000;

/// The built-in searches, by role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// PRs that ask for my review (me or one of my teams).
    ReviewRequested,
    /// My open PRs.
    Mine,
    /// Others' open PRs I reviewed or commented on (NEX-372): new
    /// commits ask for a re-review, and their threads and comments can
    /// wait on me. One search, not two; but it reads every page (1 point
    /// for each 25 PRs), so its cost grows with the union. It needs
    /// GitHub's advanced search (GHES 3.19 and later).
    Reviewed,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::ReviewRequested, Source::Mine, Source::Reviewed];

    /// The search, as a section. A configured section with the same
    /// query has the same key and shares its rows.
    pub fn section(self) -> Section {
        let (title, query) = match self {
            Source::ReviewRequested => (
                "Next: review requested",
                "is:pr is:open review-requested:@me archived:false",
            ),
            Source::Mine => ("Next: mine", "is:pr is:open author:@me archived:false"),
            Source::Reviewed => (
                "Next: reviewed or commented by me",
                "is:pr is:open (commenter:@me OR reviewed-by:@me) -author:@me archived:false",
            ),
        };
        Section::new(title, query).expect("a valid built-in section")
    }
}

/// `:next`'s sync, for the TUI and `gic next --sync`: the three built-in
/// searches, then the details of my PRs (at most `DETAILS`), so their
/// merge facts are fresh. A failed search stops the sync with its error,
/// except the search for others' PRs (NEX-372): its failure is stored
/// with its section and the sync goes on, unless it stops every request;
/// and so does a rate limit or a refused token during the details: every
/// next request would fail too (NEX-126). Another failed detail is logged;
/// its PR keeps its stored facts, which then show their age.
/// A stored rate limit, this process's or another's, stops the sync
/// before it asks the host; a rate limit it meets is stored for every
/// process, also one a detail met (NEX-350).
pub async fn sync<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    configured: &[String],
    clock: crate::session::Clock,
    details: Details,
) -> crate::Result<()> {
    sync_rest(provider, cache, configured, &[], clock, details).await
}

/// [`sync`] without the searches in `done`, which this run just read as
/// sections (`gic sync`).
pub async fn sync_rest<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    configured: &[String],
    done: &[String],
    clock: crate::session::Clock,
    details: Details,
) -> crate::Result<()> {
    if let Some(e) = crate::events::rate_limit_held(cache, clock).await? {
        return Err(e);
    }
    let result = searches_and_details(provider, cache, configured, done, clock, details).await;
    if let Err(e) = &result {
        crate::events::hold_rate_limit(cache, e, clock).await;
    }
    result
}

async fn searches_and_details<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    configured: &[String],
    done: &[String],
    clock: crate::session::Clock,
    details: Details,
) -> crate::Result<()> {
    for source in Source::ALL {
        if done.contains(&source.section().key) {
            continue;
        }
        let synced =
            crate::session::sync_section(provider, cache, &source.section(), configured, clock, 0)
                .await;
        match synced {
            Ok(()) => {}
            // The search for others' PRs stands apart (NEX-372): a host
            // without GitHub's advanced search refuses it every round
            // (GHES 3.18 and older). `sync_section` stored the failure
            // with its section; the other searches and the details go on.
            Err(f) if source == Source::Reviewed && !f.error.stops_all() => {
                tracing::warn!(
                    code = f.error.code().as_str(),
                    "next: the search for PRs you reviewed or commented on failed: {}",
                    f.error.log_text()
                );
            }
            Err(f) => return Err(f.error),
        }
    }
    // Alerts read only the searches (NEX-132): 3 points a round, a point
    // for each 25 review requests, changes since my review or issue links
    // due (NEX-261), at most 3 each, and one for each 10 heads due for the
    // approval check (#658), at most 30 a search.
    if details == Details::None {
        return Ok(());
    }
    // An open view leaves a tenth of the token's budget for the user's
    // own reads and the token's other tools, as prefetch does (#459).
    if details == Details::Due
        && provider
            .graphql_budget()
            .is_some_and(|b| !b.allows_background(clock()))
    {
        tracing::info!("next: no details read, the GraphQL budget is low");
        return Ok(());
    }
    // Only what the detail reads use (#963): the session's read after the
    // sync reads all of `:next` again, and draws it.
    let inputs = cache.next_sync_inputs(crate::session::LIST_LIMIT).await?;
    let reviewed = replies_to_read(&inputs, cache.login());
    let mut read: Vec<&PrSummary> = inputs.mine.iter().take(DETAILS).collect();
    let mut threads: Vec<&PrSummary> = reviewed.iter().take(REVIEWED_DETAILS).copied().collect();
    if details == Details::Due {
        let ids = read.iter().chain(&threads).map(|p| p.id.clone()).collect();
        let due = cache.details_due(ids, clock()).await?;
        read.retain(|p| due.contains(&p.id));
        threads.retain(|p| due.contains(&p.id));
    }
    for pr in &read {
        let target = crate::grammar::PrTarget::Id(pr.id.clone());
        match crate::agent::fetch_pr(provider, cache, &target, clock).await {
            Ok(_) => {}
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "next: a detail failed: {}",
                e.log_text()
            ),
        }
    }
    // Others' PRs I reviewed or commented on: their threads, for replies
    // that wait on me (NEX-343), and their words (NEX-372).
    for pr in &threads {
        let read = crate::agent::read_pr(
            provider,
            cache,
            &pr.pr_ref.full_name,
            pr.pr_ref.number,
            clock,
        );
        match read.await {
            Ok(_) => {}
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "next: a reviewed PR's detail failed: {}",
                e.log_text()
            ),
        }
    }
    // YOUR ISSUES' reads stand apart (review of NEX-426): a failed issue
    // search is stored with its tab and shown with the lane; the PRs the
    // sync read stay a good sync. A rate limit is stored for the account.
    let issue_details = match sync_issues(provider, cache, clock).await {
        Ok(n) => n,
        Err(e) => {
            tracing::warn!(
                code = e.code().as_str(),
                "next: the issue reads failed: {}",
                e.log_text()
            );
            crate::events::hold_rate_limit(cache, &e, clock).await;
            0
        }
    };
    tracing::info!(
        mine = inputs.mine.len(),
        mine_read = read.len(),
        reviewed = reviewed.len(),
        reviewed_read = threads.len(),
        issue_details,
        "next synced"
    );
    Ok(())
}

/// YOUR ISSUES' reads (NEX-426): the two issue searches under the tabs'
/// schedule (a search another process reads, or one the budget or a
/// backoff holds, is skipped), then the detail of the mentioned issues
/// whose stored comments are not the newest (`ISSUE_DETAILS` at most).
/// A failed search is stored with its tab and the other still runs; the
/// first failure is returned after the details, unless an error stops
/// every request, which returns at once. A failed detail is logged and
/// keeps its stored facts. Returns how many details it read.
async fn sync_issues<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    clock: crate::session::Clock,
) -> crate::Result<usize> {
    // Each search alone: one that fails is stored with its tab and the
    // other still runs, unless the error stops every request.
    let mut failed = None;
    for source in IssueSource::ALL {
        let synced = crate::issues::sync_tab(
            provider,
            cache,
            &source.tab(),
            clock,
            0,
            crate::issues::Asked::default(),
            None,
        )
        .await;
        if let Err(f) = synced {
            if f.error.stops_all() {
                return Err(f.error);
            }
            failed = Some(f.error);
        }
    }
    // The issues alone (#963): no read of `:next`'s PRs.
    let issues = cache.next_issues(crate::session::LIST_LIMIT).await?;
    let ids: Vec<gic_proto::IssueId> = issues
        .details_to_read()
        .into_iter()
        .map(|i| i.id.clone())
        .collect();
    let mut read = 0;
    for id in ids {
        let target = crate::grammar::IssueTarget::Id(id);
        match crate::issue_records::read_issue(provider, cache, &target, clock).await {
            Ok(()) => read += 1,
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "next: an issue's detail failed: {}",
                e.log_text()
            ),
        }
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(read),
    }
}

/// Others' PRs I reviewed or commented on whose detail a sync reads
/// (NEX-343, NEX-372): no detail stored, a detail older than the PR's
/// last update, a detail with no digest of its words for me (read
/// before NEX-372, or for another login), stored threads that wait on
/// me, stored words that ask me, or a stored unsent review of mine
/// (#676). A resolve, a maintainer who hides the asking comment, or a
/// review I drop does not always move the update, so those are read
/// again; so the row's facts stay fresh. In the search's order.
pub fn replies_to_read<'a>(inputs: &'a Inputs, me: &str) -> Vec<&'a PrSummary> {
    let mine: std::collections::HashSet<_> = inputs.mine.iter().map(|p| &p.id).collect();
    inputs
        .reviewed
        .iter()
        .filter(|p| !mine.contains(&p.id))
        .filter(|p| match inputs.details.get(&p.id) {
            None => true,
            // #963: no comment read; the cache's read never gives a
            // reviewed PR such a detail.
            Some(n) if n.comments == Comments::NotRead => true,
            Some(NextDetail { detail: d, .. }) => {
                !read_since_update(d, p)
                    || words_of(d, me).is_none_or(|s| matches!(s, asks::AskState::Asked(_)))
                    || thread_facts(d, me, p.author_login.as_deref())
                        .waiting
                        .is_some()
                    || matches!(d.pending_review, Some(Some(_)))
            }
        })
        .collect()
}

/// What the stored words of `d` say about `me` (NEX-372): the digest the
/// write kept. `None`: not read for `me` (no reviews' text, or another
/// login: a renamed account). `NotKnown`: a list GitHub cut holds no
/// word of mine.
fn words_of<'a>(d: &'a PrDetailView, me: &str) -> Option<&'a asks::AskState> {
    d.asks
        .as_ref()
        .filter(|a| a.me.eq_ignore_ascii_case(me))
        .map(|a| &a.state)
}

/// The detail was read at or after the PR's last update the cache holds:
/// its threads are the host's latest. A new comment or reply moves the
/// update (NEX-343: on 30 cli/cli PRs, none was newer).
fn read_since_update(d: &PrDetailView, pr: &PrSummary) -> bool {
    d.pr_updated_at_ms.is_some_and(|u| u >= pr.updated_at_ms)
}

/// The keys of the built-in searches: the prune must keep their rows, as
/// it keeps the configured sections' (NEX-36).
pub fn keys() -> Vec<String> {
    Source::ALL.iter().map(|s| s.section().key).collect()
}

/// Why a PR waits on me.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    ReviewRequested,
    /// New commits since my latest review.
    ReReview,
    ChangesRequestedOnMine,
    CiFailedOnMine,
    /// Mine and blocked, with what blocks it besides the reasons above.
    Blocked(Vec<Blocker>),
    InMergeQueue(QueueEntry),
    ReadyToMerge,
    /// Review threads wait on my reply (NEX-343): on my PR, or on
    /// another's PR in a thread I wrote in.
    Replies(Replies),
    /// A comment or a review's text names me since my last word on the
    /// PR (NEX-372, `asks::of_conversation`).
    Asked(asks::Asked),
    /// My own review on the PR is not sent yet (#676): GitHub shows a
    /// pending review to its writer alone. As the stored detail saw it.
    Unsent(crate::cache::PendingReviewRecord),
    /// I follow it, and it left its path after its merge or in the merge
    /// queue (NEX-438, `off_track`): its standing's reason.
    OffTrack(Off),
}

/// How long a reverted change stays in YOUR MOVE, from its revert (#670):
/// nothing is left to resolve there. Following keeps it (founder,
/// 2026-12-11).
pub const REVERTED_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// The followed PRs that are a row of the queue by where they stand, with
/// that standing (NEX-438, doc 69, decision 3): main is red since they
/// landed, their CI on main fails, they were reverted in the last
/// `REVERTED_MS` (or at a time not known), or they left the merge queue.
/// What else is off track on an open PR (its checks, its review, a
/// conflict) has its own reasons. Not a muted one, not one 30 days past its
/// end, and not one that gic stores no row of: Following shows that one,
/// and an issue, whose fix it may be.
pub fn off_track(
    view: &crate::followed::FollowedView,
    now_ms: i64,
) -> impl Iterator<Item = (&PrSummary, &Standing)> {
    (view.followed().filter(|r| !r.past_end)).filter_map(move |r| {
        let (crate::followed::What::Pr(_, Some(pr)), Some(standing)) = (&r.what, &r.standing)
        else {
            return None;
        };
        let over = |since: i64| now_ms.saturating_sub(since) > REVERTED_MS;
        let done = matches!(off_reason(standing)?, Off::Reverted(_))
            && standing.since_ms.is_some_and(over);
        (!done).then_some((&**pr, standing))
    })
}

/// The off reason of a standing that puts its PR in the queue.
fn off_reason(standing: &Standing) -> Option<&Off> {
    match &standing.track {
        Track::Off(
            why @ (Off::Reverted(_) | Off::MainRedSince | Off::MainFailing | Off::LeftQueue(_)),
        ) => Some(why),
        _ => None,
    }
}

/// Whether where the change stands says neither that it is back on its
/// path nor that it is off it (#1005): it merged, and its CI on main has
/// not ended (a re-run) or was cancelled, or its track is not known.
fn undecided(standing: &Standing) -> bool {
    let cancelled = standing.stage == Stage::Unreleased && standing.ci == MainCi::NotKnown;
    match standing.track {
        Track::On => standing.stage == Stage::MainCi || cancelled,
        Track::Unknown(_) => !matches!(
            standing.stage,
            Stage::Draft | Stage::Review | Stage::Queue | Stage::Closed | Stage::MergedElsewhere
        ),
        Track::Off(_) => false,
    }
}

/// `Reason::OffTrack`'s code for a change with this standing; `None`: it
/// is no row of the queue by where it stands.
pub fn off_code(standing: &Standing) -> Option<&'static str> {
    off_reason(standing).map(Off::as_str)
}

/// Review threads that wait on my reply (NEX-343), by
/// `review::waits_on_me`: open, held whole, and another account wrote
/// the last sent comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Replies {
    /// At least 1.
    pub threads: u64,
    /// Of them, the threads whose last comment is a bot's: by the host's
    /// account type (NEX-237), never by a login.
    pub bots: u64,
    /// When GitHub sent the oldest of those last comments (host time,
    /// `CommentRecord::sent_at_ms`): how long the oldest waits on me.
    pub since_ms: i64,
}

/// What a PR's stored threads say about me (NEX-343).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ThreadFacts {
    /// `None`: no known thread waits on me.
    pub waiting: Option<Replies>,
    /// The newest comment that waits on me, by GitHub's database ID
    /// (IDs only grow); 0 when none.
    pub newest: u64,
    /// Every thread is held: none cut, every page read. Else a thread
    /// not held may wait on me too.
    pub whole: bool,
}

/// The threads of `d` that wait on `me`, a PR by `author`. On my PR every
/// thread counts; on another's, a thread I wrote in.
pub fn thread_facts(d: &PrDetailView, me: &str, author: Option<&str>) -> ThreadFacts {
    let mut f = ThreadFacts {
        whole: d.threads_total <= d.threads.len() as u64,
        ..ThreadFacts::default()
    };
    let (mut threads, mut bots, mut since) = (0, 0, None::<i64>);
    for th in &d.threads {
        match crate::review::waits_on_me(th, Some(me), author) {
            Some(true) => {}
            Some(false) => continue,
            None => {
                f.whole = false;
                continue;
            }
        }
        let Some(last) = th
            .comments
            .iter()
            .rev()
            .find(|c| c.state.as_deref() != Some("PENDING"))
        else {
            continue;
        };
        threads += 1;
        bots += u64::from(last.author_kind == gic_proto::AuthorKind::Bot);
        // Waiting since GitHub sent it (NEX-318), not since it was drafted.
        let sent = last.sent_at_ms();
        since = Some(since.map_or(sent, |s| s.min(sent)));
        f.newest = f.newest.max(last.db_id);
    }
    f.waiting = since.map(|since_ms| Replies {
        threads,
        bots,
        since_ms,
    });
    f
}

impl Reason {
    /// The stable code, for records and snapshots.
    pub fn code(&self) -> &'static str {
        match self {
            Reason::ReviewRequested => "review_requested",
            Reason::ReReview => "re_review",
            Reason::ChangesRequestedOnMine => "changes_requested_on_mine",
            Reason::CiFailedOnMine => "ci_failed_on_mine",
            Reason::Blocked(_) => "blocked",
            Reason::InMergeQueue(_) => "in_merge_queue",
            Reason::ReadyToMerge => "ready_to_merge",
            Reason::Replies(_) => "threads_wait_on_me",
            Reason::Asked(_) => "asked",
            Reason::Unsent(_) => "unsent_review",
            // As the standing names it.
            Reason::OffTrack(why) => why.as_str(),
        }
    }

    /// Its group in the order, 1 first.
    pub fn group(&self) -> u8 {
        match self {
            Reason::ReviewRequested => 1,
            Reason::ReReview => 2,
            // My unsent review (#676): the next step is mine.
            Reason::ChangesRequestedOnMine
            | Reason::CiFailedOnMine
            | Reason::Unsent(_)
            | Reason::OffTrack(_) => 3,
            Reason::Blocked(_) => 4,
            Reason::InMergeQueue(_) | Reason::ReadyToMerge => 5,
            Reason::Replies(_) | Reason::Asked(_) => 6,
        }
    }
}

/// What a row asks of the user (NEX-261, round 3 mockup 2; names
/// NEX-341, founder 2026-11-10): the queue shows its rows in these
/// lanes, in this order. From the row's reasons only, which are host
/// facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lane {
    /// A review asked of me, or asked again.
    WaitingOnMe,
    /// Issues (NEX-426, `issues::IssueRow`): assigned to me with a fix
    /// that needs me, or where someone asked me since my last reply. No
    /// PR row is in it; it orders the issue rows among the PR lanes.
    YourIssues,
    /// My PR: changes requested, CI failed, or a blocker I can fix. Or
    /// any PR with my unsent review (#676), when no review is asked of me,
    /// and a followed PR off track after its merge or out of the merge
    /// queue (NEX-438).
    YourMove,
    /// Review threads wait on my reply, or a comment asks me, and no
    /// reason above holds (NEX-343, NEX-372, Graphite's "Returned to
    /// you").
    Returned,
    /// Nothing to ask of anyone now: a draft that only being a draft
    /// blocks (founder, 2026-11-01).
    Working,
    /// In the merge queue.
    Merging,
    ReadyToMerge,
}

impl Lane {
    pub const ALL: [Lane; 7] = [
        Lane::WaitingOnMe,
        Lane::YourIssues,
        Lane::YourMove,
        Lane::Returned,
        Lane::Working,
        Lane::Merging,
        Lane::ReadyToMerge,
    ];

    /// The lane of a row with these reasons. Threads that wait on me, and
    /// a comment that asks me, come before working, merging and ready to
    /// merge: someone waits on my answer (NEX-343, NEX-372).
    pub fn of(reasons: &[Reason]) -> Self {
        let returned = |r: &&Reason| matches!(r, Reason::Replies(_) | Reason::Asked(_));
        let replies = reasons.iter().any(|r| returned(&r));
        let group = reasons
            .iter()
            .filter(|r| !returned(r))
            .map(Reason::group)
            .min()
            .unwrap_or(u8::MAX);
        let lane = match group {
            1 | 2 => Self::WaitingOnMe,
            // Group 4 is a blocker alone: no change asked, no red CI.
            4 if reasons.iter().all(|r| match r {
                Reason::Blocked(b) => b.iter().all(|b| *b == Blocker::Draft),
                _ => true,
            }) =>
            {
                Self::Working
            }
            3 | 4 => Self::YourMove,
            _ if reasons.contains(&Reason::ReadyToMerge) => Self::ReadyToMerge,
            _ => Self::Merging,
        };
        if replies && lane > Self::Returned {
            Self::Returned
        } else {
            lane
        }
    }

    /// Its rows wait on me (NEX-441): WAIT says since when, or `?`. In
    /// the others nobody waits on me.
    pub fn waits_on_me(self) -> bool {
        !matches!(self, Self::Working | Self::Merging)
    }

    /// The stable code, for records.
    pub fn code(self) -> &'static str {
        match self {
            Self::WaitingOnMe => "waiting_on_me",
            Self::YourIssues => "your_issues",
            Self::YourMove => "your_move",
            Self::Returned => "returned_to_you",
            Self::Working => "working",
            Self::Merging => "merging",
            Self::ReadyToMerge => "ready_to_merge",
        }
    }
}

/// A row's mark of what approved the head (#672).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalMark {
    /// Approvals count, and none is of the head (`approval:old`).
    Old,
    /// The head's approvals are bots' only (`approval:bot`).
    BotsOnly,
}

impl ApprovalMark {
    pub fn words(self) -> &'static str {
        match self {
            Self::Old => "approval old",
            Self::BotsOnly => "bot approval only",
        }
    }
}

/// A host fact that says more about a PR that waits on my review
/// (NEX-261, founder 2026-11-02): shown after its reasons, never in
/// place of one. From stored facts only; a fact not known is no gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// My review was asked again after my latest review.
    ReReviewAsked,
    /// Workflows on the head wait for a maintainer's approval (NEX-89).
    /// GitHub does not say whether I can approve them.
    WorkflowsWaiting(u64),
    /// GitHub says approved, and every approval is a bot's (NEX-248).
    ApprovedByBotsOnly,
    /// My latest review is dismissed (founder 2026-11-02).
    Dismissed(crate::review::Dismissal),
    /// Force pushes after my latest review; `more`: at least this many.
    ForcePushedSince { times: u64, more: bool },
    /// Commits after the one I reviewed (no force push since).
    CommitsSince(u64),
}

impl Gate {
    /// The stable code, for records and snapshots.
    pub fn code(self) -> &'static str {
        match self {
            Gate::ReReviewAsked => "re_review_asked",
            Gate::WorkflowsWaiting(_) => "workflows_waiting_approval",
            Gate::ApprovedByBotsOnly => "approved_by_bots_only",
            Gate::Dismissed(_) => "review_dismissed",
            Gate::ForcePushedSince { .. } => "force_pushed_since_review",
            Gate::CommitsSince(_) => "commits_since_review",
        }
    }

    /// It asks for care before a review: shown in the warn tone.
    pub fn warns(self) -> bool {
        matches!(self, Gate::WorkflowsWaiting(_) | Gate::ApprovedByBotsOnly)
    }

    /// The gates of a PR that waits on my review, warnings first.
    pub fn of(pr: &PrSummary) -> Vec<Gate> {
        let Some(d) = pr.details.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Some(n) = d.waiting.filter(|n| *n > 0) {
            out.push(Gate::WorkflowsWaiting(n));
        }
        if d.approved_by_bots_alone() {
            out.push(Gate::ApprovedByBotsOnly);
        }
        // `asked_at_ms` is known only for the PR's last update; a review
        // at the same millisecond is not before the request.
        if let Some(since) = d.since
            && let Some(dismissal) = since.dismissed
        {
            out.push(Gate::Dismissed(dismissal));
        }
        if let (Some(asked), Some(Some(mine))) = (d.asked_at_ms, &d.my_review)
            && asked > mine.submitted_at_ms
        {
            out.push(Gate::ReReviewAsked);
        }
        // A force push rewrote what I reviewed: its commits are not
        // counted (GitHub has no event for a plain push).
        match d.since {
            Some(s) if s.forced > 0 => out.push(Gate::ForcePushedSince {
                times: s.forced,
                more: s.forced_more,
            }),
            Some(crate::review::Since {
                commits: Some(n), ..
            }) if n > 0 => out.push(Gate::CommitsSince(n)),
            _ => {}
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextRow {
    pub pr: PrSummary,
    /// At least one; the first decides the row's group.
    pub reasons: Vec<Reason>,
    /// When the stored detail behind its merge reason (blocked, in the
    /// merge queue, ready to merge) was read. `None`: no such reason.
    pub facts_at_ms: Option<i64>,
    /// The last sync of a search that gives one of its reasons did not
    /// return it (an incomplete sync removes nothing), so that reason may
    /// be gone: the oldest time such a search last returned it (NEX-140).
    /// `None`: the last syncs saw it.
    pub not_seen_since_ms: Option<i64>,
    /// What else the host says about a PR that waits on my review
    /// (`Gate::of`); empty for my own PRs.
    pub gates: Vec<Gate>,
    /// The head of the PR's diff when the user last opened it (NEX-261),
    /// from the local state (`looked_at`). `None`: never opened, or not
    /// kept.
    pub looked: Option<crate::seen::Looked>,
    /// In WAITING ON ME, and the PR's stored last update is at least
    /// `STALE_REQUEST_MS` before the queue's time (NEX-341): it sorts
    /// after the other rows of its lane, and the TUI folds it.
    pub stale: bool,
    /// The newest comment that waits on my reply (`ThreadFacts::newest`,
    /// 0 for none), for the snooze (NEX-343). `None`: the threads are
    /// not held whole, or not read.
    pub reply_mark: Option<u64>,
    /// When the newest word that asks me was written (`asks::Asked::
    /// newest_ms`, 0 for none), for the snooze (NEX-372). `None`: not
    /// known whether a word asks me.
    pub ask_mark: Option<i64>,
    /// My unsent review's node ID, for the snooze (#676): `Some(None)`
    /// when the stored detail says I have none. `None`: not known (no
    /// detail, or a detail read before gic asked).
    pub unsent_mark: Option<Option<String>>,
    /// Why it is off track (`Reason::OffTrack`'s code), for the snooze
    /// (NEX-438): `Some(None)` when it is not. `None`: not known, as what
    /// is followed was not read.
    pub off_mark: Option<Option<&'static str>>,
    /// My PR in YOUR MOVE or READY TO MERGE: when the fact that gave me
    /// the move came to be (NEX-441, `my_move_ms`); a followed PR off
    /// track: since when (NEX-438), the older of the two. `None`: not such
    /// a row, or its time is not stored.
    pub move_since_ms: Option<i64>,
    /// What the head's approvals say (#672): `approval:old`,
    /// `approval:bot`, and the row's mark. From the stored detail the
    /// queue reads.
    pub approvals: crate::checked::HeadApprovals,
    /// Where the PR stands (#883, `standing::of`), from the stored facts
    /// that Following reads, as of the queue's read: every row's, also
    /// one that is not followed. `None`: not known (no stored detail), or
    /// not asked (`Inputs::standings`). Never a guess.
    pub standing: Option<crate::standing::Standing>,
}

impl NextRow {
    /// What the head's approvals say, as the row's tags (#672): only
    /// facts known true. Where GitHub says approved and every approval
    /// is a bot's, the row says so already (NEX-248: the review mark,
    /// and the gate `approved by bots only`): no second tag.
    pub fn approval_marks(&self) -> Vec<ApprovalMark> {
        let mut out = Vec::new();
        if self.approvals.old == Some(true) {
            out.push(ApprovalMark::Old);
        }
        let said = (self.pr.details.as_ref()).is_some_and(|d| d.approved_by_bots_alone());
        if self.approvals.bots_only == Some(true) && !said {
            out.push(ApprovalMark::BotsOnly);
        }
        out
    }

    /// The PR waits on my review and its head moved since I last opened
    /// its diff (NEX-261, founder 2026-11-02). My own PRs never say so:
    /// I moved them. `None`: not known (never opened, or the head is not
    /// known).
    pub fn changed_since_looked(&self) -> Option<bool> {
        if !matches!(self.group(), 1 | 2) {
            return None;
        }
        let head = self.pr.details.as_ref()?.head_sha.as_deref()?;
        let looked = self.looked.as_ref()?;
        if looked.head == head {
            return Some(false);
        }
        // Opened after the cache last read the PR: the diff's own fetch
        // can hold a newer head than the row (review of #367). Not known
        // until a read after it, never "changed" by mistake.
        (looked.at_ms < self.pr.fetched_at_ms).then_some(true)
    }

    pub fn group(&self) -> u8 {
        self.reasons
            .iter()
            .map(Reason::group)
            .min()
            .unwrap_or(u8::MAX)
    }

    pub fn lane(&self) -> Lane {
        Lane::of(&self.reasons)
    }

    /// When my review was asked, for a row that asks it (NEX-261,
    /// founder 2026-11-01). `None`: a re-review or my own PR, or not
    /// known (cache rule 51).
    pub fn asked_at_ms(&self) -> Option<i64> {
        if !self.reasons.contains(&Reason::ReviewRequested) {
            return None;
        }
        self.pr.details.as_ref()?.asked_at_ms
    }

    /// Since when the row waits on me (NEX-343): when my review was asked;
    /// in RETURNED TO YOU, when the oldest reply that waits was written,
    /// or the first word that asks me (NEX-372), the older of the two; in
    /// YOUR MOVE and READY TO MERGE, the fact that made it my move, or
    /// the reply, the oldest of them (NEX-441). `None`: one of them is not
    /// known, or the lane does not wait on me (`Lane::waits_on_me`).
    pub fn waits_since_ms(&self) -> Option<i64> {
        let lane = self.lane();
        match lane {
            Lane::WaitingOnMe => self.asked_at_ms(),
            Lane::YourMove | Lane::Returned | Lane::ReadyToMerge => {
                let replies = self.replies().map(|r| r.since_ms);
                let asked = self.asked().map(|a| a.first_ms);
                let moved = match lane {
                    Lane::Returned => None,
                    // The oldest of all, so not without this one.
                    _ => Some(self.move_since_ms?),
                };
                [replies, asked, moved].into_iter().flatten().min()
            }
            // YOUR ISSUES holds no PR row.
            Lane::YourIssues | Lane::Working | Lane::Merging => None,
        }
    }

    /// My PR that is ready to merge: since when, `Some(None)` when that is
    /// not known, or when the row also waits for another reason and its
    /// time can be that one's. `None`: not said to be ready, or the last
    /// sync did not return it.
    pub fn ready_since(&self) -> Option<Option<i64>> {
        (self.reasons.contains(&Reason::ReadyToMerge) && self.not_seen_since_ms.is_none())
            .then(|| self.move_since_ms.filter(|_| self.reasons.len() == 1))
    }

    /// The words that ask me, if a reason says so (NEX-372).
    pub fn asked(&self) -> Option<&asks::Asked> {
        self.reasons.iter().find_map(|r| match r {
            Reason::Asked(a) => Some(a),
            _ => None,
        })
    }

    /// My unsent review, if a reason says so (#676).
    pub fn unsent(&self) -> Option<&crate::cache::PendingReviewRecord> {
        self.reasons.iter().find_map(|r| match r {
            Reason::Unsent(p) => Some(p),
            _ => None,
        })
    }

    /// The threads that wait on my reply, if a reason says so.
    pub fn replies(&self) -> Option<Replies> {
        self.reasons.iter().find_map(|r| match r {
            Reason::Replies(r) => Some(*r),
            _ => None,
        })
    }

    /// The row's state as snooze sees it: the PR's `fingerprint`; when
    /// its threads are known, the newest comment that waits on me
    /// (`|replies=<id>`, NEX-343); and when its words are known, when the
    /// newest word that asks me was written (`|asked=<ms>`, 0 for none,
    /// NEX-372); and when my unsent review is known, its node ID
    /// (`|pending=<ID>`, `-` for none, #676); and when what is followed
    /// is known, why it is off track (`|off=<code>`, `-` for not,
    /// NEX-438). A snooze wakes when a newer comment waits, a newer word
    /// asks, I start a new review, or the PR goes off track for another
    /// reason (`snooze::holds_row`).
    pub fn fingerprint(&self) -> String {
        let mut out = fingerprint(&self.pr);
        if let Some(n) = self.reply_mark {
            out.push_str(&format!("|{REPLIES}{n}"));
        }
        if let Some(at) = self.ask_mark {
            out.push_str(&format!("|{ASKED}{at}"));
        }
        if let Some(id) = &self.unsent_mark {
            out.push_str(&format!("|{PENDING}{}", id.as_deref().unwrap_or("-")));
        }
        if let Some(off) = self.off_mark {
            out.push_str(&format!("|{OFF}{}", off.unwrap_or("-")));
        }
        out
    }

    /// The read time of its merge facts, when they are older than
    /// `STALE_MS` (NEX-126): a refresh failed, or the PR is past the
    /// `DETAILS` cap. Merge state, queue, checks and threads can have
    /// changed since, on the same head.
    pub fn old_facts(&self, now_ms: i64) -> Option<i64> {
        self.facts_at_ms.filter(|at| now_ms - at > STALE_MS)
    }

    /// The time after which `old_facts` is set, with no new read (#643).
    pub fn facts_old_at_ms(&self) -> Option<i64> {
        self.facts_at_ms.map(|at| at + STALE_MS)
    }

    /// GitHub said at the last sync that the viewer has not read the PR's
    /// latest activity (NEX-119): the PR list's rule (`PrSummary::
    /// new_activity`), so both views agree (NEX-315).
    pub fn new_activity(&self) -> bool {
        self.pr.new_activity()
    }
}

/// What gic could not tell, counted, so the queue never looks complete
/// when it is not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unknown {
    /// My PRs whose merge state was not read for their head.
    pub merge_not_read: usize,
    /// My PRs whose CI or review state is not known: also a `null`
    /// decision with opinions not read (NEX-168).
    pub state_not_known: usize,
    /// PRs I reviewed whose latest review of mine is not known.
    pub review_not_known: usize,
    /// My PRs and PRs I reviewed whose review threads were not read
    /// since their last update, or not all held (NEX-343): a reply may
    /// wait on me.
    pub threads_not_read: usize,
    /// My PRs and others' PRs I reviewed or commented on whose words do
    /// not tell whether someone asked me since my last word (NEX-372):
    /// not read since the PR's last update, no reviews' text stored, or
    /// a list GitHub cut holds no word of mine.
    pub asks_not_known: usize,
    /// Of `asks_not_known`, the PRs whose words were read since their
    /// last update but a list GitHub cut holds no word of mine: a sync
    /// does not tell more (NEX-372).
    pub asks_cut: usize,
    /// The PRs in any of the counts above, each once (NEX-342): one PR
    /// can have its merge state not read and its CI not known.
    pub prs: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NextQueue {
    pub rows: Vec<NextRow>,
    pub unknown: Unknown,
    /// Each built-in search's freshness: `None` when never synced.
    pub sources: Vec<(Source, Option<SyncStatus>)>,
    /// YOUR ISSUES (NEX-426), in the lane's order.
    pub issues: Vec<IssueRow>,
    pub issue_unknown: IssueUnknown,
    /// Each built-in issue search's freshness: `None` when never synced.
    pub issue_sources: Vec<(IssueSource, Option<SyncStatus>)>,
    /// What is followed was read whole (NEX-438). `false`: a followed PR
    /// off track may be missing, so no snooze of one is dropped.
    pub followed_known: bool,
    /// The followed PRs that merged and whose CI on main has not ended, or
    /// whose track is not known: neither back on their path nor off it, so
    /// no snooze of one is dropped (#1005).
    pub followed_open: std::collections::BTreeSet<String>,
    /// Why the follow file was not read: my PRs alone are then followed.
    pub followed_problem: Option<String>,
}

impl NextQueue {
    /// Rows that the last sync of a search for one of their reasons did
    /// not see.
    pub fn not_seen(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.not_seen_since_ms.is_some())
            .count()
    }

    /// Rows whose merge reason rests on facts older than `STALE_MS`.
    pub fn old_facts(&self, now_ms: i64) -> usize {
        self.rows
            .iter()
            .filter(|r| r.old_facts(now_ms).is_some())
            .count()
    }
}

/// What the cache holds for the queue: each source's rows and freshness,
/// and the stored details of my PRs.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    pub review_requested: Vec<PrSummary>,
    pub mine: Vec<PrSummary>,
    pub reviewed: Vec<PrSummary>,
    pub syncs: Vec<(Source, Option<SyncStatus>)>,
    /// By PR ID, the stored details of the rows: my PRs, others' PRs I
    /// reviewed (NEX-343), and the PRs that ask my review (#676). Each
    /// as much as its searches use (#963, `NextDetail`).
    pub details: std::collections::HashMap<gic_proto::PrId, NextDetail>,
    /// The account's login, who "me" is in threads (NEX-343). `None`:
    /// not given (tests); no thread is then read.
    pub me: Option<String>,
    /// YOUR ISSUES' searches and details (NEX-426).
    pub issues: issues::IssueInputs,
    /// By PR ID, the standing of each PR with a stored detail (#883),
    /// when the read asked for them (`Cache::next_inputs_with_standings`,
    /// the session's read). Empty when not asked.
    pub standings: std::collections::HashMap<gic_proto::PrId, crate::standing::Standing>,
    /// What is followed (NEX-438), as `Cache::followed` read it. `None`:
    /// not read.
    pub followed: Option<std::sync::Arc<crate::followed::FollowedView>>,
}

/// A stored detail as `:next` reads it (#963): each search reads only
/// what it uses. A part the read left out is empty in `detail`, and
/// `comments` says which: not read, never "none". No view shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextDetail {
    /// No conversation (`asks` holds the digest of its words, NEX-372),
    /// no check medians and no run-again answers (`PrDetailView` says
    /// so). Each thread's comments as `comments` says.
    pub detail: PrDetailView,
    pub comments: Comments,
}

impl From<PrDetailView> for NextDetail {
    /// A detail read whole (`Comments::Whole`): the demo's, a test's.
    fn from(detail: PrDetailView) -> Self {
        NextDetail {
            detail,
            comments: Comments::Whole,
        }
    }
}

/// How much of each thread's comments a `NextDetail` holds (#963).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comments {
    /// Each comment whole.
    Whole,
    /// What `thread_facts` reads alone: each comment's ID, author,
    /// author's kind, state and times. Their text (`body`, `diff_hunk`),
    /// association and hidden marks are empty: not read. The cache's read
    /// of my PRs and of others' PRs I reviewed.
    Facts,
    /// No comment: each thread's `comments` is empty, while
    /// `comments_total` counts them. The cache's read of a PR that only
    /// asks my review: `derive` reads no thread of it, and its standing
    /// reads only whether each thread is resolved (`merge::of`).
    NotRead,
}

/// Whether the author can act on a blocker. Reviews to come, checks that
/// still run and workflows that wait for a maintainer wait on others;
/// changes requested has its own reason.
fn mine_to_act_on(b: &Blocker) -> bool {
    match b {
        Blocker::Draft
        | Blocker::Conflicts
        | Blocker::BehindBase
        | Blocker::RequiredChecksFailing(_)
        | Blocker::RequiredChecksMissing(_)
        | Blocker::ThreadsUnresolved(_)
        | Blocker::Unexplained => true,
        Blocker::WorkflowsWaiting(_)
        | Blocker::RequiredChecksPending(_)
        | Blocker::ChangesRequested
        | Blocker::ReviewRequired(_) => false,
        // A stack's layers are most often one author's (NEX-131).
        Blocker::LayerBelow { why, .. } => matches!(
            why,
            crate::merge::LayerWhy::Draft
                | crate::merge::LayerWhy::Conflicts
                | crate::merge::LayerWhy::ChecksFailing
        ),
    }
}

/// Approved: GitHub's decision says so, or with no decision, a reviewer
/// approved and none asked for changes (NEX-168). Approvals by bots
/// alone are not "approved" (NEX-237): GitHub gave `APPROVED` with only
/// a Copilot approval. With the kinds not known, GitHub's word counts.
fn approved(review: ReviewNow, opinions: Option<crate::review::Opinions>) -> bool {
    match review {
        ReviewNow::Decision(d) => {
            d == ReviewDecision::Approved && !opinions.is_some_and(|o| o.only_bots_approved())
        }
        ReviewNow::NoDecision(o) => o.approved_counted() > 0 && o.changes_requested == 0,
        ReviewNow::Unknown => false,
    }
}

/// The queue at `now_ms`.
pub fn derive(inputs: Inputs, now_ms: i64) -> NextQueue {
    use std::collections::HashMap;
    let mut unknown = Unknown::default();
    // One row per PR, in the order its first reason was found.
    let mut rows: Vec<NextRow> = Vec::new();
    let mut at: HashMap<gic_proto::PrId, usize> = HashMap::new();
    let mut add = |pr: &PrSummary, reason: Reason, rows: &mut Vec<NextRow>| match at.get(&pr.id) {
        Some(&i) => {
            if !rows[i].reasons.contains(&reason) {
                rows[i].reasons.push(reason);
            }
            i
        }
        None => {
            at.insert(pr.id.clone(), rows.len());
            rows.push(NextRow {
                pr: pr.clone(),
                reasons: vec![reason],
                facts_at_ms: None,
                not_seen_since_ms: None,
                looked: None,
                gates: Vec::new(),
                stale: false,
                reply_mark: None,
                ask_mark: None,
                unsent_mark: None,
                off_mark: None,
                move_since_ms: None,
                standing: None,
                approvals: Default::default(),
            });
            rows.len() - 1
        }
    };
    let mine: std::collections::HashSet<_> = inputs.mine.iter().map(|p| p.id.clone()).collect();
    let me = inputs.me.as_deref();
    // NEX-343: each PR's newest comment that waits on me, for the snooze.
    let mut marks: HashMap<gic_proto::PrId, Option<u64>> = HashMap::new();
    // The threads of `pr`, a PR by `author`: what waits on me, and
    // whether that is not known whole. `None`: no login given.
    let mut threads = |pr: &PrSummary, author: Option<&str>| {
        let me = me?;
        // #963: with no comment read, who waits is not known.
        let Some(d) = (inputs.details.get(&pr.id))
            .filter(|n| n.comments != Comments::NotRead)
            .map(|n| &n.detail)
        else {
            return Some((None, true));
        };
        let f = thread_facts(d, me, author);
        marks.insert(pr.id.clone(), f.whole.then_some(f.newest));
        let waiting = f.waiting.map(|r| (r, d.fetched_at_ms));
        Some((waiting, !f.whole || !read_since_update(d, pr)))
    };
    // NEX-372: each PR's newest word that asks me, for the snooze.
    let mut ask_marks: HashMap<gic_proto::PrId, i64> = HashMap::new();
    // Whether a word of `pr` asks me, from the digest of words read at
    // or after its last update, with their read time, and whether "not
    // known" is a cut list that a sync cannot help. `None`: no login.
    let mut asked = |pr: &PrSummary| {
        let me = me?;
        let Some(d) = inputs.details.get(&pr.id).map(|n| &n.detail) else {
            return Some((asks::AskState::NotKnown, None, false));
        };
        let (state, cut) = match words_of(d, me) {
            Some(s) if read_since_update(d, pr) => (s.clone(), *s == asks::AskState::NotKnown),
            _ => (asks::AskState::NotKnown, false),
        };
        match &state {
            asks::AskState::Asked(a) => ask_marks.insert(pr.id.clone(), a.newest_ms),
            asks::AskState::No => ask_marks.insert(pr.id.clone(), 0),
            asks::AskState::NotKnown => None,
        };
        Some((state, Some(d.fetched_at_ms), cut))
    };
    // #676: my unsent review on each PR, as its stored detail saw it,
    // for the reason and the snooze. Not known without a detail, or with
    // a detail read before gic asked: no reason then, never "none". A
    // review is mine alone and an update of the PR does not change it,
    // so a detail older than the update still tells; the row says how
    // old it is (`facts_at_ms`).
    let mut unsent_marks: HashMap<gic_proto::PrId, Option<String>> = HashMap::new();
    let mut unsent = |pr: &PrSummary| {
        let d = &inputs.details.get(&pr.id)?.detail;
        let p = d.pending_review.as_ref()?;
        unsent_marks.insert(pr.id.clone(), p.as_ref().map(|p| p.id.clone()));
        p.clone().map(|p| (p, d.fetched_at_ms))
    };
    // Give `rows[i]` my unsent review: the read time of its facts, and in
    // YOUR MOVE since when it waits on me.
    let with_unsent = |row: &mut NextRow, read_at: i64, started_ms: i64| {
        row.facts_at_ms = row.facts_at_ms.or(Some(read_at));
        row.move_since_ms = row.move_since_ms.or(Some(started_ms));
    };
    for pr in inputs
        .review_requested
        .iter()
        .filter(|p| !mine.contains(&p.id) && !answered(p))
    {
        let i = add(pr, Reason::ReviewRequested, &mut rows);
        mark_unseen(&mut rows[i], &inputs.syncs, Source::ReviewRequested, pr);
        if let Some((p, read_at)) = unsent(pr) {
            let started = p.created_at_ms;
            let i = add(pr, Reason::Unsent(p), &mut rows);
            with_unsent(&mut rows[i], read_at, started);
        }
    }
    for pr in inputs.reviewed.iter().filter(|p| !mine.contains(&p.id)) {
        let mut not_known = false;
        match pr
            .details
            .as_ref()
            .map(|d| (&d.my_review, d.head_sha.as_deref()))
        {
            Some((Some(_), Some(_))) => {
                if pr
                    .details
                    .as_ref()
                    .is_some_and(|d| d.changed_since_my_review())
                {
                    let i = add(pr, Reason::ReReview, &mut rows);
                    mark_unseen(&mut rows[i], &inputs.syncs, Source::Reviewed, pr);
                }
            }
            _ => {
                unknown.review_not_known += 1;
                not_known = true;
            }
        }
        if let Some((waiting, threads_unknown)) = threads(pr, pr.author_login.as_deref()) {
            if let Some((replies, read_at)) = waiting {
                let i = add(pr, Reason::Replies(replies), &mut rows);
                rows[i].facts_at_ms = Some(read_at);
                mark_unseen(&mut rows[i], &inputs.syncs, Source::Reviewed, pr);
            }
            unknown.threads_not_read += usize::from(threads_unknown);
            not_known |= threads_unknown;
        }
        match asked(pr) {
            Some((asks::AskState::Asked(a), read_at, _)) => {
                let i = add(pr, Reason::Asked(a), &mut rows);
                rows[i].facts_at_ms = rows[i].facts_at_ms.or(read_at);
                mark_unseen(&mut rows[i], &inputs.syncs, Source::Reviewed, pr);
            }
            Some((asks::AskState::NotKnown, _, cut)) => {
                unknown.asks_not_known += 1;
                unknown.asks_cut += usize::from(cut);
                not_known = true;
            }
            Some((asks::AskState::No, ..)) | None => {}
        }
        if let Some((p, read_at)) = unsent(pr) {
            let started = p.created_at_ms;
            let i = add(pr, Reason::Unsent(p), &mut rows);
            with_unsent(&mut rows[i], read_at, started);
            mark_unseen(&mut rows[i], &inputs.syncs, Source::Reviewed, pr);
        }
        unknown.prs += usize::from(not_known);
    }
    for pr in &inputs.mine {
        let Some(d) = pr.details.as_ref() else {
            unknown.state_not_known += 1;
            unknown.prs += 1;
            continue;
        };
        let mut own = Vec::new();
        let mut not_known = false;
        // GitHub's decision, or with none what reviewers said (NEX-168):
        // `null` was also seen where a ruleset asks for an approval.
        let review = d.review_now();
        match review {
            ReviewNow::Decision(ReviewDecision::ChangesRequested) => {
                own.push(Reason::ChangesRequestedOnMine)
            }
            ReviewNow::NoDecision(o) if o.changes_requested > 0 => {
                own.push(Reason::ChangesRequestedOnMine)
            }
            ReviewNow::Decision(_) | ReviewNow::NoDecision(_) => {}
            ReviewNow::Unknown => not_known = true,
        }
        match d.ci(now_ms) {
            crate::ci::CiNow::Known(Some(CiState::Failure | CiState::Error)) => {
                own.push(Reason::CiFailedOnMine)
            }
            crate::ci::CiNow::Known(_) => {}
            crate::ci::CiNow::Unknown(_) => not_known = true,
        }
        unknown.state_not_known += usize::from(not_known);
        let detail = inputs.details.get(&pr.id).map(|n| &n.detail);
        let mut merge_not_read = false;
        let (verdict, blockers) = crate::merge::of(pr, detail);
        match verdict {
            // Ready means approved and green (the scope): GitHub also
            // allows a merge while checks that are not required fail.
            Verdict::Ready
                if approved(review, d.opinions)
                    && d.ci(now_ms) == crate::ci::CiNow::Known(Some(CiState::Success)) =>
            {
                own.push(Reason::ReadyToMerge)
            }
            Verdict::Ready => {}
            Verdict::InQueue(q) => own.push(Reason::InMergeQueue(q)),
            Verdict::Blocked => {
                // What I can act on (founder, 2026-09-30), and what the
                // reasons above do not already say.
                let rest: Vec<Blocker> = blockers
                    .into_iter()
                    .filter(mine_to_act_on)
                    .filter(|b| {
                        !(matches!(b, Blocker::RequiredChecksFailing(_))
                            && own.contains(&Reason::CiFailedOnMine))
                    })
                    .collect();
                if !rest.is_empty() {
                    own.push(Reason::Blocked(rest));
                }
            }
            Verdict::Unknown | Verdict::NotRead => merge_not_read = true,
        }
        unknown.merge_not_read += usize::from(merge_not_read);
        // My PR: every thread is mine to answer (NEX-343).
        let mut replies_at = None;
        let mut threads_unknown = false;
        if let Some((waiting, unknown_threads)) = threads(pr, me) {
            if let Some((replies, read_at)) = waiting {
                own.push(Reason::Replies(replies));
                replies_at = Some(read_at);
            }
            threads_unknown = unknown_threads;
        }
        unknown.threads_not_read += usize::from(threads_unknown);
        // A word that asks me on my PR (NEX-372).
        let mut asks_unknown = false;
        match asked(pr) {
            Some((asks::AskState::Asked(a), read_at, _)) => {
                own.push(Reason::Asked(a));
                replies_at = replies_at.or(read_at);
            }
            Some((asks::AskState::NotKnown, _, cut)) => {
                asks_unknown = true;
                unknown.asks_cut += usize::from(cut);
            }
            Some((asks::AskState::No, ..)) | None => {}
        }
        // My own unsent review on my PR (#676).
        if let Some((p, read_at)) = unsent(pr) {
            own.push(Reason::Unsent(p));
            replies_at = replies_at.or(Some(read_at));
        }
        unknown.asks_not_known += usize::from(asks_unknown);
        unknown.prs += usize::from(not_known || merge_not_read || threads_unknown || asks_unknown);
        // A merge reason rests on the stored detail of this head: say
        // how old it is (NEX-126).
        let facts_at_ms = own
            .iter()
            .any(|r| {
                matches!(
                    r,
                    Reason::Blocked(_) | Reason::InMergeQueue(_) | Reason::ReadyToMerge
                )
            })
            .then(|| {
                detail
                    .filter(|x| x.head_sha.is_some() && x.head_sha == d.head_sha)
                    .map(|x| x.fetched_at_ms)
            })
            .flatten()
            // The threads', words' or unsent review's read time, when
            // they give a reason (NEX-343, NEX-372, #676).
            .or(replies_at);
        let move_since_ms = my_move_ms(&own, detail, pr);
        for reason in own {
            let i = add(pr, reason, &mut rows);
            rows[i].move_since_ms = move_since_ms;
            if facts_at_ms.is_some() {
                rows[i].facts_at_ms = facts_at_ms;
            }
            mark_unseen(&mut rows[i], &inputs.syncs, Source::Mine, pr);
        }
    }
    // What I follow that left its path (NEX-438): a row of its own, or one
    // more reason of the row it has.
    let followed_known = (inputs.followed.as_ref())
        .is_some_and(|v| v.problem.is_none() && v.read_at_ms.is_some() && v.held_out == Some(0));
    // The PRs with a reason that has a time of its own, or none known.
    let moves: std::collections::HashSet<gic_proto::PrId> = (rows.iter())
        .filter(|r| {
            let replies = |x: &Reason| matches!(x, Reason::Replies(_) | Reason::Asked(_));
            !r.reasons.iter().all(replies)
        })
        .map(|r| r.pr.id.clone())
        .collect();
    let mut off_of: HashMap<gic_proto::PrId, Standing> = HashMap::new();
    for (pr, standing) in inputs.followed.iter().flat_map(|v| off_track(v, now_ms)) {
        let Some(why) = off_reason(standing) else {
            continue;
        };
        let i = add(pr, Reason::OffTrack(why.clone()), &mut rows);
        let since = standing.since_ms;
        rows[i].move_since_ms = match moves.contains(&pr.id) {
            // Of several, the oldest; one not known can be the oldest.
            true => (rows[i].move_since_ms.zip(since)).map(|(a, b)| a.min(b)),
            false => since,
        };
        // A standing as of its last read says its age where WAIT stands.
        rows[i].facts_at_ms = (rows[i].facts_at_ms).or(standing.old_at(now_ms));
        off_of.insert(pr.id.clone(), standing.clone());
    }
    for row in &mut rows {
        let off = off_of.get(&row.pr.id);
        let why = off.and_then(off_code);
        row.off_mark = (followed_known || why.is_some()).then_some(why);
        row.reply_mark = marks.get(&row.pr.id).copied().flatten();
        row.ask_mark = ask_marks.get(&row.pr.id).copied();
        row.unsent_mark = unsent_marks.get(&row.pr.id).cloned();
        let detail = inputs.details.get(&row.pr.id).map(|n| &n.detail);
        row.approvals = crate::checked::head_approvals(&row.pr, detail);
        // Off track by the followed read: one standing says both.
        row.standing = match off {
            Some(s) => Some(s.clone()),
            None => inputs.standings.get(&row.pr.id).cloned(),
        };
        row.reasons.sort_by_key(Reason::group);
        if row.group() <= 2 {
            row.gates = Gate::of(&row.pr);
        }
        row.stale =
            row.lane() == Lane::WaitingOnMe && now_ms - row.pr.updated_at_ms >= STALE_REQUEST_MS;
    }
    order(&mut rows);
    // YOUR ISSUES (NEX-426) reads the PR rows before any snooze, so a
    // snoozed PR still tells its issue's row.
    let mine_ids: std::collections::BTreeSet<(u64, u64)> = inputs
        .mine
        .iter()
        .map(|p| (p.id.repo_db_id, p.id.number))
        .collect();
    let (issues, issue_unknown) = issues::derive(&inputs.issues, &rows, &mine_ids, me);
    let followed_open = (inputs.followed.iter())
        .flat_map(|v| v.followed().filter(|r| !r.past_end))
        .filter(|r| r.standing.as_ref().is_none_or(undecided))
        .map(|r| r.key().to_string())
        .collect();
    NextQueue {
        rows,
        unknown,
        sources: inputs.syncs,
        issues,
        issue_unknown,
        issue_sources: inputs.issues.syncs,
        followed_known,
        followed_open,
        followed_problem: inputs.followed.and_then(|v| v.problem.clone()),
    }
}

/// Since when changes are requested on `pr`: the oldest request that
/// stands. The queue and Following say the same. `None`: not
/// known, as in `my_move_ms`.
pub(crate) fn changes_requested_ms(d: &PrDetailView, pr: &PrSummary) -> Option<i64> {
    let opinions = d.opinions.as_ref().filter(|_| read_since_update(d, pr))?;
    let whole = opinions.total == opinions.reviews.len() as u64
        && d.requested_total == d.requested_reviewers.len() as u64;
    // Each reviewer's latest opinion, but of those asked again: it is
    // their move now.
    let again = |login: Option<&str>| {
        let mut asked = d.requested_reviewers.iter();
        login.is_some_and(|l| asked.any(|a| a.eq_ignore_ascii_case(l)))
    };
    (opinions.reviews.iter().filter(|_| whole))
        .filter(|r| r.state == "CHANGES_REQUESTED" && !again(r.author_login.as_deref()))
        .map(|r| r.submitted_at_ms)
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .min()
}

/// When the fact that made my PR my move came to be (NEX-441), from its
/// stored detail: the oldest change request that stands, the first check
/// that failed on this head, when I started my unsent review (#676), or
/// for a ready PR what made it ready last.
/// Of several, the oldest; with one of them not known, `None`: it can be
/// the oldest. `None` too when GitHub gave no time, a list is cut, or the
/// PR moved since the detail was read. Never a guess.
fn my_move_ms(own: &[Reason], detail: Option<&PrDetailView>, pr: &PrSummary) -> Option<i64> {
    let d = detail?;
    let row = pr.details.as_ref()?;
    // A sync of the list sees CI more often than the detail is read: the
    // checks count while they are as old as `old_facts` takes for fresh
    // and gave the state that the row shows.
    let checks = (row.head_sha.is_some()
        && d.head_sha == row.head_sha
        && d.ci_state == Some(row.ci_state)
        && row.ci_at_ms - d.checks_at_ms <= STALE_MS
        && d.checks_total == d.checks.len() as u64)
        .then(|| crate::checks::newest(&d.checks, d.events_known).0);
    let d = Some(d).filter(|d| read_since_update(d, pr));
    let opinions = (d.and_then(|d| d.opinions.as_ref()))
        .filter(|o| o.total == o.reviews.len() as u64)
        .map(|o| &o.reviews);
    let cause = |r: &Reason| match r {
        Reason::ChangesRequestedOnMine => changes_requested_ms(detail?, pr),
        Reason::CiFailedOnMine => (checks.as_ref()?.iter())
            .filter(|c| crate::checks::outcome(c) == crate::checks::Outcome::Failed)
            .map(|c| crate::checks::ended_ms(c))
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .min(),
        Reason::ReadyToMerge => {
            let approved = (opinions?.iter())
                .filter(|r| r.state == "APPROVED" && r.author_kind != gic_proto::AuthorKind::Bot)
                .map(|r| r.submitted_at_ms)
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .max()?;
            let green = (checks.as_ref()?.iter())
                .map(|c| crate::checks::ended_ms(c))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .max()?;
            // It left draft, or a change request was dismissed. A conflict
            // and a thread that went away have no stored time.
            let journey = d?.life.as_ref()?.journey.as_ref()?;
            if journey.items_total != journey.items.len() as u64 {
                return None;
            }
            use crate::life::ItemKind;
            let freed = (journey.items.iter())
                .filter(|i| matches!(i.kind, ItemKind::Ready | ItemKind::Dismissed { .. }))
                .map(|i| i.at_ms);
            freed.chain([approved, green]).max()
        }
        Reason::Unsent(p) => Some(p.created_at_ms),
        // A blocker has no time.
        _ => None,
    };
    (own.iter())
        .filter(|r| !matches!(r, Reason::Replies(_) | Reason::Asked(_)))
        .map(cause)
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .min()
}

/// The queue's order (NEX-341, founder 2026-11-10), for the TUI and the
/// CLI alike: by lane; in WAITING ON ME the stale rows last; in YOUR
/// MOVE failed CI and changes requested before a blocker alone (NEX-355,
/// founder 2026-11-11). Then as the WAIT column reads, the oldest first:
/// a known time first (`NextRow::waits_since_ms`); then the rows without
/// one (a re-review, a time not known), by their last update. Ties by
/// the PR's ID. Never a guessed time.
fn order(rows: &mut [NextRow]) {
    rows.sort_by_cached_key(|r| {
        let waits = r.waits_since_ms();
        let lane = r.lane();
        (
            lane,
            r.stale,
            // Only YOUR MOVE holds two groups whose order matters: 3
            // (red CI, changes requested) and 4 (a blocker alone).
            if lane == Lane::YourMove { r.group() } else { 0 },
            waits.is_none(),
            waits.unwrap_or(r.pr.updated_at_ms),
            r.pr.id.to_string(),
        )
    });
}

/// My latest review came after the review-requested search last saw
/// `pr` (NEX-342): a read after that search stored it, such as the read
/// after my own review. GitHub drops a request when its reviewer submits
/// a review, so that review answered the request the search saw; a later
/// search that still returns the PR (asked again) brings it back. The
/// review's time is GitHub's and the sighting gic's: clocks a few seconds
/// apart can only delay this by one sync.
fn answered(pr: &PrSummary) -> bool {
    let review = pr.details.as_ref().and_then(|d| d.my_review.as_ref());
    matches!(
        (review, pr.seen_ms),
        (Some(Some(r)), Some(seen)) if r.submitted_at_ms > seen
    )
}

/// Mark `row` when the last sync of `source` did not see `pr` in it
/// (NEX-91), with the oldest time a sync saw it.
fn mark_unseen(
    row: &mut NextRow,
    syncs: &[(Source, Option<SyncStatus>)],
    source: Source,
    pr: &PrSummary,
) {
    let synced = syncs
        .iter()
        .find(|(s, _)| *s == source)
        .and_then(|(_, st)| st.as_ref()?.last_synced_at_ms);
    if let (Some(seen), Some(synced)) = (pr.seen_ms, synced)
        && seen < synced
    {
        row.not_seen_since_ms = Some(row.not_seen_since_ms.map_or(seen, |at| at.min(seen)));
    }
}

/// A PR's state as snooze sees it: its head, CI and review. A snoozed PR
/// comes back when this changes (founder, 2026-09-26). With no decision
/// from GitHub, the review is what reviewers said (NEX-168): an approval
/// or a change request wakes it. No opinions, and opinions not known, keep
/// the form of before (`-`): snoozes taken then still hold, and a read
/// that cannot tell wakes nothing. After a bot's opinion, GitHub's
/// decision carries people's approvals and change requests
/// (`APPROVED:1:0`, NEX-248).
pub fn fingerprint(pr: &PrSummary) -> String {
    let d = pr.details.as_ref();
    format!(
        "{}|{}|{}",
        d.and_then(|d| d.head_sha.as_deref()).unwrap_or("-"),
        // Compare CI at its stored read time: waiting workflows affect
        // its state, but time passing alone must not wake a snooze. A
        // head not checked for them counts as GitHub's rollup (#658), so
        // a check that finds none wakes nothing.
        d.and_then(|d| match d.ci(d.ci_at_ms) {
            crate::ci::CiNow::Known(ci) => ci,
            crate::ci::CiNow::Unknown(crate::ci::Why::NotChecked | crate::ci::Why::NotCounted) => {
                d.ci_state
            }
            crate::ci::CiNow::Unknown(_) => None,
        })
        .map_or("-", |c| c.as_str()),
        match d.map_or(ReviewNow::Unknown, PrDetailsView::review_now) {
            // Once a bot gave an opinion, GitHub's decision can stay the
            // same while people's change (NEX-248): a person's approval
            // after a Copilot approval wakes the snooze. With no bot
            // opinion, or kinds not known, the form of before.
            ReviewNow::Decision(r) => match d.and_then(|d| d.opinions) {
                Some(o @ Opinions { bots: Some(b), .. })
                    if b.approved > 0 || b.changes_requested > 0 =>
                {
                    format!(
                        "{}:{}:{}",
                        r.as_str(),
                        o.approved.saturating_sub(b.approved),
                        o.changes_requested.saturating_sub(b.changes_requested)
                    )
                }
                _ => r.as_str().to_owned(),
            },
            // A bot's approval alone is no approval here (NEX-237).
            ReviewNow::NoDecision(o) if o.approved_counted() > 0 || o.changes_requested > 0 => {
                format!("-:{}:{}", o.approved_counted(), o.changes_requested)
            }
            ReviewNow::NoDecision(_) | ReviewNow::Unknown => "-".to_owned(),
        },
    )
}

/// The prefix of a fingerprint's replies part (NEX-343). No part of
/// `fingerprint` holds `=`.
const REPLIES: &str = "replies=";
/// The prefix of a fingerprint's asked part (NEX-372).
const ASKED: &str = "asked=";
/// The prefix of a fingerprint's unsent review part (#676).
const PENDING: &str = "pending=";
/// The prefix of a fingerprint's off track part (NEX-438).
const OFF: &str = "off=";

/// Snoozed PRs, one file per account in the state directory: the cache
/// can be rebuilt, the snoozes cannot. PR ID to the fingerprint it was
/// snoozed at.
pub mod snooze {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use gic_proto::AccountId;

    use crate::{Result, paths};

    pub type Snoozes = BTreeMap<String, String>;

    /// The snooze file of `account` under `state_dir`.
    pub fn file(state_dir: &Path, account: &AccountId) -> PathBuf {
        state_dir
            .join("snoozes")
            .join(format!("{}.json", paths::account_name(account)))
    }

    /// The snoozes. A missing file is none. A file that cannot be read,
    /// or holds no snoozes gic can read, is an error (#816): the caller
    /// shows every PR, and says why.
    pub fn load(path: &Path) -> Result<Snoozes> {
        let fail = |e| crate::Error::io("cannot read the snooze file", e);
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| fail(std::io::Error::new(std::io::ErrorKind::InvalidData, e))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Snoozes::new()),
            Err(e) => Err(fail(e)),
        }
    }

    /// `load` on the blocking pool, for async callers (the CLI). A file
    /// that cannot be read is logged with its path, and its error comes
    /// back with no path (#822): the caller shows every PR, and says why.
    pub async fn read(path: PathBuf) -> Result<Snoozes> {
        tokio::task::spawn_blocking(move || {
            load(&path).inspect_err(|e| {
                tracing::warn!("{} ({})", e.log_text(), path.display());
            })
        })
        .await
        .unwrap_or_else(|_| Ok(Snoozes::new()))
    }

    /// Save the snoozes. Blocks on disk I/O: call it from a worker.
    pub fn save(path: &Path, snoozes: &Snoozes) -> Result<()> {
        if let Some(dir) = path.parent() {
            paths::ensure_private_dir(dir)?;
        }
        let text = serde_json::to_string_pretty(snoozes).expect("strings serialize");
        paths::write_private(path, &text)
    }

    /// Change the stored snoozes: read, `change`, save, under the file's
    /// lock (`paths::locked`). Each change sets or drops single PRs, so
    /// a snooze another gic took in between is kept. A file that cannot
    /// be read is not written over: it may hold every other snooze
    /// (`paths::read_to_change`). Blocks on disk I/O: call it from a
    /// worker.
    pub fn update(path: &Path, change: impl FnOnce(&mut Snoozes)) -> Result<()> {
        paths::locked(path, || {
            let mut snoozes = paths::read_to_change(path, "snoozes")?;
            change(&mut snoozes);
            save(path, &snoozes)
        })
    }

    /// Drop the snoozes of PRs that woke, each only while it holds the
    /// fingerprint it woke from: another gic may have snoozed the PR
    /// again since, at its new state.
    pub fn wake(snoozes: &mut Snoozes, woken: &Snoozes) {
        for (id, at) in woken {
            if snoozes.get(id) == Some(at) {
                snoozes.remove(id);
            }
        }
    }

    /// Whether a snooze still holds a PR: it was snoozed at its present
    /// head, CI and review. A PR that changed since is awake (NEX-120:
    /// the CLI marks it; the TUI also drops the snooze).
    /// A row whose waiting workflows gic did not read yet is "not checked":
    /// that says nothing new, so it holds the snooze when head and review
    /// are the same (NEX-220 review, #658).
    /// Waking would drop the snooze for good.
    /// A snooze taken without people's counts after GitHub's decision
    /// (before NEX-248, or while the kinds were not known) is compared
    /// without them: such a snooze cannot tell who approved, and the
    /// kinds of every row stored before NEX-237 become known at its next
    /// read.
    pub fn holds(snoozes: &Snoozes, pr: &crate::cache::PrSummary) -> bool {
        snoozes
            .get(&pr.id.to_string())
            .is_some_and(|at| holds_at(split_marks(at).0, pr))
    }

    /// `holds` for a `:next` row, with its replies (NEX-343), the words
    /// that ask me (NEX-372) and my unsent review (#676): a snooze also
    /// wakes when a comment newer than the newest it was snoozed at waits
    /// on me, a word newer than the newest one that asked me then asks
    /// me now, or I have an unsent review other than the one (or none) I
    /// had then. A reply of mine, a resolve, a word of mine, a comment
    /// added to the same review, or a review sent or dropped wakes
    /// nothing. A part the snooze was taken without (before NEX-343,
    /// NEX-372 or #676, or with that fact not known), or that the row
    /// does not know now, is not compared: such a snooze compares the
    /// rest, as `holds`. It wakes too when the PR is off track for
    /// another reason than then (NEX-438, `off_holds`).
    pub fn holds_row(snoozes: &Snoozes, row: &super::NextRow) -> bool {
        let Some(at) = snoozes.get(&row.pr.id.to_string()) else {
            return false;
        };
        let (base, then) = split_marks(at);
        holds_at(base, &row.pr)
            && match (then.replies, row.reply_mark) {
                (Some(then), Some(now)) => now <= then,
                _ => true,
            }
            && match (then.asked, row.ask_mark) {
                (Some(then), Some(now)) => now <= then,
                _ => true,
            }
            && match (&then.pending, &row.unsent_mark) {
                (Some(then), Some(Some(now))) => then.as_deref() == Some(now.as_str()),
                _ => true,
            }
            && off_holds(&then, row.off_mark.flatten(), &row.pr)
    }

    /// Whether the snooze part of a PR that is off track now for `off`
    /// still holds (NEX-438): it was snoozed at that reason. Back on its
    /// path wakes nothing. A snooze with no such part was taken before
    /// NEX-438, when only open PRs were in the queue: a PR that merged
    /// since is not the PR that was snoozed.
    fn off_holds(then: &Marks, off: Option<&str>, pr: &crate::cache::PrSummary) -> bool {
        match (&then.off, off) {
            (_, None) => true,
            (Some(then), Some(off)) => then.as_deref() == Some(off),
            (None, Some(_)) => pr.state == gic_proto::PrState::Open,
        }
    }

    /// `holds` for a followed PR that is off track for `off` (`None`: it
    /// is not), with no row at hand: what an alert asks (NEX-438).
    pub fn holds_change(
        snoozes: &Snoozes,
        pr: &crate::cache::PrSummary,
        off: Option<&str>,
    ) -> bool {
        let Some(at) = snoozes.get(&pr.id.to_string()) else {
            return false;
        };
        let (base, then) = split_marks(at);
        holds_at(base, pr) && off_holds(&then, off, pr)
    }

    /// The snooze `at` was taken of a PR off track (NEX-438).
    pub(super) fn was_off(at: &str) -> bool {
        matches!(split_marks(at).1.off, Some(Some(_)))
    }

    /// The parts a `:next` row adds to the PR's fingerprint.
    #[derive(Debug, Default, PartialEq, Eq)]
    struct Marks {
        replies: Option<u64>,
        asked: Option<i64>,
        /// `Some(None)`: none then (`-`).
        pending: Option<Option<String>>,
        /// `Some(None)`: not off track then (`-`).
        off: Option<Option<String>>,
    }

    /// A stored fingerprint without its row parts (`|replies=`,
    /// `|asked=`, `|pending=`, `|off=`), and those parts. No part of the PR's own fingerprint
    /// holds `=`, so the row parts start at the first part with one.
    fn split_marks(at: &str) -> (&str, Marks) {
        let mut marks = Marks::default();
        let found = [super::REPLIES, super::ASKED, super::PENDING, super::OFF]
            .into_iter()
            .filter_map(|p| at.find(&format!("|{p}")))
            .min();
        let Some(start) = found else {
            return (at, marks);
        };
        for part in at[start + 1..].split('|') {
            if let Some(n) = part.strip_prefix(super::REPLIES) {
                marks.replies = n.parse().ok();
            } else if let Some(n) = part.strip_prefix(super::ASKED) {
                marks.asked = n.parse().ok();
            } else if let Some(id) = part.strip_prefix(super::PENDING) {
                marks.pending = Some((id != "-").then(|| id.to_owned()));
            } else if let Some(off) = part.strip_prefix(super::OFF) {
                marks.off = Some((off != "-").then(|| off.to_owned()));
            } else {
                // Not a fingerprint of this form: compare it whole.
                return (at, Marks::default());
            }
        }
        (&at[..start], marks)
    }

    /// Whether the snooze `at` (without its replies part) holds `pr`.
    fn holds_at(at: &str, pr: &crate::cache::PrSummary) -> bool {
        let mut now = super::fingerprint(pr);
        if !people_counted(at) {
            now = without_people(&now);
        }
        if at == now {
            return true;
        }
        let unchecked = pr.details.as_ref().is_some_and(|d| {
            d.ci(d.ci_at_ms) == crate::ci::CiNow::Unknown(crate::ci::Why::NotChecked)
        });
        let parts = |f: &str| {
            let mut p = f.splitn(3, '|');
            (p.next().map(str::to_owned), p.nth(1).map(str::to_owned))
        };
        unchecked && parts(at) == parts(&now)
    }

    /// The review part of a fingerprint, when it is GitHub's decision
    /// (with no decision it starts with `-`).
    fn decision(f: &str) -> Option<&str> {
        f.splitn(3, '|').nth(2).filter(|r| !r.starts_with('-'))
    }

    /// Whether the fingerprint holds people's counts after GitHub's
    /// decision (NEX-248).
    fn people_counted(f: &str) -> bool {
        decision(f).is_some_and(|r| r.contains(':'))
    }

    /// The fingerprint with GitHub's decision only.
    fn without_people(f: &str) -> String {
        match (
            decision(f).and_then(|r| r.split_once(':')),
            f.rsplit_once('|'),
        ) {
            (Some((d, _)), Some((head_ci, _))) => format!("{head_ci}|{d}"),
            _ => f.to_owned(),
        }
    }
}

/// The queue as the view shows it: the rows that wait, and the snoozed
/// ones apart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub queue: NextQueue,
    pub snoozed: Vec<NextRow>,
    /// Snoozed rows of YOUR ISSUES (NEX-426).
    pub snoozed_issues: Vec<IssueRow>,
}

impl Shown {
    /// My issues that `pr` closes and that wait on me for it.
    pub fn issues_of(&self, pr: &gic_proto::PrId) -> impl Iterator<Item = &IssueRow> {
        let key = (pr.repo_db_id, pr.number);
        (self.queue.issues.iter())
            .chain(&self.snoozed_issues)
            .filter(move |r| r.fixes.iter().any(|f| (f.repo_db_id, f.number) == key))
    }
}

/// Split the queue by the snoozes. A snoozed PR whose fingerprint
/// changed wakes: it shows again, and its ID is returned so the snooze
/// can be dropped. Snoozes of PRs no longer in the queue are returned too,
/// but only when every search completed, or missed only PRs an
/// organization hides (NEX-140): a queue read before a sync is empty, and
/// must not wake everything.
pub fn split(mut queue: NextQueue, snoozes: &snooze::Snoozes) -> (Shown, Vec<String>) {
    let mut snoozed = Vec::new();
    let mut woken = Vec::new();
    let mut seen = std::collections::HashSet::new();
    queue.rows.retain(|row| {
        let id = row.pr.id.to_string();
        seen.insert(id.clone());
        match snoozes.get(&id) {
            Some(_) if snooze::holds_row(snoozes, row) => {
                snoozed.push(row.clone());
                false
            }
            Some(_) => {
                woken.push(id);
                true
            }
            None => true,
        }
    });
    let complete = queue
        .sources
        .iter()
        .all(|(_, sync)| sync.as_ref().is_some_and(SyncStatus::complete_for_token));
    // An issue's snooze is keyed `issue:…` (NEX-426): only the issue
    // searches can tell that an issue left the lane.
    let issue_key = |id: &str| id.starts_with("issue:");
    // A live issue the lane cannot judge now (comments not read, a fix
    // not read) is still in its search: its snooze stays.
    seen.extend(queue.issue_unknown.ids.iter().cloned());
    if complete {
        woken.extend(
            snoozes
                .keys()
                .filter(|id| !issue_key(id) && !seen.contains(*id))
                // The searches do not say whether a followed PR is still
                // off track: what is followed does (NEX-438). While its CI
                // on main runs again, that says nothing new (#1005).
                .filter(|id| {
                    (queue.followed_known && !queue.followed_open.contains(*id))
                        || !snooze::was_off(&snoozes[*id])
                })
                .cloned(),
        );
    }
    let mut snoozed_issues = Vec::new();
    queue.issues.retain(|row| {
        let id = row.issue.id.to_string();
        seen.insert(id.clone());
        match snoozes.get(&id) {
            Some(_) if issues::holds(snoozes, row) => {
                snoozed_issues.push(row.clone());
                false
            }
            Some(_) => {
                woken.push(id);
                true
            }
            None => true,
        }
    });
    let issues_complete = !queue.issue_sources.is_empty()
        && queue
            .issue_sources
            .iter()
            .all(|(_, sync)| sync.as_ref().is_some_and(SyncStatus::complete_for_token));
    if issues_complete {
        woken.extend(
            snoozes
                .keys()
                .filter(|id| issue_key(id) && !seen.contains(*id))
                .cloned(),
        );
    }
    (
        Shown {
            queue,
            snoozed,
            snoozed_issues,
        },
        woken,
    )
}

/// Each row's looked head from the seen file (NEX-261).
pub fn looked_at<'a>(rows: impl IntoIterator<Item = &'a mut NextRow>, seen: &crate::seen::Seen) {
    for row in rows {
        row.looked = seen
            .get(&row.pr.id.to_string())
            .and_then(|e| e.looked.clone());
    }
}

/// When my review was asked (NEX-261, founder 2026-11-01: WAITING ON ME
/// shows how long it waited), from the PR's open requests and its newest
/// request events. A request to me counts first. Else, with `teams` (the
/// teams I am in, NEX-273), the open requests to them: my review has
/// waited since the earliest of their newest events. Without `teams`,
/// the one open team request I can see (the search matched me, so it is
/// mine). `None` when that is not known: no open request names me or a
/// team of mine, the open list is cut, or my last request is older than
/// the events read.
pub fn asked_at(
    asks: &crate::provider::ReviewAsks,
    login: &str,
    teams: Option<&[String]>,
) -> Option<i64> {
    use crate::provider::Asked;
    let open = asks.open.as_ref()?;
    let newest = |who: &Asked| -> Option<i64> {
        asks.events
            .iter()
            .filter(|(a, _)| match (a, who) {
                (Asked::Login(a), Asked::Login(b)) | (Asked::Team(a), Asked::Team(b)) => {
                    a.eq_ignore_ascii_case(b)
                }
                _ => false,
            })
            .map(|(_, at)| *at)
            .max()
    };
    let me = |a: &Asked| matches!(a, Asked::Login(l) if l.eq_ignore_ascii_case(login));
    if open.iter().any(me) {
        return newest(&Asked::Login(login.to_owned()));
    }
    let open_teams = open.iter().filter(|a| matches!(a, Asked::Team(_)));
    match teams {
        Some(mine) => {
            let mine: Vec<&Asked> = open_teams
                .filter(|a| matches!(a, Asked::Team(t) if mine.iter().any(|m| m.eq_ignore_ascii_case(t))))
                .collect();
            // Each team's newest request must be read: else the earliest
            // is not known.
            let times: Option<Vec<i64>> = mine.iter().map(|t| newest(t)).collect();
            times?.into_iter().min()
        }
        None => {
            let mut teams = open_teams;
            match (teams.next(), teams.next()) {
                (Some(team), None) => newest(team),
                _ => None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{PrDetailsView, SyncStatus};
    use gic_proto::{Host, PrId, PrRef, PrState};

    pub(super) fn pr(number: u64, head: &str, ci: Option<CiState>) -> PrSummary {
        PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "o/r".into(),
                number,
            },
            title: "t".into(),
            author_login: None,
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: 1,
            updated_at_ms: number as i64,
            fetched_at_ms: 1,
            details: Some(PrDetailsView {
                runs: None,
                stack: None,
                read_by_viewer: None,
                base_ref: None,
                head_ref: None,
                my_review: None,
                review_decision: None,
                ci_state: ci,
                head_sha: Some(head.into()),
                fetched_at_ms: 1,
                ci_known: true,
                ci_at_ms: 1,
                waiting: None,
                waiting_not_known: None,
                asked_at_ms: None,
                since: None,
                links: None,
                head_at_ms: None,
                retention: crate::ci::Retention::default(),
                review_known: true,
                opinions: None,
                size: None,
                mergeable: None,
                areas: None,
                auto_merge: None,
            }),
            seen_ms: None,
        }
    }

    /// NEX-261 (founder 2026-11-02): a PR that waits on my review says
    /// when its head moved since I opened its diff; never my own PR, and
    /// nothing when the diff was never opened or the head is not known.
    /// The rows take their heads from the seen file.
    #[test]
    fn changed_since_looked_is_for_others_prs_with_known_heads() {
        let mut q = queue(vec![pr(1, "bbb", None), pr(2, "ccc", None)], true);
        // The rows were read after the looks.
        for r in &mut q.rows {
            r.pr.fetched_at_ms = 10;
        }
        let mut seen = crate::seen::Seen::new();
        crate::seen::look(&mut seen, &q.rows[0].pr.id.to_string(), "aaa", 5);
        crate::seen::look(&mut seen, &q.rows[1].pr.id.to_string(), "ccc", 5);
        looked_at(q.rows.iter_mut(), &seen);
        assert_eq!(q.rows[0].changed_since_looked(), Some(true));
        assert_eq!(q.rows[1].changed_since_looked(), Some(false));
        let mut mine = q.rows[0].clone();
        mine.reasons = vec![Reason::CiFailedOnMine];
        assert_eq!(mine.changed_since_looked(), None, "my own PR");
        let mut unknown = q.rows[0].clone();
        unknown.pr.details.as_mut().unwrap().head_sha = None;
        assert_eq!(unknown.changed_since_looked(), None, "head not known");
        let mut never = q.rows[0].clone();
        never.looked = None;
        assert_eq!(never.changed_since_looked(), None, "never opened");
        // Opened after the row's last read: the diff may hold a newer head
        // than the row, so a difference says nothing yet.
        let mut fresher = q.rows[0].clone();
        fresher.looked.as_mut().unwrap().at_ms = fresher.pr.fetched_at_ms + 1;
        assert_eq!(
            fresher.changed_since_looked(),
            None,
            "row older than the look"
        );
        fresher.looked.as_mut().unwrap().head = "bbb".into();
        assert_eq!(fresher.changed_since_looked(), Some(false));
    }

    fn sync(complete: bool) -> Option<SyncStatus> {
        Some(SyncStatus {
            last_attempt_at_ms: 1,
            last_synced_at_ms: Some(1),
            last_synced_end_ms: None,
            complete: Some(complete),
            read_all: Some(complete),
            total: None,
            last_error: None,
            next_allowed_at_ms: None,
            hidden: None,
            waiting_error: None,
            asks_error: None,
            since_error: None,
            links_error: None,
        })
    }

    fn queue(prs: Vec<PrSummary>, complete: bool) -> NextQueue {
        NextQueue {
            rows: prs
                .into_iter()
                .map(|pr| NextRow {
                    gates: Vec::new(),
                    pr,
                    reasons: vec![Reason::ReviewRequested],
                    facts_at_ms: None,
                    not_seen_since_ms: None,
                    looked: None,
                    stale: false,
                    reply_mark: None,
                    ask_mark: None,
                    unsent_mark: None,
                    off_mark: None,
                    move_since_ms: None,
                    standing: None,
                    approvals: Default::default(),
                })
                .collect(),
            unknown: Unknown::default(),
            sources: Source::ALL.iter().map(|s| (*s, sync(complete))).collect(),
            ..NextQueue::default()
        }
    }

    /// #672: a row's tags say only what is known true. Bots alone are
    /// said once: where GitHub says approved and every approval is a
    /// bot's, the row's review mark (NEX-248) and gate say it already.
    #[test]
    fn approval_tags_say_only_known_facts_once() {
        use crate::checked::{HeadApprovals, Why};
        use crate::review::{Bots, Opinions};
        let mut row = queue(vec![pr(1, "aaa", None)], true).rows.remove(0);
        let tags = |row: &NextRow| row.approval_marks();
        assert!(tags(&row).is_empty(), "not known: no tag");
        row.approvals = HeadApprovals {
            old: Some(true),
            bots_only: Some(false),
            why: None,
            after_request: None,
        };
        assert_eq!(tags(&row), [ApprovalMark::Old]);
        row.approvals = HeadApprovals {
            old: Some(false),
            bots_only: None,
            why: Some(Why::KindNotKnown),
            after_request: None,
        };
        assert!(tags(&row).is_empty());
        row.approvals.bots_only = Some(true);
        row.approvals.why = None;
        assert_eq!(tags(&row), [ApprovalMark::BotsOnly]);
        let d = row.pr.details.as_mut().unwrap();
        d.review_decision = Some(ReviewDecision::Approved);
        d.opinions = Some(Opinions {
            approved: 1,
            changes_requested: 0,
            bots: Some(Bots {
                approved: 1,
                changes_requested: 0,
            }),
        });
        assert!(tags(&row).is_empty(), "said already");
    }

    /// NEX-261 (founder 2026-11-02): a PR that waits on my review says
    /// what else the host said: workflows that wait, approved by bots
    /// alone, my review asked again. Warnings first; a fact not known is
    /// no gate, and my own PRs get none.
    #[test]
    fn a_review_asked_of_me_has_its_gates() {
        use crate::review::{Bots, Opinions, ReviewedAt};
        let mut asked = pr(7, "abc", Some(CiState::Expected));
        let d = asked.details.as_mut().unwrap();
        d.waiting = Some(2);
        d.review_decision = Some(ReviewDecision::Approved);
        d.opinions = Some(Opinions {
            approved: 1,
            changes_requested: 0,
            bots: Some(Bots {
                approved: 1,
                changes_requested: 0,
            }),
        });
        d.my_review = Some(Some(ReviewedAt {
            commit_oid: "old".into(),
            submitted_at_ms: 100,
        }));
        d.asked_at_ms = Some(200);
        // Mine: the same facts, but it does not wait on my review.
        let mut mine = asked.clone();
        mine.id.number = 8;
        mine.pr_ref.number = 8;
        let inputs = Inputs {
            review_requested: vec![asked.clone(), mine.clone()],
            mine: vec![mine],
            ..Inputs::default()
        };
        let q = derive(inputs, 1_000);
        let gates = |n: u64| {
            q.rows
                .iter()
                .find(|r| r.pr.id.number == n)
                .map(|r| r.gates.clone())
        };
        assert_eq!(
            gates(7),
            Some(vec![
                Gate::WorkflowsWaiting(2),
                Gate::ApprovedByBotsOnly,
                Gate::ReReviewAsked,
            ])
        );
        assert!(
            gates(8).is_none_or(|g| g.is_empty()),
            "mine: {:?}",
            gates(8)
        );

        // Asked before my review, no workflow waits, a person approved.
        let d = asked.details.as_mut().unwrap();
        d.asked_at_ms = Some(100);
        d.waiting = Some(0);
        d.opinions = Some(Opinions {
            approved: 2,
            changes_requested: 0,
            bots: Some(Bots {
                approved: 1,
                changes_requested: 0,
            }),
        });
        assert_eq!(Gate::of(&asked), []);
        // Not known: no request time, no review of mine read.
        let d = asked.details.as_mut().unwrap();
        d.asked_at_ms = None;
        d.my_review = None;
        d.waiting = None;
        assert_eq!(Gate::of(&asked), []);
    }

    /// NEX-341 (founder 2026-11-10): in WAITING ON ME a known ask time
    /// comes first, the oldest ask first, as the `waits` column reads;
    /// then the rows without one (a re-review, an ask time not known),
    /// the oldest update first; the stale rows last. A PR updated long
    /// ago no longer sorts above today's requests.
    #[test]
    fn requests_sort_by_when_i_was_asked_and_stale_ones_go_last() {
        const DAY: i64 = 24 * 60 * 60 * 1000;
        let now = 300 * DAY;
        let asked = |n: u64, updated: i64, at: Option<i64>| {
            let mut p = pr(n, "abc", None);
            p.updated_at_ms = updated;
            p.details.as_mut().unwrap().asked_at_ms = at;
            p
        };
        // Asked 10 days ago, active an hour ago.
        let early = asked(1, now - DAY / 24, Some(now - 10 * DAY));
        // Asked 2 hours ago.
        let today = asked(2, now - 2 * DAY / 24, Some(now - 2 * DAY / 24));
        // Ask time not known, updated 3 days ago.
        let unknown = asked(3, now - 3 * DAY, None);
        // No activity for 204 days: stale, though it was asked first.
        let old = asked(4, now - 204 * DAY, Some(now - 204 * DAY));
        // Exactly 14 days: stale; a millisecond less: not.
        let edge = asked(5, now - STALE_REQUEST_MS, None);
        let inside = asked(6, now - STALE_REQUEST_MS + 1, None);
        // A re-review: no ask, updated a day ago.
        let mut again = pr(7, "new", None);
        again.updated_at_ms = now - DAY;
        again.details.as_mut().unwrap().my_review = Some(Some(crate::review::ReviewedAt {
            commit_oid: "old".into(),
            submitted_at_ms: 1,
        }));
        let q = derive(
            Inputs {
                review_requested: vec![old, today, edge, unknown, early, inside],
                reviewed: vec![again],
                ..Inputs::default()
            },
            now,
        );
        let order: Vec<(u64, bool)> = q.rows.iter().map(|r| (r.pr.id.number, r.stale)).collect();
        assert_eq!(
            order,
            [
                (1, false),
                (2, false),
                (6, false),
                (3, false),
                (7, false),
                (4, true),
                (5, true),
            ]
        );
    }

    /// NEX-341: the lanes in their order, whatever the update times: a
    /// draft (WORKING) before the merge queue (MERGING) before ready to
    /// merge. My own PRs are never stale, however old.
    #[test]
    fn rows_follow_their_lanes_and_mine_are_never_stale() {
        use crate::merge::QueueEntry;
        let now = 400 * 24 * 60 * 60 * 1000;
        let row = |n: u64, updated: i64, reason: Reason| {
            let mut p = pr(n, "abc", None);
            p.updated_at_ms = updated;
            NextRow {
                gates: Vec::new(),
                pr: p,
                reasons: vec![reason],
                facts_at_ms: None,
                not_seen_since_ms: None,
                looked: None,
                stale: false,
                reply_mark: None,
                ask_mark: None,
                unsent_mark: None,
                off_mark: None,
                move_since_ms: None,
                standing: None,
                approvals: Default::default(),
            }
        };
        let queue = Reason::InMergeQueue(QueueEntry {
            position: 1,
            state: "QUEUED".into(),
            eta_secs: None,
        });
        let mut rows = vec![
            row(1, 1, Reason::ReadyToMerge),
            row(2, 2, queue),
            row(3, 3, Reason::Blocked(vec![Blocker::Draft])),
            row(4, 4, Reason::Blocked(vec![Blocker::Conflicts])),
            row(5, now, Reason::ReviewRequested),
        ];
        order(&mut rows);
        let lanes: Vec<(u64, Lane)> = rows.iter().map(|r| (r.pr.id.number, r.lane())).collect();
        assert_eq!(
            lanes,
            [
                (5, Lane::WaitingOnMe),
                (4, Lane::YourMove),
                (3, Lane::Working),
                (2, Lane::Merging),
                (1, Lane::ReadyToMerge),
            ]
        );
        // Mine, failing for a year: not stale.
        let mut mine = pr(8, "abc", Some(CiState::Failure));
        mine.updated_at_ms = 1;
        let q = derive(
            Inputs {
                mine: vec![mine],
                ..Inputs::default()
            },
            now,
        );
        assert_eq!(q.rows[0].lane(), Lane::YourMove);
        assert!(!q.rows[0].stale);
    }

    /// NEX-355 (founder 2026-11-11): in YOUR MOVE, failed CI and
    /// changes requested come before a blocker alone, however old the
    /// blocked PR; inside each part the oldest update first.
    #[test]
    fn failing_prs_lead_your_move() {
        let now = 400 * 24 * 60 * 60 * 1000;
        let row = |n: u64, updated: i64, reason: Reason| {
            let mut p = pr(n, "abc", None);
            p.updated_at_ms = updated;
            NextRow {
                gates: Vec::new(),
                pr: p,
                reasons: vec![reason],
                facts_at_ms: None,
                not_seen_since_ms: None,
                looked: None,
                stale: false,
                reply_mark: None,
                ask_mark: None,
                unsent_mark: None,
                off_mark: None,
                move_since_ms: None,
                standing: None,
                approvals: Default::default(),
            }
        };
        let mut rows = vec![
            row(1, 10, Reason::Blocked(vec![Blocker::Conflicts])),
            row(2, now, Reason::CiFailedOnMine),
            row(3, 20, Reason::Blocked(vec![Blocker::BehindBase])),
            row(4, 30, Reason::ChangesRequestedOnMine),
        ];
        order(&mut rows);
        let ids: Vec<u64> = rows.iter().map(|r| r.pr.id.number).collect();
        assert_eq!(ids, [4, 2, 1, 3]);
        assert!(rows.iter().all(|r| r.lane() == Lane::YourMove));
    }

    /// NEX-342: one PR can be in two of the counts (its merge state not
    /// read, its CI not known); `prs` counts it once.
    #[test]
    fn each_pr_not_known_counts_once() {
        let mut both = pr(1, "abc", None);
        both.details.as_mut().unwrap().ci_known = false;
        let mut no_details = pr(2, "abc", None);
        no_details.details = None;
        let reviewed = pr(3, "abc", None);
        let q = derive(
            Inputs {
                mine: vec![both, no_details],
                reviewed: vec![reviewed],
                ..Inputs::default()
            },
            1_000,
        );
        assert_eq!(
            q.unknown,
            Unknown {
                merge_not_read: 1,
                state_not_known: 2,
                review_not_known: 1,
                threads_not_read: 0,
                asks_not_known: 0,
                asks_cut: 0,
                prs: 3,
            }
        );
    }

    /// NEX-261: what changed since my review. A dismissal comes first of
    /// them; a force push stands for the commits it rewrote; commits are
    /// counted only when none was; nothing new is no gate.
    #[test]
    fn what_changed_since_my_review_is_a_gate() {
        use crate::review::{Dismissal, Since};
        let with = |since: Since| {
            let mut p = pr(7, "abc", None);
            p.details.as_mut().unwrap().since = Some(since);
            Gate::of(&p)
        };
        let none = Since {
            commits: Some(0),
            forced: 0,
            forced_more: false,
            dismissed: None,
        };
        let pushed = Dismissal {
            was_approval: Some(true),
            by_push: Some(true),
        };
        assert_eq!(with(none), []);
        assert_eq!(
            with(Since {
                commits: Some(3),
                ..none
            }),
            [Gate::CommitsSince(3)]
        );
        assert_eq!(
            with(Since {
                commits: None,
                forced: 2,
                forced_more: true,
                dismissed: Some(pushed),
            }),
            [
                Gate::Dismissed(pushed),
                Gate::ForcePushedSince {
                    times: 2,
                    more: true
                }
            ]
        );
        assert_eq!(
            with(Since {
                commits: Some(4),
                forced: 1,
                ..none
            }),
            [Gate::ForcePushedSince {
                times: 1,
                more: false
            }],
            "a force push says it, not the commits"
        );
        assert_eq!(
            with(Since {
                commits: None,
                ..none
            }),
            [],
            "not counted, no force push: nothing to say"
        );
    }

    /// NEX-220 review, #658: a row's CI is "not checked" until its waiting
    /// workflows are read. That holds a snooze, also one taken then; a new
    /// head or a real CI change still wakes it.
    #[test]
    fn a_head_not_checked_holds_a_snooze() {
        use crate::ci::Why;
        let green = pr(1, "aaa", Some(CiState::Success));
        let mut unchecked = green.clone();
        unchecked.details.as_mut().unwrap().waiting_not_known = Some(Why::NotChecked);
        let mut waits = green.clone();
        waits.details.as_mut().unwrap().waiting = Some(1);
        let snoozed =
            |p: &PrSummary| -> snooze::Snoozes { [(p.id.to_string(), fingerprint(p))].into() };
        for at in [&green, &waits] {
            let snoozes = snoozed(at);
            assert!(snooze::holds(&snoozes, &unchecked));
            let (shown, woken) = split(queue(vec![unchecked.clone()], true), &snoozes);
            assert!(woken.is_empty(), "{woken:?}");
            assert_eq!(shown.snoozed.len(), 1);
            let mut moved = unchecked.clone();
            moved.details.as_mut().unwrap().head_sha = Some("bbb".into());
            assert!(!snooze::holds(&snoozes, &moved), "a new head wakes");
        }
        let red = pr(1, "aaa", Some(CiState::Failure));
        assert!(!snooze::holds(&snoozed(&unchecked), &red), "red wakes");
        assert!(
            snooze::holds(&snoozed(&unchecked), &green),
            "the check found no workflow that waits"
        );
        assert!(
            !snooze::holds(&snoozed(&unchecked), &waits),
            "the check found one"
        );
    }

    /// NEX-248: GitHub says approved after a Copilot approval alone
    /// (kyverno/kyverno#18298). A person's approval after it leaves the
    /// decision as it is, and wakes the snooze. A snooze stored without
    /// people's counts (before NEX-248, or kinds not known) still holds.
    #[test]
    fn a_person_approving_after_a_bot_wakes_a_snooze() {
        use crate::review::Bots;
        let approved = |people: u64, bots: Option<u64>| {
            let mut p = pr(1, "aaa", Some(CiState::Success));
            let d = p.details.as_mut().unwrap();
            d.review_known = true;
            d.review_decision = Some(ReviewDecision::Approved);
            d.opinions = Some(Opinions {
                approved: people + bots.unwrap_or(0),
                changes_requested: 0,
                bots: bots.map(|approved| Bots {
                    approved,
                    changes_requested: 0,
                }),
            });
            p
        };
        let by_bot = approved(0, Some(1));
        let snoozes: snooze::Snoozes = [(by_bot.id.to_string(), fingerprint(&by_bot))].into();
        assert!(snooze::holds(&snoozes, &by_bot));
        let then_a_person = approved(1, Some(1));
        assert!(
            !snooze::holds(&snoozes, &then_a_person),
            "{} {}",
            fingerprint(&by_bot),
            fingerprint(&then_a_person)
        );
        let (shown, woken) = split(queue(vec![then_a_person.clone()], true), &snoozes);
        assert_eq!(woken, [then_a_person.id.to_string()]);
        assert!(shown.snoozed.is_empty());
        // No bot opinion: the form of before, so old snoozes hold.
        let by_people = approved(2, Some(0));
        assert_eq!(fingerprint(&by_people), "aaa|success|approved");
        // A snooze from before NEX-248, or taken while the kinds were not
        // known, cannot tell who approved: it holds while GitHub's
        // decision, head and CI stay.
        let old: snooze::Snoozes = [(by_bot.id.to_string(), "aaa|success|approved".into())].into();
        assert_eq!(fingerprint(&approved(1, None)), "aaa|success|approved");
        assert!(snooze::holds(&old, &by_bot));
        assert!(snooze::holds(&old, &then_a_person));
        let mut moved = then_a_person.clone();
        moved.details.as_mut().unwrap().head_sha = Some("bbb".into());
        assert!(!snooze::holds(&old, &moved), "a new head still wakes");
        let mut asked = by_bot.clone();
        asked.details.as_mut().unwrap().review_decision = Some(ReviewDecision::ChangesRequested);
        assert!(!snooze::holds(&old, &asked), "a new decision still wakes");
    }

    /// NEX-140: a search that read every page, where an organization hid
    /// PRs from the token, missed nothing the token can read. A PR asked
    /// again after it left alerts, and a PR that left loses its snooze.
    /// A search that did not read every page proves neither (NEX-134).
    #[test]
    fn a_search_that_missed_only_hidden_prs_is_whole_for_the_token() {
        use crate::alert::{Kind, Seen, complete_kinds, of_queue};
        let hidden = |prs: Vec<PrSummary>, read_all: bool| {
            let mut q = queue(prs, false);
            for (_, s) in &mut q.sources {
                let s = s.as_mut().unwrap();
                s.read_all = Some(read_all);
                s.hidden = Some(crate::provider::Hidden {
                    count: 1,
                    why: "an organization requires SAML single sign-on".into(),
                    hint: "Authorize the token.".into(),
                });
            }
            q
        };
        let on = [Kind::ReviewRequested];
        let a = pr(1, "aaa", Some(CiState::Pending));
        let b = pr(2, "bbb", Some(CiState::Pending));
        let none = snooze::Snoozes::new();
        for read_all in [true, false] {
            let mut seen = Seen::default();
            let mut read = |prs: Vec<PrSummary>| {
                let (shown, _) = split(hidden(prs, read_all), &none);
                let complete = complete_kinds(&shown, &on);
                seen.new_prs(of_queue(&shown, &on), &Default::default(), &complete)
            };
            assert!(read(vec![a.clone(), b.clone()]).is_empty(), "baseline");
            assert!(read(vec![a.clone()]).is_empty(), "#2 left");
            let back = read(vec![a.clone(), b.clone()]);
            if read_all {
                assert_eq!(back, [(Kind::ReviewRequested, "o/r#2".to_owned())]);
            } else {
                assert!(back.is_empty(), "#2 may never have left");
            }
            let snoozes: snooze::Snoozes = [(b.id.to_string(), fingerprint(&b))].into();
            let (_, woken) = split(hidden(vec![a.clone()], read_all), &snoozes);
            let want = if read_all {
                vec![b.id.to_string()]
            } else {
                vec![]
            };
            assert_eq!(woken, want, "read_all: {read_all}");
        }
    }

    /// A snoozed PR leaves the queue until its head, CI or review
    /// changes; then it wakes and its snooze goes. A PR gone from the
    /// queue loses its snooze only when every search completed.
    #[test]
    fn a_snooze_lasts_until_the_pr_changes() {
        let a = pr(1, "aaa", Some(CiState::Pending));
        let b = pr(2, "bbb", Some(CiState::Pending));
        let mut snoozes = snooze::Snoozes::new();
        snoozes.insert(a.id.to_string(), fingerprint(&a));
        snoozes.insert(b.id.to_string(), fingerprint(&b));
        snoozes.insert("pr:gh:1:9".into(), "gone".into());
        // #1 unchanged stays snoozed; #2's CI changed: it wakes.
        let b_now = pr(2, "bbb", Some(CiState::Failure));
        let (shown, woken) = split(queue(vec![a.clone(), b_now], true), &snoozes);
        assert_eq!(
            shown
                .snoozed
                .iter()
                .map(|r| r.pr.id.number)
                .collect::<Vec<_>>(),
            [1]
        );
        assert_eq!(
            shown
                .queue
                .rows
                .iter()
                .map(|r| r.pr.id.number)
                .collect::<Vec<_>>(),
            [2]
        );
        assert_eq!(woken, [b.id.to_string(), "pr:gh:1:9".to_owned()]);
        // Before a complete sync, a missing PR keeps its snooze.
        let (_, woken) = split(queue(vec![a], false), &snoozes);
        assert_eq!(woken, Vec::<String>::new());
        // A new head wakes it too.
        assert_ne!(
            fingerprint(&pr(1, "ccc", Some(CiState::Pending))),
            fingerprint(&b)
        );
    }

    fn words_asked(first_ms: i64, newest_ms: i64) -> asks::Asked {
        asks::Asked {
            first_ms,
            newest_ms,
            by: vec![(Some("lena".into()), gic_proto::AuthorKind::User)],
        }
    }

    /// NEX-372: a word that asks me goes to RETURNED TO YOU as threads do:
    /// alone, or after ready to merge, working or merging; a stronger
    /// reason keeps its lane. In RETURNED TO YOU the row waits since the
    /// older of the oldest reply and the first word that asks me.
    #[test]
    fn a_word_that_asks_me_is_returned_unless_a_stronger_reason_holds() {
        let asked = Reason::Asked(words_asked(40, 50));
        assert_eq!(Lane::of(std::slice::from_ref(&asked)), Lane::Returned);
        assert_eq!(
            Lane::of(&[Reason::ReadyToMerge, asked.clone()]),
            Lane::Returned
        );
        assert_eq!(
            Lane::of(&[Reason::CiFailedOnMine, asked.clone()]),
            Lane::YourMove
        );
        assert_eq!(
            Lane::of(&[Reason::ReReview, asked.clone()]),
            Lane::WaitingOnMe
        );
        let mut row = queue(vec![pr(1, "aaa", None)], true).rows.remove(0);
        row.reasons = vec![
            Reason::Replies(Replies {
                threads: 1,
                bots: 0,
                since_ms: 60,
            }),
            asked,
        ];
        assert_eq!(row.waits_since_ms(), Some(40));
        assert_eq!(row.group(), 6);
        // NEX-441: in YOUR MOVE the fact that made it my move counts too;
        // not known, the reply alone would be a shorter wait.
        row.reasons.insert(0, Reason::CiFailedOnMine);
        assert_eq!(row.lane(), Lane::YourMove);
        assert_eq!(row.waits_since_ms(), None);
        row.move_since_ms = Some(30);
        assert_eq!(row.waits_since_ms(), Some(30));
        row.move_since_ms = Some(90);
        assert_eq!(row.waits_since_ms(), Some(40));
    }

    /// NEX-372: a snooze wakes when a word newer than the newest one that
    /// asked me then asks me now. A snooze taken without the part (before
    /// NEX-372, or with the words not known) holds a PR that a word asks
    /// now, so no stored snooze wakes from this change; a row whose words
    /// are not known now compares the rest.
    #[test]
    fn a_newer_word_that_asks_me_wakes_a_snooze_and_old_snoozes_hold() {
        let mut row = queue(vec![pr(1, "aaa", None)], true).rows.remove(0);
        let id = row.pr.id.to_string();
        let base = fingerprint(&row.pr);
        let holds = |at: String, row: &NextRow| {
            snooze::holds_row(&snooze::Snoozes::from([(id.clone(), at)]), row)
        };
        // Asked now, at 50.
        row.reasons.push(Reason::Asked(words_asked(40, 50)));
        row.reply_mark = Some(3);
        row.ask_mark = Some(50);
        assert_eq!(row.fingerprint(), format!("{base}|replies=3|asked=50"));
        // Snoozes from before NEX-343 and NEX-372 hold.
        assert!(holds(base.clone(), &row), "before NEX-343");
        assert!(holds(format!("{base}|replies=3"), &row), "before NEX-372");
        // Snoozed when nothing asked me, or an older word: it wakes.
        assert!(!holds(format!("{base}|replies=3|asked=0"), &row));
        assert!(!holds(format!("{base}|asked=49"), &row));
        // Snoozed at this word: it holds; a newer reply still wakes it.
        assert!(holds(format!("{base}|replies=3|asked=50"), &row));
        assert!(holds(row.fingerprint(), &row));
        assert!(!holds(format!("{base}|replies=2|asked=50"), &row));
        // The words not known now: the rest decides.
        row.ask_mark = None;
        assert!(holds(format!("{base}|replies=3|asked=0"), &row));
        // A new head still wakes it.
        assert!(!holds(format!("other{base}|asked=50"), &row));
    }

    /// #676: a snooze wakes when I start an unsent review other than the
    /// one (or none) it was snoozed at; a comment added to the same
    /// review, or the review sent, wakes nothing. A row whose review is
    /// not known keeps the fingerprint of before, and a snooze taken
    /// before #676 has no part: it compares the rest, so no stored snooze
    /// wakes from this change.
    #[test]
    fn a_new_unsent_review_wakes_a_snooze_and_a_comment_does_not() {
        let mut row = queue(vec![pr(1, "aaa", None)], true).rows.remove(0);
        let id = row.pr.id.to_string();
        let base = fingerprint(&row.pr);
        let holds = |at: String, row: &NextRow| {
            snooze::holds_row(&snooze::Snoozes::from([(id.clone(), at)]), row)
        };
        // Not known: the fingerprint of before.
        assert_eq!(row.fingerprint(), base);
        assert!(holds(format!("{base}|pending=-"), &row), "not known now");
        // Known, none.
        row.unsent_mark = Some(None);
        assert_eq!(row.fingerprint(), format!("{base}|pending=-"));
        // I start a review, with 3 comments.
        let review = |comments| crate::cache::PendingReviewRecord {
            id: "PRR_2".into(),
            comments,
            created_at_ms: 40,
            updated_at_ms: 50,
        };
        row.reasons.push(Reason::Unsent(review(3)));
        row.unsent_mark = Some(Some("PRR_2".into()));
        row.ask_mark = Some(0);
        assert_eq!(row.fingerprint(), format!("{base}|asked=0|pending=PRR_2"));
        assert!(holds(base.clone(), &row), "a snooze from before #676");
        assert!(holds(format!("{base}|asked=0"), &row), "before #676");
        assert!(!holds(format!("{base}|pending=-"), &row), "none then");
        assert!(!holds(format!("{base}|asked=0|pending=PRR_1"), &row));
        let at = row.fingerprint();
        assert!(holds(at.clone(), &row));
        // A fourth comment in the same review.
        row.reasons.pop();
        row.reasons.push(Reason::Unsent(review(4)));
        assert_eq!(row.fingerprint(), at, "the count is not in it");
        assert!(holds(at.clone(), &row));
        // Sent: none now.
        row.reasons.pop();
        row.unsent_mark = Some(None);
        assert!(holds(at.clone(), &row));
        // A new head still wakes it.
        assert!(!holds(format!("other{at}"), &row));
    }

    /// NEX-438 (founder, 2026-11-24): what I follow that left its path
    /// after its merge, or the merge queue, is one row in YOUR MOVE, with
    /// its standing's reason and since when. A PR with a row keeps one,
    /// with one reason more. Another off reason is the PR's own row's; a
    /// muted change, one past its end, one on its path and one that is
    /// not known have none.
    #[test]
    fn a_followed_change_off_track_is_one_row_in_your_move() {
        use crate::followed::tests::{MIN, NOW, off, view};
        use crate::standing::{Follow, Unknown as NotKnown};
        let left = || Off::LeftQueue(Some("CI_FAILED".into()));
        let mut reverted = off(3, Off::Reverted(Some(9)));
        reverted.standing.as_mut().unwrap().since_ms = None;
        let mut muted = off(6, Off::MainRedSince);
        muted.follow = Follow::Muted;
        let mut past = off(7, Off::MainRedSince);
        past.past_end = true;
        let mut on = off(8, Off::MainRedSince);
        on.standing.as_mut().unwrap().track = Track::On;
        let mut unknown = off(9, Off::MainRedSince);
        unknown.standing.as_mut().unwrap().track = Track::Unknown(NotKnown::CiNotKnown);
        let mut old = off(10, Off::MainFailing);
        let at = NOW - 120 * MIN;
        let s = old.standing.as_mut().unwrap();
        (s.as_of_ms, s.old_after_ms) = (Some(at), Some(at + MIN));
        // My open PR: its CI fails, and it left the queue.
        let left_row = off(2, left());
        let crate::followed::What::Pr(_, Some(open)) = &left_row.what else {
            unreachable!()
        };
        let mut mine = (**open).clone();
        mine.details = pr(2, "abc", Some(CiState::Failure)).details;
        let rows = vec![
            off(1, Off::MainRedSince),
            left_row,
            reverted,
            off(5, Off::Conflict),
            muted,
            past,
            on,
            unknown,
            old,
        ];
        let inputs = |rows| Inputs {
            mine: vec![mine.clone()],
            followed: Some(std::sync::Arc::new(view(rows))),
            ..Inputs::default()
        };
        let q = derive(inputs(rows), NOW);
        let row = |n: u64| q.rows.iter().find(|r| r.pr.id.number == n).unwrap();
        let codes = |n| row(n).reasons.iter().map(Reason::code).collect::<Vec<_>>();
        let mut numbers: Vec<u64> = q.rows.iter().map(|r| r.pr.id.number).collect();
        numbers.sort_unstable();
        assert_eq!(numbers, [1, 2, 3, 10], "one row each");
        assert!(q.rows.iter().all(|r| r.lane() == Lane::YourMove));
        assert_eq!(codes(1), ["main_red_since"]);
        assert_eq!(codes(2), ["ci_failed_on_mine", "left_queue"]);
        assert_eq!(codes(3), ["reverted"]);
        assert_eq!(codes(10), ["main_failing"]);
        // WAIT: since it left its path; `?` with no stored time. My PR's
        // failed check has no time here, and it can be the older one.
        assert_eq!(row(1).waits_since_ms(), Some(NOW - 20 * MIN));
        assert_eq!(row(2).waits_since_ms(), None);
        assert_eq!(row(3).waits_since_ms(), None);
        // Old facts say their age there.
        assert_eq!(
            (row(1).old_facts(NOW), row(10).old_facts(NOW)),
            (None, Some(at))
        );
        assert!(row(1).standing.is_some(), "its cells and its words");
        // Alone, out of the queue: since it left.
        let mut alone = inputs(vec![off(2, left())]);
        alone.mine.clear();
        let q = derive(alone, NOW);
        assert_eq!(q.rows[0].waits_since_ms(), Some(NOW - 20 * MIN));
        // Not read: no row, never a guess.
        assert!(derive(Inputs::default(), NOW).rows.is_empty());
    }

    /// Review of #1004: a reverted change leaves YOUR MOVE 7 days after
    /// its revert: nothing is left to resolve. What has no known time, and
    /// what is off track for another reason, stays.
    #[test]
    fn a_reverted_change_leaves_your_move_after_a_week() {
        use crate::followed::tests::{NOW, off, view};
        let at = |number, why, ago: Option<i64>| {
            let mut row = off(number, why);
            row.standing.as_mut().unwrap().since_ms = ago.map(|a| NOW - a);
            row
        };
        let reverted = || Off::Reverted(None);
        let inputs = Inputs {
            followed: Some(std::sync::Arc::new(view(vec![
                at(1, reverted(), Some(REVERTED_MS)),
                at(2, reverted(), Some(REVERTED_MS + 1)),
                at(3, reverted(), None),
                at(4, Off::MainRedSince, Some(REVERTED_MS + 1)),
            ]))),
            ..Inputs::default()
        };
        let q = derive(inputs, NOW);
        let mut numbers: Vec<u64> = q.rows.iter().map(|r| r.pr.id.number).collect();
        numbers.sort_unstable();
        assert_eq!(numbers, [1, 3, 4]);
    }

    /// NEX-438: a row off track snoozes as the others: until it is off
    /// track for another reason. A snooze of an open PR from before does
    /// not hold it once it merged. While what is followed is not known,
    /// no read drops the snooze of such a row.
    #[test]
    fn a_snooze_of_a_change_off_track_holds_until_its_reason_changes() {
        use crate::followed::tests::{NOW, off, view};
        let queue_of = |rows: Option<Vec<crate::followed::FollowedRow>>| {
            let inputs = Inputs {
                syncs: Source::ALL.iter().map(|s| (*s, sync(true))).collect(),
                followed: rows.map(|r| std::sync::Arc::new(view(r))),
                ..Inputs::default()
            };
            derive(inputs, NOW)
        };
        let red = queue_of(Some(vec![off(1, Off::MainRedSince)]));
        let id = red.rows[0].pr.id.to_string();
        let at = red.rows[0].fingerprint();
        assert!(at.ends_with("|off=main_red_since"), "{at}");
        let snoozes = snooze::Snoozes::from([(id.clone(), at.clone())]);
        let (shown, woken) = split(red, &snoozes);
        assert_eq!((shown.queue.rows.len(), shown.snoozed.len()), (0, 1));
        assert!(woken.is_empty());
        let (shown, woken) = split(queue_of(Some(vec![off(1, Off::Reverted(None))])), &snoozes);
        assert_eq!((shown.queue.rows.len(), woken), (1, vec![id.clone()]));
        // Snoozed while it was open, with no such part.
        let before = at.strip_suffix("|off=main_red_since").unwrap().to_owned();
        let before = snooze::Snoozes::from([(id.clone(), before)]);
        let (shown, _) = split(queue_of(Some(vec![off(1, Off::MainRedSince)])), &before);
        assert_eq!(shown.queue.rows.len(), 1, "the merge is a change");
        // Not known: kept. Known, and back on its path: dropped.
        assert!(split(queue_of(None), &snoozes).1.is_empty());
        assert_eq!(split(queue_of(Some(vec![])), &snoozes).1, [id]);
    }

    /// #1005: a re-run of CI on main, or a standing that is not known, is
    /// no news: the snooze of a change off track stays, so the row does
    /// not come back when the run fails again. Once CI passed, or the
    /// change arrived, the snooze goes. The snooze of an open PR that left
    /// the queue goes by its own row's rules.
    #[test]
    fn a_rerun_of_ci_on_main_keeps_the_snooze() {
        use crate::followed::tests::{NOW, off, view};
        use crate::standing::Unknown as NotKnown;
        let queue_of = |row| {
            let inputs = Inputs {
                syncs: Source::ALL.iter().map(|s| (*s, sync(true))).collect(),
                followed: Some(std::sync::Arc::new(view(vec![row]))),
                ..Inputs::default()
            };
            derive(inputs, NOW)
        };
        let red = || off(1, Off::MainRedSince);
        let at = |stage, track| {
            let mut row = red();
            let s = row.standing.as_mut().unwrap();
            (s.stage, s.track, s.ci) = (stage, track, MainCi::Passed);
            queue_of(row)
        };
        let first = queue_of(red());
        let id = first.rows[0].pr.id.to_string();
        let snoozes = snooze::Snoozes::from([(id.clone(), first.rows[0].fingerprint())]);
        let woken = |q| split(q, &snoozes).1;
        let unknown = || Track::Unknown(NotKnown::CiNotKnown);
        assert!(woken(at(Stage::MainCi, Track::On)).is_empty(), "it runs");
        assert!(woken(at(Stage::MainCi, unknown())).is_empty());
        assert!(woken(at(Stage::Unreleased, unknown())).is_empty());
        let mut cancelled = red();
        let s = cancelled.standing.as_mut().unwrap();
        (s.stage, s.track, s.ci) = (Stage::Unreleased, Track::On, MainCi::NotKnown);
        assert!(woken(queue_of(cancelled)).is_empty(), "it was cancelled");
        // It failed again: still snoozed.
        let (shown, woke) = split(queue_of(red()), &snoozes);
        assert_eq!((shown.queue.rows.len(), shown.snoozed.len()), (0, 1));
        assert!(woke.is_empty());
        // It passed, or it arrived.
        assert_eq!(
            woken(at(Stage::Unreleased, Track::On)),
            std::slice::from_ref(&id)
        );
        assert_eq!(
            woken(at(Stage::Released, Track::On)),
            std::slice::from_ref(&id)
        );
        assert_eq!(woken(at(Stage::Review, unknown())), [id]);
    }

    /// NEX-372: the built-in search for others' PRs finds those I
    /// reviewed and those I only commented on, in one search.
    #[test]
    fn the_reviewed_search_finds_prs_i_only_commented_on() {
        assert_eq!(
            Source::Reviewed.section().search_query(),
            "is:pr is:open (commenter:@me OR reviewed-by:@me) -author:@me archived:false sort:updated-desc"
        );
    }

    /// NEX-139: a review request that was snoozed, then woke, is not new.
    /// Nor is one whose repo was renamed: alerts key on the stable ID.
    #[test]
    fn a_woken_or_renamed_pr_does_not_alert() {
        use crate::alert::{Kind, Seen, of_queue};
        let on = [Kind::ReviewRequested];
        let a = pr(1, "aaa", Some(CiState::Pending));
        let b = pr(2, "bbb", Some(CiState::Pending));
        let mut seen = Seen::default();
        let mut read = |prs: Vec<PrSummary>, snoozes: &snooze::Snoozes| {
            let (shown, _) = split(queue(prs, true), snoozes);
            seen.new_prs(of_queue(&shown, &on), &Default::default(), &on)
        };
        let none = snooze::Snoozes::new();
        assert!(
            read(vec![a.clone(), b.clone()], &none).is_empty(),
            "baseline"
        );
        // #1 is snoozed for two complete reads, then wakes.
        let held: snooze::Snoozes = [(a.id.to_string(), fingerprint(&a))].into();
        assert!(read(vec![a.clone(), b.clone()], &held).is_empty());
        assert!(read(vec![a.clone(), b.clone()], &held).is_empty());
        assert!(read(vec![a.clone(), b.clone()], &none).is_empty(), "woke");
        // The repo of #2 is renamed: same PR, new ref.
        let mut moved = b.clone();
        moved.pr_ref.full_name = "o/new".into();
        assert!(read(vec![a.clone(), moved], &none).is_empty(), "renamed");
        // A new request still alerts, and names the PR by its ref.
        let c = pr(3, "ccc", Some(CiState::Pending));
        assert_eq!(
            read(vec![a, b, c], &none),
            [(Kind::ReviewRequested, "o/r#3".to_owned())]
        );
    }

    /// A workflow that stops waiting changes the displayed CI even when
    /// GitHub's rollup stays successful. That change must wake a snooze.
    #[test]
    fn a_waiting_workflow_changes_the_snooze_fingerprint() {
        let mut waiting = pr(1, "aaa", Some(CiState::Success));
        waiting.details.as_mut().unwrap().waiting = Some(1);
        let mut finished = waiting.clone();
        finished.details.as_mut().unwrap().waiting = Some(0);
        assert_ne!(
            waiting.details.as_ref().unwrap().ci(1),
            finished.details.as_ref().unwrap().ci(1),
        );
        assert_ne!(fingerprint(&waiting), fingerprint(&finished));
        let snoozes = [(waiting.id.to_string(), fingerprint(&waiting))]
            .into_iter()
            .collect();
        let (shown, woken) = split(queue(vec![finished], true), &snoozes);
        assert_eq!(shown.queue.rows.len(), 1);
        assert_eq!(woken, [waiting.id.to_string()]);
    }

    /// Two windows on one account snooze PRs at once: every snooze
    /// stays. A wake drops a snooze only at the fingerprint it woke
    /// from: one taken again since, at the PR's new state, stays.
    #[test]
    fn windows_at_once_keep_each_others_snoozes() {
        let dir = std::env::temp_dir().join(format!("gic-snooze-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("snoozes").join("github.com-1.json");
        crate::paths::tests::writers_at_once(4, 10, |w, r| {
            snooze::update(&path, |s| {
                s.insert(format!("pr{w}-{r}"), "old".into());
            })
            .unwrap();
        });
        assert_eq!(snooze::load(&path).unwrap().len(), 40);
        // One window saw pr0-0 and pr0-1 wake; another snoozed pr0-1
        // again in between.
        let woken: snooze::Snoozes = [("pr0-0", "old"), ("pr0-1", "old")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into();
        snooze::update(&path, |s| {
            s.insert("pr0-1".into(), "new".into());
        })
        .unwrap();
        snooze::update(&path, |s| snooze::wake(s, &woken)).unwrap();
        let s = snooze::load(&path).unwrap();
        assert_eq!(
            (s.len(), s.get("pr0-1").map(String::as_str)),
            (39, Some("new"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A snooze never writes over a file it could not read: one that
    /// cannot be read stops it, and one that does not parse is kept
    /// aside. Before, `load` read both as no snoozes, and the save wiped
    /// every other snooze.
    #[test]
    fn a_snooze_keeps_a_file_it_could_not_read() {
        let dir = std::env::temp_dir().join(format!("gic-snooze-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("snoozes").join("github.com-1.json");
        let snooze = |s: &mut snooze::Snoozes| {
            s.insert("pr".into(), "f".into());
        };
        // Not a file it can read (as EIO or too many open files would).
        std::fs::create_dir_all(&path).unwrap();
        assert!(snooze::update(&path, snooze).is_err());
        assert!(path.is_dir(), "left as it was");
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, r#"{"other": "#).unwrap();
        snooze::update(&path, snooze).unwrap();
        assert_eq!(snooze::load(&path).unwrap().len(), 1);
        let aside: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.to_string_lossy().contains(".json.bad-"))
            .collect();
        assert_eq!(aside.len(), 1, "{aside:?}");
        assert_eq!(std::fs::read_to_string(&aside[0]).unwrap(), r#"{"other": "#);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The store is one private file per account; a broken file reads as
    /// no snoozes, so every PR shows.
    #[test]
    fn the_store_round_trips_and_a_broken_file_hides_nothing() {
        let dir = std::env::temp_dir().join(format!("gic-snooze-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let account = gic_proto::AccountId {
            host: Host::github_com(),
            user_db_id: 7,
        };
        let path = snooze::file(&dir, &account);
        assert!(snooze::load(&path).unwrap().is_empty(), "no file: none");
        let mut s = snooze::Snoozes::new();
        s.insert("pr:gh:1:1".into(), "a|b|c".into());
        snooze::save(&path, &s).unwrap();
        assert_eq!(snooze::load(&path).unwrap(), s);
        std::fs::write(&path, "{not json").unwrap();
        // #816: an error, never "no snoozes".
        let e = snooze::load(&path).unwrap_err();
        assert!(
            e.to_string().starts_with("cannot read the snooze file: "),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// NEX-261: my request counts first, the newest one (asked again);
    /// else the one open team request I can see. A team of several, a cut
    /// open list, or no event for me in those read is not known.
    #[test]
    fn my_review_was_asked_at_my_newest_request() {
        use crate::provider::{Asked, ReviewAsks};
        let login = |l: &str| Asked::Login(l.into());
        let team = |t: &str| Asked::Team(t.into());
        let asks = |open: Option<Vec<Asked>>, events: Vec<(Asked, i64)>| ReviewAsks {
            node_id: "PR_1".into(),
            open,
            events,
            older: false,
        };
        let events = vec![
            (login("Me"), 10),
            (team("org/web"), 20),
            (Asked::Hidden, 25),
            (login("me"), 30),
            (login("copilot-pull-request-reviewer"), 40),
        ];
        let mine = asks(Some(vec![login("ME"), team("org/web")]), events.clone());
        assert_eq!(asked_at(&mine, "me", None), Some(30), "asked again at 30");
        let by_team = asks(Some(vec![team("org/web"), Asked::Hidden]), events.clone());
        assert_eq!(asked_at(&by_team, "me", None), Some(20));
        let two = asks(Some(vec![team("org/web"), team("org/api")]), events.clone());
        assert_eq!(asked_at(&two, "me", None), None, "which team is mine");
        assert_eq!(
            asked_at(&asks(None, events.clone()), "me", None),
            None,
            "cut"
        );
        let gone = asks(Some(vec![login("me")]), vec![(login("other"), 5)]);
        assert_eq!(
            asked_at(&gone, "me", None),
            None,
            "older than the events read"
        );
        let none = asks(Some(vec![Asked::Hidden]), events.clone());
        assert_eq!(asked_at(&none, "me", None), None);
        // NEX-273: with my teams, two open teams tell; the earliest of
        // their newest requests is when my review was first asked.
        let mut events = events;
        events.push((team("org/api"), 15));
        let two = asks(Some(vec![team("org/web"), team("org/api")]), events.clone());
        let mine = |t: &[&str]| t.iter().map(|t| (*t).to_owned()).collect::<Vec<String>>();
        assert_eq!(asked_at(&two, "me", Some(&mine(&["org/api"]))), Some(15));
        assert_eq!(
            asked_at(&two, "me", Some(&mine(&["ORG/WEB", "org/api"]))),
            Some(15)
        );
        assert_eq!(asked_at(&two, "me", Some(&mine(&["org/web"]))), Some(20));
        assert_eq!(
            asked_at(&two, "me", Some(&mine(&["org/other"]))),
            None,
            "none mine"
        );
        let one = asks(Some(vec![team("org/web")]), events.clone());
        assert_eq!(
            asked_at(&one, "me", Some(&mine(&["org/other"]))),
            None,
            "known: not mine"
        );
        let unread = asks(Some(vec![team("org/web"), team("org/new")]), events);
        assert_eq!(
            asked_at(&unread, "me", Some(&mine(&["org/web", "org/new"]))),
            None,
            "a team's request older than the events read"
        );
    }
}
