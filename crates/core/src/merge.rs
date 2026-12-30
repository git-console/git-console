//! Why a PR waits (NEX-79). GitHub gives a merge state (`mergeStateStatus`)
//! but never the rule that blocks: BLOCKED is all it says. gic keeps what
//! GitHub said verbatim (`MergeFacts`) and explains a blocked state from
//! what else it reads: draft, conflicts, the base branch's required checks
//! and approvals, waiting workflows, the review decision and unresolved
//! threads. The state itself always comes from GitHub; what nothing
//! explains is "unexplained", and UNKNOWN is never "ready".

use serde::{Deserialize, Serialize};

use crate::cache::CheckRecord;
use crate::checks::{Outcome, newest, outcome};
use gic_proto::ReviewDecision;

/// GitHub computes a merge state lazily (NEX-79): 11 of 25 PRs said
/// UNKNOWN on the first read and had a value 8 s later. A PR whose state
/// is UNKNOWN is read again after `RETRY`, at most `RETRIES` times in a
/// row: by the open PR view and by `gic pr status --sync`.
pub const RETRY: std::time::Duration = std::time::Duration::from_secs(5);
pub const RETRIES: u32 = 3;

/// What one PR detail answer said about merging, verbatim.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeFacts {
    /// `mergeStateStatus`: CLEAN, BLOCKED, BEHIND, DIRTY, UNSTABLE,
    /// HAS_HOOKS or UNKNOWN (GitHub computes it lazily).
    pub state: Option<String>,
    /// `mergeable`: MERGEABLE, CONFLICTING or UNKNOWN.
    pub mergeable: Option<String>,
    /// The PR's entry in the merge queue, if it is in one.
    pub queue: Option<QueueEntry>,
    /// The base branch's rules; `None` when GitHub gave no base branch.
    /// For a layer of a native stack above its base, the stack base's
    /// rules: GitHub applies them to every layer (NEX-131).
    pub rules: Option<BaseRules>,
    /// For such a layer: the open layers below it, as read. `None`: not
    /// a layer above the stack's base, or not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub below: Option<Vec<LowerLayer>>,
    /// Whether auto-merge is on (#758). Facts stored before #758 have no
    /// such field: not known, never off.
    #[serde(default, skip_serializing_if = "AutoMerge::not_known")]
    pub auto_merge: AutoMerge,
}

/// GitHub's `autoMergeRequest`, as one detail read saw it (#758).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum AutoMerge {
    /// Not asked: a read from before #758.
    #[default]
    NotKnown,
    Off,
    /// `enabledAt`; `None`: GitHub gave no time.
    On {
        enabled_at_ms: Option<i64>,
    },
}

impl AutoMerge {
    pub fn not_known(&self) -> bool {
        *self == Self::NotKnown
    }
}

/// An open layer below a stacked PR. A layer merges only when every layer
/// below it is approved and passes its checks (GitHub). Values verbatim;
/// `None`: GitHub did not say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LowerLayer {
    pub position: u64,
    pub number: u64,
    pub draft: bool,
    /// `reviewDecision`.
    pub review: Option<String>,
    /// The head's `statusCheckRollup.state`.
    pub ci: Option<String>,
    /// `mergeable`.
    pub mergeable: Option<String>,
}

/// Why a layer below holds a stacked PR back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerWhy {
    Draft,
    Conflicts,
    ChecksFailing,
    ChangesRequested,
    ReviewRequired,
    ChecksPending,
}

impl LayerWhy {
    pub fn code(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Conflicts => "conflicts",
            Self::ChecksFailing => "checks_failing",
            Self::ChangesRequested => "changes_requested",
            Self::ReviewRequired => "review_required",
            Self::ChecksPending => "checks_pending",
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Conflicts => "conflicts",
            Self::ChecksFailing => "checks failing",
            Self::ChangesRequested => "changes requested",
            Self::ReviewRequired => "review required",
            Self::ChecksPending => "checks running",
        }
    }

    /// The first thing that holds `l` back, in the order to act on it;
    /// `None` when nothing that was read does.
    fn of(l: &LowerLayer) -> Option<Self> {
        if l.draft {
            return Some(Self::Draft);
        }
        if l.mergeable.as_deref() == Some("CONFLICTING") {
            return Some(Self::Conflicts);
        }
        if matches!(l.ci.as_deref(), Some("FAILURE" | "ERROR")) {
            return Some(Self::ChecksFailing);
        }
        match l.review.as_deref() {
            Some("CHANGES_REQUESTED") => return Some(Self::ChangesRequested),
            Some("REVIEW_REQUIRED") => return Some(Self::ReviewRequired),
            _ => {}
        }
        matches!(l.ci.as_deref(), Some("PENDING" | "EXPECTED")).then_some(Self::ChecksPending)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueEntry {
    /// 1 is next.
    pub position: u32,
    /// `QUEUED`, `AWAITING_CHECKS`, `MERGEABLE`, `UNMERGEABLE` or `LOCKED`.
    pub state: String,
    /// GitHub's estimate, in seconds.
    pub eta_secs: Option<u64>,
}

/// What the base branch requires: its branch protection and its
/// rulesets together. Both can be read without write access.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseRules {
    /// Check and status names that must pass.
    pub required_checks: Vec<String>,
    /// Where each required check must come from (#631): one entry per
    /// rule, so a name can have more than one. A name with no entry
    /// (rules stored before #631) is `Source::Unknown`.
    #[serde(default)]
    pub checks: Vec<RequiredCheck>,
    /// Approving reviews required; `None`: no such rule.
    pub required_approvals: Option<u32>,
    /// Conversations must be resolved before merging.
    pub threads_must_resolve: bool,
    /// False when the answer listed only some of the rulesets: then a
    /// required check can be missing from `required_checks`.
    pub complete: bool,
}

/// A required check and the source a rule binds it to (#631).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RequiredCheck {
    pub name: String,
    pub source: Source,
}

/// Which checks of a required name count for a rule (#631).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The rule takes the name from any app or status.
    Any,
    /// The rule takes only this app's check run: the app's database ID,
    /// as `CheckRecord::app_id` holds it. A check whose app is known and
    /// differs never counts; one whose app is not known counts by name.
    App(u64),
    /// The rule can name an app, but gic did not read it: branch
    /// protection (GraphQL gives its app to admins only; REST would cost
    /// one more request per read) and rules stored before #631. gic
    /// matches by name, as for `Any`.
    Unknown,
}

impl BaseRules {
    /// The sources the rules give `name`; `Unknown` when they give none.
    fn sources(&self, name: &str) -> Vec<Source> {
        let v: Vec<Source> = self
            .checks
            .iter()
            .filter(|c| c.name == name)
            .map(|c| c.source)
            .collect();
        if v.is_empty() {
            vec![Source::Unknown]
        } else {
            v
        }
    }

    /// Whether check `c` must pass before the PR can merge. GitHub's
    /// `isRequired` decides when the read asked it (#634). Else the rules
    /// decide (#631): false when no rule names it, or when every rule that
    /// names it takes another app and the check's app is known. A check
    /// whose app is not known (a commit status, a private app, a check
    /// stored before gic read apps) is matched by name, as rule 85 does.
    pub fn requires(&self, c: &CheckRecord) -> bool {
        c.is_required
            .unwrap_or_else(|| self.takes(&c.name, c.app_id))
    }

    /// Whether a rule takes a check of `name` from app `app_id` (#631).
    fn takes(&self, name: &str, app_id: Option<u64>) -> bool {
        self.required_checks.iter().any(|n| n == name)
            && self
                .sources(name)
                .into_iter()
                .any(|source| source.takes(app_id))
    }
}

impl Source {
    /// Whether a rule of this source takes a check from app `app_id`
    /// (#631): a check whose app is not known matches by name.
    fn takes(self, app_id: Option<u64>) -> bool {
        match self {
            Self::Any | Self::Unknown => true,
            Self::App(a) => app_id.is_none_or(|b| a == b),
        }
    }
}

/// Can the PR merge, as GitHub says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// CLEAN, HAS_HOOKS or UNSTABLE (only checks that are not required
    /// fail).
    Ready,
    /// BLOCKED, BEHIND or DIRTY; the blockers say why.
    Blocked,
    InQueue(QueueEntry),
    /// GitHub has not computed it yet, or said something gic does not
    /// know.
    Unknown,
    /// Not asked (a detail stored before NEX-79), or not fetched yet.
    NotRead,
}

/// Why a blocked PR waits, as fixed codes (additive only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocker {
    Draft,
    Conflicts,
    BehindBase,
    /// Required checks whose newest run failed or was cancelled.
    RequiredChecksFailing(Vec<String>),
    /// Required checks that have not reported on this head (GitHub:
    /// "Expected — Waiting for status to be reported").
    RequiredChecksMissing(Vec<String>),
    /// Workflows that wait for a maintainer's approval.
    WorkflowsWaiting(u64),
    RequiredChecksPending(Vec<String>),
    ChangesRequested,
    /// With the number of approvals the rules require, when known.
    ReviewRequired(Option<u32>),
    /// Unresolved threads, where the rules require resolving them.
    ThreadsUnresolved(u64),
    /// A layer below in its native stack is not ready (NEX-131).
    LayerBelow {
        position: u64,
        number: u64,
        why: LayerWhy,
    },
    /// GitHub says blocked, and nothing gic reads says why.
    Unexplained,
}

impl Blocker {
    /// The stable code, for agents and `:next` (NEX-64).
    pub fn code(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Conflicts => "conflicts",
            Self::BehindBase => "behind_base",
            Self::RequiredChecksFailing(_) => "required_checks_failing",
            Self::RequiredChecksMissing(_) => "required_checks_missing",
            Self::WorkflowsWaiting(_) => "workflows_waiting_approval",
            Self::RequiredChecksPending(_) => "required_checks_pending",
            Self::ChangesRequested => "changes_requested",
            Self::ReviewRequired(_) => "review_required",
            Self::ThreadsUnresolved(_) => "threads_unresolved",
            Self::LayerBelow { .. } => "layer_below",
            Self::Unexplained => "unexplained",
        }
    }
}

impl Blocker {
    /// What the blocker says to a person: the TUI's Merge line and the
    /// CLI's text. Check names are host text, cleaned; at most two.
    pub fn words(&self) -> String {
        let count =
            |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let named = |one: &str, many: &str, names: &[String]| {
            let mut shown: Vec<String> = names
                .iter()
                .take(2)
                .map(|x| crate::text::clean(x))
                .collect();
            if names.len() > 2 {
                shown.push(format!("+{} more", names.len() - 2));
            }
            format!(
                "{} ({})",
                count(names.len() as u64, one, many),
                shown.join(", ")
            )
        };
        match self {
            Self::Draft => "draft".into(),
            Self::Conflicts => "conflicts with the base branch".into(),
            Self::BehindBase => "behind the base branch".into(),
            Self::RequiredChecksFailing(v) => {
                named("required check failing", "required checks failing", v)
            }
            Self::RequiredChecksMissing(v) => named(
                "required check not reported yet",
                "required checks not reported yet",
                v,
            ),
            Self::WorkflowsWaiting(n) => count(
                *n,
                "workflow waits for approval",
                "workflows wait for approval",
            ),
            Self::RequiredChecksPending(v) => {
                named("required check running", "required checks running", v)
            }
            Self::ChangesRequested => "changes requested".into(),
            Self::ReviewRequired(Some(k)) => {
                format!(
                    "review required ({})",
                    count(u64::from(*k), "approval", "approvals")
                )
            }
            Self::ReviewRequired(None) => "review required".into(),
            Self::ThreadsUnresolved(n) => count(*n, "unresolved thread", "unresolved threads"),
            Self::LayerBelow {
                position,
                number,
                why,
            } => format!("layer {position} below (#{number}): {}", why.words()),
            Self::Unexplained => "reason unknown".into(),
        }
    }
}

/// The verdict in words, with the blockers of a blocked PR: the TUI's
/// Merge line and the CLI's text say the same.
pub fn words(verdict: &Verdict, blockers: &[Blocker]) -> String {
    match verdict {
        Verdict::Ready => "ready to merge".into(),
        Verdict::Blocked => {
            let mut why: Vec<String> = Vec::new();
            let mut i = 0;
            while i < blockers.len() {
                // A run of layers below held back for one reason is one
                // phrase: a stack can have a dozen layers.
                if let Blocker::LayerBelow {
                    position: first,
                    why: reason,
                    ..
                } = &blockers[i]
                {
                    let mut last = *first;
                    let mut j = i + 1;
                    while let Some(Blocker::LayerBelow {
                        position, why: w, ..
                    }) = blockers.get(j)
                        && w == reason
                        && *position == last + 1
                    {
                        last = *position;
                        j += 1;
                    }
                    if j > i + 1 {
                        why.push(format!("layers {first}–{last} below: {}", reason.words()));
                        i = j;
                        continue;
                    }
                }
                why.push(blockers[i].words());
                i += 1;
            }
            format!("blocked: {}", why.join(", "))
        }
        Verdict::InQueue(q) => {
            let eta = q.eta_secs.map_or(String::new(), |s| {
                let min = s.div_ceil(60);
                if min < 120 {
                    format!(", about {min} min")
                } else {
                    format!(", about {} h", min.div_ceil(60))
                }
            });
            let state = crate::text::clean(&q.state.to_lowercase().replace('_', " "));
            format!("in merge queue: {}, {state}{eta}", ordinal(q.position))
        }
        Verdict::Unknown => "not known: GitHub is still computing it".into(),
        Verdict::NotRead => "not known: not read for this head yet".into(),
    }
}

/// "1st", "2nd", "3rd", "11th"…
fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// What gic knows about the PR besides the merge facts. Each part is
/// `None` when gic does not know it for the current head.
#[derive(Debug, Clone, Default)]
pub struct Context<'a> {
    pub is_draft: bool,
    /// The head's checks, all pages, and whether they carry their event.
    pub checks: Option<(&'a [CheckRecord], bool)>,
    /// Workflows that wait for approval on this head.
    pub waiting: Option<u64>,
    /// The review decision; inner `None`: no review required.
    pub review: Option<Option<ReviewDecision>>,
    /// Unresolved threads, and whether every thread was read.
    pub unresolved: Option<(u64, bool)>,
}

/// The verdict and, for a blocked PR, the blockers in the order to act on
/// them.
pub fn waits(facts: Option<&MergeFacts>, cx: &Context<'_>) -> (Verdict, Vec<Blocker>) {
    let Some(f) = facts else {
        return (Verdict::NotRead, Vec::new());
    };
    // A queued PR's state stays UNKNOWN (servo#48465): the queue wins.
    if let Some(q) = &f.queue {
        return (Verdict::InQueue(q.clone()), Vec::new());
    }
    match f.state.as_deref() {
        // GitHub no longer says DRAFT: a draft reads CLEAN or UNSTABLE when
        // no rule blocks it (NEX-180), and cannot merge. `mergeable` can be
        // of a newer read than the state (`of`): GitHub never says CLEAN
        // beside a conflict, so the state is then the old fact (#1016). It
        // does say CLEAN beside CHANGES_REQUESTED, where no rule asks for a
        // review (75 of 409 public PRs, 2026-12-30): ready stays ready.
        Some("CLEAN" | "HAS_HOOKS" | "UNSTABLE")
            if cx.is_draft || f.mergeable.as_deref() == Some("CONFLICTING") =>
        {
            (Verdict::Blocked, blockers(f, cx))
        }
        Some("CLEAN" | "HAS_HOOKS" | "UNSTABLE") => (Verdict::Ready, Vec::new()),
        Some(s @ ("BLOCKED" | "BEHIND" | "DIRTY")) => {
            let mut b = blockers(f, cx);
            if s == "BEHIND" {
                b.insert(0, Blocker::BehindBase);
            }
            if s == "DIRTY" && !b.contains(&Blocker::Conflicts) {
                b.insert(0, Blocker::Conflicts);
            }
            if b.is_empty() {
                b.push(Blocker::Unexplained);
            }
            (Verdict::Blocked, b)
        }
        _ => (Verdict::Unknown, Vec::new()),
    }
}

fn blockers(f: &MergeFacts, cx: &Context<'_>) -> Vec<Blocker> {
    let mut out = Vec::new();
    // Layers below first: a stack merges from its base up.
    let mut below: Vec<&LowerLayer> = f.below.iter().flatten().collect();
    below.sort_by_key(|l| l.position);
    out.extend(below.into_iter().filter_map(|l| {
        Some(Blocker::LayerBelow {
            position: l.position,
            number: l.number,
            why: LayerWhy::of(l)?,
        })
    }));
    if cx.is_draft {
        out.push(Blocker::Draft);
    }
    if f.mergeable.as_deref() == Some("CONFLICTING") {
        out.push(Blocker::Conflicts);
    }
    let rules = f.rules.as_ref();
    if let (Some(r), Some((checks, events))) = (rules, cx.checks) {
        let (failing, missing, pending) = required(r, checks, events);
        if !failing.is_empty() {
            out.push(Blocker::RequiredChecksFailing(failing));
        }
        if !missing.is_empty() {
            out.push(Blocker::RequiredChecksMissing(missing));
        }
        if let Some(n) = cx.waiting.filter(|n| *n > 0) {
            out.push(Blocker::WorkflowsWaiting(n));
        }
        if !pending.is_empty() {
            out.push(Blocker::RequiredChecksPending(pending));
        }
    } else if let Some(n) = cx.waiting.filter(|n| *n > 0) {
        out.push(Blocker::WorkflowsWaiting(n));
    }
    match cx.review {
        Some(Some(ReviewDecision::ChangesRequested)) => out.push(Blocker::ChangesRequested),
        Some(Some(ReviewDecision::ReviewRequired)) => {
            out.push(Blocker::ReviewRequired(
                rules.and_then(|r| r.required_approvals),
            ));
        }
        _ => {}
    }
    if rules.is_some_and(|r| r.threads_must_resolve)
        && let Some((n, _)) = cx.unresolved.filter(|(n, _)| *n > 0)
    {
        out.push(Blocker::ThreadsUnresolved(n));
    }
    out
}

/// The required checks that failed, never reported, or still run, by the
/// newest run of each check (NEX-89). A check and a status with the same
/// name must both pass (GitHub docs). Skipped and neutral pass.
///
/// Which checks count: GitHub's `isRequired` for the PR, where the read
/// asked it (#634). A check it marks `true` counts, also when no rule gic
/// read names it (a rule gic cannot read, rules listed in part); one it
/// marks `false` never counts. A check not asked counts by the rules
/// (#631): a rule that takes any source (or whose app gic did not read)
/// counts each app's newest run, and a failure of any fails it
/// (NEX-396); a rule bound to one app never counts a run of another
/// known app; a check whose app is not known (a status, a private app)
/// counts by name.
///
/// "Never reported" needs the rules: `isRequired` exists only on checks
/// that reported. A rule has reported when a check it takes by its
/// source did. For a bound or a branch-protection rule, not a check
/// GitHub marks `false`: GitHub waits for another one. A rule that takes
/// any source has reported with any check of its name (review of #636).
/// A name only GitHub marks (no rule) has reported by then.
fn required(
    r: &BaseRules,
    checks: &[CheckRecord],
    events: bool,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let Required {
        failing,
        missing,
        pending,
        ..
    } = required_checks(r, checks, events);
    (failing, missing, pending)
}

/// The required checks of a head, by the rule of `required` (#672):
/// every name that must pass, and of them those that failed, never
/// reported, or still run. Names are host text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Required {
    pub names: Vec<String>,
    pub failing: Vec<String>,
    pub missing: Vec<String>,
    pub pending: Vec<String>,
}

/// `Required` of `checks` under the rules `r`. Only a complete rule set
/// and a whole check list can say "never reported": the caller checks
/// both.
pub fn required_checks(r: &BaseRules, checks: &[CheckRecord], events: bool) -> Required {
    let (kept, _) = newest(checks, events);
    let (mut failing, mut missing, mut pending) = (Vec::new(), Vec::new(), Vec::new());
    let mut names: Vec<&str> = r.required_checks.iter().map(String::as_str).collect();
    for c in &kept {
        if c.is_required == Some(true) && !names.contains(&c.name.as_str()) {
            names.push(&c.name);
        }
    }
    for &name in &names {
        let named = || kept.iter().copied().filter(|c| c.name == name);
        let outcomes: Vec<Outcome> = named().filter(|c| r.requires(c)).map(outcome).collect();
        // Only a complete rule set and check list can say "never
        // reported".
        let absent = r.complete
            && r.required_checks.iter().any(|n| n == name)
            && r.sources(name).into_iter().any(|source| {
                !named().any(|c| {
                    (c.is_required != Some(false) || source == Source::Any)
                        && source.takes(c.app_id)
                })
            });
        if outcomes
            .iter()
            .any(|o| matches!(o, Outcome::Failed | Outcome::Cancelled))
        {
            failing.push(name.to_owned());
        } else if absent {
            missing.push(name.to_owned());
        } else if outcomes.iter().any(|o| o.not_finished()) {
            pending.push(name.to_owned());
        }
    }
    Required {
        names: names.into_iter().map(str::to_owned).collect(),
        failing,
        missing,
        pending,
    }
}

/// The verdict and blockers of a stored PR. Merge facts, checks and
/// threads count only while the detail snapshot is for the row's head: a
/// push makes them old, and then the verdict is `NotRead` until the next
/// detail fetch.
pub fn of(
    pr: &crate::cache::PrSummary,
    detail: Option<&crate::cache::PrDetailView>,
) -> (Verdict, Vec<Blocker>) {
    let row = pr.details.as_ref();
    let head = row.and_then(|r| r.head_sha.as_deref());
    let d = detail.filter(|d| d.head_sha.is_some() && d.head_sha.as_deref() == head);
    // NEX-160: one `mergeable` for the head, the newest read.
    let facts = d.and_then(|d| d.merge.as_ref()).map(|f| MergeFacts {
        mergeable: mergeable(pr, detail).map(|(m, _)| m.as_str().to_ascii_uppercase()),
        ..f.clone()
    });
    let cx = Context {
        is_draft: pr.is_draft,
        // All pages, or the checks cannot say what never reported.
        checks: d
            .filter(|d| d.checks.len() as u64 == d.checks_total)
            .map(|d| (d.checks.as_slice(), d.events_known)),
        waiting: row.and_then(|r| r.waiting),
        review: row.and_then(|r| r.review()),
        unresolved: d.map(|d| {
            let open = d.threads.iter().filter(|t| !t.is_resolved).count() as u64;
            (open, d.threads.len() as u64 == d.threads_total)
        }),
    };
    waits(facts.as_ref(), &cx)
}

/// The required checks of the row's head that have not finished (#692):
/// those that never reported, and those that run. `None`: gic cannot
/// tell. It can tell when GitHub's merge state says that no rule holds
/// the PR (then both are empty), or when the detail is for the row's
/// head and holds every check and the base's rules, read whole.
pub fn required_open(
    pr: &crate::cache::PrSummary,
    detail: Option<&crate::cache::PrDetailView>,
) -> Option<(Vec<String>, Vec<String>)> {
    let head = pr.details.as_ref().and_then(|r| r.head_sha.as_deref());
    let d = detail.filter(|d| d.head_sha.is_some() && d.head_sha.as_deref() == head)?;
    let facts = d.merge.as_ref()?;
    if matches!(
        facts.state.as_deref(),
        Some("CLEAN" | "HAS_HOOKS" | "UNSTABLE")
    ) {
        return Some((Vec::new(), Vec::new()));
    }
    let rules = facts.rules.as_ref().filter(|r| r.complete)?;
    if d.checks.len() as u64 != d.checks_total {
        return None;
    }
    let (_, missing, pending) = required(rules, &d.checks, d.events_known);
    Some((missing, pending))
}

/// Whether gic sees every blocker it can know for the row's head
/// (NEX-180): the base's rules read whole, every check, the review, and
/// the threads when the rules ask for them. A `null` review decision
/// counts only when the rules ask for no approval (NEX-151). Auto-merge
/// says "when its required checks pass" only when this holds.
pub fn sees_all(pr: &crate::cache::PrSummary, detail: Option<&crate::cache::PrDetailView>) -> bool {
    let row = pr.details.as_ref();
    let head = row.and_then(|r| r.head_sha.as_deref());
    let Some(d) = detail.filter(|d| d.head_sha.is_some() && d.head_sha.as_deref() == head) else {
        return false;
    };
    let Some(rules) = d.merge.as_ref().and_then(|f| f.rules.as_ref()) else {
        return false;
    };
    let review = match row.and_then(|r| r.review()) {
        Some(Some(_)) => true,
        Some(None) => rules.required_approvals.is_none(),
        None => false,
    };
    rules.complete
        && review
        && d.checks.len() as u64 == d.checks_total
        && (!rules.threads_must_resolve || d.threads.len() as u64 == d.threads_total)
}

/// GitHub's `mergeable` for the row's head, and the start of the fetch
/// that read it (NEX-160). The list and the detail both write it to the
/// row, and the newest fetch wins there. A stored detail for the same head
/// counts only while the row has none (a cache from before NEX-160).
/// `None`: not read for this head, or a value new to gic.
pub fn mergeable(
    pr: &crate::cache::PrSummary,
    detail: Option<&crate::cache::PrDetailView>,
) -> Option<(gic_proto::Mergeable, i64)> {
    let row = pr.details.as_ref()?;
    if let Some(m) = row.mergeable {
        return Some(m);
    }
    let d = detail.filter(|d| d.head_sha.is_some() && d.head_sha == row.head_sha)?;
    let value = d.merge.as_ref()?.mergeable.as_deref()?;
    Some((
        gic_proto::Mergeable::parse(&value.to_ascii_lowercase())?,
        d.fetched_at_ms,
    ))
}

/// Whether auto-merge is on for the row's head (#928), with the start of
/// the read that saw it: the newer of the row's (the list or the detail,
/// whichever read last) and the detail of this head (a detail stored
/// before step 106 has it only there). `None`: no read of this head
/// asked. An old answer is the caller's to judge: an on can be turned off
/// with no push (`standing::DETAIL_OLD_MS`).
pub fn auto_merge(
    pr: &crate::cache::PrSummary,
    detail: Option<&crate::cache::PrDetailView>,
) -> Option<(AutoMerge, i64)> {
    let row = pr.details.as_ref()?;
    let listed = row.auto_merge.filter(|(a, _)| !a.not_known());
    let read = detail
        .filter(|d| d.head_sha.is_some() && d.head_sha == row.head_sha)
        .and_then(|d| Some((d.merge.as_ref()?.auto_merge, d.fetched_at_ms)))
        .filter(|(a, _)| !a.not_known());
    match (listed, read) {
        (Some(l), Some(d)) if d.1 > l.1 => Some(d),
        (Some(l), _) => Some(l),
        (None, d) => d,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::CheckKind;

    fn run(id: u64, name: &str, status: &str, conclusion: Option<&str>) -> CheckRecord {
        CheckRecord {
            app_id: None,
            is_required: None,
            key: format!("run:{id}"),
            kind: CheckKind::Run,
            name: name.into(),
            workflow: Some("CI".into()),
            event: Some("pull_request".into()),
            status: Some(status.into()),
            conclusion: conclusion.map(str::to_owned),
            started_at_ms: None,
            completed_at_ms: None,
            url: None,
            attempt: None,
            description: None,
        }
    }

    fn facts(state: &str, required: &[&str]) -> MergeFacts {
        MergeFacts {
            auto_merge: Default::default(),
            state: Some(state.into()),
            mergeable: Some("MERGEABLE".into()),
            queue: None,
            rules: Some(BaseRules {
                checks: Vec::new(),
                required_checks: required.iter().map(|s| (*s).to_owned()).collect(),
                required_approvals: Some(2),
                threads_must_resolve: true,
                complete: true,
            }),
            below: None,
        }
    }

    fn codes(b: &[Blocker]) -> Vec<&'static str> {
        b.iter().map(Blocker::code).collect()
    }

    /// NEX-131: each open layer below names the first thing that holds it
    /// back, base first; a layer with nothing known against it (or an
    /// unknown value) holds nothing back.
    #[test]
    fn layers_below_say_what_holds_them_back() {
        let layer = |position, f: &dyn Fn(&mut LowerLayer)| {
            let mut l = LowerLayer {
                position,
                number: 100 + position,
                draft: false,
                review: Some("APPROVED".into()),
                ci: Some("SUCCESS".into()),
                mergeable: Some("MERGEABLE".into()),
            };
            f(&mut l);
            l
        };
        let mut f = facts("BLOCKED", &[]);
        f.below = Some(vec![
            layer(3, &|l| l.ci = Some("PENDING".into())),
            layer(1, &|l| {
                l.mergeable = Some("CONFLICTING".into());
                l.review = Some("REVIEW_REQUIRED".into());
            }),
            layer(2, &|l| l.draft = true),
            layer(4, &|l| l.review = Some("SOMETHING_NEW".into())),
            layer(5, &|_| {}),
        ]);
        let (v, b) = waits(Some(&f), &Context::default());
        assert_eq!(v, Verdict::Blocked);
        let whys: Vec<_> = b
            .iter()
            .map(|b| match b {
                Blocker::LayerBelow { position, why, .. } => (*position, why.code()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            whys,
            [(1, "conflicts"), (2, "draft"), (3, "checks_pending")]
        );
        assert_eq!(b[0].words(), "layer 1 below (#101): conflicts");
        // A run with one reason is one phrase; numbers are in the records.
        let review = |position| Blocker::LayerBelow {
            position,
            number: 100 + position,
            why: LayerWhy::ReviewRequired,
        };
        let run = [
            b[0].clone(),
            review(2),
            review(3),
            review(4),
            Blocker::Draft,
        ];
        assert_eq!(
            words(&Verdict::Blocked, &run),
            "blocked: layer 1 below (#101): conflicts, layers 2–4 below: review required, draft"
        );
        // Stored facts from before NEX-131 have no `below`.
        let old: MergeFacts = serde_json::from_str(
            r#"{"state":"BLOCKED","mergeable":null,"queue":null,"rules":null}"#,
        )
        .unwrap();
        assert_eq!(old.below, None);
    }

    #[test]
    fn a_blocked_pr_says_why_in_the_order_to_act() {
        let checks = [
            run(1, "build", "COMPLETED", Some("FAILURE")),
            run(2, "lint", "IN_PROGRESS", None),
            run(3, "docs", "COMPLETED", Some("SKIPPED")),
        ];
        let cx = Context {
            is_draft: true,
            checks: Some((&checks, true)),
            waiting: Some(3),
            review: Some(Some(ReviewDecision::ReviewRequired)),
            unresolved: Some((2, true)),
        };
        let (v, b) = waits(
            Some(&facts("BLOCKED", &["build", "lint", "docs", "dco"])),
            &cx,
        );
        assert_eq!(v, Verdict::Blocked);
        assert_eq!(
            codes(&b),
            [
                "draft",
                "required_checks_failing",
                "required_checks_missing",
                "workflows_waiting_approval",
                "required_checks_pending",
                "review_required",
                "threads_unresolved"
            ]
        );
        assert_eq!(b[1], Blocker::RequiredChecksFailing(vec!["build".into()]));
        assert_eq!(b[2], Blocker::RequiredChecksMissing(vec!["dco".into()]));
        assert_eq!(b[5], Blocker::ReviewRequired(Some(2)));
    }

    /// Only the newest run of a required check counts (NEX-89).
    #[test]
    fn a_failure_a_newer_run_replaced_does_not_block() {
        let checks = [
            run(1, "build", "COMPLETED", Some("CANCELLED")),
            run(2, "build", "COMPLETED", Some("SUCCESS")),
        ];
        let cx = Context {
            checks: Some((&checks, true)),
            ..Context::default()
        };
        let (_, b) = waits(Some(&facts("BLOCKED", &["build"])), &cx);
        assert_eq!(codes(&b), ["unexplained"]);
    }

    #[test]
    fn the_state_comes_from_github() {
        let cx = Context::default();
        let ready = |s: &str| waits(Some(&facts(s, &[])), &cx).0;
        assert_eq!(ready("CLEAN"), Verdict::Ready);
        assert_eq!(ready("UNSTABLE"), Verdict::Ready);
        assert_eq!(ready("HAS_HOOKS"), Verdict::Ready);
        assert_eq!(ready("UNKNOWN"), Verdict::Unknown);
        assert_eq!(ready("SOMETHING_NEW"), Verdict::Unknown);
        assert_eq!(waits(None, &cx), (Verdict::NotRead, vec![]));
        // BLOCKED with nothing gic can see: unexplained, never ready.
        assert_eq!(
            waits(Some(&facts("BLOCKED", &[])), &cx),
            (Verdict::Blocked, vec![Blocker::Unexplained])
        );
        let (_, b) = waits(Some(&facts("BEHIND", &[])), &cx);
        assert_eq!(codes(&b), ["behind_base"]);
        let mut dirty = facts("DIRTY", &[]);
        dirty.mergeable = Some("CONFLICTING".into());
        assert_eq!(codes(&waits(Some(&dirty), &cx).1), ["conflicts"]);
        // NEX-180: GitHub says CLEAN or UNSTABLE for a draft no rule
        // blocks; a draft never merges.
        let draft = Context {
            is_draft: true,
            ..Context::default()
        };
        for s in ["CLEAN", "UNSTABLE", "HAS_HOOKS"] {
            assert_eq!(
                waits(Some(&facts(s, &[])), &draft),
                (Verdict::Blocked, vec![Blocker::Draft]),
                "{s}"
            );
        }
    }

    /// #1016: a list read after the detail says that the PR conflicts now.
    /// The stored CLEAN is older: never "ready to merge". Changes requested
    /// change nothing: GitHub says both in one answer.
    #[test]
    fn a_newer_conflict_ends_ready() {
        for s in ["CLEAN", "UNSTABLE", "HAS_HOOKS"] {
            let mut f = facts(s, &[]);
            f.mergeable = Some("CONFLICTING".into());
            assert_eq!(
                waits(Some(&f), &Context::default()),
                (Verdict::Blocked, vec![Blocker::Conflicts]),
                "{s}"
            );
            let asked = Context {
                review: Some(Some(ReviewDecision::ChangesRequested)),
                ..Context::default()
            };
            assert_eq!(waits(Some(&facts(s, &[])), &asked).0, Verdict::Ready);
        }
    }

    /// A queued PR's state stays UNKNOWN: the queue says where it is.
    #[test]
    fn a_queued_pr_is_in_the_queue_not_unknown() {
        let mut f = facts("UNKNOWN", &[]);
        f.queue = Some(QueueEntry {
            position: 1,
            state: "AWAITING_CHECKS".into(),
            eta_secs: Some(2536),
        });
        assert!(matches!(
            waits(Some(&f), &Context::default()).0,
            Verdict::InQueue(QueueEntry { position: 1, .. })
        ));
    }

    /// A check run of app `app` with no workflow, or with `app: None`, a
    /// check whose app is not known (a private app).
    fn by_app(id: u64, name: &str, app: Option<u64>, conclusion: &str) -> CheckRecord {
        CheckRecord {
            app_id: app,
            workflow: None,
            event: None,
            ..run(id, name, "COMPLETED", Some(conclusion))
        }
    }

    fn status(id: u64, name: &str, state: &str) -> CheckRecord {
        CheckRecord {
            kind: CheckKind::Status,
            key: format!("status:{id}"),
            workflow: None,
            event: None,
            status: None,
            ..run(id, name, "COMPLETED", Some(state))
        }
    }

    fn bound(required: &[(&str, Source)]) -> MergeFacts {
        let mut f = facts("BLOCKED", &[]);
        let r = f.rules.as_mut().unwrap();
        for (name, source) in required {
            if !r.required_checks.iter().any(|n| n == name) {
                r.required_checks.push((*name).to_owned());
            }
            r.checks.push(RequiredCheck {
                name: (*name).to_owned(),
                source: *source,
            });
        }
        f
    }

    fn check_blockers(f: &MergeFacts, checks: &[CheckRecord]) -> Vec<Blocker> {
        let cx = Context {
            checks: Some((checks, true)),
            ..Context::default()
        };
        waits(Some(f), &cx).1
    }

    /// #631: two apps report `build`, and the rule takes app 1's. Only
    /// app 1's run decides: app 2's failure does not fail the rule, app
    /// 2's pass does not pass it, and with no run of app 1 the check is
    /// not reported.
    #[test]
    fn a_rule_bound_to_one_app_counts_only_its_runs() {
        let rule = bound(&[("build", Source::App(1))]);
        let failing = Blocker::RequiredChecksFailing(vec!["build".into()]);
        let missing = Blocker::RequiredChecksMissing(vec!["build".into()]);
        let passes = [
            by_app(1, "build", Some(1), "SUCCESS"),
            by_app(2, "build", Some(2), "FAILURE"),
        ];
        assert_eq!(check_blockers(&rule, &passes), [Blocker::Unexplained]);
        let fails = [
            by_app(1, "build", Some(1), "FAILURE"),
            by_app(2, "build", Some(2), "SUCCESS"),
        ];
        assert_eq!(check_blockers(&rule, &fails), [failing]);
        let other = [by_app(2, "build", Some(2), "SUCCESS")];
        assert_eq!(check_blockers(&rule, &other), [missing]);
        // Per check, as `gic ci` marks them.
        let r = rule.rules.as_ref().unwrap();
        assert!(r.takes("build", Some(1)));
        assert!(!r.takes("build", Some(2)));
        assert!(!r.takes("lint", Some(1)));
    }

    /// #631: a rule that takes any source counts each app's newest run,
    /// as NEX-396 does: a failure of either fails it. Rules stored before
    /// #631, and branch protection, name no source: the same.
    #[test]
    fn a_rule_with_any_source_counts_every_app() {
        let checks = [
            by_app(1, "build", Some(1), "SUCCESS"),
            by_app(2, "build", Some(2), "FAILURE"),
        ];
        let failing = Blocker::RequiredChecksFailing(vec!["build".into()]);
        for rule in [
            bound(&[("build", Source::Any)]),
            bound(&[("build", Source::Unknown)]),
            facts("BLOCKED", &["build"]),
        ] {
            assert_eq!(
                check_blockers(&rule, &checks),
                std::slice::from_ref(&failing)
            );
            let r = rule.rules.as_ref().unwrap();
            assert!(r.takes("build", Some(2)));
            assert!(r.takes("build", None));
        }
        // Rules stored before #631 have no `checks`: each name is Unknown.
        let old: BaseRules = serde_json::from_str(
            r#"{"required_checks":["build"],"required_approvals":null,"threads_must_resolve":false,"complete":true}"#,
        )
        .unwrap();
        assert_eq!(old.sources("build"), [Source::Unknown]);
        // Branch protection takes any source, a ruleset app 1: both
        // rules hold, so app 2's failure still fails the check.
        let both = bound(&[("build", Source::Unknown), ("build", Source::App(1))]);
        assert_eq!(check_blockers(&both, &checks), [failing]);
    }

    /// #631: a rule takes app 1's `build`, and a `build` has no app gic
    /// knows: a commit status (GraphQL gives none; grafana's
    /// `policy-bot`, home-assistant's `ha-bot`), or a private app's run.
    /// It counts by name, as before #631: a pending status still reads
    /// "running", a failed one "failing". Only a known other app's run
    /// is left out.
    #[test]
    fn a_check_of_an_unknown_app_counts_by_name_for_a_bound_rule() {
        let rule = bound(&[("build", Source::App(1))]);
        let named = |b: fn(Vec<String>) -> Blocker| b(vec!["build".into()]);
        let running = named(Blocker::RequiredChecksPending);
        let failing = named(Blocker::RequiredChecksFailing);
        assert_eq!(
            check_blockers(&rule, &[status(1, "build", "PENDING")]),
            [running]
        );
        assert_eq!(
            check_blockers(&rule, &[status(1, "build", "FAILURE")]),
            std::slice::from_ref(&failing)
        );
        assert_eq!(
            check_blockers(&rule, &[status(1, "build", "SUCCESS")]),
            [Blocker::Unexplained]
        );
        let private = [by_app(1, "build", None, "FAILURE")];
        assert_eq!(check_blockers(&rule, &private), [failing]);
        // Another known app's failure next to a passing status: only the
        // status counts.
        let mixed = [
            status(1, "build", "SUCCESS"),
            by_app(2, "build", Some(2), "FAILURE"),
        ];
        assert_eq!(check_blockers(&rule, &mixed), [Blocker::Unexplained]);
        assert!(rule.rules.as_ref().unwrap().takes("build", None));
    }

    /// `c` with GitHub's `isRequired` for the PR (#634).
    fn marked(c: CheckRecord, required: bool) -> CheckRecord {
        CheckRecord {
            is_required: Some(required),
            ..c
        }
    }

    /// #634: branch protection names `build` but not its app (gic reads
    /// no app there, `Source::Unknown`). GitHub's `isRequired` says
    /// which check the rule takes. App 2's run that GitHub marks `false`
    /// never counts, failed or passed; a status it marks `true` decides.
    /// With only the unmarked run, the check is not reported yet.
    #[test]
    fn github_s_word_decides_a_check_under_branch_protection() {
        let rule = bound(&[("build", Source::Unknown)]);
        let named = |b: fn(Vec<String>) -> Blocker| b(vec!["build".into()]);
        let other = marked(by_app(2, "build", Some(2), "FAILURE"), false);
        let passes = [marked(status(1, "build", "SUCCESS"), true), other.clone()];
        assert_eq!(check_blockers(&rule, &passes), [Blocker::Unexplained]);
        let runs = [marked(status(1, "build", "PENDING"), true), other.clone()];
        assert_eq!(
            check_blockers(&rule, &runs),
            [named(Blocker::RequiredChecksPending)]
        );
        let fails = [marked(status(1, "build", "FAILURE"), true), other];
        assert_eq!(
            check_blockers(&rule, &fails),
            [named(Blocker::RequiredChecksFailing)]
        );
        let alone = [marked(by_app(2, "build", Some(2), "SUCCESS"), false)];
        assert_eq!(
            check_blockers(&rule, &alone),
            [named(Blocker::RequiredChecksMissing)]
        );
        // Per check, as `gic ci` marks them.
        let r = rule.rules.as_ref().unwrap();
        assert!(r.requires(&marked(status(1, "build", "SUCCESS"), true)));
        assert!(!r.requires(&marked(by_app(2, "build", Some(2), "SUCCESS"), false)));
    }

    /// #634: a rule bound to app 1, and another source posts a status of
    /// the same name. gic knows no app for a status, so the rules alone
    /// count it (#631); GitHub marks it `false`, and it does not count.
    #[test]
    fn a_check_github_marks_not_required_never_counts() {
        let rule = bound(&[("build", Source::App(1))]);
        let checks = [
            marked(by_app(1, "build", Some(1), "SUCCESS"), true),
            marked(status(2, "build", "FAILURE"), false),
        ];
        assert_eq!(check_blockers(&rule, &checks), [Blocker::Unexplained]);
        let r = rule.rules.as_ref().unwrap();
        assert!(!r.requires(&checks[1]));
    }

    /// #634: GitHub marks a check required that no rule gic read names
    /// (a rule gic cannot read, or rules listed in part). It counts: its
    /// failure fails the PR, and it runs while pending. It reported, so
    /// it is never "not reported yet".
    #[test]
    fn a_check_github_marks_required_counts_with_no_rule() {
        let named = |b: fn(Vec<String>) -> Blocker| b(vec!["policy-bot".into()]);
        for complete in [true, false] {
            let mut rule = bound(&[("lint", Source::Any)]);
            rule.rules.as_mut().unwrap().complete = complete;
            let lint = marked(by_app(1, "lint", Some(1), "SUCCESS"), true);
            let fails = [
                lint.clone(),
                marked(status(2, "policy-bot", "FAILURE"), true),
            ];
            assert_eq!(
                check_blockers(&rule, &fails),
                [named(Blocker::RequiredChecksFailing)]
            );
            let runs = [
                lint.clone(),
                marked(status(2, "policy-bot", "PENDING"), true),
            ];
            assert_eq!(
                check_blockers(&rule, &runs),
                [named(Blocker::RequiredChecksPending)]
            );
            // An unmarked check of a name no rule names stays free.
            let free = [lint, status(2, "policy-bot", "FAILURE")];
            assert_eq!(check_blockers(&rule, &free), [Blocker::Unexplained]);
            let r = rule.rules.as_ref().unwrap();
            assert!(r.requires(&marked(status(2, "policy-bot", "FAILURE"), true)));
        }
    }

    /// Review of #636: a rule that takes any source, and a check of its
    /// name that GitHub marks not required. The check reported, and
    /// GitHub does not apply the rule here: it is not "missing". It does
    /// not count either. Bound and branch-protection rules keep their
    /// meaning: GitHub waits for another check there.
    #[test]
    fn a_rule_with_any_source_is_reported_by_a_check_marked_false() {
        let alone = [marked(by_app(2, "build", Some(2), "FAILURE"), false)];
        let any = bound(&[("build", Source::Any)]);
        assert_eq!(check_blockers(&any, &alone), [Blocker::Unexplained]);
        let missing = Blocker::RequiredChecksMissing(vec!["build".into()]);
        for rule in [
            bound(&[("build", Source::App(1))]),
            bound(&[("build", Source::Unknown)]),
        ] {
            assert_eq!(
                check_blockers(&rule, &alone),
                std::slice::from_ref(&missing)
            );
        }
    }

    /// #634: a check stored before gic asked GitHub (`is_required:
    /// None`) falls back to the rules, as #631 matches them, also next
    /// to checks GitHub marked.
    #[test]
    fn a_check_not_asked_falls_back_to_the_rules() {
        let rule = bound(&[("build", Source::App(1)), ("lint", Source::Unknown)]);
        let checks = [
            marked(by_app(1, "build", Some(1), "SUCCESS"), true),
            // Not asked: another known app's run does not count …
            by_app(2, "build", Some(2), "FAILURE"),
            // … a status counts by name.
            status(3, "lint", "FAILURE"),
        ];
        assert_eq!(
            check_blockers(&rule, &checks),
            [Blocker::RequiredChecksFailing(vec!["lint".into()])]
        );
        let r = rule.rules.as_ref().unwrap();
        assert!(!r.requires(&checks[1]));
        assert!(r.requires(&checks[2]));
    }

    /// What gic does not know for this head claims nothing.
    #[test]
    fn unknown_parts_claim_nothing() {
        let mut partial = facts("BLOCKED", &["build"]);
        partial.rules.as_mut().unwrap().complete = false;
        let none: [CheckRecord; 0] = [];
        let cx = Context {
            checks: Some((&none, true)),
            unresolved: Some((0, false)),
            ..Context::default()
        };
        // Rules listed in part: a check not seen is not "missing".
        assert_eq!(codes(&waits(Some(&partial), &cx).1), ["unexplained"]);
        // No checks for this head: no check blocker at all.
        let cx = Context::default();
        assert_eq!(
            codes(&waits(Some(&facts("BLOCKED", &["build"])), &cx).1),
            ["unexplained"]
        );
        // Threads block only when the rules say so.
        let mut loose = facts("BLOCKED", &[]);
        loose.rules.as_mut().unwrap().threads_must_resolve = false;
        let cx = Context {
            unresolved: Some((4, true)),
            ..Context::default()
        };
        assert_eq!(codes(&waits(Some(&loose), &cx).1), ["unexplained"]);
    }
}
