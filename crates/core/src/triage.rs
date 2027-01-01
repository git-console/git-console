//! The Triage tab (NEX-424, `docs/specs/issues.md` "Triage"): a queue a
//! maintainer can empty. It answers one question per issue: does it wait
//! on us? The answer comes from stored facts only: who spoke last, and
//! when.
//!
//! - Which repos: my world and `[issues.triage] repos`, less `skip`,
//!   where the viewer's `viewerPermission` can triage and issues are on.
//! - Who is who: a member is `OWNER`, `MEMBER` or `COLLABORATOR`, a
//!   login of the repo's `maintainers` in the config, or the viewer. A
//!   bot (`__typename` `Bot`) never counts. Timeline events carry no
//!   association: an event by a person who is not the reporter is a
//!   member's, since GitHub lets only people who can triage label, assign,
//!   type or set a milestone (labels a template sets show as the
//!   reporter's own, live on cli/cli and astral-sh/uv, 2026-11-17).
//! - The queue rule, the lanes and WAIT: `judge`.
//!
//! Nothing here reads the host or the disk: the cache reads, the sync
//! (`sync`) reads the host.

use std::collections::BTreeMap;

use gic_proto::{AuthorKind, IssueId, IssueState};
use serde::{Deserialize, Serialize};

use crate::cache::RepoRecord;
use crate::issues::{Actor, IssueRecord};

/// Days without an answer from which WAIT warns, and alerts.
pub const WARN_DAYS: u32 = 3;
pub const ALERT_DAYS: u32 = 7;
/// Rule 3's window: issues updated in the last 30 days. The read itself
/// has no window (review of #610: rules 1, 2, 4 and 5 have none).
pub const WINDOW_DAYS: u32 = 30;
/// Issues one repo's read stores at most, newest update first.
pub const REPO_LIMIT: usize = 100;
/// Rows a cut read did not return whose state one sync reads at most,
/// per repo, and how many one request reads (#645): 1 point per request.
pub const UNSEEN_MAX: usize = 200;
pub const STATES_BATCH: usize = 100;
/// Comments read per issue (who and when), and comments read with their
/// text (the newest).
pub const SAID: u64 = 10;
pub const RECENT: u64 = 3;
/// Timeline events read per issue.
pub const ACTS: u64 = 20;
/// Similar issues the preview and the duplicate picker show at most.
pub const SIMILAR: usize = 3;

const DAY_MS: i64 = 86_400_000;

/// gic's own "needs info" ask holds while it is the last member action:
/// its comment lands on GitHub a moment after gic notes the ask.
const ASKED_SLACK_MS: i64 = 60_000;

/// A permission that can triage: label, assign, close another's issue.
/// `MODERATE` ranks between `TRIAGE` and `WRITE`; `TRIAGE_PLUS` is its
/// old name (review of #603).
pub fn can_triage(permission: &str) -> bool {
    matches!(
        permission,
        "TRIAGE" | "MODERATE" | "TRIAGE_PLUS" | "WRITE" | "MAINTAIN" | "ADMIN"
    )
}

/// The labels gic takes as a repo's intake label, in this order, compared
/// without case and without a leading `~` (research 67 and the label
/// lists of kubernetes, vscode, rust, cli/cli, 2026-11-17).
pub const INTAKE_LABELS: &[&str] = &[
    "needs-triage",
    "needs triage",
    "triage-needed",
    "triage needed",
    "status: needs triage",
    "status/needs-triage",
    "needs: triage",
    "untriaged",
];

/// The labels gic takes as a repo's "needs info" label, in this order.
pub const NEEDS_INFO_LABELS: &[&str] = &[
    "needs-info",
    "needs info",
    "needs-information",
    "needs information",
    "triage/needs-information",
    "info-needed",
    "more-info-needed",
    "needs more info",
    "needs-more-info",
    "s-needs-info",
    "needs:response",
    "waiting-for-info",
    "status: needs info",
    "awaiting response",
];

fn plain(name: &str) -> String {
    name.trim().trim_start_matches('~').to_lowercase()
}

/// Whether labels `a` and `b` are one, compared as `find_label` does.
pub fn same_label(a: &str, b: &str) -> bool {
    plain(a) == plain(b)
}

/// The first of `known` that the repo has, by its name in the repo.
pub fn find_label<'a>(labels: &'a [String], known: &[&str]) -> Option<&'a str> {
    known
        .iter()
        .find_map(|k| labels.iter().find(|l| plain(l) == *k).map(String::as_str))
}

/// `[issues.triage]` (NEX-424).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(Serialize))]
#[serde(default)]
pub struct TriageConfig {
    /// Repos to add, `owner/name`, also outside my world.
    pub repos: Vec<String>,
    /// Repos to leave out.
    pub skip: Vec<String>,
    pub warn_days: Option<u32>,
    pub alert_days: Option<u32>,
    pub window_days: Option<u32>,
    /// `[issues.triage.repo."owner/name"]`: one repo's own rules.
    pub repo: BTreeMap<String, RepoRules>,
    /// `[[issues.triage.replies]]`: saved replies for `i`, `x`, `=`, `c`.
    pub replies: Vec<ReplyConfig>,
}

/// One repo's own triage rules.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(Serialize))]
#[serde(default)]
pub struct RepoRules {
    /// Logins that count as members (a private org member can show as
    /// `CONTRIBUTOR` or `NONE`).
    pub maintainers: Vec<String>,
    /// The intake label, when the repo's labels do not show it.
    pub intake_label: Option<String>,
    /// The "needs info" label, when the repo's labels do not show it.
    pub needs_info_label: Option<String>,
}

/// One saved reply in the config.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(Serialize))]
#[serde(default)]
pub struct ReplyConfig {
    pub title: String,
    pub body: String,
}

impl TriageConfig {
    pub fn warn_ms(&self) -> i64 {
        i64::from(self.warn_days.unwrap_or(WARN_DAYS)) * DAY_MS
    }

    pub fn alert_ms(&self) -> i64 {
        i64::from(self.alert_days.unwrap_or(ALERT_DAYS)) * DAY_MS
    }

    pub fn window_ms(&self) -> i64 {
        i64::from(self.window_days.unwrap_or(WINDOW_DAYS)) * DAY_MS
    }

    /// The rules of repo `full_name` (any case).
    pub fn rules(&self, full_name: &str) -> Option<&RepoRules> {
        self.repo
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(full_name))
            .map(|(_, r)| r)
    }

    /// Whether `full_name` is left out.
    pub fn skips(&self, full_name: &str) -> bool {
        self.skip.iter().any(|s| s.eq_ignore_ascii_case(full_name))
    }

    /// Problems a valid file can still have: a bad repo name, days that
    /// do not fit, a reply without a title or text.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let names = self
            .repos
            .iter()
            .map(|r| ("repos", r))
            .chain(self.skip.iter().map(|r| ("skip", r)))
            .chain(self.repo.keys().map(|r| ("repo", r)));
        for (key, name) in names {
            if !crate::grammar::is_repo_name(name) {
                out.push(format!(
                    "issues.triage.{key}: `{name}` is not owner/name, such as cli/cli"
                ));
            }
        }
        for (key, days) in [
            ("warn_days", self.warn_days),
            ("alert_days", self.alert_days),
            ("window_days", self.window_days),
        ] {
            if days == Some(0) || days.is_some_and(|d| d > 3650) {
                out.push(format!("issues.triage.{key} is from 1 to 3650 days"));
            }
        }
        if let (Some(w), Some(a)) = (self.warn_days, self.alert_days)
            && a < w
        {
            out.push("issues.triage.alert_days is less than warn_days".into());
        }
        for (i, r) in self.replies.iter().enumerate() {
            if r.title.trim().is_empty() || r.body.trim().is_empty() {
                out.push(format!(
                    "issues.triage.replies[{i}] needs a title and a body"
                ));
            }
        }
        out
    }
}

/// A repo as the triage read found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriageRepo {
    pub repo: RepoRecord,
    /// GitHub's `viewerPermission`, verbatim; `None`: GitHub gave none.
    pub permission: Option<String>,
    pub has_issues: bool,
    pub archived: bool,
    /// GitHub's `issueCreationPolicy` (`ALL`, `COLLABORATORS_ONLY`);
    /// `None`: the host has none (GitHub Enterprise Server).
    pub creation_policy: Option<String>,
    /// The repo's first 100 labels, then each name of `INTAKE_LABELS` and
    /// `NEEDS_INFO_LABELS` GitHub found past them (its lookup by name
    /// minds the case), and GitHub's count of all.
    pub labels: Vec<String>,
    pub labels_total: u64,
    /// The repo's issue types; `None`: the host has none.
    pub issue_types: Option<Vec<String>>,
}

impl TriageRepo {
    /// The viewer can triage here, and the repo takes issues.
    pub fn triaged(&self) -> bool {
        self.has_issues && !self.archived && self.permission.as_deref().is_some_and(can_triage)
    }

    /// The read said that the viewer cannot triage here, or that the repo
    /// takes no issues (#645). A permission the host did not give says
    /// nothing.
    pub fn lost(&self) -> bool {
        !self.has_issues
            || self.archived
            || self.permission.as_deref().is_some_and(|p| !can_triage(p))
    }

    /// Every label was read: a name that is not in `labels` is not one.
    pub fn labels_whole(&self) -> bool {
        self.labels.len() as u64 >= self.labels_total
    }
}

/// What the host says of one repo the tab looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoNow {
    Read(Box<TriageRepo>),
    /// The host has no such repo for the token: deleted, or no access.
    Gone,
    /// The host gave nothing for it and did not say why.
    NotKnown,
}

/// Who wrote one comment, and when; the text is apart (`recent`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub node_id: String,
    /// `None`: GitHub gave no account (a deleted one is `ghost`).
    pub login: Option<String>,
    #[serde(with = "kind_text")]
    pub kind: AuthorKind,
    /// GitHub's `authorAssociation`, verbatim.
    pub association: String,
    pub at_ms: i64,
    pub minimized: bool,
}

/// An account kind in stored JSON (`user`, `bot`, or `null`).
mod kind_text {
    use gic_proto::AuthorKind;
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

/// A timeline event that can be a member's triage: a label, an assignee,
/// a type or a milestone set, a close, a reopen, a transfer, a duplicate
/// mark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Act {
    /// `labeled`, `assigned`, `typed`, `milestoned`, `closed`,
    /// `reopened`, `transferred`, `duplicate`.
    pub kind: String,
    pub at_ms: i64,
    /// `None`: GitHub gave no account.
    pub actor: Option<Actor>,
    /// The label of a `labeled` event.
    pub label: Option<String>,
}

/// One of GitHub's pending suggestions for the issue
/// (`pendingSuggestions`, 2026). GitHub gives a rationale, no confidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    /// `label`, `type`, `assignee`, `close`, `field`.
    pub kind: String,
    /// The label, type, login or close reason it suggests; `None`: not
    /// given.
    pub value: Option<String>,
    pub rationale: Option<String>,
    pub at_ms: Option<i64>,
}

/// What the viewer may do on the issue (GitHub's `viewerCan*`); `None`:
/// not given.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Can {
    pub label: Option<bool>,
    pub close: Option<bool>,
    pub assign: Option<bool>,
    #[serde(rename = "type")]
    pub kind: Option<bool>,
}

/// One issue's triage facts, as one read gave them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriageFacts {
    /// The newest comments (at most `SAID`), oldest first.
    pub said: Vec<Said>,
    pub comments_total: u64,
    /// The newest comments' text (at most `RECENT`), by node ID.
    pub recent: Vec<(String, String)>,
    /// The newest events (at most `ACTS`), oldest first, and GitHub's
    /// count of events of those kinds.
    pub acts: Vec<Act>,
    pub acts_total: u64,
    /// `None`: the host has no suggestions.
    pub suggestions: Option<Vec<Suggestion>>,
    pub can: Can,
    pub locked: bool,
}

/// One issue of a triage read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriageIssue {
    pub issue: IssueRecord,
    pub facts: TriageFacts,
}

/// One repo's triage read: its open issues, newest update first (at most
/// `REPO_LIMIT`), and, when that read was cut, those that carry its
/// intake label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRead {
    pub issues: Vec<TriageIssue>,
    /// Every open issue was read: only then does a row the read did not
    /// return leave. After any other read its state is read (#645).
    pub complete: bool,
    /// The host's count of open issues.
    pub total: u64,
}

/// What the host says now of one issue of a repo (#645).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateNow {
    /// Open, with the host's `updatedAt`.
    Open {
        updated_at_ms: i64,
    },
    Closed {
        updated_at_ms: i64,
    },
    /// Not in this repo any more: deleted, moved, or made a discussion.
    Gone,
}

/// What gic knows of a row since its repo's last good read (#645).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Known {
    /// The read returned it, or its state was read after it: open, and not
    /// updated since its facts.
    Current,
    /// Its state was read: open, and updated since its facts were read.
    /// Who spoke last is not known.
    Changed,
    /// The read was cut before it and its state was not read: open or
    /// closed is not known.
    NotRead,
    /// A decision's row only: the issue closed, moved or was deleted since
    /// the user decided (review of #655).
    Left,
}

impl Known {
    /// What the row says of it; `None`: nothing to say.
    pub fn words(self) -> Option<&'static str> {
        match self {
            Self::Current => None,
            Self::Changed => Some("updated since gic read it"),
            Self::NotRead => Some("open? not read again"),
            Self::Left => Some("not open on GitHub now"),
        }
    }
}

/// What gic asks a repo's issues for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoAsk {
    pub node_id: String,
    pub full_name: String,
    /// When the read of every open issue is cut, also every open issue
    /// with this label.
    pub intake: Option<String>,
    pub limit: usize,
}

/// Who spoke, as the LAST column says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    Member,
    Reporter,
    Bot,
    Other,
}

impl Who {
    pub fn word(self) -> &'static str {
        match self {
            Self::Member => "member",
            Self::Reporter => "reporter",
            Self::Bot => "bot",
            Self::Other => "other",
        }
    }
}

/// A rule of the queue that holds (docs/specs/issues.md "The queue rule").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    /// 1: no member spoke or acted since it was opened.
    New,
    /// 2: a member asked for information, and the reporter answered last.
    ReporterReplied,
    /// 3: someone who is not a member wrote after the last member, in
    /// the window.
    Question,
    /// 4: it has the repo's intake label.
    Intake,
    /// 5: someone who is not a member reopened it.
    Reopened,
    /// The stored comments or events do not reach back to the last
    /// member action: gic cannot tell whether a member answered.
    MemberUnknown,
}

impl Rule {
    pub fn words(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::ReporterReplied => "reporter replied",
            Self::Question => "question after us",
            Self::Intake => "intake label",
            Self::Reopened => "reopened",
            Self::MemberUnknown => "member reply: not known",
        }
    }
}

/// A lane of the queue, in the order the tab shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    ReporterReplied,
    New,
    Questions,
    Suggests,
    Staged,
    /// Decisions a send claimed and did not give back: a write may have
    /// gone out (review of #610).
    Sending,
}

impl Lane {
    pub const ALL: [Self; 6] = [
        Self::ReporterReplied,
        Self::New,
        Self::Questions,
        Self::Suggests,
        Self::Staged,
        Self::Sending,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::ReporterReplied => "REPORTER REPLIED",
            Self::New => "NEW",
            Self::Questions => "QUESTIONS",
            Self::Suggests => "GITHUB SUGGESTS",
            Self::Staged => "STAGED",
            Self::Sending => "MAY HAVE GONE OUT \u{b7} CHECK GITHUB",
        }
    }
}

/// The first member reply of an issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "known", rename_all = "snake_case")]
pub enum FirstReply {
    /// A member replied first at `at_ms`: every comment was read.
    Yes { login: String, at_ms: i64 },
    /// Every comment was read, and no member replied.
    No,
    /// Older comments were not read: also when a member is among those
    /// read, since an older reply may come first.
    NotKnown,
}

/// Counts of the comments read, by who wrote them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub member: u64,
    pub reporter: u64,
    pub bot: u64,
    pub other: u64,
}

/// What the queue rule found for one issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Judged {
    /// The rules that hold, in the order of `Rule`'s lanes.
    pub rules: Vec<Rule>,
    /// The lane it goes in; `None`: it does not wait on us.
    pub lane: Option<Lane>,
    /// It waits on its reporter since then: a member asked for
    /// information and spoke last.
    pub on_reporter_ms: Option<i64>,
    /// WAIT counts from then: the first word no member answered (or a
    /// reopen, or the intake label's time); `None`: nothing waits.
    pub wait_from_ms: Option<i64>,
    /// Who wrote the newest comment, and when; `None`: no comment.
    pub last: Option<(Who, i64)>,
    /// The last member action read, and whose.
    pub last_member: Option<(Option<String>, i64)>,
    /// The reporter's last word (the opening counts).
    pub last_reporter_ms: Option<i64>,
    pub first_reply: FirstReply,
    pub counts: Counts,
    /// The read reaches back to the last member action.
    pub member_known: bool,
}

/// The repo's rules for `judge`, found once per repo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    pub maintainers: Vec<String>,
    /// The repo's intake and "needs info" labels; `None`: none, or not
    /// known.
    pub intake: Option<String>,
    pub needs_info: Option<String>,
    /// More labels than were read, and no label found among those read:
    /// the repo may have one (#645). An issue's own labels say whether it
    /// carries one.
    pub intake_unknown: bool,
    pub needs_info_unknown: bool,
    /// The viewer's login: the viewer counts as a member of a repo it can
    /// triage.
    pub viewer: Option<String>,
    pub window_ms: i64,
}

impl Rules {
    /// The rules of `repo` under `config`: its labels from the config, or
    /// found among the repo's labels.
    pub fn of(config: &TriageConfig, repo: &TriageRepo, viewer: Option<&str>) -> Self {
        let own = config.rules(&repo.repo.full_name);
        let intake = own
            .and_then(|r| r.intake_label.clone())
            .or_else(|| find_label(&repo.labels, INTAKE_LABELS).map(str::to_owned));
        let needs_info = own
            .and_then(|r| r.needs_info_label.clone())
            .or_else(|| find_label(&repo.labels, NEEDS_INFO_LABELS).map(str::to_owned));
        let cut = !repo.labels_whole();
        Self {
            maintainers: own.map(|r| r.maintainers.clone()).unwrap_or_default(),
            intake_unknown: cut && intake.is_none(),
            needs_info_unknown: cut && needs_info.is_none(),
            intake,
            needs_info,
            viewer: viewer.map(str::to_owned),
            window_ms: config.window_ms(),
        }
    }

    fn member(&self, login: Option<&str>, kind: AuthorKind, association: &str) -> bool {
        if kind == AuthorKind::Bot {
            return false;
        }
        if matches!(association, "OWNER" | "MEMBER" | "COLLABORATOR") {
            return true;
        }
        let Some(login) = login else {
            return false;
        };
        self.viewer
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case(login))
            || self
                .maintainers
                .iter()
                .any(|m| m.eq_ignore_ascii_case(login))
    }

    /// The issue's label that is the repo's intake label; a known name
    /// when the repo's is not known.
    pub fn intake_on<'a>(&self, issue: &'a IssueRecord) -> Option<&'a str> {
        label_on(
            issue,
            self.intake.as_deref(),
            self.intake_unknown,
            INTAKE_LABELS,
        )
    }

    fn needs_info_on<'a>(&self, issue: &'a IssueRecord) -> Option<&'a str> {
        label_on(
            issue,
            self.needs_info.as_deref(),
            self.needs_info_unknown,
            NEEDS_INFO_LABELS,
        )
    }
}

/// The issue's label that is `own`, or when the repo's is not known, the
/// first one with a name of `names`.
pub fn label_on<'a>(
    issue: &'a IssueRecord,
    own: Option<&str>,
    unknown: bool,
    names: &[&str],
) -> Option<&'a str> {
    let mut labels = issue.labels.iter().map(|l| l.name.as_str());
    match own {
        Some(own) => labels.find(|l| l.eq_ignore_ascii_case(own)),
        None if unknown => labels.find(|l| names.contains(&plain(l).as_str())),
        None => None,
    }
}

/// The queue rule for one open issue (docs/specs/issues.md "The queue
/// rule"). `asked_ms`: gic sent a "needs info" decision then (local
/// state). Pure: the facts and the time only.
pub fn judge(
    issue: &IssueRecord,
    facts: &TriageFacts,
    rules: &Rules,
    asked_ms: Option<i64>,
    now_ms: i64,
) -> Judged {
    let reporter = issue.author_login.as_deref();
    let same = |a: Option<&str>, b: Option<&str>| match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    };
    let reporter_member = rules.member(reporter, issue.author_kind, &issue.author_association);
    // GitHub hides a private membership: a person who acted on another's
    // issue as only a member can is one, also in the comments (#1016).
    let acted = |login: Option<&str>| {
        (facts.acts.iter().filter_map(|a| a.actor.as_ref()))
            .any(|x| x.kind == AuthorKind::User && same(Some(&x.login), login))
    };
    let who = |login: Option<&str>, kind: AuthorKind, association: &str| -> Who {
        if kind == AuthorKind::Bot {
            Who::Bot
        } else if rules.member(login, kind, association) || (!same(login, reporter) && acted(login))
        {
            Who::Member
        } else if same(login, reporter) {
            Who::Reporter
        } else {
            Who::Other
        }
    };
    // The words: the opening and each comment read, oldest first.
    let mut words: Vec<(Who, i64, Option<&str>)> = vec![(
        if reporter_member {
            Who::Member
        } else {
            Who::Reporter
        },
        issue.created_at_ms,
        reporter,
    )];
    let mut counts = Counts::default();
    for s in &facts.said {
        let w = who(s.login.as_deref(), s.kind, &s.association);
        match w {
            Who::Member => counts.member += 1,
            Who::Reporter => counts.reporter += 1,
            Who::Bot => counts.bot += 1,
            Who::Other => counts.other += 1,
        }
        words.push((w, s.at_ms, s.login.as_deref()));
    }
    // A member's act: a person who is not the reporter (or who is a
    // member), never a bot. GitHub lets only people who can triage label,
    // assign, type or set a milestone; a reporter closes or reopens their
    // own issue.
    let member_act = |a: &Act| {
        let Some(actor) = &a.actor else {
            return false;
        };
        if actor.kind == AuthorKind::Bot {
            return false;
        }
        let own = same(Some(&actor.login), reporter);
        rules.member(Some(&actor.login), actor.kind, "")
            || (!own && actor.kind == AuthorKind::User)
            || (own && reporter_member)
    };
    let mut last_member: Option<(Option<String>, i64)> = None;
    let mut later = |login: Option<&str>, at: i64| {
        if last_member.as_ref().is_none_or(|(_, t)| at >= *t) {
            last_member = Some((login.map(str::to_owned), at));
        }
    };
    for (w, at, login) in &words {
        if *w == Who::Member {
            later(*login, *at);
        }
    }
    for a in facts.acts.iter().filter(|a| member_act(a)) {
        later(a.actor.as_ref().map(|x| x.login.as_str()), a.at_ms);
    }
    let floor = last_member.as_ref().map_or(i64::MIN, |(_, t)| *t);
    // Items not read are older than the oldest read: the read reaches
    // back to the last member action when its oldest item is not newer.
    let covers =
        |complete: bool, oldest: Option<i64>| complete || oldest.is_some_and(|o| o <= floor);
    let member_known = covers(
        facts.said.len() as u64 >= facts.comments_total,
        facts.said.first().map(|s| s.at_ms),
    ) && covers(
        facts.acts.len() as u64 >= facts.acts_total,
        facts.acts.first().map(|a| a.at_ms),
    );
    let after = |at: i64| last_member.as_ref().is_none_or(|(_, t)| at > *t);
    let unanswered: Vec<i64> = words
        .iter()
        .filter(|(w, at, _)| matches!(w, Who::Reporter | Who::Other) && after(*at))
        .map(|(_, at, _)| *at)
        .collect();
    let reopened: Option<i64> = facts
        .acts
        .iter()
        .filter(|a| a.kind == "reopened" && !member_act(a) && after(a.at_ms))
        .map(|a| a.at_ms)
        .min();
    let last_word = words.iter().rev().find(|(w, ..)| *w != Who::Bot);
    let needs_info = rules.needs_info_on(issue).is_some()
        || asked_ms.is_some_and(|a| {
            last_member
                .as_ref()
                .is_some_and(|(_, t)| a.saturating_add(ASKED_SLACK_MS) >= *t)
        });
    let intake_label = rules.intake_on(issue);
    let intake = intake_label.is_some();
    let mut rules_held = Vec::new();
    let replied = needs_info
        && last_member.is_some()
        && last_word.is_some_and(|(w, at, _)| *w == Who::Reporter && after(*at));
    if replied {
        rules_held.push(Rule::ReporterReplied);
    }
    if last_member.is_none() {
        rules_held.push(if member_known {
            Rule::New
        } else {
            Rule::MemberUnknown
        });
    } else if !member_known {
        rules_held.push(Rule::MemberUnknown);
    }
    if intake {
        rules_held.push(Rule::Intake);
    }
    if reopened.is_some() {
        rules_held.push(Rule::Reopened);
    }
    let in_window = now_ms - issue.updated_at_ms <= rules.window_ms;
    if last_member.is_some() && !replied && !unanswered.is_empty() && in_window {
        rules_held.push(Rule::Question);
    }
    let suggests = facts.suggestions.as_ref().is_some_and(|s| !s.is_empty());
    let lane = if replied {
        Some(Lane::ReporterReplied)
    } else if suggests {
        Some(Lane::Suggests)
    } else if rules_held.iter().any(|r| {
        matches!(
            r,
            Rule::New | Rule::Intake | Rule::Reopened | Rule::MemberUnknown
        )
    }) {
        Some(Lane::New)
    } else if rules_held.contains(&Rule::Question) {
        Some(Lane::Questions)
    } else {
        None
    };
    let on_reporter_ms =
        (needs_info && lane.is_none() && last_word.is_some_and(|(w, ..)| *w == Who::Member))
            .then(|| last_member.as_ref().map(|(_, t)| *t))
            .flatten();
    let intake_at = intake
        .then(|| {
            facts
                .acts
                .iter()
                .rev()
                .find(|a| {
                    a.kind == "labeled"
                        && a.label
                            .as_deref()
                            .zip(intake_label)
                            .is_some_and(|(l, i)| l.eq_ignore_ascii_case(i))
                })
                .map(|a| a.at_ms)
        })
        .flatten();
    let suggested_at = facts
        .suggestions
        .iter()
        .flatten()
        .filter_map(|s| s.at_ms)
        .min();
    let wait_from_ms = lane.and_then(|_| {
        unanswered
            .first()
            .copied()
            .into_iter()
            .chain(reopened)
            .min()
            .or(intake_at)
            .or(suggested_at)
    });
    // The first member reply is known only when the comments read reach
    // back to the first comment: the first member among the newest 10 is
    // not the first (review of #610: one showed +6d, GitHub's first was
    // +1d).
    let all_said = facts.said.len() as u64 >= facts.comments_total;
    let first_reply = match words.iter().skip(1).find(|(w, ..)| *w == Who::Member) {
        Some((_, at, login)) if all_said => FirstReply::Yes {
            login: login.unwrap_or("ghost").to_owned(),
            at_ms: *at,
        },
        None if all_said => FirstReply::No,
        _ => FirstReply::NotKnown,
    };
    let last = facts
        .said
        .last()
        .map(|s| (who(s.login.as_deref(), s.kind, &s.association), s.at_ms));
    let last_reporter_ms = words
        .iter()
        .rev()
        .find(|(w, _, l)| *w == Who::Reporter || same(*l, reporter))
        .map(|(_, at, _)| *at);
    Judged {
        rules: rules_held,
        lane,
        on_reporter_ms,
        wait_from_ms,
        last,
        last_member,
        last_reporter_ms,
        first_reply,
        counts,
        member_known,
    }
}

/// Activity that wakes a snooze early: what the newest comment that is
/// not a bot's and the issue's state say. A bot's comment changes none
/// of it.
pub fn activity(issue: &IssueRecord, facts: &TriageFacts) -> String {
    let last = facts
        .said
        .iter()
        .rev()
        .find(|s| s.kind != AuthorKind::Bot)
        .map_or_else(|| "-".to_owned(), |s| s.node_id.clone());
    let humans = facts
        .said
        .iter()
        .filter(|s| s.kind != AuthorKind::Bot)
        .count();
    format!(
        "{}|{}|{}",
        match issue.state {
            IssueState::Open => "open",
            IssueState::Closed => "closed",
        },
        last,
        humans
    )
}

/// Facts shown as tags in WHY: never a score, and never a reason to hide
/// an issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "tag", rename_all = "snake_case")]
pub enum Tag {
    /// GitHub's association: the author never committed to the repo
    /// (`FIRST_TIME_CONTRIBUTOR`) or to GitHub (`FIRST_TIMER`).
    FirstTime,
    /// Hidden characters in the title or the description.
    HiddenChars { count: usize },
    /// Links in the description.
    Links { count: usize },
    /// A stored issue of the same repo with a similar title.
    Similar { number: u64 },
    /// A GitHub suggestion.
    Suggests { words: String },
}

impl Tag {
    pub fn words(&self) -> String {
        match self {
            Self::FirstTime => "first-timer".into(),
            Self::HiddenChars { count } => format!("{count} hidden chars"),
            Self::Links { count: 1 } => "1 link".into(),
            Self::Links { count } => format!("{count} links"),
            Self::Similar { number } => format!("similar #{number}"),
            Self::Suggests { words } => words.clone(),
        }
    }
}

/// The start of a UTC day written `YYYY-MM-DD`, in ms; `None` for any
/// other text or a date that does not exist.
pub fn parse_day(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| text.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days_in = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&m) || d < 1 || d > days_in[usize::try_from(m - 1).ok()?] {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * DAY_MS)
}

/// Links (`http://`, `https://`) in a text.
pub fn links(text: &str) -> usize {
    text.match_indices("http")
        .filter(|(i, _)| {
            let rest = &text[*i..];
            rest.starts_with("https://") || rest.starts_with("http://")
        })
        .count()
}

/// A suggestion in words: `label bug`, `type Bug`, `close as not planned`.
pub fn suggestion_words(s: &Suggestion) -> String {
    let value = s.value.as_deref().map(crate::text::clean);
    match (s.kind.as_str(), value) {
        ("close", Some(v)) => format!("close as {}", v.to_lowercase().replace('_', " ")),
        (kind, Some(v)) => format!("{kind} {v}"),
        (kind, None) => kind.to_owned(),
    }
}

/// Whether these [`suggestion_words`] propose the value of an issue
/// field: free text, unlike a label, a type or a login.
pub fn suggests_a_field_value(words: &str) -> bool {
    words.starts_with("field ")
}

/// The tags of one issue (the similar issue is the cache's, apart).
pub fn tags(issue: &IssueRecord, facts: &TriageFacts) -> Vec<Tag> {
    let mut out = Vec::new();
    if matches!(
        issue.author_association.as_str(),
        "FIRST_TIME_CONTRIBUTOR" | "FIRST_TIMER"
    ) {
        out.push(Tag::FirstTime);
    }
    let body = issue.body.as_deref().unwrap_or_default();
    let hidden = crate::text::hidden_chars(&issue.title, false)
        + body
            .lines()
            .map(|l| crate::text::hidden_chars(l, false))
            .sum::<usize>();
    if hidden > 0 {
        out.push(Tag::HiddenChars { count: hidden });
    }
    let n = links(body);
    if n > 0 {
        out.push(Tag::Links { count: n });
    }
    if let Some(s) = facts.suggestions.iter().flatten().next() {
        out.push(Tag::Suggests {
            words: suggestion_words(s),
        });
    }
    out
}

/// Why an issue closes, as a staged decision says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseWhy {
    Completed,
    NotPlanned,
    Duplicate,
}

impl CloseWhy {
    pub fn words(self) -> &'static str {
        match self {
            Self::Completed => "as done",
            Self::NotPlanned => "as not planned",
            Self::Duplicate => "as a duplicate",
        }
    }
}

/// The reporter's comments `!` can hide: those read and not hidden yet,
/// by node ID; and whether older comments were not read (the reporter's
/// among them are not hidden). GitHub cannot hide an issue's own text.
pub fn reporter_comments(issue: &IssueRecord, facts: &TriageFacts) -> (Vec<String>, bool) {
    let reporter = issue.author_login.as_deref();
    let ids = facts
        .said
        .iter()
        .filter(|s| {
            !s.minimized
                && s.login
                    .as_deref()
                    .zip(reporter)
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        })
        .map(|s| s.node_id.clone())
        .collect();
    (ids, (facts.said.len() as u64) < facts.comments_total)
}

/// The classifiers `!` offers on this issue's host. A host without
/// GitHub's suggestions is a GitHub Enterprise Server (`ISSUES_SERVER`),
/// whose schema (3.19 to 3.22) has no `LOW_QUALITY` (review of #610).
pub fn minimize_kinds(facts: &TriageFacts) -> &'static [Minimize] {
    if facts.suggestions.is_some() {
        &[Minimize::Spam, Minimize::LowQuality]
    } else {
        &[Minimize::Spam]
    }
}

/// Why comments are minimized (`minimizeComment`'s classifier).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Minimize {
    Spam,
    LowQuality,
}

impl Minimize {
    pub fn host(self) -> &'static str {
        match self {
            Self::Spam => "SPAM",
            Self::LowQuality => "LOW_QUALITY",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::Spam => "as spam",
            Self::LowQuality => "as low quality",
        }
    }
}

/// One GitHub write of a staged decision, by names: the prepare step
/// finds the IDs when the user sends (ADR 0019).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "write", rename_all = "snake_case")]
pub enum Write {
    Comment {
        body: String,
        /// A "needs info" decision's comment (`i`): once sent, rule 2
        /// waits for the reporter.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        asks_info: bool,
    },
    AddLabels {
        names: Vec<String>,
    },
    RemoveLabels {
        names: Vec<String>,
    },
    SetType {
        name: String,
    },
    Assign {
        logins: Vec<String>,
    },
    Unassign {
        logins: Vec<String>,
    },
    Close {
        why: CloseWhy,
        /// `owner/name#n` of the issue it duplicates.
        duplicate_of: Option<String>,
    },
    Reopen,
    Transfer {
        to: String,
    },
    /// Minimize the reporter's comments (node IDs). GitHub cannot
    /// minimize an issue's own description: only comments are
    /// `Minimizable`.
    Minimize {
        comments: Vec<String>,
        why: Minimize,
    },
    Lock,
    Unlock,
}

impl Write {
    /// What it does, in words, for the row and the dialog.
    pub fn words(&self) -> String {
        use crate::text::clean;
        let list = |l: &[String]| l.iter().map(|x| clean(x)).collect::<Vec<_>>().join(", ");
        match self {
            Self::Comment { body, .. } => {
                let first = body.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                format!("comment \u{201c}{}\u{201d}", clean(first))
            }
            Self::AddLabels { names } => format!("label {}", list(names)),
            Self::RemoveLabels { names } => format!("remove label {}", list(names)),
            Self::SetType { name } => format!("type {}", clean(name)),
            Self::Assign { logins } => format!("assign {}", list(logins)),
            Self::Unassign { logins } => format!("unassign {}", list(logins)),
            Self::Close {
                why: CloseWhy::Duplicate,
                duplicate_of: Some(d),
            } => format!("close as duplicate of {}", clean(d)),
            Self::Close { why, .. } => format!("close {}", why.words()),
            Self::Reopen => "reopen".into(),
            Self::Transfer { to } => format!("transfer to {}", clean(to)),
            Self::Minimize { comments, why } => format!(
                "minimize {} {}",
                if comments.len() == 1 {
                    "1 comment".to_owned()
                } else {
                    format!("{} comments", comments.len())
                },
                why.words()
            ),
            Self::Lock => "lock as spam".into(),
            Self::Unlock => "unlock".into(),
        }
    }
}

/// The writes of one staged decision, in the order they are sent: a
/// comment before a close, so the reporter reads why.
pub fn ordered(mut writes: Vec<Write>) -> Vec<Write> {
    let rank = |w: &Write| match w {
        Write::Comment { .. } => 0,
        Write::AddLabels { .. }
        | Write::RemoveLabels { .. }
        | Write::SetType { .. }
        | Write::Assign { .. }
        | Write::Unassign { .. } => 1,
        Write::Reopen => 2,
        Write::Close { .. } => 3,
        Write::Lock | Write::Unlock => 4,
        // After the close and the lock: a refused hide stops only itself
        // (review of #610).
        Write::Minimize { .. } => 5,
        Write::Transfer { .. } => 6,
    };
    writes.sort_by_key(rank);
    writes
}

/// Fill a saved reply's `{reporter}`, `{repo}` and `{duplicate}`. Only
/// text the preview shows goes in; a name is cleaned first.
pub fn fill(template: &str, reporter: Option<&str>, repo: &str, duplicate: Option<&str>) -> String {
    let clean = crate::text::clean;
    template
        .replace(
            "{reporter}",
            &reporter.map_or_else(|| "there".to_owned(), |r| format!("@{}", clean(r))),
        )
        .replace("{repo}", &clean(repo))
        .replace("{duplicate}", &duplicate.map(clean).unwrap_or_default())
}

/// A decision to stage on one issue: its writes, and the issue's
/// `updatedAt` as the user saw it (verbatim).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage {
    pub id: IssueId,
    pub seen_updated: String,
    pub writes: Vec<Write>,
    /// An inverse: what it does not take back (`send::taken_back`).
    pub leaves: Vec<String>,
}

/// A decision the session staged: the one it replaced, and what it staged,
/// so each view knows an inverse it holds too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedNow {
    pub id: IssueId,
    pub before: Option<Staged>,
    pub seen_updated: String,
    /// As `ordered`.
    pub writes: Vec<Write>,
}

/// A staged decision as stored (`issue_triage`, kind `staged`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub issue: IssueId,
    /// Its order among staged decisions.
    pub seq: i64,
    pub decided_at_ms: i64,
    /// The issue's `updatedAt` (verbatim) when the user decided: the send
    /// holds it when GitHub's is newer.
    pub seen_updated: String,
    pub writes: Vec<Write>,
    /// The writes of an inverse among them, each with what that inverse
    /// does not take back: it holds while one of them is there (#747).
    pub leaves: Vec<(Write, Vec<String>)>,
    /// A send claimed it and has not given it back (kind `sending`): being
    /// sent now, or left by a send that stopped after a write may have
    /// gone out. Shown apart, never sent again by itself.
    pub sending: bool,
}

impl Staged {
    /// What the decision does not take back, each once.
    pub fn leaves(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for words in self.leaves.iter().flat_map(|(_, l)| l) {
            if !out.contains(words) {
                out.push(words.clone());
            }
        }
        out
    }
}

/// A snooze as stored (`issue_triage`, kind `snooze`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snooze {
    pub issue: IssueId,
    pub until_ms: i64,
    /// `activity` when it was snoozed: other activity wakes it early.
    pub activity: String,
}

/// One repo of the tab, with its last read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoState {
    pub full_name: String,
    pub repo_db_id: u64,
    pub private: bool,
    /// What GitHub said of the viewer's permission; `None`: not read yet,
    /// or `gone`.
    pub permission: Option<String>,
    /// The last whole sync found no such repo for the token.
    pub gone: bool,
    pub triaged: bool,
    pub creation_policy: Option<String>,
    pub sync: Option<crate::cache::SyncStatus>,
    /// Issues stored for it (all, not only those that wait).
    pub stored: usize,
    /// Its intake and "needs info" labels. With `..._unknown`, `None` is
    /// not known (more labels than read, or not read yet), never none.
    pub intake: Option<String>,
    pub needs_info: Option<String>,
    pub intake_unknown: bool,
    pub needs_info_unknown: bool,
    pub labels: Vec<String>,
    pub labels_total: u64,
    pub issue_types: Option<Vec<String>>,
}

/// One row of the queue.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub issue: crate::cache::StoredIssue,
    pub facts: TriageFacts,
    pub judged: Judged,
    pub tags: Vec<Tag>,
    /// Up to `SIMILAR` stored issues of the same repo with a similar
    /// title: number, title, open, closed reason.
    pub similar: Vec<Similar>,
    pub staged: Option<Staged>,
    pub facts_at_ms: i64,
    /// Whether its state and facts hold since the repo's last good read.
    pub known: Known,
    /// When gic last read that it is open.
    pub open_at_ms: i64,
}

impl Row {
    /// WAIT counts from then; `None`: nothing waits, or it is not known
    /// (`known` is not `Current`).
    pub fn wait_from_ms(&self) -> Option<i64> {
        self.judged
            .wait_from_ms
            .filter(|_| self.known == Known::Current)
    }
}

/// A stored issue like another: the hint for `=`, never "duplicate".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Similar {
    #[serde(skip)]
    pub id: IssueId,
    pub full_name: String,
    pub number: u64,
    pub title: String,
    pub standing: &'static str,
    pub updated_at_ms: i64,
}

/// The tab as the view shows it: lanes in order, then the folded counts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Queue {
    pub lanes: Vec<(Lane, Vec<Row>)>,
    /// Waiting on the reporter: each row's issue and since when.
    pub on_reporter: Vec<(IssueId, i64)>,
    /// Issues that waited on the reporter when they were read and whose
    /// facts are not known now (`Known`).
    pub on_reporter_unknown: usize,
    /// Decisions staged or claimed by a send whose issue the cache does
    /// not hold: they have no row.
    pub decisions_not_shown: usize,
    /// Snoozed rows: issue and until when.
    pub snoozed: Vec<(IssueId, i64)>,
    pub repos: Vec<RepoState>,
    /// The repos of my world (and the config) whose permission was not
    /// read yet or failed: they count `?`.
    pub unknown_repos: usize,
    /// The newest good read of any repo.
    pub synced_at_ms: Option<i64>,
    /// The tab's own sync (`issues:triage`): when the whole tab last
    /// synced, and why its last sync failed.
    pub sync: Option<crate::cache::SyncStatus>,
    pub warn_ms: i64,
    pub alert_ms: i64,
    pub window_ms: i64,
}

impl Queue {
    /// Rows that wait on us (not staged, not sent). Not those whose state
    /// is not known: `not_read`.
    pub fn waiting(&self) -> usize {
        self.lanes
            .iter()
            .filter(|(l, _)| !matches!(l, Lane::Staged | Lane::Sending))
            .flat_map(|(_, r)| r)
            .filter(|r| r.known != Known::NotRead)
            .count()
    }

    /// Rows in any lane whose state is not known: the last read of their
    /// repo did not reach them (#645).
    pub fn not_read(&self) -> usize {
        self.rows().filter(|r| r.known == Known::NotRead).count()
    }

    pub fn staged(&self) -> usize {
        self.lanes
            .iter()
            .filter(|(l, _)| *l == Lane::Staged)
            .map(|(_, r)| r.len())
            .sum()
    }

    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        self.lanes.iter().flat_map(|(_, r)| r.iter())
    }

    /// The repos the viewer can triage.
    pub fn triaged(&self) -> usize {
        self.repos.iter().filter(|r| r.triaged).count()
    }
}

/// The rows in their lanes, then the folded ones: waiting on the
/// reporter (since when), how many of those are not known now, and
/// snoozed (until when).
pub type Laned = (
    Vec<(Lane, Vec<Row>)>,
    Vec<(IssueId, i64)>,
    usize,
    Vec<(IssueId, i64)>,
);

/// Order the rows into lanes: staged first by decision, snoozed and
/// waiting-on-reporter folded, the rest by lane. Oldest wait first;
/// GITHUB SUGGESTS newest first; STAGED as decided.
pub fn lanes(rows: Vec<Row>, snoozes: &[Snooze], now_ms: i64) -> Laned {
    let mut by: BTreeMap<Lane, Vec<Row>> = BTreeMap::new();
    let mut on_reporter = Vec::new();
    let mut on_reporter_unknown = 0;
    let mut snoozed = Vec::new();
    for row in rows {
        if let Some(s) = &row.staged {
            let lane = if s.sending {
                Lane::Sending
            } else {
                Lane::Staged
            };
            by.entry(lane).or_default().push(row);
            continue;
        }
        let snooze = snoozes
            .iter()
            .find(|s| s.issue == row.issue.id)
            .filter(|s| {
                s.until_ms > now_ms && s.activity == activity(&row.issue.record, &row.facts)
            });
        if let Some(s) = snooze {
            snoozed.push((row.issue.id.clone(), s.until_ms));
            continue;
        }
        match row.judged.lane {
            Some(lane) => by.entry(lane).or_default().push(row),
            None => {
                if let Some(at) = row.judged.on_reporter_ms {
                    if row.known == Known::Current {
                        on_reporter.push((row.issue.id.clone(), at));
                    } else {
                        on_reporter_unknown += 1;
                    }
                }
            }
        }
    }
    for (lane, rows) in &mut by {
        match lane {
            Lane::Staged | Lane::Sending => {
                rows.sort_by_key(|r| r.staged.as_ref().map_or(0, |s| s.seq));
            }
            Lane::Suggests => rows.sort_by_key(|r| {
                (
                    r.known == Known::NotRead,
                    std::cmp::Reverse(r.issue.record.updated_at_ms),
                    r.issue.record.number,
                )
            }),
            _ => rows.sort_by_key(|r| {
                (
                    r.wait_from_ms().unwrap_or(i64::MAX),
                    r.issue.record.repo.full_name.to_lowercase(),
                    r.issue.record.number,
                )
            }),
        }
    }
    on_reporter.sort_by_key(|(_, at)| *at);
    snoozed.sort_by_key(|(_, at)| *at);
    let lanes = Lane::ALL
        .iter()
        .filter_map(|l| by.remove(l).map(|r| (*l, r)))
        .collect();
    (lanes, on_reporter, on_reporter_unknown, snoozed)
}

/// The tab key of the Triage tab's whole sync: its `sync_state` row
/// (`issues:triage`) says when the tab last synced and why it failed.
pub const TAB_KEY: &str = "triage";

/// The Triage tab, for the issues view's list of tabs: its key is not a
/// search; the session reads it with `sync`, never as a search.
pub fn tab() -> crate::issues::Tab {
    crate::issues::Tab {
        key: TAB_KEY.into(),
        title: "Triage".into(),
    }
}

/// The repos the tab looks at: my world, then the config's, less the
/// skipped. By ID, node ID and name; config names the cache does not hold
/// are looked up on the host. Those GitHub did not find are returned
/// apart, by name.
async fn candidates<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    config: &TriageConfig,
    now_ms: i64,
) -> crate::Result<(Vec<(u64, String, String)>, Vec<String>)> {
    let since = now_ms - i64::try_from(crate::events::STAY.as_millis()).unwrap_or(i64::MAX);
    let mut ids = cache.world_repos(since).await?;
    let mut extra: Vec<RepoRecord> = Vec::new();
    let mut missing = Vec::new();
    for name in &config.repos {
        match cache.repo_id(name.clone()).await? {
            Some(id) => {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            None => match provider.repo(name).await {
                Ok(repo) => extra.push(repo),
                Err(e) if e.stops_all() => return Err(e),
                Err(e) => {
                    tracing::warn!(code = e.code().as_str(), "a triage repo cannot be read");
                    missing.push(name.clone());
                }
            },
        }
    }
    let mut out = cache.repo_nodes(ids).await?;
    for r in extra {
        if !out.iter().any(|(id, ..)| *id == r.db_id) {
            out.push((r.db_id, r.node_id, r.full_name));
        }
    }
    out.retain(|(_, _, name)| !config.skips(name));
    Ok((out, missing))
}

/// The repos the queue shows (`cache::QueueAsk::repos`): the candidates
/// the cache holds, without a host read.
pub async fn shown_repos(
    cache: &crate::cache::Cache,
    config: &TriageConfig,
    now_ms: i64,
) -> crate::Result<(Vec<u64>, usize)> {
    let since = now_ms - i64::try_from(crate::events::STAY.as_millis()).unwrap_or(i64::MAX);
    let mut ids = cache.world_repos(since).await?;
    let mut unknown = 0;
    for name in &config.repos {
        match cache.repo_id(name.clone()).await? {
            Some(id) if !ids.contains(&id) => ids.push(id),
            Some(_) => {}
            None => unknown += 1,
        }
    }
    let named = cache.repo_nodes(ids).await?;
    Ok((
        named
            .into_iter()
            .filter(|(_, _, name)| !config.skips(name))
            .map(|(id, ..)| id)
            .collect(),
        unknown,
    ))
}

/// Sync the Triage tab under the shared schedule, as an issue tab
/// (`issues::sync_tab`): nothing while a stored rate limit or the tab's
/// backoff holds it, a claim on its slot (`issues:triage`), a background
/// read only while the budget allows. Then: the triage facts of every
/// repo it looks at (a batch of 50 per request), and the open issues of
/// each repo the viewer can triage, one repo at a time, each stored in
/// one transaction with its own sync state. A repo whose read fails
/// keeps its rows and stores why; the others go on. A rate limit or a
/// refused token stops the sync: every next request would fail too.
/// `showing`: the session hears of each repo stored, to show it.
pub async fn sync<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    config: &TriageConfig,
    clock: crate::session::Clock,
    failures: u32,
    asked: crate::issues::Asked,
    showing: Option<&crate::issues::Showing>,
) -> std::result::Result<crate::issues::Synced, crate::session::Failure> {
    use crate::issues::{Skipped, Synced};
    use crate::session::{Failure, schedule};
    let now = clock();
    let fail = |error: crate::Error, failures: u32| Failure {
        retry_in: schedule::backoff(&error, failures + 1, schedule::random_unit()),
        error,
        listed: false,
    };
    let stored = |e: crate::Error| Failure {
        retry_in: Some(schedule::BACKOFF_BASE),
        error: e,
        listed: false,
    };
    let hold = cache.world_hold().await.map_err(stored)?;
    let own = cache
        .issue_tab_status(TAB_KEY.into())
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
    let until = now + duration_ms(schedule::jitter(schedule::FOCUSED, 0.0));
    if !cache
        .claim_scope(format!("issues:{TAB_KEY}"), now, until, asked.take_slot)
        .await
        .map_err(stored)?
    {
        return Ok(Synced::Skipped(Skipped::Claimed));
    }
    // The session gives this claim back if it drops the walk or quits.
    if let Some(rows) = showing {
        rows.claimed
            .store(until, std::sync::atomic::Ordering::Relaxed);
    }
    let started = clock();
    let whole = async {
        let (repos, missing) = candidates(provider, cache, config, started).await?;
        if !missing.is_empty() {
            tracing::warn!(count = missing.len(), "triage repos GitHub did not find");
        }
        // The repos' facts, a batch at a time.
        let mut read = Vec::with_capacity(repos.len());
        let mut looked = crate::cache::Looked::default();
        for batch in repos.chunks(50) {
            let ids: Vec<String> = batch.iter().map(|(_, node, _)| node.clone()).collect();
            let found = provider.triage_repos(&ids).await?;
            for ((id, ..), now) in batch.iter().zip(found) {
                match now {
                    RepoNow::Gone => looked.gone.push(*id),
                    RepoNow::NotKnown => {}
                    RepoNow::Read(r) => {
                        if r.triaged() {
                            looked.triaged.push(*id);
                        } else if r.lost() {
                            looked.lost.push(*id);
                        }
                        read.push(*r);
                    }
                }
            }
        }
        cache.record_triage_repos(read.clone(), started).await?;
        // Every batch was read whole: the rows of a repo that is lost, or
        // that the tab looks at no more, leave in time (#645). A config
        // repo that was not found can be one stored under an older name,
        // so none is "looked at no more" then.
        looked.all = missing
            .is_empty()
            .then(|| repos.iter().map(|(id, ..)| *id).collect());
        let left = cache.forget_triage_repos(started, looked).await?;
        if left > 0 {
            tracing::info!(left, "rows of triage repos no longer looked at left");
        }
        crate::Result::Ok(read)
    }
    .await;
    let repos = match whole {
        Ok(r) => r,
        Err(error) => return Err(failed(cache, clock, started, error, failures, &fail).await),
    };
    let mut result = crate::cache::FetchResult::default();
    // Never read first, then the oldest read: a repo that never showed
    // comes first.
    let mut order = Vec::with_capacity(repos.len());
    for r in repos.into_iter().filter(TriageRepo::triaged) {
        let status = cache
            .issue_tab_status(crate::cache::triage_key(r.repo.db_id))
            .await
            .map_err(stored)?;
        order.push((status.as_ref().and_then(|s| s.last_synced_at_ms), status, r));
    }
    order.sort_by_key(|(at, _, r)| (*at, r.repo.full_name.to_lowercase()));
    for (_, status, repo) in order {
        let key = crate::cache::triage_key(repo.repo.db_id);
        if status
            .as_ref()
            .and_then(|s| s.next_allowed_at_ms)
            .is_some_and(|t| t > clock())
        {
            continue;
        }
        let rules = Rules::of(config, &repo, None);
        let ask = RepoAsk {
            node_id: repo.repo.node_id.clone(),
            full_name: repo.repo.full_name.clone(),
            intake: rules.intake.clone(),
            limit: REPO_LIMIT,
        };
        let began = clock();
        match provider.triage_issues(&ask).await {
            Ok(read) => {
                let cut = !read.complete;
                let r = cache
                    .record_triage_read(repo.repo.db_id, began, clock(), read)
                    .await
                    .map_err(|e| fail(e, failures))?;
                result.inserted += r.inserted;
                result.updated += r.updated;
                result.members_removed += r.members_removed;
                let room = asked.by_user
                    || provider
                        .graphql_budget()
                        .is_none_or(|b| b.allows_background(clock()));
                let mut unread = None;
                if cut && !r.outdated && room {
                    let found = read_unseen(provider, cache, config, &repo, began, clock).await;
                    result.members_removed += found.left;
                    unread = found.error;
                    // Every row the queue shows was read: the others that
                    // no read reached for long leave (review of #655).
                    if found.whole {
                        result.members_removed += cache
                            .forget_unseen_triage(repo.repo.db_id)
                            .await
                            .map_err(|e| fail(e, failures))?;
                    }
                }
                // The rows stay, and say they were not read again; the
                // repo says why. Stored before the rows show.
                if let Some(error) = &unread {
                    tracing::warn!(
                        code = error.code().as_str(),
                        "the states of a triage repo's rows were not read: {}",
                        error.log_text()
                    );
                    cache
                        .record_issue_tab_failure(key, began, error, None)
                        .await
                        .map_err(stored)?;
                }
                // Once, after the state read: before it, the rows the read
                // did not return would show as not read for a moment.
                if let Some(rows) = showing {
                    let _ = rows.pages.send((cache.path().to_owned(), rows.tab));
                }
                if let Some(error) = unread.filter(|e| e.stops_all()) {
                    return Err(failed(cache, clock, started, error, failures, &fail).await);
                }
            }
            Err(error) => {
                tracing::warn!(
                    code = error.code().as_str(),
                    "a triage repo read failed: {}",
                    error.log_text()
                );
                let stops = error.stops_all();
                let f = fail(error, 0);
                let next = f.retry_in.map(|d| clock() + duration_ms(d));
                cache
                    .record_issue_tab_failure(key, began, &f.error, next)
                    .await
                    .map_err(stored)?;
                if stops {
                    return Err(failed(cache, clock, started, f.error, failures, &fail).await);
                }
            }
        }
    }
    let fetch = crate::issues::TabFetch {
        tab_key: TAB_KEY.into(),
        started_ms: started,
        finished_ms: clock(),
        search: crate::issues::IssueSearch {
            issues: Vec::new(),
            complete: true,
            total: 0,
            hidden: None,
            read_all: true,
        },
    };
    cache
        .record_issue_tab(fetch)
        .await
        .map_err(|e| fail(e, failures))?;
    Ok(Synced::Stored(result))
}

/// After a cut read of `repo` that started at `began`: read the state of
/// the rows the queue shows that it did not return, those not read for
/// the longest time first, at most `UNSEEN_MAX` (#645). A closed or gone
/// issue leaves; an open one says when. Each batch is stored as it comes;
/// a failed one changes nothing and stops no other, unless every request
/// would fail.
async fn read_unseen<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    config: &TriageConfig,
    repo: &TriageRepo,
    began: i64,
    clock: crate::session::Clock,
) -> Unseen {
    let mut out = Unseen::default();
    let unseen = cache
        .triage_unseen(crate::cache::QueueAsk {
            repos: vec![repo.repo.db_id],
            unknown: 0,
            config: config.clone(),
            viewer: Some(cache.login().to_owned()),
            now_ms: clock(),
        })
        .await;
    let unseen = match unseen {
        Ok(ids) => ids,
        Err(e) => {
            out.error = Some(e);
            return out;
        }
    };
    let mut answered = 0;
    for ids in unseen.chunks(STATES_BATCH) {
        let read_ms = clock();
        let stored = match provider.issue_states(repo.repo.db_id, ids).await {
            Ok(states) => {
                let count = states.len();
                cache
                    .record_triage_states(repo.repo.db_id, began, read_ms, states)
                    .await
                    .map(|left| (left, count))
            }
            Err(e) => Err(e),
        };
        match stored {
            Ok((left, count)) => {
                out.left += left;
                answered += count;
            }
            Err(e) if e.stops_all() => {
                out.error = Some(e);
                return out;
            }
            Err(e) => {
                out.error.get_or_insert(e);
            }
        }
    }
    out.whole = unseen.len() < UNSEEN_MAX && answered == unseen.len();
    out
}

/// What `read_unseen` did.
#[derive(Default)]
struct Unseen {
    /// Rows that left.
    left: usize,
    /// The first failure.
    error: Option<crate::Error>,
    /// The state of every row the queue shows was read and stored: none
    /// past the bound, an answer for each, so no failure.
    whole: bool,
}

/// A failed sync of the whole tab: a rate limit holds the account; the
/// error and the next try are stored on the tab's row.
async fn failed(
    cache: &crate::cache::Cache,
    clock: crate::session::Clock,
    started: i64,
    error: crate::Error,
    failures: u32,
    fail: &impl Fn(crate::Error, u32) -> crate::session::Failure,
) -> crate::session::Failure {
    tracing::warn!(
        code = error.code().as_str(),
        "triage sync failed: {}",
        error.log_text()
    );
    if let crate::Error::RateLimited {
        retry_after_secs, ..
    } = &error
    {
        let until = clock().saturating_add(crate::session::wait_ms(*retry_after_secs));
        if let Err(e) = cache.hold_issue_tab(TAB_KEY.into(), until).await {
            tracing::warn!("cannot store the rate-limit wait: {}", e.log_text());
        }
    }
    let failure = fail(error, failures);
    let next = failure.retry_in.map(|d| clock() + duration_ms(d));
    if let Err(e) = cache
        .record_issue_tab_failure(TAB_KEY.into(), started, &failure.error, next)
        .await
    {
        tracing::warn!("cannot store the triage failure: {}", e.log_text());
    }
    failure
}

fn duration_ms(d: std::time::Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// A saved reply for a decision's comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// Host or config text: cleaned where shown.
    pub title: String,
    pub body: String,
    /// `config`, or `github` (the viewer's saved replies).
    pub source: &'static str,
}

/// The config's replies, then the viewer's on GitHub.
pub fn replies(config: &TriageConfig, github: &[(String, String)]) -> Vec<Reply> {
    config
        .replies
        .iter()
        .map(|r| Reply {
            title: r.title.clone(),
            body: r.body.clone(),
            source: "config",
        })
        .chain(github.iter().map(|(title, body)| Reply {
            title: title.clone(),
            body: body.clone(),
            source: "github",
        }))
        .collect()
}

/// The send's prepare step (`w`, ADR 0019): every staged issue read
/// again, with its writes planned against what GitHub says now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    /// When the prepare step read GitHub.
    pub read_at_ms: i64,
    /// The account that sends.
    pub viewer: String,
    pub issues: Vec<BatchIssue>,
}

impl Batch {
    /// Writes `y` sends: those of the issues not held or refused.
    pub fn steps(&self, held: &[IssueId]) -> usize {
        self.issues
            .iter()
            .filter(|i| i.refused.is_none() && !held.contains(&i.id))
            .map(|i| i.lines.len())
            .sum()
    }
}

/// One staged issue as the prepare step read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchIssue {
    pub id: IssueId,
    /// `owner/name#n`, and the title: host text, cleaned where shown.
    pub reference: String,
    pub title: String,
    /// Each step it sends, in words, in the order sent.
    pub lines: Vec<String>,
    /// What else happens (who can read a moved issue, a locked issue).
    pub notes: Vec<String>,
    /// What an undo among the writes does not take back.
    pub leaves: Vec<String>,
    pub writes: Vec<Write>,
    /// What changed on GitHub since the user decided: held unless the
    /// user keeps it.
    pub changed: Option<String>,
    /// Why it cannot be sent as decided: nothing of it is sent.
    pub refused: Option<String>,
}

/// What one step of a sent decision did: the write core's outcome.
pub use crate::issue_writes::Outcome;

/// One issue of a batch as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentIssue {
    pub id: IssueId,
    pub reference: String,
    /// Each step in words, with its outcome.
    pub steps: Vec<(String, Outcome)>,
    /// The decision that takes back the steps sent (`u` stages it).
    pub inverse: Vec<Write>,
    /// What of them it does not take back, in words; empty without an
    /// inverse.
    pub stays: Vec<&'static str>,
    /// The issue's `updatedAt` (verbatim) after the send, as the read
    /// after it gave it; when that read failed, as the prepare step saw
    /// it, so the next one says that the issue changed. Never empty: the
    /// issue's row can be gone from the queue by then (#684).
    pub updated: String,
    /// The read after the send failed: the row is from before it.
    pub refresh_failed: Option<String>,
}

/// A batch as sent so far.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sent {
    pub issues: Vec<SentIssue>,
    /// Every issue was tried, or the batch stopped.
    pub done: bool,
    /// Why the rest was not sent (a lost answer, a permission or rate
    /// limit error).
    pub stopped: Option<String>,
    /// The host refused the token: the rest was not sent.
    pub token_refused: bool,
}

pub mod send;

#[cfg(test)]
mod tests;
