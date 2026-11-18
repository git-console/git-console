//! `:next`'s YOUR ISSUES lane (NEX-426, `docs/specs/issues.md`, "The
//! `:next` issue lane"): issues assigned to me whose fix needs me, and
//! issues where someone asked me since my last reply. From stored facts
//! only: a fact ngt did not read is not known, never "no".

use std::collections::{BTreeSet, HashMap};

use ngt_proto::{AuthorKind, CiState, IssueId, IssueState, PrState, ReviewDecision};

use super::{NextRow, Reason};
use crate::cache::{StoredIssue, StoredIssueDetail, SyncStatus};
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
}

/// Words that asked me after my last word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// When the first of them was written: how long it waits on me.
    pub first_ms: i64,
    /// When the newest was written: a newer one wakes a snooze.
    pub newest_ms: i64,
    /// Who asked, oldest first: login and kind (host text). A login
    /// shows once; `None` (GitHub gave no account) is never merged with
    /// another, nor with a real `ghost`.
    pub by: Vec<(Option<String>, AuthorKind)>,
}

/// One row of YOUR ISSUES.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueRow {
    pub issue: StoredIssue,
    /// The closing PRs that need me, in `FixNeed` order.
    pub fixes: Vec<FixReason>,
    /// Someone asked me since my last reply.
    pub asked: Option<Asked>,
}

impl IssueRow {
    /// How long the row waits on me: from the first word that asked me.
    pub fn waits_since_ms(&self) -> Option<i64> {
        self.asked.as_ref().map(|a| a.first_ms)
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
fn live(i: &StoredIssue) -> bool {
    i.record.state == IssueState::Open && i.moved_to.is_none()
}

/// The detail holds the newest comments: it was read at or after the
/// issue's stored update (both host times; a new comment moves it).
fn current(d: &StoredIssueDetail, i: &StoredIssue) -> bool {
    d.issue_updated_ms
        .is_some_and(|u| u >= i.record.updated_at_ms)
}

/// Whether someone asked me, from one issue's stored words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskState {
    Asked(Asked),
    No,
    NotKnown,
}

/// The rule "someone asked me since my last reply" (`docs/specs/
/// issues.md`) over the issue's description and its stored comments.
pub fn asked(issue: &StoredIssue, detail: Option<&StoredIssueDetail>, me: &str) -> AskState {
    let Some(d) = detail.filter(|d| current(d, issue)) else {
        return AskState::NotKnown;
    };
    let r = &issue.record;
    let mine = |login: Option<&str>| login.is_some_and(|l| l.eq_ignore_ascii_case(me));
    // The words in order: the description (the reporter's, at the
    // opening; only when the read reaches it), then the comments read.
    struct Word<'a> {
        login: Option<&'a str>,
        kind: AuthorKind,
        at_ms: i64,
        text: &'a str,
        hidden: bool,
    }
    let mut words: Vec<Word<'_>> = Vec::new();
    let body = r.body.as_deref();
    if !d.older {
        words.push(Word {
            login: r.author_login.as_deref(),
            kind: r.author_kind,
            at_ms: r.created_at_ms,
            text: body.unwrap_or_default(),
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
    // The description is not read when the tab read gave none: its words
    // are not known then.
    if !d.older && body.is_none() {
        return AskState::NotKnown;
    }
    let last_mine = words.iter().rposition(|w| mine(w.login));
    let after = last_mine.map_or(0, |i| i + 1);
    let asks: Vec<&Word<'_>> = words[after..]
        .iter()
        .filter(|w| !w.hidden && !mine(w.login) && mentions(w.text, me))
        .collect();
    if let (Some(first), Some(newest)) = (asks.first(), asks.last()) {
        let mut by: Vec<(Option<String>, AuthorKind)> = Vec::new();
        for w in &asks {
            let seen = w.login.is_some_and(|login| {
                by.iter()
                    .any(|(l, _)| l.as_deref().is_some_and(|l| l.eq_ignore_ascii_case(login)))
            });
            if !seen {
                by.push((w.login.map(str::to_owned), w.kind));
            }
        }
        return AskState::Asked(Asked {
            first_ms: first.at_ms,
            newest_ms: newest.at_ms,
            by,
        });
    }
    // No word read asks me after my last one. Known when my last word is
    // among those read, or every word was read.
    if last_mine.is_some() || !d.older {
        AskState::No
    } else {
        AskState::NotKnown
    }
}

/// Whether `text` names `@login` outside code, as GitHub links a mention:
/// no letter, digit, `-`, `_` or `/` right before the `@`, and no letter,
/// digit, `-` or `_` right after the login. Case does not matter.
pub fn mentions(text: &str, login: &str) -> bool {
    if login.is_empty() {
        return false;
    }
    let mut fence: Option<(char, usize)> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let run = |c: char| trimmed.chars().take_while(|x| *x == c).count();
        let opens = [('`', run('`')), ('~', run('~'))]
            .into_iter()
            .find(|(_, n)| *n >= 3);
        match (fence, opens) {
            (Some((c, n)), Some((o, m))) if o == c && m >= n => {
                fence = None;
                continue;
            }
            (Some(_), _) => continue,
            (None, Some(open)) => {
                fence = Some(open);
                continue;
            }
            (None, None) => {}
        }
        if mention_in_line(&outside_code(line), login) {
            return true;
        }
    }
    false
}

/// A line without its inline code spans: a run of backticks opens one,
/// and the next run of the same length closes it. An open span with no
/// close is text, as in CommonMark.
fn outside_code(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '`' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let n = chars[i..].iter().take_while(|c| **c == '`').count();
        // The closing run of exactly `n` backticks.
        let mut j = i + n;
        let mut close = None;
        while j < chars.len() {
            if chars[j] == '`' {
                let m = chars[j..].iter().take_while(|c| **c == '`').count();
                if m == n {
                    close = Some(j);
                    break;
                }
                j += m;
            } else {
                j += 1;
            }
        }
        match close {
            Some(j) => {
                out.push(' ');
                i = j + n;
            }
            None => {
                out.extend(&chars[i..i + n]);
                i += n;
            }
        }
    }
    out
}

fn mention_in_line(line: &str, login: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let lower = line.to_ascii_lowercase();
    let want = format!("@{}", login.to_ascii_lowercase());
    let mut from = 0;
    while let Some(at) = lower[from..].find(&want) {
        let start = from + at;
        let end = start + want.len();
        let before = lower[..start].chars().next_back();
        let after = lower[end..].chars().next();
        if before.is_none_or(|c| !word(c) && c != '/') && after.is_none_or(|c| !word(c)) {
            return true;
        }
        from = start + 1;
    }
    false
}

/// The PR rows of the queue by PR, for the fix rules: a PR in my PRs'
/// search, or one that asks my review, speaks through its own row.
fn by_pr(rows: &[NextRow]) -> HashMap<(u64, u64), &NextRow> {
    rows.iter()
        .map(|r| ((r.pr.id.repo_db_id, r.pr.id.number), r))
        .collect()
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
        for r in &row.reasons {
            match r {
                Reason::CiFailedOnMine => needs.push(FixNeed::CiFailed),
                Reason::ChangesRequestedOnMine => needs.push(FixNeed::ChangesRequested),
                Reason::ReviewRequested => needs.push(FixNeed::ReviewAsked),
                _ => {}
            }
        }
    }
    let mine = pr
        .author_login
        .as_deref()
        .is_some_and(|l| l.eq_ignore_ascii_case(me));
    // My PR not in my PRs' search: the closing PR's state at the tab read.
    if mine && !mine_ids.contains(&key) {
        match (pr.ci_known, pr.ci_state) {
            (true, Some(CiState::Failure | CiState::Error)) => needs.push(FixNeed::CiFailed),
            (true, _) => {}
            (false, _) => unknown = true,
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
            let (needs, u) = fix_needs(
                pr,
                prs.get(&(pr.repo.db_id, pr.number)).copied(),
                mine_ids,
                me,
            );
            unsure |= u;
            found.extend(needs.into_iter().map(|need| FixReason {
                need,
                repo_db_id: pr.repo.db_id,
                repo: pr.repo.full_name.clone(),
                number: pr.number,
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
    order(&mut out);
    (out, unknown)
}

/// The lane's order (`docs/specs/issues.md`): rows that asked me first,
/// the oldest ask first; then by the issue's last update, the oldest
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
