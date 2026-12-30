//! The demo's world: one fictional org on a busy, healthy day.
//! `api-gateway`'s main is red for about 2 h since the TLS bump
//! (#4790). #4801 added a test with a cert signed with SHA-1, which
//! the new TLS crate refuses; #4790's own CI ran before #4801 landed,
//! so it passed. Every later landing fails that test, and so does
//! #4812's last push: GitHub runs a PR's CI on its merge with main.
//! Every other repo is green.
//!
//! Each fact has one source, and every view reads it from there: the
//! sizes come from the patches, the CI times from the runs, the queue
//! from `crate::next::derive`, the main's health from
//! `landed::health::Health::of`. No login here is a GitHub account
//! (checked 2026-11-14), except `renovate`, a real GitHub app.

use crate::cache::{
    CheckKind, CheckRecord, CommentRecord, Conversation, ConversationComment, Opinionated,
    PrDetailView, PrDetailsView, PrSummary, PrView, ReviewRecord, SectionView, Size, SyncStatus,
    ThreadRecord,
};
use crate::files::{Area, Areas, ChangeType, ChangedFile, FileList};
use crate::landed::{Ci, Feed, LandedRow, PrFacts, PrLink, RedWorkflow, Release, RevertLink};
use crate::merge::{BaseRules, MergeFacts, QueueEntry};
use ngt_proto::{AuthorKind, CiState, Host, Mergeable, PrId, PrRef, PrState, ReviewDecision};

/// When the world is looked at. Every event in the world is "this long
/// before its start", so the world reads the same on any day, and an
/// event keeps its time while a run goes on: its age grows, as on a
/// host. Only a read is as old as the world is looked at (`read`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Time {
    /// When the run started: the events count back from it.
    start_ms: i64,
    /// Now: when the world was read last.
    ms: i64,
    live: bool,
}

impl Time {
    /// A fixed moment, for the films: the data was read a little before
    /// it (a list a minute, a PR 25 s), as their frames show.
    pub fn film(ms: i64) -> Self {
        Self {
            start_ms: ms,
            ms,
            live: false,
        }
    }

    /// The moment of a read in `ngt demo`: the data was read now. The
    /// session reads again before a view calls its data stale, as the
    /// real session polls the host.
    pub fn live(ms: i64) -> Self {
        Self {
            start_ms: ms,
            ms,
            live: true,
        }
    }

    /// The same run, read at `ms`: every event keeps its time (#994). A
    /// time that moved would be news to a view that compares two reads.
    pub fn at(self, ms: i64) -> Self {
        Self { ms, ..self }
    }

    pub fn ms(self) -> i64 {
        self.ms
    }

    /// When data was read: `ago` before a film's moment, else now.
    fn read(self, ago: i64) -> i64 {
        if self.live { self.ms } else { self.ms - ago }
    }
}

/// When an event of the world was: `ago` before the run started.
impl std::ops::Sub<i64> for Time {
    type Output = i64;

    fn sub(self, ago: i64) -> i64 {
        self.start_ms - ago
    }
}

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;

/// The viewer.
pub const ME: &str = "ana-oc";
const MAX: &str = "max-ochre";
const LENA: &str = "lena-ochre";
const JO: &str = "jo-ochre";
const AKIRA: &str = "akira-ochre";
const NINA: &str = "nina-ochre";
/// GraphQL names the app's account `renovate`, a `Bot`.
const RENOVATE: &str = "renovate";
const ORG: &str = "ochre-labs";

/// A realistic object ID, the same for the same seed.
pub fn sha(seed: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut out = String::new();
    for round in 0u8..3 {
        for b in seed.bytes().chain([round]) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        out.push_str(&format!("{h:016x}"));
    }
    out[..40].to_owned()
}

/// A time as GitHub writes it, to the second.
fn utc(at_ms: i64) -> String {
    // `2025-03-01 14:05 UTC`.
    let minute = crate::time::utc_minute(at_ms);
    let (date, rest) = minute.split_once(' ').unwrap_or_default();
    let clock = rest.trim_end_matches(" UTC");
    let secs = at_ms.div_euclid(1_000).rem_euclid(60);
    format!("{date}T{clock}:{secs:02}Z")
}

/// A sync that ended well a minute ago.
fn synced(now: Time) -> SyncStatus {
    SyncStatus {
        last_attempt_at_ms: now.read(MIN),
        last_synced_at_ms: Some(now.read(MIN)),
        last_synced_end_ms: None,
        complete: Some(true),
        read_all: Some(true),
        total: None,
        last_error: None,
        next_allowed_at_ms: None,
        hidden: None,
        waiting_error: None,
        asks_error: None,
        since_error: None,
        links_error: None,
    }
}

fn full(repo: &str) -> String {
    format!("{ORG}/{repo}")
}

fn repo_id(repo: &str) -> u64 {
    match repo.trim_start_matches("ochre-labs/") {
        "api-gateway" => 11,
        "web-app" => 12,
        "billing" => 13,
        "mobile-ios" => 14,
        "infra" => 15,
        other => panic!("{other} is not a repo of the world"),
    }
}

const REPOS: [&str; 5] = ["api-gateway", "web-app", "billing", "mobile-ios", "infra"];

fn user_id(login: &str) -> u64 {
    u64::from_str_radix(&sha(login)[..8], 16).unwrap()
}

/// One PR of the world. Times are how long ago.
struct Pr {
    repo: &'static str,
    number: u64,
    title: &'static str,
    author: &'static str,
    opened: i64,
    /// Its last push.
    pushed: i64,
    /// Its last update; a merged PR's merge.
    upd: i64,
    ci: CiState,
    review: ReviewDecision,
    /// Lines added and removed, and files; `None`: its diff's (#4812).
    size: Option<(u64, u64, u64)>,
    state: PrState,
}

#[allow(clippy::too_many_arguments)]
const fn open(
    repo: &'static str,
    number: u64,
    title: &'static str,
    author: &'static str,
    (opened, pushed, upd): (i64, i64, i64),
    ci: CiState,
    review: ReviewDecision,
    size: Option<(u64, u64, u64)>,
) -> Pr {
    Pr {
        repo,
        number,
        title,
        author,
        opened,
        pushed,
        upd,
        ci,
        review,
        size,
        state: PrState::Open,
    }
}

const fn merged(
    repo: &'static str,
    number: u64,
    title: &'static str,
    author: &'static str,
    landed: i64,
    size: (u64, u64, u64),
) -> Pr {
    Pr {
        repo,
        number,
        title,
        author,
        opened: landed + 2 * DAY,
        pushed: landed + 3 * HOUR,
        upd: landed,
        ci: Success,
        review: Approved,
        size: Some(size),
        state: PrState::Merged,
    }
}

use CiState::{Failure, Pending, Success};
use ReviewDecision::{Approved, ChangesRequested, ReviewRequired};

/// Every PR the cache holds.
const PRS: &[Pr] = &[
    // Others' PRs.
    open(
        "api-gateway",
        4812,
        "Fix token refresh race in session middleware",
        MAX,
        (2 * DAY, 12 * MIN, 12 * MIN),
        Failure,
        ReviewRequired,
        None,
    ),
    open(
        "web-app",
        9921,
        "Migrate settings page to the new router",
        LENA,
        (3 * DAY, 14 * MIN, 14 * MIN),
        Pending,
        ReviewRequired,
        Some((212, 148, 14)),
    ),
    open(
        "api-gateway",
        4807,
        "Add rate-limit headers to public endpoints",
        JO,
        (4 * DAY, 3 * HOUR, 3 * HOUR),
        Success,
        Approved,
        Some((96, 12, 5)),
    ),
    open(
        "infra",
        311,
        "Bump aws provider to 6.14",
        RENOVATE,
        (6 * HOUR, 6 * HOUR, 6 * HOUR),
        Success,
        ReviewRequired,
        Some((4, 4, 2)),
    ),
    open(
        "billing",
        1204,
        "Handle Stripe webhook retries idempotently",
        AKIRA,
        // Three pushes after my review, then Akira asked me again.
        (6 * DAY, 23 * HOUR, 19 * HOUR),
        Success,
        ReviewRequired,
        Some((143, 37, 7)),
    ),
    open(
        "mobile-ios",
        2214,
        "Prefetch avatars on the team screen",
        NINA,
        (2 * DAY, 26 * HOUR, 26 * HOUR),
        Success,
        ReviewRequired,
        Some((58, 9, 3)),
    ),
    open(
        "mobile-ios",
        2210,
        "Cache avatar images on disk",
        NINA,
        (9 * DAY, 2 * DAY, 2 * HOUR),
        Success,
        Approved,
        Some((131, 20, 6)),
    ),
    // Mine.
    open(
        "web-app",
        9935,
        "Show session expiry in the account menu",
        ME,
        (2 * DAY, 40 * MIN, 40 * MIN),
        Success,
        ChangesRequested,
        Some((64, 18, 4)),
    ),
    open(
        "api-gateway",
        4815,
        "Add request IDs to auth logs",
        ME,
        (DAY, 6 * MIN, 6 * MIN),
        Pending,
        ReviewRequired,
        Some((37, 8, 3)),
    ),
    open(
        "billing",
        1212,
        "Retry invoice sync on 5xx",
        ME,
        (3 * DAY, 2 * HOUR, 2 * HOUR),
        Success,
        Approved,
        Some((49, 6, 3)),
    ),
    open(
        "infra",
        318,
        "Rotate the staging database credentials",
        ME,
        (2 * DAY, 50 * MIN, 50 * MIN),
        Success,
        Approved,
        Some((22, 14, 4)),
    ),
    // Merged: what landed, newest first. Four are mine, for Following
    // and Shipped: #4798 and #1201 are released, #1207 is not yet, and
    // #4809's CI on main failed.
    merged(
        "web-app",
        9918,
        "Add keyboard shortcuts to the command menu",
        LENA,
        13 * MIN,
        (88, 14, 5),
    ),
    merged(
        "api-gateway",
        4809,
        "Tighten CORS for the admin routes",
        ME,
        31 * MIN,
        (27, 9, 2),
    ),
    merged(
        "billing",
        1207,
        "Store Stripe event IDs for dedupe",
        ME,
        49 * MIN,
        (61, 4, 3),
    ),
    merged(
        "api-gateway",
        4805,
        "Return 503 when the IdP times out",
        MAX,
        79 * MIN,
        (34, 7, 3),
    ),
    merged(
        "api-gateway",
        4790,
        "Bump the TLS crate to 0.24",
        RENOVATE,
        123 * MIN,
        (12, 12, 2),
    ),
    merged(
        "api-gateway",
        4801,
        "Test the IdP client with its rotated cert",
        LENA,
        144 * MIN,
        (45, 11, 3),
    ),
    merged(
        "infra",
        316,
        "Add a staging alert for queue depth",
        AKIRA,
        161 * MIN,
        (31, 0, 2),
    ),
    merged(
        "mobile-ios",
        2207,
        "Fix a crash when camera access is denied",
        NINA,
        4 * HOUR,
        (19, 6, 2),
    ),
    merged(
        "web-app",
        9914,
        "Lazy-load the billing charts",
        LENA,
        6 * HOUR,
        (73, 40, 6),
    ),
    merged(
        "billing",
        1201,
        "Show tax IDs on invoices",
        ME,
        18 * HOUR,
        (102, 23, 7),
    ),
    // #4812 was rebased on it (`REBASED`).
    merged(
        "api-gateway",
        4798,
        "Add the /healthz/ready probe",
        ME,
        21 * HOUR,
        (40, 2, 3),
    ),
    merged(
        "web-app",
        9910,
        "Upgrade to React 19.1",
        LENA,
        22 * HOUR,
        (310, 287, 41),
    ),
    merged(
        "api-gateway",
        4772,
        "Add a single-flight lock for JWKS refresh",
        LENA,
        6 * DAY,
        (52, 9, 3),
    ),
    merged(
        "infra",
        301,
        "Add a lock table for Terraform state",
        AKIRA,
        9 * DAY,
        (28, 0, 2),
    ),
];

fn find(number: u64) -> &'static Pr {
    PRS.iter()
        .find(|p| p.number == number)
        .unwrap_or_else(|| panic!("#{number} is not a PR of the world"))
}

/// The world holds PR `number` of `repo` (`owner/name`). Ask before
/// any function that takes a PR's number: they panic for another.
pub fn holds(repo: &str, number: u64) -> bool {
    PRS.iter()
        .any(|p| p.number == number && full(p.repo).eq_ignore_ascii_case(repo))
}

/// The world holds the PR with this ID.
/// The PR is the world's user's: followed by itself (NEX-438).
pub fn is_mine(id: &PrId) -> bool {
    id.host == Host::github_com()
        && PRS
            .iter()
            .any(|p| p.number == id.number && repo_id(p.repo) == id.repo_db_id && p.author == ME)
}

pub fn holds_id(id: &PrId) -> bool {
    id.host == Host::github_com()
        && PRS
            .iter()
            .any(|p| p.number == id.number && repo_id(p.repo) == id.repo_db_id)
}

fn bot(login: &str) -> bool {
    login == RENOVATE
}

fn kind(login: &str) -> AuthorKind {
    if bot(login) {
        AuthorKind::Bot
    } else {
        AuthorKind::User
    }
}

/// Who merged `p`: its author, or for a bot's PR, Max.
fn merger(p: &Pr) -> &'static str {
    if bot(p.author) { MAX } else { p.author }
}

/// Who approved `p`: never its author.
fn approver(p: &Pr) -> &'static str {
    if p.author == MAX || p.author == ME {
        LENA
    } else {
        MAX
    }
}

pub fn head(number: u64) -> String {
    sha(&format!("head {number}"))
}

/// The head I reviewed, for the PRs I reviewed (`reviewed`).
fn reviewed_head(number: u64) -> String {
    sha(&format!("old head {number}"))
}

fn branch(p: &Pr) -> String {
    let words: Vec<String> = p
        .title
        .to_ascii_lowercase()
        .split(' ')
        .take(3)
        .map(|w| w.chars().filter(char::is_ascii_alphanumeric).collect())
        .collect();
    format!("{}/{}", p.author, words.join("-"))
}

/// When my review was asked, for the PRs that ask for it. #4812's is
/// a request again, after its force push; #1204's after three pushes.
fn asked(now: Time, number: u64) -> Option<i64> {
    Some(
        now - match number {
            4812 => 20 * HOUR,
            9921 => HOUR,
            4807 => 3 * HOUR,
            311 => 6 * HOUR,
            2214 => 2 * DAY,
            2210 => 2 * HOUR,
            1204 => 19 * HOUR,
            _ => return None,
        },
    )
}

/// The PRs I reviewed before: when, and on which head. Both changed
/// since.
fn my_review(now: Time, number: u64) -> Option<crate::review::ReviewedAt> {
    matches!(number, 4812 | 1204).then(|| crate::review::ReviewedAt {
        commit_oid: reviewed_head(number),
        submitted_at_ms: now - DAY,
    })
}

/// The review queue: PRs that ask for my review.
const ASKING: [u64; 7] = [4812, 9921, 4807, 311, 2214, 2210, 1204];
/// Others' PRs I reviewed, and mine.
const REVIEWED: [u64; 2] = [4812, 1204];
const MINE: [u64; 4] = [9935, 4815, 1212, 318];

fn areas(now: Time, p: &Pr) -> Areas {
    let (_, _, files) = size3(p);
    let mut areas: Vec<(Area, u64)> = Vec::new();
    if p.number == 4812 {
        for f in diff(now).files {
            let area = match f.path.rsplit_once('/') {
                Some(("tests", _)) => Area::Tests,
                Some((dir, _)) => Area::Dir(dir.into()),
                None => Area::Dir(String::new()),
            };
            match areas.iter_mut().find(|(a, _)| *a == area) {
                Some((_, n)) => *n += 1,
                None => areas.push((area, 1)),
            }
        }
        areas.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    } else if files > 2 {
        areas = vec![(Area::Dir("src".into()), files - 1), (Area::Tests, 1)];
    } else {
        areas = vec![(Area::Dir("src".into()), files)];
    }
    Areas {
        areas,
        listed: files,
        total: files,
        fetched_at_ms: now.read(MIN),
    }
}

fn size3(p: &Pr) -> (u64, u64, u64) {
    p.size.unwrap_or_else(diff_size)
}

fn size_of(p: &Pr) -> Size {
    let (additions, deletions, changed_files) = size3(p);
    Size {
        additions,
        deletions,
        changed_files,
    }
}

fn summary(now: Time, p: &Pr) -> PrSummary {
    let open = p.state == PrState::Open;
    PrSummary {
        id: PrId {
            host: Host::github_com(),
            repo_db_id: repo_id(p.repo),
            number: p.number,
        },
        pr_ref: PrRef {
            host: Host::github_com(),
            full_name: full(p.repo),
            number: p.number,
        },
        title: p.title.into(),
        author_login: Some(p.author.into()),
        author_kind: kind(p.author),
        state: p.state,
        is_draft: false,
        labels: vec![],
        labels_whole: true,
        comments_count: conversation(now, p).len() as u64,
        created_at_ms: now - p.opened,
        updated_at_ms: now - p.upd,
        fetched_at_ms: now.read(MIN),
        details: Some(PrDetailsView {
            runs: None,
            stack: Some(None),
            read_by_viewer: Some(true),
            base_ref: Some("main".into()),
            head_ref: Some(branch(p)),
            my_review: Some(my_review(now, p.number)),
            review_decision: Some(p.review),
            ci_state: Some(p.ci),
            head_sha: Some(head(p.number)),
            fetched_at_ms: now.read(MIN),
            ci_known: true,
            ci_at_ms: now.read(MIN),
            waiting: Some(0),
            waiting_not_known: None,
            asked_at_ms: asked(now, p.number),
            // #1204: three plain pushes since my review. #4812's is
            // not read: its gates stay what the queue knows.
            since: (p.number == 1204).then_some(crate::review::Since {
                commits: Some(3),
                forced: 0,
                forced_more: false,
                dismissed: None,
            }),
            links: None,
            head_at_ms: Some(now - p.pushed),
            retention: crate::ci::Retention { days: Some(90) },
            review_known: true,
            opinions: Some(crate::review::Opinions {
                approved: u64::from(p.review == Approved),
                changes_requested: u64::from(p.review == ChangesRequested),
                bots: Some(crate::review::Bots {
                    approved: 0,
                    changes_requested: 0,
                }),
            }),
            size: Some(size_of(p)),
            mergeable: open.then_some((Mergeable::Mergeable, now.read(MIN))),
            areas: Some(areas(now, p)),
            auto_merge: None,
        }),
        seen_ms: Some(now.read(MIN)),
    }
}

pub fn pr(now: Time, number: u64) -> PrSummary {
    summary(now, find(number))
}

/// The review queue, newest update first.
pub fn section(now: Time) -> SectionView {
    listed(now, crate::session::Section::review_queue().key, &ASKING)
}

fn listed(now: Time, key: String, numbers: &[u64]) -> SectionView {
    let mut prs: Vec<&Pr> = numbers.iter().map(|n| find(*n)).collect();
    prs.sort_by_key(|p| p.upd);
    prs.dedup_by_key(|p| p.number);
    SectionView {
        key,
        sync: Some(synced(now)),
        prs: prs.into_iter().map(|p| summary(now, p)).collect(),
    }
}

/// Every section of `Section::defaults`, in its order: the review
/// queue, my PRs, those of them with failing checks, and the PRs of
/// others that involve me.
pub fn sections(now: Time) -> Vec<SectionView> {
    let failing: Vec<u64> = MINE
        .iter()
        .copied()
        .filter(|n| find(*n).ci == Failure)
        .collect();
    let involved: Vec<u64> = ASKING.iter().chain(&REVIEWED).copied().collect();
    let lists: [&[u64]; 4] = [&ASKING, &MINE, &failing, &involved];
    crate::session::Section::defaults()
        .into_iter()
        .zip(lists)
        .map(|(section, numbers)| listed(now, section.key, numbers))
        .collect()
}

// ---- a PR's CI, reviews and threads ----

fn check(id: u64, name: &str, conclusion: Option<&str>, started: i64, took: i64) -> CheckRecord {
    let workflow = match name {
        "build" => "Build",
        "clippy" | "fmt" => "Lint",
        _ => "Tests",
    };
    CheckRecord {
        app_id: None,
        is_required: None,
        key: format!("run:{id}"),
        kind: CheckKind::Run,
        name: name.into(),
        workflow: Some(workflow.into()),
        event: Some("pull_request".into()),
        status: Some(
            if conclusion.is_some() {
                "COMPLETED"
            } else {
                "IN_PROGRESS"
            }
            .into(),
        ),
        conclusion: conclusion.map(str::to_owned),
        started_at_ms: Some(started),
        completed_at_ms: conclusion.map(|_| started + took),
        url: None,
        attempt: None,
        description: None,
    }
}

/// How long each of a PR's checks takes in its repo: web-app's tests
/// run its browser tests too.
fn took(repo: &str, name: &str) -> i64 {
    let tests = if repo == "web-app" { 14 * MIN } else { 7 * MIN };
    match name {
        "build" => 3 * MIN,
        "clippy" => 2 * MIN,
        "fmt" => MIN,
        "test (linux)" => tests,
        _ => tests + 2 * MIN,
    }
}

/// The checks of `p`'s head: all start 20 s after its push. Pending:
/// the tests still run. They end in no read of the world, so they have
/// run as long at each read: with a fixed start they ran "longer than 9
/// of 10 runs" a few minutes into a run.
fn checks(now: Time, p: &Pr) -> Vec<CheckRecord> {
    let start = now - p.pushed + 20_000;
    let running = now.ms() - p.pushed + 20_000;
    let done = |i: u64, name: &str, ok: bool| {
        let c = if ok { "SUCCESS" } else { "FAILURE" };
        check(p.number * 10 + i, name, Some(c), start, took(p.repo, name))
    };
    let tests_done = p.ci != Pending;
    let test = |i: u64, name: &str, ok: bool| {
        if tests_done {
            done(i, name, ok)
        } else {
            check(p.number * 10 + i, name, None, running, took(p.repo, name))
        }
    };
    let mut out = vec![done(1, "build", true), done(2, "clippy", true)];
    out.push(test(3, "test (linux)", p.ci != Failure));
    out.push(test(4, "test (macos)", true));
    out.push(done(5, "fmt", true));
    for c in &out {
        if let Some(end) = c.completed_at_ms {
            assert!(
                end <= now.ms(),
                "{} of #{} ends after now",
                c.name,
                p.number
            );
        }
    }
    out
}

fn review(now: Time, who: &str, state: &str, ago: i64) -> ReviewRecord {
    ReviewRecord {
        author_login: Some(who.into()),
        author_kind: kind(who),
        state: state.into(),
        submitted_at_ms: Some(now - ago),
        body: None,
        commit: None,
    }
}

/// Who reviewed what on #4812, oldest first: each reply in a thread is
/// a review on GitHub, on the commit its writer looked at.
fn reviews_4812() -> Vec<(&'static str, i64, String)> {
    vec![
        (ME, DAY, reviewed_head(4812)),
        (AKIRA, 150 * MIN, commit_oid(3)),
        (MAX, 2 * HOUR, commit_oid(3)),
        (LENA, 40 * MIN, commit_oid(3)),
        // Jo reviewed commit by commit.
        (JO, 20 * MIN, commit_oid(1)),
    ]
}

/// Who said what on each PR.
fn reviews(now: Time, p: &Pr) -> Vec<ReviewRecord> {
    match (p.number, p.review, p.state) {
        (4812, ..) => reviews_4812()
            .into_iter()
            .map(|(who, ago, _)| review(now, who, "COMMENTED", ago))
            .collect(),
        (1204, ..) => vec![review(now, ME, "COMMENTED", DAY)],
        (9935, ..) => vec![review(now, LENA, "CHANGES_REQUESTED", 3 * HOUR)],
        (_, Approved, PrState::Merged) => vec![review(now, approver(p), "APPROVED", p.upd + HOUR)],
        (_, Approved, _) => vec![review(now, approver(p), "APPROVED", 5 * HOUR)],
        _ => vec![],
    }
}

/// A review comment. `render.rs`'s `comment` has another file's hunk;
/// GitHub sends the lines of the patch up to the comment's line.
fn said(now: Time, id: u64, who: &str, body: &str, ago: i64, hunk: &str) -> CommentRecord {
    CommentRecord {
        db_id: id,
        author_login: Some(who.into()),
        author_kind: kind(who),
        body: body.into(),
        created_at_ms: now - ago,
        published_at_ms: None,
        diff_hunk: hunk.into(),
        author_association: Some("MEMBER".into()),
        state: Some("SUBMITTED".into()),
        minimized: None,
        minimized_reason: None,
    }
}

fn thread(
    now: Time,
    id: &str,
    path: &str,
    (line, hunk): (u64, String),
    resolved: bool,
    comments: Vec<(u64, &str, &str, i64)>,
) -> ThreadRecord {
    let comments: Vec<CommentRecord> = comments
        .into_iter()
        .map(|(n, who, body, ago)| said(now, n, who, body, ago, &hunk))
        .collect();
    ThreadRecord {
        node_id: id.into(),
        path: path.into(),
        line: Some(line),
        original_line: Some(line),
        start_line: None,
        diff_side: Some("RIGHT".into()),
        is_resolved: resolved,
        is_outdated: false,
        comments_total: comments.len() as u64,
        comments,
        viewer_can_resolve: Some(true),
        viewer_can_unresolve: Some(resolved),
    }
}

/// #4812's threads, and the commit each was written on.
fn threads_4812(now: Time) -> (Vec<ThreadRecord>, Vec<(&'static str, String)>) {
    let threads = vec![
        // From my first review, on v1; the line is the same since.
        thread(
            now,
            "T_1",
            "src/session.rs",
            at_line(&session_patch(), "let _flight"),
            false,
            vec![
                (
                    1,
                    ME,
                    "The flight guard is held across the await: a slow IdP blocks every request.",
                    DAY,
                ),
                (
                    2,
                    LENA,
                    "Agreed. A timeout on the refresh would fix it.",
                    40 * MIN,
                ),
            ],
        ),
        thread(
            now,
            "T_2",
            "src/lock.rs",
            at_line(LOCK_PATCH, "inner: Mutex"),
            false,
            vec![(3, JO, "Use a RwLock here?", 20 * MIN)],
        ),
        thread(
            now,
            "T_3",
            "tests/refresh.rs",
            at_line(TEST_PATCH, "async fn two_requests_refresh_once"),
            true,
            vec![
                (
                    4,
                    AKIRA,
                    "Can this test run without the 50 ms wait?",
                    150 * MIN,
                ),
                (
                    5,
                    MAX,
                    "No: both requests must wait on the IdP at the same time.",
                    2 * HOUR,
                ),
            ],
        ),
    ];
    let written_on = vec![
        ("T_1", reviewed_head(4812)),
        ("T_2", commit_oid(1)),
        ("T_3", commit_oid(3)),
    ];
    (threads, written_on)
}

/// The conversation of `p`: GitHub's comment count is its length.
fn conversation(now: Time, p: &Pr) -> Vec<ConversationComment> {
    let spoke = |n: u64, who: &str, body: &str, ago: i64| ConversationComment {
        db_id: p.number * 100 + n,
        author_login: Some(who.into()),
        author_kind: kind(who),
        body: body.into(),
        created_at_ms: now - ago,
        minimized: false,
        minimized_reason: None,
    };
    match p.number {
        _ if bot(p.author) => vec![],
        4812 => vec![spoke(
            1,
            MAX,
            "Ready for review. The race shows under load; a test follows.",
            p.opened - MIN,
        )],
        1204 => vec![
            spoke(1, AKIRA, "Ready for review.", p.opened - MIN),
            spoke(
                2,
                LENA,
                "Take a row lock before the retry, or two workers apply it twice.",
                22 * HOUR,
            ),
        ],
        _ => vec![spoke(1, p.author, "Ready for review.", p.opened - MIN)],
    }
}

const BODY_4812: &str = "## Summary\n\nTwo requests that see an expired token at once both call the IdP. The second refresh wins, and the first request sends a token the IdP already revoked: users see a random 401 under load.\n\nThis change keeps one refresh in flight per session. Requests that arrive during a refresh wait for its token.\n\n- [x] Single-flight lock in `src/lock.rs`\n- [x] Hold the session lock only while the token is read\n- [x] Test for two refreshes at once\n- [ ] Timeout for a slow IdP (follow-up)\n\n## How to test\n\n```\ncargo test --test refresh\n```\n\nFixes #4779.";

fn body(p: &Pr) -> String {
    match p.number {
        4812 => BODY_4812.into(),
        4790 => "Bumps [rustls](https://crates.io/crates/rustls) from 0.23.12 to 0.24.1.\n\n## Release notes\n\n- Certificates signed with SHA-1 are refused by default.\n- `ClientConfig::builder` takes the crypto provider first.\n\n---\n\n- [ ] If you want to rebase this PR, check this box".into(),
        311 => "This PR updates [hashicorp/aws](https://registry.terraform.io/providers/hashicorp/aws) from `6.13.0` to `6.14.0`.\n\n---\n\n- [ ] If you want to rebase this PR, check this box".into(),
        _ => format!("## Summary\n\n{}.\n\n- [x] Tests\n- [x] Docs", p.title),
    }
}

/// The detail read of `p`, 25 s ago: never STALE.
fn detail(now: Time, p: &Pr) -> PrDetailView {
    let (threads, written_on) = if p.number == 4812 {
        threads_4812(now)
    } else {
        (vec![], vec![])
    };
    let state = match (p.state, p.ci, p.review) {
        (PrState::Merged, ..) => "UNKNOWN",
        (_, Success, Approved) => "CLEAN",
        _ => "BLOCKED",
    };
    let conversation = conversation(now, p);
    let checks = checks(now, p);
    let all = reviews(now, p);
    let opinionated: Vec<ReviewRecord> = all
        .iter()
        .filter(|r| r.state != "COMMENTED")
        .cloned()
        .collect();
    let approvals: Vec<ReviewRecord> = all
        .iter()
        .filter(|r| r.state == "APPROVED")
        .cloned()
        .collect();
    PrDetailView {
        // Asked: the viewer has no unsent review in this world (#676).
        pending_review: Some(None),
        // Read, and nobody asks the viewer by name.
        asks: Some(crate::next::asks::Digest {
            me: ME.to_owned(),
            state: crate::next::asks::AskState::No,
        }),
        fetched_at_ms: now.read(25_000),
        pr_updated_at_ms: Some(now - p.upd),
        checks_at_ms: now.read(25_000),
        head_sha: Some(head(p.number)),
        base_oid: None,
        ci_state: Some(Some(p.ci)),
        check_medians: checks
            .iter()
            .map(|c| {
                let ms = took(p.repo, &c.name);
                Some(crate::cache::CheckMedian {
                    ms,
                    p90_ms: Some(ms + ms / 4),
                    runs: 41,
                })
            })
            .collect(),
        run_again: Vec::new(),
        checks_total: checks.len() as u64,
        checks,
        events_known: true,
        merge: Some(MergeFacts {
            // No PR of the world has auto-merge on (#758).
            auto_merge: crate::merge::AutoMerge::Off,
            state: Some(state.into()),
            mergeable: Some("MERGEABLE".into()),
            // Mine, in the merge queue while its group's checks run.
            queue: (p.number == 318).then(|| QueueEntry {
                position: 1,
                state: "AWAITING_CHECKS".into(),
                eta_secs: Some(300),
            }),
            rules: Some(BaseRules {
                checks: Vec::new(),
                required_checks: vec!["build".into(), "test (linux)".into(), "test (macos)".into()],
                required_approvals: Some(1),
                threads_must_resolve: true,
                complete: true,
            }),
            below: None,
        }),
        opinions: Some(Opinionated {
            total: opinionated.len() as u64,
            reviews: opinionated,
        }),
        reviews: all.clone(),
        requested_reviewers: asked(now, p.number)
            .map(|_| ME.to_owned())
            .into_iter()
            .collect(),
        requested_total: u64::from(asked(now, p.number).is_some()),
        threads_total: threads.len() as u64,
        threads,
        thread_commits: written_on
            .into_iter()
            .map(|(t, oid)| (t.to_owned(), Some(oid)))
            .collect(),
        merge_oid: Some(None),
        stack_layers: None,
        conversation: Some(Conversation {
            total: conversation.len() as u64,
            reviews: None,
            comments: conversation,
        }),
        life: Some(crate::life::Life {
            reviews_total: all.len() as u64,
            journey: Some(crate::life::JourneyFacts {
                approvals_total: approvals.len() as u64,
                approvals,
                ..Default::default()
            }),
            reviews: all,
            // A merged PR's merge, as GitHub gives it.
            merged_at_ms: (p.state == PrState::Merged).then(|| now - p.upd),
            closed_at_ms: (p.state == PrState::Merged).then(|| now - p.upd),
        }),
    }
}

/// The PR view, or a preview, of any PR of the world.
pub fn pr_view(now: Time, number: u64) -> PrView {
    let p = find(number);
    let body = body(p);
    let detail = detail(now, p);
    let files = (p.number == 4812).then(|| {
        let d = diff(now);
        std::sync::Arc::new(FileList {
            head_oid: head(4812),
            base_ref: "main".into(),
            total: d.files.len() as u64,
            files: d
                .files
                .iter()
                .map(|f| ChangedFile {
                    path: f.path.clone(),
                    additions: f.additions,
                    deletions: f.deletions,
                    change: Some(if f.status == crate::diff::FileStatus::Added {
                        ChangeType::Added
                    } else {
                        ChangeType::Modified
                    }),
                })
                .collect(),
            fetched_at_ms: now.read(MIN),
        })
    });
    let overlap = (p.state == PrState::Open).then(|| crate::overlap::ForPr {
        base: "main".into(),
        with: if p.number == 4812 {
            vec![(pr(now, 4815), vec!["src/middleware/auth.rs".into()])]
        } else {
            vec![]
        },
        compared: 3,
        not_known: 0,
        complete: true,
    });
    // A merged PR's landing, as the landed store holds it: the world holds
    // the last 24 hours.
    let landing = (p.state == PrState::Merged).then(|| {
        let at = LANDINGS.iter().position(|n| *n == number);
        crate::landed::PrLanding {
            commits: at.map(|at| landed_row(now, at)).into_iter().collect(),
            branch: Some("main".into()),
            synced: true,
            read_ms: Some(now.read(MIN)),
            releases_read_ms: Some(now.read(MIN)),
            // The cache reads a rollup with a landed commit only.
            rollup: match (at, red(number)) {
                (None, _) => crate::landed::Rollup::NotRead,
                (Some(_), true) => crate::landed::Rollup::Failure,
                (Some(_), false) => crate::landed::Rollup::Success,
            },
            rhythm: None,
            unreleased: None,
        }
    });
    PrView {
        drift: None,
        standing: None,
        code: std::sync::Arc::new(crate::cache::bodies_code(Some(&detail))),
        doc: std::sync::Arc::new(crate::markdown::Doc::parse(&body)),
        body,
        node_id: format!("PR_kwDO{number}"),
        since_review: None,
        landing,
        detail: Some(detail),
        files,
        overlap,
        summary: summary(now, p),
        checked: None,
        main_ci_time: None,
        review_wait: None,
    }
    // Where it stands, by the one rule of the real cache (NEX-438).
    .with_standing(now.ms())
}

// ---- :next ----

/// The PR snoozed in `:next` when the world starts.
pub const SNOOZED: [u64; 1] = [2214];

/// The queue as the session derives it from the cache, with the PRs
/// of `snoozed` apart (`next::split` keeps them so). With `follows`, what
/// is followed and left its path is in it too (NEX-438).
pub fn next(
    now: Time,
    snoozed: &std::collections::BTreeSet<u64>,
    follows: &crate::follows::Choices,
) -> crate::next::Shown {
    use crate::next::{Inputs, Shown, Source, derive};
    let of = |ns: &[u64]| ns.iter().map(|n| pr(now, *n)).collect::<Vec<_>>();
    let details = MINE
        .iter()
        .chain(&REVIEWED)
        .map(|n| {
            let detail = crate::next::NextDetail::from(detail(now, find(*n)));
            (pr(now, *n).id, detail)
        })
        .collect();
    // Where each row stands, as the session's read gives it (#883): the
    // world holds a detail of every PR's head.
    let standings = (ASKING.iter().chain(&MINE).chain(&REVIEWED))
        .filter_map(|n| {
            let view = pr_view(now, *n);
            Some((view.summary.id, view.standing?))
        })
        .collect();
    let mut queue = derive(
        Inputs {
            review_requested: section(now).prs,
            mine: of(&MINE),
            reviewed: of(&REVIEWED),
            syncs: Source::ALL
                .iter()
                .map(|s| (*s, Some(synced(now))))
                .collect(),
            details,
            me: Some(ME.into()),
            issues: Default::default(),
            standings,
            followed: Some(std::sync::Arc::new(followed(now, follows))),
        },
        now.ms(),
    );
    let (snoozed, rows) = std::mem::take(&mut queue.rows)
        .into_iter()
        .partition(|r| snoozed.contains(&r.pr.id.number));
    queue.rows = rows;
    Shown {
        queue,
        snoozed,
        ..Default::default()
    }
}

// ---- #4812's diff ----

/// `src/session.rs`, its first hunk: from commit 1.
const SESSION_STRUCT: &str = "@@ -24 +24 @@ pub struct State {
 pub struct Session {
     client: Arc<AuthClient>,
-    state: tokio::sync::Mutex<State>,
+    state: tokio::sync::RwLock<State>,
+    refresh: crate::lock::SingleFlight,
     clock: Arc<dyn Clock>,
 }";

/// `src/session.rs`, its second hunk: commit 2.
const SESSION_TOKEN: &str = "@@ -80 +81 @@ impl Session {
     pub async fn token(&self) -> Result<Token> {
-        let mut state = self.state.lock().await;
-        if !state.token.expired(self.clock.now()) {
-            return Ok(state.token.clone());
+        if let Some(token) = self.fresh().await {
+            return Ok(token);
         }
-        let token = self.client.refresh(&state.refresh_token).await?;
+        let _flight = self.refresh.acquire().await;
+        // Another request may have refreshed while this one waited.
+        if let Some(token) = self.fresh().await {
+            return Ok(token);
+        }
+        let refresh_token = self.state.read().await.refresh_token.clone();
+        let token = self.client.refresh(&refresh_token).await?;
+        let mut state = self.state.write().await;
         state.token = token.clone();
-        tracing::debug!(user = %state.user, \"token refreshed\");
+        tracing::debug!(user = %state.user, \"token refreshed once\");
         Ok(token)
     }

-    pub fn user(&self) -> String {
-        self.state.blocking_lock().user.clone()
+    /// The stored token, if it has not expired.
+    async fn fresh(&self) -> Option<Token> {
+        let state = self.state.read().await;
+        (!state.token.expired(self.clock.now())).then(|| state.token.clone())
+    }
+
+    pub async fn user(&self) -> String {
+        self.state.read().await.user.clone()
     }
 }";

fn session_patch() -> String {
    format!("{SESSION_STRUCT}\n{SESSION_TOKEN}")
}

const LIB_PATCH: &str = "@@ -6 +6 @@
 pub mod auth;
 pub mod clock;
+pub mod lock;
 pub mod middleware;
 pub mod session;";

const LOCK_PATCH: &str = "@@ -0 +1 @@
+//! One token refresh in flight per session (#4779).
+
+use tokio::sync::{Mutex, MutexGuard};
+
+/// Lets one task refresh while the others wait for its token.
+#[derive(Debug, Default)]
+pub struct SingleFlight {
+    inner: Mutex<()>,
+}
+
+impl SingleFlight {
+    pub fn new() -> Self {
+        Self::default()
+    }
+
+    /// Waits for the refresh in flight, if one runs. Hold the guard
+    /// for the whole refresh: a waiter then reads the new token.
+    pub async fn acquire(&self) -> MutexGuard<'_, ()> {
+        self.inner.lock().await
+    }
+}";

const AUTH_PATCH: &str = "@@ -40 +40 @@ pub async fn authenticate(
     let claims = verify(&jwks, bearer)?;
     let session = sessions.get(&claims.sub).await?;
-    let token = match session.cached_token() {
-        Some(t) if !t.expired(clock.now()) => t,
-        _ => {
-            let t = session.refresh().await?;
-            session.store(t.clone()).await;
-            t
-        }
-    };
+    // The session refreshes, once for all waiting requests.
+    let token = session.token().await?;
+    tracing::trace!(user = %claims.sub, \"token ready\");
     req.extensions_mut().insert(token);
     Ok(next.run(req).await)
 }";

const TEST_PATCH: &str = "@@ -0 +1 @@
+use std::time::Duration;
+
+use api_gateway::session::Session;
+use api_gateway::testing::{FakeIdp, FrozenClock};
+
+/// Two requests see the expired token at once: the IdP must see one
+/// refresh, and both requests the same new token.
+#[tokio::test]
+async fn two_requests_refresh_once() {
+    let idp = FakeIdp::slow(Duration::from_millis(50));
+    let session = Session::expired(idp.client(), FrozenClock::at(1_000));
+
+    let (a, b) = tokio::join!(session.token(), session.token());
+
+    assert_eq!(a.unwrap(), b.unwrap());
+    assert_eq!(idp.refreshes(), 1, \"token refreshed twice\");
+}
+
+/// A refresh that fails lets the next request try again.
+#[tokio::test]
+async fn a_failed_refresh_is_not_kept() {
+    let idp = FakeIdp::failing_once();
+    let session = Session::expired(idp.client(), FrozenClock::at(1_000));
+
+    assert!(session.token().await.is_err());
+    assert!(session.token().await.is_ok());
+    assert_eq!(idp.refreshes(), 2);
+}";

/// A patch as GitHub sends it: each hunk head counts its lines, and
/// an empty context line is one space.
fn counted(raw: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut head: Option<(usize, String, String, String)> = None;
    let (mut old, mut new) = (0, 0);
    let close = |out: &mut Vec<String>,
                 head: &mut Option<(usize, String, String, String)>,
                 old: u64,
                 new: u64| {
        if let Some((at, a, c, rest)) = head.take() {
            out[at] = format!("@@ -{a},{old} +{c},{new} @@{rest}");
        }
    };
    for l in raw.trim_end_matches('\n').lines() {
        if let Some(h) = l.strip_prefix("@@ -") {
            close(&mut out, &mut head, old, new);
            let (ranges, rest) = h.split_once(" @@").unwrap();
            let (a, c) = ranges.split_once(" +").unwrap();
            head = Some((out.len(), a.into(), c.into(), rest.into()));
            (old, new) = (0, 0);
            out.push(String::new());
            continue;
        }
        let l = if l.is_empty() { " " } else { l };
        match l.as_bytes()[0] {
            b'+' => new += 1,
            b'-' => old += 1,
            b' ' => {
                old += 1;
                new += 1;
            }
            _ => panic!("not a patch line: {l:?}"),
        }
        out.push(l.to_owned());
    }
    close(&mut out, &mut head, old, new);
    out.join("\n")
}

/// Lines added and removed by `raw`.
fn counts(raw: &str) -> (u64, u64) {
    let patch = counted(raw);
    let n = |c: char| patch.lines().filter(|l| l.starts_with(c)).count() as u64;
    (n('+'), n('-'))
}

/// The new-side line of the first line that holds `needle`, and the
/// diff hunk GitHub sends with a comment on it: its hunk up to there.
fn at_line(raw: &str, needle: &str) -> (u64, String) {
    let patch = counted(raw);
    let mut hunk: Vec<&str> = Vec::new();
    let mut new = 0;
    for l in patch.lines() {
        if let Some(h) = l.strip_prefix("@@ -") {
            let plus = h.split(' ').nth(1).unwrap();
            new = plus[1..].split(',').next().unwrap().parse::<u64>().unwrap() - 1;
            hunk = vec![l];
            continue;
        }
        hunk.push(l);
        if !l.starts_with('-') {
            new += 1;
            if l.contains(needle) {
                return (new, hunk.join("\n"));
            }
        }
    }
    panic!("{needle} is not in the patch")
}

/// #4812's diff, its files by path, as GitHub sends them.
pub fn diff(now: Time) -> crate::diff::PrDiff {
    use crate::diff::{FileDiff, FileStatus};
    let file = |path: &str, status: &str, raw: &str| {
        let (additions, deletions) = counts(raw);
        FileDiff {
            path: path.into(),
            previous_path: None,
            status: FileStatus::parse(status),
            additions,
            deletions,
            patch: Some(counted(raw)),
            blob_oid: Some(sha(path)),
        }
    };
    let files = vec![
        file("src/lib.rs", "modified", LIB_PATCH),
        file("src/lock.rs", "added", LOCK_PATCH),
        file("src/middleware/auth.rs", "modified", AUTH_PATCH),
        file("src/session.rs", "modified", &session_patch()),
        file("tests/refresh.rs", "added", TEST_PATCH),
    ];
    crate::diff::PrDiff {
        head_oid: head(4812),
        base_oid: landing_oid(REBASED),
        base_ref: Some("main".into()),
        files_total: files.len() as u64,
        files,
        fetched_at_ms: now.read(MIN),
        blob_oids_known: true,
    }
}

/// The order the viewer keeps for diffs (`O`): the largest file first.
pub const ORDER: crate::diff::order::Order = crate::diff::order::Order::Largest;

/// GitHub's Viewed marks of #4812: I looked at the test.
pub fn viewed(now: Time) -> crate::diff::ViewedFiles {
    use crate::diff::Viewed;
    crate::diff::ViewedFiles {
        head_oid: head(4812),
        files: diff(now)
            .files
            .iter()
            .map(|f| {
                let v = if f.path.starts_with("tests") {
                    Viewed::Viewed
                } else {
                    Viewed::Unviewed
                };
                (f.path.clone(), v)
            })
            .collect(),
        complete: true,
        fetched_at_ms: now.read(MIN),
    }
}

/// Syntax colour of each line of #4812's diff, as the session sends
/// it: each hunk's lines coloured in order.
pub fn colours(now: Time, paths: &[String]) -> Vec<(String, Vec<crate::syntax::LineColours>)> {
    diff(now)
        .files
        .iter()
        .filter(|f| paths.contains(&f.path))
        .filter_map(|f| {
            let hunks = crate::diff::parse_patch(f.patch.as_deref()?).ok()?;
            let texts: Vec<&str> = hunks
                .iter()
                .flat_map(|h| &h.lines)
                .map(|l| l.text.as_str())
                .collect();
            Some((f.path.clone(), crate::syntax::colour_text(&f.path, &texts)?))
        })
        .collect()
}

/// #4812's size: its diff's.
fn diff_size() -> (u64, u64, u64) {
    // The sizes do not depend on when the diff was read.
    let d = diff(Time::film(0));
    (
        d.files.iter().map(|f| f.additions).sum(),
        d.files.iter().map(|f| f.deletions).sum(),
        d.files.len() as u64,
    )
}

// ---- #4812's x-ray ----

/// The landing #4812 was rebased on, 20 h ago.
const REBASED: u64 = 4798;
/// #4812's force push: the rebase, a few minutes after `REBASED` landed.
const FORCE_PUSHED: i64 = 20 * HOUR + 5 * MIN;

pub fn commit_oid(n: u64) -> String {
    if n == 4 {
        head(4812)
    } else {
        sha(&format!("4812 commit {n}"))
    }
}

/// #4812's commits, oldest first: headline, authored and committed
/// ago, and the files each changed with their patches. Together they
/// are the PR's diff. Commits 1 and 2 were rebased at the force push.
#[allow(clippy::type_complexity)]
fn commits_4812() -> Vec<(
    &'static str,
    i64,
    i64,
    Vec<(&'static str, &'static str, String)>,
)> {
    vec![
        (
            "Add a single-flight lock for session refresh",
            2 * DAY + 40 * MIN,
            FORCE_PUSHED,
            vec![
                ("src/lib.rs", "modified", LIB_PATCH.into()),
                ("src/lock.rs", "added", LOCK_PATCH.into()),
                ("src/session.rs", "modified", SESSION_STRUCT.into()),
            ],
        ),
        (
            "Hold the session lock only while the token is read",
            2 * DAY + 15 * MIN,
            FORCE_PUSHED,
            vec![("src/session.rs", "modified", SESSION_TOKEN.into())],
        ),
        (
            "Add a test for two refreshes at once",
            3 * HOUR,
            3 * HOUR,
            vec![("tests/refresh.rs", "added", TEST_PATCH.into())],
        ),
        (
            "Let the session refresh for the auth middleware",
            12 * MIN,
            12 * MIN,
            vec![("src/middleware/auth.rs", "modified", AUTH_PATCH.into())],
        ),
    ]
}

/// #4812's branch, as the host's push events give it: created with
/// v1, rebased (v2), then two pushes. The x-ray and activity read it.
fn pushes_4812() -> Vec<(i64, &'static str, Option<String>, String)> {
    vec![
        (2 * DAY + MIN, "branch_creation", None, reviewed_head(4812)),
        (
            FORCE_PUSHED,
            "force_push",
            Some(reviewed_head(4812)),
            commit_oid(2),
        ),
        (3 * HOUR, "push", Some(commit_oid(2)), commit_oid(3)),
        (12 * MIN, "push", Some(commit_oid(3)), commit_oid(4)),
    ]
}

pub fn xray(now: Time) -> crate::xray::Stored {
    use crate::xray::versions::{
        BranchEvents, BranchPush, CiState as Cs, CommitFacts, EventKind, Facts, MyReview, PushKind,
        Review, ReviewState, TimelineEvent,
    };
    use crate::xray::{Commit, CommitFile, CommitFiles, CommitList, LineCounts, Stored};
    let commits = commits_4812();
    let mut list = CommitList {
        head_oid: head(4812),
        commits: commits
            .iter()
            .enumerate()
            .map(|(i, (headline, authored, committed, files))| {
                let (additions, deletions) = files.iter().fold((0, 0), |(a, d), f| {
                    let (fa, fd) = counts(&f.2);
                    (a + fa, d + fd)
                });
                Commit {
                    oid: commit_oid(i as u64 + 1),
                    headline: (*headline).into(),
                    author_name: Some("Max Ochre".into()),
                    author_login: Some(MAX.into()),
                    authored_at_ms: Some(now - *authored),
                    committed_at_ms: now - *committed,
                    additions,
                    deletions,
                    changed_files: Some(files.len() as u64),
                    facts: Some(CommitFacts {
                        // The last push met main's red test.
                        ci: Some(if i == 3 { Cs::Failure } else { Cs::Success }),
                        parent_count: 1,
                        first_parent: Some(if i == 0 {
                            landing_oid(REBASED)
                        } else {
                            commit_oid(i as u64)
                        }),
                    }),
                }
            })
            .collect(),
        total: commits.len() as u64,
        fetched_at_ms: now.read(MIN),
        versions: None,
    };
    let files = commits
        .iter()
        .enumerate()
        .map(|(i, c)| {
            (
                commit_oid(i as u64 + 1),
                CommitFiles {
                    files: c
                        .3
                        .iter()
                        .map(|(path, status, raw)| {
                            let (additions, deletions) = counts(raw);
                            CommitFile {
                                path: (*path).into(),
                                previous_path: None,
                                status: crate::diff::FileStatus::parse(status),
                                lines: Some(LineCounts {
                                    additions,
                                    deletions,
                                }),
                                patch: None,
                            }
                        })
                        .collect(),
                    complete: true,
                    fetched_at_ms: now.read(MIN),
                    patches: false,
                },
            )
        })
        .collect();
    let reviews: Vec<Review> = reviews_4812()
        .into_iter()
        .enumerate()
        .map(|(i, (who, ago, commit))| Review {
            id: format!("PRR_{}", i + 1),
            author: Some(who.into()),
            state: ReviewState::Commented,
            submitted_at_ms: Some(now - ago),
            commit: Some(commit),
        })
        .collect();
    let facts = Facts {
        base_oid: landing_oid(REBASED),
        base_ref: None,
        opened_at_ms: now - find(4812).opened,
        events: vec![TimelineEvent {
            id: "HRFPE_1".into(),
            kind: EventKind::HeadForcePush,
            at_ms: now - FORCE_PUSHED,
            actor: Some(MAX.into()),
            before: Some(reviewed_head(4812)),
            before_headline: Some(commits[1].0.into()),
            before_ci: Some(Cs::Success),
            after: Some(commit_oid(2)),
            after_ci: Some(Cs::Success),
            from_ref: None,
            to_ref: None,
            automatic: false,
        }],
        events_listed: 1,
        events_total: 1,
        reviews_listed: reviews.len() as u64,
        reviews_total: reviews.len() as u64,
        reviews,
    };
    let mine = MyReview::At {
        oid: reviewed_head(4812),
        at_ms: now - DAY,
    };
    let branch = BranchEvents {
        covered_from_ms: now - 90 * DAY,
        covered_to_ms: now.read(40_000),
        pushes: pushes_4812()
            .into_iter()
            .map(|(ago, kind, before, after)| BranchPush {
                at_ms: now - ago,
                kind: match kind {
                    "branch_creation" => PushKind::Created,
                    "force_push" => PushKind::ForcePush,
                    _ => PushKind::Push,
                },
                before,
                after,
                actor: Some(MAX.into()),
            })
            .collect(),
    };
    let versions = crate::xray::Versions::derive(&list, &facts, Some(&branch), &mine);
    list.versions = Some(facts);
    use crate::xray::compare::Step;
    let step = |raw: &[&str]| {
        let (additions, deletions) = raw
            .iter()
            .map(|r| counts(r))
            .fold((0, 0), |(a, d), (x, y)| (a + x, d + y));
        Step::Size {
            additions,
            deletions,
            files: raw.len(),
            not_counted: 0,
        }
    };
    // v1 to v2: the rebase also changed commit 2. Only this step is
    // not one of the PR's patches: the patch between v1's and v2's
    // own changes.
    const AMENDED: &str = "@@ -88 +88 @@
-        let token = self.client.refresh(&state.refresh_token).await?;
-        let mut state = self.state.write().await;
-        state.token = token.clone();
+        let refresh_token = self.state.read().await.refresh_token.clone();
+        let token = self.client.refresh(&refresh_token).await?;
+        let mut state = self.state.write().await;
+        state.token = token.clone();
+        tracing::debug!(user = %state.user, \"token refreshed once\");
+    }
+";
    Stored {
        left: Default::default(),
        steps: [
            ((reviewed_head(4812), commit_oid(2)), step(&[AMENDED])),
            ((commit_oid(2), commit_oid(3)), step(&[TEST_PATCH])),
            ((commit_oid(3), commit_oid(4)), step(&[AUTH_PATCH])),
        ]
        .into(),
        commits: Some(list),
        versions: Some(versions),
        files,
    }
}

// ---- followed ----

/// What the demo follows (NEX-438): my PRs, open and merged, by
/// themselves, and others' that I chose, with where each stands.
pub fn followed(now: Time, choices: &crate::follows::Choices) -> crate::followed::FollowedView {
    use crate::followed::{FollowedRow, What};
    use crate::follows::Key;
    // By the real rule (`follows::set`): mine by themselves, and the
    // choices of this run.
    let mine: Vec<PrId> = (PRS.iter())
        .filter(|p| p.author == ME)
        .map(|p| pr(now, p.number).id)
        .collect();
    let rows = (crate::follows::set(&mine, choices).into_iter())
        .filter_map(|(key, follow, _)| {
            let Key::Pr(id) = key else {
                return None;
            };
            let p =
                (PRS.iter()).find(|p| p.number == id.number && repo_id(p.repo) == id.repo_db_id)?;
            let view = pr_view(now, p.number);
            Some(FollowedRow {
                what: What::Pr(id, Some(Box::new(view.summary.clone()))),
                repo: full(p.repo),
                follow,
                past_end: false,
                standing: view.standing,
                title: None,
                waits: None,
                fix_row: None,
            })
        })
        .collect();
    crate::followed::FollowedView {
        rows,
        read_at_ms: Some(now.read(MIN)),
        held_out: Some(0),
        problem: None,
    }
}

/// The others' PRs that the demo's user follows: one released, one whose
/// CI on main failed, one in review.
const FOLLOWED: [u64; 3] = [9914, 4790, 4812];

/// The follow file the demo starts with: `FOLLOWED`, chosen.
pub fn follows() -> crate::follows::Choices {
    let now = Time::film(0);
    (FOLLOWED.iter())
        .map(|n| {
            let choice = crate::follows::Choice {
                how: crate::follows::How::Follow,
                at_ms: 0,
            };
            (pr(now, *n).id.to_string(), choice)
        })
        .collect()
}

// ---- shipped ----

/// The census of my PRs (NEX-440), as the cache gives it: each PR of mine
/// that one of the four searches lists by its dates, newest opened first,
/// with where it stands (`pr_view`). What came of each, the counts and
/// the groups are `crate::shipped`'s rules.
pub fn census(now: Time, days: u32) -> crate::shipped::Stored {
    use crate::shipped::{CensusPr, Kind, Listed, Row, Search, Stored, release_unknown, window};
    let (from_ms, to_ms) = window(days, now.ms());
    let within = |at: i64| (from_ms..=to_ms).contains(&at);
    let mut rows: Vec<Row> = (PRS.iter())
        .filter(|p| p.author == ME)
        .map(|p| {
            let view = pr_view(now, p.number);
            let s = view.summary;
            let life = view.detail.and_then(|d| d.life);
            let merged_at_ms = life.as_ref().and_then(|l| l.merged_at_ms);
            let details = s.details.as_ref();
            Row {
                listed: Listed {
                    merged: merged_at_ms.is_some_and(within),
                    // No PR of the world closed without a merge.
                    closed: false,
                    created: within(s.created_at_ms),
                    open_before: s.state == PrState::Open && s.created_at_ms < from_ms,
                },
                pr: CensusPr {
                    repo: crate::cache::RepoRecord {
                        db_id: s.id.repo_db_id,
                        node_id: format!("R_{}", s.id.repo_db_id),
                        full_name: s.pr_ref.full_name.clone(),
                        is_private: false,
                    },
                    number: p.number,
                    node_id: view.node_id,
                    // The demo holds no link to GitHub (`demo::DENIED`).
                    // Every view builds a PR's link from its repo.
                    url: String::new(),
                    state: s.state,
                    is_draft: s.is_draft,
                    created_at_ms: s.created_at_ms,
                    merged_at_ms,
                    closed_at_ms: life.as_ref().and_then(|l| l.closed_at_ms),
                    head_ref: details.and_then(|d| d.head_ref.clone()),
                    base_ref: details.and_then(|d| d.base_ref.clone()),
                    merge_oid: (view.landing.as_ref())
                        .and_then(|l| l.commits.first())
                        .map(|tip| tip.oid.clone()),
                    labels: s.labels.iter().map(|l| l.name.clone()).collect(),
                    labels_whole: s.labels_whole,
                },
                standing: view.standing,
                release_unknown: view.landing.as_ref().is_some_and(release_unknown),
                title: Some(s.title.clone()),
                id: s.id.clone(),
                open_row: (s.state == PrState::Open).then(|| Box::new(s)),
            }
        })
        .filter(|r| r.listed != Listed::default())
        .collect();
    rows.sort_by_key(|r| {
        (
            std::cmp::Reverse(r.pr.created_at_ms),
            r.id.repo_db_id,
            r.id.number,
        )
    });
    // Each search read every row that it lists.
    let searches = (Kind::ALL.into_iter())
        .map(|kind| {
            let lists = |r: &&Row| match kind {
                Kind::Merged => r.listed.merged,
                Kind::Closed => r.listed.closed,
                Kind::Created => r.listed.created,
                Kind::OpenBefore => r.listed.open_before,
            };
            let n = rows.iter().filter(lists).count() as u64;
            Search {
                kind,
                total: n,
                read: n,
                hidden: 0,
            }
        })
        .collect();
    Stored {
        days,
        from_ms,
        to_ms,
        read_at_ms: now.read(MIN),
        scopes: "read:org,repo".into(),
        searches,
        rows,
    }
}

// ---- landed ----

/// Each landing in the last 24 hours, newest first, by PR number.
const LANDINGS: &[u64] = &[
    9918, 4809, 1207, 4805, 4790, 4801, 316, 2207, 9914, 1201, 4798, 9910,
];

/// Landings whose Tests failed: main is red since #4790.
fn red(number: u64) -> bool {
    matches!(number, 4809 | 4805 | 4790)
}

/// #9918's Tests failed once, then passed on a re-run.
const RETRIED: u64 = 9918;

pub fn landing_oid(number: u64) -> String {
    sha(&format!("landing {number}"))
}

fn release(p: &Pr) -> Release {
    let tag = |name: &str| Release::Tag {
        name: name.into(),
        prerelease: false,
    };
    match p.number {
        9918 | 4809 | 1207 | 4805 | 4790 => Release::NotYet,
        4801 | 4798 => tag("v2.14.0"),
        316 => Release::NoReleases,
        2207 => tag("v5.3.1"),
        9914 | 9910 => tag("v3.42.0"),
        1201 => tag("v1.18.0"),
        _ => Release::Unknown,
    }
}

/// The workflows each landing runs, with how long each took. Tests'
/// time varies by landing.
fn workflows(number: u64) -> [(&'static str, i64); 4] {
    [
        ("Tests", (5 + number % 7) as i64 * MIN),
        ("Build", 4 * MIN),
        ("Docker", 6 * MIN),
        ("Lint", 2 * MIN),
    ]
}

/// A run's ID: its landing's place in `LANDINGS` and its workflow's.
fn run_id(landing: usize, workflow: usize) -> u64 {
    7_210_000 + landing as u64 * 10 + workflow as u64 + 1
}

/// The landing and workflow of run `id`.
/// `None`: the run is not of the world.
fn run_of(id: u64) -> Option<(usize, usize)> {
    let n = id.checked_sub(7_210_001)?;
    let (landing, workflow) = ((n / 10) as usize, (n % 10) as usize);
    (landing < LANDINGS.len() && workflow < 4).then_some((landing, workflow))
}

/// When the runs of a landing start: created 10 s after it lands,
/// started 15 s later.
fn runs_start(now: Time, number: u64) -> i64 {
    now - find(number).upd + 25_000
}

fn workflow_runs(now: Time, landing: usize) -> Vec<crate::landed::WorkflowRun> {
    let number = LANDINGS[landing];
    let start = runs_start(now, number);
    let mut runs: Vec<_> = workflows(number)
        .iter()
        .enumerate()
        .map(|(w, (name, took))| {
            let failed = w == 0 && red(number);
            crate::landed::WorkflowRun {
                run_id: run_id(landing, w),
                workflow_id: w as u64 + 1,
                name: (*name).into(),
                event: "push".into(),
                head_sha: landing_oid(number),
                status: "completed".into(),
                conclusion: Some(if failed { "failure" } else { "success" }.into()),
                attempt: if w == 0 && number == RETRIED { 2 } else { 1 },
                attempt_given: true,
                created_at_ms: start - 15_000,
                started_at_ms: Some(start),
                updated_at_ms: Some(start + took),
            }
        })
        .collect();
    // Worst first, then by name, as `ci_of` counts them.
    runs.sort_by_key(|r| (r.conclusion.as_deref() != Some("failure"), r.name.clone()));
    runs
}

fn red_tests(now: Time, number: u64) -> Vec<RedWorkflow> {
    let first = 4790;
    vec![RedWorkflow {
        name: "Tests".into(),
        red_since: (number != first).then(|| landing_oid(first)),
        last_green: Some(landing_oid(4801)),
        green_before: number == first,
        runs_from_ms: Some(now - 90 * DAY),
        changes: vec![crate::landed::Change {
            oid: landing_oid(first),
            pr: PrLink::Pr(first),
        }],
        changes_total: 1,
        green_again: None,
        green_on_retry: None,
        still_red: true,
        first_red_at_ms: Some(now - find(first).upd),
        last_run_ms: None,
        no_run_after: None,
        not_named_after: None,
    }]
}

fn landed_row(now: Time, landing: usize) -> LandedRow {
    let number = LANDINGS[landing];
    let p = find(number);
    let runs = workflow_runs(now, landing);
    let ci = if red(number) { Ci::Fail } else { Ci::Pass };
    let first = runs.iter().map(|r| r.created_at_ms).min().unwrap();
    let last = runs.iter().filter_map(|r| r.updated_at_ms).max().unwrap();
    let mut checks: Vec<String> = runs.iter().map(|r| r.name.clone()).collect();
    checks.sort();
    LandedRow {
        closes: Vec::new(),
        followed: None,
        reverted_at_ms: None,
        repo: full(p.repo),
        oid: landing_oid(number),
        headline: format!("{} (#{number})", p.title),
        author_login: Some(p.author.into()),
        landed_at_ms: now - p.upd,
        kind: "pr_merge".into(),
        actor_login: Some(merger(p).into()),
        position: 0,
        pr: PrLink::Pr(number),
        ci,
        failed: if red(number) {
            vec!["Tests".into()]
        } else {
            vec![]
        },
        release: release(p),
        seq: Some(10_000 - p.upd / MIN),
        rewritten: false,
        released_after_ms: None,
        fetched_at_ms: now - p.upd + 20_000,
        red: if red(number) {
            red_tests(now, number)
        } else {
            vec![]
        },
        reverts: RevertLink::None,
        reverts_also: Vec::new(),
        reverted_by: RevertLink::None,
        revert: crate::landed::RevertState::None,
        retention: crate::ci::Retention { days: Some(90) },
        pr_facts: Some(PrFacts {
            title: p.title.into(),
            author_login: Some(p.author.into()),
            author_kind: kind(p.author),
            person_reviewed: None,
        }),
        size: Some(size_of(p)),
        ci_on: None,
        cancelled: vec![],
        passed_on_retry: if number == RETRIED {
            vec!["Tests".into()]
        } else {
            vec![]
        },
        retry_not_known: false,
        checks,
        timing: crate::landed::CiTiming {
            took_ms: Some(last - first),
            queued_ms: Some(15_000),
            ended_at_ms: Some(last),
            actions: crate::landed::Actions::Green,
        },
        failed_checks: vec![],
        repo_db_id: repo_id(p.repo),
        mapped_seq: 10_000 - p.upd / MIN,
        new: false,
        stable: None,
    }
}

/// Each workflow on each repo's main over the window, from the runs.
fn health(now: Time, rows: &[LandedRow]) -> crate::landed::health::Health {
    use crate::landed::health::{Check, Health, Now, Point, run_mark};
    let points: Vec<Point> = rows
        .iter()
        .map(|r| Point {
            oid: r.oid.clone(),
            pr: r.pr,
            landed_at_ms: r.landed_at_ms,
        })
        .collect();
    let runs: Vec<_> = (0..rows.len()).map(|i| workflow_runs(now, i)).collect();
    let mut checks = Vec::new();
    for repo in REPOS {
        for (name, _) in workflows(0) {
            // Oldest first.
            let marks = (0..rows.len())
                .rev()
                .filter(|i| rows[*i].repo == full(repo))
                .map(|i| {
                    let run = runs[i].iter().find(|r| r.name == name).unwrap();
                    let retried = run.attempt > 1;
                    (
                        &points[i],
                        run_mark(&run.status, run.conclusion.as_deref(), retried),
                    )
                })
                .collect();
            let check = Check {
                repo: full(repo),
                name: name.into(),
                actions: true,
                now: Now::NotKnown,
                since: None,
                streaks: vec![],
                retries: None,
                complete: true,
            };
            checks.push((check, marks));
        }
    }
    Health::of(checks, now.ms() - DAY, now.ms())
}

/// The landed row of PR `number`, one of `LANDINGS`.
fn landing_of(now: Time, number: u64) -> LandedRow {
    let at = LANDINGS.iter().position(|n| *n == number).unwrap();
    landed_row(now, at)
}

/// The newest landing whose CI failed.
fn red_tip(now: Time) -> LandedRow {
    landing_of(now, *LANDINGS.iter().find(|n| red(**n)).unwrap())
}

pub fn landed(now: Time) -> Feed {
    use crate::landed::{HOUR_MS, Hour, Hours, Took};
    // The window moves with now: a landing leaves it when it is a day old.
    let since_ms = now.ms() - DAY;
    let rows: Vec<LandedRow> = (0..LANDINGS.len())
        .map(|i| landed_row(now, i))
        .filter(|r| r.landed_at_ms >= since_ms)
        .collect();
    let first_ms = since_ms.div_euclid(HOUR_MS) * HOUR_MS;
    let mut hours = vec![
        Hour {
            landed: 0,
            red: false,
            read: true,
        };
        25
    ];
    for r in &rows {
        let i = usize::try_from((r.landed_at_ms - first_ms) / HOUR_MS).unwrap();
        hours[i].landed += 1;
        hours[i].red |= r.ci == Ci::Fail;
    }
    let facts = crate::landed::WindowFacts {
        reverted: 0,
        took: {
            let mut by_repo: std::collections::BTreeMap<String, Vec<_>> = Default::default();
            for r in &rows {
                by_repo.entry(r.repo.clone()).or_default().push(r.timing);
            }
            by_repo
                .into_iter()
                .map(|(repo, t)| (repo.clone(), Took::of(repo_id(&repo), &t)))
                .collect()
        },
        main: crate::landed::MainState {
            red: vec![crate::ci::BranchRow {
                tip: red_tip(now),
                newer: 0,
                red_since: crate::ci::RedSince::Commit {
                    oid: landing_oid(4790),
                    at_ms: Some(now - find(4790).upd),
                },
            }],
            repos: REPOS.len() as u64,
            unknown: 0,
        },
        hours: Hours { first_ms, hours },
        health: std::sync::Arc::new(health(now, &rows)),
        ..Default::default()
    };
    Feed {
        total: rows.len() as u64,
        failed: rows.iter().filter(|r| r.ci == Ci::Fail).count() as u64,
        rows,
        facts: Some(facts),
        since_ms,
        repos: REPOS.len() as u64,
        failing: 0,
        releases_failing: 0,
        unsynced: 0,
        synced_at_ms: Some(now.read(40_000)),
        sync_ended_ms: Some(now.read(30_000)),
        complete_since_ms: Some(now - 90 * DAY),
        ..Default::default()
    }
}

// ---- a landing's runs, their jobs and a log ----

/// The runs of the landing `oid` of `repo`. `None`: no landing of the
/// world.
pub fn runs(now: Time, repo: &str, oid: &str) -> Option<crate::landed::LandingRuns> {
    let landing = LANDINGS.iter().position(|n| landing_oid(*n) == oid)?;
    let row = landed_row(now, landing);
    if row.repo != repo {
        return None;
    }
    let runs = workflow_runs(now, landing);
    // The failing runs' jobs are stored (NEX-304).
    let stored = runs
        .iter()
        .filter(|r| r.outcome() == crate::checks::Outcome::Failed)
        .filter_map(|r| {
            let jobs = jobs(now, r.run_id)?;
            Some(crate::landed::RunJobs {
                run_id: r.run_id,
                total: jobs.len() as u64,
                failed: jobs.into_iter().filter(|j| j.failed()).collect(),
            })
        })
        .collect();
    Some(crate::landed::LandingRuns {
        repo: repo.into(),
        oid: oid.into(),
        runs,
        replaced: 0,
        ci: row.ci,
        landed_at_ms: Some(row.landed_at_ms),
        headline: Some(row.headline.clone()),
        retention: crate::ci::Retention { days: Some(90) },
        synced_at_ms: Some(now.read(40_000)),
        complete: true,
        settled: true,
        sync_failed: false,
        failed_checks: vec![],
        ci_on: None,
        jobs: stored,
    })
}

/// The jobs of a run: its ID times 10, plus the job's place.
/// The jobs of a run. `None`: the run is not of the world.
pub fn jobs(now: Time, run_id: u64) -> Option<Vec<crate::rerun::JobInfo>> {
    let (landing, workflow) = run_of(run_id)?;
    let number = LANDINGS[landing];
    let (name, took) = workflows(number)[workflow];
    let start = runs_start(now, number);
    let job = |j: u64, name: &str, ok: bool, took: i64| crate::rerun::JobInfo {
        id: run_id * 10 + j,
        name: name.into(),
        status: "completed".into(),
        conclusion: Some(if ok { "success" } else { "failure" }.into()),
        started_at_ms: Some(start),
        completed_at_ms: Some(start + took),
    };
    Some(if workflow == 0 {
        vec![
            job(1, "test (linux)", !red(number), took - 30_000),
            job(2, "test (macos)", true, took),
            job(3, "doc tests", true, 3 * MIN),
        ]
    } else {
        vec![job(1, &name.to_ascii_lowercase(), true, took)]
    })
}

/// The log of a failed `test (linux)` job: the TLS bump broke a test.
/// Its times fill the job, from its start.
/// The log of a failed job. `None`: the world holds no log for it
/// (only the failed test jobs of the red landings have one).
pub fn log(now: Time, job_id: u64) -> Option<crate::ci::JobLog> {
    let (landing, workflow) = run_of(job_id / 10)?;
    let number = LANDINGS[landing];
    if !(workflow == 0 && job_id % 10 == 1 && red(number)) {
        return None;
    }
    let job = jobs(now, job_id / 10)?.remove(0);
    let (start, end) = (
        job.started_at_ms.unwrap() / 1000,
        job.completed_at_ms.unwrap() / 1000,
    );
    // The build takes what the other steps leave.
    let build = end - start - 12;
    let mut t = start;
    let mut lines = Vec::new();
    let mut at = |text: &str, step: i64| {
        t += step;
        let frac = (t * 7919) % 10_000_000;
        lines.push(format!(
            "{}.{frac:07}Z {text}",
            utc(t * 1000).trim_end_matches('Z')
        ));
    };
    at("##[group]Run actions/checkout@v4", 0);
    at("Syncing repository: ochre-labs/api-gateway", 1);
    at("##[endgroup]", 2);
    at("##[group]Run actions/cache@v4", 0);
    at(
        "Cache restored from key: v0-rust-test-Linux-x64-5f1c2a9e",
        4,
    );
    at("##[endgroup]", 0);
    at("##[group]Run cargo test --locked --all-features", 0);
    at(
        "[command]/home/runner/.cargo/bin/cargo test --locked --all-features",
        0,
    );
    let crates = [
        ("rustls", "0.24.1"),
        ("tokio-rustls", "0.27.0"),
        ("hyper-rustls", "0.28.2"),
        ("reqwest", "0.13.1"),
        ("api-gateway", "2.14.0"),
    ];
    for (c, v) in crates {
        at(
            &format!("   Compiling {c} v{v}"),
            build / (crates.len() as i64 + 1),
        );
    }
    at(
        &format!(
            "    Finished `test` profile [unoptimized + debuginfo] target(s) in {}m {}s",
            build / 60,
            build % 60
        ),
        build - build / (crates.len() as i64 + 1) * crates.len() as i64,
    );
    at(
        "     Running unittests src/lib.rs (target/debug/deps/api_gateway-3f9c0d1e2a4b5c6d)",
        1,
    );
    at("", 0);
    let tests = [
        "auth::jwks::tests::caches_keys_for_ten_minutes",
        "auth::jwks::tests::refetches_on_unknown_kid",
        "client::retry::tests::backs_off_on_503",
        "client::tls::tests::loads_the_pem_bundle",
        "client::tls::tests::rejects_an_expired_cert",
        "client::tls::tests::accepts_a_rotated_cert",
        "cors::tests::admin_routes_allow_the_console_only",
        "session::tests::refresh_keeps_the_user",
    ];
    let failed = "client::tls::tests::accepts_a_rotated_cert";
    at(&format!("running {} tests", tests.len()), 0);
    for name in tests {
        let r = if name == failed { "FAILED" } else { "ok" };
        at(&format!("test {name} ... {r}"), 0);
    }
    at("", 2);
    at("failures:", 0);
    at("", 0);
    at(&format!("---- {failed} stdout ----"), 0);
    at(
        &format!("thread '{failed}' panicked at src/client/tls.rs:91:9:"),
        0,
    );
    at(
        "assertion `left == right` failed: handshake with the rotated cert",
        0,
    );
    at(
        "  left: Err(InvalidCertificate(UnsupportedSignatureAlgorithm))",
        0,
    );
    at(" right: Ok(())", 0);
    at(
        "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
        0,
    );
    at("", 0);
    at("", 0);
    at("failures:", 0);
    at(&format!("    {failed}"), 0);
    at("", 0);
    at(
        &format!(
            "test result: FAILED. {} passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.17s",
            tests.len() - 1
        ),
        0,
    );
    at("", 0);
    at("error: test failed, to rerun pass `--lib`", 0);
    at("##[error]Process completed with exit code 101.", 1);
    at("##[group]Post job cleanup.", 1);
    assert_eq!(t, end, "the log ends when its job does");
    let text = lines.join("\r\n") + "\r\n";
    Some(crate::ci::JobLog {
        total: text.len() as u64,
        bytes: text.into_bytes(),
        start: 0,
    })
}

// ---- :ci ----

pub fn board(now: Time) -> crate::ci::CiBoard {
    use crate::ci::{BoardRow, BranchRow, CiBoard, QueueRow, RedSince};
    let mine = |n: u64| {
        let p = find(n);
        BoardRow {
            pr: summary(now, p),
            ci: p.ci,
            detail: Some(detail(now, p)),
        }
    };
    CiBoard {
        // My PRs that are not green: #4815 runs.
        mine: MINE
            .iter()
            .filter(|n| find(**n).ci != Success)
            .map(|n| mine(*n))
            .collect(),
        mine_sync: Some(synced(now)),
        mine_total: MINE.len(),
        mine_unknown: 0,
        red: vec![BranchRow {
            tip: red_tip(now),
            newer: 0,
            red_since: RedSince::Commit {
                oid: landing_oid(4790),
                at_ms: Some(now - find(4790).upd),
            },
        }],
        retried: vec![BranchRow {
            tip: landing_of(now, RETRIED),
            newer: 0,
            red_since: RedSince::Unknown,
        }],
        branches: REPOS.len(),
        branches_unknown: 0,
        quiet: Vec::new(),
        landed_synced_at_ms: Some(now.read(MIN)),
        branch_synced_at_ms: Default::default(),
        failing_repos: 0,
        unsynced_repos: 0,
        queue: vec![QueueRow {
            pr: pr(now, 318),
            entry: detail(now, find(318)).merge.unwrap().queue.unwrap(),
            read_at_ms: now.read(MIN),
        }],
        outside: 0,
        mine_outside: 0,
    }
}

// ---- :search lock ----

/// What the cache's full-text search finds for `lock`: the PRs whose
/// title, body or comments hold the word, and the landed commits whose
/// headline does.
pub fn found(now: Time) -> crate::search::Found {
    use crate::search::{CommitHit, Field, Found, Hit, Part, Snippet};
    let snip = |parts: &[(&str, bool)], cut_start| Snippet {
        parts: parts
            .iter()
            .map(|(t, hit)| Part {
                text: (*t).into(),
                hit: *hit,
            })
            .collect(),
        cut_start,
        cut_end: false,
    };
    let title = |n: u64| {
        let (before, after) = find(n).title.split_once("lock").unwrap();
        snip(&[(before, false), ("lock", true), (after, false)], false)
    };
    let hit = |n: u64, field, snippet, by: Option<&str>| Hit {
        read_at_ms: pr(now, n).fetched_at_ms,
        pr: pr(now, n),
        field: Some(field),
        snippet,
        words: field != Field::Comment,
        by: by.map(str::to_owned),
        oid: None,
    };
    let commit = |n: u64| {
        let p = find(n);
        let headline = format!("{} (#{n})", p.title);
        let (before, after) = headline.split_once("lock").unwrap();
        CommitHit {
            repo: full(p.repo),
            oid: landing_oid(n),
            snippet: snip(&[(before, false), ("lock", true), (after, false)], false),
            headline,
            pr: PrLink::Pr(n),
            author: Some(p.author.into()),
            pr_author: Some((Some(p.author.into()), kind(p.author))),
            landed_at_ms: now - p.upd,
            words: true,
        }
    };
    let body = "Hold the session lock only while the token is read";
    assert!(BODY_4812.contains(body));
    let said = "Take a row lock before the retry, or two workers apply it twice.";
    assert!(conversation(now, find(1204)).iter().any(|c| c.body == said));
    let hits = vec![
        hit(
            4812,
            Field::Body,
            snip(
                &[
                    ("Hold the session ", false),
                    ("lock", true),
                    (" only while the token is read", false),
                ],
                true,
            ),
            None,
        ),
        hit(
            1204,
            Field::Comment,
            snip(
                &[
                    ("Take a row ", false),
                    ("lock", true),
                    (" before the retry, or two workers apply it twice.", false),
                ],
                false,
            ),
            Some(LENA),
        ),
        hit(4772, Field::Title, title(4772), None),
        hit(301, Field::Title, title(301), None),
    ];
    let commits = vec![commit(4772), commit(301)];
    Found {
        total: hits.len(),
        hits,
        commits_total: commits.len(),
        commits,
        age: crate::search::Age {
            oldest_ms: Some(now.read(2 * MIN)),
            sections: 5,
            synced: 5,
            repos: 2,
            unread: 0,
            failing: 0,
        },
        ..Default::default()
    }
}

// ---- activity ----

/// The host's events in the window, oldest first: each merge and each
/// push of every PR. New branches are events too; the feed hides them.
#[allow(clippy::type_complexity)]
fn events() -> Vec<(
    &'static Pr,
    &'static str,
    &'static str,
    i64,
    Option<String>,
    String,
)> {
    let mut out = Vec::new();
    // Each repo's main, oldest landing first.
    let mut landings: Vec<&Pr> = PRS.iter().filter(|p| p.state == PrState::Merged).collect();
    landings.sort_by_key(|p| std::cmp::Reverse(p.upd));
    let mut tips: std::collections::HashMap<&str, String> = Default::default();
    for p in landings {
        let before = tips
            .insert(p.repo, landing_oid(p.number))
            .unwrap_or_else(|| sha(&format!("{} main before", p.repo)));
        out.push((
            p,
            "pr_merge",
            merger(p),
            p.upd,
            Some(before),
            landing_oid(p.number),
        ));
    }
    for p in PRS {
        let first = sha(&format!("first head {}", p.number));
        let pushes = match p.number {
            4812 => pushes_4812(),
            1204 => vec![
                (p.opened + MIN, "branch_creation", None, reviewed_head(1204)),
                (p.pushed, "push", Some(reviewed_head(1204)), head(1204)),
            ],
            // Mine, after the changes asked for.
            9935 => vec![
                (p.opened + MIN, "branch_creation", None, first.clone()),
                (p.pushed, "force_push", Some(first), head(9935)),
            ],
            _ if p.state == PrState::Merged => {
                vec![(p.opened + MIN, "branch_creation", None, first)]
            }
            _ if p.pushed == p.opened => {
                vec![(p.opened + MIN, "branch_creation", None, head(p.number))]
            }
            _ => vec![
                (p.opened + MIN, "branch_creation", None, first.clone()),
                (p.pushed, "push", Some(first), head(p.number)),
            ],
        };
        for (ago, kind, before, after) in pushes {
            out.push((p, kind, p.author, ago, before, after));
        }
    }
    out.retain(|e| e.3 <= crate::events::DEFAULT_SINCE.as_millis() as i64);
    out.sort_by_key(|e| std::cmp::Reverse(e.3));
    out
}

pub fn activity(now: Time) -> crate::events::Feed {
    use crate::events::{EventRecord, Feed, FeedRow, HIDDEN_KINDS, Looks, Mark};
    let all = events();
    // The store's order is the events' order; my last look was 1 h ago.
    let looked = now - HOUR;
    let cursor = all.iter().filter(|e| now - e.3 < looked).count() as i64;
    let mut rows: Vec<FeedRow> = all
        .iter()
        .enumerate()
        .map(|(i, (p, what, who, ago, before, after))| {
            let seq = i as i64 + 1;
            let merge = *what == "pr_merge";
            let git_ref = if merge {
                "refs/heads/main".to_owned()
            } else {
                format!("refs/heads/{}", branch(p))
            };
            FeedRow {
                event: EventRecord {
                    key: format!("activity:{seq}"),
                    repo_db_id: repo_id(p.repo),
                    kind: (*what).into(),
                    git_ref,
                    before_oid: before.clone(),
                    after_oid: Some(after.clone()),
                    actor_login: Some((*who).into()),
                    actor_db_id: Some(user_id(who)),
                    actor_kind: kind(who),
                    occurred_at: utc(now - *ago),
                    occurred_at_ms: now - *ago,
                },
                repo: full(p.repo),
                seq,
                pr: Some(p.number),
                // A merge lands one squashed commit; other events have
                // no count.
                commits: merge.then_some(1),
                pr_size: Some(size_of(p)),
                // The size is the newest head's, later than this push's.
                pr_size_later: !merge && *after != head(p.number),
                pr_title: Some(p.title.into()),
                pr_branch: !merge,
                on_default: merge,
                pr_merged: p.state == PrState::Merged,
                new: seq > cursor,
            }
        })
        .collect();
    // The window moves with now; each event keeps its key.
    let since_ms = now.ms() - crate::events::DEFAULT_SINCE.as_millis() as i64;
    rows.retain(|r| r.event.occurred_at_ms >= since_ms);
    let hidden = rows
        .iter()
        .filter(|r| HIDDEN_KINDS.contains(&r.event.kind.as_str()))
        .count() as u64;
    rows.retain(|r| !HIDDEN_KINDS.contains(&r.event.kind.as_str()));
    rows.reverse();
    Feed {
        outside: 0,
        events_outside: 0,
        asked: crate::events::RepoAsked::Read,
        filter: Default::default(),
        total: rows.len() as u64,
        new_count: rows.iter().filter(|r| r.new).count() as u64,
        rows,
        hidden,
        repos: REPOS.len() as u64,
        failing: 0,
        unsynced: 0,
        synced_at_ms: Some(now.read(40_000)),
        complete_since_ms: Some(now - 90 * DAY),
        history: Default::default(),
        since_ms: Some(since_ms),
        last_looked: Some(Looks {
            cache_id: "c1".into(),
            base: None,
            repos: REPOS
                .iter()
                .map(|r| {
                    (
                        repo_id(r),
                        Mark {
                            at_ms: looked,
                            cursor,
                        },
                    )
                })
                .collect(),
        }),
        looked_at_ms: Some(looked),
        hid: Default::default(),
        held: false,
        cursor: all.len() as i64,
        cache_id: "c1".into(),
        look_lost: false,
        problem: None,
        sync_ended_ms: Some(now.read(30_000)),
        heat: Default::default(),
    }
}

// ---- writes ----

pub fn context() -> crate::review::WriteContext {
    crate::review::WriteContext {
        head_oid: head(4812),
        viewer_is_author: false,
        is_draft: false,
        pending: None,
        reviewers: vec![],
        state: Some(PrState::Open),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A merged PR's landing is as the cache holds it: the cache reads a
    /// rollup with a landed commit only, so one with no landed commit has
    /// none, and its standing cannot rest on it.
    #[test]
    fn a_landing_with_no_commit_has_no_rollup() {
        let now = Time::live(1_800_000_000_000);
        let mut none = 0;
        for p in PRS.iter().filter(|p| p.state == PrState::Merged) {
            let landing = pr_view(now, p.number)
                .landing
                .expect("a merged PR's landing");
            if landing.commits.is_empty() {
                none += 1;
                assert_eq!(
                    landing.rollup,
                    crate::landed::Rollup::NotRead,
                    "#{}",
                    p.number
                );
            }
        }
        assert!(none > 0, "no merged PR without a landed commit");
    }
}
