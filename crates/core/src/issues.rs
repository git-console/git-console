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

/// A PR GitHub links as closing the issue (`closedByPullRequestsReferences`),
/// with its own state at the read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixPr {
    pub node_id: String,
    pub repo: IssueLinkRepo,
    pub number: u64,
    pub state: PrState,
    pub is_draft: bool,
    pub created_at_ms: i64,
    pub merged_at_ms: Option<i64>,
    pub merge_oid: Option<String>,
    pub review_decision: Option<ReviewDecision>,
    /// `false`: a decision ngt cannot read; then `review_decision` is
    /// `None` and means nothing.
    pub review_known: bool,
    /// GitHub's rollup of the PR's head; `None` with `ci_known`: no checks.
    pub ci_state: Option<ngt_proto::CiState>,
    pub ci_known: bool,
    /// `None`: GitHub gave no account.
    pub author_login: Option<String>,
    pub author_kind: AuthorKind,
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

/// Sync one issue tab under the shared schedule (ADR 0015): nothing while
/// a stored rate limit holds the account or the tab's own backoff runs;
/// a claim on the tab's slot so one process reads it; a background read
/// only while the budget allows. `manual` (the user asked) takes the slot
/// from another process and skips the budget, never a hold. A good read
/// is stored in one transaction; a failed one changes no row, stores the
/// error and the next allowed time, and a rate limit holds every section
/// and tab of the account. `failures` counts the failures just before.
pub async fn sync_tab<P: Provider>(
    provider: &P,
    cache: &Cache,
    tab: &Tab,
    clock: Clock,
    failures: u32,
    manual: bool,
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
    if !manual
        && provider
            .graphql_budget()
            .is_some_and(|b| !b.allows_background(now))
    {
        return Ok(Synced::Skipped(Skipped::Budget));
    }
    let until = now + ms(schedule::jitter(schedule::FOCUSED, 0.0));
    if !cache
        .claim_scope(tab.scope(), now, until, manual)
        .await
        .map_err(stored)?
    {
        return Ok(Synced::Skipped(Skipped::Claimed));
    }
    let started_ms = clock();
    match provider.search_issues(&tab.search_query(started_ms)).await {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
