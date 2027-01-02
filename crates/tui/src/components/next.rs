//! `:next` (NEX-64): the PRs that wait on me, each with its reasons, in
//! the founder's order: others first, then mine. From the cache; the
//! session syncs the three built-in searches when they are stale, and on
//! `r`. `z` snoozes the chosen PR until its head, CI or review changes.
//! Two tabs, with the PR list's tab keys (NEX-158): what waits on me, and
//! the snoozed PRs, where `z` wakes one. `Z` switches too. A third one,
//! what is followed, once the session sent it (NEX-438, `following`), and
//! with it a fourth, Shipped: my PRs of a window (NEX-440, `shipped`). Stale review
//! requests fold into one line at their lane's end; `l` and `h` unfold
//! and fold them (NEX-341).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use gic_core::changes::Change;
use gic_core::followed::What;
use gic_core::links::Issue;
use gic_core::merge::Blocker;
use gic_core::next::{IssueRow, Lane, NextRow, Reason, Shown};
use gic_core::review::ReviewNow;
use gic_core::scope::{People, Who};
use gic_core::session::{Command, Update};
use gic_core::web::Page;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::columns::{self, Col, Grid, Repos, TITLE_GOOD, TITLE_MIN};
use super::facets;
use super::filter_line::{self, FilterLine};
use super::follow::ReadyPrs;
use super::following::{self, Following};
use super::form;
use super::landed::TITLE_CAP;
use super::rows::{Gone, Kind, Places, Rows};
use super::shipped::Shipped;
use super::status::{Fresh, NOT_KNOWN, filter_fact};
use super::text::{clean, fit, width};
use super::{Component, Ctx, Fact};
use crate::action::{Action, Goal};
use crate::event::AppEvent;
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::Subject;

pub const NAME: &str = "Queue";

const KEYS_2: [Entry; XRAY + 1] = [
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "move",
        priority: 1,
        group: Group::Navigate,
        short: "move",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "open",
        priority: 1,
        group: Group::Navigate,
        short: "open",
    },
    Entry {
        keys: &[Key::char('z')],
        hint: "z",
        label: "snooze",
        priority: 2,
        group: Group::Act,
        short: "snooze",
    },
    Entry {
        keys: &[
            Key::plain(KeyCode::Tab),
            Key::plain(KeyCode::BackTab),
            Key::char('1'),
            Key::char('2'),
        ],
        hint: "tab/1-2",
        label: "queue/snoozed",
        priority: 3,
        group: Group::View,
        short: "tabs",
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 2,
        group: Group::View,
        short: "sync",
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "first/last",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
    },
    Entry {
        keys: &[
            Key::plain(KeyCode::PageDown),
            Key::char(' '),
            Key::plain(KeyCode::PageUp),
        ],
        hint: "pgdn/pgup",
        label: "page",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "page",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 3,
        group: Group::Act,
        short: "browser",
    },
    // The key before the tabs (NEX-64): it stays.
    Entry {
        keys: &[Key::char('Z')],
        hint: "Z",
        label: "other tab",
        priority: HELP_ONLY,
        group: Group::View,
        short: "other tab",
    },
    // NEX-159: the list's `/`, with `reason:` and `is:new`.
    Entry {
        keys: &[Key::char('/')],
        hint: "/",
        label: "filter",
        priority: 2,
        group: Group::View,
        short: "filter",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Esc)],
        hint: "esc",
        label: "clear filter",
        priority: 0,
        group: Group::Navigate,
        short: "clear filter",
    },
    Entry {
        keys: &[Key::char('f')],
        hint: "f",
        label: "filter by value",
        priority: 3,
        group: Group::View,
        short: "values",
    },
    crate::keys::COPY,
    // NEX-261 (founder 2026-11-02): what changed since I opened its diff.
    Entry {
        keys: &[Key::char('i')],
        hint: "i",
        label: "since you looked",
        priority: 2,
        group: Group::Act,
        short: "since looked",
    },
    // NEX-289: the row's diff and checks in one step, as in the list.
    crate::keys::DIFF,
    crate::keys::CHECKS,
    // The preview, as the list's (founder, 2026-11-05).
    crate::keys::PREVIEW,
    crate::keys::SCROLL_PREVIEW,
    // NEX-341 (founder 2026-11-10): as the x-ray's fold keys.
    Entry {
        keys: &[Key::char('l'), Key::char('h')],
        hint: "l/h",
        label: "unfold/fold stale",
        priority: 3,
        group: Group::View,
        short: "stale",
    },
    crate::keys::XRAY,
];

/// The keys with the third and fourth tabs, which are there once the
/// session sent what is followed (NEX-438; Shipped, NEX-440).
const KEYS_3: &[Entry] = &{
    let mut keys = KEYS_2;
    keys[TABS] = Entry {
        keys: &[
            Key::plain(KeyCode::Tab),
            Key::plain(KeyCode::BackTab),
            Key::char('1'),
            Key::char('2'),
            Key::char('3'),
            Key::char('4'),
        ],
        hint: "tab/1-4",
        label: "queue/snoozed/following/shipped",
        ..keys[TABS]
    };
    keys
};

/// A table whose `z` says what it does in the Snoozed tab: every row
/// there is snoozed, so it wakes one.
const fn waking<const N: usize>(entries: &[Entry]) -> [Entry; N] {
    let mut keys = crate::keys::table(entries);
    keys[SNOOZE].label = "wake";
    keys[SNOOZE].short = "wake";
    keys
}
static WAKE_2: [Entry; XRAY + 1] = waking(&KEYS_2);
static WAKE_3: [Entry; XRAY + 1] = waking(KEYS_3);

const MOVE: usize = 0;
const OPEN: usize = 1;
const SNOOZE: usize = 2;
const TABS: usize = 3;
const SYNC: usize = 4;
const ENDS: usize = 5;
const PAGE: usize = 6;
const BROWSE: usize = 7;
const SWITCH: usize = 8;
const FILTER: usize = 9;
const CLEAR: usize = 10;
const FACETS: usize = 11;
const COPY: usize = 12;
const LOOKED: usize = 13;
const DIFF: usize = 14;
const CHECKS: usize = 15;
const PREVIEW: usize = 16;
const SCROLL_PREVIEW: usize = 17;
const FOLD: usize = 18;
const XRAY: usize = 19;

/// `d`, `C` and `T` on a row with a PR (`Component::row_verbs`).
const VERBS: &[(usize, Goal)] = &[
    (DIFF, Goal::Diff),
    (CHECKS, Goal::Checks),
    (XRAY, Goal::Xray),
];

/// Older than two missed alert rounds, `:next`'s data is stale.
pub const STALE_AFTER_MS: i64 = 2 * gic_core::alert::EVERY.as_millis() as i64;

/// The reasons give their cells over `WHY_MIN` to the title, and take at
/// most `WHY_CAP` (NEX-261).
const WHY_MIN: usize = 20;
const WHY_CAP: usize = 80;
/// The same for the PR column: the repo's name and the number.
const REF_MIN: usize = 16;
const REF_CAP: usize = 32;
const WHO_CAP: usize = 18;
/// The title's part of a narrow row, in percent.
const TITLE_SHARE: usize = 35;

/// The tone of a part of WHY IT IS HERE (NEX-261).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    /// The lane's own tone.
    Lane,
    /// Care before a review: workflows wait, bots alone approved.
    Warn,
    /// A force push, as the PR view marks it (NEX-231).
    Notable,
    /// New since you looked (design.md's `new` role, NEX-261).
    New,
    /// A failing fix of an issue of mine (NEX-426).
    Alert,
}

/// WHY of my PR whose reviewer asked for changes.
const CHANGES_REQUESTED: &str = "changes requested";

/// WHY of a request to review again.
const RE_REVIEW_ASKED: &str = "re-review asked";

/// Threads that wait on my reply, in words (NEX-343): `2 threads wait
/// on you, 1 from a bot`.
fn replies_words(w: gic_core::next::Replies) -> String {
    use crate::components::status::count;
    let mut out = format!(
        "{} wait{} on you",
        count(w.threads, "thread", "threads"),
        if w.threads == 1 { "s" } else { "" }
    );
    match w.bots {
        0 => {}
        n if n == w.threads && n == 1 => out.push_str(", from a bot"),
        n if n == w.threads => out.push_str(", from bots"),
        1 => out.push_str(", 1 from a bot"),
        n => out.push_str(&format!(", {n} from bots")),
    }
    out
}

/// A lane's name, as its head says it (NEX-341, founder 2026-11-10).
fn lane_name(lane: Lane) -> &'static str {
    match lane {
        Lane::WaitingOnMe => "WAITING ON ME",
        Lane::YourIssues => "YOUR ISSUES",
        Lane::YourMove => "YOUR MOVE",
        Lane::Returned => "RETURNED TO YOU",
        Lane::Working => "WORKING",
        Lane::Merging => "MERGING",
        Lane::ReadyToMerge => "READY TO MERGE",
    }
}

/// The tone of a lane's reasons: failing in alert, a blocker notable,
/// working and merging muted, ready good.
fn lane_style(row: &NextRow, t: &crate::theme::Theme) -> Style {
    match row.lane() {
        Lane::WaitingOnMe | Lane::YourIssues => t.body,
        Lane::YourMove if row.group() == 3 => t.alert,
        Lane::YourMove => t.notable,
        Lane::Returned => t.body,
        Lane::Working | Lane::Merging => t.muted,
        Lane::ReadyToMerge => t.good,
    }
}

/// A line of the queue under its column heads: a lane's head, row `k`
/// of the rows shown, or its group `g` (NEX-261); the stale requests'
/// line, with their count and whether they are folded (NEX-341).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Lane(Lane, usize),
    Row(usize),
    Group(usize, usize),
    Stale(usize, bool),
    /// Row `k` of YOUR ISSUES shown (NEX-426).
    Issue(usize),
}

impl Place {
    fn kind(self) -> Kind {
        match self {
            Self::Row(_) | Self::Group(..) | Self::Issue(_) => Kind::Item,
            Self::Lane(..) | Self::Stale(_, false) => Kind::Head,
            Self::Stale(_, true) => Kind::Text,
        }
    }

    /// As `kind`, with a row's group lines as text: the ends, the pages
    /// and the filter's arrows go by rows.
    fn row_kind(self) -> Kind {
        match self {
            Self::Group(..) => Kind::Text,
            p => p.kind(),
        }
    }
}

/// The tabs, in the order of their digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Tab {
    Waiting,
    Snoozed,
    /// Only once the session sent what is followed.
    Following,
    /// With Following (NEX-440): the tabs are numbered by their place.
    Shipped,
}

impl Tab {
    const ALL: [Self; 4] = [Self::Waiting, Self::Snoozed, Self::Following, Self::Shipped];
}

/// What the cursor is on: a PR, or one of its group lines, or an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pick {
    Pr(gic_proto::PrId, Option<usize>),
    Issue(gic_proto::IssueId),
}

/// A row's PR: its repo's ID and its number.
fn pr_key(row: &NextRow) -> (u64, u64) {
    (row.pr.id.repo_db_id, row.pr.id.number)
}

/// The issues the row's PR closes that other open PRs close too
/// (NEX-261): a line each under the row.
fn groups(row: &NextRow) -> impl Iterator<Item = &Issue> {
    row.pr
        .details
        .as_ref()
        .and_then(|d| d.links.as_ref())
        .into_iter()
        .flat_map(|(links, _)| links.groups())
}

/// The lane heads, rows and groups in order: a lane with no row shows no
/// head. `folded` stale requests are not among `rows`: their line ends
/// WAITING ON ME, and its head counts them (NEX-341). Shown stale rows
/// come last in their lane, under their line. YOUR ISSUES' `issues` rows
/// come after WAITING ON ME (NEX-426).
fn places(rows: &[&NextRow], folded: usize, issues: usize) -> Vec<Place> {
    let mut out = places_of_prs(rows, folded);
    if issues == 0 {
        return out;
    }
    let at = out
        .iter()
        .position(|p| matches!(p, Place::Lane(l, _) if *l > Lane::YourIssues))
        .unwrap_or(out.len());
    let lane =
        std::iter::once(Place::Lane(Lane::YourIssues, issues)).chain((0..issues).map(Place::Issue));
    out.splice(at..at, lane);
    out
}

/// `places` of the PR rows alone.
fn places_of_prs(rows: &[&NextRow], folded: usize) -> Vec<Place> {
    let mut out = Vec::with_capacity(rows.len() + 5);
    let mut lane = None;
    let fold = |out: &mut Vec<Place>, lane: Option<Lane>| {
        if folded > 0 && lane == Some(Lane::WaitingOnMe) {
            out.push(Place::Stale(folded, true));
        }
    };
    if folded > 0 && rows.first().is_none_or(|r| r.lane() != Lane::WaitingOnMe) {
        out.push(Place::Lane(Lane::WaitingOnMe, folded));
        lane = Some(Lane::WaitingOnMe);
    }
    for (k, r) in rows.iter().enumerate() {
        let l = r.lane();
        if lane != Some(l) {
            fold(&mut out, lane);
            let n = rows[k..].iter().take_while(|r| r.lane() == l).count();
            let n = n + if l == Lane::WaitingOnMe { folded } else { 0 };
            out.push(Place::Lane(l, n));
            lane = Some(l);
        }
        if r.stale && (k == 0 || !rows[k - 1].stale) {
            let n = rows[k..].iter().take_while(|r| r.stale).count();
            out.push(Place::Stale(n, false));
        }
        out.push(Place::Row(k));
        out.extend((0..groups(r).count()).map(|g| Place::Group(k, g)));
    }
    fold(&mut out, lane);
    out
}

/// The open PRs of one group, in a popup (NEX-261, founder 2026-11-02):
/// Enter opens one.
struct GroupPopup {
    /// The row's PR, marked in the list.
    from: PrKey,
    issue: Issue,
    read_at_ms: i64,
    choice: super::popup::Choice,
}

/// An issue, for the popup's memory: its repo and number.
type IssueKey = (String, u64);
/// A PR in a popup: its repo and number.
type PrKey = (String, u64);

/// The widest values of the columns, measured when the rows or the scope
/// change (#643).
#[derive(Debug, Clone, Default)]
struct Widest {
    /// The PRs' and the issues' repos: one rule for the tab's rows.
    repos: Repos,
    refs: usize,
    /// The widest ref with its name whole and its org cut.
    named: usize,
    why: usize,
    who: usize,
    ages: Ages,
}

/// The times that WAIT can show as `facts 2h`, sorted: its cells follow
/// from them at a frame, with no look at the rows. A wait alone has at
/// most the head's 4 cells (`11mo`).
#[derive(Debug, Clone, Default)]
struct Ages {
    facts: Vec<i64>,
    /// When they are old: the first are from this time on.
    facts_old_at: Option<i64>,
}

impl Ages {
    /// WAIT's cells. An age has 3 at most, but for `10mo` and `11mo`: no
    /// minute, hour or day moves a column.
    fn width(&self, now_ms: i64) -> usize {
        const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
        match self.facts_old_at {
            Some(at) if now_ms > at => {
                let times = &self.facts;
                let from = times.partition_point(|t| *t <= now_ms - 365 * DAY_MS);
                let first = times.get(from);
                let long = first.is_some_and(|t| *t <= now_ms - 300 * DAY_MS);
                "facts ".len() + if long { 4 } else { 3 }
            }
            _ => WAIT.len(),
        }
    }
}

impl Widest {
    fn of<'a>(
        rows: impl Iterator<Item = &'a NextRow> + Clone,
        issues: impl Iterator<Item = &'a IssueRow> + Clone,
        me: Option<&str>,
    ) -> Self {
        let repo = |r: &'a NextRow| r.pr.pr_ref.full_name.as_str();
        let issue_repo = |r: &'a IssueRow| r.issue.record.repo.full_name.as_str();
        let repos = Repos::of(rows.clone().map(repo).chain(issues.clone().map(issue_repo)));
        let mut w = Self::default();
        let mut ages = Ages::default();
        let mut row = |repo: &str, number: u64, why: usize, who: usize| {
            let (shown, number) = (repos.shown(repo), columns::number(number));
            w.refs = w.refs.max(columns::cells(shown) + number);
            w.named = w.named.max(repos.named_of(repo) + number);
            w.why = w.why.max(why);
            w.who = w.who.max(who);
        };
        for r in rows {
            if !wait_first(r) {
                ages.facts.extend(r.facts_at_ms);
                if let Some(at) = r.facts_old_at_ms() {
                    let first = ages.facts_old_at.map_or(at, |first| first.min(at));
                    ages.facts_old_at = Some(first);
                }
            }
            let who = columns::author_width(r.pr.author_login.as_deref(), r.pr.author_kind, me);
            row(repo(r), r.pr.pr_ref.number, NextView::why_width(r), who);
        }
        for r in issues {
            let i = &r.issue.record;
            let who = columns::author_width(i.author_login.as_deref(), i.author_kind, me);
            row(issue_repo(r), i.number, issue_why_width(r), who);
        }
        ages.facts.sort_unstable();
        w.repos = repos;
        w.ages = ages;
        w
    }
}

/// The columns' widths for `cols` cells (NEX-261).
#[derive(Debug, Clone, Copy)]
struct Columns {
    /// The mark's cells before the title, once what is followed is known
    /// (NEX-438): the star and every row's path (#962).
    star: bool,
    pr: usize,
    title: usize,
    why: usize,
    who: usize,
    age: usize,
}

impl Columns {
    /// The cursor, the CI and review glyphs and their gaps, and one free
    /// cell at the end. Who drops first. Of two orgs the PR's org gives its
    /// cells, then the reasons, then the PR's name; of one the reasons,
    /// then the name. The reasons are cut to their head and drop last. The age stays, as it can warn of old facts, while the row
    /// holds it whole.
    fn new(cols: usize, w: &Widest, now_ms: i64, star: bool) -> Self {
        // The cursor, the glyphs and their gaps, and the star's cells.
        let lead = 1 + 6 + 1 + if star { super::follow::MARK_W } else { 0 };
        let age = w.ages.width(now_ms);
        let refs = Col::new(w.refs, 2, REF_CAP);
        let why = Col::new(w.why, "WHY IT IS HERE".len(), WHY_CAP)
            .shrinks(WHY_MIN)
            .cut_to("WHY IT IS HERE".len())
            .least();
        let one_org = w.repos.one_org();
        let (first, second) = if one_org {
            (why, refs.shrinks(REF_MIN))
        } else {
            let named = w.named.clamp(REF_MIN, REF_CAP);
            (refs.shrinks(named).cut_to(REF_MIN), why)
        };
        let Grid {
            title,
            cols: [who, first, second, age],
        } = columns::fit_for(
            cols,
            cols,
            // The gap after the PR; each other gap is before its column.
            lead,
            // On a narrow row the reasons count as much as the title.
            columns::Title {
                good: (cols * TITLE_SHARE / 100).clamp(TITLE_MIN, TITLE_GOOD),
                least: TITLE_MIN,
                cap: TITLE_CAP,
            },
            [
                Col::new(w.who, 3, WHO_CAP).good(),
                first,
                second,
                Col::fixed(age),
            ],
        );
        let (pr, why) = if one_org {
            (second, first)
        } else {
            (first, second)
        };
        // The free cell at the end can go.
        let drawn = lead - 1 + pr + why + who + age;
        let (title, age) = if drawn > cols {
            (cols.saturating_sub(lead - 1 + pr), 0)
        } else {
            (title, age)
        };
        let cell = |c: usize| c.saturating_sub(columns::GAP);
        Self {
            star,
            pr: cell(pr),
            title,
            why: cell(why),
            who: cell(who),
            age: cell(age),
        }
    }
}

/// The head of the column that says since when a row waits on me
/// (NEX-441, doc 73).
const WAIT: &str = "WAIT";

/// A known wait stands before old facts: they are not behind it, or the
/// person who waits is.
fn wait_first(row: &NextRow) -> bool {
    matches!(row.lane(), Lane::WaitingOnMe | Lane::Returned) && row.waits_since_ms().is_some()
}

/// WAIT (NEX-441, founder 2026-11-25): how long the row waits on me, `?`
/// when it waits since a time not known, nothing in a lane that does not
/// wait on me; or how old the merge facts behind its reason are, and
/// whether that is a warning (founder, 2026-10-01; NEX-126).
fn wait_of(row: &NextRow, now_ms: i64) -> (String, bool) {
    if let Some(at) = row.old_facts(now_ms).filter(|_| !wait_first(row)) {
        // As the list's AGE: `12m`, not `12m ago` (founder, 2026-11-02).
        return (format!("facts {}", crate::format::age(now_ms, at)), true);
    }
    let wait = match row.waits_since_ms() {
        Some(at) => crate::format::age(now_ms, at),
        None if row.lane().waits_on_me() => "?".to_owned(),
        None => String::new(),
    };
    (wait, false)
}

/// A row's ref in at most `w` cells, as the tab's rows name their repos.
fn pr_text(row: &NextRow, widest: &Widest, w: usize, ell: &str) -> String {
    let pr = &row.pr.pr_ref;
    widest.repos.numbered(&pr.full_name, pr.number, w, ell)
}

fn issue_text(row: &IssueRow, widest: &Widest, w: usize, ell: &str) -> String {
    let r = &row.issue.record;
    widest.repos.numbered(&r.repo.full_name, r.number, w, ell)
}

/// How old an issue row and its data are, for its preview.
fn issue_age_words(row: &IssueRow, now_ms: i64) -> String {
    let r = &row.issue.record;
    format!(
        "updated {} · data from {} · enter opens the issue",
        crate::format::ago(now_ms, r.updated_at_ms),
        crate::format::ago(now_ms, row.issue.fetched_at_ms)
    )
}

/// An issue row's WAIT (NEX-426, NEX-441): since the first word that asked
/// me or since a closing PR's own row waits, or `?`.
fn issue_wait(row: &IssueRow, now_ms: i64) -> String {
    row.waits_since_ms()
        .map_or_else(|| "?".to_owned(), |at| crate::format::age(now_ms, at))
}

/// An issue row's WHY (NEX-426, `docs/specs/issues.md`): `assigned`,
/// then what each closing PR needs of me, then who asked me. A failing
/// fix in the alert tone.
fn issue_why(row: &IssueRow) -> Vec<(String, Tone)> {
    use gic_core::next::issues::FixNeed;
    let mut out = Vec::new();
    if !row.fixes.is_empty() {
        out.push(("assigned".to_owned(), Tone::Lane));
    }
    let own = &row.issue.record.repo.full_name;
    for f in &row.fixes {
        let pr = if f.repo.eq_ignore_ascii_case(own) {
            format!("#{}", f.number)
        } else {
            format!("{}#{}", clean(&f.repo), f.number)
        };
        out.push(match f.need {
            FixNeed::CiFailed => (format!("your PR {pr} fails CI"), Tone::Alert),
            FixNeed::ChangesRequested => (format!("changes asked on your PR {pr}"), Tone::Lane),
            FixNeed::ReviewAsked => (format!("PR {pr} asks your review"), Tone::Lane),
        });
    }
    if let Some(a) = &row.asked {
        out.push((asked_words(a), Tone::Lane));
    }
    out
}

/// Who asked me, in words (NEX-426; PR rows NEX-372): `lena mentioned
/// you`, a bot as `name (bot)`, `lena and 2 more mentioned you`.
fn asked_words(a: &gic_core::next::asks::Asked) -> String {
    let first = a.by.first().map_or_else(
        || gic_core::text::UNKNOWN_AUTHOR.to_owned(),
        |(login, kind)| super::text::author(login.as_deref(), *kind, None),
    );
    let who = match a.by.len() {
        0 | 1 => first,
        n => format!("{first} and {} more", n - 1),
    };
    format!("{who} mentioned you")
}

/// `issue_why`'s width, with ` · ` between its parts.
fn issue_why_width(row: &IssueRow) -> usize {
    let parts = issue_why(row);
    parts.iter().map(|(p, _)| width(p)).sum::<usize>() + 3 * parts.len().saturating_sub(1)
}

/// Its `Component::view_key`.
pub const VIEW_KEY: &str = "next";
/// The same, for the view that `F` opened.
const FOLLOWING_KEY: &str = "next following";

pub struct NextView {
    /// The viewer's login.
    me: Option<String>,
    shown: Option<Arc<Shown>>,
    syncing: bool,
    problem: Option<String>,
    tab: Tab,
    /// `F` opened it, and no tab was chosen since.
    by_f: bool,
    /// Where the user was in the queue and the snoozed (NEX-257).
    places: Places<Tab, Pick>,
    /// What is followed (NEX-438), with its own cursor. `None` until the
    /// session sent it: there is no such tab then.
    followed: Option<Following>,
    /// My PRs of a window (NEX-440), shown with Following.
    shipped: Shipped,
    /// My PRs that are ready to merge, for both of these tabs.
    ready: Arc<ReadyPrs>,
    /// `:shipped` came before what is followed: its tab opens with it.
    shipped_wanted: bool,
    /// The local time zone (ADR 0020), for the Following tab (#669).
    tz: jiff::tz::TimeZone,
    /// The lines under the column heads, built with the rows.
    layout: Vec<Place>,
    /// The chosen line and the scroll (NEX-441).
    list: Rows<Pick>,
    /// A group's PRs (NEX-261), and where each group's popup was last.
    popup: Option<GroupPopup>,
    popup_memory: super::popup::Memories<IssueKey, PrKey>,
    /// The `/` filter (NEX-159), and the positions in the tab's rows
    /// that pass it and show.
    query: Option<FilterLine<NextRow>>,
    facets: facets::Picker,
    /// The values the session sent, for the filter's popup (NEX-179).
    values: std::sync::Arc<gic_core::complete::Values>,
    passing: Vec<usize>,
    /// YOUR ISSUES' rows of the tab that pass the filter and the scope
    /// (NEX-426).
    issue_passing: Vec<usize>,
    /// The stale requests that pass the filter and the scope, folded
    /// into one line (NEX-341); how many there are, folded or not, in
    /// the queue's tab; whether `l` unfolded them.
    folded: Vec<usize>,
    stale: usize,
    unfolded: bool,
    /// The scope every view applies (NEX-321); the tab's rows that pass
    /// the `/` filter but not the scope; the queue's and the snoozed
    /// rows in the scope.
    scope: gic_core::scope::Active,
    outside: usize,
    held: (usize, usize),
    /// An issue row shown has a closing PR. Set where the rows are built.
    any_fix: bool,
    /// The columns' widest values, and the tab and whether a scope they
    /// were measured for; `None`: the rows or the scope changed since
    /// (#643).
    widest: Widest,
    measured: Option<(Tab, bool)>,
    /// The time of the last frame: `ci:` filters on the CI shown then.
    now_ms: Cell<i64>,
    /// Rows a new read changed, not chosen yet, and their tints (NEX-259,
    /// founder 2026-11-02: the list's change marks, NEX-255).
    marks: std::collections::HashSet<gic_proto::PrId>,
    tints: std::collections::HashMap<gic_proto::PrId, (Change, Cell<Option<i64>>)>,
    /// The last known conflict answer of each row's head (NEX-412).
    merges: gic_core::changes::Merges,
    /// The last read changed more rows than `TINTS_AT_MOST`.
    burst: bool,
    /// The first read on its way (NEX-259): nothing for 300 ms, then the
    /// label with the seconds so far.
    wait: super::status::Wait,
    /// The queue's review requests that wait on me, how many of them
    /// have a known time, and when the oldest known one was asked
    /// (NEX-291): measured when a queue comes, not at each frame.
    asks: (usize, usize, Option<i64>),
    /// Why the last key did nothing, for the header.
    note: Option<super::status::Message>,
    /// The chosen row's preview beside the rows, from 120x30 (founder,
    /// 2026-11-05).
    pane: super::preview::Pane,
    /// The rows prefetch reads (NEX-94, #460).
    prefetch: super::prefetch::Prefetch,
}

/// More changed rows than this at once: no tints, a count (doc 39 §10),
/// as the list.
const TINTS_AT_MOST: usize = 8;

impl Default for NextView {
    fn default() -> Self {
        Self::new()
    }
}

impl NextView {
    /// A key, before the chosen row counts as seen.
    fn key(&mut self, key: KeyEvent) -> Action {
        if self.popup.is_some() {
            return self.popup_key(key);
        }
        if self.facets.is_open() {
            if let Some(word) = self.facets.key(key) {
                if let Some(f) = self.following_mut() {
                    f.toggle(&word);
                    return Action::Consumed;
                }
                if let Some(sh) = self.shipping_mut() {
                    sh.toggle(&word);
                    return Action::Consumed;
                }
                let step = filter_line::toggle(&mut self.query, &word);
                return self.filter_step(step);
            }
            return Action::Consumed;
        }
        let values = Arc::clone(&self.values);
        if let Some(f) = self.following_mut() {
            let Some(q) = f.editing() else {
                return crate::keys::dispatch(self, key);
            };
            let step = q.key(key, &values);
            f.step(step);
            return Action::Consumed;
        }
        if let Some(sh) = self.shipping_mut() {
            let Some(q) = sh.editing() else {
                return crate::keys::dispatch(self, key);
            };
            let step = q.key(key, &values);
            sh.step(step);
            return Action::Consumed;
        }
        match self.query.as_mut().filter(|q| q.editing()) {
            Some(q) => {
                let step = q.key(key, &self.values);
                self.filter_step(step)
            }
            None => crate::keys::dispatch(self, key),
        }
    }

    /// What a new read of the queue changed (NEX-259, the list's rules,
    /// `changes::of`): rows new to it, a push or a comment, and red CI,
    /// changes requested or a conflict. Nothing on a first read.
    fn note_changes(&mut self, shown: &Shown) {
        let Some(old) = &self.shown else {
            self.merges.keep(shown.queue.rows.iter().map(|r| &r.pr));
            return;
        };
        // Before every search had a whole sync, a read is part of the
        // first load: it marks nothing (NEX-278, H2).
        let synced = old
            .queue
            .sources
            .iter()
            .all(|(_, s)| s.as_ref().is_some_and(|s| s.last_synced_at_ms.is_some()));
        if !synced {
            // Not compared, but its answers stay known (NEX-412).
            self.merges.keep(shown.queue.rows.iter().map(|r| &r.pr));
            return;
        }
        let changed = gic_core::changes::of(
            old.queue.rows.iter().map(|r| &r.pr),
            shown.queue.rows.iter().map(|r| &r.pr),
            self.now_ms.get(),
            &mut self.merges,
        );
        let listed: std::collections::HashSet<&gic_proto::PrId> =
            shown.queue.rows.iter().map(|r| &r.pr.id).collect();
        self.marks.retain(|id| listed.contains(id));
        self.tints.retain(|id, _| listed.contains(id));
        let tinted = changed.len() <= TINTS_AT_MOST;
        self.burst = !tinted || (self.burst && !self.marks.is_empty());
        for (id, change) in changed {
            if tinted {
                self.tints.insert(id.clone(), (change, Cell::new(None)));
            }
            self.marks.insert(id);
        }
    }

    /// A key in a group's popup: j/k move, Enter opens the PR (from the
    /// cache, or read from the host), Esc and q close.
    fn popup_key(&mut self, key: KeyEvent) -> Action {
        let ctrl = key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL);
        let Some(p) = self.popup.as_mut() else {
            return Action::None;
        };
        let rows = p.issue.prs.len();
        match key.code {
            _ if p.choice.key(&key, rows) => {}
            KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') if !ctrl => {
                let p = self.popup.take().expect("open");
                let Some(i) = p.choice.of(rows) else {
                    return Action::Consumed;
                };
                let pr = &p.issue.prs[i];
                self.popup_memory.keep(
                    (p.issue.repo.clone(), p.issue.number),
                    (pr.repo.clone(), pr.number),
                    i,
                );
                if key.code == KeyCode::Enter {
                    return Action::Find(
                        gic_core::grammar::PrTarget::Ref {
                            host: None,
                            full_name: pr.repo.clone(),
                            number: pr.number,
                        },
                        crate::action::Goal::Pr,
                    );
                }
            }
            _ => {}
        }
        Action::Consumed
    }

    /// Open the popup of the chosen row's group `g`, on the PR chosen
    /// last in it.
    fn open_group(&mut self, g: usize) -> Action {
        let Some(row) = self.chosen() else {
            return Action::Consumed;
        };
        let Some(read_at_ms) = row
            .pr
            .details
            .as_ref()
            .and_then(|d| d.links.as_ref())
            .map(|(_, at)| *at)
        else {
            return Action::Consumed;
        };
        let Some(issue) = groups(row).nth(g).cloned() else {
            return Action::Consumed;
        };
        let at = self
            .popup_memory
            .find(
                &(issue.repo.clone(), issue.number),
                issue.prs.iter().map(|p| (p.repo.clone(), p.number)),
            )
            .unwrap_or(0);
        self.popup = Some(GroupPopup {
            from: (row.pr.pr_ref.full_name.clone(), row.pr.pr_ref.number),
            issue,
            read_at_ms,
            choice: super::popup::Choice::at(at),
        });
        Action::Consumed
    }

    /// The line the cursor is on.
    fn here(&self) -> Option<Place> {
        let p = self.layout.get(self.list.at()).copied();
        p.filter(|p| p.kind() == Kind::Item)
    }

    /// The PR row the cursor is on, or on a group line of.
    fn here_row(&self) -> Option<usize> {
        match self.here()? {
            Place::Row(k) | Place::Group(k, _) => Some(k),
            _ => None,
        }
    }

    /// The next PR row below the cursor, or the first PR.
    fn row_below(&self) -> Option<usize> {
        let row = |p: &Place| match *p {
            Place::Row(k) => Some(k),
            _ => None,
        };
        let below = self.layout.iter().skip(self.list.at());
        below.chain(&self.layout).find_map(row)
    }

    /// The group line the cursor is on.
    fn group(&self) -> Option<usize> {
        match self.here()? {
            Place::Group(_, g) => Some(g),
            _ => None,
        }
    }

    /// The PR of row `k` of the rows shown.
    fn row(&self, k: usize) -> Option<&NextRow> {
        self.tab_rows().get(*self.passing.get(k)?)
    }

    /// The issue of row `k` of YOUR ISSUES shown.
    fn issue(&self, k: usize) -> Option<&IssueRow> {
        self.tab_issues().get(*self.issue_passing.get(k)?)
    }

    /// What line `at` shows.
    fn pick_at(&self, at: usize) -> Option<Pick> {
        match *self.layout.get(at)? {
            Place::Row(k) => Some(Pick::Pr(self.row(k)?.pr.id.clone(), None)),
            Place::Group(k, g) => Some(Pick::Pr(self.row(k)?.pr.id.clone(), Some(g))),
            Place::Issue(k) => Some(Pick::Issue(self.issue(k)?.issue.id.clone())),
            Place::Lane(..) | Place::Stale(..) => None,
        }
    }

    /// The line that shows `pick`; a PR whose group line is gone gives its
    /// row.
    fn find(&self, pick: &Pick) -> Option<usize> {
        let line = |p: Place| self.layout.iter().position(|x| *x == p);
        match pick {
            Pick::Pr(id, g) => {
                let rows = self.tab_rows();
                let k = self.passing.iter().position(|&i| rows[i].pr.id == *id)?;
                g.and_then(|g| line(Place::Group(k, g)))
                    .or_else(|| line(Place::Row(k)))
            }
            Pick::Issue(id) => {
                let all = self.tab_issues();
                let k = (self.issue_passing.iter()).position(|&i| all[i].issue.id == *id)?;
                line(Place::Issue(k))
            }
        }
    }

    /// The cursor on line `at`.
    fn go(&mut self, at: Option<usize>) {
        let pick = at.and_then(|i| self.pick_at(i));
        self.list.put(at, pick);
    }

    /// `j` and `k` by lines, group lines too; the ends and the pages, and
    /// the filter's arrows, by rows.
    fn move_by(&mut self, code: KeyCode, rows_only: bool) {
        let at = self.list.moved(code, self.layout.len(), |i| {
            let p = self.layout[i];
            if rows_only { p.row_kind() } else { p.kind() }
        });
        self.go(at);
    }

    /// The tab's rows of YOUR ISSUES, before the filter (NEX-426).
    fn tab_issues(&self) -> &[IssueRow] {
        match (&self.shown, self.tab) {
            (Some(s), Tab::Waiting) => &s.queue.issues,
            (Some(s), Tab::Snoozed) => &s.snoozed_issues,
            (None, _) | (_, Tab::Following | Tab::Shipped) => &[],
        }
    }

    /// The tab's issue rows that pass the filter and the scope.
    fn issues(&self) -> Vec<&IssueRow> {
        let all = self.tab_issues();
        self.issue_passing
            .iter()
            .filter_map(|&i| all.get(i))
            .collect()
    }

    /// The issue row the cursor is on (NEX-426).
    fn chosen_issue(&self) -> Option<&IssueRow> {
        match self.here()? {
            Place::Issue(k) => self.issue(k),
            _ => None,
        }
    }

    /// The chosen row is seen: its mark goes (NEX-255).
    fn chosen_is_seen(&mut self) {
        if let Some(id) = self.chosen().map(|r| r.pr.id.clone()) {
            self.marks.remove(&id);
            if self.marks.is_empty() {
                self.burst = false;
            }
        }
    }

    /// The row's tint now, from the first frame that draws it.
    fn tint_now(
        &self,
        id: &gic_proto::PrId,
        under: Option<ratatui::style::Color>,
        ctx: &Ctx<'_>,
    ) -> Option<ratatui::style::Color> {
        let (change, since) = self.tints.get(id)?;
        let start = since.get().unwrap_or_else(|| {
            since.set(Some(ctx.now_ms));
            ctx.now_ms
        });
        crate::fx::tint(*change, start, ctx.now_ms, under, ctx.theme).colour
    }

    /// The account (`login@host`): the issue preview says "you" for the
    /// viewer's own issues, as the issues view does (#664).
    pub fn with_viewer(mut self, account: Option<&str>) -> Self {
        self.me = account.and_then(|a| a.split('@').next()).map(str::to_owned);
        self
    }

    /// The local time zone: the Following tab says main CI's clock time
    /// in it (#669). The app loads it before the first frame (ADR 0020).
    pub fn with_zone(mut self, tz: jiff::tz::TimeZone) -> Self {
        self.shipped = std::mem::take(&mut self.shipped).with_zone(tz.clone());
        self.tz = tz;
        self
    }

    /// The view that `F` opens.
    pub fn for_followed(mut self) -> Self {
        self.by_f = true;
        self
    }

    pub fn new() -> Self {
        Self {
            me: None,
            shown: None,
            syncing: false,
            problem: None,
            tab: Tab::Waiting,
            by_f: false,
            followed: None,
            shipped: Shipped::default(),
            ready: Arc::default(),
            shipped_wanted: false,
            tz: jiff::tz::TimeZone::UTC,
            places: Places::default(),
            layout: Vec::new(),
            list: Rows::default(),
            popup: None,
            popup_memory: super::popup::Memories::new(super::popup::PRS_KEPT),
            query: None,
            facets: facets::Picker::default(),
            values: std::sync::Arc::default(),
            passing: Vec::new(),
            issue_passing: Vec::new(),
            folded: Vec::new(),
            stale: 0,
            unfolded: false,
            scope: gic_core::scope::Active::Off,
            outside: 0,
            held: (0, 0),
            widest: Widest::default(),
            measured: None,
            any_fix: false,
            now_ms: Cell::new(0),
            marks: Default::default(),
            tints: Default::default(),
            merges: Default::default(),
            burst: false,
            wait: super::status::Wait::default(),
            asks: (0, 0, None),
            note: None,
            pane: super::preview::Pane::default(),
            prefetch: Default::default(),
        }
    }

    /// The values count the folded rows too: the term keeps them.
    fn facet_data(&self) -> gic_core::filter::Facets {
        if let Some(f) = self.following() {
            return f.facets();
        }
        if let Some(sh) = self.shipping() {
            return sh.facets();
        }
        use gic_core::filter::QueueRow;
        let (prs, issues) = (self.tab_rows(), self.tab_issues());
        // The issues count too, as `/` tests them (NEX-455). An issue that
        // only a word brings back, because it hides the row of its PR, is
        // not in the counts.
        let rows: Vec<_> = (self.passing.iter().chain(&self.folded))
            .filter_map(|&i| prs.get(i).map(QueueRow::Pr))
            .chain((self.issue_passing.iter()).filter_map(|&i| issues.get(i).map(QueueRow::Issue)))
            .collect();
        gic_core::filter::Facets::for_rows(&rows, self.now_ms.get())
    }

    /// The tab's rows that pass the filter and the scope, folded or not,
    /// with YOUR ISSUES' rows (NEX-426).
    fn matched(&self) -> usize {
        self.passing.len() + self.folded.len() + self.issue_passing.len()
    }

    /// The tab's rows, before the filter.
    fn tab_rows(&self) -> &[NextRow] {
        match (&self.shown, self.tab) {
            (Some(s), Tab::Waiting) => &s.queue.rows,
            (Some(s), Tab::Snoozed) => &s.snoozed,
            (None, _) | (_, Tab::Following | Tab::Shipped) => &[],
        }
    }

    fn snoozed(&self) -> bool {
        self.tab == Tab::Snoozed
    }

    /// The Following tab, when it is on screen.
    fn following(&self) -> Option<&Following> {
        self.followed
            .as_ref()
            .filter(|_| self.tab == Tab::Following)
    }

    fn following_mut(&mut self) -> Option<&mut Following> {
        self.followed
            .as_mut()
            .filter(|_| self.tab == Tab::Following)
    }

    /// The Shipped tab, when it is on screen (NEX-440).
    fn shipping(&self) -> Option<&Shipped> {
        (self.tab == Tab::Shipped).then_some(&self.shipped)
    }

    fn shipping_mut(&mut self) -> Option<&mut Shipped> {
        (self.tab == Tab::Shipped).then_some(&mut self.shipped)
    }

    /// What the Shipped tab asks the session for.
    fn ask_shipped(&self, sync: bool) -> Command {
        Command::Shipped {
            days: self.shipped.days(),
            sync,
        }
    }

    /// The `/` text of the tab on screen, and whether it has the keys.
    fn filter_text(&self) -> &str {
        if let Some(sh) = self.shipping() {
            return sh.query().map_or("", FilterLine::text);
        }
        match self.following() {
            Some(f) => f.query().map_or("", FilterLine::text),
            None => self.query.as_ref().map_or("", FilterLine::text),
        }
    }

    fn editing(&self) -> bool {
        if let Some(sh) = self.shipping() {
            return sh.query().is_some_and(FilterLine::editing);
        }
        match self.following() {
            Some(f) => f.query().is_some_and(FilterLine::editing),
            None => self.query.as_ref().is_some_and(FilterLine::editing),
        }
    }

    /// The tab beside the one on screen, of those that are there.
    fn beside(&self, next: bool) -> Tab {
        let n = if self.followed.is_some() { 4 } else { 2 };
        let at = self.tab as usize;
        Tab::ALL[(at + if next { 1 } else { n - 1 }) % n]
    }

    /// A key of the Following tab; `None`: it is the same in each tab.
    fn run_following(&mut self, index: usize, code: KeyCode) -> Option<Action> {
        let f = self.followed.as_mut()?;
        match index {
            MOVE | ENDS | PAGE => f.moves(code),
            FILTER => f.filter(),
            CLEAR => f.clear(),
            _ => return self.run_followed_row(index),
        }
        Some(Action::Consumed)
    }

    /// A key of the Shipped tab (NEX-440); `None`: it is the same in each
    /// tab.
    fn run_shipped(&mut self, index: usize, code: KeyCode) -> Option<Action> {
        let sh = self.shipping_mut()?;
        match index {
            MOVE | ENDS | PAGE => sh.moves(code),
            FILTER => sh.filter(),
            CLEAR => sh.clear(),
            SYNC => return Some(Action::Send(self.ask_shipped(true))),
            OPEN => return Some(sh.subject().pr?.open(Goal::Pr)),
            BROWSE => return Some(Action::Send(Command::Browse(sh.page()?))),
            _ => return None,
        }
        Some(Action::Consumed)
    }

    /// A key of the chosen row of the Following tab.
    fn run_followed_row(&mut self, index: usize) -> Option<Action> {
        let f = self.followed.as_ref()?;
        let row = f.chosen()?;
        Some(match index {
            OPEN => match &row.what {
                What::Pr(..) => f.subject().pr?.open(Goal::Pr),
                What::Issue(id, issue) => Action::OpenIssue(
                    Box::new(gic_core::grammar::IssueTarget::Id(id.clone())),
                    issue.clone(),
                ),
            },
            BROWSE => Action::Send(Command::Browse(following::page(row))),
            DIFF | CHECKS | XRAY => {
                self.note = following::no_fix(row).map(super::status::Message::info);
                Action::Consumed
            }
            _ => return None,
        })
    }

    fn go_to_tab(&mut self, tab: Tab) {
        if tab == self.tab {
            return;
        }
        let under = super::rows::under(self.query.as_ref().map(FilterLine::text), &self.scope);
        self.places.leave(self.tab, self.list.park(), under.clone());
        self.tab = tab;
        self.list = Rows::default();
        let mut gone = Gone::Place;
        if let Some((place, g)) = self.places.back(&tab, &under) {
            self.list.restore(place);
            gone = g;
        }
        self.refilter(gone);
    }

    /// The tab's rows in the scope (NEX-321), before the `/` filter.
    fn tab_held(&self) -> usize {
        if self.snoozed() {
            self.held.1
        } else {
            self.held.0
        }
    }

    /// `2 more wait on you outside scope work · S changes the scope`:
    /// what the scope hides is never silent (NEX-321).
    fn outside_line(&self, cols: usize, t: &crate::theme::Theme) -> Option<Line<'static>> {
        let n = self.outside;
        let hidden = self.scope.scope().filter(|_| n > 0).map(|s| {
            let label = clean(s.label());
            if self.snoozed() {
                format!("{n} more snoozed outside scope {label}")
            } else {
                let wait = if n == 1 { "waits" } else { "wait" };
                format!("{n} more {wait} on you outside scope {label}")
            }
        });
        let scope = match self.query.as_ref().map(FilterLine::applied) {
            Some(f) => self.scope.under(f),
            None => self.scope.scope(),
        };
        super::scope_line("   ", hidden, scope, People::PRS, cols, t)
    }

    /// The tab's rows that pass the filter.
    fn rows(&self) -> Vec<&NextRow> {
        let all = self.tab_rows();
        self.passing.iter().filter_map(|&i| all.get(i)).collect()
    }

    /// The PR row the cursor is on; `None` on an issue row.
    fn chosen(&self) -> Option<&NextRow> {
        self.row(self.here_row()?)
    }

    /// Apply the `/` filter to the tab's rows (NEX-159); the cursor keeps
    /// its row when it passes, else `gone` says.
    fn refilter(&mut self, gone: Gone) {
        let filter = self.query.as_ref().map(FilterLine::applied);
        let now = self.now_ms.get();
        // The scope under the `/` filter (NEX-321).
        let scope = match filter {
            Some(f) => self.scope.under(f),
            None => self.scope.scope(),
        };
        let held = |r: &NextRow| scope.is_none_or(|s| s.holds_pr(&r.pr));
        let mut outside = 0;
        self.passing = self
            .tab_rows()
            .iter()
            .enumerate()
            .filter(|(_, r)| filter.is_none_or(|f| f.matches(r, now)))
            .filter(|(_, r)| {
                let held = held(r);
                outside += usize::from(!held);
                held
            })
            .map(|(i, _)| i)
            .collect();
        // YOUR ISSUES (NEX-426): the same filter, read as the issues
        // view reads an issue, and the same scope.
        let issue_filter = filter.map(|f| f.cast::<IssueRow>());
        // An issue gives its place to the PRs' rows that say its work
        // (NEX-458) only while each of them is there, on either tab: held
        // by the scope, and passed by the filter.
        let any_covered = (self.shown.iter())
            .flat_map(|s| s.queue.issues.iter().chain(&s.snoozed_issues))
            .any(|r| r.covered);
        let prs = |keep: &dyn Fn(&NextRow) -> bool| -> HashSet<(u64, u64)> {
            (self.shown.iter().filter(|_| any_covered))
                .flat_map(|s| s.queue.rows.iter().chain(&s.snoozed))
                .filter(|r| keep(r))
                .map(pr_key)
                .collect()
        };
        let there = prs(&held);
        let hit = prs(&|r| filter.is_none_or(|f| f.matches(r, now)));
        let said = |r: &IssueRow, by: &[&HashSet<(u64, u64)>]| {
            r.covered
                && (r.fixes.iter())
                    .all(|f| by.iter().all(|s| s.contains(&(f.repo_db_id, f.number))))
        };
        let in_scope = |r: &IssueRow| scope.is_none_or(|s| s.holds_issue(&r.issue));
        let held_issue = |r: &IssueRow| in_scope(r) && !said(r, &[&there]);
        self.issue_passing = self
            .tab_issues()
            .iter()
            .enumerate()
            .filter(|(_, r)| issue_filter.as_ref().is_none_or(|f| f.matches(r, now)))
            .filter(|(_, r)| {
                let held = in_scope(r);
                // PRs that pass the filter are counted by themselves.
                outside += usize::from(!held && !said(r, &[&hit]));
                held && !said(r, &[&there, &hit])
            })
            .map(|(i, _)| i)
            .collect();
        self.outside = outside;
        // The columns fit the tab's rows under the scope, not what `/`
        // or a fold shows of them (#643).
        let scoped = scope.is_some();
        if self.measured != Some((self.tab, scoped)) {
            let widest = Widest::of(
                self.tab_rows().iter().filter(|r| held(r)),
                self.tab_issues().iter().filter(|r| held_issue(r)),
                self.me.as_deref(),
            );
            self.widest = widest;
            self.measured = Some((self.tab, scoped));
        }
        // The issues that only the filter brings back count too: no more
        // rows than their total.
        let back = (self.issue_passing.iter())
            .filter(|&&i| !held_issue(&self.tab_issues()[i]))
            .count();
        let mut counts = self.shown.as_ref().map_or((0, 0), |s| {
            (
                s.queue.rows.iter().filter(|r| held(r)).count()
                    + s.queue.issues.iter().filter(|r| held_issue(r)).count(),
                s.snoozed.iter().filter(|r| held(r)).count()
                    + s.snoozed_issues.iter().filter(|r| held_issue(r)).count(),
            )
        });
        if self.snoozed() {
            counts.1 += back;
        } else {
            counts.0 += back;
        }
        self.held = counts;
        // The rows in their lanes (NEX-261), the stale last; core's
        // order within each (NEX-341).
        let mut passing = std::mem::take(&mut self.passing);
        let all = self.tab_rows();
        passing.sort_by_key(|&i| (all[i].lane(), all[i].stale));
        // The queue's stale requests fold into one line until `l`.
        let stale = if self.snoozed() {
            0
        } else {
            passing.iter().filter(|&&i| all[i].stale).count()
        };
        let fold = !self.snoozed() && !self.unfolded;
        let folded: Vec<usize> = passing
            .iter()
            .copied()
            .filter(|&i| fold && all[i].stale)
            .collect();
        passing.retain(|&i| !(fold && all[i].stale));
        let issues = self.tab_issues();
        let fix = |r: &IssueRow| crate::subject::Subject::of_issue(&r.issue).pr.is_some();
        let any_fix = self.issue_passing.iter().any(|&i| fix(&issues[i]));
        self.any_fix = any_fix;
        self.passing = passing;
        self.folded = folded;
        self.stale = stale;
        // A PR that leaves takes its group lines with it: from one of them,
        // the place is its row's (review of #701).
        let row = match self.here() {
            Some(Place::Group(_, g)) => self.list.at().saturating_sub(g + 1),
            _ => self.list.at(),
        };
        self.layout = places(&self.rows(), self.folded.len(), self.issue_passing.len());
        if self
            .list
            .key()
            .is_some_and(|pick| self.find(pick).is_none())
        {
            self.list.put(Some(row), None);
        }
        let kind = |i: usize| self.layout[i].row_kind();
        let at = self
            .list
            .placed(gone, self.layout.len(), kind, |pick| self.find(pick));
        // With nothing chosen yet that is the first row shown, as `g`: the
        // lanes are in the order of priority (founder, 2026-11-25).
        self.go(at);
    }

    /// A step of the `/` filter (NEX-159).
    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        match step {
            filter_line::Step::Changed => self.refilter(Gone::First),
            filter_line::Step::Cleared => {
                self.query = None;
                self.refilter(Gone::Place);
            }
            // The arrows in the filter move by rows: off a group's line.
            filter_line::Step::Move(code) => {
                if let Some(Place::Group(k, _)) = self.here() {
                    let line = self.layout.iter().position(|p| *p == Place::Row(k));
                    self.go(line);
                }
                self.move_by(code, true);
            }
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    /// Why it is here, as parts with their tone: a PR that waits on my
    /// review says its gates in place of "review requested" (NEX-261,
    /// round 3 mockup 2); the lane already says that it waits on me.
    fn why(row: &NextRow) -> Vec<(String, Tone)> {
        use gic_core::next::Gate;
        // The head moved since I opened its diff (NEX-261, founder
        // 2026-11-02): after the gates, in the tone of what is new.
        let looked = (row.changed_since_looked() == Some(true))
            .then(|| ("changed since you looked".to_owned(), Tone::New));
        if row.gates.is_empty() {
            let mut out = vec![(Self::reason_words(row, &row.reasons), Tone::Lane)];
            out.extend(looked);
            return out;
        }
        let mut out: Vec<(String, Tone)> = row
            .gates
            .iter()
            .map(|g| match *g {
                Gate::WorkflowsWaiting(n) => (
                    format!(
                        "{} wait{} for approval",
                        crate::components::status::count(n, "workflow", "workflows"),
                        if n == 1 { "s" } else { "" }
                    ),
                    Tone::Warn,
                ),
                Gate::ApprovedByBotsOnly => ("approved by bots only".to_owned(), Tone::Warn),
                Gate::Dismissed(d) => (
                    format!(
                        "your {} {}",
                        if d.was_approval == Some(true) {
                            "approval"
                        } else {
                            "review"
                        },
                        if d.by_push == Some(true) {
                            "dismissed by a push"
                        } else {
                            "was dismissed"
                        }
                    ),
                    Tone::Lane,
                ),
                Gate::ReReviewAsked => (RE_REVIEW_ASKED.to_owned(), Tone::Lane),
                // As the PR view says it (NEX-38), in its tone (NEX-231).
                Gate::ForcePushedSince { times, more } => (
                    format!(
                        "force-pushed {} since your review",
                        if more {
                            format!("{times}+ times")
                        } else {
                            crate::components::status::count(times, "time", "times")
                        }
                    ),
                    Tone::Notable,
                ),
                Gate::CommitsSince(n) => (
                    format!(
                        "{} since your review",
                        crate::components::status::count(n, "commit", "commits")
                    ),
                    Tone::Lane,
                ),
            })
            .collect();
        out.extend(looked);
        // A gate that says what changed stands for the head's re-review;
        // another reason keeps its words.
        let says_change = row.gates.iter().any(|g| {
            matches!(
                g,
                Gate::ReReviewAsked
                    | Gate::Dismissed(_)
                    | Gate::ForcePushedSince { .. }
                    | Gate::CommitsSince(_)
            )
        });
        for r in &row.reasons {
            match r {
                Reason::ReviewRequested => {}
                Reason::ReReview if says_change => {}
                _ => out.push((Self::reason_words(row, std::slice::from_ref(r)), Tone::Lane)),
            }
        }
        out
    }

    /// The preview's top block (founder, 2026-11-05): why the row is
    /// next, from the row, at `cols`. Below it, the row's PR.
    fn preview_top(
        &self,
        row: &NextRow,
        ctx: &Ctx<'_>,
        widths: super::preview::Cols,
    ) -> super::preview::Top {
        use super::preview::fact;
        let cols = widths.fact;
        let t = ctx.theme;
        let now = ctx.now_ms;
        let lane = row.lane();
        let mut lines = super::preview::ref_line(&row.pr, ctx, widths.whole);
        lines.push(Line::raw(""));
        let lane_style = lane_style(row, t);
        let mut why: Vec<Span<'static>> = Vec::new();
        for (i, (text, tone)) in Self::why(row).into_iter().enumerate() {
            if i > 0 {
                why.push(Span::styled(" · ", t.faint));
            }
            let style = match tone {
                Tone::Lane => lane_style,
                Tone::Warn => t.warn,
                Tone::Notable => t.notable,
                Tone::New => t.new,
                Tone::Alert => t.alert,
            };
            why.push(Span::styled(clean(&text), style));
        }
        lines.extend(fact("Why", why, cols, t));
        // The issue it closes that waits on me for this PR (NEX-458).
        for issue in (self.shown.iter()).flat_map(|s| s.issues_of(&row.pr.id)) {
            let r = &issue.issue.record;
            // `#1` alone is an issue of the PR's repo.
            let of = if r.repo.db_id == row.pr.id.repo_db_id {
                String::new()
            } else {
                clean(&r.repo.full_name)
            };
            let words = vec![
                Span::styled(format!("{of}#{} ", r.number), t.muted),
                Span::styled(clean(&r.title), t.body),
                Span::styled(" · assigned to you", t.muted),
            ];
            lines.extend(fact("Fixes", words, cols, t));
        }
        let mut waits = Vec::new();
        // NEX-343: how long the oldest reply waits on me.
        if let Some(w) = row.replies() {
            waits.push(format!(
                "oldest reply {}",
                crate::format::ago(now, w.since_ms)
            ));
        }
        // NEX-372: since when a word asks me.
        if let Some(a) = row.asked() {
            waits.push(format!("asked you {}", crate::format::ago(now, a.first_ms)));
        }
        let mut queue = Vec::new();
        if !widths.two() {
            queue.push(lane_name(lane).to_lowercase());
            if let Some(at) = row.asked_at_ms() {
                queue.push(format!("your review asked {}", crate::format::ago(now, at)));
            }
        }
        // Below the rows the lane's head is in sight, and WAIT says how
        // long my review waits: only the other waits show (#642).
        let label = if widths.two() { "Waits" } else { "Lane" };
        queue.extend(waits);
        if !queue.is_empty() {
            let text = Span::styled(queue.join(" · "), t.muted);
            lines.extend(fact(label, vec![text], cols, t));
        }
        if self.snoozed() {
            let until = match row.off_mark.flatten() {
                Some(_) => {
                    "until it is off track for another reason, or head, CI or review change · z wakes it"
                }
                None => {
                    "until head, CI or review change, a new reply, ask or unsent review · z wakes it"
                }
            };
            lines.extend(fact("Snoozed", vec![Span::styled(until, t.muted)], cols, t));
        }
        // The last sync of its search did not see it (NEX-140).
        if let Some(at) = row.not_seen_since_ms {
            lines.extend(fact(
                "Seen",
                vec![Span::styled(
                    format!(
                        "not by the last sync; last seen {}, its reason may be gone",
                        crate::format::ago(now, at)
                    ),
                    t.warn,
                )],
                cols,
                t,
            ));
        }
        // Merge facts older than a refresh (NEX-126), or threads
        // (NEX-343).
        if let Some(at) = row.old_facts(now) {
            // Only threads, words or my unsent review behind it: no merge
            // reason, and replies, a word that asks me (NEX-372) or the
            // review (#676).
            let merge =
                (row.replies().is_none() && row.asked().is_none() && row.unsent().is_none())
                    || row.reasons.iter().any(|r| {
                        matches!(
                            r,
                            Reason::Blocked(_) | Reason::InMergeQueue(_) | Reason::ReadyToMerge
                        )
                    });
            // A followed PR off track has its standing's age (NEX-438).
            let off = (row.reasons.iter()).all(|r| matches!(r, Reason::OffTrack(_)));
            lines.extend(fact(
                "Facts",
                vec![Span::styled(
                    format!(
                        "read {}: {} may have changed",
                        crate::format::ago(now, at),
                        if off {
                            "where it stands"
                        } else if merge {
                            "the merge state"
                        } else if row.replies().is_some() {
                            "its threads"
                        } else if row.asked().is_some() {
                            "its comments"
                        } else {
                            "your unsent review"
                        }
                    ),
                    t.warn,
                )],
                cols,
                t,
            ));
        }
        if row.new_activity() {
            lines.extend(fact(
                "New",
                vec![Span::styled("activity you have not read", t.new)],
                cols,
                t,
            ));
        }
        // NEX-261: what changed since I opened its diff.
        if let Some(looked) = &row.looked {
            let mut spans = vec![Span::styled(
                format!(
                    "you opened its diff {}",
                    crate::format::ago(now, looked.at_ms)
                ),
                t.muted,
            )];
            if row.changed_since_looked() == Some(true) {
                spans.push(Span::styled(" · changed since · i shows what", t.new));
            }
            lines.extend(fact("Looked", spans, cols, t));
        }
        super::preview::Top {
            title: None,
            lines,
            size: None,
            size_later: false,
        }
    }

    /// `why`'s width, with ` · ` between its parts.
    fn why_width(row: &NextRow) -> usize {
        Self::parts_width(&Self::why(row))
    }

    /// WHY in `cols` cells. Where it does not fit, `re-review asked` goes
    /// first when another part says more, then the words get shorter: at
    /// 80 columns the row said only `re-review asked · ⋯`.
    fn why_in(row: &NextRow, cols: usize) -> Vec<(String, Tone)> {
        let mut parts = Self::why(row);
        if Self::parts_width(&parts) <= cols {
            return parts;
        }
        if parts.len() > 1 && parts[0].0 == RE_REVIEW_ASKED {
            parts.remove(0);
        }
        if Self::parts_width(&parts) > cols {
            for (text, _) in &mut parts {
                *text = text
                    .replace(" waits on you", " waits")
                    .replace(" wait on you", " wait")
                    .replace(" since your review", " since")
                    .replace("changes requested, pushed since", "pushed since review")
                    .replace("changes requested, asked again", "review asked again")
                    // The short words of the standing (`follow::words`).
                    .replace("main is red since it landed", "main red since")
                    .replace("its CI on main fails", "main CI fails");
            }
        }
        parts
    }

    fn parts_width(parts: &[(String, Tone)]) -> usize {
        parts.iter().map(|(p, _)| width(p)).sum::<usize>() + 3 * parts.len().saturating_sub(1)
    }

    /// These reasons of `row` in words: `review requested`, `blocked:
    /// conflicts`; a followed PR off track in the words of its standing.
    fn reason_words(row: &NextRow, reasons: &[Reason]) -> String {
        let blocker = |b: &Blocker| match b {
            Blocker::Draft => "draft",
            Blocker::Conflicts => "conflicts",
            Blocker::BehindBase => "behind base",
            Blocker::RequiredChecksFailing(_) => "required checks fail",
            Blocker::RequiredChecksMissing(_) => "required checks missing",
            Blocker::ThreadsUnresolved(_) => "threads open",
            Blocker::Unexplained => "reason unknown",
            _ => "waits",
        };
        reasons
            .iter()
            .map(|r| match r {
                Reason::ReviewRequested => "review requested".to_owned(),
                Reason::ReReview => "re-review".to_owned(),
                Reason::ChangesRequestedOnMine => match row.approvals.after_request {
                    Some(after) => format!("{CHANGES_REQUESTED}, {}", after.words()),
                    None => CHANGES_REQUESTED.to_owned(),
                },
                Reason::CiFailedOnMine => "CI failing".to_owned(),
                Reason::Blocked(b) => format!(
                    "blocked: {}",
                    b.iter().map(blocker).collect::<Vec<_>>().join(", ")
                ),
                Reason::InMergeQueue(q) => format!("in merge queue #{}", q.position),
                Reason::ReadyToMerge => "ready to merge".to_owned(),
                Reason::Replies(w) => replies_words(*w),
                Reason::Asked(a) => asked_words(a),
                // As the PR view says it (#676).
                Reason::Unsent(p) => format!(
                    "your unsent review · {}",
                    match p.comments {
                        0 => "no comments".to_owned(),
                        n => crate::components::status::count(n, "comment", "comments"),
                    }
                ),
                // As Following says it (NEX-438).
                Reason::OffTrack(_) => (row.standing.as_ref())
                    .map_or_else(|| "off track".to_owned(), super::follow::long),
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// One row, as round 3 mockup 2 (NEX-261): the cursor, CI and
    /// review, the PR, the title with its tags, why it is here, who wrote
    /// it (wide screens), and its age.
    fn row_line(
        row: &NextRow,
        c: Columns,
        w: &Widest,
        chosen: bool,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let t = ctx.theme;
        let ell = t.icons.ellipsis;
        let dim = |s: Style| {
            if row.not_seen_since_ms.is_some() {
                t.muted
            } else {
                s
            }
        };
        let why_style = lane_style(row, t);
        let details = row.pr.details.as_ref();
        // No checks on an old head may be expired history: unknown (NEX-75).
        let (ci, ci_style) = t.ci(details.and_then(|d| match d.ci(ctx.now_ms) {
            gic_core::ci::CiNow::Known(state) => Some(state),
            gic_core::ci::CiNow::Unknown(_) => None,
        }));
        let (rv, rv_style) = t.review(details.map_or(ReviewNow::Unknown, |d| d.review_now()));
        // NEX-248: GitHub's approved stays; a mark says no person approved.
        let (by, by_style) = if details.is_some_and(|d| d.approved_by_bots_alone()) {
            (t.icons.by_bots, t.notable)
        } else {
            (" ", Style::new())
        };
        // The last sync of its search did not see it: its reason may be
        // gone. Dim, with how long ago a sync saw it, as in the list
        // (NEX-91, NEX-140).
        let mut tag = match row.not_seen_since_ms {
            Some(at) => format!("[not seen {}] ", crate::format::age(ctx.now_ms, at)),
            None => String::new(),
        };
        // A draft says so, as in the list (NEX-341).
        if row.pr.is_draft {
            tag.push_str("[draft] ");
        }
        // GitHub says the user has not read its latest activity (NEX-119):
        // a tag before the title, as `[draft]` in the list.
        if row.new_activity() {
            tag.push_str("[new activity] ");
        }
        // What approved the head (#672, doc 68 bet 3): a tag, so that it
        // stays at 80 columns, as `[re-review]` in the list.
        for m in row.approval_marks() {
            tag.push_str(&format!("[{}] ", m.words()));
        }
        // `fit` pads to its width: cut the tags only when they do not fit.
        let tag = if width(&tag) > c.title {
            fit(&tag, c.title, ell)
        } else {
            tag
        };
        let title = fit(&row.pr.title, c.title.saturating_sub(width(&tag)), ell);
        let (age, old) = wait_of(row, ctx.now_ms);
        // Old facts keep their warning on a dim row.
        let age_style = if old { t.warn } else { dim(t.muted) };
        // The cursor in the first cell, as in the list (NEX-288).
        let cursor = if chosen { t.icons.cursor } else { " " };
        let mut spans = vec![
            Span::styled(cursor, t.accent),
            Span::raw(" "),
            Span::styled(ci, dim(ci_style)),
            Span::raw(" "),
            Span::styled(rv, dim(rv_style)),
            Span::styled(by, dim(by_style)),
            Span::raw(" "),
            Span::styled(fit(&pr_text(row, w, c.pr, ell), c.pr, ell), dim(t.muted)),
            Span::raw("  "),
        ];
        // NEX-438, #962: every row's path; the star on a followed row, as
        // the set says, and a muted row's blank. Dim on a dim row.
        if c.star {
            let mark = super::follow::queue_mark(
                ctx.follows.and_then(|f| f.prs.get(&row.pr.id)),
                row.standing.as_ref(),
                true,
                ctx.now_ms,
                t,
            );
            spans.extend(
                mark.into_iter()
                    .map(|s| Span::styled(s.content, dim(s.style))),
            );
        }
        // Quieter than the title, which can say the same words; a dim row's
        // title is as quiet.
        let tag_look = match row.not_seen_since_ms {
            Some(_) => t.muted_tag(),
            None => t.tag(t.muted),
        };
        spans.extend([
            Span::styled(tag, tag_look),
            Span::styled(title, dim(Style::default())),
            Span::raw(if c.why > 0 { "  " } else { "" }),
        ]);
        // The parts, ` · ` between them, cut to the column and padded.
        let mut why: Vec<Span<'static>> = Vec::new();
        for (i, (text, tone)) in Self::why_in(row, c.why).into_iter().enumerate() {
            if i > 0 {
                why.push(Span::styled(" · ", dim(t.faint)));
            }
            let style = match tone {
                Tone::Lane => why_style,
                Tone::Warn => t.warn,
                Tone::Notable => t.notable,
                Tone::New => t.new,
                Tone::Alert => t.alert,
            };
            why.push(Span::styled(clean(&text), dim(style)));
        }
        let why = crate::components::status::fit_line(Line::from(why), c.why, ell);
        let pad = c.why.saturating_sub(super::text::line_width(&why));
        spans.extend(why.spans);
        spans.push(Span::raw(" ".repeat(pad)));
        if c.who > 0 {
            spans.push(Span::raw("  "));
            let (login, kind) = (row.pr.author_login.as_deref(), row.pr.author_kind);
            for s in super::text::author_cell(login, kind, ctx.me, c.who, t) {
                spans.push(Span::styled(s.content, dim(s.style)));
            }
        }
        if c.age > 0 {
            spans.push(Span::styled(format!("  {age:>w$}", w = c.age), age_style));
        }
        Line::from(spans)
    }

    /// One row of YOUR ISSUES (NEX-426): the cursor, the issue's S and
    /// FIX glyphs as the issues view's Flow row, its ref, title, why it
    /// is here, who reported it (wide screens) and its age.
    fn issue_line(
        row: &IssueRow,
        c: Columns,
        w: &Widest,
        chosen: bool,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let t = ctx.theme;
        let ell = t.icons.ellipsis;
        let r = &row.issue.record;
        let (s, s_style) = super::issues::standing_glyph(row.issue.standing(), t);
        let (f, f_style) = super::issues::fix_cell(&row.issue, t);
        let cursor = if chosen { t.icons.cursor } else { " " };
        let mut spans = vec![
            Span::styled(cursor, t.accent),
            Span::raw(" "),
            Span::styled(s, s_style),
            Span::raw(" "),
            Span::styled(f, f_style),
            Span::raw("  "),
            Span::styled(fit(&issue_text(row, w, c.pr, ell), c.pr, ell), t.muted),
            Span::raw("  "),
        ];
        if c.star {
            let standing = row.standing.as_ref();
            spans.extend(super::follow::queue_mark(
                ctx.follows.and_then(|f| f.issues.get(&row.issue.id)),
                standing,
                gic_core::followed::issue_has_path(standing, &row.issue),
                ctx.now_ms,
                t,
            ));
        }
        spans.extend([
            Span::styled(fit(&clean(&r.title), c.title, ell), Style::default()),
            Span::raw(if c.why > 0 { "  " } else { "" }),
        ]);
        let mut why: Vec<Span<'static>> = Vec::new();
        for (i, (text, tone)) in issue_why(row).into_iter().enumerate() {
            if i > 0 {
                why.push(Span::styled(" · ", t.faint));
            }
            let style = match tone {
                Tone::Alert => t.alert,
                _ => t.body,
            };
            why.push(Span::styled(text, style));
        }
        let why = crate::components::status::fit_line(Line::from(why), c.why, ell);
        let pad = c.why.saturating_sub(super::text::line_width(&why));
        spans.extend(why.spans);
        spans.push(Span::raw(" ".repeat(pad)));
        if c.who > 0 {
            spans.push(Span::raw("  "));
            let (login, kind) = (r.author_login.as_deref(), r.author_kind);
            spans.extend(super::text::author_cell(login, kind, ctx.me, c.who, t));
        }
        let age = issue_wait(row, ctx.now_ms);
        if c.age > 0 {
            spans.push(Span::styled(format!("  {age:>w$}", w = c.age), t.muted));
        }
        Line::from(spans)
    }

    /// The preview's top block for an issue row (NEX-426): the ref line,
    /// why it is here, its lane, and the issue's Fix and Ship from the
    /// row, as the issues view's preview says them. No read: the issue
    /// view (Enter) has the rest.
    fn issue_preview_top(
        &self,
        row: &IssueRow,
        ctx: &Ctx<'_>,
        widths: super::preview::Cols,
    ) -> super::preview::Top {
        use super::preview::fact;
        let cols = widths.fact;
        let t = ctx.theme;
        let r = &row.issue.record;
        let mut parts = vec![
            format!("{}#{}", clean(&r.repo.full_name), r.number),
            super::text::author(r.author_login.as_deref(), r.author_kind, ctx.me),
            row.issue.standing().words().to_owned(),
        ];
        if let Some(Some(kind)) = &r.issue_type {
            parts.push(clean(kind));
        }
        let mut lines =
            super::preview::padded(&Line::styled(parts.join(" · "), t.muted), widths.whole);
        lines.push(Line::raw(""));
        let mut why: Vec<Span<'static>> = Vec::new();
        for (i, (text, tone)) in issue_why(row).into_iter().enumerate() {
            if i > 0 {
                why.push(Span::styled(" · ", t.faint));
            }
            let style = match tone {
                Tone::Alert => t.alert,
                _ => t.body,
            };
            why.push(Span::styled(text, style));
        }
        lines.extend(fact("Why", why, cols, t));
        let mut lane = Vec::new();
        if !widths.two() {
            lane.push(lane_name(Lane::YourIssues).to_lowercase());
        }
        // As its WAIT (NEX-441).
        lane.push(row.wait_words(ctx.now_ms));
        let label = if widths.two() { "Waits" } else { "Lane" };
        if !lane.is_empty() {
            let text = Span::styled(lane.join(" · "), t.muted);
            lines.extend(fact(label, vec![text], cols, t));
        }
        if self.snoozed() {
            lines.extend(fact(
                "Snoozed",
                vec![Span::styled(
                    "until a fix needs you anew or someone asks you again · z wakes it",
                    t.muted,
                )],
                cols,
                t,
            ));
        }
        lines.extend(super::issues::fix_facts(&row.issue, ctx, cols));
        if let Some(ship) = super::issues::ship_words(&row.issue, t) {
            lines.extend(fact("Ship", ship, cols, t));
        }
        if !widths.two() {
            let words = issue_age_words(row, ctx.now_ms);
            let words = words.strip_prefix("updated ").unwrap_or(&words).to_owned();
            lines.extend(fact("Updated", vec![Span::styled(words, t.muted)], cols, t));
        }
        super::preview::Top {
            title: Some(clean(&r.title)),
            lines,
            size: None,
            size_later: false,
        }
    }

    /// A group's line under its row (NEX-261, founder 2026-11-02): how
    /// many open PRs close the issue, and how many are by bots when that
    /// is known. The glyph sits under the row's PR column.
    fn group_line(
        issue: &Issue,
        row: &NextRow,
        chosen: bool,
        cols: usize,
        t: &crate::theme::Theme,
    ) -> Line<'static> {
        let cursor = if chosen { t.icons.cursor } else { " " };
        let n = issue.prs.len();
        let more = if issue.more { "+" } else { "" };
        let at = if issue.repo == row.pr.pr_ref.full_name {
            format!("#{}", issue.number)
        } else {
            format!("{}#{}", clean(&issue.repo), issue.number)
        };
        let mut text = format!("{n}{more} open PRs link issue {at}");
        if let Some(bots) = issue.bots().filter(|b| *b > 0) {
            text.push_str(&format!(" · {bots} by bots"));
        }
        let room = cols.saturating_sub(7 + width(t.icons.same_issue) + 1);
        Line::from(vec![
            Span::styled(cursor, t.accent),
            Span::raw("      "),
            Span::styled(t.icons.same_issue, t.accent),
            Span::raw(" "),
            Span::styled(fit(&text, room, t.icons.ellipsis), t.muted),
        ])
    }

    /// A group's popup: each open PR with its CI and review, who wrote
    /// it and when it was opened. The row's own PR says so.
    fn render_popup(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, p: &GroupPopup) {
        use ratatui::widgets::Clear;
        let t = ctx.theme;
        let ell = t.icons.ellipsis;
        let width_all = area.width.saturating_sub(4).min(100);
        let inner = usize::from(width_all.saturating_sub(2));
        let refs: Vec<String> = p
            .issue
            .prs
            .iter()
            .map(|pr| clean(&format!("{}#{}", pr.repo, pr.number)))
            .collect();
        let ref_w = refs.iter().map(|r| width(r)).max().unwrap_or(0).min(30);
        let who_w = p
            .issue
            .prs
            .iter()
            .map(|pr| columns::author_width(pr.author.as_deref(), pr.author_kind, ctx.me))
            .max()
            .unwrap_or(0)
            .min(20);
        let age_w = 4;
        // The glyphs, and the gaps between the columns.
        let title_w = inner.saturating_sub(12 + ref_w + who_w + age_w);
        let rows: Vec<Line<'static>> = p
            .issue
            .prs
            .iter()
            .zip(&refs)
            .map(|(pr, r)| {
                let (ci, ci_style) = t.ci(match pr.ci_now(ctx.now_ms) {
                    gic_core::ci::CiNow::Known(state) => Some(state),
                    gic_core::ci::CiNow::Unknown(_) => None,
                });
                let (rv, rv_style) = match pr.review {
                    None => (t.icons.unknown, t.muted),
                    Some(None) => (t.icons.none, t.muted),
                    Some(Some(d)) => t.review(ReviewNow::Decision(d)),
                };
                let this = pr.repo == p.from.0 && pr.number == p.from.1;
                let mut tag = String::new();
                if this {
                    tag.push_str("[this PR] ");
                }
                if pr.draft {
                    tag.push_str("[draft] ");
                }
                let title = fit(&format!("{tag}{}", clean(&pr.title)), title_w, ell);
                let age = crate::format::age(ctx.now_ms, pr.created_at_ms);
                let mut spans = vec![
                    Span::raw(" "),
                    Span::styled(ci, ci_style),
                    Span::raw(" "),
                    Span::styled(rv, rv_style),
                    Span::raw("  "),
                    Span::styled(fit(r, ref_w, ell), t.muted),
                    Span::raw("  "),
                ];
                let (own, look) = if this {
                    (t.muted_tag(), t.muted)
                } else {
                    (t.tag(t.muted), Style::default())
                };
                spans.extend(super::text::tagged(&title, &tag, own, look));
                spans.push(Span::raw("  "));
                let (login, kind) = (pr.author.as_deref(), pr.author_kind);
                spans.extend(super::text::author_cell(login, kind, ctx.me, who_w, t));
                spans.push(Span::styled(format!("  {age:>age_w$}"), t.muted));
                Line::from(spans)
            })
            .collect();
        let issue = format!("{}#{}", clean(&p.issue.repo), p.issue.number);
        let more = if p.issue.more { "+" } else { "" };
        let title = format!(
            "{}{more} open PRs link {issue} · read {} ago",
            p.issue.prs.len(),
            crate::format::age(ctx.now_ms, p.read_at_ms)
        );
        let height = u16::try_from(rows.len().min(12) + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let rect = super::popup::centred(area, width_all, height);
        let chosen = p.choice.of(rows.len()).unwrap_or(0);
        let skip = super::popup::skip_to(chosen, usize::from(height.saturating_sub(2)));
        let lines: Vec<Line<'static>> = rows
            .into_iter()
            .enumerate()
            .skip(skip)
            .map(|(i, l)| {
                if i == chosen {
                    super::popup::with_cursor(l, t).style(t.selected)
                } else {
                    l
                }
            })
            .collect();
        super::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(
                &title,
                &[
                    ("j/k", "move"),
                    ("g/G", "ends"),
                    ("enter", "open"),
                    ("esc/q", "close"),
                ],
            )),
            rect,
        );
    }

    /// The column heads, faint, over the rows' columns.
    fn heads(c: Columns, t: &crate::theme::Theme) -> Line<'static> {
        // `fit` cuts a head to its column, so the heads stay over their
        // columns on a narrow screen.
        let ell = t.icons.ellipsis;
        // Over the mark's cells, if any.
        let (mark, w) = if c.star {
            (super::follow::MARK_HEAD, super::follow::MARK_W)
        } else {
            ("", 0)
        };
        let mut text = format!(
            "{:7}{}  {mark:<w$}{}",
            "  C R",
            fit("PR", c.pr, ell),
            fit("TITLE", c.title, ell),
        );
        if c.why > 0 {
            text.push_str(&format!("  {}", fit("WHY IT IS HERE", c.why, ell)));
        }
        if c.who > 0 {
            text.push_str(&format!("  {}", fit("WHO", c.who, ell)));
        }
        if c.age > 0 {
            text.push_str(&format!("  {:>w$}", WAIT, w = c.age));
        }
        Line::styled(text, t.faint)
    }

    /// A lane's head: its name faint, its count (NEX-261), and for
    /// WAITING ON ME how long the oldest known request waits; for
    /// RETURNED TO YOU the oldest reply (NEX-343).
    fn lane_line(
        lane: Lane,
        n: usize,
        oldest: Option<i64>,
        failed: bool,
        now_ms: i64,
        t: &crate::theme::Theme,
    ) -> Line<'static> {
        let count = if lane == Lane::WaitingOnMe {
            t.accent
        } else {
            t.muted
        };
        let mut spans = vec![
            Span::styled(format!("  {}", lane_name(lane)), t.head()),
            Span::styled(format!("  {n}"), count),
        ];
        if let Some(at) =
            oldest.filter(|_| matches!(lane, Lane::WaitingOnMe | Lane::Returned | Lane::YourIssues))
        {
            spans.push(Span::styled(
                format!(" · oldest waits {}", crate::format::age(now_ms, at)),
                t.muted,
            ));
        }
        // YOUR ISSUES: its last read failed, so it may miss issues
        // (review of NEX-426); the header's problem line says why.
        if failed && lane == Lane::YourIssues {
            spans.push(Span::styled(" · last read failed", t.warn));
        }
        Line::from(spans)
    }

    /// The stale requests' line (NEX-341, founder 2026-11-10): how many,
    /// why, and the key that unfolds or folds them.
    fn stale_line(n: usize, folded: bool, cols: usize, t: &crate::theme::Theme) -> Line<'static> {
        let (key, what) = if folded {
            ("l", " shows them")
        } else {
            ("h", " folds them")
        };
        let line = Line::from(vec![
            Span::styled(format!("       stale · {n}"), t.muted),
            Span::styled(" · no activity for 14 days · ", t.faint),
            Span::styled(key, t.key),
            Span::styled(what, t.faint),
        ]);
        crate::components::status::fit_line(line, cols, t.icons.ellipsis)
    }

    /// Fold or unfold the stale requests. The cursor stays on its PR; on a
    /// row that folds, it goes to the row before them (NEX-341).
    fn fold(&mut self, unfold: bool) {
        if unfold == self.unfolded {
            return;
        }
        let rows = self.rows();
        let here = self.here_row();
        let chosen = here.and_then(|k| rows.get(k));
        // On a stale row that folds.
        if let (Some(k), true) = (here, chosen.is_some_and(|r| !unfold && r.stale)) {
            let before = (0..k).rev().find(|k| !rows[*k].stale);
            // No row before them: the row after them, in their place.
            let line = match before {
                Some(k) => self.layout.iter().position(|p| *p == Place::Row(k)),
                None => (self.layout.iter()).position(|p| matches!(p, Place::Stale(..))),
            };
            self.go(line);
        }
        self.unfolded = unfold;
        self.refilter(Gone::Place);
    }

    /// The tabs, as landed's (founder, 2026-11-02): one helper. They count
    /// the rows in the scope (NEX-321).
    fn tabs(&self, t: &crate::theme::Theme) -> Vec<super::tabs::Tab<'static>> {
        let tab = |name, count| super::tabs::Tab {
            name,
            count,
            tone: t.muted,
            short: false,
        };
        // A search that never synced may hold PRs that wait on me: the
        // count is not known, never 0 (NEX-231).
        let read = self.shown.is_some();
        let count = |n: usize, known: bool| match known {
            true => n.to_string(),
            false => t.icons.unknown.to_owned(),
        };
        let queue = count(self.held.0, read && self.unread_searches().0 == 0);
        let mut out = vec![
            tab("Queue", queue),
            tab("Snoozed", count(self.held.1, read)),
        ];
        if let Some(f) = &self.followed {
            let held = f.held();
            out.push(tab("Following", count(held.unwrap_or(0), held.is_some())));
            let held = self.shipped.held();
            out.push(tab("Shipped", count(held.unwrap_or(0), held.is_some())));
        }
        out
    }

    fn header(&self, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        if let Some(sh) = self.shipping() {
            let tabs = self.tabs(t);
            let at = self.tab as usize;
            let mut out = vec![super::tabs::line(t, &tabs, at, sh.more(t), cols)];
            out.extend(sh.header(t));
            // Why the census read failed.
            out.extend(sh.problem().map(|p| super::form::failed(p, t)));
            return out;
        }
        if let Some(f) = self.following() {
            let tabs = self.tabs(t);
            let at = self.tab as usize;
            let mut out = vec![super::tabs::line(t, &tabs, at, f.more(t), cols)];
            // Why the pass failed, and why the last sync did (`r`).
            let why = f.problem().into_iter().chain(self.problem.as_deref());
            out.extend(why.map(|p| super::form::failed(p, t)));
            return out;
        }
        let Some(s) = &self.shown else {
            // Nothing read yet: no count, which would claim 0 PRs.
            let mut out = vec![super::form::waiting(&self.wait, "the queue", ctx)];
            if let Some(p) = &self.problem {
                out.push(super::form::failed(p, t));
            }
            return out;
        };
        let q = &s.queue;
        let (unread, searches) = self.unread_searches();
        let tabs = self.tabs(t);
        let mut spans = Vec::new();
        if self.snoozed() {
            spans.push(Span::raw(" · each comes back when it changes"));
        }
        if !self.snoozed() && unread > 0 {
            spans.push(Span::styled(
                format!(" · {unread} of {searches} searches not read yet"),
                t.warn,
            ));
        }
        // Each PR once, what is not known, and the key when a sync reads
        // it (NEX-342): CI or a review GitHub did not give stays unknown.
        let u = &q.unknown;
        // `r syncs` once, after the last part that it helps.
        let mut syncs_said = false;
        if u.prs > 0 {
            let what: Vec<&str> = [
                (u.merge_not_read, "merge"),
                (u.state_not_known, "CI or review"),
                (u.review_not_known, "your review"),
                (u.threads_not_read, "threads"),
                (u.asks_not_known, "asks"),
            ]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(_, what)| what)
            .collect();
            spans.push(Span::styled(
                format!(" · {} not known ({})", u.prs, what.join(", ")),
                t.warn,
            ));
            // A cut list stays cut after a sync (NEX-372).
            let asks_unread = u.asks_not_known.saturating_sub(u.asks_cut);
            if (u.merge_not_read > 0 || u.threads_not_read > 0 || asks_unread > 0)
                && self.rate_held(ctx.now_ms).is_none()
                && q.issue_unknown.issues == 0
            {
                syncs_said = true;
                spans.extend([
                    Span::styled(" · ", t.muted),
                    Span::styled("r", t.key),
                    Span::styled(" syncs", t.muted),
                ]);
            }
        }
        // YOUR ISSUES (NEX-426): each issue once.
        let iu = &q.issue_unknown;
        if iu.issues > 0 {
            spans.push(Span::styled(
                format!(
                    " · {} not known (fix or asks)",
                    super::status::count(iu.issues as u64, "issue", "issues")
                ),
                t.warn,
            ));
            if self.rate_held(ctx.now_ms).is_none() && !syncs_said {
                spans.extend([
                    Span::styled(" · ", t.muted),
                    Span::styled("r", t.key),
                    Span::styled(" syncs", t.muted),
                ]);
            }
        }
        let old = q.old_facts(ctx.now_ms);
        if !self.snoozed() && old > 0 {
            spans.push(Span::styled(format!(" · {old} with old facts"), t.warn));
        }
        // NEX-255: a read changed too many rows to tint them.
        if !self.snoozed() && self.burst && !self.marks.is_empty() {
            spans.push(Span::styled(
                format!(" · {} {} new", t.icons.mark, self.marks.len()),
                t.new,
            ));
        }
        let unseen = q.not_seen();
        if !self.snoozed() && unseen > 0 {
            spans.push(Span::styled(
                format!(" · {unseen} not in last sync"),
                t.warn,
            ));
        }
        let mut out = vec![super::tabs::line(t, &tabs, self.tab as usize, spans, cols)];
        // The header says it failed; here is why.
        if let Some(p) = &self.problem {
            out.push(super::form::failed(p, t));
        }
        out
    }

    /// Until when a stored rate limit holds the searches: it holds every
    /// one, so `r` would only meet it again (NEX-342).
    fn rate_held(&self, now_ms: i64) -> Option<i64> {
        let s = self.shown.as_ref()?;
        s.queue
            .sources
            .iter()
            .filter_map(|(_, s)| gic_core::session::rate_hold(s.as_ref()?, now_ms))
            .max()
    }

    /// Each PR search read every match, and GitHub gave none (NEX-452).
    fn no_prs_at_all(&self) -> bool {
        self.shown.as_ref().is_some_and(|s| {
            let none = |sync: &Option<gic_core::cache::SyncStatus>| {
                (sync.as_ref()).is_some_and(|s| s.complete == Some(true) && s.total == Some(0))
            };
            !s.queue.sources.is_empty() && s.queue.sources.iter().all(|(_, s)| none(s))
        })
    }

    /// The built-in searches that never synced, and how many there are.
    fn unread_searches(&self) -> (usize, usize) {
        let Some(s) = &self.shown else {
            return (0, 0);
        };
        // The issue searches too (NEX-426).
        let syncs: Vec<Option<&gic_core::cache::SyncStatus>> = s
            .queue
            .sources
            .iter()
            .map(|(_, s)| s.as_ref())
            .chain(s.queue.issue_sources.iter().map(|(_, s)| s.as_ref()))
            .collect();
        let unread = syncs
            .iter()
            .filter(|s| s.and_then(|s| s.last_synced_at_ms).is_none())
            .count();
        (unread, syncs.len())
    }
}

/// The header's parts in rows of `cols` cells: a narrow screen breaks
/// between parts, never inside one ("synced 3m ago" stays whole). A part
/// that starts a row drops its ` · `; one wider than a row still wraps.
fn pack(parts: Vec<Span<'static>>, cols: usize) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    let mut row: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for part in parts {
        let w = width(&part.content);
        if used > 0 && used + w > cols {
            rows.push(Line::from(std::mem::take(&mut row)));
            let rest = match part.content.strip_prefix(" · ") {
                Some(rest) => format!(" {rest}"),
                None => part.content.to_string(),
            };
            used = width(&rest);
            row.push(Span::styled(rest, part.style));
        } else {
            used += w;
            row.push(part);
        }
    }
    rows.push(Line::from(row));
    rows
}

impl Component for NextView {
    fn has_authors(&self) -> bool {
        true
    }

    fn name(&self) -> &'static str {
        NAME
    }

    fn outside_scope(&self, scope: &gic_core::scope::Scope) -> bool {
        // NEX-440: the census is mine alone; the scope does not narrow it.
        if self.shipping().is_some() {
            return false;
        }
        if let Some(f) = self.following() {
            return (f.query()).is_some_and(|q| scope.asked_outside(q.applied()));
        }
        (self.query.as_ref()).is_some_and(|q| scope.asked_outside(q.applied()))
    }

    fn scope_tally(&self) -> Option<gic_core::scope::Tally> {
        self.shipping().is_none().then_some(())?;
        if let Some(f) = self.following() {
            let asked = f.query().into_iter().flat_map(|q| q.applied().full_repos());
            let mut tally = gic_core::scope::Tally::new(asked.map(str::to_owned));
            f.all().for_each(|(repo, who)| tally.add(repo, who));
            return Some(tally);
        }
        self.shown.as_ref()?;
        let filter = self.query.as_ref().map(FilterLine::applied);
        let now = self.now_ms.get();
        let mut tally = gic_core::scope::Tally::new(
            filter
                .into_iter()
                .flat_map(|f| f.full_repos().map(str::to_owned)),
        );
        for r in self.tab_rows() {
            if filter.is_some_and(|f| !f.matches(r, now)) {
                continue;
            }
            tally.add(&r.pr.pr_ref.full_name, Who::of_pr(&r.pr));
        }
        let issue_filter = filter.map(|f| f.cast::<IssueRow>());
        let prs: HashMap<(u64, u64), &NextRow> = (self.shown.iter())
            .flat_map(|s| s.queue.rows.iter().chain(&s.snoozed))
            .filter(|r| filter.is_none_or(|f| f.matches(r, now)))
            .map(|r| (pr_key(r), r))
            .collect();
        for r in self.tab_issues() {
            if issue_filter.as_ref().is_some_and(|f| !f.matches(r, now)) {
                continue;
            }
            let repo = r.issue.record.repo.full_name.as_str();
            let who = Who::of_issue(&r.issue);
            // The rows that say its work; not when the filter cuts one.
            let by: Option<Vec<&NextRow>> = (r.covered)
                .then(|| (r.fixes.iter()).map(|f| prs.get(&(f.repo_db_id, f.number)).copied()))
                .and_then(Iterator::collect);
            match by {
                Some(by) => {
                    let by =
                        (by.iter()).map(|p| (p.pr.pr_ref.full_name.as_str(), Who::of_pr(&p.pr)));
                    tally.add_said((repo, who), by);
                }
                None => tally.add(repo, who),
            }
        }
        Some(tally)
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("queue"))
    }

    fn take_message(&mut self) -> Option<super::status::Message> {
        self.note.take().or_else(|| self.pane.take_note())
    }

    /// `d`, `C` and `T` on an issue row with no fix read say why.
    fn answers(&self, index: usize) -> bool {
        let no_pr = self.chosen_issue().is_some()
            || self
                .following()
                .is_some_and(|f| f.chosen().is_some_and(|r| r.pr().is_none()));
        matches!(index, DIFF | CHECKS | XRAY) && !self.typing() && no_pr
    }

    /// The chosen row and the rows ahead of it (NEX-94, #460): `:next`
    /// is where the user picks the PR they open next. On an issue, the
    /// PR rows below it; the way the cursor moves stays as it was among
    /// the PRs (review of #736).
    fn wants_prefetch(&mut self) -> Option<Command> {
        use gic_core::cache::PrefetchWant;
        let len = self.passing.len();
        let ahead = match (self.here_row(), self.row_below()) {
            (None, Some(k)) => super::prefetch::below(k, len).collect(),
            (here, _) => self.prefetch.rows(here, len),
        };
        let rows = self.tab_rows();
        let want: Vec<PrefetchWant> = ahead
            .into_iter()
            .filter_map(|k| self.passing.get(k).and_then(|&i| rows.get(i)))
            .map(|r| PrefetchWant::Id(r.pr.id.clone()))
            .collect();
        self.prefetch.ask(want)
    }

    /// The chosen row's PR from the cache, when the preview shows
    /// (founder, 2026-11-05).
    fn wants_preview(&mut self) -> Option<Command> {
        // The Shipped tab has no preview yet (NEX-440).
        if self.shipping().is_some() {
            return None;
        }
        if let Some(f) = self.following() {
            let want = f.below().want();
            return self.pane.wants(Some(want));
        }
        // An issue row's pane reads nothing: its top block is the row's.
        if self.chosen_issue().is_some() {
            return None;
        }
        let want = self
            .chosen()
            .map(|r| super::preview::Below::Row(&r.pr).want());
        self.pane.wants(want)
    }

    /// On top again, or a read was lost (NEX-145): the preview reads
    /// again.
    fn came_back(&mut self) {
        self.pane.came_back();
        self.prefetch.came_back();
    }

    fn share_preview(&mut self, pane: &super::preview::Shared) {
        self.pane.share(pane);
    }

    /// NEX-291 (founder's mockup): what waits and what is snoozed, how
    /// long the oldest review request waits, and the filter. A search
    /// never synced may hold more: its count is `?`, its wait not known.
    fn facts(&self, ctx: &Ctx<'_>) -> Vec<Fact> {
        if let Some(sh) = self.shipping() {
            let (n, all) = sh.matched();
            let showing = match sh.held() {
                None => NOT_KNOWN.to_owned(),
                Some(_) if n == all => format!("{all} PRs"),
                Some(_) => format!("{n} of {all} PRs"),
            };
            return vec![
                Fact::new("showing", showing),
                Fact::new("window", format!("last {} days", sh.days())),
                Fact::new("filter", filter_fact(sh.query().map(FilterLine::text))),
            ];
        }
        if let Some(f) = self.following() {
            let known = |fact: Option<String>| fact.unwrap_or_else(|| NOT_KNOWN.to_owned());
            return vec![
                Fact::new("showing", known(f.showing())),
                Fact::new("track", known(f.track())),
                Fact::new("filter", filter_fact(f.query().map(FilterLine::text))),
            ];
        }
        let filter = filter_fact(self.query.as_ref().map(FilterLine::text));
        let Some(_) = &self.shown else {
            return vec![
                Fact::new("showing", NOT_KNOWN.to_owned()),
                Fact::new("oldest", NOT_KNOWN.to_owned()),
                Fact::new("filter", filter),
            ];
        };
        let unread = self.unread_searches().0 > 0;
        let waiting = if unread {
            "?".to_owned()
        } else {
            self.held.0.to_string()
        };
        let snoozed = self.held.1;
        // Rows the scope hides are counted too (NEX-321).
        let outside = match self.outside {
            0 => String::new(),
            n => format!(", {n} outside"),
        };
        let showing = match (self.matched(), self.snoozed()) {
            // A value has 19 to 27 cells: the tabs count both, and what
            // the scope hides has its own line.
            (n, false) if n == self.tab_held() && self.outside > 0 => {
                format!("{waiting} in queue{outside}")
            }
            (n, _) if n == self.tab_held() => {
                format!("{waiting} in queue, {snoozed} snoozed{outside}")
            }
            (n, false) => format!("{n} of {waiting} in queue{outside}"),
            (n, true) => format!("{n} of {snoozed} snoozed{outside}"),
        };
        // A request without a time may wait longer: `?` says so.
        let oldest = match self.asks {
            (0, ..) if unread => NOT_KNOWN.to_owned(),
            (0, ..) => "none".to_owned(),
            (_, _, None) => NOT_KNOWN.to_owned(),
            (all, known, Some(at)) => {
                let wait = format!("waits {}", crate::format::age(ctx.now_ms, at));
                if known < all {
                    format!("{wait}, {} ?", all - known)
                } else {
                    wait
                }
            }
        };
        vec![
            Fact::new("showing", showing).rest_on_screen(),
            Fact::new("oldest", oldest),
            Fact::new("filter", filter),
        ]
    }

    fn place_note(&self, now_ms: i64, scope: &gic_core::scope::Active) -> Option<String> {
        let q = &self.shown.as_ref()?.queue;
        let under = match self.query.as_ref().map(FilterLine::applied) {
            Some(f) => self.scope.under(f),
            None => self.scope.scope(),
        };
        if self.scope != *scope || under != scope.scope() {
            return None;
        }
        // A search that did not see all may hold more: no count then.
        let at = (q.sources.iter().map(|(_, s)| s))
            .chain(q.issue_sources.iter().map(|(_, s)| s))
            .map(|s| super::status::whole(s.as_ref()))
            .collect::<Option<Vec<i64>>>()?;
        let at = crate::format::ago(now_ms, at.into_iter().min()?);
        // Those whose facts do not say whether they wait. They are counted
        // in every repo: under a scope the number is not known.
        match q.unknown.prs + q.issue_unknown.issues {
            0 => Some(format!("{} in queue, {at}", self.held.0)),
            n if under.is_none() => Some(format!("{} in queue, {n} ?, {at}", self.held.0)),
            _ => None,
        }
    }

    /// `F`'s own place until the user chooses a tab: `-` and Esc leave it
    /// as any other view, and `Q` opens the queue as it was left.
    fn view_key(&self) -> Option<String> {
        let key = if self.by_f { FOLLOWING_KEY } else { VIEW_KEY };
        Some(key.to_owned())
    }

    fn chosen_pr(&self) -> Option<&gic_core::cache::PrSummary> {
        if self.shipping().is_some() {
            return None;
        }
        if let Some(f) = self.following() {
            return f.chosen_pr();
        }
        self.chosen().map(|r| &r.pr)
    }

    fn reopen(&self) -> Option<Command> {
        if self.shipping().is_some() {
            return Some(self.ask_shipped(false));
        }
        Some(Command::Next { sync: false })
    }

    fn on_section_changed(&self) -> Option<Command> {
        Some(Command::Next { sync: false })
    }

    fn share_facet_memory(&mut self, memory: &super::facets::Shared) {
        self.facets.share(memory);
    }

    /// `d`, `C` and `T` keep their cells on an issue row with no fix
    /// (NEX-441), while a PR row or one with a fix is shown.
    fn reserved(&self, index: usize) -> bool {
        if let Some(sh) = self.shipping() {
            return matches!(index, DIFF | CHECKS | XRAY) && sh.matched().0 > 0;
        }
        if let Some(f) = self.following() {
            return matches!(index, DIFF | CHECKS | XRAY) && f.any_pr();
        }
        matches!(index, DIFF | CHECKS | XRAY)
            && self.here().is_some()
            && (!self.passing.is_empty() || self.any_fix)
    }

    fn subject(&self) -> Subject<'_> {
        if let Some(sh) = self.shipping() {
            return sh.subject();
        }
        if let Some(f) = self.following() {
            return f.subject();
        }
        match self.chosen_issue() {
            Some(row) => Subject::of_issue(&row.issue),
            None => self
                .chosen()
                .map_or_else(Subject::default, |r| Subject::of_pr(&r.pr)),
        }
    }

    fn row_verbs(&self) -> &'static [(usize, Goal)] {
        VERBS
    }

    fn keymap(&self) -> &'static [Entry] {
        match (&self.followed, self.snoozed()) {
            (Some(_), false) => KEYS_3,
            (Some(_), true) => &WAKE_3,
            (None, false) => &KEYS_2,
            (None, true) => &WAKE_2,
        }
    }

    fn available(&self, index: usize) -> bool {
        if let Some(sh) = self.shipping() {
            return match index {
                SYNC | TABS | SWITCH => true,
                FILTER | FACETS => sh.held().is_some(),
                CLEAR => sh.query().is_some(),
                MOVE | ENDS | PAGE | OPEN | BROWSE | COPY => sh.chosen().is_some(),
                // A snooze, a fold, the preview and since you looked are
                // of the queue's rows.
                _ => false,
            };
        }
        if let Some(f) = self.following() {
            return match index {
                SYNC | TABS | SWITCH | FILTER | FACETS => true,
                CLEAR => f.query().is_some(),
                PREVIEW => self.pane.room(),
                SCROLL_PREVIEW => self.pane.on() && f.chosen().is_some(),
                MOVE | ENDS | PAGE | OPEN | BROWSE | COPY => f.chosen().is_some(),
                // A snooze and a fold are of the queue's rows.
                _ => false,
            };
        }
        match index {
            SYNC | TABS | SWITCH | FILTER | FACETS => true,
            FOLD => self.stale > 0,
            CLEAR => self.query.is_some(),
            // Only where the preview fits (NEX-44, as the list's).
            PREVIEW => self.pane.room(),
            SCROLL_PREVIEW if self.chosen().is_some() => self.pane.on(),
            LOOKED => self
                .chosen()
                .is_some_and(|r| r.changed_since_looked() == Some(true)),
            // An issue row of YOUR ISSUES (NEX-426): open, the browser,
            // copy, snooze and move; the rest are a PR's.
            MOVE | ENDS | PAGE | OPEN | BROWSE | COPY | SNOOZE if self.chosen_issue().is_some() => {
                true
            }
            SCROLL_PREVIEW => self.pane.on() && self.chosen_issue().is_some(),
            _ => self.chosen().is_some(),
        }
    }

    fn typing_hints(&self) -> Option<&'static [crate::keys::Entry]> {
        if let Some(sh) = self.shipping() {
            let q = sh.query().filter(|q| q.editing());
            return q.map(FilterLine::typing_hints);
        }
        if let Some(f) = self.following() {
            let q = f.query().filter(|q| q.editing());
            return q.map(FilterLine::typing_hints);
        }
        self.query
            .as_ref()
            .filter(|q| q.editing())
            .map(FilterLine::typing_hints)
    }

    fn typing(&self) -> bool {
        self.popup.is_some() || self.facets.is_open() || self.editing()
    }

    /// A group's popup is a menu: no input line.
    fn has_input(&self) -> bool {
        self.popup.is_none() && self.typing()
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        let done = self.key(key);
        self.chosen_is_seen();
        if let Some(f) = self
            .followed
            .as_mut()
            .filter(|_| self.tab == Tab::Following)
        {
            f.chosen_is_seen();
        }
        done
    }

    /// What changed since the last read is marked and tinted until its
    /// row is chosen (NEX-255).
    fn next_frame_ms(&self, now_ms: i64, t: &crate::theme::Theme) -> Option<i64> {
        if self.shipping().is_some() {
            return None;
        }
        if let Some(f) = self.following() {
            return self.pane.next_frame_ms(Some(f.below()), now_ms);
        }
        // The first read on its way: its wait label's next step.
        if self.shown.is_none() && self.problem.is_none() {
            return self.wait.next_frame_ms(now_ms);
        }
        // The preview's wait label, and the end of its dwell.
        let preview = self.pane.next_frame_ms(
            self.chosen().map(|r| super::preview::Below::Row(&r.pr)),
            now_ms,
        );
        self.tints
            .values()
            .filter_map(|(change, since)| {
                crate::fx::tint(*change, since.get()?, now_ms, None, t).next_ms
            })
            .chain(preview)
            .min()
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        if self.facets.is_open() {
            self.facets.paste(text);
            return Action::Consumed;
        }
        if let Some(f) = self.following_mut() {
            let Some(q) = f.editing() else {
                return Action::None;
            };
            let step = q.paste(text);
            f.step(step);
            return Action::Consumed;
        }
        if let Some(sh) = self.shipping_mut() {
            let Some(q) = sh.editing() else {
                return Action::None;
            };
            let step = q.paste(text);
            sh.step(step);
            return Action::Consumed;
        }
        match self.query.as_mut().filter(|q| q.editing()) {
            Some(q) => {
                let step = q.paste(text);
                self.filter_step(step)
            }
            None => Action::None,
        }
    }

    /// The stalest search says how old the queue is; one that never
    /// synced makes it "not synced yet" (NEX-157).
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        // When the census was read; the read that runs, or why it failed.
        if let Some(sh) = self.shipping() {
            return Fresh {
                at_ms: sh.age(),
                reading: sh.syncing(),
                connecting: false,
                failed: sh.problem().map(|_| super::status::SYNC_FAILED),
                stale_after_ms: STALE_AFTER_MS,
                ended_ms: None,
                no_age: Some("not read yet"),
                no_age_short: Some("not read"),
            }
            .line(ctx);
        }
        if let Some(f) = self.following() {
            return Fresh {
                at_ms: f.age(ctx.now_ms),
                reading: self.syncing,
                connecting: false,
                failed: (f.problem().or(self.problem.as_deref()))
                    .map(|_| super::status::SYNC_FAILED),
                // Core says which row is old, by its own view's limit: past
                // the longest of them too, the age itself is STALE.
                stale_after_ms: STALE_AFTER_MS,
                ended_ms: None,
                no_age: Some(following::NO_AGE),
                no_age_short: Some(following::NO_AGE),
            }
            .line(ctx);
        }
        // The issue searches too (NEX-426): the stalest search says it.
        let synced: Option<Vec<i64>> = self.shown.as_ref().and_then(|s| {
            s.queue
                .sources
                .iter()
                .map(|(_, s)| s)
                .chain(s.queue.issue_sources.iter().map(|(_, s)| s))
                .map(|s| s.as_ref().and_then(|s| s.last_synced_at_ms))
                .collect()
        });
        Fresh {
            at_ms: synced.and_then(|v| v.into_iter().min()),
            reading: self.syncing,
            connecting: false,
            failed: self.problem.as_ref().map(|_| super::status::SYNC_FAILED),
            stale_after_ms: STALE_AFTER_MS,
            ended_ms: None,
            no_age: None,
            no_age_short: None,
        }
        .line(ctx)
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        if self.following().is_some()
            && let Some(done) = self.run_following(index, key.code)
        {
            return done;
        }
        if let Some(done) = self.run_shipped(index, key.code) {
            return done;
        }
        match (index, key.code) {
            (MOVE, code) => self.move_by(code, false),
            (ENDS | PAGE, code) => self.move_by(code, true),
            (OPEN | BROWSE | SNOOZE, _) if self.chosen_issue().is_some() => {
                let Some(r) = self.chosen_issue() else {
                    return Action::Consumed;
                };
                let i = &r.issue;
                return match index {
                    OPEN => Action::OpenIssue(
                        Box::new(gic_core::grammar::IssueTarget::Id(i.id.clone())),
                        Some(Box::new(i.clone())),
                    ),
                    BROWSE => Action::Send(Command::Browse(Page::Issue {
                        repo: i.record.repo.full_name.clone(),
                        number: i.record.number,
                    })),
                    _ => Action::Send(Command::SnoozeIssue {
                        id: i.id.clone(),
                        fingerprint: (!self.snoozed()).then(|| r.fingerprint()),
                    }),
                };
            }
            (DIFF | CHECKS | XRAY, _) => {
                let why = self
                    .chosen_issue()
                    .map(|r| crate::subject::no_fix(&r.issue));
                self.note = why.map(super::status::Message::info);
            }
            (OPEN, _) if self.group().is_some() => {
                return self.open_group(self.group().unwrap_or(0));
            }
            (OPEN, _) => {
                return self
                    .chosen()
                    .map_or(Action::Consumed, |r| Action::Open(Box::new(r.pr.clone())));
            }
            (SNOOZE, _) => {
                return self.chosen().map_or(Action::Consumed, |r| {
                    Action::Send(Command::Snooze {
                        id: r.pr.id.clone(),
                        fingerprint: (!self.snoozed()).then(|| r.fingerprint()),
                    })
                });
            }
            (TABS | SWITCH, code) => {
                let tab = match code {
                    KeyCode::Char('1') => Tab::Waiting,
                    KeyCode::Char('2') => Tab::Snoozed,
                    KeyCode::Char('3') => Tab::Following,
                    KeyCode::Char('4') => Tab::Shipped,
                    KeyCode::Char(_) if self.tab == Tab::Waiting => Tab::Snoozed,
                    KeyCode::Char(_) => Tab::Waiting,
                    KeyCode::BackTab => self.beside(false),
                    _ => self.beside(true),
                };
                self.by_f = false;
                let before = self.tab;
                self.go_to_tab(tab);
                // The census as stored, and a read when none of its window
                // is (NEX-440).
                if self.tab == Tab::Shipped && before != Tab::Shipped {
                    return Action::Send(self.ask_shipped(false));
                }
            }
            (SYNC, _) => return Action::Send(Command::Next { sync: true }),
            (FOLD, code) => self.fold(code == KeyCode::Char('l')),
            (PREVIEW, _) => return Action::Send(self.pane.toggle('p')),
            (SCROLL_PREVIEW, code) => self.pane.scroll(code == KeyCode::Char('J')),
            (FACETS, _) => {
                let text = self.filter_text().to_owned();
                self.facets.open(self.facet_data(), &text);
            }
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => {
                self.query = None;
                self.refilter(Gone::Place);
            }
            (LOOKED, _) => {
                let Some(row) = self
                    .chosen()
                    .filter(|r| r.changed_since_looked() == Some(true))
                else {
                    return Action::Consumed;
                };
                let (Some(seen), Some(now)) = (
                    row.looked.clone(),
                    row.pr.details.as_ref().and_then(|d| d.head_sha.clone()),
                ) else {
                    return Action::Consumed;
                };
                let ago = crate::format::age(self.now_ms.get(), seen.at_ms);
                return Action::Push(Box::new(super::compare::CompareView::since_looked(
                    row.pr.clone(),
                    seen.head,
                    now,
                    ago,
                )));
            }
            (BROWSE, _) => {
                return self.chosen().map_or(Action::Consumed, |r| {
                    Action::Send(Command::Browse(Page::Pr {
                        repo: r.pr.pr_ref.full_name.clone(),
                        number: r.pr.pr_ref.number,
                        files: false,
                    }))
                });
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        if let Update::Values(values) = event {
            self.values = values.clone();
        }
        if let Update::Account { label, .. } = event {
            self.me = Some(super::text::login_of(label).to_owned());
        }
        if let Update::Next {
            shown,
            syncing,
            problem,
        } = event
        {
            self.note_changes(shown);
            let asks = shown
                .queue
                .rows
                .iter()
                .filter(|r| r.reasons.contains(&Reason::ReviewRequested));
            let known: Vec<i64> = asks.clone().filter_map(NextRow::asked_at_ms).collect();
            self.asks = (asks.count(), known.len(), known.into_iter().min());
            self.ready = Arc::new(ReadyPrs::of(shown.queue.rows.iter().chain(&shown.snoozed)));
            if let Some(f) = &mut self.followed {
                f.set_ready(Arc::clone(&self.ready));
            }
            self.shipped.set_ready(Arc::clone(&self.ready));
            self.shown = Some(Arc::clone(shown));
            self.measured = None;
            self.syncing = *syncing;
            self.problem = problem.clone();
            self.refilter(Gone::Place);
        }
        if let Update::Followed(view) = event {
            match &mut self.followed {
                Some(f) => f.set(Arc::clone(view)),
                None => {
                    let mut f = Following::new(Arc::clone(view), &self.scope);
                    f.set_ready(Arc::clone(&self.ready));
                    self.followed = Some(f.with_zone(self.tz.clone()));
                }
            }
            if self.tab == Tab::Following {
                self.pane.refresh();
            }
            // `:shipped` came before what is followed (NEX-440).
            if std::mem::take(&mut self.shipped_wanted) {
                self.go_to_tab(Tab::Shipped);
            }
        }
        if let Update::Shipped {
            census,
            days,
            syncing,
            problem,
        } = event
        {
            (self.shipped).set(census.clone(), *days, *syncing, problem.clone());
        }
        if let Update::Scope(scope) = event {
            if let Some(f) = &mut self.followed {
                f.set_scope(scope);
            }
            self.scope = scope.clone();
            self.measured = None;
            self.refilter(Gone::Place);
        }
        if let Update::NextFailed { problem } = event {
            self.syncing = false;
            self.problem = Some(problem.clone());
        }
        if self.facets.is_open()
            && matches!(
                event,
                Update::Next { .. } | Update::Followed(_) | Update::Shipped { .. }
            )
        {
            let text = self.filter_text().to_owned();
            self.facets.refresh(self.facet_data(), &text);
        }
        self.pane.update(event);
    }

    fn shows_followed(&self) -> bool {
        self.following().is_some()
    }

    fn follow_key(&self) -> Option<gic_core::follows::Key> {
        self.following()?.chosen_key()
    }

    fn show_shipped(&mut self, days: u32) -> Option<Command> {
        self.by_f = false;
        self.shipped.ask(days);
        match self.followed {
            Some(_) => self.go_to_tab(Tab::Shipped),
            None => self.shipped_wanted = true,
        }
        Some(self.ask_shipped(true))
    }

    fn shared_text(&self, host: &str) -> Option<(&'static str, String)> {
        let text = self.shipping()?.as_text(host)?;
        Some(("shipped as text", text))
    }

    fn show_followed(&mut self, at: &[(String, u64)]) {
        self.go_to_tab(Tab::Following);
        if let Some(f) = &mut self.followed {
            let _ = at.iter().any(|(repo, number)| f.show(repo, *number));
            f.chosen_is_seen();
        }
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(p) = &self.popup {
            self.render_popup(frame, area, ctx, p);
            return;
        }
        let above = Rect {
            height: area.height.saturating_sub(1),
            ..area
        };
        if let Some(sh) = self.shipping() {
            if let Some(q) = sh.query() {
                q.render_popup(frame, above, ctx.theme, &self.values);
            }
        } else if let Some(f) = self.following() {
            if let Some(q) = f.query() {
                q.render_popup(frame, above, ctx.theme, &self.values);
            }
        } else if let Some(q) = self.query.as_ref().filter(|_| self.shown.is_some()) {
            q.render_popup(frame, above, ctx.theme, &self.values);
        }
        (self.facets).render(frame, area, ctx.theme, self.filter_text());
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        let cols = usize::from(area.width.max(1));
        let mut lines = self.header(ctx, cols);
        let first = lines.remove(0);
        let head: Vec<Line<'static>> = pack(first.spans, cols)
            .iter()
            .chain(lines.iter())
            // A line that goes on keeps its margin (#776).
            .flat_map(|l| super::text::wrap_indented(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        self.now_ms.set(ctx.now_ms);
        if let Some(sh) = self.shipping() {
            let body = match sh.query().filter(|q| q.shown()) {
                Some(q) => {
                    let [body, row] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                    q.render_row(frame, row, t, &self.values, sh.matched());
                    body
                }
                None => body,
            };
            sh.render(frame, body, ctx);
            return;
        }
        if let Some(f) = self.following() {
            let body = match f.query().filter(|q| q.shown()) {
                Some(q) => {
                    let [body, row] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                    q.render_row(frame, row, t, &self.values, f.matched());
                    body
                }
                None => body,
            };
            f.render(frame, body, ctx, &self.pane);
            return;
        }
        if self.shown.is_none() {
            return;
        }
        // The filter's row at the bottom (NEX-159): what it hides is
        // always counted.
        let body = match &self.query {
            Some(q) if q.shown() => {
                let [body, row] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                q.render_row(
                    frame,
                    row,
                    t,
                    &self.values,
                    (self.matched(), self.tab_held()),
                );
                body
            }
            _ => body,
        };
        let rows = self.rows();
        let issues = self.issues();
        let within = self
            .scope
            .scope()
            .filter(|_| self.outside > 0)
            .map(|s| format!(" in scope {}", clean(s.label())))
            .unwrap_or_default();
        let none = rows.is_empty() && self.folded.is_empty() && issues.is_empty();
        if none && self.tab_held() > 0 {
            let what = if self.tab_issues().is_empty() {
                "PR"
            } else {
                "PR or issue"
            };
            let query = self.query.as_ref().map_or("", FilterLine::text);
            let mut lines = vec![form::no_match_here(what, query, &within, &[], t)];
            lines.extend(self.outside_line(usize::MAX, t));
            form::draw(frame, body, lines);
            return;
        }
        if none {
            // An empty tab says why and names the key that helps
            // (design.md, NEX-259).
            let (unread, searches) = self.unread_searches();
            let snoozed = self.held.1;
            let line = if self.snoozed() {
                form::says(
                    &format!("No PR is snoozed{within}"),
                    &[("z", "on a row snoozes it until it changes")],
                    t,
                )
            } else if unread > 0 {
                let none = format!("No PR found yet: {unread} of {searches} searches not read yet");
                match self.rate_held(ctx.now_ms) {
                    Some(at) => {
                        let held = form::held(at, ctx.now_ms);
                        form::says(&format!("{none} · {held}"), &[], t)
                    }
                    // The first screen of a first run (NEX-453).
                    None if self.syncing => {
                        let ell = t.icons.ellipsis;
                        let what = "Reading your PRs and issues from GitHub";
                        form::says(&format!("{what}{ell}"), &[], t)
                    }
                    None => form::says(&none, &[("r", "syncs them")], t),
                }
            } else if snoozed > 0 {
                form::says(
                    &format!("Nothing waits on you{within} · {snoozed} snoozed"),
                    &[("tab", "shows them")],
                    t,
                )
            } else {
                form::says(&format!("Nothing waits on you{within}"), &[], t)
            };
            let mut lines = vec![line];
            // A new user has nothing to see here yet (NEX-452).
            if !self.snoozed() && unread == 0 && self.no_prs_at_all() {
                let what = "No open PR of yours, and none asks for your review";
                lines.push(form::says(
                    what,
                    &[("gic demo", "in a shell shows gic with demo data")],
                    t,
                ));
                // What works at once, on real data.
                lines.push(form::says(
                    "Any other repo",
                    &[
                        (":landed --repo owner/name", "shows what landed there"),
                        (":pr owner/name#1", "opens a PR"),
                    ],
                    t,
                ));
            }
            lines.extend(self.outside_line(usize::MAX, t));
            form::draw(frame, body, lines);
            return;
        }
        // What the scope hides, under the rows (NEX-321).
        let outside = self.outside_line(usize::from(body.width), t);
        let [body, below] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(u16::from(outside.is_some())),
        ])
        .areas(body);
        if let Some(line) = outside {
            frame.render_widget(crate::components::text::Row(line), below);
        }
        // The preview of the chosen row (founder, 2026-11-05); an issue
        // row's top block alone (NEX-426).
        let body = match (self.chosen(), self.chosen_issue()) {
            (Some(row), _) if self.pane.on() => self.pane.render(
                frame,
                body,
                |w| self.preview_top(row, ctx, w),
                super::preview::Below::Row(&row.pr),
                ctx,
            ),
            (None, Some(row)) if self.pane.on() => self.pane.render(
                frame,
                body,
                |w| self.issue_preview_top(row, ctx, w),
                super::preview::Below::Aged(issue_age_words(row, ctx.now_ms)),
                ctx,
            ),
            _ => body,
        };
        let cols = usize::from(body.width.max(1));
        let c = Columns::new(cols, &self.widest, ctx.now_ms, ctx.follows.is_some());
        let [heads, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        frame.render_widget(crate::components::text::Row(Self::heads(c, t)), heads);
        let height = usize::from(body.height).max(1);
        let window = self
            .list
            .window(height, self.layout.len(), |i| self.layout[i].kind(), |_| 1);
        let here = self.here();
        let shown = self.layout[window].iter();
        let issues_failed = self.shown.as_ref().is_some_and(|s| {
            s.queue
                .issue_sources
                .iter()
                .any(|(_, s)| s.as_ref().is_some_and(|s| s.last_error.is_some()))
        });
        // The lane's head speaks for its folded rows too.
        let all = self.tab_rows();
        let oldest = |lane: Lane| {
            if lane == Lane::YourIssues {
                return issues.iter().filter_map(|r| r.waits_since_ms()).min();
            }
            rows.iter()
                .copied()
                .chain(self.folded.iter().filter_map(|&i| all.get(i)))
                .filter(|r| r.lane() == lane)
                .filter_map(NextRow::waits_since_ms)
                .min()
        };
        let lines: Vec<Line> = shown
            .clone()
            .enumerate()
            .map(|(y, p)| match *p {
                Place::Lane(lane, n) => {
                    Self::lane_line(lane, n, oldest(lane), issues_failed, ctx.now_ms, t)
                }
                Place::Stale(n, folded) => Self::stale_line(n, folded, cols, t),
                Place::Issue(k) => {
                    let chosen = here == Some(Place::Issue(k));
                    if chosen {
                        ctx.select_row(body, y);
                    }
                    let line = Self::issue_line(issues[k], c, &self.widest, chosen, ctx);
                    if chosen { line.style(t.selected) } else { line }
                }
                Place::Group(k, g) => {
                    let chosen = here == Some(Place::Group(k, g));
                    if chosen {
                        ctx.select_row(body, y);
                    }
                    let issue = groups(rows[k]).nth(g).expect("a group");
                    let line = Self::group_line(issue, rows[k], chosen, cols, t);
                    if chosen { line.style(t.selected) } else { line }
                }
                Place::Row(k) => {
                    let chosen = here == Some(Place::Row(k));
                    if chosen {
                        ctx.select_row(body, y);
                    }
                    let mut line = Self::row_line(rows[k], c, &self.widest, chosen, ctx);
                    let id = &rows[k].pr.id;
                    // Changed by a read, not chosen yet (NEX-255).
                    if !chosen && self.marks.contains(id) {
                        line.spans[0] = Span::styled(t.icons.mark, t.new);
                    }
                    let line = if chosen { line.style(t.selected) } else { line };
                    let under = if chosen { t.selected.bg } else { None };
                    match self.tint_now(id, under, ctx) {
                        Some(colour) => {
                            let style = line.style.bg(colour);
                            line.style(style)
                        }
                        None => line,
                    }
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        // Each row's ref, cut or not, links to its PR (NEX-84), an issue
        // row's to its issue (NEX-426).
        for (p, y) in shown.zip(body.y..body.bottom()) {
            if let Place::Issue(k) = *p {
                let r = &issues[k].issue.record;
                ctx.link(
                    Rect {
                        y,
                        height: 1,
                        ..body
                    },
                    issue_text(issues[k], &self.widest, c.pr, t.icons.ellipsis),
                    Page::Issue {
                        repo: r.repo.full_name.clone(),
                        number: r.number,
                    },
                );
                continue;
            }
            let Place::Row(k) = *p else { continue };
            let r = rows[k];
            ctx.link(
                Rect {
                    y,
                    height: 1,
                    ..body
                },
                pr_text(r, &self.widest, c.pr, t.icons.ellipsis),
                Page::Pr {
                    repo: r.pr.pr_ref.full_name.clone(),
                    number: r.pr.pr_ref.number,
                    files: false,
                },
            );
        }
    }
}

#[cfg(test)]
mod viewer_tests {
    use super::*;

    /// #664: the first account can come after the view opened. (Another
    /// account closes the view.)
    #[test]
    fn the_first_account_can_come_after_the_view() {
        let mut v = NextView::new().with_viewer(None);
        assert_eq!(v.me, None);
        v.update(&Update::Account {
            label: "torben@github.com".into(),
            previous: None,
        });
        assert_eq!(v.me.as_deref(), Some("torben"));
    }
}
