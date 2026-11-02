//! `:next` (NEX-64): the PRs that wait on me, each with its reasons, in
//! the founder's order: others first, then mine. From the cache; the
//! session syncs the three built-in searches when they are stale, and on
//! `r`. `z` snoozes the chosen PR until its head, CI or review changes.
//! Two tabs, with the PR list's tab keys (NEX-158): what waits on me, and
//! the snoozed PRs, where `z` wakes one. `Z` switches too.

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::changes::Change;
use ngt_core::merge::Blocker;
use ngt_core::next::{NextRow, Reason, Shown};
use ngt_core::review::ReviewNow;
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ngt_proto::AuthorKind;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::facets;
use super::filter_line::{self, FilterLine};
use super::status::Fresh;
use super::text::{clean, fit, width, wrap_line};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::keys::{Entry, Group, HELP_ONLY, Key};

pub const NAME: &str = "Next";

const KEYS: &[Entry] = &[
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
        label: "snooze/wake",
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
        label: "waiting/snoozed",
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
        priority: HELP_ONLY,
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
];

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

/// Older than two missed alert rounds, `:next`'s data is stale.
const STALE_AFTER_MS: i64 = 2 * ngt_core::alert::EVERY.as_millis() as i64;

/// Cells for the reasons column, and from `WIDE` on (NEX-261).
const REASONS_W: usize = 22;
const REASONS_WIDE: usize = 38;
/// The most a wide screen gives the reasons, and the least it leaves
/// the title when they grow (NEX-261).
const REASONS_MAX: usize = 80;
const TITLE_MIN: usize = 40;
/// From this width the rows show who wrote the PR (round 3 mockup 2).
const WIDE: usize = 120;
const WHO_W: usize = 18;
/// The PR column at most: the repo's name and the number; less on a
/// narrow screen, where the title needs the room.
const REF_W: usize = 22;
const REF_NARROW: usize = 16;

/// The tone of a part of WHY IT IS HERE (NEX-261).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    /// The lane's own tone.
    Lane,
    /// Care before a review: workflows wait, bots alone approved.
    Warn,
    /// A force push, as the PR view marks it (NEX-231).
    Notable,
}

/// What a row asks of the user (NEX-261, round 3 mockup 2): the queue
/// shows its rows in these lanes, in this order. From the row's reasons
/// only, which are host facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Lane {
    /// A review asked of you, or asked again.
    Waiting,
    /// Your PR: changes requested, CI failed, or a blocker you can fix.
    Failing,
    /// Nothing to ask of anyone now: in the merge queue, or a draft that
    /// only being a draft blocks (founder, 2026-11-01).
    Working,
    Ready,
}

impl Lane {
    fn of(row: &NextRow) -> Self {
        match row.group() {
            1 | 2 => Self::Waiting,
            // Group 4 is a blocker alone: no change asked, no red CI.
            4 if row.reasons.iter().all(|r| match r {
                Reason::Blocked(b) => b.iter().all(|b| *b == Blocker::Draft),
                _ => true,
            }) =>
            {
                Self::Working
            }
            3 | 4 => Self::Failing,
            _ if row.reasons.contains(&Reason::ReadyToMerge) => Self::Ready,
            _ => Self::Working,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Waiting => "WAITING ON YOU",
            Self::Failing => "YOURS · FAILING",
            Self::Working => "WORKING",
            Self::Ready => "READY TO MERGE",
        }
    }
}

/// A line of the queue under its column heads: a lane's head, or row
/// `k` of the rows shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Lane(Lane, usize),
    Row(usize),
}

/// The lane heads and rows in order: a lane with no row shows no head.
fn places(rows: &[&NextRow]) -> Vec<Place> {
    let mut out = Vec::with_capacity(rows.len() + 4);
    let mut lane = None;
    for (k, r) in rows.iter().enumerate() {
        let l = Lane::of(r);
        if lane != Some(l) {
            let n = rows[k..].iter().take_while(|r| Lane::of(r) == l).count();
            out.push(Place::Lane(l, n));
            lane = Some(l);
        }
        out.push(Place::Row(k));
    }
    out
}

/// The columns' widths for `cols` cells (NEX-261).
#[derive(Debug, Clone, Copy)]
struct Columns {
    pr: usize,
    title: usize,
    why: usize,
    who: usize,
    age: usize,
}

impl Columns {
    /// The gutter, CI and review glyphs and the gaps take the rest. The
    /// title gives way first, then who, then the PR's width.
    fn new(cols: usize, rows: &[&NextRow], why_widest: usize, now_ms: i64) -> Self {
        let most = if cols >= WIDE { REF_W } else { REF_NARROW };
        let pr = rows
            .iter()
            .map(|r| {
                // `short_ref`'s width, without building it for every row.
                let name = r.pr.pr_ref.full_name.as_str();
                let repo = name.rsplit('/').next().unwrap_or(name);
                let digits =
                    r.pr.pr_ref
                        .number
                        .checked_ilog10()
                        .map_or(1, |d| d as usize + 1);
                width(repo) + 1 + digits
            })
            .max()
            .unwrap_or(2)
            .clamp(2, most);
        let age = rows
            .iter()
            .map(|r| width(&age_of(r, now_ms).0))
            .max()
            .unwrap_or(0)
            .max("AGE".len());
        // A wide screen gives the reasons the room they need (NEX-261),
        // up to `REASONS_MAX`, while the title keeps `TITLE_MIN`.
        let (why, who) = if cols >= WIDE {
            (why_widest.clamp(REASONS_WIDE, REASONS_MAX), WHO_W)
        } else {
            (REASONS_W, 0)
        };
        let fixed = |pr: usize, why: usize| {
            // ` ›` gutter, ` C Rᵇ ` glyphs, a gap before each column, and
            // one free cell at the end.
            2 + 6 + pr + 2 + 2 + why + if who > 0 { 2 + who } else { 0 } + 2 + age + 1
        };
        let mut c = Self {
            pr,
            title: cols.saturating_sub(fixed(pr, why)),
            why,
            who,
            age,
        };
        if c.why > REASONS_WIDE && c.title < TITLE_MIN {
            c.why = c.why.saturating_sub(TITLE_MIN - c.title).max(REASONS_WIDE);
            c.title = cols.saturating_sub(fixed(pr, c.why));
        }
        if c.title < 12 {
            c.pr = pr.min(12);
            c.title = cols.saturating_sub(fixed(c.pr, c.why));
        }
        c
    }
}

/// `api-gateway#4812` in `w` cells: the repo's name without its owner,
/// as the mockup; the whole name is in the link and the filter. A long
/// name gives way; the number always shows whole, as it tells two PRs
/// of one repo apart.
fn short_ref(row: &NextRow, w: usize, ell: &str) -> String {
    let name = row.pr.pr_ref.full_name.as_str();
    let repo = name.rsplit('/').next().unwrap_or(name);
    let number = format!("#{}", row.pr.pr_ref.number);
    let room = w.saturating_sub(width(&number));
    if width(repo) <= room {
        fit(&format!("{repo}{number}"), w, ell)
    } else {
        format!("{}{number}", fit(repo, room, ell))
    }
}

/// When my review was asked, for a row of WAITING ON YOU that asks it
/// (NEX-261, founder 2026-11-01). `None`: another lane, or not known.
fn asked_at(row: &NextRow) -> Option<i64> {
    if Lane::of(row) != Lane::Waiting || !row.reasons.contains(&Reason::ReviewRequested) {
        return None;
    }
    row.pr.details.as_ref()?.asked_at_ms
}

/// How long my review has waited (NEX-261); else when the PR changed, or
/// how old the merge facts behind its reason are, and whether that is a
/// warning (founder, 2026-10-01; NEX-126).
fn age_of(row: &NextRow, now_ms: i64) -> (String, bool) {
    if let Some(at) = asked_at(row) {
        return (format!("waits {}", crate::format::age(now_ms, at)), false);
    }
    match row.old_facts(now_ms) {
        // As the list's AGE: `12m`, not `12m ago` (founder, 2026-11-02).
        Some(at) => (format!("facts {}", crate::format::age(now_ms, at)), true),
        None => (crate::format::age(now_ms, row.pr.updated_at_ms), false),
    }
}

pub struct NextView {
    shown: Option<Arc<Shown>>,
    syncing: bool,
    problem: Option<String>,
    /// The snoozed tab is on screen, not the queue.
    snoozed: bool,
    /// The PR last chosen in the other tab: Tab back comes back to it
    /// (NEX-257).
    other_pick: Option<ngt_proto::PrId>,
    sel: usize,
    top: Cell<usize>,
    /// Rows on screen less one, from the last draw: a page (NEX-231).
    page: Cell<usize>,
    /// The `/` filter (NEX-159), and the positions in the tab's rows
    /// that pass it.
    query: Option<FilterLine<NextRow>>,
    facets: facets::Picker,
    /// The values the session sent, for the filter's popup (NEX-179).
    values: std::sync::Arc<ngt_core::complete::Values>,
    passing: Vec<usize>,
    /// The widest reasons of the rows that pass (`why_width`), measured
    /// when they change, not at each frame: 6,000 rows took 6 ms.
    why_widest: usize,
    /// The time of the last frame: `ci:` filters on the CI shown then.
    now_ms: Cell<i64>,
    /// Rows a new read changed, not chosen yet, and their tints (NEX-259,
    /// founder 2026-11-02: the list's change marks, NEX-255).
    marks: std::collections::HashSet<ngt_proto::PrId>,
    tints: std::collections::HashMap<ngt_proto::PrId, (Change, Cell<Option<i64>>)>,
    /// The last read changed more rows than `TINTS_AT_MOST`.
    burst: bool,
    /// The first read on its way (NEX-259): nothing for 300 ms, then the
    /// label with the seconds so far.
    wait: super::status::Wait,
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
        if self.facets.is_open() {
            if let Some(word) = self.facets.key(key) {
                let step = filter_line::toggle(&mut self.query, &word);
                return self.filter_step(step);
            }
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
            return;
        };
        let prs = |s: &Shown| -> Vec<ngt_core::cache::PrSummary> {
            s.queue.rows.iter().map(|r| r.pr.clone()).collect()
        };
        let changed = ngt_core::changes::of(&prs(old), &prs(shown), self.now_ms.get());
        let listed: std::collections::HashSet<&ngt_proto::PrId> =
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
        id: &ngt_proto::PrId,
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

    pub fn new() -> Self {
        Self {
            shown: None,
            syncing: false,
            problem: None,
            snoozed: false,
            other_pick: None,
            sel: 0,
            top: Cell::new(0),
            page: Cell::new(20),
            query: None,
            facets: facets::Picker::default(),
            values: std::sync::Arc::default(),
            passing: Vec::new(),
            why_widest: 0,
            now_ms: Cell::new(0),
            marks: Default::default(),
            tints: Default::default(),
            burst: false,
            wait: super::status::Wait::default(),
        }
    }

    fn facet_data(&self) -> ngt_core::filter::Facets {
        ngt_core::filter::Facets::for_rows(self.rows(), self.now_ms.get())
    }

    /// The tab's rows, before the filter.
    fn tab_rows(&self) -> &[NextRow] {
        match &self.shown {
            Some(s) if self.snoozed => &s.snoozed,
            Some(s) => &s.queue.rows,
            None => &[],
        }
    }

    /// The tab's rows that pass the filter.
    fn rows(&self) -> Vec<&NextRow> {
        let all = self.tab_rows();
        self.passing.iter().filter_map(|&i| all.get(i)).collect()
    }

    fn chosen(&self) -> Option<&NextRow> {
        self.passing
            .get(self.sel)
            .and_then(|&i| self.tab_rows().get(i))
    }

    /// Apply the `/` filter to the tab's rows (NEX-159); the cursor stays
    /// on `keep` when it passes.
    fn refilter(&mut self, keep: Option<ngt_proto::PrId>) {
        let filter = self.query.as_ref().map(FilterLine::applied);
        let now = self.now_ms.get();
        self.passing = self
            .tab_rows()
            .iter()
            .enumerate()
            .filter(|(_, r)| filter.is_none_or(|f| f.matches(r, now)))
            .map(|(i, _)| i)
            .collect();
        // The rows in their lanes (NEX-261); core's order within each.
        let mut passing = std::mem::take(&mut self.passing);
        let all = self.tab_rows();
        passing.sort_by_key(|&i| Lane::of(&all[i]));
        self.why_widest = passing
            .iter()
            .map(|&i| Self::why_width(&all[i]))
            .max()
            .unwrap_or(0);
        self.passing = passing;
        self.keep(keep);
    }

    /// A step of the `/` filter (NEX-159).
    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        let before = self.chosen().map(|r| r.pr.id.clone());
        match step {
            filter_line::Step::Changed => self.refilter(before),
            filter_line::Step::Cleared => {
                self.query = None;
                self.refilter(before);
            }
            filter_line::Step::Move(KeyCode::Up) => self.sel = self.sel.saturating_sub(1),
            filter_line::Step::Move(_) => {
                self.sel = (self.sel + 1).min(self.passing.len().saturating_sub(1));
            }
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    /// Why it is here, as parts with their tone: a PR that waits on my
    /// review says its gates in place of "review requested" (NEX-261,
    /// round 3 mockup 2); the lane already says that it waits on me.
    fn why(row: &NextRow) -> Vec<(String, Tone)> {
        use ngt_core::next::Gate;
        if row.gates.is_empty() {
            return vec![(Self::reason_words(&row.reasons), Tone::Lane)];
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
                Gate::ReReviewAsked => ("re-review asked".to_owned(), Tone::Lane),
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
                _ => out.push((Self::reason_words(std::slice::from_ref(r)), Tone::Lane)),
            }
        }
        out
    }

    /// `why`'s width, with ` · ` between its parts.
    fn why_width(row: &NextRow) -> usize {
        let parts = Self::why(row);
        parts.iter().map(|(p, _)| width(p)).sum::<usize>() + 3 * parts.len().saturating_sub(1)
    }

    /// The reasons in words: `review requested`, `blocked: conflicts`.
    fn reason_words(reasons: &[Reason]) -> String {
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
                Reason::ChangesRequestedOnMine => "changes requested".to_owned(),
                Reason::CiFailedOnMine => "CI failing".to_owned(),
                Reason::Blocked(b) => format!(
                    "blocked: {}",
                    b.iter().map(blocker).collect::<Vec<_>>().join(", ")
                ),
                Reason::InMergeQueue(q) => format!("in merge queue #{}", q.position),
                Reason::ReadyToMerge => "ready to merge".to_owned(),
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// One row, as round 3 mockup 2 (NEX-261): the cursor, CI and
    /// review, the PR, the title with its tags, why it is here, who wrote
    /// it (wide screens), and its age.
    fn row_line(row: &NextRow, c: Columns, chosen: bool, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let ell = t.icons.ellipsis;
        let dim = |s: Style| {
            if row.not_seen_since_ms.is_some() {
                t.muted
            } else {
                s
            }
        };
        let why_style = match Lane::of(row) {
            Lane::Waiting => t.title,
            Lane::Failing if row.group() == 3 => t.alert,
            Lane::Failing => t.notable,
            Lane::Working => t.muted,
            Lane::Ready => t.good,
        };
        let details = row.pr.details.as_ref();
        // No checks on an old head may be expired history: unknown (NEX-75).
        let (ci, ci_style) = t.ci(details.and_then(|d| match d.ci(ctx.now_ms) {
            ngt_core::ci::CiNow::Known(state) => Some(state),
            ngt_core::ci::CiNow::Unknown(_) => None,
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
        // GitHub says the user has not read its latest activity (NEX-119):
        // a tag before the title, as `[draft]` in the list.
        if row.new_activity() {
            tag.push_str("[new activity] ");
        }
        // `fit` pads to its width: cut the tags only when they do not fit.
        let tag = if width(&tag) > c.title {
            fit(&tag, c.title, ell)
        } else {
            tag
        };
        let title = fit(&row.pr.title, c.title.saturating_sub(width(&tag)), ell);
        let (age, old) = age_of(row, ctx.now_ms);
        // Old facts keep their warning on a dim row.
        let age_style = if old { t.warn } else { dim(t.muted) };
        let cursor = if chosen { t.icons.cursor } else { " " };
        let mut spans = vec![
            Span::styled(format!(" {cursor}"), t.accent),
            Span::raw(" "),
            Span::styled(ci, dim(ci_style)),
            Span::raw(" "),
            Span::styled(rv, dim(rv_style)),
            Span::styled(by, dim(by_style)),
            Span::raw(" "),
            Span::styled(short_ref(row, c.pr, ell), dim(t.muted)),
            Span::raw("  "),
            Span::styled(tag, dim(t.title)),
            Span::styled(title, dim(Style::default())),
            Span::raw("  "),
        ];
        // The parts, ` · ` between them, cut to the column and padded.
        let mut why: Vec<Span<'static>> = Vec::new();
        for (i, (text, tone)) in Self::why(row).into_iter().enumerate() {
            if i > 0 {
                why.push(Span::styled(" · ", dim(t.faint)));
            }
            let style = match tone {
                Tone::Lane => why_style,
                Tone::Warn => t.warn,
                Tone::Notable => t.notable,
            };
            why.push(Span::styled(clean(&text), dim(style)));
        }
        let why = crate::components::status::fit_line(Line::from(why), c.why, ell);
        let pad = c.why.saturating_sub(why.width());
        spans.extend(why.spans);
        spans.push(Span::raw(" ".repeat(pad)));
        if c.who > 0 {
            let (who, style) = match (&row.pr.author_login, row.pr.author_kind) {
                (None, _) => (
                    "(unknown)".to_owned(),
                    t.faint.add_modifier(Modifier::ITALIC),
                ),
                (Some(a), AuthorKind::Bot) => {
                    (format!("({a})"), t.faint.add_modifier(Modifier::ITALIC))
                }
                (Some(a), _) => (a.clone(), t.muted),
            };
            spans.push(Span::raw("  "));
            spans.push(Span::styled(fit(&clean(&who), c.who, ell), dim(style)));
        }
        spans.push(Span::styled(format!("  {age:>w$}", w = c.age), age_style));
        Line::from(spans)
    }

    /// The column heads, faint, over the rows' columns.
    fn heads(c: Columns, t: &crate::theme::Theme) -> Line<'static> {
        // `fit` cuts a head to its column, so the heads stay over their
        // columns on a narrow screen.
        let ell = t.icons.ellipsis;
        let mut text = format!(
            "{:8}{}  {}  {}",
            "",
            fit("PR", c.pr, ell),
            fit("TITLE", c.title, ell),
            fit("WHY IT IS HERE", c.why, ell),
        );
        if c.who > 0 {
            text.push_str(&format!("  {}", fit("WHO", c.who, ell)));
        }
        text.push_str(&format!("  {:>w$}", "AGE", w = c.age));
        Line::styled(text, t.faint)
    }

    /// A lane's head: its name faint, its count (NEX-261), and for
    /// WAITING ON YOU how long the oldest known request waits.
    fn lane_line(
        lane: Lane,
        n: usize,
        oldest: Option<i64>,
        now_ms: i64,
        t: &crate::theme::Theme,
    ) -> Line<'static> {
        let count = if lane == Lane::Waiting {
            t.accent
        } else {
            t.muted
        };
        let mut spans = vec![
            Span::styled(format!("  {}", lane.name()), t.faint),
            Span::styled(format!("  {n}"), count),
        ];
        if let Some(at) = oldest.filter(|_| lane == Lane::Waiting) {
            spans.push(Span::styled(
                format!(" · oldest waits {}", crate::format::age(now_ms, at)),
                t.muted,
            ));
        }
        Line::from(spans)
    }

    fn header(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(s) = &self.shown else {
            // Nothing read yet: no count, which would claim 0 PRs.
            let mut out = vec![Line::styled(
                self.wait.label("the queue", t.icons.ellipsis, ctx.now_ms),
                t.muted,
            )];
            if let Some(p) = &self.problem {
                out.push(Line::styled(
                    format!(" {} {}", t.icons.bad, clean(p)),
                    t.alert,
                ));
            }
            return out;
        };
        let q = &s.queue;
        // The tabs, as in the PR list: brackets mark the one on screen
        // without colour (ADR 0005).
        let tab = |gap: &str, n: usize, name: &str, count: String, on: bool| {
            if on {
                // As landed's tabs: the count after the name, no brackets
                // (founder, 2026-11-02).
                Span::styled(format!("{gap}[{n} {name} {count}]"), t.title)
            } else {
                Span::styled(format!("{gap}{n} {name} {count}"), t.muted)
            }
        };
        // A search that never synced may hold PRs that wait on me: the
        // count is not known, never 0 (NEX-231).
        let (unread, searches) = self.unread_searches();
        let waiting = if unread > 0 {
            t.icons.unknown.to_owned()
        } else {
            q.rows.len().to_string()
        };
        let mut spans = vec![
            tab(" ", 1, "Waiting on me", waiting, !self.snoozed),
            tab(
                "  ",
                2,
                "Snoozed",
                s.snoozed.len().to_string(),
                self.snoozed,
            ),
        ];
        if self.snoozed {
            spans.push(Span::raw(" · each comes back when it changes"));
        }
        if !self.snoozed && unread > 0 {
            spans.push(Span::styled(
                format!(" · {unread} of {searches} searches not read yet"),
                t.warn,
            ));
        }
        let u = &q.unknown;
        let unknown = u.merge_not_read + u.state_not_known + u.review_not_known;
        if unknown > 0 {
            spans.push(Span::styled(format!(" · {unknown} not known"), t.warn));
        }
        let old = q.old_facts(ctx.now_ms);
        if !self.snoozed && old > 0 {
            spans.push(Span::styled(format!(" · {old} with old facts"), t.warn));
        }
        // NEX-255: a read changed too many rows to tint them.
        if !self.snoozed && self.burst && !self.marks.is_empty() {
            spans.push(Span::styled(
                format!(" · {} {} new", t.icons.mark, self.marks.len()),
                t.new,
            ));
        }
        let unseen = q.not_seen();
        if !self.snoozed && unseen > 0 {
            spans.push(Span::styled(
                format!(" · {unseen} not in last sync"),
                t.warn,
            ));
        }
        let mut out = vec![Line::from(spans)];
        // The header says it failed; here is why.
        if let Some(p) = &self.problem {
            out.push(Line::styled(
                format!(" {} {}", t.icons.bad, clean(p)),
                t.alert,
            ));
        }
        out
    }

    /// The built-in searches that never synced, and how many there are.
    fn unread_searches(&self) -> (usize, usize) {
        let Some(s) = &self.shown else {
            return (0, 0);
        };
        let sources = &s.queue.sources;
        let unread = sources
            .iter()
            .filter(|(_, s)| s.as_ref().and_then(|s| s.last_synced_at_ms).is_none())
            .count();
        (unread, sources.len())
    }

    /// Keep the cursor on the same PR when the rows change; when it is
    /// gone (snoozed, or a sync removed it), on the row in its place.
    fn keep(&mut self, before: Option<ngt_proto::PrId>) {
        let rows = self.rows();
        let sel = before
            .and_then(|id| rows.iter().position(|r| r.pr.id == id))
            .unwrap_or(self.sel)
            .min(rows.len().saturating_sub(1));
        self.sel = sel;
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
    fn name(&self) -> &'static str {
        NAME
    }

    fn crumb(&self) -> Option<String> {
        Some("next".into())
    }

    fn view_key(&self) -> Option<String> {
        Some("next".into())
    }

    fn chosen_pr(&self) -> Option<&ngt_core::cache::PrSummary> {
        self.chosen().map(|r| &r.pr)
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::Next { sync: false })
    }

    fn on_section_changed(&self) -> Option<Command> {
        Some(Command::Next { sync: false })
    }

    fn share_facet_memory(&mut self, memory: &super::facets::Shared) {
        self.facets.share(memory);
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        match index {
            SYNC | TABS | SWITCH | FILTER | FACETS => true,
            CLEAR => self.query.is_some(),
            _ => self.chosen().is_some(),
        }
    }

    fn typing_hints(&self) -> Option<&'static [crate::keys::Entry]> {
        self.query
            .as_ref()
            .filter(|q| q.editing())
            .map(FilterLine::typing_hints)
    }

    fn typing(&self) -> bool {
        self.facets.is_open() || self.query.as_ref().is_some_and(FilterLine::editing)
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        let done = self.key(key);
        self.chosen_is_seen();
        done
    }

    /// What changed since the last read is marked and tinted until its
    /// row is chosen (NEX-255).
    fn next_frame_ms(&self, now_ms: i64, t: &crate::theme::Theme) -> Option<i64> {
        // The first read on its way: its wait label's next step.
        if self.shown.is_none() && self.problem.is_none() {
            return self.wait.next_frame_ms(now_ms);
        }
        self.tints
            .values()
            .filter_map(|(change, since)| {
                crate::fx::tint(*change, since.get()?, now_ms, None, t).next_ms
            })
            .min()
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        if self.facets.is_open() {
            self.facets.paste(text);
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
        let synced: Option<Vec<i64>> = self.shown.as_ref().and_then(|s| {
            s.queue
                .sources
                .iter()
                .map(|(_, s)| s.as_ref().and_then(|s| s.last_synced_at_ms))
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
        let len = self.passing.len();
        match (index, key.code) {
            (MOVE, KeyCode::Char('k') | KeyCode::Up) => self.sel = self.sel.saturating_sub(1),
            (MOVE, _) => self.sel = (self.sel + 1).min(len.saturating_sub(1)),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.sel = 0,
            (ENDS, _) => self.sel = len.saturating_sub(1),
            (PAGE, KeyCode::PageUp) => self.sel = self.sel.saturating_sub(self.page.get()),
            (PAGE, _) => self.sel = (self.sel + self.page.get()).min(len.saturating_sub(1)),
            (OPEN, _) => {
                return self
                    .chosen()
                    .map_or(Action::Consumed, |r| Action::Open(Box::new(r.pr.clone())));
            }
            (SNOOZE, _) => {
                return self.chosen().map_or(Action::Consumed, |r| {
                    Action::Send(Command::Snooze {
                        id: r.pr.id.clone(),
                        fingerprint: (!self.snoozed).then(|| ngt_core::next::fingerprint(&r.pr)),
                    })
                });
            }
            (TABS | SWITCH, code) => {
                let snoozed = match code {
                    KeyCode::Char('1') => false,
                    KeyCode::Char('2') => true,
                    _ => !self.snoozed,
                };
                if snoozed != self.snoozed {
                    let here = self.chosen().map(|r| r.pr.id.clone());
                    let back = std::mem::replace(&mut self.other_pick, here);
                    self.snoozed = snoozed;
                    self.sel = 0;
                    self.top.set(0);
                    self.refilter(back);
                }
            }
            (SYNC, _) => return Action::Send(Command::Next { sync: true }),
            (FACETS, _) => self.facets.open(self.facet_data()),
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => {
                let before = self.chosen().map(|r| r.pr.id.clone());
                self.query = None;
                self.refilter(before);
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
        if let Update::Next {
            shown,
            syncing,
            problem,
        } = event
        {
            let before = self.chosen().map(|r| r.pr.id.clone());
            self.note_changes(shown);
            self.shown = Some(Arc::clone(shown));
            self.syncing = *syncing;
            self.problem = problem.clone();
            self.refilter(before);
        }
        if let Update::NextFailed { problem } = event {
            self.syncing = false;
            self.problem = Some(problem.clone());
        }
        if self.facets.is_open() && matches!(event, Update::Next { .. }) {
            self.facets.refresh(self.facet_data());
        }
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(q) = self.query.as_ref().filter(|_| self.shown.is_some()) {
            let above = Rect {
                height: area.height.saturating_sub(1),
                ..area
            };
            q.render_popup(frame, above, ctx.theme, &self.values);
        }
        self.facets.render(
            frame,
            area,
            ctx.theme,
            self.query.as_ref().map_or("", FilterLine::text),
        );
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        let cols = usize::from(area.width.max(1));
        let mut lines = self.header(ctx);
        let first = lines.remove(0);
        let head: Vec<Line<'static>> = pack(first.spans, cols)
            .iter()
            .chain(lines.iter())
            .flat_map(|l| wrap_line(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        self.now_ms.set(ctx.now_ms);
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
                    (self.passing.len(), self.tab_rows().len()),
                );
                body
            }
            _ => body,
        };
        let rows = self.rows();
        if rows.is_empty() && !self.tab_rows().is_empty() {
            frame.render_widget(
                Line::styled(
                    format!(
                        "   No PR matches /{}. Esc clears the filter.",
                        clean(self.query.as_ref().map_or("", FilterLine::text))
                    ),
                    t.muted,
                ),
                body,
            );
            return;
        }
        if rows.is_empty() {
            // An empty tab says why and names the key that helps
            // (design.md, NEX-259).
            let (unread, searches) = self.unread_searches();
            let snoozed = self.shown.as_ref().map_or(0, |s| s.snoozed.len());
            let text = if self.snoozed {
                "   No PR is snoozed. z on a row snoozes it until it changes.".to_owned()
            } else if unread > 0 {
                format!(
                    "   No PR found yet: {unread} of {searches} searches not read yet. r syncs them."
                )
            } else if snoozed > 0 {
                format!("   Nothing waits on you. {snoozed} snoozed: tab shows them.")
            } else {
                "   Nothing waits on you.".to_owned()
            };
            frame.render_widget(Line::styled(text, t.muted), body);
            return;
        }
        let c = Columns::new(cols, &rows, self.why_widest, ctx.now_ms);
        let [heads, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        frame.render_widget(Self::heads(c, t), heads);
        let places = places(&rows);
        let height = usize::from(body.height).max(1);
        self.page.set(height.saturating_sub(1).max(1));
        let at = places
            .iter()
            .position(|p| *p == Place::Row(self.sel))
            .unwrap_or(0);
        let mut top = self.top.get().min(places.len().saturating_sub(1));
        // The chosen row's lane head shows when the row is the lane's first.
        let first = if at > 0 && height > 1 && matches!(places[at - 1], Place::Lane(..)) {
            at - 1
        } else {
            at
        };
        if first < top {
            top = first;
        } else if at >= top + height {
            top = at + 1 - height;
        }
        self.top.set(top);
        let shown = places.iter().skip(top).take(height);
        let oldest = rows.iter().filter_map(|r| asked_at(r)).min();
        let lines: Vec<Line> = shown
            .clone()
            .enumerate()
            .map(|(y, p)| match *p {
                Place::Lane(lane, n) => Self::lane_line(lane, n, oldest, ctx.now_ms, t),
                Place::Row(k) => {
                    let chosen = k == self.sel;
                    if chosen {
                        ctx.select_row(body, y);
                    }
                    let mut line = Self::row_line(rows[k], c, chosen, ctx);
                    let id = &rows[k].pr.id;
                    // Changed by a read, not chosen yet (NEX-255).
                    if !chosen && self.marks.contains(id) {
                        line.spans[0] = Span::styled(format!(" {}", t.icons.mark), t.new);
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
        // Each row's ref links to its PR (NEX-84).
        for (p, y) in shown.zip(body.y..body.bottom()) {
            let Place::Row(k) = *p else { continue };
            let r = rows[k];
            ctx.link(
                Rect {
                    y,
                    height: 1,
                    ..body
                },
                r.pr.pr_ref.to_string(),
                Page::Pr {
                    repo: r.pr.pr_ref.full_name.clone(),
                    number: r.pr.pr_ref.number,
                    files: false,
                },
            );
        }
    }
}
