//! `:activity` (NEX-49): what happened in my repos — pushes, force pushes
//! and merges — newest first, grouped by local day, with a rule where I
//! last looked. Branch events show only when asked for (founder,
//! 2026-09-26). The header says how far the feed can be trusted.

use crossterm::event::KeyCode;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use ngt_core::events::{EventRecord, Feed, FeedRow, Filter, Since};
use ngt_core::grammar::PrTarget;
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::facets;
use super::filter_line::{self, FilterLine};
use super::landed::{REPO_W, TITLE_CAP, share_over};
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Day(Date),
    Event(usize),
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
    /// The look this view opened with: refreshes keep its window and
    /// marks (NEX-60). `None` until the first answer.
    pinned: Option<Option<ngt_core::events::Look>>,
    /// The `/` filter over the events read (NEX-159), and how many pass.
    query: Option<FilterLine<FeedRow>>,
    facets: facets::Picker,
    /// The values the session sent, for the filter's popup (NEX-179).
    values: std::sync::Arc<ngt_core::complete::Values>,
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
            passing: 0,
            any_pr: false,
            any_page: false,
            any_push: false,
            heat: None,
            preview: super::preview::Preview::default(),
            pane: super::preview::Shared::default(),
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
        lines.extend(fact("Actor", vec![Span::raw(who_of(e))], cols, t));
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
        // With nothing to read, the event itself is the title.
        let title = Self::preview_key(row)
            .is_none()
            .then(|| format!("{word} · {}", clean(&git_ref)));
        super::preview::Top {
            title,
            lines,
            size: row.pr.and(row.pr_size),
            size_later: row.pr_size_later,
        }
    }

    fn facet_data(&self) -> ngt_core::filter::Facets {
        ngt_core::filter::Facets::for_rows(
            self.rows.iter().filter_map(|row| match row {
                Row::Event(i) => self.feed.as_ref()?.rows.get(*i),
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

    /// The event the cursor is on.
    fn chosen(&self) -> Option<&FeedRow> {
        match self.rows.get(self.sel)? {
            Row::Event(i) => self.feed.as_ref()?.rows.get(*i),
            Row::Day(_) => None,
        }
    }

    /// Move the cursor to the event row nearest `to`, looking in the
    /// direction of `down` first, and keep it on screen.
    fn select(&mut self, to: usize, down: bool) {
        let last = self.rows.len().saturating_sub(1);
        let to = to.min(last);
        let event = |i: &usize| matches!(self.rows.get(*i), Some(Row::Event(_)));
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
        let keep = self.chosen().map(|r| r.event.key.clone());
        self.build_keeping(keep);
    }

    fn build_keeping(&mut self, keep: Option<String>) {
        let tz = &self.tz;
        let Some(feed) = &self.feed else {
            return;
        };
        let filter = self.query.as_ref().map(FilterLine::applied);
        let mut rows = Vec::new();
        let mut day = None;
        let mut passing = 0;
        let (mut any_pr, mut any_page, mut any_push) = (false, false, false);
        // No time on events: `now` does not change the answer.
        for (i, r) in feed
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| filter.is_none_or(|f| f.matches(r, 0)))
        {
            passing += 1;
            any_pr |= r.pr.is_some();
            any_page |= Self::has_page(r);
            any_push |= push_of(r).is_some();
            if let Some(d) = local(r.event.occurred_at_ms, tz).map(|z| z.date())
                && Some(d) != day
            {
                rows.push(Row::Day(d));
                day = Some(d);
            }
            rows.push(Row::Event(i));
        }
        self.passing = passing;
        self.any_pr = any_pr;
        self.any_page = any_page;
        self.any_push = any_push;
        self.rows = rows;
        self.top = self.top.min(self.rows.len().saturating_sub(1));
        let at = keep.and_then(|k| {
            let feed = self.feed.as_ref()?;
            self.rows
                .iter()
                .position(|r| matches!(r, Row::Event(i) if feed.rows[*i].event.key == k))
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
        if let Some(look) = &f.last_looked {
            let when = ago(ctx.now_ms, look.at_ms);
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
        // What the feed covers (NEX-158): my world, or one repo.
        spans.push(Span::raw(format!(
            "· {} · {window} · {}",
            scope(self.filter.repo.as_deref(), f.repos),
            count(f.total, "event", "events")
        )));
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
        if short && f.history.reading {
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
        let Some(row) = self.chosen() else {
            return Vec::new();
        };
        let e = &row.event;
        let mut parts = vec![
            super::feed::when(e.occurred_at_ms, ctx.now_ms, &self.tz),
            clean(&row.repo),
            clean(&e.git_ref),
        ];
        if let Some(who) = &e.actor_login {
            parts.push(format!("by {}", clean(who)));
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

    /// The widths of an event row's columns for `cols` cells (0: not
    /// shown); the ref takes what is left.
    fn widths(cols: usize, widest: Widest) -> Widths {
        let mut repo = if cols >= 60 {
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
        let mut who = if cols >= 100 { 17 } else { 0 };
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
        let fixed = time + kind + who + shas + links + size + if repo > 0 { repo + 2 } else { 0 };
        let mut git_ref = cols.saturating_sub(fixed);
        // A ref is short: its column needs no more than its widest value
        // (NEX-283), so the values after it stay near.
        share_over(
            cols,
            TITLE_CAP.min(widest.git_ref.max("REF".len()) + 1),
            &mut git_ref,
            &mut [(&mut who, widest.who + 1), (&mut repo, widest.repo)],
        );
        Widths {
            time,
            repo,
            kind,
            git_ref,
            who,
            shas,
            links,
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
        let who = who_of(e);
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
            spans.push(Span::raw(format!(
                "{} ",
                fit(&git_ref, ref_w - 1, t.icons.ellipsis)
            )));
        }
        if who_w > 0 {
            spans.push(Span::raw(format!(
                "{} ",
                fit(&who, who_w - 1, t.icons.ellipsis)
            )));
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
}

impl Widest {
    fn of(feed: &Feed) -> Self {
        let mut w = Self::default();
        for r in &feed.rows {
            w.repo = w.repo.max(r.repo.chars().count());
            w.git_ref = w.git_ref.max(width(&clean(&ref_name(&r.event.git_ref))));
            w.who = w.who.max(width(&who_of(&r.event)));
        }
        w
    }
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
    kind: &'static str,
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
    };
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
        },
    ))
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

/// Who acted, as an event's row says it.
fn who_of(e: &EventRecord) -> String {
    super::text::author(e.actor_login.as_deref())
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
            self.note = Some(Message::info("this event's PR is not known"));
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
        let Some((number, push)) = push_of(row) else {
            self.note = Some(Message::info(no_push(row)));
            return Action::Consumed;
        };
        let target = PrTarget::Ref {
            host: None,
            full_name: row.repo.clone(),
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

    /// On top again, or a read was lost (NEX-145): the preview reads
    /// again.
    fn came_back(&mut self) {
        self.preview.came_back();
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
            BROWSE => self.chosen().is_some_and(Self::has_page),
            CLEAR => self.query.is_some(),
            // Only where the preview fits (NEX-44, as the list's).
            PREVIEW => self.pane.room(),
            SCROLL_PREVIEW => self.preview_on() && self.chosen().is_some(),
            // A push to a PR ngt knows, with both heads (NEX-314).
            COMPARE => !self.typing() && self.chosen().and_then(push_of).is_some(),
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
            ended_ms: None,
            // A repo of my world that never synced (NEX-144).
            // Short: it must fit the header's usual room after
            // "updating · " (NEX-231).
            no_age: f.map(|_| "not all synced"),
            no_age_short: None,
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
        let showing = match &self.feed {
            None => NOT_KNOWN.to_owned(),
            Some(f) if self.passing as u64 == f.total => format!("{} {}", f.total, events(f.total)),
            Some(f) => format!("{} of {} {}", self.passing, f.total, events(f.total)),
        };
        let since = self
            .feed
            .as_ref()
            .map_or(&self.filter.since, |f| &f.filter.since);
        let query = self.query.as_ref().map(|q| q.text());
        vec![
            Fact::new("showing", showing),
            Fact::new("window", window(since, "since you looked")),
            Fact::new("filter", filter_fact(query)),
        ]
    }

    fn reopen(&self) -> Option<Command> {
        Some(self.refresh())
    }

    fn view_key(&self) -> Option<String> {
        Some(view_key(&self.opened))
    }

    /// Leaving the feed is looking at it, up to what it showed last.
    fn on_leave(&self) -> Option<Command> {
        self.feed.as_ref().map(|f| Command::Looked {
            cursor: f.cursor,
            cache_id: f.cache_id.clone(),
        })
    }

    fn on_events_changed(&self) -> Option<Command> {
        Some(self.refresh())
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
            (SYNC, _) => return Action::Send(Command::SyncEvents),
            (BROWSE, _) => match self.chosen().map(Self::page_of) {
                Some(Ok(page)) => return Action::Send(Command::Browse(page)),
                Some(Err(why)) => self.note = Some(Message::info(why)),
                None => {}
            },
            (FACETS, _) => self.facets.open(self.facet_data()),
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
                let keep = self.chosen().map(|r| r.event.key.clone());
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
                        push.kind,
                    ))));
                }
            }
            Update::FindFailed {
                target, message, ..
            } if self.comparing.as_ref().is_some_and(|(t, _)| t == target) => {
                self.comparing = None;
                self.note = Some(Message::failure(message.clone()));
            }
            Update::PreviewNumber { .. }
            | Update::PreviewNumberFailed { .. }
            | Update::LandingRuns(_)
            | Update::LandingRunsFailed { .. } => self.preview.update(event),
            _ => {}
        }
        if self.facets.is_open()
            && matches!(event, Update::Activity(feed) if feed.filter == self.filter)
        {
            self.facets.refresh(self.facet_data());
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
        let body = super::feed::header(frame, area, summary, notes, ctx.theme);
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
                    (self.passing, feed.rows.len()),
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
                let top = self.preview_top(row, ctx, usize::from(pane.width));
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
            (Some(heat), Some(feed)) if heat_room && heat.hours > 0 => {
                let [top, rest] =
                    Layout::vertical([Constraint::Length(HEAT_ROWS), Constraint::Fill(1)])
                        .areas(body);
                // What the heat counts: the feed's repo, actor and kinds,
                // not the `/` filter, which works on the rows read.
                let f = &feed.filter;
                let mut scope = f.repo.as_deref().map_or("your repos".to_owned(), clean);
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
            let partial = partial_empty(
                feed.unsynced > 0 || feed.synced_at_ms.is_none(),
                feed.failing > 0 || feed.problem.is_some(),
            );
            let text = match partial {
                _ if feed.repos == 0 => {
                    "   No events yet. ngt reads them for the repos of your sections and of :next."
                }
                Some(why) => why,
                None if self.available(OLDER) => {
                    "   Nothing happened in this window · m reads older events"
                }
                None => "   Nothing happened in this window.",
            };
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
        let w = Self::widths(cols, self.widest);
        let [heads, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        frame.render_widget(Self::heads(w, t), heads);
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
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}
