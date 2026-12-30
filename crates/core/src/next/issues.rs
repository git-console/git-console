//! `:next`'s YOUR ISSUES lane (NEX-426, `docs/specs/issues.md`, "The
//! `:next` issue lane"): issues assigned to me whose fix needs me, and
//! issues where someone asked me since my last reply. From stored facts
//! only: a fact ngt did not read is not known, never "no".

use std::collections::{BTreeSet, HashMap, HashSet};

use ngt_proto::{IssueId, PrState, ReviewDecision};

pub use super::asks::{AskState, Asked};
use super::asks::{Word, ask_state};
use super::{NextRow, Reason};
use crate::cache::{StoredIssue, StoredIssueDetail, SyncStatus};
use crate::ci::{CiNow, Why};
use crate::issues::{FixPr, Tab};

/// Most mentioned issues a `:next` sync reads the detail of, 1 point
/// each (and older comment pages): those with no detail, or one older
/// than the issue's last update, newest update first.
pub const ISSUE_DETAILS: usize = 10;

/// The built-in issue searches, the default tabs' queries: they share
/// the tabs' rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssueSource {
    /// Open issues assigned to me.
    Assigned,
    /// Open issues that mention me.
    Mentioned,
}

impl IssueSource {
    pub const ALL: [IssueSource; 2] = [IssueSource::Assigned, IssueSource::Mentioned];

    /// The search, as the default tab with the same query.
    pub fn tab(self) -> Tab {
        let tabs = Tab::defaults();
        let title = match self {
            IssueSource::Assigned => "Assigned",
            IssueSource::Mentioned => "Mentioned",
        };
        tabs.into_iter()
            .find(|t| t.title == title)
            .expect("a default tab")
    }
}

/// Why an issue's fix needs me, by the closing PR's own state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FixNeed {
    /// My PR's CI failed.
    CiFailed,
    /// A reviewer asked for changes on my PR.
    ChangesRequested,
    /// The PR asks my review, and my review did not answer it.
    ReviewAsked,
}

impl FixNeed {
    /// The stable code, for records and the snooze.
    pub fn code(self) -> &'static str {
        match self {
            FixNeed::CiFailed => "fix_ci_failed",
            FixNeed::ChangesRequested => "fix_changes_requested",
            FixNeed::ReviewAsked => "fix_review_asked",
        }
    }
}

/// One closing PR that needs me.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixReason {
    pub need: FixNeed,
    pub repo_db_id: u64,
    /// `owner/name` at the read, host text.
    pub repo: String,
    pub number: u64,
    /// Since when that PR's own row waits on me (NEX-441). `None`: not
    /// known, or it has no row.
    pub since_ms: Option<i64>,
}

/// One row of YOUR ISSUES.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueRow {
    pub issue: StoredIssue,
    /// The closing PRs that need me, in `FixNeed` order.
    pub fixes: Vec<FixReason>,
    /// Someone asked me since my last reply.
    pub asked: Option<Asked>,
    /// Where the issue stands: its fix's standing (#962, as Following
    /// reads an issue's), from the stored facts, as of the queue's read.
    /// `None`: not known, no PR closes it, or not asked
    /// (`IssueInputs::standings`). Never a guess.
    pub standing: Option<crate::standing::Standing>,
    /// The PRs' own rows say the same work (NEX-458): the row of each
    /// closing PR that needs me gives the same reason, and it is known
    /// that nothing else on the issue waits on me. The TUI and human output
    /// show the PRs' rows in its place; JSON keeps this one.
    pub covered: bool,
}

impl IssueRow {
    /// Since when the row waits on me: the first word that asked me, or
    /// when a closing PR's own row began to, the oldest (NEX-441). `None`:
    /// one of them is not known.
    pub fn waits_since_ms(&self) -> Option<i64> {
        let asked = self.asked.as_ref().map(|a| Some(a.first_ms));
        (self.fixes.iter().map(|f| f.since_ms))
            .chain(asked)
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .min()
    }

    /// Its wait in words, as the TUI's WAIT: `waits since 2d ago`, or
    /// `wait not known` (NEX-441). The preview and the CLI say it.
    pub fn wait_words(&self, now_ms: i64) -> String {
        match self.waits_since_ms() {
            Some(at) => format!("waits since {}", crate::time::ago(now_ms, at)),
            None => "wait not known".to_owned(),
        }
    }

    /// The reasons' codes, fixes first, then `asked`.
    pub fn codes(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = self.fixes.iter().map(|f| f.need.code()).collect();
        out.dedup();
        if self.asked.is_some() {
            out.push("asked");
        }
        out
    }

    /// The row's state as snooze sees it (`docs/specs/issues.md`): the
    /// fix rules that hold, each with its PR, and the time of the newest
    /// word that asks me. `asked=` only when a word asks me.
    pub fn fingerprint(&self) -> String {
        let fixes: BTreeSet<String> = self.fixes.iter().map(fix_key).collect();
        let mut out = format!("{FIX}{}", fixes.into_iter().collect::<Vec<_>>().join(","));
        if let Some(a) = &self.asked {
            out.push_str(&format!("|{ASKED}{}", a.newest_ms));
        }
        out
    }
}

/// A snooze fingerprint's fix part; no part holds `|` or `,`.
const FIX: &str = "fix=";
/// A snooze fingerprint's asked part.
const ASKED: &str = "asked=";

fn fix_key(f: &FixReason) -> String {
    format!("{}:{}:{}", f.need.code(), f.repo_db_id, f.number)
}

/// What ngt could not tell about my issues, counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueUnknown {
    /// Assigned issues whose fix could need me: closing PRs not read,
    /// more linked than read, or my PR's CI or review not known.
    pub fix: usize,
    /// Mentioned issues whose comments do not tell whether someone asked
    /// me since my last reply.
    pub asks: usize,
    /// The issues in either count, each once.
    pub issues: usize,
    /// Their IDs (`issue:…`): live issues the lane cannot judge. `split`
    /// keeps their snoozes, since a rule may still hold for them.
    pub ids: BTreeSet<String>,
}

/// What the cache holds for the lane: each search's issues and sync, and
/// the stored details of the mentioned issues.
#[derive(Debug, Clone, Default)]
pub struct IssueInputs {
    pub assigned: Vec<StoredIssue>,
    pub mentioned: Vec<StoredIssue>,
    pub syncs: Vec<(IssueSource, Option<SyncStatus>)>,
    pub details: HashMap<IssueId, StoredIssueDetail>,
    /// By issue ID, the standing of each issue whose fix has one (#962),
    /// when the read asked for them (`Cache::next_inputs_with_standings`).
    /// Empty when not asked.
    pub standings: HashMap<IssueId, crate::standing::Standing>,
}

impl IssueInputs {
    /// The mentioned issues whose detail a sync reads (`ISSUE_DETAILS` at
    /// most): open and in place, with no detail, or one that is not the
    /// newest. Newest update first, as the search.
    pub fn details_to_read(&self) -> Vec<&StoredIssue> {
        self.mentioned
            .iter()
            .filter(|i| live(i))
            .filter(|i| self.details.get(&i.id).is_none_or(|d| !current(d, i)))
            .take(ISSUE_DETAILS)
            .collect()
    }
}

/// Open and in place: a moved issue is in no lane.
pub(crate) fn live(i: &StoredIssue) -> bool {
    i.standing() == crate::issues::Standing::Open && i.moved_to.is_none()
}

/// The detail holds the newest comments: it was read at or after the
/// issue's stored update (both host times; a new comment moves it).
fn current(d: &StoredIssueDetail, i: &StoredIssue) -> bool {
    d.issue_updated_ms
        .is_some_and(|u| u >= i.record.updated_at_ms)
}

/// The rule "someone asked me since my last reply" (`docs/specs/
/// issues.md`, `asks::ask_state`) over the issue's description and its
/// stored comments.
pub fn asked(issue: &StoredIssue, detail: Option<&StoredIssueDetail>, me: &str) -> AskState {
    let Some(d) = detail.filter(|d| current(d, issue)) else {
        return AskState::NotKnown;
    };
    let r = &issue.record;
    // The words in order: the description (the reporter's, at the
    // opening; only when the read reaches it), then the comments read.
    let mut words: Vec<Word<'_>> = Vec::new();
    let body = r.body.as_deref();
    if !d.older {
        // The description is not read when the tab read gave none: its
        // words are not known then.
        let Some(body) = body else {
            return AskState::NotKnown;
        };
        words.push(Word {
            login: r.author_login.as_deref(),
            kind: r.author_kind,
            at_ms: r.created_at_ms,
            text: body,
            hidden: false,
        });
    }
    words.extend(d.comments.iter().map(|c| Word {
        login: c.author_login.as_deref(),
        kind: c.author_kind,
        at_ms: c.created_at_ms,
        text: &c.body,
        hidden: c.is_minimized,
    }));
    ask_state(&words, me, !d.older)
}

/// The PR rows of the queue by PR, for the fix rules: a PR in my PRs'
/// search, or one that asks my review, speaks through its own row.
fn by_pr(rows: &[NextRow]) -> HashMap<(u64, u64), &NextRow> {
    rows.iter()
        .map(|r| ((r.pr.id.repo_db_id, r.pr.id.number), r))
        .collect()
}

/// The needs that a PR's own row says.
fn row_needs(row: &NextRow) -> impl Iterator<Item = FixNeed> {
    row.reasons.iter().filter_map(|r| match r {
        Reason::CiFailedOnMine => Some(FixNeed::CiFailed),
        Reason::ChangesRequestedOnMine => Some(FixNeed::ChangesRequested),
        Reason::ReviewRequested => Some(FixNeed::ReviewAsked),
        _ => None,
    })
}

/// What one closing PR says about me: the needs, and whether one could
/// not be told.
fn fix_needs(
    pr: &FixPr,
    row: Option<&NextRow>,
    mine_ids: &BTreeSet<(u64, u64)>,
    me: &str,
) -> (Vec<FixNeed>, bool) {
    if pr.state != PrState::Open {
        return (Vec::new(), false);
    }
    let key = (pr.repo.db_id, pr.number);
    let mut needs = Vec::new();
    let mut unknown = false;
    if let Some(row) = row {
        needs.extend(row_needs(row));
    }
    let mine = pr
        .author_login
        .as_deref()
        .is_some_and(|l| l.eq_ignore_ascii_case(me));
    // My PR not in my PRs' search: the closing PR's state at the tab read,
    // or its own row's CI when that is newer (#714).
    if mine && !mine_ids.contains(&key) {
        if pr.ci_failing() {
            needs.push(FixNeed::CiFailed);
        } else if pr.ci_now(0) == CiNow::Unknown(Why::NotRead) {
            unknown = true;
        }
        match (pr.review_known, pr.review_decision) {
            (true, Some(ReviewDecision::ChangesRequested)) => needs.push(FixNeed::ChangesRequested),
            (true, _) => {}
            (false, _) => unknown = true,
        }
    }
    needs.sort();
    needs.dedup();
    (needs, unknown)
}

/// The lane from the PR rows (`derive`'s, before the snoozes), my PRs'
/// IDs, and the issue inputs. `me`: the account's login; without it no
/// rule can be told.
pub fn derive(
    inputs: &IssueInputs,
    rows: &[NextRow],
    mine_ids: &BTreeSet<(u64, u64)>,
    me: Option<&str>,
) -> (Vec<IssueRow>, IssueUnknown) {
    let mut unknown = IssueUnknown::default();
    let Some(me) = me else {
        return (Vec::new(), unknown);
    };
    let prs = by_pr(rows);
    let mut out: Vec<IssueRow> = Vec::new();
    let mut at: HashMap<IssueId, usize> = HashMap::new();
    let mut not_known: BTreeSet<String> = BTreeSet::new();
    let mut row_of = |issue: &StoredIssue, out: &mut Vec<IssueRow>| -> usize {
        *at.entry(issue.id.clone()).or_insert_with(|| {
            out.push(IssueRow {
                issue: issue.clone(),
                fixes: Vec::new(),
                asked: None,
                standing: inputs.standings.get(&issue.id).cloned(),
                covered: false,
            });
            out.len() - 1
        })
    };
    for issue in inputs.assigned.iter().filter(|i| live(i)) {
        let Some(f) = issue.record.fixes.as_ref() else {
            unknown.fix += 1;
            not_known.insert(issue.id.to_string());
            continue;
        };
        let mut found = Vec::new();
        let mut unsure = false;
        for pr in &f.prs {
            let row = prs.get(&(pr.repo.db_id, pr.number)).copied();
            let (needs, u) = fix_needs(pr, row, mine_ids, me);
            let since_ms = row.and_then(NextRow::waits_since_ms);
            unsure |= u;
            found.extend(needs.into_iter().map(|need| FixReason {
                need,
                repo_db_id: pr.repo.db_id,
                repo: pr.repo.full_name.clone(),
                number: pr.number,
                since_ms,
            }));
        }
        // A PR not read could be mine and need me.
        unsure |= f.more() && found.is_empty();
        if unsure {
            unknown.fix += 1;
            not_known.insert(issue.id.to_string());
        }
        if !found.is_empty() {
            found.sort_by_key(|f| (f.need, f.repo_db_id, f.number));
            let i = row_of(issue, &mut out);
            out[i].fixes = found;
        }
    }
    for issue in inputs.mentioned.iter().filter(|i| live(i)) {
        match asked(issue, inputs.details.get(&issue.id), me) {
            AskState::Asked(a) => {
                let i = row_of(issue, &mut out);
                out[i].asked = Some(a);
            }
            AskState::No => {}
            AskState::NotKnown => {
                unknown.asks += 1;
                not_known.insert(issue.id.to_string());
            }
        }
    }
    unknown.issues = not_known.len();
    unknown.ids = not_known;
    // The last Mentioned search that read every match: an issue it did not
    // give has no word that names me, up to then.
    let mentions_ms = (inputs.syncs.iter())
        .find(|(s, _)| *s == IssueSource::Mentioned)
        .and_then(|(_, sync)| sync.as_ref())
        .filter(|sync| sync.complete_for_token())
        .and_then(|sync| sync.last_synced_at_ms);
    let mentioned: HashSet<&IssueId> = inputs.mentioned.iter().map(|i| &i.id).collect();
    for row in &mut out {
        let words_known = mentioned.contains(&row.issue.id)
            || mentions_ms.is_some_and(|at| at >= row.issue.record.updated_at_ms);
        let says = |f: &FixReason| {
            (prs.get(&(f.repo_db_id, f.number)))
                .is_some_and(|pr| row_needs(pr).any(|n| n == f.need))
        };
        row.covered = words_known
            && row.asked.is_none()
            && !unknown.ids.contains(&row.issue.id.to_string())
            && row.fixes.iter().all(says);
    }
    order(&mut out);
    (out, unknown)
}

/// The lane's order (`docs/specs/issues.md`): as WAIT reads, the oldest
/// first; then the rows with a time not known, by the issue's last update, the oldest
/// first; ties by the issue's ID.
fn order(rows: &mut [IssueRow]) {
    rows.sort_by_cached_key(|r| {
        let wait = r.waits_since_ms();
        (
            wait.is_none(),
            wait.unwrap_or(r.issue.record.updated_at_ms),
            r.issue.id.to_string(),
        )
    });
}

/// Whether a snooze still holds an issue row: every fix rule now held was
/// held when snoozed, and no newer word asks me. A row with no asking
/// word now (none, or not known) compares the fix rules alone.
pub fn holds(snoozes: &super::snooze::Snoozes, row: &IssueRow) -> bool {
    let Some(at) = snoozes.get(&row.issue.id.to_string()) else {
        return false;
    };
    let mut then_fix: Option<BTreeSet<&str>> = None;
    let mut then_asked: Option<i64> = None;
    for part in at.split('|') {
        if let Some(f) = part.strip_prefix(FIX) {
            then_fix = Some(f.split(',').filter(|s| !s.is_empty()).collect());
        } else if let Some(a) = part.strip_prefix(ASKED) {
            then_asked = a.parse().ok();
        }
    }
    let Some(then_fix) = then_fix else {
        // Not a fingerprint of this kind: it holds nothing.
        return false;
    };
    let fixes_held = row
        .fixes
        .iter()
        .all(|f| then_fix.contains(fix_key(f).as_str()));
    let asks_held = match (&row.asked, then_asked) {
        (None, _) => true,
        (Some(now), Some(then)) => now.newest_ms <= then,
        (Some(_), None) => false,
    };
    fixes_held && asks_held
}

#[cfg(test)]
mod tests;
