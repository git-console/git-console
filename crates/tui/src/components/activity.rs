//! `:activity` (NEX-49): what happened in my repos — pushes, force pushes
//! and merges — newest first, grouped by local day, with a rule where I
//! last looked. Branch events show only when asked for (founder,
//! 2026-09-26). The header says how far the feed can be trusted.

use crossterm::event::KeyCode;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use ngt_core::events::by_pr::{self, Group as PrGroup};
use ngt_core::events::{EventRecord, Feed, FeedRow, Filter, Since};
use ngt_core::grammar::PrTarget;
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ngt_proto::AuthorKind;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::facets;
use super::filter_line::{self, FilterLine};
use super::landed::{REPO_W, TITLE_CAP, TITLE_MIN, share_over};
use super::status::{
    Fresh, Message, NOT_KNOWN, READ_FAILED, SYNC_FAILED, count, feeds_stale_after_ms, filter_fact,
    partial_empty,
};
use super::text::{clean, fit, right, width, wrap_indented};
use super::{Component, Ctx, Fact};
use crate::action::{Action, Goal};
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, Group, HELP_ONLY, Key};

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
    // NEX-231: as in landed, Enter opens the event's PR.
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "open PR",
        priority: 1,
        group: Group::Navigate,
        short: "open PR",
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
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "newest/oldest",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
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
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 3,
        group: Group::Act,
        short: "browser",
    },
    // NEX-314: what a push changed, as `i` in `:next` and the diff: the
    // PR's versions compare from the head before the push to the head
    // after it.
    Entry {
        keys: &[Key::char('i')],
        hint: "i",
        label: "what changed",
        // Below `o` (3): a key that works never gives way to `i`'s blank
        // cell on a row it cannot use (review of #470).
        priority: 4,
        group: Group::Act,
        short: "what changed",
    },
    // NEX-159: the list's `/`, with the feed's own fields.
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
    Entry {
        keys: &[Key::char('m')],
        hint: "m",
        label: "older",
        priority: 2,
        group: Group::View,
        short: "older",
    },
    crate::keys::COPY,
    // NEX-289: the event's PR's diff and checks, as in the list.
    crate::keys::DIFF,
    crate::keys::CHECKS,
    // The preview, as the list's (founder, 2026-11-05).
    crate::keys::PREVIEW,
    crate::keys::SCROLL_PREVIEW,
    // NEX-314: every event, or one line per PR, as landed's tabs.
    Entry {
        keys: &[
            Key::plain(KeyCode::Tab),
            Key::plain(KeyCode::BackTab),
            Key::char('1'),
            Key::char('2'),
        ],
        hint: "tab/1-2",
        label: "events or by PR",
        priority: 3,
        group: Group::Navigate,
        short: "tabs",
    },
];

const MOVE: usize = 0;
const OPEN: usize = 1;
const PAGE: usize = 2;
const ENDS: usize = 3;
const SYNC: usize = 4;
const BROWSE: usize = 5;
const COMPARE: usize = 6;
const FILTER: usize = 7;
const CLEAR: usize = 8;
const FACETS: usize = 9;
const OLDER: usize = 10;
const DIFF: usize = 12;
const CHECKS: usize = 13;
const PREVIEW: usize = 14;
const SCROLL_PREVIEW: usize = 15;
const TAB: usize = 16;

/// The tabs (NEX-314): every event, or one line per PR.
const TABS: [&str; 2] = ["Events", "By PR"];
const BY_PR: usize = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Day(Date),
    Event(usize),
    /// A group of the "By PR" tab, by place in `groups`.
    Group(usize),
}

pub struct ActivityView {
    filter: Filter,
    /// The filter it opened with: `m` widens `filter`, never this, so
    /// `A` or `L` still finds the view (NEX-278).
    opened: Filter,
    feed: Option<Feed>,
    widest: Widest,
    error: Option<String>,
    /// The first read on its way (NEX-255).
    wait: super::status::Wait,
    rows: Vec<Row>,
    /// The first row on screen, and the chosen event's row (NEX-70: `o`
    /// opens it).
    top: usize,
    sel: usize,
    page: std::cell::Cell<usize>,
    /// What the last key did, for the header (NEX-157).
    note: Option<Message>,
    /// The PR that Enter asked for, until it opens or fails (NEX-231).
    finding: Option<PrTarget>,
    /// The push `i` compares, while its PR is found (NEX-314), and the
    /// compare to open when it is.
    comparing: Option<(PrTarget, Push)>,
    then: Option<Action>,
    /// My world's sync runs now (NEX-157).
    reading: bool,
    /// The user's time zone: days and clock times are local.
    tz: TimeZone,
    /// The looks this view opened with: refreshes keep its window and
    /// marks (NEX-60). `None` until the first answer, and again when the
    /// view comes back after the user left it (NEX-354).
    pinned: Option<Option<ngt_core::events::Looks>>,
    /// The `/` filter over the events read (NEX-159), and how many pass.
    query: Option<FilterLine<FeedRow>>,
    facets: facets::Picker,
    /// The values the session sent, for the filter's popup (NEX-179).
    values: std::sync::Arc<ngt_core::complete::Values>,
    /// The scope (NEX-321): the session reads the feed under it.
    scope: ngt_core::scope::Active,
    passing: usize,
    /// A row shown has a known PR, or a page `o` opens, or a push `i`
    /// compares: Enter, `o` and `i` keep their cells on the others
    /// (NEX-280). Set where the rows are built, never in a frame.
    any_pr: bool,
    any_page: bool,
    any_push: bool,
    /// The feed's heat by weekday and local hour (NEX-263), built when
    /// a feed arrives, never in a frame.
    heat: Option<HeatGrid>,
    /// The chosen event's preview beside the rows, from 120x30
    /// (founder, 2026-11-05); `p` hides it for the account.
    preview: super::preview::Preview,
    pane: super::preview::Shared,
    /// The PRs the session was last asked to prefetch (NEX-381).
    prefetch: super::prefetch::Prefetch,
    /// The tab on screen (NEX-314), and the events that pass `/` grouped
    /// by PR, with each group's words and how many groups all events
    /// make. Built with the rows, never in a frame.
    tab: usize,
    groups: Vec<PrGroup>,
    said: Vec<Said>,
    all_groups: usize,
    /// The groups the events that pass `/` make: By PR's tab count.
    group_count: usize,
    group_widest: GroupWidest,
}

/// What a compare of a group's heads holds when the feed was read with
/// `--actor` or `--type`: the rows lack some pushes between the heads.
const NARROWED: &str = " (every push between, by anyone)";

/// The feed was read for one actor, or for kinds that leave pushes or
/// force pushes out: its rows are not every push of a PR.
fn narrowed(f: &Filter) -> bool {
    let has = |kind: &str| f.kinds.iter().any(|k| k == kind);
    f.actor.is_some() || (!f.kinds.is_empty() && !(has("push") && has("force_push")))
}

/// What the cursor stays on when the rows are built again.
#[derive(Debug, Clone, Default)]
struct Keep {
    event: Option<String>,
    group: Option<by_pr::Key>,
}

/// What a group's row says (NEX-314), built with the groups: its title
/// and what happened.
#[derive(Debug, Clone, Default)]
struct Said {
    pr: String,
    title: String,
    what: String,
    new: bool,
}

/// The widest value of the "By PR" tab's columns, measured when the
/// groups are built.
#[derive(Debug, Clone, Copy, Default)]
struct GroupWidest {
    repo: usize,
    pr: usize,
    what: usize,
}

/// Body rows the activity view needs before it shows the heatmap
/// (NEX-263, founder 2026-11-01: on terminals of 40 rows and more, also
/// under the large header and the event's detail), so a small screen
/// keeps every row for events.
const HEAT_FROM: u16 = 24;

/// The heatmap's rows: its title, the seven days, the hours and a blank
/// line.
const HEAT_ROWS: u16 = 10;

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// The heat by weekday (Monday first) and local hour (NEX-263): each
/// cell's events and how many of its hours were read. A cell none of
/// whose hours was read has no count: it shows as not read, never as
/// none.
#[derive(Debug, Clone, PartialEq)]
struct HeatGrid {
    cells: [[(u32, u32); 24]; 7],
    /// Hours read, of all the heat's hours.
    read: usize,
    hours: usize,
}

impl HeatGrid {
    fn new(heat: &ngt_core::events::Heat, tz: &TimeZone) -> Self {
        use ngt_core::landed::HOUR_MS;
        let mut cells = [[(0u32, 0u32); 24]; 7];
        let mut read = 0;
        for (i, n) in heat.hours.iter().enumerate() {
            let Some(n) = n else { continue };
            let Some(at) = local(heat.first_ms + i as i64 * HOUR_MS, tz) else {
                continue;
            };
            let day = usize::from(at.weekday().to_monday_zero_offset().unsigned_abs());
            let hour = usize::from(at.hour().unsigned_abs());
            if let Some(c) = cells.get_mut(day).and_then(|d| d.get_mut(hour)) {
                c.0 = c.0.saturating_add(*n);
                c.1 += 1;
                read += 1;
            }
        }
        Self {
            cells,
            read,
            hours: heat.hours.len(),
        }
    }

    /// Events per read hour: how busy the cell is; `None` when not read.
    fn rate(&self, day: usize, hour: usize) -> Option<f64> {
        let (n, read) = self.cells[day][hour];
        (read > 0).then(|| f64::from(n) / f64::from(read))
    }

    /// The lines: a faint title with the scope and the legend, a row per
    /// day of 24 cells, and a blank line. A cell's level is its rate
    /// against the busiest cell's, in four steps; none is blank.
    fn lines(&self, scope: &str, cols: usize, t: &crate::theme::Theme) -> Vec<Line<'static>> {
        let shades = t.icons.shades;
        let top = shades.len().saturating_sub(1).max(1);
        let most = (0..7)
            .flat_map(|d| (0..24).map(move |h| (d, h)))
            .filter_map(|(d, h)| self.rate(d, h))
            .fold(0.0_f64, f64::max);
        // Two cells per hour when they fit, as the mockup; else one.
        let wide = cols >= 2 + 5 + 48;
        let mut title = format!(
            "  Activity by hour · last {} weeks · {scope}",
            ngt_core::events::HEAT_DAYS / 7
        );
        // Exact: a count of days would round a missing hour away.
        match self.hours - self.read {
            0 => {}
            1 => title.push_str(" · 1 hour not read"),
            n => title.push_str(&format!(" · {n} hours not read")),
        }
        let legend = format!(
            "   {} few  {} many  {} not read",
            shades[1.min(top)],
            shades[top],
            t.icons.not_read
        );
        let mut out = vec![Line::styled(title, t.faint)];
        for (d, name) in DAYS.iter().enumerate() {
            let mut spans = vec![Span::styled(format!("  {name}  "), t.faint)];
            for h in 0..24 {
                let (glyph, style) = match self.rate(d, h) {
                    None => (t.icons.not_read, t.faint),
                    Some(r) if r <= 0.0 || most <= 0.0 => (shades[0], t.accent),
                    Some(r) => {
                        let level = ((r / most) * top as f64).ceil().clamp(1.0, top as f64);
                        (shades[level as usize], t.accent)
                    }
                };
                let cell = if wide {
                    glyph.repeat(2)
                } else {
                    glyph.to_owned()
                };
                spans.push(Span::styled(cell, style));
            }
            out.push(Line::from(spans));
        }
        // The hours under their cells: 0, 6, 12 and 18.
        let cell = if wide { 2 } else { 1 };
        let mut axis = " ".repeat(7);
        for h in [0usize, 6, 12, 18] {
            let at = 7 + h * cell;
            axis.push_str(&" ".repeat(at.saturating_sub(axis.len())));
            axis.push_str(&h.to_string());
        }
        // The legend after the axis: it fits 80 columns there.
        axis.push_str(&legend);
        out.push(Line::styled(axis, t.faint));
        out.push(Line::default());
        out
    }
}

/// What a feed covers (NEX-158): one repo, or all repos of my world (the
/// repos of the sections and of `:next`).
pub(crate) fn scope(repo: Option<&str>, repos: u64) -> String {
    match (repo, repos) {
        (Some(r), _) => format!("repo {}", clean(r)),
        (None, 1) => "1 repo".to_owned(),
        (None, n) => format!("{n} repos"),
    }
}

/// How far the read of older events is (NEX-162), and the repo whose
/// history reaches back the least far: "reading history: 3 of 7 repos
/// (org/app from 5d ago)".
pub(crate) fn reading(h: &ngt_core::events::History, now_ms: i64) -> String {
    let repos = if h.repos == 1 { "repo" } else { "repos" };
    let mut text = format!("reading history: {} of {} {repos}", h.done, h.repos);
    if let Some((name, from)) = &h.behind {
        let from = match from {
            Some(at) => format!("from {}", ago(now_ms, *at)),
            None => "not read yet".to_owned(),
        };
        text.push_str(&format!(" ({} {from})", clean(name)));
    }
    text
}

fn local(ms: i64, tz: &TimeZone) -> Option<jiff::Zoned> {
    Timestamp::from_millisecond(ms)
        .ok()
        .map(|t| t.to_zoned(tz.clone()))
}

impl ActivityView {
    pub fn new(filter: Filter, tz: TimeZone) -> Self {
        Self {
            opened: filter.clone(),
            filter,
            feed: None,
            widest: Widest::default(),
            error: None,
            wait: super::status::Wait::default(),
            rows: Vec::new(),
            top: 0,
            sel: 0,
            page: std::cell::Cell::new(20),
            note: None,
            finding: None,
            comparing: None,
            then: None,
            reading: false,
            tz,
            pinned: None,
            query: None,
            facets: facets::Picker::default(),
            values: std::sync::Arc::default(),
            scope: ngt_core::scope::Active::Off,
            passing: 0,
            any_pr: false,
            any_page: false,
            any_push: false,
            heat: None,
            preview: super::preview::Preview::default(),
            pane: super::preview::Shared::default(),
            prefetch: super::prefetch::Prefetch::default(),
            tab: 0,
            groups: Vec::new(),
            said: Vec::new(),
            all_groups: 0,
            group_count: 0,
            group_widest: GroupWidest::default(),
        }
    }

    /// The preview is on screen: switched on, with room for it.
    fn preview_on(&self) -> bool {
        self.pane.on()
    }

    /// What the preview reads for `row`: its PR by number, or the commit
    /// it put on the branch (founder, 2026-11-05). A deleted branch
    /// names none.
    fn preview_key(row: &FeedRow) -> Option<super::preview::Key> {
        use super::preview::Key;
        if let Some(number) = row.pr {
            return Some(Key::Number(ngt_core::session::PrNumber {
                repo: row.repo.clone(),
                number,
            }));
        }
        let oid = row.event.after_oid.as_deref()?;
        (row.event.kind != "branch_deletion" && oid.bytes().any(|b| b != b'0')).then(|| {
            Key::Commit {
                repo: row.repo.clone(),
                oid: oid.to_owned(),
            }
        })
    }

    /// The preview's top block (founder, 2026-11-05): the event, from
    /// the row, at `cols`. Its title is the PR's, or the commit's, once
    /// read.
    fn preview_top(&self, row: &FeedRow, ctx: &Ctx<'_>, cols: usize) -> super::preview::Top {
        use super::preview::{fact, padded};
        let t = ctx.theme;
        let e = &row.event;
        let git_ref = ref_name(&e.git_ref);
        let mut head = vec![match row.pr {
            Some(n) => format!("{}#{n}", clean(&row.repo)),
            None => clean(&row.repo),
        }];
        head.push(clean(&git_ref));
        head.push(super::feed::when(e.occurred_at_ms, ctx.now_ms, &self.tz));
        let mut lines = padded(&Line::styled(head.join(" · "), t.muted), cols);
        lines.push(Line::raw(""));
        let (word, style) = kind_word(&e.kind, t);
        lines.extend(fact(
            "Event",
            vec![
                Span::styled(word.clone(), style),
                Span::styled(format!(" · {}", clean(&git_ref)), t.muted),
            ],
            cols,
            t,
        ));
        for (label, oid) in [("Before", &e.before_oid), ("After", &e.after_oid)] {
            let value = match oid.as_deref() {
                Some(o) if o.bytes().all(|b| b == b'0') => Span::styled("none", t.muted),
                Some(o) => Span::raw(o.chars().take(7).collect::<String>()),
                None => Span::styled(NOT_KNOWN, t.muted),
            };
            lines.extend(fact(label, vec![value], cols, t));
        }
        if let Some(n) = row.commits {
            lines.extend(fact("Commits", vec![Span::raw(n.to_string())], cols, t));
        }
        let actor = who_in_text(e.actor_login.as_deref(), e.actor_kind);
        lines.extend(fact("Actor", vec![Span::raw(actor)], cols, t));
        if push_of(row).is_some() {
            lines.extend(fact(
                "Compare",
                vec![
                    Span::styled("i", t.key),
                    Span::styled(" shows what changed", t.muted),
                ],
                cols,
                t,
            ));
        }
        if row.pr.is_none() && Self::page_of(row).is_ok() {
            lines.extend(fact(
                "Open",
                vec![
                    Span::styled("o", t.key),
                    Span::styled(" opens on GitHub", t.muted),
                ],
                cols,
                t,
            ));
        }
        // The event gives a useful title even when no commit is cached.
        let title = row
            .pr
            .is_none()
            .then(|| format!("{word} · {}", clean(&git_ref)));
        super::preview::Top {
            title,
            lines,
            size: row.pr.and(row.pr_size),
            size_later: row.pr_size_later,
        }
    }

    /// The feed reads one repo by name (NEX-340): the summary names it,
    /// so rows leave it out, and `f` offers no `repo:` or `org:`.
    fn one_repo(&self) -> bool {
        self.feed.as_ref().is_some_and(|f| f.filter.repo.is_some())
    }

    /// The `f` picker's values: of the events shown, or in "By PR" of
    /// the groups shown, each counted once (NEX-314): the count is what
    /// the term then keeps in the tab.
    fn facet_data(&self) -> ngt_core::filter::Facets {
        let facets = self.all_facets();
        if self.one_repo() {
            facets.without(&["repo", "org"])
        } else {
            facets
        }
    }

    fn all_facets(&self) -> ngt_core::filter::Facets {
        let Some(feed) = &self.feed else {
            return ngt_core::filter::Facets::for_rows(std::iter::empty::<&FeedRow>(), 0);
        };
        if self.tab == BY_PR {
            let views: Vec<_> = self
                .groups
                .iter()
                .map(|group| ngt_core::filter::InGroup {
                    group,
                    rows: &feed.rows,
                })
                .collect();
            return ngt_core::filter::Facets::for_rows(views.iter(), 0);
        }
        ngt_core::filter::Facets::for_rows(
            self.rows.iter().filter_map(|row| match row {
                Row::Event(i) => feed.rows.get(*i),
                _ => None,
            }),
            0,
        )
    }

    /// A step of the `/` filter (NEX-159).
    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        match step {
            filter_line::Step::Changed => self.build(),
            filter_line::Step::Cleared => {
                self.query = None;
                self.build();
            }
            filter_line::Step::Move(KeyCode::Up) => {
                self.select(self.sel.saturating_sub(1), false);
            }
            filter_line::Step::Move(_) => self.select(self.sel + 1, true),
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    /// Read again with the same window and marks. Reading is not looking:
    /// the look moves when the user leaves (`on_leave`, NEX-158).
    fn refresh(&self) -> Command {
        Command::Activity {
            filter: self.filter.clone(),
            pinned: self.pinned.clone(),
        }
    }

    /// The event the cursor is on; on a group (NEX-314), its newest
    /// event: Enter, `d`, `C` and `o` act on it as on that event's row.
    fn chosen(&self) -> Option<&FeedRow> {
        self.event_at(self.sel)
    }

    /// The event at row `at`; on a group, its newest event, as `chosen`.
    fn event_at(&self, at: usize) -> Option<&FeedRow> {
        match self.rows.get(at)? {
            Row::Event(i) => self.feed.as_ref()?.rows.get(*i),
            Row::Group(g) => self
                .feed
                .as_ref()?
                .rows
                .get(*self.groups.get(*g)?.rows.first()?),
            Row::Day(_) => None,
        }
    }

    /// The group the cursor is on, in "By PR".
    fn chosen_group(&self) -> Option<&PrGroup> {
        match self.rows.get(self.sel)? {
            Row::Group(g) => self.groups.get(*g),
            _ => None,
        }
    }

    /// What `i` compares on the chosen row (NEX-314): an event's push, or
    /// a group's first and last heads in the window.
    fn compare_target(&self) -> Option<(String, u64, Push)> {
        if self.tab == BY_PR {
            let g = self.chosen_group()?;
            let mut push = group_push(g)?;
            // A feed read with `--actor` or `--type` lacks pushes between
            // the heads: no count (review of #477).
            if self.feed.as_ref().is_some_and(|f| narrowed(&f.filter)) {
                push.kind = "pushes".to_owned();
                push.tail = NARROWED;
            }
            return Some((g.repo().to_owned(), g.pr()?, push));
        }
        let row = self.chosen()?;
        let (number, push) = push_of(row)?;
        Some((row.repo.clone(), number, push))
    }

    /// Move the cursor to the event row nearest `to`, looking in the
    /// direction of `down` first, and keep it on screen.
    fn select(&mut self, to: usize, down: bool) {
        let last = self.rows.len().saturating_sub(1);
        let to = to.min(last);
        let event = |i: &usize| matches!(self.rows.get(*i), Some(Row::Event(_) | Row::Group(_)));
        let near = if down {
            (to..=last)
                .find(event)
                .or_else(|| (0..to).rev().find(event))
        } else {
            (0..=to)
                .rev()
                .find(event)
                .or_else(|| (to..=last).find(event))
        };
        self.sel = near.unwrap_or(0);
        let page = self.page.get().max(1);
        // Keep the day header above the first event of a day in view.
        let head = if self.sel > 0 && matches!(self.rows[self.sel - 1], Row::Day(_)) {
            self.sel - 1
        } else {
            self.sel
        };
        if head < self.top {
            self.top = head;
        } else if self.sel >= self.top + page {
            self.top = self.sel + 1 - page;
        }
    }

    /// The page of an event (NEX-70, founder 2026-09-27): what a push
    /// changed, else the commit it put on the branch. A push opens the
    /// change from its old head to its new one (two dots, NEX-244): three
    /// dots diff from the merge base, and after a force push show the
    /// base's work as the push's.
    fn page_of(r: &FeedRow) -> Result<Page, &'static str> {
        let e = &r.event;
        let oid = |o: &Option<String>| o.clone().filter(|s| s.bytes().any(|b| b != b'0'));
        let (before, after) = (oid(&e.before_oid), oid(&e.after_oid));
        match (e.kind.as_str(), before, after) {
            ("branch_deletion", ..) => Err("nothing to open: the branch was deleted"),
            ("push" | "force_push", Some(from), Some(to)) => Ok(Page::Range {
                repo: r.repo.clone(),
                from,
                to,
            }),
            (_, _, Some(oid)) => Ok(Page::Commit {
                repo: r.repo.clone(),
                oid,
            }),
            _ => Err("nothing to open: this event names no commit"),
        }
    }

    /// `o` on a group of By PR has a page: its PR's, or its newest
    /// event's.
    fn group_has_page(g: &PrGroup, rows: &[FeedRow]) -> bool {
        g.pr().is_some() || g.rows.first().is_some_and(|&r| Self::has_page(&rows[r]))
    }

    /// `page_of` gives a page, without building it: an event that names
    /// a commit and did not delete its branch.
    fn has_page(r: &FeedRow) -> bool {
        let e = &r.event;
        e.kind != "branch_deletion"
            && e.after_oid
                .as_deref()
                .is_some_and(|s| s.bytes().any(|b| b != b'0'))
    }

    /// Day headers between the events that pass the filter. The cursor
    /// stays on its event.
    fn build(&mut self) {
        let keep = self.keep();
        self.build_keeping(keep);
    }

    /// What the cursor is on, to keep it there: the chosen event, and in
    /// By PR its group (review of #477: while `/` is typed, the group's
    /// newest event can stop passing; the group stays).
    fn keep(&self) -> Keep {
        Keep {
            event: self.chosen().map(|r| r.event.key.clone()),
            group: self.chosen_group().map(|g| g.key.clone()),
        }
    }

    fn build_keeping(&mut self, keep: Keep) {
        let tz = &self.tz;
        let Some(feed) = &self.feed else {
            return;
        };
        let filter = self.query.as_ref().map(FilterLine::applied);
        // No time on events: `now` does not change the answer.
        let passing: Vec<usize> = (0..feed.rows.len())
            .filter(|&i| filter.is_none_or(|f| f.matches(&feed.rows[i], 0)))
            .collect();
        // The tab's count; the groups only while By PR shows (NEX-314).
        let group_count = by_pr::count(&feed.rows, passing.iter().copied());
        let groups = if self.tab == BY_PR {
            by_pr::group(&feed.rows, passing.iter().copied())
        } else {
            Vec::new()
        };
        let all_groups = if self.tab == BY_PR && filter.is_some() {
            by_pr::count(&feed.rows, 0..feed.rows.len())
        } else {
            group_count
        };
        let said: Vec<Said> = groups.iter().map(|g| said(g, &feed.rows, tz)).collect();
        let mut widest = GroupWidest::default();
        for (g, w) in groups.iter().zip(&said) {
            widest.repo = widest.repo.max(width(&clean(g.repo())));
            widest.pr = widest.pr.max(width(&w.pr));
            widest.what = widest.what.max(width(&w.what));
        }
        let mut rows = Vec::new();
        let mut day = None;
        let (mut any_pr, mut any_page, mut any_push) = (false, false, false);
        let mut head = |rows: &mut Vec<Row>, ms: i64| {
            if let Some(d) = local(ms, tz).map(|z| z.date())
                && Some(d) != day
            {
                rows.push(Row::Day(d));
                day = Some(d);
            }
        };
        if self.tab == BY_PR {
            for (i, g) in groups.iter().enumerate() {
                any_pr |= g.pr().is_some();
                any_page |= Self::group_has_page(g, &feed.rows);
                any_push |= g.pr().is_some() && group_push(g).is_some();
                head(&mut rows, g.newest_ms);
                rows.push(Row::Group(i));
            }
        } else {
            for &i in &passing {
                let r = &feed.rows[i];
                any_pr |= r.pr.is_some();
                any_page |= Self::has_page(r);
                any_push |= push_of(r).is_some();
                head(&mut rows, r.event.occurred_at_ms);
                rows.push(Row::Event(i));
            }
        }
        self.passing = passing.len();
        self.any_pr = any_pr;
        self.any_page = any_page;
        self.any_push = any_push;
        self.rows = rows;
        self.groups = groups;
        self.said = said;
        self.all_groups = all_groups;
        self.group_count = group_count;
        self.group_widest = widest;
        self.top = self.top.min(self.rows.len().saturating_sub(1));
        let by_group = keep.group.as_ref().and_then(|k| {
            self.rows
                .iter()
                .position(|r| matches!(r, Row::Group(g) if self.groups[*g].key == *k))
        });
        let at = by_group.or_else(|| {
            let k = keep.event.as_ref()?;
            let feed = self.feed.as_ref()?;
            let holds = |i: &usize| feed.rows[*i].event.key == *k;
            self.rows.iter().position(|r| match r {
                Row::Event(i) => holds(i),
                Row::Group(g) => self.groups[*g].rows.iter().any(holds),
                Row::Day(_) => false,
            })
        });
        self.select(at.unwrap_or(self.sel), true);
    }

    /// The summary line, and the notes that say how far to trust it,
    /// most important first: failures, a gap, a cut list, hidden events.
    fn header(&self, ctx: &Ctx<'_>) -> (Line<'static>, Option<Line<'static>>) {
        let t = ctx.theme;
        let Some(f) = &self.feed else {
            let line = match &self.error {
                Some(e) => Line::styled(format!(" {} {}", t.icons.bad, clean(e)), t.alert),
                None => Line::styled(
                    self.wait
                        .label("the activity", t.icons.ellipsis, ctx.now_ms),
                    t.muted,
                ),
            };
            return (line, None);
        };
        let window = window(&f.filter.since, "since you last looked");
        let mut spans = vec![Span::styled(" Activity ", t.title)];
        // First, so a narrow terminal cuts the counts, not this.
        if let Some(at_ms) = f.looked_at_ms {
            let when = ago(ctx.now_ms, at_ms);
            // No "new" mark beside 0 (NEX-278).
            spans.push(if f.new_count > 0 {
                Span::styled(
                    format!(
                        "· {} {} new since you looked {when} ",
                        t.icons.pending, f.new_count
                    ),
                    t.new,
                )
            } else {
                Span::styled(format!("· nothing new since you looked {when} "), t.muted)
            });
        }
        // What the feed covers (NEX-158): my world, or one repo. The
        // look above says the window `--since last` reads (NEX-340).
        let window = match (&f.filter.since, f.looked_at_ms) {
            (Since::LastLooked, Some(_)) => String::new(),
            _ => format!(" · {window}"),
        };
        spans.push(Span::raw(format!(
            "· {}{window} · {}",
            scope(self.filter.repo.as_deref(), f.repos + f.unsynced),
            count(f.total, "event", "events")
        )));
        if let Some(hidden) = super::outside_scope(&self.scope, f.outside, "repo", "repos") {
            spans.push(Span::styled(format!(" · {hidden}"), t.muted));
        }
        if let Some(a) = &self.filter.actor {
            spans.push(Span::raw(format!(" · by {}", clean(a))));
        }
        // How fresh is in the app's header (NEX-157); what failed is here.
        let mut notes: Vec<Span<'static>> = Vec::new();
        if let Some(e) = &self.error {
            notes.push(Span::styled(
                format!("{} {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        if f.filter != self.filter && self.error.is_none() {
            notes.push(Span::styled("reading older data", t.muted));
        }
        // The last sync stopped or left repos out (NEX-52): first, as it
        // makes the rest less complete.
        if let Some(p) = &f.problem {
            notes.push(Span::styled(
                format!("{} {}", t.icons.bad, clean(p)),
                t.alert,
            ));
        }
        if f.failing > 0 {
            notes.push(Span::styled(
                format!(
                    "{} {} failed to sync",
                    t.icons.bad,
                    count(f.failing, "repo", "repos")
                ),
                t.alert,
            ));
        }
        // The last look was in another cache, so nothing can be marked
        // new (NEX-66).
        if f.look_lost {
            notes.push(Span::styled(
                "the cache was rebuilt since you last looked: nothing is marked new",
                t.warn,
            ));
        }
        // Older events are still being read (NEX-162): say how far.
        let short = f
            .since_ms
            .is_some_and(|since| f.complete_since_ms.is_none_or(|from| from > since));
        // No repo covered: nothing is read (NEX-337), the body says why.
        if short && f.history.reading && f.history.repos > 0 {
            notes.push(Span::styled(reading(&f.history, ctx.now_ms), t.warn));
        } else if let Some(from) = f.complete_since_ms.filter(|_| short) {
            notes.push(Span::styled(
                format!("complete only from {}", ago(ctx.now_ms, from)),
                t.warn,
            ));
        }
        if (f.rows.len() as u64) < f.total {
            notes.push(Span::styled(
                format!(
                    "showing the newest {} · {}",
                    f.rows.len(),
                    if self.filter.older(f.total).is_some() {
                        "m reads older data"
                    } else {
                        "narrow with :activity --repo or --since"
                    }
                ),
                t.warn,
            ));
        }
        if f.hidden > 0 {
            notes.push(Span::styled(
                format!(
                    "{} hidden (--type branch)",
                    count(f.hidden, "branch event", "branch events")
                ),
                t.muted,
            ));
        }
        let notes = (!notes.is_empty()).then(|| {
            let mut line = vec![Span::raw(" ")];
            for (i, n) in notes.into_iter().enumerate() {
                if i > 0 {
                    line.push(Span::styled(" · ", t.muted));
                }
                line.push(n);
            }
            Line::from(line)
        });
        (Line::from(spans), notes)
    }

    fn footer(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        if let Some(g) = self.chosen_group() {
            return self.group_footer(g, ctx);
        }
        let Some(row) = self.chosen() else {
            return Vec::new();
        };
        let e = &row.event;
        let mut parts = vec![
            super::feed::when(e.occurred_at_ms, ctx.now_ms, &self.tz),
            clean(&row.repo),
            // As the row says it: `trunk`, `tag v1.4.0` (NEX-340).
            clean(&ref_name(&e.git_ref)),
        ];
        if e.actor_login.is_some() {
            parts.push(format!(
                "by {}",
                who_in_text(e.actor_login.as_deref(), e.actor_kind)
            ));
        }
        if let Some(n) = row.pr {
            parts.push(format!("#{n}"));
        }
        if let Some(n) = row.commits {
            parts.push(count(n, "commit", "commits"));
        }
        // As landed's detail: muted, the day in its head's words.
        let first = Line::styled(format!(" {}", parts.join(" · ")), ctx.theme.muted);
        let mut parts = Vec::new();
        for (name, oid) in [("before", &e.before_oid), ("after", &e.after_oid)] {
            if let Some(oid) = oid.as_deref().filter(|o| !o.bytes().all(|b| b == b'0')) {
                parts.push(format!(
                    "{name} {}",
                    oid.chars().take(7).collect::<String>()
                ));
            }
        }
        match row.pr_size {
            Some(size) => parts.push(super::feed::size_detail(size, row.pr_size_later, ctx.theme)),
            None if row.pr.is_some() => parts.push("PR size not known".into()),
            None => {}
        }
        vec![
            first,
            Line::styled(format!(" {}", parts.join(" · ")), ctx.theme.muted),
        ]
    }

    /// The tabs with their counts (NEX-314), as landed's: events that
    /// pass `/`, and their groups. In "By PR" the counts say what they
    /// cover, and that a repo's history is still being read.
    fn tab_line(&self, ctx: &Ctx<'_>, cols: usize) -> Line<'static> {
        let t = ctx.theme;
        let tabs = [
            super::tabs::Tab {
                name: TABS[0],
                count: self.passing.to_string(),
                tone: t.muted,
                short: false,
            },
            super::tabs::Tab {
                name: TABS[1],
                count: self.group_count.to_string(),
                tone: t.muted,
                short: false,
            },
        ];
        let mut more = Vec::new();
        if let (BY_PR, Some(f)) = (self.tab, &self.feed) {
            let window = match f.filter.since {
                Since::LastLooked => "since you looked".to_owned(),
                since => format!("in the {}", window(&since, "")),
            };
            more.push(Span::styled(format!(" · counts {window}"), t.muted));
            let short = f
                .since_ms
                .is_some_and(|since| f.complete_since_ms.is_none_or(|from| from > since));
            if short {
                more.push(Span::styled(" · history not whole", t.warn));
            }
            if (f.rows.len() as u64) < f.total {
                more.push(Span::styled(
                    format!(" · of the newest {} events", f.rows.len()),
                    t.warn,
                ));
            }
        }
        super::tabs::line(t, &tabs, self.tab, more, cols)
    }

    /// The "By PR" columns at `cols` (NEX-314): the repo, the PR, the
    /// title, what happened and the size. What happened gives way to
    /// keep the title half the room, at least 16 cells; from 160 columns
    /// the title stops at 72.
    fn group_widths(&self, cols: usize) -> GroupWidths {
        let w = self.group_widest;
        let repo = if cols >= 60 && !self.one_repo() {
            w.repo.min(REPO_W).min(cols / 5)
        } else {
            0
        };
        let pr = w.pr.max("PR".len()) + 1;
        let size = if cols >= 80 {
            super::feed::SIZE_W + 4
        } else {
            0
        };
        let fixed = 3 + if repo > 0 { repo + 2 } else { 0 } + pr + size;
        let rest = cols.saturating_sub(fixed);
        // The title keeps half the room, at least its 16 cells.
        let mut what = (w.what + 1).min(rest.saturating_sub(TITLE_MIN.max(rest / 2)));
        let mut title = rest - what;
        if cols >= super::landed::ROOMY && title > TITLE_CAP {
            // The title stops; what happened takes the cells it needs.
            let spare = title - TITLE_CAP;
            title = TITLE_CAP;
            what = (what + spare).min(w.what + 1);
        }
        GroupWidths {
            repo,
            pr,
            title,
            what,
            size,
        }
    }

    fn group_heads(w: GroupWidths, t: &crate::theme::Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let mut text = "   ".to_owned();
        if w.repo > 0 {
            text.push_str(&format!("{}  ", fit("REPO", w.repo, ell)));
        }
        text.push_str(&format!("{} ", fit("PR", w.pr - 1, ell)));
        text.push_str(&format!(
            "{} ",
            fit("TITLE", w.title.saturating_sub(1), ell)
        ));
        if w.what > 0 {
            text.push_str(&format!("{} ", fit("WHAT HAPPENED", w.what - 1, ell)));
        }
        if w.size > 0 {
            text.push_str(&format!("    {} ", right("SIZE", super::feed::SIZE_W, ell)));
        }
        Line::styled(text.trim_end().to_owned(), t.faint)
    }

    /// One group's row (NEX-314): `#14437 Fix lock · sam-k · 4 pushes
    /// (1 force) · merged 11:51 · +120 −30`, under the columns.
    fn group_line(&self, g: usize, ctx: &Ctx<'_>, w: GroupWidths, chosen: bool) -> Line<'static> {
        let t = ctx.theme;
        let ell = t.icons.ellipsis;
        let (Some(group), Some(said)) = (self.groups.get(g), self.said.get(g)) else {
            return Line::default();
        };
        let mut spans = vec![
            if chosen {
                Span::styled(t.icons.cursor, t.accent)
            } else {
                Span::raw(" ")
            },
            if said.new {
                Span::styled(format!("{} ", t.icons.pending), t.new)
            } else {
                Span::raw("  ")
            },
        ];
        if w.repo > 0 {
            spans.push(Span::raw(format!(
                "{}  ",
                fit(&clean(group.repo()), w.repo, ell)
            )));
        }
        // A PR not known has no number: the ref, and that it is not known.
        if group.pr().is_some() {
            spans.push(Span::raw(format!("{} ", fit(&said.pr, w.pr - 1, ell))));
            let title = if said.title.is_empty() {
                Span::styled(
                    format!(
                        "{} ",
                        fit("title not known", w.title.saturating_sub(1), ell)
                    ),
                    t.muted,
                )
            } else {
                Span::styled(
                    format!("{} ", fit(&said.title, w.title.saturating_sub(1), ell)),
                    t.body,
                )
            };
            spans.push(title);
        } else {
            // `?` as SIZE says it; the note when the ref leaves it room.
            spans.push(Span::styled(
                format!("{} ", fit("?", w.pr - 1, ell)),
                t.muted,
            ));
            let room = w.title.saturating_sub(1);
            let note = " · PR not known";
            let name = clean(&said.title);
            if width(&name) + width(note) <= room {
                let pad = room - width(&name) - width(note);
                spans.push(Span::raw(name));
                spans.push(Span::styled(format!("{note}{} ", " ".repeat(pad)), t.muted));
            } else {
                spans.push(Span::raw(format!("{} ", fit(&name, room, ell))));
            }
        }
        if w.what > 0 {
            spans.push(Span::styled(
                format!("{} ", fit(&said.what, w.what - 1, ell)),
                t.muted,
            ));
        }
        if w.size > 0 {
            let (size, later) = group.size.map_or((None, false), |(s, l)| (Some(s), l));
            spans.push(Span::raw("    "));
            spans.extend(super::feed::size(size, later, t));
        }
        Line::from(spans)
    }

    /// The chosen group's detail (NEX-314): when, the repo, the PR and its
    /// title; then the heads, the events and the size.
    fn group_footer(&self, g: &PrGroup, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let mut first = vec![
            super::feed::when(g.newest_ms, ctx.now_ms, &self.tz),
            clean(g.repo()),
        ];
        match &g.key {
            by_pr::Key::Pr { number, .. } => {
                first.push(format!("#{number}"));
                if let Some(title) = &g.title {
                    first.push(clean(title));
                }
            }
            by_pr::Key::Ref { git_ref, .. } => {
                first.push(clean(git_ref));
                first.push("PR not known".into());
            }
        }
        let mut second = vec![count(g.rows.len() as u64, "event", "events")];
        if let Some(h) = &g.heads {
            let short = |o: &str| o.chars().take(7).collect::<String>();
            second.push(format!("heads {}..{}", short(&h.first), short(&h.last)));
        }
        match g.size {
            Some((size, later)) => second.push(super::feed::size_detail(size, later, ctx.theme)),
            None if g.pr().is_some() => second.push("PR size not known".into()),
            None => {}
        }
        vec![
            Line::styled(format!(" {}", first.join(" · ")), ctx.theme.muted),
            Line::styled(format!(" {}", second.join(" · ")), ctx.theme.muted),
        ]
    }

    /// The preview's top block on a group (NEX-314): the PR and its
    /// branch, then what happened in the window.
    fn preview_top_group(
        &self,
        g: &PrGroup,
        newest: &FeedRow,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> super::preview::Top {
        use super::preview::{fact, padded};
        let t = ctx.theme;
        let head = match &g.key {
            by_pr::Key::Pr { number, .. } => format!("{}#{number}", clean(g.repo())),
            by_pr::Key::Ref { .. } => clean(g.repo()),
        };
        let line = [
            head,
            clean(&ref_name(&newest.event.git_ref)),
            super::feed::when(g.newest_ms, ctx.now_ms, &self.tz),
        ]
        .join(" · ");
        let mut lines = padded(&Line::styled(line, t.muted), cols);
        lines.push(Line::raw(""));
        let who: Vec<String> = g
            .actors
            .iter()
            .map(|(a, kind)| who_in_text(a.as_deref(), *kind))
            .collect();
        if !who.is_empty() {
            lines.extend(fact("Who", vec![Span::raw(who.join(", "))], cols, t));
        }
        let mut events = count(g.rows.len() as u64, "event", "events");
        if let Some(p) = pushes(g) {
            events.push_str(&format!(", {p}"));
        }
        lines.extend(fact("Events", vec![Span::raw(events)], cols, t));
        if g.merges > 1 {
            lines.extend(fact(
                "Merges",
                vec![Span::raw(g.merges.to_string())],
                cols,
                t,
            ));
        } else if let Some((at, queue)) = g.merged {
            let word = if queue { "by the queue " } else { "" };
            lines.extend(fact(
                "Merged",
                vec![Span::raw(format!(
                    "{word}{}",
                    super::feed::when(at, ctx.now_ms, &self.tz)
                ))],
                cols,
                t,
            ));
        }
        if let Some(h) = &g.heads {
            let short = |o: &str| o.chars().take(7).collect::<String>();
            lines.extend(fact(
                "Heads",
                vec![Span::raw(format!(
                    "{}..{}",
                    short(&h.first),
                    short(&h.last)
                ))],
                cols,
                t,
            ));
        }
        if g.pr().is_some() && group_push(g).is_some() {
            lines.extend(fact(
                "Compare",
                vec![
                    Span::styled("i", t.key),
                    Span::styled(" shows what changed", t.muted),
                ],
                cols,
                t,
            ));
        }
        let title = match &g.key {
            by_pr::Key::Ref { git_ref, .. } if Self::preview_key(newest).is_none() => {
                Some(format!("{} · PR not known", clean(&ref_name(git_ref))))
            }
            _ => None,
        };
        super::preview::Top {
            title,
            lines,
            size: g.size.map(|(s, _)| s),
            size_later: g.size.is_some_and(|(_, l)| l),
        }
    }

    /// The widths of an event row's columns for `cols` cells (0: not
    /// shown); the ref takes what is left.
    /// `one_repo`: the feed reads one repo by name, which the summary
    /// names: no REPO column, and WHO takes its place (NEX-340).
    fn widths(cols: usize, widest: Widest, one_repo: bool) -> Widths {
        let mut repo = if cols >= 60 && !one_repo {
            widest.repo.min(REPO_W).min(cols / 5)
        } else {
            0
        };
        let time = if cols >= 35 { 10 } else { 0 };
        let kind = if cols >= 60 {
            15
        } else if cols >= 35 {
            11
        } else {
            0
        };
        let mut who = if cols >= 100 {
            17
        } else if one_repo && cols >= 60 {
            (widest.who.max("WHO".len()) + 1).min(17)
        } else {
            0
        };
        let shas = if cols >= 160 { 17 } else { 0 };
        let links = if cols >= 120 {
            25
        } else if cols >= 60 {
            9
        } else {
            0
        };
        let size = if cols >= 80 {
            super::feed::SIZE_W + 4
        } else {
            0
        };
        let mut links = links;
        let fixed = |repo: usize, who: usize, links: usize| {
            time + kind + who + shas + links + size + if repo > 0 { repo + 2 } else { 0 }
        };
        let mut rest = cols.saturating_sub(fixed(repo, who, links));
        let mut title = 0;
        if cols >= TITLE_FROM && widest.titles > 0 {
            // The title before the PR column's commit count and the
            // repo's end (down to `REPO_CUT` cells).
            let need = REF_MIN + TITLE_MIN;
            // WHO's blank cells go to the title.
            who = who.min(widest.who + 1);
            if cols.saturating_sub(fixed(repo, who, links)) < need && links > 9 {
                links = 9;
            }
            let short = need.saturating_sub(cols.saturating_sub(fixed(repo, who, links)));
            if short > 0 && repo > 0 {
                repo -= short.min(repo.saturating_sub(REPO_CUT));
            }
            rest = cols.saturating_sub(fixed(repo, who, links));
            if rest >= need {
                // The ref takes its widest value, up to half the room.
                let most = rest - TITLE_MIN.max(rest / 2);
                let git_ref = (widest.git_ref.max("REF".len()) + 1).clamp(REF_MIN.min(most), most);
                title = rest - git_ref;
            }
        }
        let mut git_ref = rest - title;
        if title > 0 {
            // The title stops at `TITLE_CAP`; the ref, who and the repo
            // take the cells it leaves, up to their widest values.
            share_over(
                cols,
                TITLE_CAP,
                &mut title,
                &mut [
                    (&mut git_ref, widest.git_ref.max("REF".len()) + 1),
                    (&mut who, widest.who + 1),
                    (&mut repo, widest.repo),
                ],
            );
        } else {
            // A ref is short: its column needs no more than its widest
            // value (NEX-283), so the values after it stay near.
            share_over(
                cols,
                TITLE_CAP.min(widest.git_ref.max("REF".len()) + 1),
                &mut git_ref,
                &mut [(&mut who, widest.who + 1), (&mut repo, widest.repo)],
            );
        }
        Widths {
            time,
            repo,
            kind,
            git_ref,
            who,
            shas,
            links,
            title,
            size,
        }
    }

    /// The column heads, faint, over the rows' columns (NEX-259), as
    /// landed has them.
    fn heads(w: Widths, t: &crate::theme::Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let mut text = String::new();
        if w.time > 0 {
            text.push_str(&format!("   {:<7}", "TIME"));
        }
        if w.repo > 0 {
            text.push_str(&format!("{}  ", fit("REPO", w.repo, ell)));
        }
        for (head, width) in [
            ("KIND", w.kind),
            ("REF", w.git_ref),
            ("WHO", w.who),
            ("COMMITS", w.shas),
            ("PR", w.links),
            ("TITLE", w.title),
        ] {
            if width > 0 {
                text.push_str(&format!("{} ", fit(head, width - 1, ell)));
            }
        }
        if w.size > 0 {
            text.push_str(&format!("    {} ", right("SIZE", super::feed::SIZE_W, ell)));
        }
        Line::styled(text.trim_end().to_owned(), t.faint)
    }

    /// `chosen`: the row has the cursor in its first cell (NEX-259).
    fn event_line(
        r: &FeedRow,
        ctx: &Ctx<'_>,
        tz: &TimeZone,
        w: Widths,
        chosen: bool,
    ) -> Line<'static> {
        let t = ctx.theme;
        let e = &r.event;
        let time = local(e.occurred_at_ms, tz)
            .map_or_else(|| "--:--".into(), |z| z.strftime("%H:%M").to_string());
        let (word, style) = kind_word(&e.kind, t);
        let git_ref = ref_name(&e.git_ref);
        let short = |oid: &Option<String>| {
            oid.as_deref()
                .filter(|o| !o.bytes().all(|b| b == b'0'))
                .map(|o| o.chars().take(7).collect::<String>())
        };
        // Git's own notation: `›` would read as the cursor (NEX-259).
        let shas = match (short(&e.before_oid), short(&e.after_oid)) {
            (Some(b), Some(a)) => format!("{b}..{a}"),
            (None, Some(a)) => a,
            (Some(b), None) => b,
            (None, None) => String::new(),
        };
        let (who, who_style) = who_of(e, t);
        // Its PR and how many commits it landed, when known (NEX-162).
        let mut links = Vec::new();
        if let Some(n) = r.pr {
            links.push(format!("#{n}"));
        }
        if let Some(n) = r.commits {
            links.push(count(n, "commit", "commits"));
        }
        let (repo_w, time_w, kind_w, who_w, shas_w, links_w, size_w, ref_w) = (
            w.repo, w.time, w.kind, w.who, w.shas, w.links, w.size, w.git_ref,
        );
        let title = title_of(r).map(clean);
        let mut spans = Vec::new();
        if time_w > 0 {
            // The cursor in the first cell, as in the list; the new mark
            // after it.
            spans.push(if chosen {
                Span::styled(t.icons.cursor, t.accent)
            } else {
                Span::raw(" ")
            });
            spans.push(if r.new {
                Span::styled(format!("{} ", t.icons.pending), t.new)
            } else {
                Span::raw("  ")
            });
            spans.push(Span::styled(format!("{time}  "), t.muted));
        }
        if repo_w > 0 {
            spans.push(Span::raw(format!(
                "{}  ",
                fit(&r.repo, repo_w, t.icons.ellipsis)
            )));
        }
        if kind_w > 0 {
            spans.push(Span::styled(
                format!("{} ", fit(&word, kind_w - 1, t.icons.ellipsis)),
                style,
            ));
        }
        if ref_w > 0 {
            // A merge's ref is the default branch: with no TITLE column,
            // its cell says what landed (NEX-339).
            match title
                .as_deref()
                .filter(|_| w.title == 0 && is_merge(&e.kind))
            {
                Some(title) => spans.push(Span::styled(
                    format!("{} ", fit(title, ref_w - 1, t.icons.ellipsis)),
                    t.body,
                )),
                None => spans.push(Span::raw(format!(
                    "{} ",
                    fit(&git_ref, ref_w - 1, t.icons.ellipsis)
                ))),
            }
        }
        if who_w > 0 {
            spans.push(Span::styled(
                fit(&who, who_w - 1, t.icons.ellipsis),
                who_style,
            ));
            spans.push(Span::raw(" "));
        }
        if shas_w > 0 {
            spans.push(Span::styled(
                format!("{} ", fit(&shas, shas_w - 1, t.icons.ellipsis)),
                t.muted,
            ));
        }
        if links_w > 0 {
            let mut text = links.join(" · ");
            // Keep a whole fact. The selected row's footer has every link.
            if width(&text) > links_w - 1 {
                text = r.pr.map_or(String::new(), |n| format!("#{n}"));
            }
            spans.push(Span::raw(format!(
                "{} ",
                fit(&text, links_w - 1, t.icons.ellipsis)
            )));
        }
        if w.title > 0 {
            // A PR whose title is not stored says so; no PR, no title.
            let (text, style) = match (&title, r.pr) {
                (Some(title), _) => (title.as_str(), t.body),
                (None, Some(_)) => ("title not known", t.muted),
                (None, None) => ("", t.body),
            };
            spans.push(Span::styled(
                format!("{} ", fit(text, w.title - 1, t.icons.ellipsis)),
                style,
            ));
        }
        // The PR's size under the SIZE head; `?` also when the PR is not
        // known, as Enter says (NEX-280): `None` is not "no PR".
        if size_w > 0 {
            spans.push(Span::raw("    "));
            spans.extend(super::feed::size(r.pr.and(r.pr_size), r.pr_size_later, t));
            spans.push(Span::raw(" "));
        }
        Line::from(spans)
    }
}

/// The widest value of each column that grows on a wide terminal,
/// measured when a feed arrives (NEX-283): never in `render`.
#[derive(Debug, Clone, Copy, Default)]
struct Widest {
    repo: usize,
    git_ref: usize,
    who: usize,
    /// Some row has a PR title: 0 or 1, as no title is ever measured.
    titles: usize,
}

impl Widest {
    fn of(feed: &Feed) -> Self {
        let mut w = Self::default();
        for r in &feed.rows {
            w.repo = w.repo.max(r.repo.chars().count());
            w.git_ref = w.git_ref.max(width(&clean(&ref_name(&r.event.git_ref))));
            w.who = w.who.max(who_width(&r.event));
            if title_of(r).is_some() {
                w.titles = 1;
            }
        }
        w
    }
}

/// From this width the Events tab has a TITLE column (NEX-339, founder
/// 2026-11-10), when the ref keeps `REF_MIN` and the title `TITLE_MIN`.
const TITLE_FROM: usize = 100;

/// The fewest cells the ref keeps beside a TITLE column.
const REF_MIN: usize = 8;

/// The fewest cells the repo keeps when it gives way to a TITLE column.
const REPO_CUT: usize = 12;

/// The PR's title as an event row shows it: only with its PR known.
fn title_of(r: &FeedRow) -> Option<&str> {
    r.pr.and(r.pr_title.as_deref()).filter(|t| !t.is_empty())
}

/// A merge row: its ref is the default branch, so the row can say the
/// PR's title in the ref's cell when no TITLE column shows (NEX-339).
fn is_merge(kind: &str) -> bool {
    matches!(kind, "pr_merge" | "merge_queue_merge")
}

/// An event's kind as its row says it, in its tone.
fn kind_word(kind: &str, t: &crate::theme::Theme) -> (String, Style) {
    let (word, style) = match kind {
        "push" => ("push", Style::new()),
        "force_push" => ("force-push", t.notable),
        "pr_merge" => ("merged", t.good),
        "merge_queue_merge" => ("merged (queue)", t.good),
        "branch_creation" => ("new branch", t.muted),
        "branch_deletion" => ("deleted branch", t.muted),
        other => (other, t.muted),
    };
    (clean(word), style)
}

/// A ref as its row says it: a branch's name, `tag v1.4.0`.
fn ref_name(git_ref: &str) -> String {
    git_ref
        .strip_prefix("refs/heads/")
        .map(str::to_owned)
        .or_else(|| {
            git_ref
                .strip_prefix("refs/tags/")
                .map(|t| format!("tag {t}"))
        })
        .unwrap_or_else(|| git_ref.to_owned())
}

/// A push that `i` compares (NEX-314): the heads before and after it,
/// and the kind as a row says it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Push {
    before: String,
    after: String,
    /// `push`, `force-push`, or `3 pushes` for a group's.
    kind: String,
    /// After the range: what the compare holds, when the words cannot
    /// count it.
    tail: &'static str,
}

/// The PR and push of `row` that `i` compares: a push or a force push to
/// the head branch of a PR ngt knows, with a head before it and one after
/// it. A push to another branch (a landing on main) holds no two versions
/// of the PR (review of #470).
fn push_of(row: &FeedRow) -> Option<(u64, Push)> {
    if !row.pr_branch {
        return None;
    }
    let kind = match row.event.kind.as_str() {
        "push" => "push",
        "force_push" => "force-push",
        _ => return None,
    }
    .to_owned();
    let head = |o: &Option<String>| {
        o.as_deref()
            .filter(|o| ngt_core::xray::compare::is_oid(o) && o.bytes().any(|b| b != b'0'))
            .map(str::to_owned)
    };
    let (before, after) = (head(&row.event.before_oid)?, head(&row.event.after_oid)?);
    (before != after).then_some((
        row.pr?,
        Push {
            before,
            after,
            kind,
            tail: "",
        },
    ))
}

/// What `i` compares on a group of "By PR" (NEX-314): its first and last
/// heads in the window. Its PR may still be not known.
fn group_push(g: &PrGroup) -> Option<Push> {
    let h = g.heads.as_ref()?;
    // The pushes between the two heads, also those `/` hides, in the
    // row's words (review of #477).
    let kind = match (h.pushes, h.force_pushes) {
        (1, 1) => "force-push".to_owned(),
        (1, _) => "push".to_owned(),
        (n, f) => push_words(n, f)?,
    };
    Some(Push {
        before: h.first.clone(),
        after: h.last.clone(),
        kind,
        tail: "",
    })
}

/// What a group's row says (NEX-314): `#14437`, its stored title, and
/// `sam-k · 4 pushes (1 force) · merged 11:51`.
fn said(g: &PrGroup, rows: &[FeedRow], tz: &TimeZone) -> Said {
    let (pr, title) = match &g.key {
        by_pr::Key::Pr { number, .. } => (format!("#{number}"), g.title.as_deref().map(clean)),
        by_pr::Key::Ref { git_ref, .. } => (String::new(), Some(clean(&ref_name(git_ref)))),
    };
    let mut parts = Vec::new();
    let who = |(a, kind): &(Option<String>, AuthorKind)| {
        super::text::author_label(actor_login(a.as_deref(), *kind), *kind).0
    };
    match g.actors.as_slice() {
        [] => {}
        [one] => parts.push(who(one)),
        [first, more @ ..] => parts.push(format!("{} +{}", who(first), more.len())),
    }
    parts.extend(pushes(g));
    // A ref whose PR is not known (trunk) holds other people's merges:
    // their count; a time only for one (review of #477).
    if g.merges > 1 {
        parts.push(count(g.merges, "merge", "merges"));
    } else if let Some((at, queue)) = g.merged {
        // The time alone on the day of the group's head; else its day.
        let day = |ms| local(ms, tz).map(|z| z.date());
        let when = local(at, tz).map_or_else(
            || "--:--".to_owned(),
            |z| {
                if day(at) == day(g.newest_ms) {
                    z.strftime("%H:%M").to_string()
                } else {
                    z.strftime("%-d %b %H:%M").to_string()
                }
            },
        );
        let word = if queue { "merged (queue)" } else { "merged" };
        parts.push(format!("{word} {when}"));
    }
    Said {
        pr,
        title: title.unwrap_or_default(),
        what: parts.join(" · "),
        new: g.rows.iter().any(|&i| rows.get(i).is_some_and(|r| r.new)),
    }
}

/// A group's pushes in words: `4 pushes (1 force)`, `1 force push`.
fn pushes(g: &PrGroup) -> Option<String> {
    push_words(g.pushes, g.force_pushes)
}

/// `n` pushes, `f` of them force pushes, in words; `None` for none.
fn push_words(n: u64, f: u64) -> Option<String> {
    Some(match (n, f) {
        (0, _) => return None,
        (n, 0) => count(n, "push", "pushes"),
        (n, f) if n == f => count(n, "force push", "force pushes"),
        (n, f) => format!("{} ({f} force)", count(n, "push", "pushes")),
    })
}

/// Why `i` does not compare `row` (NEX-314).
fn no_push(row: &FeedRow) -> &'static str {
    let e = &row.event;
    let none = |o: &Option<String>| o.as_deref().is_none_or(|o| o.bytes().all(|b| b == b'0'));
    if !matches!(e.kind.as_str(), "push" | "force_push") {
        "nothing to compare: this event is not a push"
    } else if none(&e.before_oid) {
        "nothing to compare: this push made the branch"
    } else if row.pr.is_none() {
        "this push's PR is not known; o opens the change on GitHub"
    } else if !row.pr_branch {
        "nothing to compare: this push is not to its PR's branch; o opens it on GitHub"
    } else {
        "nothing to compare: GitHub gave no head before and after this push"
    }
}

/// An actor's login as the PR list names the account (NEX-376): REST
/// names an app `dependabot[bot]`, GraphQL `dependabot`; the bot mark
/// says the rest. Only for an account GitHub types as a bot.
fn actor_login(login: Option<&str>, kind: AuthorKind) -> Option<&str> {
    match (login, kind) {
        (Some(l), AuthorKind::Bot) => Some(
            l.strip_suffix("[bot]")
                .filter(|n| !n.is_empty())
                .unwrap_or(l),
        ),
        (login, _) => login,
    }
}

/// Who acted, as an event's row says it, and its style: a bot `(name)`
/// and an actor not given `(unknown)` faint and italic, as the PR list's
/// author cell (NEX-376); a login in the row's own style.
fn who_of(e: &EventRecord, t: &crate::theme::Theme) -> (String, Style) {
    let login = actor_login(e.actor_login.as_deref(), e.actor_kind);
    let (who, person) = super::text::author_label(login, e.actor_kind);
    let style = if person {
        Style::default()
    } else {
        t.faint.add_modifier(ratatui::style::Modifier::ITALIC)
    };
    (who, style)
}

/// The width of `who_of`'s text.
fn who_width(e: &EventRecord) -> usize {
    let login = actor_login(e.actor_login.as_deref(), e.actor_kind);
    width(&super::text::author_label(login, e.actor_kind).0)
}

/// Who acted, in a line of text: `dependabot (bot)`.
fn who_in_text(login: Option<&str>, kind: AuthorKind) -> String {
    super::text::author_in_text(actor_login(login, kind), kind)
}

/// The widths of a group row's columns (`ActivityView::group_widths`).
#[derive(Debug, Clone, Copy)]
struct GroupWidths {
    repo: usize,
    pr: usize,
    title: usize,
    what: usize,
    size: usize,
}

/// The widths of an event row's columns (`ActivityView::widths`).
#[derive(Debug, Clone, Copy)]
struct Widths {
    time: usize,
    repo: usize,
    kind: usize,
    git_ref: usize,
    who: usize,
    shas: usize,
    links: usize,
    /// The PR's title (NEX-339); 0: merge rows say it in the ref's cell.
    title: usize,
    size: usize,
}

/// The key of the activity view with `filter` (NEX-158): the app hides the
/// key that opens this view while it is on top (NEX-231).
pub(crate) fn view_key(filter: &Filter) -> String {
    format!("activity {filter:?}")
}

impl ActivityView {
    /// Open the chosen event's PR, its diff or its checks (Enter, `d`,
    /// `C`); the PR is found by number.
    fn find(&mut self, goal: Goal) -> Action {
        let Some(row) = self.chosen() else {
            return Action::Consumed;
        };
        // `None`: the PR is not known, not "no PR" (NEX-162).
        let Some(number) = row.pr else {
            let what = if self.tab == BY_PR { "branch" } else { "event" };
            self.note = Some(Message::info(format!("this {what}'s PR is not known")));
            return Action::Consumed;
        };
        let target = PrTarget::Ref {
            host: None,
            full_name: row.repo.clone(),
            number,
        };
        self.finding = Some(target.clone());
        self.note = Some(Message::info(super::landed::opening(goal, number)));
        Action::Find(target, goal)
    }

    /// `i`: find the chosen push's PR, then compare its heads (NEX-314).
    /// The compare reads GitHub only now, in the user lane.
    fn compare(&mut self) -> Action {
        let Some(row) = self.chosen() else {
            return Action::Consumed;
        };
        let Some((repo, number, push)) = self.compare_target() else {
            let why = match self.chosen_group() {
                Some(g) if g.pr().is_none() => {
                    "this branch's PR is not known; o opens the change on GitHub"
                }
                Some(_) => "nothing to compare: no push moved the PR's branch in this window",
                None => no_push(row),
            };
            self.note = Some(Message::info(why));
            return Action::Consumed;
        };
        let target = PrTarget::Ref {
            host: None,
            full_name: repo,
            number,
        };
        self.note = Some(Message::info(format!(
            "comparing the {} to #{number}",
            push.kind
        )));
        self.comparing = Some((target.clone(), push));
        Action::Send(Command::Find(target))
    }
}

/// The feed's window in words: `last 24 hours`; `looked` for "since I
/// last looked".
fn window(since: &Since, looked: &str) -> String {
    match since {
        Since::LastLooked => looked.to_owned(),
        Since::Ago(d) => {
            let s = d.as_secs();
            match (s % 86_400, s % 3_600) {
                (0, _) => format!("last {} days", s / 86_400),
                (_, 0) => format!("last {} hours", s / 3_600),
                _ => format!("last {} minutes", s / 60),
            }
        }
    }
}

impl Component for ActivityView {
    fn name(&self) -> &'static str {
        "Activity"
    }

    /// The wait label's next step, while the first read is on its way
    /// (NEX-255).
    fn next_frame_ms(&self, now_ms: i64, _theme: &crate::theme::Theme) -> Option<i64> {
        let first = (self.feed.is_none() && self.error.is_none())
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten();
        // The preview's wait label, and the end of its dwell.
        let preview = self
            .chosen()
            .filter(|_| self.preview_on())
            .and_then(Self::preview_key)
            .and_then(|key| self.preview.next_frame_ms(&key, now_ms));
        first.into_iter().chain(preview).min()
    }

    /// The chosen event's PR or commit, when the preview shows (founder,
    /// 2026-11-05).
    fn wants_preview(&mut self) -> Option<Command> {
        if !self.preview_on() {
            return None;
        }
        let key = self.chosen().and_then(Self::preview_key);
        self.preview.wants(key, 0)
    }

    /// The chosen event's PR and the PRs of the rows ahead of it, by
    /// repo and number, as the list does (NEX-94, NEX-381): an event or
    /// a branch with no known PR asks for nothing. While the pane shows,
    /// it reads the chosen PR from the host itself when the cache lacks
    /// it.
    fn wants_prefetch(&mut self) -> Option<Command> {
        let ahead = self.prefetch.rows(Some(self.sel), self.rows.len());
        // The pane's own PR, while the pane reads it: on any row.
        let skip = self
            .chosen()
            .and_then(Self::preview_key)
            .filter(|key| self.preview_on() && !self.preview.holds(key));
        let want: Vec<ngt_core::cache::PrefetchWant> = ahead
            .into_iter()
            .filter_map(|at| {
                let row = self.event_at(at)?;
                let number = row.pr?;
                (Self::preview_key(row) != skip).then(|| ngt_core::cache::PrefetchWant::Number {
                    repo: row.repo.clone(),
                    number,
                })
            })
            .collect();
        self.prefetch.ask(want)
    }

    /// On top again, or a read was lost (NEX-145): the preview reads
    /// again, and the prefetch asks again.
    fn came_back(&mut self) {
        self.preview.came_back();
        self.prefetch.came_back();
        // A compare found while another view was on top must not open
        // over this one later (NEX-289).
        self.comparing = None;
        self.then = None;
    }

    fn take_action(&mut self) -> Option<Action> {
        self.then.take()
    }

    fn share_preview(&mut self, pane: &super::preview::Shared) {
        self.pane = pane.clone();
    }

    fn available(&self, index: usize) -> bool {
        match index {
            // While the `/` input has the keys, Enter applies the filter:
            // the header must not offer "open PR" (NEX-231).
            // Nor on an event whose PR is not known (NEX-280); nor `d`
            // and `C` (NEX-289).
            OPEN | DIFF | CHECKS => self.chosen().is_some_and(|r| r.pr.is_some()) && !self.typing(),
            // No row: nothing to move to (NEX-280).
            MOVE | PAGE | ENDS => self.chosen().is_some(),
            // An event with nothing to open on GitHub (NEX-280).
            BROWSE => match (self.chosen_group(), &self.feed) {
                (Some(g), Some(feed)) => Self::group_has_page(g, &feed.rows),
                _ => self.chosen().is_some_and(Self::has_page),
            },
            CLEAR => self.query.is_some(),
            // Only where the preview fits (NEX-44, as the list's).
            PREVIEW => self.pane.room(),
            SCROLL_PREVIEW => self.preview_on() && self.chosen().is_some(),
            // A push to a PR ngt knows, with both heads (NEX-314).
            COMPARE => !self.typing() && self.compare_target().is_some(),
            OLDER => self.feed.as_ref().is_some_and(|f| {
                if f.filter == self.filter {
                    self.filter.older(f.total).is_some()
                } else {
                    self.error.is_some()
                }
            }),
            _ => true,
        }
    }

    /// Enter, `d` and `C` on an event whose PR is not known, `o` on one
    /// with nothing to open, and `i` on one that is no push to a known
    /// PR, say why.
    fn answers(&self, index: usize) -> bool {
        matches!(index, OPEN | DIFF | CHECKS | BROWSE | COMPARE)
            && !self.typing()
            && self.chosen().is_some()
    }

    /// They keep their cells there while another event shown has a PR
    /// or a page; with none, they drop out.
    fn reserved(&self, index: usize) -> bool {
        self.answers(index)
            && match index {
                OPEN | DIFF | CHECKS => self.any_pr,
                COMPARE => self.any_push,
                _ => self.any_page,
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

    fn handle_key(&mut self, key: crossterm::event::KeyEvent) -> Action {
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

    fn take_message(&mut self) -> Option<Message> {
        self.note.take()
    }

    /// How fresh the feed is; the last sync's failures in red (NEX-157).
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let f = self.feed.as_ref();
        // Short: the feed's notes say what failed.
        let failed = if self.error.is_some() {
            Some(READ_FAILED)
        } else {
            f.filter(|f| f.problem.is_some() || f.failing > 0)
                .map(|_| SYNC_FAILED)
        };
        Fresh {
            at_ms: f.and_then(|f| f.synced_at_ms),
            reading: self.reading,
            connecting: false,
            failed,
            stale_after_ms: feeds_stale_after_ms(),
            ended_ms: f.and_then(|f| f.sync_ended_ms),
            // A repo of my world that never synced (NEX-144); a repo
            // asked for that ngt does not read (NEX-337).
            // Short: it must fit the header's usual room after
            // "updating · " (NEX-231).
            no_age: f.map(|f| {
                if f.filter.repo.is_some() && f.repos + f.unsynced == 0 {
                    "not read"
                } else {
                    "not all synced"
                }
            }),
            no_age_short: f
                .filter(|f| f.filter.repo.is_some() && f.repos + f.unsynced == 0)
                .map(|_| "not read"),
        }
        .line(ctx)
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("activity"))
    }

    /// NEX-291, as landed: the events shown, the window and the filter.
    /// The window is the feed's: a wider read on its way keeps the old
    /// one until it comes.
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let events = |n: u64| if n == 1 { "event" } else { "events" };
        let prs = |n: usize| if n == 1 { "PR" } else { "PRs" };
        let showing = match &self.feed {
            None => NOT_KNOWN.to_owned(),
            // NEX-314: the groups, and how many of them are of a PR not
            // known.
            // Rows, not PRs: a ref whose PR is not known (trunk) holds
            // many changes (review of #477).
            Some(_) if self.tab == BY_PR => {
                let n = self.groups.len();
                let refs = self.groups.iter().filter(|g| g.pr().is_none()).count();
                let rows = |n: usize| if n == 1 { "row" } else { "rows" };
                let mut text = if n == self.all_groups {
                    format!("{n} {}", rows(n))
                } else {
                    format!("{n} of {} {}", self.all_groups, rows(self.all_groups))
                };
                let mut parts = Vec::new();
                if n > refs {
                    parts.push(format!("{} {}", n - refs, prs(n - refs)));
                }
                // A ref's rows say "PR not known"; the fact stays in its
                // 20 cells.
                if refs > 0 {
                    let word = if refs == 1 { "ref" } else { "refs" };
                    parts.push(format!("{refs} {word}"));
                }
                if !parts.is_empty() {
                    text.push_str(&format!(": {}", parts.join(", ")));
                }
                text
            }
            Some(f) if self.passing as u64 == f.total => format!("{} {}", f.total, events(f.total)),
            Some(f) => format!("{} of {} {}", self.passing, f.total, events(f.total)),
        };
        let since = self
            .feed
            .as_ref()
            .map_or(&self.filter.since, |f| &f.filter.since);
        let query = self.query.as_ref().map(|q| q.text());
        // The tab, as landed names its tab (NEX-314).
        let filter = match (self.tab, query) {
            (BY_PR, None) => TABS[BY_PR].to_owned(),
            (BY_PR, Some(q)) => format!("{}, {}", TABS[BY_PR], filter_fact(Some(q))),
            (_, q) => filter_fact(q),
        };
        vec![
            Fact::new("showing", showing),
            Fact::new("window", window(since, "since you looked")),
            Fact::new("filter", filter),
        ]
    }

    fn reopen(&self) -> Option<Command> {
        Some(self.refresh())
    }

    /// Leaving moved the marks (`on_leave`): a feed that comes back reads
    /// the saved ones, so what it marks new is true (NEX-354). Its place
    /// and filter stay.
    fn revived(&mut self, _left: u64) {
        self.pinned = None;
    }

    fn view_key(&self) -> Option<String> {
        Some(view_key(&self.opened))
    }

    /// Leaving the feed is looking at it, up to what it showed last: in
    /// each repo it showed, never past an event it hid (NEX-336), also by
    /// `/`.
    fn on_leave(&self) -> Option<Command> {
        let f = self.feed.as_ref()?;
        let query = self.query.as_ref().map(FilterLine::applied);
        let marks = f.looked(|r| query.is_none_or(|q| q.matches(r, 0)));
        Some(Command::Looked {
            marks,
            cache_id: f.cache_id.clone(),
        })
    }

    fn on_scope_changed(&self) -> Option<Command> {
        Some(self.refresh())
    }

    /// `--repo` names one repo, read whatever the scope (NEX-321).
    fn outside_scope(&self, scope: &ngt_core::scope::Scope) -> bool {
        self.filter.repo.as_deref().is_some_and(|r| !scope.holds(r))
    }

    fn on_events_changed(&self) -> Option<Command> {
        Some(self.refresh())
    }

    fn feed_on_screen(&self) -> Option<ngt_core::events::OnScreen> {
        Some(ngt_core::events::OnScreen {
            repo: self.filter.repo.clone(),
        })
    }

    /// My world is the repos of my sections: a section's new rows can
    /// bring a repo, and on a first run the read lets the session sync
    /// my world at once (NEX-185).
    fn on_section_changed(&self) -> Option<Command> {
        Some(self.refresh())
    }

    fn share_facet_memory(&mut self, memory: &super::facets::Shared) {
        self.facets.share(memory);
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        let page = self.page.get().max(1);
        match (index, key.code) {
            (MOVE, KeyCode::Char('k') | KeyCode::Up) => {
                self.select(self.sel.saturating_sub(1), false);
            }
            (MOVE, _) => self.select(self.sel + 1, true),
            (PAGE, KeyCode::PageUp) => self.select(self.sel.saturating_sub(page), false),
            (PAGE, _) => self.select(self.sel + page, true),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.select(0, true),
            (ENDS, _) => self.select(usize::MAX, false),
            (OPEN, _) => return self.find(Goal::Pr),
            (DIFF, _) => return self.find(Goal::Diff),
            (CHECKS, _) => return self.find(Goal::Checks),
            // New events come back through `on_events_changed`.
            (SYNC, _) => {
                self.preview.retry();
                return Action::Send(Command::SyncEvents);
            }
            // In By PR the PR's page (review of #477); a ref's newest event.
            (BROWSE, _) if self.chosen_group().is_some_and(|g| g.pr().is_some()) => {
                if let Some(g) = self.chosen_group()
                    && let Some(number) = g.pr()
                {
                    return Action::Send(Command::Browse(Page::Pr {
                        repo: g.repo().to_owned(),
                        number,
                        files: false,
                    }));
                }
            }
            (BROWSE, _) => match self.chosen().map(Self::page_of) {
                Some(Ok(page)) => return Action::Send(Command::Browse(page)),
                Some(Err(why)) => self.note = Some(Message::info(why)),
                None => {}
            },
            (FACETS, _) => self.facets.open(
                self.facet_data(),
                self.query.as_ref().map_or("", FilterLine::text),
            ),
            (OLDER, _) => {
                if self.feed.as_ref().is_some_and(|f| f.filter != self.filter) {
                    self.error = None;
                    return Action::Send(self.refresh());
                }
                if let Some(filter) = self.feed.as_ref().and_then(|f| self.filter.older(f.total)) {
                    self.filter = filter;
                    self.error = None;
                    return Action::Send(self.refresh());
                }
            }
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => {
                self.query = None;
                self.build();
            }
            (PREVIEW, _) => {
                let (note, cmd) = super::preview::toggle(&self.pane, 'p');
                self.note = Some(note);
                return Action::Send(cmd);
            }
            (SCROLL_PREVIEW, code) => self.preview.scroll(code == KeyCode::Char('J')),
            (COMPARE, _) => return self.compare(),
            (TAB, code) => {
                let n = TABS.len();
                let tab = match code {
                    KeyCode::Tab => (self.tab + 1) % n,
                    KeyCode::BackTab => (self.tab + n - 1) % n,
                    KeyCode::Char(d @ '1'..='9') => usize::from(d as u8 - b'1').min(n - 1),
                    _ => self.tab,
                };
                if tab != self.tab {
                    // The chosen event stays chosen, or its group.
                    let keep = self.keep();
                    self.tab = tab;
                    self.build_keeping(keep);
                }
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        if let Update::Values(values) = event {
            self.values = values.clone();
        }
        match event {
            // Only the answer to this view's own request (NEX-149): a late
            // answer for a view that was replaced has another filter.
            Update::Activity(feed) if feed.filter == self.filter => {
                self.preview.refresh();
                let keep = self.keep();
                if self.pinned.is_none() {
                    self.pinned = Some(feed.last_looked.clone());
                }
                self.heat = Some(HeatGrid::new(&feed.heat, &self.tz));
                self.feed = Some((**feed).clone());
                self.widest = Widest::of(feed);
                self.error = None;
                self.build_keeping(keep);
            }
            Update::ActivityFailed { filter, message } if *filter == self.filter => {
                self.error = Some(message.clone());
            }
            Update::Reading(r) => self.reading = r.feeds,
            Update::Scope(scope) => self.scope = scope.clone(),
            Update::Found { target, .. } if self.finding.as_ref() == Some(target) => {
                self.finding = None;
            }
            Update::FindFailed {
                target, message, ..
            } if self.finding.as_ref() == Some(target) => {
                self.finding = None;
                self.note = Some(Message::failure(message.clone()));
            }
            Update::Found { target, pr }
                if self.comparing.as_ref().is_some_and(|(t, _)| t == target) =>
            {
                if let Some((_, push)) = self.comparing.take() {
                    self.then = Some(Action::Push(Box::new(super::compare::CompareView::pushed(
                        (**pr).clone(),
                        push.before,
                        push.after,
                        &push.kind,
                        push.tail,
                    ))));
                }
            }
            Update::FindFailed {
                target, message, ..
            } if self.comparing.as_ref().is_some_and(|(t, _)| t == target) => {
                self.comparing = None;
                self.note = Some(Message::failure(message.clone()));
            }
            Update::PreviewRefresh { .. }
            | Update::PreviewNumber { .. }
            | Update::PreviewNumberFailed { .. }
            | Update::LandingRuns(_)
            | Update::LandingRunsFailed { .. } => self.preview.update(event),
            _ => {}
        }
        if self.facets.is_open()
            && matches!(event, Update::Activity(feed) if feed.filter == self.filter)
        {
            self.facets.refresh(
                self.facet_data(),
                self.query.as_ref().map_or("", FilterLine::text),
            );
        }
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(q) = self.query.as_ref().filter(|_| self.feed.is_some()) {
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
        let (summary, notes) = self.header(ctx);
        let mut head: Vec<Line<'static>> = std::iter::once(summary).chain(notes).collect();
        // The tabs under the summary (NEX-314), once a feed is read.
        if self.feed.is_some() {
            head.push(self.tab_line(ctx, usize::from(area.width.max(1))));
        }
        let body = super::feed::header_lines(frame, area, head, ctx.theme);
        // The filter's row at the bottom (NEX-159): what it hides is
        // always counted.
        let body = match (&self.query, &self.feed) {
            (Some(q), Some(feed)) if q.shown() => {
                let [body, row] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                q.render_row(
                    frame,
                    row,
                    ctx.theme,
                    &self.values,
                    if self.tab == BY_PR {
                        (self.groups.len(), self.all_groups)
                    } else {
                        (self.passing, feed.rows.len())
                    },
                );
                body
            }
            _ => body,
        };
        // The preview beside the rows takes the footer's place (founder,
        // 2026-11-05); without it, the footer shows.
        let (body, pane) = match self.chosen() {
            Some(row) if self.preview_on() => {
                let (list, pane) = super::preview::split(frame, body, ctx.theme);
                let top = match self.chosen_group() {
                    Some(g) => self.preview_top_group(g, row, ctx, usize::from(pane.width)),
                    None => self.preview_top(row, ctx, usize::from(pane.width)),
                };
                let key = Self::preview_key(row);
                self.preview.render_top(frame, pane, top, key.as_ref(), ctx);
                (list, true)
            }
            _ => (body, false),
        };
        let cols = usize::from(body.width.max(1));
        let foot: Vec<_> = self
            .footer(ctx)
            .iter()
            .flat_map(|l| wrap_indented(l, cols))
            .collect();
        let foot_h = if foot.is_empty() {
            0
        } else {
            (foot.len() + 1).min(usize::from(body.height) / 3)
        };
        // The heat needs its rows as if the detail were there: the pane
        // gives the detail's rows to the events, not to the heat.
        let heat_room = body.height.saturating_sub(foot_h as u16) >= HEAT_FROM;
        let foot_h = if pane { 0 } else { foot_h };
        let [body, foot_area] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(foot_h as u16)]).areas(body);
        if foot_h > 0 {
            let mut lines = vec![Line::styled(
                format!(" {}", ctx.theme.icons.rule.repeat(cols.saturating_sub(2))),
                ctx.theme.rule,
            )];
            lines.extend(foot.into_iter().take(foot_h - 1));
            frame.render_widget(Paragraph::new(lines), foot_area);
        }
        // The heatmap above the events on a tall screen (NEX-263).
        let body = match (&self.heat, &self.feed) {
            (Some(heat), Some(feed)) if heat_room && heat.read > 0 => {
                let [top, rest] =
                    Layout::vertical([Constraint::Length(HEAT_ROWS), Constraint::Fill(1)])
                        .areas(body);
                // What the heat counts: the feed's repo, actor and kinds,
                // not the `/` filter, which works on the rows read.
                let f = &feed.filter;
                // NEX-321: under a scope that hides repos, its repos.
                let mut scope = match (f.repo.as_deref(), self.scope.scope()) {
                    (Some(r), _) => clean(r),
                    (None, Some(s)) if feed.outside > 0 => {
                        format!("your repos in scope {}", clean(s.label()))
                    }
                    (None, _) => "your repos".to_owned(),
                };
                if let Some(a) = &f.actor {
                    scope.push_str(&format!(" · by {}", clean(a)));
                }
                if !f.kinds.is_empty() {
                    let kinds: Vec<String> = f.kinds.iter().map(|k| clean(k)).collect();
                    scope.push_str(&format!(" · {}", kinds.join(", ")));
                }
                frame.render_widget(Paragraph::new(heat.lines(&scope, cols, ctx.theme)), top);
                rest
            }
            _ => body,
        };
        let height = usize::from(body.height);
        self.page.set(height.saturating_sub(1).max(1));
        let Some(feed) = &self.feed else {
            return;
        };
        if feed.rows.is_empty() {
            // Repos not read yet, or a repo ngt does not read (NEX-337).
            let unread = super::feed::Unread {
                repo: feed.filter.repo.as_deref(),
                asked: feed.asked,
                repos: feed.repos,
                unsynced: feed.unsynced,
                outside: feed.outside,
                nothing: "No events yet.",
                then: "then their history",
            };
            if let Some(lines) = super::feed::unread_lines(&unread, &self.scope) {
                let lines: Vec<Line> = lines
                    .into_iter()
                    .map(|l| Line::styled(l, ctx.theme.muted))
                    .collect();
                frame.render_widget(Paragraph::new(lines), body);
                return;
            }
            let partial = partial_empty(
                feed.unsynced > 0 || feed.synced_at_ms.is_none(),
                feed.failing > 0 || feed.problem.is_some(),
            );
            let text = match partial {
                Some(why) => why,
                // The next step from `--since last` (NEX-340).
                None if feed.filter.since == Since::LastLooked => {
                    "   Nothing new since you looked · :activity shows the last 7 days"
                }
                None if self.available(OLDER) => {
                    "   Nothing happened in this window · m reads older events"
                }
                None => "   Nothing happened in this window.",
            };
            let all = feed.repos + feed.unsynced == 0;
            let text = super::empty_in_scope(text, &self.scope, feed.outside, all)
                .unwrap_or_else(|| text.to_owned());
            frame.render_widget(Line::styled(text, ctx.theme.muted), body);
            return;
        }
        if self.rows.is_empty() {
            frame.render_widget(
                Line::styled(
                    format!(
                        "   No event matches /{}. Esc clears the filter.",
                        clean(self.query.as_ref().map_or("", FilterLine::text))
                    ),
                    ctx.theme.muted,
                ),
                body,
            );
            return;
        }
        let t = ctx.theme;
        let w = Self::widths(cols, self.widest, self.one_repo());
        let gw = self.group_widths(cols);
        let [heads, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        if self.tab == BY_PR {
            frame.render_widget(Self::group_heads(gw, t), heads);
        } else {
            frame.render_widget(Self::heads(w, t), heads);
        }
        let height = usize::from(body.height);
        self.page.set(height.saturating_sub(1).max(1));
        // The page can be smaller than when the cursor last moved: keep
        // the chosen row in view.
        let top = if self.sel >= self.top + height {
            self.sel + 1 - height
        } else {
            self.top
        };
        let lines: Vec<Line> = self
            .rows
            .iter()
            .enumerate()
            .skip(top)
            .take(height)
            .map(|(at, row)| match row {
                // A group name: faint, as landed's day heads.
                Row::Day(d) => Line::styled(
                    format!(" {}", super::feed::day(*d, ctx.now_ms, &self.tz)),
                    t.faint,
                ),
                Row::Event(i) if at == self.sel => {
                    ctx.select_row(body, at - top);
                    Self::event_line(&feed.rows[*i], ctx, &self.tz, w, true).style(t.selected)
                }
                Row::Event(i) => Self::event_line(&feed.rows[*i], ctx, &self.tz, w, false),
                Row::Group(g) if at == self.sel => {
                    ctx.select_row(body, at - top);
                    self.group_line(*g, ctx, gw, true).style(t.selected)
                }
                Row::Group(g) => self.group_line(*g, ctx, gw, false),
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}
