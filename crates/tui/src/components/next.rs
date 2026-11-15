//! `:next` (NEX-64): the PRs that wait on me, each with its reasons, in
//! the founder's order: others first, then mine. From the cache; the
//! session syncs the three built-in searches when they are stale, and on
//! `r`. `z` snoozes the chosen PR until its head, CI or review changes.
//! Two tabs, with the PR list's tab keys (NEX-158): what waits on me, and
//! the snoozed PRs, where `z` wakes one. `Z` switches too. Stale review
//! requests fold into one line at their lane's end; `l` and `h` unfold
//! and fold them (NEX-341).

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::changes::Change;
use ngt_core::links::Issue;
use ngt_core::merge::Blocker;
use ngt_core::next::{Lane, NextRow, Reason, Shown};
use ngt_core::review::ReviewNow;
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::facets;
use super::filter_line::{self, FilterLine};
use super::landed::share_title;
use super::status::{Fresh, NOT_KNOWN, filter_fact};
use super::text::{clean, fit, width, wrap_line};
use super::{Component, Ctx, Fact};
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
const LOOKED: usize = 13;
const DIFF: usize = 14;
const CHECKS: usize = 15;
const PREVIEW: usize = 16;
const SCROLL_PREVIEW: usize = 17;
const FOLD: usize = 18;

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
    /// New since you looked (design.md's `new` role, NEX-261).
    New,
}

/// Threads that wait on my reply, in words (NEX-343): `2 threads wait
/// on you, 1 from a bot`.
fn replies_words(w: ngt_core::next::Replies) -> String {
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
        Lane::WaitingOnMe => t.body,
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
/// come last in their lane, under their line.
fn places(rows: &[&NextRow], folded: usize) -> Vec<Place> {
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
    fn new(cols: usize, rows: &[&NextRow], widest: (usize, usize), now_ms: i64) -> Self {
        let (why_widest, who_widest) = widest;
        let most = if cols >= WIDE { REF_W } else { REF_NARROW };
        let pr_widest = rows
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
            .max(2);
        let pr = pr_widest.min(most);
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
            // The cursor in the first cell (NEX-288), ` C Rᵇ ` glyphs, a
            // gap before each column, and one free cell at the end.
            1 + 6 + pr + 2 + 2 + why + if who > 0 { 2 + who } else { 0 } + 2 + age + 1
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
        // Under `WIDE`, the reasons take the title's cells over
        // `TITLE_MIN` too (NEX-342): the preview leaves the rows 119
        // cells on a screen of 200.
        if who == 0 && c.title > TITLE_MIN {
            let more = why_widest
                .min(REASONS_MAX)
                .saturating_sub(c.why)
                .min(c.title - TITLE_MIN);
            c.why += more;
            c.title -= more;
        }
        if c.title < 12 {
            c.pr = pr.min(12);
            c.title = cols.saturating_sub(fixed(c.pr, c.why));
        }
        share_title(
            cols,
            &mut c.title,
            &mut [(&mut c.pr, pr_widest), (&mut c.who, who_widest)],
        );
        c
    }
}

/// Who wrote the PR, as its row says it: the PR list's author cell.
fn who_of(row: &NextRow) -> String {
    super::text::author_label(row.pr.author_login.as_deref(), row.pr.author_kind).0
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

/// How long my review has waited (NEX-261); else when the PR changed, or
/// how old the merge facts behind its reason are, and whether that is a
/// warning (founder, 2026-10-01; NEX-126).
fn age_of(row: &NextRow, now_ms: i64) -> (String, bool) {
    // How long my review or my reply waits (NEX-343).
    if let Some(at) = row.waits_since_ms() {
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
    /// The chosen row's group line the cursor is on; `None`: the row.
    group: Option<usize>,
    /// A group's PRs (NEX-261), and where each group's popup was last.
    popup: Option<GroupPopup>,
    popup_memory: super::popup::Memories<IssueKey, PrKey>,
    top: Cell<usize>,
    /// Rows on screen less one, from the last draw: a page (NEX-231).
    page: Cell<usize>,
    /// The `/` filter (NEX-159), and the positions in the tab's rows
    /// that pass it and show.
    query: Option<FilterLine<NextRow>>,
    facets: facets::Picker,
    /// The values the session sent, for the filter's popup (NEX-179).
    values: std::sync::Arc<ngt_core::complete::Values>,
    passing: Vec<usize>,
    /// The stale requests that pass the filter and the scope, folded
    /// into one line (NEX-341); how many there are, folded or not, in
    /// the queue's tab; whether `l` unfolded them.
    folded: Vec<usize>,
    stale: usize,
    unfolded: bool,
    /// The scope every view applies (NEX-321); the tab's rows that pass
    /// the `/` filter but not the scope; the queue's and the snoozed
    /// rows in the scope.
    scope: ngt_core::scope::Active,
    outside: usize,
    held: (usize, usize),
    /// The widest reasons of the rows that pass (`why_width`), measured
    /// when they change, not at each frame: 6,000 rows took 6 ms.
    why_widest: usize,
    /// The widest author shown (NEX-283), measured as `why_widest`.
    who_widest: usize,
    /// The time of the last frame: `ci:` filters on the CI shown then.
    now_ms: Cell<i64>,
    /// Rows a new read changed, not chosen yet, and their tints (NEX-259,
    /// founder 2026-11-02: the list's change marks, NEX-255).
    marks: std::collections::HashSet<ngt_proto::PrId>,
    tints: std::collections::HashMap<ngt_proto::PrId, (Change, Cell<Option<i64>>)>,
    /// The last known conflict answer of each row's head (NEX-412).
    merges: ngt_core::changes::Merges,
    /// The last read changed more rows than `TINTS_AT_MOST`.
    burst: bool,
    /// The first read on its way (NEX-259): nothing for 300 ms, then the
    /// label with the seconds so far.
    wait: super::status::Wait,
    /// The queue's review requests that wait on me, how many of them
    /// have a known time, and when the oldest known one was asked
    /// (NEX-291): measured when a queue comes, not at each frame.
    asks: (usize, usize, Option<i64>),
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
        let changed = ngt_core::changes::of(
            old.queue.rows.iter().map(|r| &r.pr),
            shown.queue.rows.iter().map(|r| &r.pr),
            self.now_ms.get(),
            &mut self.merges,
        );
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
                        ngt_core::grammar::PrTarget::Ref {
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

    /// The cursor's places in order: each row, then its groups.
    fn stops(&self) -> Vec<(usize, Option<usize>)> {
        self.rows()
            .iter()
            .enumerate()
            .flat_map(|(k, r)| {
                std::iter::once((k, None)).chain((0..groups(r).count()).map(move |g| (k, Some(g))))
            })
            .collect()
    }

    /// Move the cursor `by` places, rows and groups alike.
    fn step(&mut self, by: isize) {
        let stops = self.stops();
        let Some(at) = stops.iter().position(|s| *s == (self.sel, self.group)) else {
            self.group = None;
            return;
        };
        let to = at
            .saturating_add_signed(by)
            .min(stops.len().saturating_sub(1));
        (self.sel, self.group) = stops[to];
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
            group: None,
            popup: None,
            popup_memory: super::popup::Memories::new(super::popup::PRS_KEPT),
            top: Cell::new(0),
            page: Cell::new(20),
            query: None,
            facets: facets::Picker::default(),
            values: std::sync::Arc::default(),
            passing: Vec::new(),
            folded: Vec::new(),
            stale: 0,
            unfolded: false,
            scope: ngt_core::scope::Active::Off,
            outside: 0,
            held: (0, 0),
            why_widest: 0,
            who_widest: 0,
            now_ms: Cell::new(0),
            marks: Default::default(),
            tints: Default::default(),
            merges: Default::default(),
            burst: false,
            wait: super::status::Wait::default(),
            asks: (0, 0, None),
            pane: super::preview::Pane::default(),
            prefetch: Default::default(),
        }
    }

    /// The values count the folded rows too: the term keeps them.
    fn facet_data(&self) -> ngt_core::filter::Facets {
        let all = self.tab_rows();
        let rows = self
            .passing
            .iter()
            .chain(&self.folded)
            .filter_map(|&i| all.get(i));
        ngt_core::filter::Facets::for_rows(rows, self.now_ms.get())
    }

    /// The tab's rows that pass the filter and the scope, folded or not.
    fn matched(&self) -> usize {
        self.passing.len() + self.folded.len()
    }

    /// The tab's rows, before the filter.
    fn tab_rows(&self) -> &[NextRow] {
        match &self.shown {
            Some(s) if self.snoozed => &s.snoozed,
            Some(s) => &s.queue.rows,
            None => &[],
        }
    }

    /// The tab's rows in the scope (NEX-321), before the `/` filter.
    fn tab_held(&self) -> usize {
        if self.snoozed {
            self.held.1
        } else {
            self.held.0
        }
    }

    /// `2 more wait on you outside scope work · S changes the scope`:
    /// what the scope hides is never silent (NEX-321).
    fn outside_line(&self, t: &crate::theme::Theme) -> Option<Line<'static>> {
        let label = clean(self.scope.scope().filter(|_| self.outside > 0)?.label());
        let n = self.outside;
        let what = if self.snoozed {
            format!("   {n} more snoozed outside scope {label} · ")
        } else {
            let wait = if n == 1 { "waits" } else { "wait" };
            format!("   {n} more {wait} on you outside scope {label} · ")
        };
        Some(Line::from(vec![
            Span::styled(what, t.muted),
            Span::styled("S", t.key),
            Span::styled(" changes the scope", t.muted),
        ]))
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
        // The scope under the `/` filter (NEX-321).
        let scope = match filter {
            Some(f) => self.scope.under(f),
            None => self.scope.scope(),
        };
        let held = |r: &NextRow| scope.is_none_or(|s| s.holds(&r.pr.pr_ref.full_name));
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
        self.outside = outside;
        self.held = self.shown.as_ref().map_or((0, 0), |s| {
            (
                s.queue.rows.iter().filter(|r| held(r)).count(),
                s.snoozed.iter().filter(|r| held(r)).count(),
            )
        });
        // The rows in their lanes (NEX-261), the stale last; core's
        // order within each (NEX-341).
        let mut passing = std::mem::take(&mut self.passing);
        let all = self.tab_rows();
        passing.sort_by_key(|&i| (all[i].lane(), all[i].stale));
        // The queue's stale requests fold into one line until `l`.
        let stale = if self.snoozed {
            0
        } else {
            passing.iter().filter(|&&i| all[i].stale).count()
        };
        let fold = !self.snoozed && !self.unfolded;
        let folded: Vec<usize> = passing
            .iter()
            .copied()
            .filter(|&i| fold && all[i].stale)
            .collect();
        passing.retain(|&i| !(fold && all[i].stale));
        let widest = |cells: &dyn Fn(&NextRow) -> usize| {
            passing.iter().map(|&i| cells(&all[i])).max().unwrap_or(0)
        };
        let (why, who) = (widest(&Self::why_width), widest(&|r| width(&who_of(r))));
        self.why_widest = why;
        self.who_widest = who;
        self.passing = passing;
        self.folded = folded;
        self.stale = stale;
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
            // The arrows in the filter move by rows: off a group's line.
            filter_line::Step::Move(KeyCode::Up) => {
                self.group = None;
                self.sel = self.sel.saturating_sub(1);
            }
            filter_line::Step::Move(_) => {
                self.group = None;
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
        // The head moved since I opened its diff (NEX-261, founder
        // 2026-11-02): after the gates, in the tone of what is new.
        let looked = (row.changed_since_looked() == Some(true))
            .then(|| ("changed since you looked".to_owned(), Tone::New));
        if row.gates.is_empty() {
            let mut out = vec![(Self::reason_words(&row.reasons), Tone::Lane)];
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
                _ => out.push((Self::reason_words(std::slice::from_ref(r)), Tone::Lane)),
            }
        }
        out
    }

    /// The preview's top block (founder, 2026-11-05): why the row is
    /// next, from the row, at `cols`. Below it, the row's PR.
    fn preview_top(&self, row: &NextRow, ctx: &Ctx<'_>, cols: usize) -> super::preview::Top {
        use super::preview::fact;
        let t = ctx.theme;
        let now = ctx.now_ms;
        let lane = row.lane();
        let mut lines = super::preview::ref_line(&row.pr, ctx, cols);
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
            };
            why.push(Span::styled(clean(&text), style));
        }
        lines.extend(fact("Why", why, cols, t));
        let mut queue = vec![Span::styled(lane_name(lane).to_lowercase(), t.muted)];
        if let Some(at) = row.asked_at_ms() {
            queue.push(Span::styled(
                format!(" · your review asked {}", crate::format::ago(now, at)),
                t.muted,
            ));
        }
        // NEX-343: how long the oldest reply waits on me.
        if let Some(w) = row.replies() {
            queue.push(Span::styled(
                format!(" · oldest reply {}", crate::format::ago(now, w.since_ms)),
                t.muted,
            ));
        }
        lines.extend(fact("Lane", queue, cols, t));
        if self.snoozed {
            lines.extend(fact(
                "Snoozed",
                vec![Span::styled(
                    "until its head, CI or review changes, or a new reply waits · z wakes it",
                    t.muted,
                )],
                cols,
                t,
            ));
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
            // Only threads behind it: no merge reason, and replies.
            let merge = row.replies().is_none()
                || row.reasons.iter().any(|r| {
                    matches!(
                        r,
                        Reason::Blocked(_) | Reason::InMergeQueue(_) | Reason::ReadyToMerge
                    )
                });
            lines.extend(fact(
                "Facts",
                vec![Span::styled(
                    format!(
                        "read {}: {} may have changed",
                        crate::format::ago(now, at),
                        if merge {
                            "the merge state"
                        } else {
                            "its threads"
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
                Reason::Replies(w) => replies_words(*w),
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
        let why_style = lane_style(row, t);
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
        // A draft says so, as in the list (NEX-341).
        if row.pr.is_draft {
            tag.push_str("[draft] ");
        }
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
            Span::styled(short_ref(row, c.pr, ell), dim(t.muted)),
            Span::raw("  "),
            Span::styled(tag, dim(t.body)),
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
                Tone::New => t.new,
            };
            why.push(Span::styled(clean(&text), dim(style)));
        }
        let why = crate::components::status::fit_line(Line::from(why), c.why, ell);
        let pad = c.why.saturating_sub(why.width());
        spans.extend(why.spans);
        spans.push(Span::raw(" ".repeat(pad)));
        if c.who > 0 {
            let (who, style) =
                super::text::author_cell(row.pr.author_login.as_deref(), row.pr.author_kind, t);
            spans.push(Span::raw("  "));
            spans.push(Span::styled(fit(&who, c.who, ell), dim(style)));
        }
        spans.push(Span::styled(format!("  {age:>w$}", w = c.age), age_style));
        Line::from(spans)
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
        let whos: Vec<(String, Style)> = p
            .issue
            .prs
            .iter()
            .map(|pr| super::text::author_cell(pr.author.as_deref(), pr.author_kind, t))
            .collect();
        let who_w = whos
            .iter()
            .map(|(w, _)| width(w))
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
            .zip(&whos)
            .map(|((pr, r), (who, who_style))| {
                let (ci, ci_style) = t.ci(pr.ci);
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
                Line::from(vec![
                    Span::raw(" "),
                    Span::styled(ci, ci_style),
                    Span::raw(" "),
                    Span::styled(rv, rv_style),
                    Span::raw("  "),
                    Span::styled(fit(r, ref_w, ell), t.muted),
                    Span::raw("  "),
                    Span::styled(title, if this { t.muted } else { Style::default() }),
                    Span::raw("  "),
                    Span::styled(fit(who, who_w, ell), *who_style),
                    Span::styled(format!("  {age:>age_w$}"), t.muted),
                ])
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
        let mut text = format!(
            "{:7}{}  {}  {}",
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
    /// WAITING ON ME how long the oldest known request waits; for
    /// RETURNED TO YOU the oldest reply (NEX-343).
    fn lane_line(
        lane: Lane,
        n: usize,
        oldest: Option<i64>,
        now_ms: i64,
        t: &crate::theme::Theme,
    ) -> Line<'static> {
        let count = if lane == Lane::WaitingOnMe {
            t.accent
        } else {
            t.muted
        };
        let mut spans = vec![
            Span::styled(format!("  {}", lane_name(lane)), t.faint),
            Span::styled(format!("  {n}"), count),
        ];
        if let Some(at) = oldest.filter(|_| matches!(lane, Lane::WaitingOnMe | Lane::Returned)) {
            spans.push(Span::styled(
                format!(" · oldest waits {}", crate::format::age(now_ms, at)),
                t.muted,
            ));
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
        let keep = match rows.get(self.sel) {
            Some(r) if !unfold && r.stale => rows[..self.sel]
                .iter()
                .rev()
                .find(|r| !r.stale)
                .map(|r| r.pr.id.clone()),
            r => r.map(|r| r.pr.id.clone()),
        };
        let moves = rows
            .get(self.sel)
            .is_some_and(|r| keep.as_ref() != Some(&r.pr.id));
        let first_stale = rows.iter().position(|r| r.stale);
        self.unfolded = unfold;
        // Off a group line of a row that folds.
        if moves {
            self.group = None;
        }
        self.refilter(keep.clone());
        // No row before them: the row after them, in their place.
        if keep.is_none()
            && let Some(at) = first_stale
        {
            self.sel = at.min(self.passing.len().saturating_sub(1));
            self.group = None;
        }
    }

    fn header(&self, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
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
        // A search that never synced may hold PRs that wait on me: the
        // count is not known, never 0 (NEX-231).
        let (unread, searches) = self.unread_searches();
        let waiting = if unread > 0 {
            t.icons.unknown.to_owned()
        } else {
            self.held.0.to_string()
        };
        // The tabs, as landed's (founder, 2026-11-02): one helper. They
        // count the rows in the scope (NEX-321).
        let tabs = [
            super::tabs::Tab {
                name: "Waiting on me",
                count: waiting,
                tone: t.muted,
                short: false,
            },
            super::tabs::Tab {
                name: "Snoozed",
                count: self.held.1.to_string(),
                tone: t.muted,
                short: false,
            },
        ];
        let mut spans = Vec::new();
        if self.snoozed {
            spans.push(Span::raw(" · each comes back when it changes"));
        }
        if !self.snoozed && unread > 0 {
            spans.push(Span::styled(
                format!(" · {unread} of {searches} searches not read yet"),
                t.warn,
            ));
        }
        // Each PR once, what is not known, and the key when a sync reads
        // it (NEX-342): CI or a review GitHub did not give stays unknown.
        let u = &q.unknown;
        if u.prs > 0 {
            let what: Vec<&str> = [
                (u.merge_not_read, "merge"),
                (u.state_not_known, "CI or review"),
                (u.review_not_known, "your review"),
                (u.threads_not_read, "threads"),
            ]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(_, what)| what)
            .collect();
            spans.push(Span::styled(
                format!(" · {} not known ({})", u.prs, what.join(", ")),
                t.warn,
            ));
            if (u.merge_not_read > 0 || u.threads_not_read > 0)
                && self.rate_held(ctx.now_ms).is_none()
            {
                spans.extend([
                    Span::styled(" · ", t.muted),
                    Span::styled("r", t.key),
                    Span::styled(" syncs", t.muted),
                ]);
            }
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
        let on = usize::from(self.snoozed);
        let mut out = vec![super::tabs::line(t, &tabs, on, spans, cols)];
        // The header says it failed; here is why.
        if let Some(p) = &self.problem {
            out.push(Line::styled(
                format!(" {} {}", t.icons.bad, clean(p)),
                t.alert,
            ));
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
            .filter_map(|(_, s)| ngt_core::session::rate_hold(s.as_ref()?, now_ms))
            .max()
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
        let found = before
            .as_ref()
            .and_then(|id| rows.iter().position(|r| r.pr.id == *id));
        let sel = found.unwrap_or(self.sel).min(rows.len().saturating_sub(1));
        // On a group line: it stays when its row does and still has it.
        let group = self
            .group
            .filter(|g| found.is_some() && *g < rows.get(sel).map_or(0, |r| groups(r).count()));
        self.sel = sel;
        self.group = group;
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

    fn outside_scope(&self, scope: &ngt_core::scope::Scope) -> bool {
        self.query
            .as_ref()
            .is_some_and(|q| scope.asked_outside(q.applied()))
    }

    fn scope_tally(&self) -> Option<ngt_core::scope::Tally> {
        self.shown.as_ref()?;
        let filter = self.query.as_ref().map(FilterLine::applied);
        let now = self.now_ms.get();
        let mut tally = ngt_core::scope::Tally::new(
            filter
                .into_iter()
                .flat_map(|f| f.full_repos().map(str::to_owned)),
        );
        for r in self.tab_rows() {
            if filter.is_some_and(|f| !f.matches(r, now)) {
                continue;
            }
            tally.add(&r.pr.pr_ref.full_name);
        }
        Some(tally)
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("next"))
    }

    fn take_message(&mut self) -> Option<super::status::Message> {
        self.pane.take_note()
    }

    /// The chosen row and the rows ahead of it (NEX-94, #460): `:next`
    /// is where the user picks the PR they open next.
    fn wants_prefetch(&mut self) -> Option<Command> {
        use ngt_core::cache::PrefetchWant;
        let ahead = self.prefetch.rows(Some(self.sel), self.passing.len());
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
        let showing = match (self.matched(), self.snoozed) {
            // The tab counts the snoozed: a value has 20 to 28 cells.
            (n, false) if n == self.tab_held() && self.outside > 0 => {
                format!("{waiting} waiting{outside}")
            }
            (n, _) if n == self.tab_held() => {
                format!("{waiting} waiting, {snoozed} snoozed{outside}")
            }
            (n, false) => format!("{n} of {waiting} waiting{outside}"),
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
            Fact::new("showing", showing),
            Fact::new("oldest", oldest),
            Fact::new("filter", filter),
        ]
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
            FOLD => self.stale > 0,
            CLEAR => self.query.is_some(),
            // Only where the preview fits (NEX-44, as the list's).
            PREVIEW => self.pane.room(),
            SCROLL_PREVIEW => self.pane.on() && self.chosen().is_some(),
            LOOKED => self
                .chosen()
                .is_some_and(|r| r.changed_since_looked() == Some(true)),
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
        self.popup.is_some()
            || self.facets.is_open()
            || self.query.as_ref().is_some_and(FilterLine::editing)
    }

    /// A group's popup is a menu: no input line.
    fn has_input(&self) -> bool {
        self.popup.is_none() && self.typing()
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
            (MOVE, KeyCode::Char('k') | KeyCode::Up) => self.step(-1),
            (MOVE, _) => self.step(1),
            (ENDS | PAGE, _) => {
                self.group = None;
                match (index, key.code) {
                    (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.sel = 0,
                    (ENDS, _) => self.sel = len.saturating_sub(1),
                    (_, KeyCode::PageUp) => self.sel = self.sel.saturating_sub(self.page.get()),
                    _ => self.sel = (self.sel + self.page.get()).min(len.saturating_sub(1)),
                }
            }
            (OPEN, _) if self.group.is_some() => {
                return self.open_group(self.group.unwrap_or(0));
            }
            (OPEN, _) => {
                return self
                    .chosen()
                    .map_or(Action::Consumed, |r| Action::Open(Box::new(r.pr.clone())));
            }
            (DIFF, _) => {
                return self
                    .chosen()
                    .map_or(Action::Consumed, |r| Action::Diff(Box::new(r.pr.clone())));
            }
            (CHECKS, _) => {
                return self
                    .chosen()
                    .map_or(Action::Consumed, |r| Action::Ci(Box::new(r.pr.clone())));
            }
            (SNOOZE, _) => {
                return self.chosen().map_or(Action::Consumed, |r| {
                    Action::Send(Command::Snooze {
                        id: r.pr.id.clone(),
                        fingerprint: (!self.snoozed).then(|| r.fingerprint()),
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
                    self.group = None;
                    self.top.set(0);
                    self.refilter(back);
                }
            }
            (SYNC, _) => return Action::Send(Command::Next { sync: true }),
            (FOLD, code) => self.fold(code == KeyCode::Char('l')),
            (PREVIEW, _) => return Action::Send(self.pane.toggle('p')),
            (SCROLL_PREVIEW, code) => self.pane.scroll(code == KeyCode::Char('J')),
            (FACETS, _) => self.facets.open(
                self.facet_data(),
                self.query.as_ref().map_or("", FilterLine::text),
            ),
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => {
                let before = self.chosen().map(|r| r.pr.id.clone());
                self.query = None;
                self.refilter(before);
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
        if let Update::Next {
            shown,
            syncing,
            problem,
        } = event
        {
            let before = self.chosen().map(|r| r.pr.id.clone());
            self.note_changes(shown);
            let asks = shown
                .queue
                .rows
                .iter()
                .filter(|r| r.reasons.contains(&Reason::ReviewRequested));
            let known: Vec<i64> = asks.clone().filter_map(NextRow::asked_at_ms).collect();
            self.asks = (asks.count(), known.len(), known.into_iter().min());
            self.shown = Some(Arc::clone(shown));
            self.syncing = *syncing;
            self.problem = problem.clone();
            self.refilter(before);
        }
        if let Update::Scope(scope) = event {
            let before = self.chosen().map(|r| r.pr.id.clone());
            self.scope = scope.clone();
            self.refilter(before);
        }
        if let Update::NextFailed { problem } = event {
            self.syncing = false;
            self.problem = Some(problem.clone());
        }
        if self.facets.is_open() && matches!(event, Update::Next { .. }) {
            self.facets.refresh(
                self.facet_data(),
                self.query.as_ref().map_or("", FilterLine::text),
            );
        }
        self.pane.update(event);
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(p) = &self.popup {
            self.render_popup(frame, area, ctx, p);
            return;
        }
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
        let mut lines = self.header(ctx, cols);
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
                    (self.matched(), self.tab_held()),
                );
                body
            }
            _ => body,
        };
        let rows = self.rows();
        let within = self
            .scope
            .scope()
            .filter(|_| self.outside > 0)
            .map(|s| format!(" in scope {}", clean(s.label())))
            .unwrap_or_default();
        if rows.is_empty() && self.folded.is_empty() && self.tab_held() > 0 {
            let mut lines = vec![Line::styled(
                format!(
                    "   No PR matches /{}{within}. Esc clears the filter.",
                    clean(self.query.as_ref().map_or("", FilterLine::text))
                ),
                t.muted,
            )];
            lines.extend(self.outside_line(t));
            frame.render_widget(Paragraph::new(lines), body);
            return;
        }
        if rows.is_empty() && self.folded.is_empty() {
            // An empty tab says why and names the key that helps
            // (design.md, NEX-259).
            let (unread, searches) = self.unread_searches();
            let snoozed = self.shown.as_ref().map_or(0, |s| s.snoozed.len());
            let snoozed = if self.scope.scope().is_some() {
                self.held.1
            } else {
                snoozed
            };
            let text = if self.snoozed {
                format!("   No PR is snoozed{within}. z on a row snoozes it until it changes.")
            } else if unread > 0 {
                let next = match self.rate_held(ctx.now_ms) {
                    Some(at) => format!(
                        "Rate limited: wait {}.",
                        super::pr_list::wait(ctx.now_ms, at)
                    ),
                    None => "r syncs them.".to_owned(),
                };
                format!("   No PR found yet: {unread} of {searches} searches not read yet. {next}")
            } else if snoozed > 0 {
                format!("   Nothing waits on you{within}. {snoozed} snoozed: tab shows them.")
            } else {
                format!("   Nothing waits on you{within}.")
            };
            let mut lines = vec![Line::styled(text, t.muted)];
            lines.extend(self.outside_line(t));
            frame.render_widget(Paragraph::new(lines), body);
            return;
        }
        // What the scope hides, under the rows (NEX-321).
        let outside = self.outside_line(t);
        let [body, below] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(u16::from(outside.is_some())),
        ])
        .areas(body);
        if let Some(line) = outside {
            frame.render_widget(line, below);
        }
        // The preview beside the rows (founder, 2026-11-05).
        let body = match self.chosen() {
            Some(row) if self.pane.on() => self.pane.render(
                frame,
                body,
                |w| self.preview_top(row, ctx, w),
                super::preview::Below::Row(&row.pr),
                ctx,
            ),
            _ => body,
        };
        let cols = usize::from(body.width.max(1));
        let widest = (self.why_widest, self.who_widest);
        let c = Columns::new(cols, &rows, widest, ctx.now_ms);
        let [heads, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        frame.render_widget(Self::heads(c, t), heads);
        let places = places(&rows, self.folded.len());
        let height = usize::from(body.height).max(1);
        self.page.set(height.saturating_sub(1).max(1));
        let here = match self.group {
            Some(g) => Place::Group(self.sel, g),
            None => Place::Row(self.sel),
        };
        let at = places.iter().position(|p| *p == here).unwrap_or(0);
        let mut top = self.top.get().min(places.len().saturating_sub(1));
        // The chosen row's lane head shows when the row is the lane's
        // first, and the stale line when it is their first.
        let first =
            if at > 0 && height > 1 && matches!(places[at - 1], Place::Lane(..) | Place::Stale(..))
            {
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
        // The lane's head speaks for its folded rows too.
        let all = self.tab_rows();
        let oldest = |lane: Lane| {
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
                Place::Lane(lane, n) => Self::lane_line(lane, n, oldest(lane), ctx.now_ms, t),
                Place::Stale(n, folded) => Self::stale_line(n, folded, cols, t),
                Place::Group(k, g) => {
                    let chosen = here == Place::Group(k, g);
                    if chosen {
                        ctx.select_row(body, y);
                    }
                    let issue = groups(rows[k]).nth(g).expect("a group");
                    let line = Self::group_line(issue, rows[k], chosen, cols, t);
                    if chosen { line.style(t.selected) } else { line }
                }
                Place::Row(k) => {
                    let chosen = here == Place::Row(k);
                    if chosen {
                        ctx.select_row(body, y);
                    }
                    let mut line = Self::row_line(rows[k], c, chosen, ctx);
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
