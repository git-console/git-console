//! The Shipped tab of `:next` (NEX-440, `docs/specs/follow.md` section 5,
//! doc 72): my PRs of a window, counted, then each by its outcome. Its
//! rows, its cursor and how it draws; `:next` holds its keys.

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::KeyCode;
use gic_core::shipped::{self, Outcome, Row, Stored};
use gic_proto::PrId;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::columns::{self, Repos};
use super::filter_line::{self, FilterLine};
use super::follow::{self, CELLS, ReadyPrs};
use super::rows::{Gone, Kind, Rows};
use super::text::{clean, fit, right, width};
use super::{Ctx, form};
use crate::format::{AGO_W, ago};
use crate::subject::{PrAt, Subject};
use crate::theme::Theme;

/// A line of the tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// A group's head: its index in `groups`, and its count.
    Head(usize, usize),
    /// A row: its index in the census's rows.
    Row(usize),
}

impl Place {
    fn kind(self) -> Kind {
        match self {
            Self::Head(..) => Kind::Head,
            Self::Row(_) => Kind::Item,
        }
    }
}

/// The widths of the columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    reference: usize,
    title: usize,
    words: usize,
}

/// Cells before the reference: the cursor, a space.
const LEAD: usize = 2;
const GAP: usize = columns::GAP;
const REFERENCE: usize = 24;
const REFERENCE_MIN: usize = 12;
const TITLE_MIN: usize = 12;
const TITLE_GOOD: usize = 40;
const WORDS_MIN: usize = 18;
const WORDS: usize = 44;

impl Columns {
    /// The words in their short form first, then the reference, then the
    /// title; what is left goes to the title until it reads well, to the
    /// words, to the title, up to the longest one (past it the path would
    /// stand far from its row, NEX-451), and to the widest words. `widest`
    /// is the rows' widest reference, words and title.
    fn of(widest: (usize, usize, usize), cols: usize) -> Self {
        // One free cell at the end.
        let fixed = LEAD + GAP + CELLS + GAP + GAP + AGO_W + 1;
        let reference = widest.0.clamp(9, REFERENCE);
        let mut words = widest.1.clamp("OUTCOME".len(), WORDS_MIN);
        let free = cols.saturating_sub(fixed);
        let mut title = match free.saturating_sub(reference + GAP + words) {
            n if n < TITLE_MIN => 0,
            n => n.min(TITLE_GOOD),
        };
        let gap = if title == 0 { 0 } else { GAP };
        let mut left = free.saturating_sub(reference + gap + title + words);
        let n = left.min(widest.1.min(WORDS).saturating_sub(words));
        words += n;
        left -= n;
        if title > 0 {
            let n = left.min(widest.2.saturating_sub(title));
            title += n;
            words += (left - n).min(widest.1.saturating_sub(words));
        } else {
            words += left;
        }
        // Too narrow for all of it: the reference gives way first.
        let used = fixed + reference + gap + title + words;
        let reference = reference
            - used
                .saturating_sub(cols)
                .min(reference - REFERENCE_MIN.min(reference));
        Self {
            reference,
            title,
            words,
        }
    }

    fn heads(self, t: &Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let mut s = format!("{}{}  ", " ".repeat(LEAD), fit("PR", self.reference, ell));
        if self.title > 0 {
            s.push_str(&fit("TITLE", self.title, ell));
            s.push_str("  ");
        }
        s.push_str(&fit(follow::PATH_HEAD, CELLS, ell));
        s.push_str("  ");
        s.push_str(&fit("OUTCOME", self.words, ell));
        s.push_str("  ");
        s.push_str(&right("SINCE", AGO_W, ell));
        Line::styled(s, t.faint)
    }
}

/// Whether an open PR is approved and waits for its merge, from its
/// stored row, as Following says it: one PR, one word on both tabs. With
/// it, since when the queue knows it ready.
fn approval(r: &Row, ready: &ReadyPrs, now_ms: i64) -> (follow::Approval, Option<i64>) {
    ready.approval(r.open_row.as_deref(), now_ms)
}

/// The tab, from the last census the session sent.
pub struct Shipped {
    census: Option<Arc<Stored>>,
    /// The window asked for, in days.
    days: u32,
    syncing: bool,
    problem: Option<String>,
    /// The `/` filter, and the rows that pass it.
    query: Option<FilterLine<Row>>,
    passing: Vec<usize>,
    groups: Vec<Outcome>,
    layout: Vec<Place>,
    list: Rows<PrId>,
    repos: Repos,
    /// What the queue knows to be ready to merge.
    ready: Arc<ReadyPrs>,
    /// The widest reference, words and title; measured at the first frame after a
    /// change.
    widest: Cell<Option<(usize, usize, usize)>>,
    /// The counts and how much was read, built when the census comes, not
    /// in each frame (review of #938: about 5,000 allocations a frame at
    /// the tested limit).
    head: Option<[String; 2]>,
    /// The local time zone (ADR 0020): `shipped as text` says local dates.
    tz: jiff::tz::TimeZone,
}

impl Default for Shipped {
    fn default() -> Self {
        Self::new(shipped::DEFAULT_DAYS)
    }
}

impl Shipped {
    pub fn new(days: u32) -> Self {
        Self {
            census: None,
            days,
            syncing: false,
            problem: None,
            query: None,
            passing: Vec::new(),
            groups: Vec::new(),
            layout: Vec::new(),
            list: Rows::default(),
            repos: Repos::default(),
            ready: Arc::default(),
            widest: Cell::new(None),
            head: None,
            tz: jiff::tz::TimeZone::UTC,
        }
    }

    pub fn with_zone(mut self, tz: jiff::tz::TimeZone) -> Self {
        self.tz = tz;
        self
    }

    /// A new queue: the words and the times of PRs that are ready.
    pub fn set_ready(&mut self, ready: Arc<ReadyPrs>) {
        self.ready = ready;
        self.widest.set(None);
    }

    /// The window asked for, in days.
    pub fn days(&self) -> u32 {
        self.days
    }

    /// Ask for another window: the session reads it.
    pub fn ask(&mut self, days: u32) {
        self.days = days;
    }

    /// What the session sent. The cursor keeps its PR; when it is gone,
    /// its place.
    pub fn set(
        &mut self,
        census: Option<Arc<Stored>>,
        days: u32,
        syncing: bool,
        problem: Option<String>,
    ) {
        // An answer for another window than the one now asked for.
        if days != self.days {
            return;
        }
        self.syncing = syncing;
        self.problem = problem;
        // A failed read sends nothing new: keep what is shown.
        if census.is_some() || self.census.is_none() {
            self.census = census;
            self.head = self.census.as_deref().map(|s| {
                let view = shipped::View::of(s, &shipped::Filter::default());
                [
                    shipped::text::tab_counts(&view),
                    shipped::text::tab_read(&view),
                ]
            });
        }
        self.rebuild(Gone::Place);
    }

    /// The census shown, when it is of the window asked for.
    fn stored(&self) -> Option<&Stored> {
        self.census.as_deref()
    }

    fn rows(&self) -> &[Row] {
        self.stored().map_or(&[], |s| s.rows.as_slice())
    }

    fn rebuild(&mut self, gone: Gone) {
        let census = self.census.clone();
        let rows: &[Row] = census.as_deref().map_or(&[], |s| s.rows.as_slice());
        let filter = self.query.as_ref().map(FilterLine::applied);
        let passing: Vec<usize> = (0..rows.len())
            .filter(|&i| filter.is_none_or(|f| f.matches(&rows[i], 0)))
            .collect();
        let refs: Vec<(usize, &Row)> = passing.iter().map(|&i| (i, &rows[i])).collect();
        let mut layout = Vec::with_capacity(refs.len() + 12);
        let mut groups = Vec::new();
        for (outcome, members) in shipped::groups(&refs) {
            layout.push(Place::Head(groups.len(), members.len()));
            layout.extend(members.into_iter().map(Place::Row));
            groups.push(outcome);
        }
        self.passing = passing;
        self.repos = Repos::of(rows.iter().map(|r| r.pr.repo.full_name.as_str()));
        self.layout = layout;
        self.groups = groups;
        self.widest.set(None);
        let layout = &self.layout;
        let kind = |i: usize| layout[i].kind();
        let find = |id: &PrId| {
            (layout.iter()).position(|p| matches!(*p, Place::Row(i) if rows[i].id == *id))
        };
        let at = (self.list).placed(gone, layout.len(), kind, find);
        self.go(at);
    }

    fn go(&mut self, at: Option<usize>) {
        let key = at
            .and_then(|at| self.row_at(at))
            .map(|i| self.rows()[i].id.clone());
        self.list.put(at, key);
    }

    fn row_at(&self, at: usize) -> Option<usize> {
        match *self.layout.get(at)? {
            Place::Row(i) => Some(i),
            Place::Head(..) => None,
        }
    }

    /// A key that moves.
    pub fn moves(&mut self, code: KeyCode) {
        let kind = |i: usize| self.layout[i].kind();
        let at = self.list.moved(code, self.layout.len(), kind);
        self.go(at);
    }

    pub fn chosen(&self) -> Option<&Row> {
        self.row_at(self.list.at()).map(|i| &self.rows()[i])
    }

    /// What the cursor is on: a PR by its repo and number (the census
    /// holds no summary to open from).
    pub fn subject(&self) -> Subject<'_> {
        Subject {
            pr: (self.chosen()).map(|r| PrAt::Number(&r.pr.repo.full_name, r.pr.number)),
            ..Subject::default()
        }
    }

    /// The chosen row's page on the host.
    pub fn page(&self) -> Option<gic_core::web::Page> {
        let r = self.chosen()?;
        Some(gic_core::web::Page::Pr {
            repo: r.pr.repo.full_name.clone(),
            number: r.pr.number,
            files: false,
        })
    }

    /// How many rows the census holds; `None` until one is stored.
    pub fn held(&self) -> Option<usize> {
        self.stored().map(|s| s.rows.len())
    }

    /// When the census was read, for the status line.
    pub fn age(&self) -> Option<i64> {
        self.stored().map(|s| s.read_at_ms)
    }

    pub fn syncing(&self) -> bool {
        self.syncing
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn query(&self) -> Option<&FilterLine<Row>> {
        self.query.as_ref()
    }

    pub fn editing(&mut self) -> Option<&mut FilterLine<Row>> {
        self.query.as_mut().filter(|q| q.editing())
    }

    pub fn filter(&mut self) {
        self.query.get_or_insert_with(FilterLine::new).edit();
    }

    pub fn clear(&mut self) {
        self.query = None;
        self.rebuild(Gone::Place);
    }

    pub fn toggle(&mut self, word: &str) {
        let step = filter_line::toggle(&mut self.query, word);
        self.step(step);
    }

    pub fn step(&mut self, step: filter_line::Step) {
        match step {
            filter_line::Step::Changed => self.rebuild(Gone::First),
            filter_line::Step::Cleared => self.clear(),
            filter_line::Step::Move(code) => self.moves(code),
            filter_line::Step::Kept => {}
        }
    }

    /// The values of the rows that show, for the picker: `is:` keeps one
    /// count's rows.
    pub fn facets(&self) -> gic_core::filter::Facets {
        let rows = self.passing.iter().map(|&i| &self.rows()[i]);
        gic_core::filter::Facets::for_rows(rows, 0)
    }

    pub fn matched(&self) -> (usize, usize) {
        (self.passing.len(), self.rows().len())
    }

    /// `last 30 days` after the tabs. While the census of another window
    /// shows: `reading the last 7 days` while the session reads it, else
    /// that the window asked for is not read (review of #938).
    pub fn more(&self, t: &Theme) -> Vec<Span<'static>> {
        let text = match self.stored() {
            Some(s) if s.days != self.days && self.syncing => format!(
                " \u{b7} last {} days \u{b7} reading the last {} days",
                s.days, self.days
            ),
            Some(s) if s.days != self.days => format!(
                " \u{b7} last {} days shown, {} days not read",
                s.days, self.days
            ),
            Some(s) => format!(" \u{b7} last {} days", s.days),
            None => format!(" \u{b7} last {} days", self.days),
        };
        vec![Span::styled(text, t.muted)]
    }

    /// The counts and how much was read, under the tabs.
    pub fn header(&self, t: &Theme) -> Vec<Line<'static>> {
        let Some([counts, read]) = &self.head else {
            return Vec::new();
        };
        vec![
            Line::styled(format!("  {counts}"), t.body),
            Line::styled(format!("  {read}"), t.muted),
        ]
    }

    /// `shipped as text`: the md of `gic shipped --format md` for the
    /// window shown and the census's rows, counts and links, no titles.
    /// `None` with no census.
    pub fn as_text(&self, host: &str) -> Option<String> {
        let s = self.stored()?;
        let offset = |ms: i64| {
            jiff::Timestamp::from_millisecond(ms).map_or(0, |ts| self.tz.to_offset(ts).seconds())
        };
        let local = shipped::text::Local {
            from_offset_s: offset(s.from_ms),
            to_offset_s: offset(s.to_ms),
        };
        let view = shipped::View::of(s, &shipped::Filter::default());
        Some(shipped::text::md(&view, local, host))
    }

    /// The widest reference, words and title, not measured in each frame.
    fn widest(&self, now_ms: i64, t: &Theme) -> (usize, usize, usize) {
        if let Some(w) = self.widest.get() {
            return w;
        }
        let mut w = (0, 0, 0);
        for r in self.rows() {
            let reference = columns::cells(self.repos.shown(&r.pr.repo.full_name))
                + columns::number(r.pr.number);
            w.0 = w.0.max(reference);
            let (approval, _) = approval(r, &self.ready, now_ms);
            let words = follow::words(r.standing.as_ref(), approval, usize::MAX, now_ms, t);
            w.1 = w.1.max(width(&words));
            let title = r.title.as_deref().map_or(0, columns::cells);
            w.2 = w.2.max(title);
        }
        self.widest.set(Some(w));
        w
    }

    pub fn render(&self, frame: &mut Frame, body: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        let Some(s) = self.stored() else {
            let line = match (&self.problem, self.syncing) {
                (Some(p), _) => form::failed(p, t),
                (None, true) => form::says(
                    &format!("Reading my PRs of the last {} days", self.days),
                    &[],
                    t,
                ),
                (None, false) => form::says(
                    &format!("My PRs of the last {} days are not read yet", self.days),
                    &[("r", "reads them")],
                    t,
                ),
            };
            let line = match ctx.blocked {
                Some(blocked) => blocked.not_read(t),
                None => line,
            };
            form::draw(frame, body, vec![line]);
            return;
        };
        if s.rows.is_empty() {
            let says = format!("No PR of mine in the last {} days", s.days);
            form::draw(frame, body, vec![form::says(&says, &[], t)]);
            return;
        }
        if self.passing.is_empty() {
            let query = self.query.as_ref().map_or("", FilterLine::text);
            let line = form::no_match("PR", query, "", &[], t);
            form::draw(frame, body, vec![line]);
            return;
        }
        let c = Columns::of(self.widest(ctx.now_ms, t), usize::from(body.width.max(1)));
        let [heads, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        frame.render_widget(crate::components::text::Row(c.heads(t)), heads);
        let height = usize::from(body.height).max(1);
        let kind = |i: usize| self.layout[i].kind();
        let window = (self.list).window(height, self.layout.len(), kind, |_| 1);
        let chosen = self.chosen().map(|_| self.list.at());
        let lines: Vec<Line> = (window.clone().enumerate())
            .map(|(y, at)| {
                let mut line = self.line(self.layout[at], c, ctx.now_ms, t);
                if chosen != Some(at) {
                    return line;
                }
                ctx.select_row(body, y);
                line.spans[0] = Span::styled(t.icons.cursor, t.accent);
                line.style(t.selected)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        for (at, y) in window.zip(body.y..body.bottom()) {
            let Some(i) = self.row_at(at) else { continue };
            let r = &self.rows()[i];
            let area = Rect {
                y,
                height: 1,
                ..body
            };
            let page = gic_core::web::Page::Pr {
                repo: r.pr.repo.full_name.clone(),
                number: r.pr.number,
                files: false,
            };
            ctx.link(area, self.reference(r, c.reference, t), page);
        }
    }

    fn reference(&self, r: &Row, cols: usize, t: &Theme) -> String {
        (self.repos).numbered(&r.pr.repo.full_name, r.pr.number, cols, t.icons.ellipsis)
    }

    fn line(&self, place: Place, c: Columns, now_ms: i64, t: &Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let r = match place {
            Place::Head(g, n) => {
                let outcome = &self.groups[g];
                let tone = match outcome {
                    Outcome::WaitsOnYou => t.alert,
                    _ => t.muted,
                };
                // A tag and a repo name are host text: cleaned as every
                // other cell is (review of #938).
                let words = gic_core::text::same_on_every_terminal(&outcome.words());
                return Line::from(vec![
                    Span::styled(format!("  {words}"), t.muted),
                    Span::styled(format!("  {n}"), tone),
                ]);
            }
            Place::Row(i) => &self.rows()[i],
        };
        // The cursor's cell first: it takes the place of the first span.
        let mut spans = vec![
            Span::raw(" "),
            Span::raw(" ".repeat(LEAD - 1)),
            Span::styled(
                fit(&self.reference(r, c.reference, t), c.reference, ell),
                t.muted,
            ),
            Span::raw(" ".repeat(GAP)),
        ];
        if c.title > 0 {
            let (title, style) = match &r.title {
                Some(title) => (clean(title), t.body),
                None => ("title not read".to_owned(), t.faint),
            };
            spans.push(Span::styled(fit(&title, c.title, ell), style));
            spans.push(Span::raw(" ".repeat(GAP)));
        }
        let standing = r.standing.as_ref();
        spans.extend(follow::path(standing, now_ms, t));
        let approval = approval(r, &self.ready, now_ms);
        let said = follow::words(standing, approval.0, c.words, now_ms, t);
        let since = follow::since(standing, approval, now_ms);
        let since = since.map_or_else(|| "?".to_owned(), |ms| ago(now_ms, ms));
        spans.extend([
            Span::raw(" ".repeat(GAP)),
            Span::styled(fit(&said, c.words, ell), follow::tone(standing, t)),
            Span::raw(" ".repeat(GAP)),
            Span::styled(right(&since, AGO_W, ell), t.muted),
        ]);
        Line::from(spans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-451: the path stands beside the longest title, the words get
    /// what is left, and no width is passed.
    #[test]
    fn the_title_ends_at_the_longest_one() {
        let c = Columns::of((18, 90, 60), 300);
        assert_eq!((c.title, c.words), (60, 90));
        for cols in 60..300 {
            let c = Columns::of((18, 90, 60), cols);
            assert!(c.title <= 60, "{cols}: {c:?}");
            let gap = if c.title == 0 { 0 } else { GAP };
            let fixed = LEAD + GAP + CELLS + GAP + GAP + AGO_W + 1;
            let used = fixed + c.reference + gap + c.title + c.words;
            assert!(used <= cols, "{cols}: {c:?}");
        }
    }
}
