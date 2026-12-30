//! GitHub issues (NEX-420, ADR 0034): what a read gives, the tabs, and
//! their sync. Spec: `docs/specs/issues.md`; the tables: rule 74 of
//! `docs/specs/cache-schema.md`.
//!
//! A read gives what the host said. A part a read did not give is `None`
//! (not known), never "none" or 0: an older GitHub Enterprise Server has
//! no issue types, sub-issues or dependencies.

use ngt_proto::{AuthorKind, IssueId, IssueState, PrState, ReviewDecision};
use serde::{Deserialize, Serialize};

use crate::cache::{Cache, FetchResult, Label, RepoRecord};
use crate::landed::{Placement, RevertLink};
use crate::provider::{Hidden, Provider};
use crate::session::{Clock, Failure, schedule};
use crate::{Error, Result};

/// An account, as GitHub types it: a person or a bot (NEX-237).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    pub login: String,
    /// Stored as `user`, `bot` or `null` (not known).
    #[serde(with = "stored_kind")]
    pub kind: AuthorKind,
}

/// An account's kind in stored JSON: its text, or `null` when not known.
mod stored_kind {
    use ngt_proto::AuthorKind;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(kind: &AuthorKind, s: S) -> Result<S::Ok, S::Error> {
        match kind {
            AuthorKind::Unknown => s.serialize_none(),
            k => s.serialize_str(k.as_str()),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<AuthorKind, D::Error> {
        Ok(Option::<String>::deserialize(d)?
            .as_deref()
            .and_then(AuthorKind::parse)
            .unwrap_or(AuthorKind::Unknown))
    }
}

/// Another issue, by its repo's numeric ID, the repo's name at the read
/// and its number: a parent, or the issue this one duplicates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueLink {
    pub repo_db_id: u64,
    pub full_name: String,
    pub number: u64,
}

/// GitHub's sub-issue summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubIssues {
    pub total: u64,
    pub completed: u64,
}

/// GitHub's dependency summary: open and all issues that block this one,
/// and that this one blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dependencies {
    pub blocked_by_open: u64,
    pub blocked_by_total: u64,
    pub blocking_open: u64,
    pub blocking_total: u64,
}

/// The kind of an issue field's value (NEX-426), as GitHub types it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Text,
    Number,
    Date,
    SingleSelect,
    MultiSelect,
}

/// One issue field that is set on an issue (NEX-426): its name and its
/// value as text. Host text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueField {
    pub name: String,
    pub kind: FieldKind,
    /// One value; a multi select's options, in GitHub's order.
    pub values: Vec<String>,
}

/// The issue fields one read gave (`issueFieldValues`, the first
/// `FIELDS_READ`). `total` is GitHub's count: more than `items` when
/// the read stopped at its page, or a value ngt cannot read (a new kind,
/// a field the token cannot see) was left out.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IssueFields {
    pub total: u64,
    pub items: Vec<IssueField>,
}

impl IssueFields {
    /// How many values GitHub has that ngt did not read.
    pub fn more(&self) -> u64 {
        self.total.saturating_sub(self.items.len() as u64)
    }
}

/// The issue fields one read asks for at most.
pub const FIELDS_READ: u64 = 20;

/// A PR GitHub links as closing the issue (`closedByPullRequestsReferences`),
/// with its own state at the read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixPr {
    pub node_id: String,
    pub repo: IssueLinkRepo,
    pub number: u64,
    /// The PR's title at the read (NEX-423), host text. `None`: not read
    /// (a fix stored before schema step 79).
    pub title: Option<String>,
    pub state: PrState,
    pub is_draft: bool,
    pub created_at_ms: i64,
    pub merged_at_ms: Option<i64>,
    pub merge_oid: Option<String>,
    pub review_decision: Option<ReviewDecision>,
    /// `false`: a decision ngt cannot read; then `review_decision` is
    /// `None` and means nothing.
    pub review_known: bool,
    /// GitHub's rollup of the PR's head at the read; `None` with
    /// `ci_known`: no checks. To show it: `ci_now`.
    pub ci_state: Option<ngt_proto::CiState>,
    pub ci_known: bool,
    /// The CI of the PR's own row in the cache, read at or after the
    /// closing PRs (#714), or its approval check of `head_oid` that found
    /// `ci_state` (#766). The cache's read fills it; no host answer does.
    pub row: Option<crate::ci::HeadCi>,
    /// The PR's head commit at the read, from the same answer as
    /// `ci_state` (#766). `None`: not read (a fix stored before schema
    /// step 94).
    pub head_oid: Option<String>,
    /// `None`: GitHub gave no account.
    pub author_login: Option<String>,
    pub author_kind: AuthorKind,
}

impl FixPr {
    /// The CI to show (#714).
    pub fn ci_now(&self, now_ms: i64) -> crate::ci::CiNow {
        let rollup = self.ci_known.then_some(self.ci_state);
        crate::ci::linked(rollup, self.row.as_ref(), now_ms)
    }

    /// The CI shown is failing. No time decides that.
    pub fn ci_failing(&self) -> bool {
        use ngt_proto::CiState;
        matches!(
            self.ci_now(0),
            crate::ci::CiNow::Known(Some(CiState::Failure | CiState::Error))
        )
    }
}

/// A repo by its numeric ID and its name at the read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueLinkRepo {
    pub db_id: u64,
    pub full_name: String,
}

/// The closing PRs as one read gave them. `total` is GitHub's count:
/// more than `prs` means GitHub links more than ngt read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixes {
    pub total: u64,
    pub prs: Vec<FixPr>,
}

impl Fixes {
    /// GitHub links more PRs than ngt read.
    pub fn more(&self) -> bool {
        self.total > self.prs.len() as u64
    }
}

/// What closed an issue, from its last close event (ADR 0034). A linked
/// PR did not always close the issue: this is kept apart from the fixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClosedBy {
    /// A PR's merge closed it.
    Pr { pr: IssueLink },
    /// A commit's message closed it.
    Commit { oid: String },
    /// The close event names no closer: no PR or commit that closed it is
    /// visible to the token. None did, or one the token cannot see did
    /// (GitHub gives `null` for both). `Closer::actor` closed it. Never
    /// show it as "closed by hand".
    NoCloser,
    /// A project's automation closed it.
    Project,
    /// Not known: the answer held no close event, or GitHub kept the
    /// closer from the token with an access error.
    Unknown,
}

/// GitHub's `IssueStateReason`: why an issue is in its state (its four
/// values, by introspection on 2026-11-16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateReason {
    Completed,
    NotPlanned,
    Duplicate,
    Reopened,
}

impl StateReason {
    /// GitHub's word, as stored.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "COMPLETED",
            Self::NotPlanned => "NOT_PLANNED",
            Self::Duplicate => "DUPLICATE",
            Self::Reopened => "REOPENED",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "COMPLETED" => Self::Completed,
            "NOT_PLANNED" => Self::NotPlanned,
            "DUPLICATE" => Self::Duplicate,
            "REOPENED" => Self::Reopened,
            _ => return None,
        })
    }

    /// Whether GitHub gives this reason with this state: `REOPENED` with
    /// an open issue, the others with a closed one.
    pub fn fits(self, state: IssueState) -> bool {
        (self == Self::Reopened) == (state == IssueState::Open)
    }
}

/// An issue's status (#676): GitHub's `Issue.status`, a public preview
/// from 2026-11-13 on github.com and GHE.com. Host text, as one read
/// gave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanningStatus {
    /// The repo's own word for it (`In progress`).
    pub name: String,
    /// GitHub's key of its category, verbatim: new keys can come.
    pub category: String,
}

impl PlanningStatus {
    /// The category, or `None` for a key ngt does not know.
    pub fn category(&self) -> Option<StatusCategory> {
        StatusCategory::parse(&self.category)
    }
}

/// The category of an issue's status: it decides whether the issue is
/// open or closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusCategory {
    Backlog,
    Planned,
    Started,
    Completed,
    NotPlanned,
    Duplicate,
}

impl StatusCategory {
    /// GitHub's key, as `ngt issue show --json` gives it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Planned => "planned",
            Self::Started => "started",
            Self::Completed => "completed",
            Self::NotPlanned => "not_planned",
            Self::Duplicate => "duplicate",
        }
    }

    pub fn parse(key: &str) -> Option<Self> {
        Some(match key {
            "backlog" => Self::Backlog,
            "planned" => Self::Planned,
            "started" => Self::Started,
            "completed" => Self::Completed,
            "not_planned" => Self::NotPlanned,
            "duplicate" => Self::Duplicate,
            _ => return None,
        })
    }
}

/// How a closed issue closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closer {
    #[serde(flatten)]
    pub by: ClosedBy,
    /// When (UTC ms); `None` with `ClosedBy::Unknown`.
    pub at_ms: Option<i64>,
    /// Who; `None`: GitHub gave no account.
    pub actor: Option<Actor>,
    /// The close event's reason, verbatim.
    pub reason: Option<String>,
}

/// One issue as a list read gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueRecord {
    pub repo: RepoRecord,
    pub number: u64,
    pub node_id: String,
    pub title: String,
    /// `None`: the read did not ask for it.
    pub body: Option<String>,
    pub state: IssueState,
    /// GitHub's `stateReason`; `None` with `state_reason_known`: GitHub
    /// gave none.
    pub state_reason: Option<StateReason>,
    /// `false`: GitHub gave a reason ngt does not know, or one that does
    /// not fit the state; then `state_reason` is `None` and means
    /// nothing.
    pub state_reason_known: bool,
    /// `None`: not read; `Some(None)`: no type.
    pub issue_type: Option<Option<String>>,
    /// The issue fields set on it (NEX-426). `None`: not read (GitHub
    /// Enterprise Server: 3.19 and 3.20 have none).
    pub fields: Option<IssueFields>,
    /// The issue's status (#676). `None`: not read (a GitHub Enterprise
    /// Server, a row stored before schema step 95, or a status ngt could
    /// not read); `Some(None)`: GitHub names none.
    pub status: Option<Option<PlanningStatus>>,
    /// `None`: GitHub gave no account.
    pub author_login: Option<String>,
    pub author_kind: AuthorKind,
    /// GitHub's `authorAssociation`, verbatim.
    pub author_association: String,
    /// The first 100 labels.
    pub labels: Vec<Label>,
    /// GitHub's count; more than `labels` when the list is cut.
    pub labels_total: u64,
    pub assignees: Vec<Actor>,
    /// GitHub's count; more than `assignees` when the list is cut.
    pub assignees_total: u64,
    pub comments_total: Option<u64>,
    pub thumbs_up: Option<u64>,
    pub sub_issues: Option<SubIssues>,
    pub dependencies: Option<Dependencies>,
    /// `None`: not read; `Some(None)`: none.
    pub parent: Option<Option<IssueLink>>,
    pub duplicate_of: Option<Option<IssueLink>>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// The host's `updatedAt`, verbatim (ADR 0004).
    pub host_updated_at: String,
    pub closed_at_ms: Option<i64>,
    /// `None`: the closing PRs were not read.
    pub fixes: Option<Fixes>,
    /// `None`: open, or not read.
    pub closer: Option<Closer>,
}

impl IssueRecord {
    pub fn id(&self, host: &ngt_proto::Host) -> IssueId {
        IssueId {
            host: host.clone(),
            repo_db_id: self.repo.db_id,
            number: self.number,
        }
    }
}

/// One comment of an issue's conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueComment {
    pub node_id: String,
    pub author_login: Option<String>,
    pub author_kind: AuthorKind,
    /// GitHub's `authorAssociation`, verbatim.
    pub author_association: String,
    pub body: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub is_minimized: bool,
    /// Why GitHub hid it, verbatim; only for a hidden comment.
    pub minimized_reason: Option<String>,
}

/// One timeline event of the kinds the detail asks for (`KINDS`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineItem {
    /// One of `TimelineItem::KINDS`.
    pub kind: String,
    pub at_ms: i64,
    pub actor: Option<Actor>,
    /// What it names: a label, an assignee, a type, a repo, an issue or
    /// a PR ref. `None`: nothing, or hidden from the token.
    pub subject: Option<String>,
}

impl TimelineItem {
    /// The kinds of events the detail reads, in ngt's words.
    pub const KINDS: &[&str] = &[
        "labeled",
        "unlabeled",
        "assigned",
        "unassigned",
        "closed",
        "reopened",
        "transferred",
        "duplicate",
        "connected",
        "typed",
    ];
}

/// The timeline events read, oldest first, and GitHub's count of events
/// of those kinds.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Timeline {
    pub total: u64,
    pub items: Vec<TimelineItem>,
}

/// One issue with its body, conversation and timeline (`issue_detail`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueDetailRecord {
    pub issue: IssueRecord,
    /// The newest comments, oldest first.
    pub comments: Vec<IssueComment>,
    /// GitHub's count of comments at the read.
    pub comments_total: u64,
    /// Older comments were not read.
    pub older: bool,
    pub timeline: Timeline,
    /// The repos (numeric IDs) of the issue's last transfers, as its
    /// `TransferredEvent`s name them; a repo the token cannot see is
    /// left out. The evidence that an old ref is this issue (ADR 0034).
    pub transferred_from: Vec<u64>,
}

/// Issues one issue names (NEX-423): its sub-issues, or the issues that
/// block it, as one read gave them. `total` is GitHub's count: more than
/// `issues` when the read stopped at its page or the token cannot see
/// some (GitHub then gives a `null` node, counted, not listed).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Related {
    pub total: u64,
    pub issues: Vec<IssueRecord>,
}

/// What an issue names beyond its own row (NEX-423, the issue view's
/// Blocked, Parent and Sub-issues): each issue as a list read gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueRelated {
    pub sub_issues: Related,
    /// `None`: not read (a host without issue dependencies).
    pub blocked_by: Option<Related>,
    /// The parent's row; `None`: no parent, or the token cannot see it.
    pub parent: Option<IssueRecord>,
}

/// One tab query, all pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueSearch {
    pub issues: Vec<IssueRecord>,
    /// Every match was read: only then may the tab drop members.
    pub complete: bool,
    /// Matches the host reported.
    pub total: u64,
    /// Rows an organization kept from the token (NEX-63).
    pub hidden: Option<Hidden>,
    /// Every page was read, in one stable walk under the host's cap.
    pub read_all: bool,
}

/// An issue tab (`[[issues.tabs]]`): a title and an issue search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    /// The normalized query; also the cache key.
    pub key: String,
    pub title: String,
}

impl Tab {
    /// A tab from a title and a query. The key is the query with its
    /// whitespace collapsed, and `is:issue` in front when no word of the
    /// query is `is:issue` or `type:issue` (a word in a group does not
    /// count). A query for pull requests is refused, in a group too
    /// (`(is:pr OR …)`, `-is:issue`): a tab lists issues.
    pub fn new(title: &str, query: &str) -> Result<Self> {
        // A config can come from someone else (dotfiles): its titles reach
        // the terminal, the tabs and the JSON.
        let title = crate::text::clean_name(title);
        let title = title.trim();
        let words: Vec<&str> = query.split_whitespace().collect();
        if title.is_empty() {
            return Err(Error::Usage("an issue tab needs a title".into()));
        }
        if words.is_empty() {
            return Err(Error::Usage(format!("issue tab `{title}` needs a query")));
        }
        let is = |w: &str, v: &str| w.eq_ignore_ascii_case(v);
        let pr = |w: &str| is(w, "is:pr") || is(w, "type:pr");
        let issue = |w: &str| is(w, "is:issue") || is(w, "type:issue");
        // A word's term without the brackets of a group, and whether it
        // is negated: `(-is:issue` asks for pull requests.
        let asks_prs = |w: &&str| {
            let term = w.trim_matches(|c| c == '(' || c == ')');
            match term.strip_prefix('-') {
                Some(negated) => issue(negated),
                None => pr(term),
            }
        };
        if words.iter().any(asks_prs) {
            return Err(Error::Usage(format!(
                "issue tab `{title}` searches pull requests; issue tabs list issues"
            )));
        }
        let mut key = if words.iter().any(|w| issue(w)) {
            String::new()
        } else {
            "is:issue ".to_owned()
        };
        key.push_str(&words.join(" "));
        Ok(Self {
            key,
            title: title.to_owned(),
        })
    }

    /// The tabs without a config (`docs/specs/issues.md`). Triage comes
    /// with NEX-420 step 4.
    pub fn defaults() -> Vec<Self> {
        [
            ("Assigned", "is:issue is:open assignee:@me archived:false"),
            (
                "Reported",
                "is:issue author:@me archived:false (is:open OR closed:>@today-30d)",
            ),
            ("Mentioned", "is:issue is:open mentions:@me archived:false"),
        ]
        .into_iter()
        .map(|(title, query)| Self::new(title, query).expect("a valid built-in tab"))
        .collect()
    }

    /// The keys of the tabs whose rows the cache keeps (#645): the
    /// configured ones, `:next`'s two searches, and the Triage tab.
    pub fn kept(configured: &[Self]) -> Vec<String> {
        let mut keep: Vec<String> = configured.iter().map(|t| t.key.clone()).collect();
        keep.extend(
            crate::next::IssueSource::ALL
                .into_iter()
                .map(|s| s.tab().key),
        );
        keep.push(crate::triage::TAB_KEY.into());
        keep.sort();
        keep.dedup();
        keep
    }

    /// The `sync_state` scope of the tab's sync.
    pub fn scope(&self) -> String {
        format!("issues:{}", self.key)
    }

    /// The query sent at `now_ms`: `@today` and `@today-<n>d` become UTC
    /// dates (GitHub's issue search answers 0 rows for them, with no
    /// error, 2026-11-16), and `sort:updated-desc` is added when the
    /// query gives no sort, so a walk of several pages sees one order.
    /// The key stays the same.
    pub fn search_query(&self, now_ms: i64) -> String {
        let mut words: Vec<String> = self
            .key
            .split_whitespace()
            .map(|w| with_dates(w, now_ms))
            .collect();
        let sorted = self
            .key
            .split_whitespace()
            .any(|w| w.len() > 5 && w.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("sort:")));
        if !sorted {
            words.push("sort:updated-desc".into());
        }
        words.join(" ")
    }
}

/// `@today` or `@today-<n>d` in one word, as a UTC date. Anything else
/// stays as written.
fn with_dates(word: &str, now_ms: i64) -> String {
    let Some(at) = word.find("@today") else {
        return word.to_owned();
    };
    let rest = &word[at + "@today".len()..];
    let (days, tail) = match rest.strip_prefix('-') {
        Some(r) => {
            let digits = r.bytes().take_while(u8::is_ascii_digit).count();
            match (r[..digits].parse::<i64>(), r[digits..].strip_prefix('d')) {
                (Ok(n), Some(tail)) => (n, tail),
                _ => return word.to_owned(),
            }
        }
        None => (0, rest),
    };
    let Some(at_ms) = days
        .checked_mul(86_400_000)
        .and_then(|d| now_ms.checked_sub(d))
    else {
        return word.to_owned();
    };
    let day = crate::time::utc_minute(at_ms);
    format!("{}{}{tail}", &word[..at], &day[..10])
}

/// One finished read of a tab, to store in one transaction.
#[derive(Debug, Clone)]
pub struct TabFetch {
    pub tab_key: String,
    /// When the read started; every row it writes carries this time.
    pub started_ms: i64,
    pub finished_ms: i64,
    pub search: IssueSearch,
}

/// Why a tab's sync sent nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skipped {
    /// A stored rate limit holds the account, or the tab's own backoff
    /// after a failure holds it, until then.
    Held(i64),
    /// Another process (or an earlier sync) holds the tab's slot.
    Claimed,
    /// The GraphQL budget keeps a tenth for the user's own reads.
    Budget,
}

/// What a tab's sync did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Synced {
    Stored(FetchResult),
    Skipped(Skipped),
}

/// Who asked for a tab's sync (review of NEX-422: taking the slot and
/// skipping the budget are two things).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Asked {
    /// `r`: take the tab's slot from another process.
    pub take_slot: bool,
    /// The user waits for it (the tab on screen, or `r`): the budget's
    /// tenth is for the user's own reads, so it does not hold this one.
    pub by_user: bool,
}

impl Asked {
    /// `r`: the user waits, and the read takes the slot.
    pub fn user() -> Self {
        Self {
            take_slot: true,
            by_user: true,
        }
    }
}

/// A tab sync's pages while its walk runs (NEX-422, as `Early` for a
/// section): stored as they come while the user waits for the tab, so
/// the first rows show after one small page, not after the whole walk.
#[derive(Debug, Clone)]
pub struct Showing {
    /// Store each page as it comes (the user waits for the tab); else
    /// the read is stored once, at its end. A background walk the user
    /// starts to wait for turns it on (second review of NEX-422).
    pub store: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The session hears of each page stored: the cache's path and the
    /// tab's index. The session sends the tab, only when that cache and
    /// tab are on screen (second review of NEX-422: a page of the old
    /// account's walk must never reach the new account's screen).
    pub pages: tokio::sync::mpsc::UnboundedSender<(std::path::PathBuf, usize)>,
    /// The index of the tab on screen now; `usize::MAX`: none.
    pub screen: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// The index of the tab this sync reads.
    pub tab: usize,
    /// The walk's priority among background requests (NEX-220), and how
    /// many more pages it goes first: then, or once the tab is off
    /// screen, its pages take turns.
    pub walk: crate::provider::Walk,
    pub first_pages: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// The end of the walk's claim on the tab's slot, once it holds one
    /// (0: none). A session that drops the walk (an account change) or
    /// quits gives that claim back, as a section's (NEX-96).
    pub claimed: std::sync::Arc<std::sync::atomic::AtomicI64>,
}

impl Showing {
    fn on_screen(&self) -> bool {
        self.screen.load(std::sync::atomic::Ordering::Relaxed) == self.tab
    }

    fn stores(&self) -> bool {
        self.store.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// A page came: its walk goes first for fewer pages now.
    fn paged(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        let left = self
            .first_pages
            .try_update(Relaxed, Relaxed, |n| n.checked_sub(1))
            .map_or(0, |n| n - 1);
        if left == 0 || !self.on_screen() {
            self.walk.end();
        }
    }
}

/// The search of a tab's sync, page by page (NEX-422, as
/// `search_showing` for a section): with `rows.store`, a first page of
/// `FIRST_PAGE` issues, each page stored as it comes and the session
/// told, which sends the tab while it is on screen. A page never prunes and never marks the tab
/// synced, so a walk that fails keeps the pages it stored and the sync
/// state it found.
async fn search_showing<P: Provider>(
    provider: &P,
    cache: &Cache,
    tab_key: &str,
    query: &str,
    started_ms: i64,
    rows: &Showing,
) -> Result<IssueSearch> {
    let (pages, mut came) = tokio::sync::mpsc::unbounded_channel::<Vec<IssueRecord>>();
    let search = async {
        let each = |page: &[IssueRecord]| {
            if rows.stores() {
                // A closed channel: nobody shows pages any more.
                let _ = pages.send(page.to_vec());
            }
            rows.paged();
        };
        let paging = crate::provider::Paging {
            first: rows.stores().then_some(crate::session::FIRST_PAGE),
            pages: None,
            each: Some(&each),
        };
        let found = provider.search_issues_paged(query, paging).await;
        drop(pages);
        found
    };
    let show = async {
        while let Some(page) = came.recv().await {
            match cache
                .record_issue_tab_page(tab_key.to_owned(), started_ms, page)
                .await
            {
                // The session sends the tab if it is still on screen. A
                // closed channel: the session is gone.
                Ok(true) => {
                    let _ = rows.pages.send((cache.path().to_owned(), rows.tab));
                }
                // A newer read of the tab is stored: its rows show.
                Ok(false) => {}
                // The whole read is stored after the walk.
                Err(e) => tracing::warn!("cannot store an issue tab's page: {}", e.log_text()),
            }
        }
    };
    let (found, ()) = tokio::join!(search, show);
    found
}

/// Sync one issue tab under the shared schedule (ADR 0015): nothing while
/// a stored rate limit holds the account or the tab's own backoff runs;
/// a claim on the tab's slot so one process reads it; a background read
/// only while the budget allows. `asked` says whether the read takes the
/// slot from another process and whether the budget holds it; nothing
/// passes a hold. A good read is stored in one transaction; a failed one
/// changes no row, stores the error and the next allowed time, and a rate
/// limit holds every section and tab of the account. `failures` counts
/// the failures just before. `showing`: the session's pages while the
/// walk runs; `None` reads the whole search and stores it once.
pub async fn sync_tab<P: Provider>(
    provider: &P,
    cache: &Cache,
    tab: &Tab,
    clock: Clock,
    failures: u32,
    asked: Asked,
    showing: Option<&Showing>,
) -> std::result::Result<Synced, Failure> {
    let now = clock();
    let fail = |error: Error| Failure {
        retry_in: schedule::backoff(&error, failures + 1, schedule::random_unit()),
        error,
        listed: false,
    };
    let stored = |e: Error| Failure {
        retry_in: Some(schedule::BACKOFF_BASE),
        error: e,
        listed: false,
    };
    let hold = cache.world_hold().await.map_err(stored)?;
    let own = cache
        .issue_tab_status(tab.key.clone())
        .await
        .map_err(stored)?
        .and_then(|s| s.next_allowed_at_ms);
    if let Some(until) = hold.into_iter().chain(own).filter(|t| *t > now).max() {
        return Ok(Synced::Skipped(Skipped::Held(until)));
    }
    if !asked.by_user
        && provider
            .graphql_budget()
            .is_some_and(|b| !b.allows_background(now))
    {
        return Ok(Synced::Skipped(Skipped::Budget));
    }
    let until = now + ms(schedule::jitter(schedule::FOCUSED, 0.0));
    if !cache
        .claim_scope(tab.scope(), now, until, asked.take_slot)
        .await
        .map_err(stored)?
    {
        return Ok(Synced::Skipped(Skipped::Claimed));
    }
    if let Some(rows) = showing {
        rows.claimed
            .store(until, std::sync::atomic::Ordering::Relaxed);
    }
    let started_ms = clock();
    let query = tab.search_query(started_ms);
    let found = match showing {
        Some(rows) => search_showing(provider, cache, &tab.key, &query, started_ms, rows).await,
        None => provider.search_issues(&query).await,
    };
    match found {
        Ok(search) => {
            let fetch = TabFetch {
                tab_key: tab.key.clone(),
                started_ms,
                finished_ms: clock(),
                search,
            };
            cache
                .record_issue_tab(fetch)
                .await
                .map(Synced::Stored)
                .map_err(|e| {
                    tracing::warn!("cannot store the issue tab: {}", e.log_text());
                    fail(e)
                })
        }
        Err(error) => {
            tracing::warn!(
                code = error.code().as_str(),
                "issue tab sync failed: {}",
                error.log_text()
            );
            // A rate limit binds the account, not this search (NEX-128).
            if let Error::RateLimited {
                retry_after_secs, ..
            } = &error
            {
                let until = clock().saturating_add(crate::session::wait_ms(*retry_after_secs));
                if let Err(e) = cache.hold_issue_tab(tab.key.clone(), until).await {
                    tracing::warn!("cannot store the rate-limit wait: {}", e.log_text());
                }
            }
            let failure = fail(error);
            let next_allowed_ms = failure.retry_in.map(|d| clock() + ms(d));
            cache
                .record_issue_tab_failure(
                    tab.key.clone(),
                    started_ms,
                    &failure.error,
                    next_allowed_ms,
                )
                .await
                .map_err(fail)?;
            Err(failure)
        }
    }
}

fn ms(d: std::time::Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// One closing PR's own state, as the FIX column shows it (NEX-422), in
/// the column's order of precedence: the first wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FixState {
    /// Merged.
    Merged,
    /// Open, and its CI failed, at the read or in a newer one of its row.
    Failing,
    /// Open, ready, and GitHub's review decision is approved.
    Approved,
    /// Open and ready.
    Open,
    /// Open as a draft.
    Draft,
    /// Closed without a merge.
    Closed,
}

impl FixState {
    /// The state of `pr` at its read. A CI or a review ngt could not
    /// read is not failing or approved: the PR is then only open.
    pub fn of(pr: &FixPr) -> Self {
        match pr.state {
            PrState::Merged => Self::Merged,
            PrState::Closed => Self::Closed,
            PrState::Open => {
                let approved =
                    pr.review_known && pr.review_decision == Some(ReviewDecision::Approved);
                if pr.ci_failing() {
                    Self::Failing
                } else if pr.is_draft {
                    Self::Draft
                } else if approved {
                    Self::Approved
                } else {
                    Self::Open
                }
            }
        }
    }

    /// Its key in the filter's `fix:` and the JSON's `fix` (NEX-425).
    pub fn key(self) -> &'static str {
        match self {
            Self::Merged => "merged",
            Self::Failing => "failing",
            Self::Approved => "approved",
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Closed => "closed",
        }
    }

    /// The word for it, as the preview and the filter say it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Merged => "merged",
            Self::Failing => "CI failing",
            Self::Approved => "approved",
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Closed => "closed",
        }
    }
}

/// What the FIX column says about an issue (NEX-422,
/// `docs/specs/issues.md`): the PR GitHub links as closing it, with that
/// PR's own state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    /// The closing PRs were not read: `?`.
    NotRead,
    /// No PR links the issue: blank, never "no fix".
    None,
    /// GitHub links PRs, and ngt read none of them: `?`.
    Unread { total: u64 },
    /// The PR shown: `at` in the stored list, first by precedence (the
    /// first merged among merged ones, else GitHub's order). `others`:
    /// how many more PRs link the issue (`+N`). `sure`: false when
    /// GitHub links more PRs than ngt read and none of those read
    /// merged, so a PR not read could come first; the glyph is `?`.
    Pr {
        at: usize,
        state: FixState,
        others: u64,
        sure: bool,
    },
}

/// The FIX column of an issue whose closing PRs read as `fixes`
/// (`None`: not read).
pub fn fix_of(fixes: Option<&Fixes>) -> Fix {
    let Some(f) = fixes else {
        return Fix::NotRead;
    };
    let Some((at, state)) = f
        .prs
        .iter()
        .enumerate()
        .map(|(i, p)| (i, FixState::of(p)))
        .min_by_key(|(i, s)| {
            let merged = match s {
                FixState::Merged => f.prs[*i].merged_at_ms.unwrap_or(i64::MAX),
                _ => 0,
            };
            (*s, merged, *i)
        })
    else {
        return if f.total == 0 {
            Fix::None
        } else {
            Fix::Unread { total: f.total }
        };
    };
    let linked = f.total.max(f.prs.len() as u64);
    Fix::Pr {
        at,
        state,
        others: linked - 1,
        sure: state == FixState::Merged || !f.more(),
    }
}

/// Whether the fix shipped (NEX-422): the release of the fix's merge
/// commit, from Landed's stored releases (ADR 0034). The row shows a tag
/// only for `In` and `NotReleased`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ship {
    /// No PR links the issue: nothing to ship.
    NoFix,
    /// The PRs that close it were all read, and none merged.
    NotMerged,
    /// A stored release holds the fix's merge commit: the first stable
    /// release that does (#927). With no stable release that holds it
    /// yet, the first prerelease that does (`prerelease`): a stop on the
    /// way, not released (#904). `reverted_by`: the commit that reverts
    /// it and its PR; the revert came after the release (#662).
    In {
        release: String,
        prerelease: bool,
        reverted_by: Option<(String, crate::landed::PrLink)>,
        /// Whether a commit reverts it is not known: `reverted_by` is then
        /// `None`.
        reverted_unknown: bool,
        /// With `prerelease`: the fix's repo has only ever published
        /// prereleases (`TagState::only_prereleases`). No stable release
        /// will come, so the prerelease is the end: released, as a PR's
        /// standing ends there (`standing::Standing::ended`, #904).
        only_prereleases: bool,
    },
    /// The repo has stored releases, and none holds the merge commit yet.
    NotReleased,
    /// The fix's repo makes no releases.
    NoReleases,
    /// A stored commit of the fix's repo reverts the merge commit (NEX-69's
    /// revert link) before any release: no release holds it.
    Reverted,
    /// The fix merged, and the issue is open: GitHub closes an issue
    /// only on a merge into the default branch, or someone opened it
    /// again. No release is placed for it.
    MergedOpen,
    /// Not known, and why.
    Unknown(ShipUnknown),
}

impl Ship {
    /// Whether the row shows this ship as a tag (`in vX`, `not
    /// released`, `reverted`) for an issue that stands as `standing`.
    /// An issue closed as not planned or as a duplicate was not fixed by
    /// the PR that links it: its release is no news of the issue. A
    /// revert is, also on an issue opened again (an open issue's merged
    /// fix is `MergedOpen`, which has no tag).
    pub fn tagged(&self, standing: Standing) -> bool {
        let fixed = matches!(standing, Standing::Done | Standing::Closed);
        match self {
            Self::Reverted
            | Self::In {
                reverted_by: Some(_),
                ..
            } => fixed || standing == Standing::Open,
            Self::In { .. } | Self::NotReleased => fixed,
            _ => false,
        }
    }

    /// A prerelease holds the fix, and no stable release does yet: a
    /// stop on the way, not released (#927). Not in a repo of
    /// prereleases only, where that is the end, and not when a commit
    /// reverts the fix: no stable release will hold it, and the revert
    /// decides, as a PR's standing is off (reverted).
    pub fn on_the_way(&self) -> bool {
        matches!(
            self,
            Self::In {
                prerelease: true,
                only_prereleases: false,
                reverted_by: None,
                ..
            }
        )
    }

    /// A prerelease holds the fix, no stable release does, and a commit
    /// reverts it (#927): the revert decides, and "no stable yet" is
    /// never said.
    pub fn reverted_before_stable(&self) -> bool {
        matches!(
            self,
            Self::In {
                prerelease: true,
                only_prereleases: false,
                reverted_by: Some(_),
                ..
            }
        )
    }
}

/// Why ngt does not know whether a fix shipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShipUnknown {
    /// The closing PRs were not read.
    NotRead,
    /// GitHub links more PRs than ngt read: one not read may have merged
    /// first, or be the only one that merged.
    MoreThanRead,
    /// GitHub gave no merge commit for the merged PR.
    NoMergeCommit,
    /// Landed's store cannot place the merge commit against its releases
    /// (the repo is not in my world, or not read so far back).
    NotPlaced,
    /// Whether a later commit reverts the merge is not known.
    RevertNotKnown,
    /// A later commit reverts the merge, and another reverts that revert.
    RevertReverted,
    /// A later commit reverts the merge; whether a commit after it undid
    /// that revert is not known (the message of a commit after the revert
    /// was not read).
    RevertUndoneNotKnown,
    /// A later commit reverts the merge; whether a release held it before
    /// that is not known (its releases are not placed).
    RevertReleaseNotKnown,
}

impl ShipUnknown {
    pub const ALL: [Self; 8] = [
        Self::NotRead,
        Self::MoreThanRead,
        Self::NoMergeCommit,
        Self::NotPlaced,
        Self::RevertNotKnown,
        Self::RevertReverted,
        Self::RevertUndoneNotKnown,
        Self::RevertReleaseNotKnown,
    ];

    /// Its key in the JSON's `ship_unknown` (NEX-425).
    pub fn key(self) -> &'static str {
        match self {
            Self::NotRead => "not_read",
            Self::MoreThanRead => "more_than_read",
            Self::NoMergeCommit => "no_merge_commit",
            Self::NotPlaced => "not_placed",
            Self::RevertNotKnown => "revert_not_known",
            Self::RevertReverted => "revert_reverted",
            Self::RevertUndoneNotKnown => "revert_undone_not_known",
            Self::RevertReleaseNotKnown => "revert_release_not_known",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::NotRead => "the closing PRs were not read",
            Self::MoreThanRead => "more PRs link it than were read",
            Self::NoMergeCommit => "GitHub gave no merge commit",
            Self::NotPlaced => "its merge commit is not in Landed's history",
            Self::RevertNotKnown => "whether a later commit reverts its merge is not known",
            Self::RevertReverted => "its merge was reverted, and the revert was reverted",
            Self::RevertUndoneNotKnown => {
                "its merge was reverted; whether a later commit undid the revert is not known"
            }
            Self::RevertReleaseNotKnown => {
                "its merge was reverted; whether a release held it before is not known"
            }
        }
    }
}

/// The merged PRs whose merge commits can decide `Ship` (their places in
/// `f.prs`), the deciding one first: none when GitHub links more PRs than
/// ngt read, since which one decides is then not known.
///
/// `closed_ms`, when the issue closed: the last PR merged up to then is
/// the fix that closed it (#1016). An issue opened again after a first
/// fix and closed by a later one is not fixed by the first
/// (microsoft/vscode#329316). Then the others, back in time, then those
/// merged after the close (a backport). `None` (an open issue, or no
/// time): first merged first.
fn merged_in_order(f: &Fixes, closed_ms: Option<i64>) -> Vec<usize> {
    if f.more() {
        return Vec::new();
    }
    let mut merged: Vec<usize> = (0..f.prs.len())
        .filter(|i| FixState::of(&f.prs[*i]) == FixState::Merged)
        .collect();
    merged.sort_by_key(|i| (f.prs[*i].merged_at_ms.unwrap_or(i64::MAX), *i));
    if let Some(closed) = closed_ms {
        let by_then = merged
            .iter()
            .take_while(|i| f.prs[**i].merged_at_ms.is_some_and(|at| at <= closed))
            .count();
        merged[..by_then].reverse();
    }
    merged
}

/// Where an issue's fix ships (#927): its placement among the stable
/// releases (`stable`), by the rule of a PR's standing (#904). A
/// prerelease is a stop on the way: when no stable release holds the
/// change yet, or a revert came before one, the first prerelease that
/// holds it is the placement (`any`, with `prerelease` set). A revert
/// before any stable release: `any` says whether a prerelease held the
/// change first, or that this is not known. `stable`:
/// the placement among the repo's releases without its prereleases
/// (`landed::stable_tags`); `None` when the list holds none, so `any`
/// decides.
pub fn ship_placement(
    any: crate::landed::Placed,
    stable: Option<crate::landed::Placed>,
) -> (Placement, Option<RevertLink>) {
    // One rule with a PR's journey (`LandedRow::ship_placement`, #945).
    match stable {
        Some(s) if !crate::landed::any_ships(&any.placement(), &s.placement(), &s.release) => {
            (s.placement(), Some(s.by))
        }
        _ => (any.placement(), Some(any.by)),
    }
}

/// Where Landed's store puts a fix's merge commit (`ship_placement`),
/// the commit that reverts it, and whether the fix's repo has only ever
/// published prereleases (`TagState::only_prereleases`, #927): then a
/// prerelease that holds the fix is its end.
pub type ShipLanding = (Placement, Option<RevertLink>, bool);

/// Whether the fix of an issue with closing PRs `fixes` shipped. `state`
/// and `closed_ms`: the issue's own, and when it closed. `landing`: where Landed's store puts a merged PR's
/// merge commit (`ShipLanding`), with the commit that reverts it, asked
/// only when there is one.
///
/// With the place in `fixes.prs` of the PR whose merge decides it (`None`:
/// no PR does). The first of `merged_in_order` decides, unless a stored
/// commit reverts its merge and another merged PR was read: a fix reverted
/// and then landed again (second review of NEX-422). Then the next one
/// decides; with no other, a release that came before the revert has the
/// fix (#662). A revert that was reverted itself, or one a
/// later commit may have undone unseen, is not known: the next one
/// never decides as if the first were cleanly reverted.
pub fn ship_placed(
    fixes: Option<&Fixes>,
    state: IssueState,
    closed_ms: Option<i64>,
    mut landing: impl FnMut(&FixPr, &str) -> ShipLanding,
) -> (Ship, Option<usize>) {
    use crate::landed::Release;
    let unknown = |why| (Ship::Unknown(why), None);
    let fix = match fix_of(fixes) {
        Fix::NotRead => return unknown(ShipUnknown::NotRead),
        Fix::None => return (Ship::NoFix, None),
        Fix::Unread { .. } => return unknown(ShipUnknown::MoreThanRead),
        Fix::Pr { sure: false, .. } => return unknown(ShipUnknown::MoreThanRead),
        Fix::Pr { state, .. } => state,
    };
    if fix != FixState::Merged {
        return (Ship::NotMerged, None);
    }
    let Some(f) = fixes else {
        return unknown(ShipUnknown::NotRead);
    };
    let merged = merged_in_order(f, closed_ms.filter(|_| state == IssueState::Closed));
    let Some(&first) = merged.first() else {
        return unknown(ShipUnknown::MoreThanRead);
    };
    // The first PR in that order whose merge no stored commit reverts. Else
    // the first one a release holds all the same: reverted after it (#662).
    let mut placed = None;
    let mut shipped = None;
    for &at in &merged {
        let pr = &f.prs[at];
        let Some(oid) = pr.merge_oid.as_deref() else {
            placed = Some((at, None));
            break;
        };
        let (placement, link, only) = landing(pr, oid);
        match (placement, link) {
            (Placement::Reverted, _) => continue,
            (Placement::RevertReverted, _) => {
                return (Ship::Unknown(ShipUnknown::RevertReverted), Some(at));
            }
            (Placement::RevertUndoneNotKnown, _) => {
                return (Ship::Unknown(ShipUnknown::RevertUndoneNotKnown), Some(at));
            }
            (other, Some(RevertLink::Commit { oid, pr })) => {
                shipped.get_or_insert((at, Some((other, Some((oid, pr)), false, only))));
            }
            (other, link) => {
                let unknown = link == Some(RevertLink::Unknown);
                placed = Some((at, Some((other, None, unknown, only))));
                break;
            }
        }
    }
    // Every merged PR's merge was reverted. A revert is news even for an
    // issue opened again (often why), also one after a release.
    let reverted = placed.is_none();
    let Some((at, landing)) = placed.or(shipped) else {
        return (Ship::Reverted, Some(first));
    };
    if state == IssueState::Open && !reverted {
        return (Ship::MergedOpen, Some(at));
    }
    let ship = match landing {
        None => Ship::Unknown(ShipUnknown::NoMergeCommit),
        Some((placement, reverted_by, reverted_unknown, only)) => match placement {
            Placement::Reverted => Ship::Reverted,
            Placement::RevertReverted => Ship::Unknown(ShipUnknown::RevertReverted),
            Placement::RevertUndoneNotKnown => Ship::Unknown(ShipUnknown::RevertUndoneNotKnown),
            Placement::RevertReleaseNotKnown => Ship::Unknown(ShipUnknown::RevertReleaseNotKnown),
            Placement::RevertNotKnown => Ship::Unknown(ShipUnknown::RevertNotKnown),
            Placement::Release(Release::Tag { name, prerelease }) => Ship::In {
                release: name,
                prerelease,
                reverted_by,
                reverted_unknown,
                only_prereleases: prerelease && only,
            },
            Placement::Release(Release::NotYet) => Ship::NotReleased,
            Placement::Release(Release::NoReleases) => Ship::NoReleases,
            Placement::Release(Release::Unknown) => Ship::Unknown(ShipUnknown::NotPlaced),
        },
    };
    (ship, Some(at))
}

/// The first reply of a member to an issue (NEX-422: the preview's
/// Reply): a comment by the repo's owner, a member or a collaborator
/// (`authorAssociation`) that is a person's, not the reporter's own.
/// GitHub shows the association only as far as the reader may see it: a
/// member who hides the membership reads as `CONTRIBUTOR` or `NONE`. One
/// who labelled, assigned or typed the issue is a member all the same
/// (#1016): only people with triage access can.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// The first member reply, and how long after the issue opened.
    First {
        login: String,
        association: String,
        at_ms: i64,
        wait_ms: i64,
    },
    /// Every comment was read, and no member replied.
    None,
    /// Not known: older comments were not read, or a comment's account
    /// kind is not known.
    NotKnown,
}

/// The first member reply among the comments of `detail`, the last
/// detail read of `issue`. Only a read that reaches back to the first
/// comment can name the first reply: with 11 comments and the newest 10
/// read, the first member reply among those read may not be the first
/// (NEX-423). GitHub's count above the comments held says so too, also
/// when the read found no older page.
pub fn first_reply(issue: &IssueRecord, detail: &crate::cache::StoredIssueDetail) -> Reply {
    if detail.older || detail.comments_total > detail.comments.len() as u64 {
        return Reply::NotKnown;
    }
    let acted = |login: &str| {
        detail.timeline.items.iter().any(|i| {
            matches!(
                i.kind.as_str(),
                "labeled" | "unlabeled" | "assigned" | "unassigned" | "typed"
            ) && (i.actor.as_ref()).is_some_and(|a| a.login == login)
        })
    };
    let member = |c: &IssueComment| {
        matches!(
            c.author_association.as_str(),
            "OWNER" | "MEMBER" | "COLLABORATOR"
        ) || c.author_login.as_deref().is_some_and(acted)
    };
    for c in &detail.comments {
        if !member(c) {
            continue;
        }
        let Some(login) = c.author_login.as_deref() else {
            continue;
        };
        if issue.author_login.as_deref() == Some(login) {
            continue;
        }
        match c.author_kind {
            AuthorKind::Bot => continue,
            AuthorKind::Unknown => return Reply::NotKnown,
            _ => {
                return Reply::First {
                    login: login.to_owned(),
                    association: c.author_association.clone(),
                    at_ms: c.created_at_ms,
                    wait_ms: (c.created_at_ms - issue.created_at_ms).max(0),
                };
            }
        }
    }
    Reply::None
}

/// What a read of an issue tab changed since the read before (NEX-422,
/// as `changes::of` does for PRs, NEX-255): a row new to the tab, a newer
/// update, or a fix or ship that moved. An escalation when the fix's CI
/// failed since, or a closed issue opened again. The view compares two
/// reads of one tab only after the tab's first good sync, as the PR list
/// does: a first read marks nothing.
pub fn changes(
    old: &[crate::cache::StoredIssue],
    new: &[crate::cache::StoredIssue],
) -> Vec<(IssueId, crate::changes::Change)> {
    use crate::changes::Change;
    let before: std::collections::HashMap<&IssueId, &crate::cache::StoredIssue> =
        old.iter().map(|i| (&i.id, i)).collect();
    let fix = |i: &crate::cache::StoredIssue| fix_of(i.record.fixes.as_ref());
    let failing = |f: Fix| {
        matches!(
            f,
            Fix::Pr {
                state: FixState::Failing,
                ..
            }
        )
    };
    new.iter()
        .filter_map(|n| {
            let Some(o) = before.get(&n.id) else {
                return Some((n.id.clone(), Change::Update));
            };
            let reopened =
                o.record.state == IssueState::Closed && n.record.state == IssueState::Open;
            if reopened || (failing(fix(n)) && !failing(fix(o))) {
                return Some((n.id.clone(), Change::Escalation));
            }
            let moved = n.record.updated_at_ms > o.record.updated_at_ms
                || fix(n) != fix(o)
                || n.ship != o.ship;
            moved.then(|| (n.id.clone(), Change::Update))
        })
        .collect()
}

/// How an issue stands (the S column, NEX-422).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Open,
    /// Closed as done.
    Done,
    /// Closed as not planned.
    NotPlanned,
    /// Closed as a duplicate.
    Duplicate,
    /// Closed, and GitHub gave no reason ngt knows.
    Closed,
    /// Open or closed is not known (`StoredIssue::standing`, #645): a
    /// later read says it is not among the repo's open issues.
    NotKnown,
}

impl Standing {
    pub fn of(issue: &IssueRecord) -> Self {
        match (issue.state, issue.state_reason) {
            (IssueState::Open, _) => Self::Open,
            (IssueState::Closed, Some(StateReason::Completed)) => Self::Done,
            (IssueState::Closed, Some(StateReason::NotPlanned)) => Self::NotPlanned,
            (IssueState::Closed, Some(StateReason::Duplicate)) => Self::Duplicate,
            (IssueState::Closed, _) => Self::Closed,
        }
    }

    /// The words for it, as the preview and the filter say it.
    pub fn words(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Done => "closed as done",
            Self::NotPlanned => "closed as not planned",
            Self::Duplicate => "closed as a duplicate",
            Self::Closed => "closed",
            Self::NotKnown => "open or closed not known",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ship_placed` with no revert after a release.
    fn ship_placed(
        fixes: Option<&Fixes>,
        state: IssueState,
        mut landing: impl FnMut(&FixPr, &str) -> Placement,
    ) -> (Ship, Option<usize>) {
        super::ship_placed(fixes, state, None, |pr, oid| {
            (landing(pr, oid), None, false)
        })
    }

    fn ship_of(
        fixes: Option<&Fixes>,
        state: IssueState,
        landing: impl FnMut(&FixPr, &str) -> Placement,
    ) -> Ship {
        ship_placed(fixes, state, landing).0
    }

    /// NEX-421: a tab lists issues: a PR query is refused, `is:issue` is
    /// added when missing, and the key is the normalized query.
    #[test]
    fn a_tab_is_an_issue_search() {
        let t = Tab::new(" Bugs ", "repo:cli/cli   label:bug").unwrap();
        assert_eq!(
            (t.title.as_str(), t.key.as_str()),
            ("Bugs", "is:issue repo:cli/cli label:bug")
        );
        assert_eq!(
            Tab::new("x", "type:issue is:open").unwrap().key,
            "type:issue is:open"
        );
        for (title, query) in [
            ("x", "is:pr is:open"),
            ("x", "TYPE:PR"),
            ("x", "label:bug (is:pr OR is:open)"),
            ("x", "(is:open OR is:pr)"),
            ("x", "-is:issue"),
            ("x", "(-type:issue)"),
            ("", "is:issue"),
            ("x", "  "),
        ] {
            assert!(Tab::new(title, query).is_err(), "{title} {query}");
        }
        // Leaving pull requests out is an issue search; a group's
        // `is:issue` does not make the whole query one.
        assert_eq!(
            Tab::new("x", "-is:pr label:bug").unwrap().key,
            "is:issue -is:pr label:bug"
        );
        assert_eq!(
            Tab::new("x", "(is:issue OR label:bug)").unwrap().key,
            "is:issue (is:issue OR label:bug)"
        );
        let keys: Vec<_> = Tab::defaults().into_iter().map(|t| t.title).collect();
        assert_eq!(keys, ["Assigned", "Reported", "Mentioned"]);
    }

    /// GitHub's issue search answers 0 rows for `@today-30d` with no
    /// error: ngt sends a UTC date. The key keeps `@today`.
    #[test]
    fn relative_dates_go_to_github_as_utc_dates() {
        let tab = Tab::new("r", "author:@me (is:open OR closed:>@today-30d)").unwrap();
        // 2026-11-16T00:30:00Z.
        let now = 1_794_789_000_000;
        assert_eq!(
            tab.search_query(now),
            "is:issue author:@me (is:open OR closed:>2026-10-17) sort:updated-desc"
        );
        assert!(tab.key.contains("@today-30d"));
        assert_eq!(with_dates("created:@today", now), "created:2026-11-16");
        assert_eq!(with_dates("closed:>@today-xd", now), "closed:>@today-xd");
        let sorted = Tab::new("s", "is:issue sort:created-asc").unwrap();
        assert_eq!(sorted.search_query(now), "is:issue sort:created-asc");
    }

    /// An open issue by `reporter`, opened at 1,000.
    fn record() -> IssueRecord {
        IssueRecord {
            repo: RepoRecord {
                db_id: 7,
                node_id: "R_7".into(),
                full_name: "o/r".into(),
                is_private: false,
            },
            number: 1,
            node_id: "I_1".into(),
            title: "t".into(),
            body: None,
            state: IssueState::Open,
            state_reason: None,
            state_reason_known: true,
            issue_type: None,
            status: None,
            fields: None,
            author_login: Some("reporter".into()),
            author_kind: AuthorKind::User,
            author_association: "NONE".into(),
            labels: Vec::new(),
            labels_total: 0,
            assignees: Vec::new(),
            assignees_total: 0,
            comments_total: None,
            thumbs_up: None,
            sub_issues: None,
            dependencies: None,
            parent: None,
            duplicate_of: None,
            created_at_ms: 1_000,
            updated_at_ms: 5_000,
            host_updated_at: "2026-11-16T00:00:00Z".into(),
            closed_at_ms: None,
            fixes: None,
            closer: None,
        }
    }

    /// A closing PR as stored, open and ready, its CI and review not read.
    fn pr(number: u64) -> FixPr {
        FixPr {
            title: None,
            node_id: format!("PR_{number}"),
            repo: IssueLinkRepo {
                db_id: 7,
                full_name: "o/r".into(),
            },
            number,
            state: PrState::Open,
            is_draft: false,
            created_at_ms: 1,
            merged_at_ms: None,
            merge_oid: None,
            review_decision: None,
            review_known: false,
            ci_state: None,
            ci_known: false,
            row: None,
            head_oid: None,
            author_login: Some("max".into()),
            author_kind: AuthorKind::User,
        }
    }

    fn merged(number: u64, at: i64) -> FixPr {
        FixPr {
            state: PrState::Merged,
            merged_at_ms: Some(at),
            merge_oid: Some(format!("{number:040x}")),
            ..pr(number)
        }
    }

    fn failing(number: u64) -> FixPr {
        FixPr {
            ci_state: Some(ngt_proto::CiState::Failure),
            ci_known: true,
            ..pr(number)
        }
    }

    fn approved(number: u64) -> FixPr {
        FixPr {
            review_decision: Some(ReviewDecision::Approved),
            review_known: true,
            ..pr(number)
        }
    }

    fn draft(number: u64) -> FixPr {
        FixPr {
            is_draft: true,
            ..pr(number)
        }
    }

    fn fixes(prs: Vec<FixPr>) -> Fixes {
        Fixes {
            total: prs.len() as u64,
            prs,
        }
    }

    /// The PR the column shows, and its state.
    fn shown(f: &Fixes) -> (u64, FixState, u64, bool) {
        match fix_of(Some(f)) {
            Fix::Pr {
                at,
                state,
                others,
                sure,
            } => (f.prs[at].number, state, others, sure),
            other => panic!("no PR shown: {other:?}"),
        }
    }

    /// NEX-422: FIX shows the closing PR first by ✓ merged, ✗ CI
    /// failing, ☑ approved, ◉ open, ◦ draft, then closed; `+N` counts
    /// the others. Among merged PRs the first merged; among equals,
    /// GitHub's order.
    #[test]
    fn fix_picks_by_precedence() {
        let all = fixes(vec![
            draft(1),
            pr(2),
            approved(3),
            failing(4),
            merged(5, 200),
        ]);
        assert_eq!(shown(&all), (5, FixState::Merged, 4, true));
        let open = fixes(vec![draft(1), pr(2), approved(3), failing(4)]);
        assert_eq!(shown(&open), (4, FixState::Failing, 3, true));
        let calm = fixes(vec![draft(1), pr(2), approved(3)]);
        assert_eq!(shown(&calm), (3, FixState::Approved, 2, true));
        assert_eq!(
            shown(&fixes(vec![draft(1), pr(2)])),
            (2, FixState::Open, 1, true)
        );
        assert_eq!(shown(&fixes(vec![draft(1)])), (1, FixState::Draft, 0, true));
        let closed = FixPr {
            state: PrState::Closed,
            ..pr(9)
        };
        assert_eq!(
            shown(&fixes(vec![closed.clone(), draft(1)])),
            (1, FixState::Draft, 1, true)
        );
        assert_eq!(shown(&fixes(vec![closed])), (9, FixState::Closed, 0, true));
        // The first merged, whatever GitHub's order.
        let two = fixes(vec![merged(5, 300), merged(6, 100)]);
        assert_eq!(shown(&two), (6, FixState::Merged, 1, true));
        // Equals keep GitHub's order.
        assert_eq!(
            shown(&fixes(vec![pr(8), pr(2)])),
            (8, FixState::Open, 1, true)
        );
        // A failing draft is failing: CI first. A CI or a review not read
        // is never failing or approved.
        let failing_draft = FixPr {
            is_draft: true,
            ..failing(3)
        };
        assert_eq!(FixState::of(&failing_draft), FixState::Failing);
        let unread = FixPr {
            ci_state: Some(ngt_proto::CiState::Failure),
            review_decision: Some(ReviewDecision::Approved),
            ..pr(1)
        };
        assert_eq!(FixState::of(&unread), FixState::Open);
    }

    /// NEX-422: unknown stays unknown. Links not read and links GitHub
    /// has but ngt did not read are `?`; no link is blank; with more
    /// links than read, a PR not read could come first unless one read
    /// merged.
    #[test]
    fn fix_says_what_it_does_not_know() {
        assert_eq!(fix_of(None), Fix::NotRead);
        assert_eq!(fix_of(Some(&fixes(Vec::new()))), Fix::None);
        let none_read = Fixes {
            total: 2,
            prs: Vec::new(),
        };
        assert_eq!(fix_of(Some(&none_read)), Fix::Unread { total: 2 });
        let cut = Fixes {
            total: 3,
            prs: vec![approved(1)],
        };
        assert_eq!(shown(&cut), (1, FixState::Approved, 2, false));
        let cut_merged = Fixes {
            total: 3,
            prs: vec![approved(1), merged(2, 5)],
        };
        assert_eq!(shown(&cut_merged), (2, FixState::Merged, 2, true));
    }

    /// NEX-422: the preview's Reply is the first comment of a person who
    /// is the repo's owner, a member or a collaborator, not the reporter.
    /// Older comments not read, or a member's account kind not known,
    /// make it not known, never "none".
    #[test]
    fn the_first_member_reply_is_a_person_who_is_not_the_reporter() {
        let record = record();
        let comment = |login: &str, kind: AuthorKind, assoc: &str, at: i64| IssueComment {
            node_id: format!("C_{at}"),
            author_login: Some(login.into()),
            author_kind: kind,
            author_association: assoc.into(),
            body: "hi".into(),
            created_at_ms: at,
            updated_at_ms: at,
            is_minimized: false,
            minimized_reason: None,
        };
        let detail = |comments: Vec<IssueComment>, older: bool| crate::cache::StoredIssueDetail {
            fetched_at_ms: 9_000,
            issue_updated_ms: None,
            comments_total: comments.len() as u64,
            comments,
            older,
            timeline: Timeline::default(),
        };
        let all = vec![
            comment("triage-bot", AuthorKind::Bot, "MEMBER", 1_100),
            comment("reporter", AuthorKind::User, "MEMBER", 1_200),
            comment("passer", AuthorKind::User, "NONE", 1_300),
            comment("lena", AuthorKind::User, "COLLABORATOR", 4_600),
            comment("max", AuthorKind::User, "OWNER", 5_000),
        ];
        assert_eq!(
            first_reply(&record, &detail(all.clone(), false)),
            Reply::First {
                login: "lena".into(),
                association: "COLLABORATOR".into(),
                at_ms: 4_600,
                wait_ms: 3_600,
            }
        );
        assert_eq!(
            first_reply(&record, &detail(all.clone(), true)),
            Reply::NotKnown
        );
        assert_eq!(
            first_reply(&record, &detail(all[..3].to_vec(), false)),
            Reply::None
        );
        let unknown = vec![comment("ghost", AuthorKind::Unknown, "MEMBER", 2_000)];
        assert_eq!(
            first_reply(&record, &detail(unknown, false)),
            Reply::NotKnown
        );
        // NEX-423: GitHub counts more comments than the read holds (11,
        // and the newest 10 read): lena's reply is the first read, not
        // known to be the first.
        let mut cut = detail(all[1..].to_vec(), false);
        cut.comments_total = all.len() as u64;
        assert_eq!(first_reply(&record, &cut), Reply::NotKnown);
        // #1016: `passer` hides the membership, and labelled the issue:
        // only a member can.
        let mut hidden = detail(all[..3].to_vec(), false);
        hidden.timeline.items = vec![TimelineItem {
            kind: "labeled".into(),
            at_ms: 1_250,
            actor: Some(Actor {
                login: "passer".into(),
                kind: AuthorKind::User,
            }),
            subject: Some("bug".into()),
        }];
        assert!(matches!(
            first_reply(&record, &hidden),
            Reply::First { login, at_ms: 1_300, .. } if login == "passer"
        ));
    }

    /// NEX-422: a read marks a row new to the tab, a newer update and a
    /// fix that moved; a fix whose CI failed since, and an issue opened
    /// again, are escalations.
    #[test]
    fn a_read_marks_what_changed() {
        use crate::changes::Change;
        let stored = |number: u64, updated: i64, fixes: Option<Fixes>| crate::cache::StoredIssue {
            id: IssueId {
                host: ngt_proto::Host::github_com(),
                repo_db_id: 7,
                number,
            },
            record: IssueRecord {
                number,
                updated_at_ms: updated,
                fixes,
                ..record()
            },
            fetched_at_ms: 1,
            fixes_at_ms: None,
            moved_to: None,
            ship: Ship::NoFix,
            ship_at: None,
            state_read: None,
        };
        let old = vec![
            stored(1, 10, None),
            stored(2, 10, Some(fixes(vec![pr(5)]))),
            stored(3, 10, None),
            stored(4, 10, Some(fixes(vec![pr(6)]))),
        ];
        let mut reopened = stored(3, 10, None);
        old_closed(&mut reopened);
        let old = {
            let mut o = old;
            o[2] = reopened;
            o
        };
        let new = vec![
            stored(1, 10, None),
            stored(2, 10, Some(fixes(vec![failing(5)]))),
            stored(3, 10, None),
            stored(4, 20, Some(fixes(vec![pr(6)]))),
            stored(9, 10, None),
        ];
        let got: Vec<(u64, Change)> = changes(&old, &new)
            .into_iter()
            .map(|(id, c)| (id.number, c))
            .collect();
        assert_eq!(
            got,
            [
                (2, Change::Escalation),
                (3, Change::Escalation),
                (4, Change::Update),
                (9, Change::Update),
            ]
        );
    }

    fn old_closed(i: &mut crate::cache::StoredIssue) {
        i.record.state = IssueState::Closed;
        i.record.state_reason = Some(StateReason::Completed);
        i.record.closed_at_ms = Some(9);
    }

    /// NEX-422: the ship tag. `in vX` only when a stored release holds the
    /// merge commit; `not released` only when the repo has releases and
    /// none holds it; every other case says nothing in the row and says
    /// why in the preview.
    #[test]
    fn ship_follows_the_stored_release_of_the_merge_commit() {
        use crate::landed::Release;
        let closed = IssueState::Closed;
        let tag = || {
            Placement::Release(Release::Tag {
                name: "v3.8.0".into(),
                prerelease: false,
            })
        };
        let asked = std::cell::Cell::new(None);
        let one = fixes(vec![pr(1), merged(2, 50), merged(3, 10)]);
        let ship = ship_of(Some(&one), closed, |p, oid| {
            asked.set(Some((p.number, oid.to_owned())));
            tag()
        });
        assert_eq!(
            ship,
            Ship::In {
                release: "v3.8.0".into(),
                prerelease: false,
                reverted_by: None,
                reverted_unknown: false,
                only_prereleases: false,
            }
        );
        // The first merged PR's merge commit.
        assert_eq!(asked.take(), Some((3, format!("{:040x}", 3))));
        let only = fixes(vec![merged(2, 50)]);
        assert_eq!(
            ship_of(Some(&only), closed, |_, _| Placement::Release(
                Release::NotYet
            )),
            Ship::NotReleased
        );
        assert_eq!(
            ship_of(Some(&only), closed, |_, _| Placement::Release(
                Release::NoReleases
            )),
            Ship::NoReleases
        );
        assert_eq!(
            ship_of(Some(&only), closed, |_, _| Placement::Release(
                Release::Unknown
            )),
            Ship::Unknown(ShipUnknown::NotPlaced)
        );
        let never = |_: &FixPr, _: &str| -> Placement { panic!("no release is asked") };
        assert_eq!(
            ship_of(None, closed, never),
            Ship::Unknown(ShipUnknown::NotRead)
        );
        assert_eq!(
            ship_of(Some(&fixes(Vec::new())), closed, never),
            Ship::NoFix
        );
        assert_eq!(
            ship_of(Some(&fixes(vec![failing(1), draft(2)])), closed, never),
            Ship::NotMerged
        );
        // More PRs than read: which merged first, or whether one did, is
        // not known.
        let cut = Fixes {
            total: 2,
            prs: vec![merged(2, 50)],
        };
        assert_eq!(
            ship_of(Some(&cut), closed, never),
            Ship::Unknown(ShipUnknown::MoreThanRead)
        );
        let cut_open = Fixes {
            total: 2,
            prs: vec![pr(1)],
        };
        assert_eq!(
            ship_of(Some(&cut_open), closed, never),
            Ship::Unknown(ShipUnknown::MoreThanRead)
        );
        let none_read = Fixes {
            total: 1,
            prs: Vec::new(),
        };
        assert_eq!(
            ship_of(Some(&none_read), closed, never),
            Ship::Unknown(ShipUnknown::MoreThanRead)
        );
        let no_oid = fixes(vec![FixPr {
            merge_oid: None,
            ..merged(2, 50)
        }]);
        assert_eq!(
            ship_of(Some(&no_oid), closed, never),
            Ship::Unknown(ShipUnknown::NoMergeCommit)
        );
    }

    /// #662: a fix reverted after its release ships in that release, also
    /// for an issue opened again; a merged PR that no commit reverts goes
    /// first, whichever merged first.
    #[test]
    fn a_release_before_the_revert_has_the_fix() {
        use crate::landed::{PrLink, Release};
        let by = ("f".repeat(40), PrLink::Pr(9));
        let in_v1 = || {
            Placement::Release(Release::Tag {
                name: "v1".into(),
                prerelease: false,
            })
        };
        let link = || {
            Some(RevertLink::Commit {
                oid: by.0.clone(),
                pr: by.1,
            })
        };
        let shipped = Ship::In {
            release: "v1".into(),
            prerelease: false,
            reverted_by: Some(by.clone()),
            reverted_unknown: false,
            only_prereleases: false,
        };
        let one = fixes(vec![merged(5, 10)]);
        for state in [IssueState::Closed, IssueState::Open] {
            assert_eq!(
                super::ship_placed(Some(&one), state, None, |_, _| (in_v1(), link(), false)),
                (shipped.clone(), Some(0))
            );
            assert!(shipped.tagged(match state {
                IssueState::Closed => Standing::Done,
                IssueState::Open => Standing::Open,
            }));
        }
        let two = fixes(vec![merged(6, 50), merged(5, 10)]);
        let landing = |p: &FixPr, _: &str| match p.number {
            5 => (in_v1(), link(), false),
            _ => (Placement::Release(Release::NotYet), None, false),
        };
        assert_eq!(
            super::ship_placed(Some(&two), IssueState::Closed, None, landing),
            (Ship::NotReleased, Some(0))
        );
    }

    /// #927: a fix ships by its placement among the stable releases, as
    /// a PR's standing (#904). A prerelease that holds it before any
    /// stable one is a stop on the way: the ship names it with
    /// `prerelease` set, also when a revert came before a stable release.
    /// A stable placement that is not known stays not known, and a repo
    /// that publishes prereleases makes releases.
    #[test]
    fn only_a_stable_release_ships_a_fix() {
        use crate::landed::{Placed, PrLink, Release, RevertState};
        let placed = |release: Release, revert: RevertState, by: RevertLink| Placed {
            release,
            revert,
            by,
        };
        let tag = |name: &str, prerelease: bool| Release::Tag {
            name: name.into(),
            prerelease,
        };
        let rc = || {
            placed(
                tag("v2.0.0-rc.1", true),
                RevertState::None,
                RevertLink::None,
            )
        };
        let in_rc = (
            Placement::Release(tag("v2.0.0-rc.1", true)),
            Some(RevertLink::None),
        );
        let none = RevertState::None;
        // No prerelease in the list: its own placement.
        assert_eq!(ship_placement(rc(), None), in_rc);
        // No stable release holds it yet: the prerelease, on the way.
        let not_yet = placed(Release::NotYet, none, RevertLink::None);
        assert_eq!(ship_placement(rc(), Some(not_yet.clone())), in_rc);
        // A stable release holds it: that one.
        let v2 = placed(tag("v2.0.0", false), none, RevertLink::None);
        assert_eq!(
            ship_placement(rc(), Some(v2)),
            (
                Placement::Release(tag("v2.0.0", false)),
                Some(RevertLink::None)
            )
        );
        // Reverted after the prerelease, before any stable release: the
        // prerelease holds the fix.
        let by = RevertLink::Commit {
            oid: "f".repeat(40),
            pr: PrLink::Pr(9),
        };
        let after = placed(
            tag("v2.0.0-rc.1", true),
            RevertState::AfterRelease,
            by.clone(),
        );
        let reverted = placed(Release::NotYet, RevertState::Reverted, by.clone());
        assert_eq!(
            ship_placement(after, Some(reverted.clone())),
            (
                Placement::Release(tag("v2.0.0-rc.1", true)),
                Some(by.clone())
            )
        );
        // Reverted before any stable release, and whether a prerelease
        // held it before the revert is not known: not known, never
        // "reverted" (review of #944).
        let pre_not_known = placed(Release::Unknown, RevertState::ReleaseNotKnown, by.clone());
        assert_eq!(
            ship_placement(pre_not_known, Some(reverted.clone())),
            (Placement::RevertReleaseNotKnown, Some(by.clone()))
        );
        // Reverted before any release: reverted.
        let gone = placed(Release::NotYet, RevertState::Reverted, by.clone());
        assert_eq!(
            ship_placement(gone, Some(reverted)),
            (Placement::Reverted, Some(by))
        );
        // No stable release holds it, and a commit above it was not read:
        // in the prerelease, and a later revert is not known.
        let unread =
            |release: Release, revert: RevertState| placed(release, revert, RevertLink::Unknown);
        assert_eq!(
            ship_placement(
                unread(tag("v2.0.0-rc.1", true), none),
                Some(unread(Release::NotYet, RevertState::NotKnown))
            ),
            (
                Placement::Release(tag("v2.0.0-rc.1", true)),
                Some(RevertLink::Unknown)
            )
        );
        // A stable release holds it, and a later revert is not known: as
        // before #927.
        assert_eq!(
            ship_placement(
                unread(tag("v2.0.0-rc.1", true), none),
                Some(unread(tag("v2.0.0", false), RevertState::NotKnown))
            ),
            (Placement::RevertNotKnown, Some(RevertLink::Unknown))
        );
        // The stable placement is not known: not known, never "no stable".
        let unknown = placed(Release::Unknown, none, RevertLink::None);
        assert_eq!(
            ship_placement(rc(), Some(unknown)),
            (Placement::Release(Release::Unknown), Some(RevertLink::None))
        );
        // Prereleases only, none holds it: not released, never "makes no
        // releases".
        let pending = placed(Release::NotYet, none, RevertLink::None);
        let no_stable = placed(Release::NoReleases, none, RevertLink::None);
        assert_eq!(
            ship_placement(pending, Some(no_stable)),
            (Placement::Release(Release::NotYet), Some(RevertLink::None))
        );
        // Through `ship_placed`: the row's ship. `only`: the repo has
        // only ever published prereleases.
        let one = fixes(vec![merged(5, 10)]);
        let ship = |stable: Placed, only: bool| {
            super::ship_placed(Some(&one), IssueState::Closed, None, |_, _| {
                let (placement, by) = ship_placement(rc(), Some(stable.clone()));
                (placement, by, only)
            })
        };
        let shipped = |release: &str, prerelease: bool, only_prereleases: bool| Ship::In {
            release: release.into(),
            prerelease,
            reverted_by: None,
            reverted_unknown: false,
            only_prereleases,
        };
        let on_the_way = shipped("v2.0.0-rc.1", true, false);
        assert_eq!(ship(not_yet, false), (on_the_way.clone(), Some(0)));
        assert!(on_the_way.on_the_way());
        // Review of #944: a repo of prereleases only. Its stable list is
        // empty, and the prerelease is the end, as a PR's standing says.
        let ended = shipped("v2.0.0-rc.1", true, true);
        let empty = placed(Release::NoReleases, none, RevertLink::None);
        assert_eq!(ship(empty, true), (ended.clone(), Some(0)));
        assert!(!ended.on_the_way());
        // Only a prerelease takes the flag.
        let v2 = placed(tag("v2.0.0", false), none, RevertLink::None);
        assert_eq!(ship(v2, true), (shipped("v2.0.0", false, false), Some(0)));
    }

    /// Second review of NEX-422: the first merged PR decides the ship
    /// unless its merge was reverted and another merged PR was read; then
    /// the next merged one, by merge time, decides. Every merge reverted
    /// is `reverted`; a reverted revert is not known.
    #[test]
    fn the_next_merged_fix_decides_after_a_revert() {
        use crate::landed::Release;
        let closed = IssueState::Closed;
        let two = fixes(vec![merged(6, 50), merged(5, 10)]);
        // #5 merged first and was reverted; #6 landed the fix again.
        let landing = |p: &FixPr, _: &str| match p.number {
            5 => Placement::Reverted,
            _ => Placement::Release(Release::NotYet),
        };
        assert_eq!(
            ship_placed(Some(&two), closed, landing),
            (Ship::NotReleased, Some(0))
        );
        assert_eq!(
            ship_placed(Some(&two), IssueState::Open, landing),
            (Ship::MergedOpen, Some(0))
        );
        let all = |_: &FixPr, _: &str| Placement::Reverted;
        assert_eq!(
            ship_placed(Some(&two), closed, all),
            (Ship::Reverted, Some(1))
        );
        assert_eq!(
            ship_placed(Some(&two), IssueState::Open, all),
            (Ship::Reverted, Some(1))
        );
        let undone = |_: &FixPr, _: &str| Placement::RevertReverted;
        assert_eq!(
            ship_placed(Some(&two), closed, undone),
            (Ship::Unknown(ShipUnknown::RevertReverted), Some(1))
        );
        // NEX-422 follow-up: #5's revert may have been undone unseen. #6
        // does not decide as if #5 were cleanly reverted: not known, with
        // the words that say so.
        let maybe_undone = |p: &FixPr, _: &str| match p.number {
            5 => Placement::RevertUndoneNotKnown,
            _ => Placement::Release(Release::NotYet),
        };
        for state in [closed, IssueState::Open] {
            assert_eq!(
                ship_placed(Some(&two), state, maybe_undone),
                (Ship::Unknown(ShipUnknown::RevertUndoneNotKnown), Some(1))
            );
        }
        assert_eq!(
            ShipUnknown::RevertUndoneNotKnown.words(),
            "its merge was reverted; whether a later commit undid the revert is not known"
        );
        // More PRs than read: a reverted fix never lets a guess through.
        let cut = Fixes {
            total: 3,
            prs: two.prs.clone(),
        };
        assert_eq!(
            ship_placed(Some(&cut), closed, landing),
            (Ship::Unknown(ShipUnknown::MoreThanRead), None)
        );
        // The second merged PR has no merge commit: not known.
        let no_oid = fixes(vec![
            FixPr {
                merge_oid: None,
                ..merged(6, 50)
            },
            merged(5, 10),
        ]);
        assert_eq!(
            ship_placed(Some(&no_oid), closed, landing),
            (Ship::Unknown(ShipUnknown::NoMergeCommit), Some(0))
        );
    }

    /// #1016: an issue closed by #5, opened again, and closed by #6 is
    /// fixed by #6. The release of #5 does not hold the fix. A PR merged
    /// after the close (a backport) decides only when no other does.
    #[test]
    fn the_last_fix_before_the_close_decides() {
        use crate::landed::Release;
        let all = fixes(vec![merged(5, 10), merged(6, 50), merged(7, 90)]);
        let landing = |p: &FixPr, _: &str| {
            let place = match p.number {
                5 => Placement::Release(Release::Tag {
                    name: "v1".into(),
                    prerelease: false,
                }),
                _ => Placement::Release(Release::NotYet),
            };
            (place, None, false)
        };
        let ship = |state, closed| super::ship_placed(Some(&all), state, closed, landing);
        let closed = IssueState::Closed;
        assert_eq!(ship(closed, Some(51)), (Ship::NotReleased, Some(1)));
        assert_eq!(ship(closed, Some(10)).1, Some(0), "at the close itself");
        assert_eq!(ship(closed, Some(5)).1, Some(0), "all merged after it");
        assert_eq!(ship(IssueState::Open, Some(51)).1, Some(0), "it is open");
        // #6 reverted: the fix before it stands.
        let reverted = |p: &FixPr, oid: &str| match p.number {
            6 => (Placement::Reverted, None, false),
            _ => landing(p, oid),
        };
        assert_eq!(
            super::ship_placed(Some(&all), closed, Some(51), reverted).1,
            Some(0)
        );
    }

    /// Review of NEX-422: a fix whose merge a stored landing reverts never
    /// says `in vX`, and an open issue whose fix merged says no release
    /// either way; a release claimed while revert links are unread is
    /// not known. Only an issue closed as done (or for no reason GitHub
    /// gave) takes the `in vX` tag; a revert also tags an open issue.
    #[test]
    fn a_reverted_or_open_fix_never_ships() {
        use crate::landed::Release;
        let only = fixes(vec![merged(2, 50)]);
        let tag = || {
            Placement::Release(Release::Tag {
                name: "v3.8.0".into(),
                prerelease: false,
            })
        };
        let closed = IssueState::Closed;
        let open = IssueState::Open;
        assert_eq!(
            ship_of(Some(&only), closed, |_, _| Placement::Reverted),
            Ship::Reverted
        );
        assert_eq!(
            ship_of(Some(&only), open, |_, _| Placement::Reverted),
            Ship::Reverted
        );
        assert_eq!(ship_of(Some(&only), open, |_, _| tag()), Ship::MergedOpen);
        assert_eq!(
            ship_of(Some(&only), open, |_, _| Placement::Release(
                Release::NotYet
            )),
            Ship::MergedOpen
        );
        assert_eq!(
            ship_of(Some(&only), closed, |_, _| Placement::RevertNotKnown),
            Ship::Unknown(ShipUnknown::RevertNotKnown)
        );
        // An open issue whose fix did not merge is still "not merged".
        assert_eq!(
            ship_of(Some(&fixes(vec![pr(1)])), open, |_, _| tag()),
            Ship::NotMerged
        );
        let shipped = Ship::In {
            release: "v3.8.0".into(),
            prerelease: false,
            reverted_by: None,
            reverted_unknown: false,
            only_prereleases: false,
        };
        for (standing, want) in [
            (Standing::Done, true),
            (Standing::Closed, true),
            (Standing::NotPlanned, false),
            (Standing::Duplicate, false),
            (Standing::Open, false),
        ] {
            assert_eq!(shipped.tagged(standing), want, "{standing:?}");
            assert_eq!(Ship::NotReleased.tagged(standing), want, "{standing:?}");
        }
        assert!(Ship::Reverted.tagged(Standing::Open));
        assert!(Ship::Reverted.tagged(Standing::Done));
        assert!(!Ship::Reverted.tagged(Standing::NotPlanned));
        assert!(!Ship::MergedOpen.tagged(Standing::Open));
    }
}
