//! The review queue: the first screen (NEX-11).
//!
//! Layout and wording follow `docs/research/engineering/15-pr-list-ux.md`
//! and the founder's choices: glyph columns for CI and review, recently
//! updated first, stale mark after two missed polls. Data accuracy rules
//! (AGENTS.md): unknown is `?`, never a state; "nothing waiting" only after a
//! successful sync; old data stays on screen with its age after a failure.

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::cache::{PrSummary, SectionView, SyncStatus};
use ngt_core::session::{Command, LIST_LIMIT, Section, Update, schedule};
use ngt_proto::{PrId, PrState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use std::cell::Cell;

use super::list_view::{ListCursor, Viewport};
use super::text::{fit, right, width};
use super::{Binding, Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::{age, ago};

/// Data older than two missed polls is marked stale (founder, 2026-09-24).
pub const STALE_AFTER_MS: i64 = 2 * schedule::FOCUSED.as_millis() as i64;

const BINDINGS: [Binding; 3] = [
    Binding {
        key: "enter",
        label: "open",
    },
    Binding {
        key: "j/k",
        label: "move",
    },
    Binding {
        key: "r",
        label: "sync",
    },
];

/// With more than one section: the same keys, plus switching.
const BINDINGS_SECTIONS: [Binding; 4] = [
    BINDINGS[0],
    BINDINGS[1],
    BINDINGS[2],
    Binding {
        key: "tab/1-9",
        label: "section",
    },
];

pub struct PrListView {
    /// Every section, in the session's order; `active` is on screen.
    sections: Vec<Section>,
    active: usize,
    /// `login@host` of the data on screen.
    account: Option<String>,
    host: String,
    view: Option<SectionView>,
    syncing: bool,
    blocked: Option<(String, Option<String>)>,
    cursor: ListCursor,
    viewport: Cell<Viewport>,
}

impl PrListView {
    /// `sections` in the order the session got them; the first is shown.
    pub fn new(sections: Vec<Section>) -> Self {
        assert!(!sections.is_empty(), "at least one section");
        Self {
            sections,
            active: 0,
            account: None,
            host: "github.com".into(),
            view: None,
            syncing: false,
            blocked: None,
            cursor: ListCursor::new(0),
            viewport: Cell::new(Viewport::default()),
        }
    }

    fn title(&self) -> &str {
        &self.sections[self.active].title
    }

    /// Show another section. Its rows come from the session; until then the
    /// list is empty, never the old section's rows under the new title.
    fn switch(&mut self, index: usize) -> Action {
        if index >= self.sections.len() || index == self.active {
            return Action::None;
        }
        self.active = index;
        self.view = None;
        self.cursor = ListCursor::new(0);
        self.viewport.set(Viewport::default());
        Action::Send(Command::Show(index))
    }

    fn prs(&self) -> &[PrSummary] {
        self.view.as_ref().map_or(&[], |v| v.prs.as_slice())
    }

    fn sync(&self) -> Option<&SyncStatus> {
        self.view.as_ref().and_then(|v| v.sync.as_ref())
    }

    fn selected(&self) -> Option<&PrSummary> {
        self.cursor.selected().and_then(|i| self.prs().get(i))
    }

    /// Another account: nothing of the old one may stay on screen. The new
    /// account's cached list follows at once.
    fn set_account(&mut self, label: &str) {
        if self.account.as_deref().is_some_and(|old| old != label) {
            self.view = None;
            self.blocked = None;
            self.syncing = false;
            self.cursor = ListCursor::new(0);
            self.viewport.set(Viewport::default());
        }
        self.account = Some(label.to_owned());
        if let Some((_, host)) = label.rsplit_once('@') {
            self.host = host.to_owned();
        }
    }

    /// Replace the data; keep the same PR selected if it is still listed.
    fn set_view(&mut self, view: SectionView) {
        let keep: Option<PrId> = self.selected().map(|p| p.id.clone());
        self.view = Some(view);
        self.cursor.set_total(self.prs().len());
        if let Some(id) = keep
            && let Some(pos) = self.prs().iter().position(|p| p.id == id)
        {
            self.cursor.select(pos);
        }
    }

    /// Stale: no successful sync yet, the last attempt failed, or the data
    /// is older than two missed polls.
    pub fn is_stale(&self, now_ms: i64) -> bool {
        match self.sync() {
            None => true,
            Some(s) => {
                s.last_error.is_some()
                    || s.last_synced_at_ms
                        .is_none_or(|t| now_ms - t > STALE_AFTER_MS)
            }
        }
    }

    fn title_line(&self, ctx: &Ctx<'_>, width_cells: u16) -> Line<'static> {
        let t = ctx.theme;
        let n = self.prs().len();
        // No count before a successful sync: the count is unknown, not 0.
        let (count, count_style) = match self.sync() {
            Some(SyncStatus {
                last_synced_at_ms: None,
                ..
            })
            | None => (String::new(), t.title),
            Some(SyncStatus {
                complete: Some(false),
                total,
                ..
            }) => (format!("({})", incomplete_count(n, *total)), t.warn),
            // Complete, but the list stopped at LIST_LIMIT rows.
            Some(SyncStatus {
                total: Some(total), ..
            }) if cut_at_limit(n, *total) => (format!("({n} of {total})"), t.warn),
            Some(_) => (format!("({n})"), t.title),
        };
        let mut spans = self.tabs(ctx, &count, count_style, false);
        let has_data = self.sync().is_some_and(|s| s.last_synced_at_ms.is_some());
        let note = match self.sync().and_then(|s| s.last_synced_at_ms) {
            Some(at) if has_data && self.is_stale(ctx.now_ms) => Span::styled(
                format!(" STALE: data from {} ", ago(ctx.now_ms, at)),
                t.alert,
            ),
            _ => Span::raw(format!(" sort: updated {} ", t.icons.sort_desc)),
        };
        let tabs_width = |spans: &[Span]| spans.iter().map(|s| width(&s.content)).sum::<usize>();
        if tabs_width(&spans) + 2 + width(&note.content) > usize::from(width_cells) {
            // Narrow: other sections by number only; the note keeps its place.
            spans = self.tabs(ctx, &count, count_style, true);
        }
        let used = tabs_width(&spans) + 2 + width(&note.content);
        spans.push(Span::raw(t.icons.rule.repeat(2)));
        spans.push(note);
        let rest = usize::from(width_cells).saturating_sub(used);
        spans.push(Span::raw(t.icons.rule.repeat(rest)));
        Line::from(spans)
    }

    /// The section tabs: the active one with its count, the others dim.
    /// `short`: the others by number only.
    fn tabs(
        &self,
        ctx: &Ctx<'_>,
        count: &str,
        count_style: Style,
        short: bool,
    ) -> Vec<Span<'static>> {
        let t = ctx.theme;
        if self.sections.len() == 1 {
            let mut spans = vec![Span::styled(format!(" {} ", self.title()), t.title)];
            if !count.is_empty() {
                spans.push(Span::styled(format!("{count} "), count_style));
            }
            return spans;
        }
        // Brackets mark the active tab without colour (ADR 0005).
        let mut spans = vec![Span::raw(" ")];
        for (i, s) in self.sections.iter().enumerate() {
            if i == self.active {
                spans.push(Span::styled(format!("[{} {}", i + 1, s.title), t.title));
                if !count.is_empty() {
                    spans.push(Span::styled(format!(" {count}"), count_style));
                }
                spans.push(Span::styled("]  ", t.title));
            } else if short {
                spans.push(Span::styled(format!("{}  ", i + 1), t.dim));
            } else {
                spans.push(Span::styled(format!("{} {}  ", i + 1, s.title), t.dim));
            }
        }
        spans
    }

    fn status_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let i = &t.icons;
        let now = ctx.now_ms;
        let data_age = |s: &SyncStatus| match s.last_synced_at_ms {
            Some(at) => format!("data {} old", age(now, at)),
            None => "no data yet".into(),
        };
        if let Some((message, hint)) = &self.blocked {
            let mut text = format!(" {} {message}", i.bad);
            if let Some(h) = hint {
                text.push_str(&format!(" {} {h}", "·"));
            }
            return Line::styled(text, t.alert);
        }
        if self.syncing {
            let last = self
                .sync()
                .and_then(|s| s.last_synced_at_ms)
                .map_or(String::new(), |at| {
                    format!(" · last synced {}", ago(now, at))
                });
            return Line::styled(format!(" syncing…{last}"), t.dim);
        }
        let Some(s) = self.sync() else {
            return Line::raw("");
        };
        if let Some(err) = &s.last_error {
            // The next try, when a backoff or the host's rate limit holds it.
            let next = s
                .next_allowed_at_ms
                .filter(|at| *at > now)
                .map_or(String::new(), |at| {
                    format!(" · next try in {}", wait(now, at))
                });
            return Line::styled(
                format!(
                    " {} sync failed {}: {} · {}{next}",
                    i.bad,
                    ago(now, s.last_attempt_at_ms),
                    err.message,
                    data_age(s)
                ),
                t.alert,
            );
        }
        let n = self.prs().len();
        let mut text = format!(
            " {} synced {} · {n} PR{}",
            i.ok,
            s.last_synced_at_ms
                .map_or_else(|| "never".into(), |at| ago(now, at)),
            if n == 1 { "" } else { "s" }
        );
        let mut style = t.good;
        if s.complete == Some(false) {
            text.push_str(&format!(
                " · incomplete: {} shown",
                incomplete_count(n, s.total)
            ));
            style = t.warn;
        } else if let Some(total) = s.total.filter(|t| cut_at_limit(n, *t)) {
            text.push_str(&format!(" · first {n} of {total} shown"));
            style = t.warn;
        }
        // Older than two missed polls without a failure: say so, not "ok".
        if self.is_stale(now) {
            style = t.warn;
        }
        Line::styled(text, style)
    }

    /// Text for a list with no rows. Never claims "nothing waiting" without
    /// a successful sync.
    fn empty_text(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let now = ctx.now_ms;
        let host = &self.host;
        let lines: Vec<String> = match (self.sync(), &self.blocked) {
            (None, Some((message, hint))) => vec![
                format!("Could not load the list: {message}"),
                hint.clone().unwrap_or_default(),
            ],
            (None, None) => vec![format!("Fetching from {host}…")],
            (Some(s), _) => match (s.last_synced_at_ms, &s.last_error) {
                (None, Some(err)) => vec![
                    format!("Could not load the list: {}", err.message),
                    "Press r to retry.".into(),
                ],
                (None, None) => vec![format!("Fetching from {host}…")],
                (Some(at), Some(_)) => vec![
                    format!(
                        "No pull requests matched at the last successful check, {}.",
                        ago(now, at)
                    ),
                    "The latest check failed; see below. Press r to retry.".into(),
                ],
                (Some(at), None) if self.blocked.is_some() || self.is_stale(now) => vec![
                    format!(
                        "No pull requests matched at the last successful check, {}.",
                        ago(now, at)
                    ),
                    "This may be out of date. Press r to sync now.".into(),
                ],
                (Some(at), None) => vec![
                    format!("No pull requests in \u{201c}{}\u{201d}.", self.title()),
                    format!("Last checked {} on {host}.", ago(now, at)),
                    "Press r to sync now.".into(),
                ],
            },
        };
        let mut out = vec![Line::raw("")];
        out.extend(
            lines
                .into_iter()
                .filter(|l| !l.is_empty())
                .map(|l| Line::raw(format!("   {l}"))),
        );
        out
    }
}

/// A short wait: "40s", "3m". Rounded up, so it never reads "0s".
fn wait(now_ms: i64, at_ms: i64) -> String {
    let secs = u64::try_from(at_ms - now_ms).unwrap_or(0).div_ceil(1_000);
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m", secs.div_ceil(60))
    }
}

/// The list stopped at its limit and the host has more. A host total above
/// a shorter complete list is not "more rows": GitHub's count can include
/// results it does not return, so then the list shows only its own count.
fn cut_at_limit(n: usize, total: u64) -> bool {
    n >= LIST_LIMIT && total > n as u64
}

/// "n of total" only when the host's total is known and larger; a host
/// total can lag the list, so otherwise just "n+" (more may exist).
fn incomplete_count(n: usize, total: Option<u64>) -> String {
    match total {
        Some(total) if total > n as u64 => format!("{n} of {total}"),
        _ => format!("{n}+"),
    }
}

/// Column widths for a terminal width. Columns drop as it narrows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    repo: usize,
    number: usize,
    title: usize,
    author: usize,
    labels: usize,
    comments: usize,
    created: usize,
    updated: usize,
}

fn columns(total: u16) -> Columns {
    let total = usize::from(total);
    let wide = total >= 140;
    let mut c = Columns {
        repo: if wide { 28 } else { 14 },
        number: if wide { 7 } else { 6 },
        title: 0,
        author: if wide { 16 } else { 10 },
        labels: if wide { 24 } else { 0 },
        comments: if wide { 4 } else { 0 },
        created: if wide { 4 } else { 0 },
        updated: 4,
    };
    // Lead space, two glyphs, and a space after every column.
    let fixed = |c: &Columns| {
        5 + [
            c.repo, c.number, c.author, c.labels, c.comments, c.created, c.updated,
        ]
        .iter()
        .filter(|w| **w > 0)
        .map(|w| w + 1)
        .sum::<usize>()
    };
    // Keep at least 12 cells of title: drop author, then repo.
    if total.saturating_sub(fixed(&c)) < 12 {
        c.author = 0;
    }
    if total.saturating_sub(fixed(&c)) < 12 {
        c.repo = 0;
    }
    c.title = total.saturating_sub(fixed(&c) + 1);
    c
}

impl Component for PrListView {
    fn handle_key(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.cursor.down(),
            KeyCode::Up | KeyCode::Char('k') => self.cursor.up(),
            KeyCode::Home | KeyCode::Char('g') => self.cursor.first(),
            KeyCode::End | KeyCode::Char('G') => self.cursor.last(),
            KeyCode::Enter => {
                return self
                    .selected()
                    .map_or(Action::None, |p| Action::Open(Box::new(p.clone())));
            }
            KeyCode::Char('r') => return Action::Send(Command::Refresh),
            KeyCode::Char(d @ '1'..='9') => {
                return self.switch(usize::from(d as u8 - b'1'));
            }
            KeyCode::Tab => return self.switch((self.active + 1) % self.sections.len()),
            KeyCode::BackTab => {
                let n = self.sections.len();
                return self.switch((self.active + n - 1) % n);
            }
            _ => return Action::None,
        }
        Action::None
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            // Only the section on screen: a late view of another section
            // must never show under this title.
            Update::Section(view) if view.key == self.sections[self.active].key => {
                self.set_view(view.clone());
            }
            Update::Section(_) => {}
            Update::Syncing(on) => {
                self.syncing = *on;
                if *on {
                    self.blocked = None;
                }
            }
            Update::Blocked {
                message,
                remediation,
                ..
            } => self.blocked = Some((message.clone(), remediation.clone())),
            Update::Account { label, .. } => self.set_account(label),
            Update::Pr(_) | Update::PrMissing(_) | Update::DetailFailed { .. } => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        let [title, body, status] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(area);
        frame.render_widget(self.title_line(ctx, title.width), title);
        frame.render_widget(self.status_line(ctx), status);

        if self.prs().is_empty() {
            frame.render_widget(
                Paragraph::new(self.empty_text(ctx)).wrap(Wrap { trim: false }),
                body,
            );
            return;
        }

        let c = columns(body.width);
        let [head, rows] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        let ell = t.icons.ellipsis;
        let mut header = String::from(" C R ");
        if c.repo > 0 {
            header.push_str(&fit("REPO", c.repo, ell));
            header.push(' ');
        }
        header.push_str(&right("#", c.number, ell));
        header.push(' ');
        header.push_str(&fit("TITLE", c.title, ell));
        header.push(' ');
        for (w, name) in [(c.labels, "LABELS"), (c.author, "AUTHOR")] {
            if w > 0 {
                header.push_str(&fit(name, w, ell));
                header.push(' ');
            }
        }
        for (w, name) in [(c.comments, "CMT"), (c.created, "AGE"), (c.updated, "UPD")] {
            if w > 0 {
                header.push_str(&right(name, w, ell));
                header.push(' ');
            }
        }
        frame.render_widget(Line::styled(header, t.dim), head);

        let view = self
            .viewport
            .get()
            .resize(usize::from(rows.height), self.prs().len())
            .follow(self.cursor.selected());
        self.viewport.set(view);
        let lines: Vec<Line> = view
            .range()
            .map(|pos| {
                let pr = &self.prs()[pos];
                let line = row(pr, &c, ctx);
                if Some(pos) == self.cursor.selected() {
                    line.style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), rows);
    }

    fn keybindings(&self) -> &[Binding] {
        if self.sections.len() > 1 {
            &BINDINGS_SECTIONS
        } else {
            &BINDINGS
        }
    }
}

fn row(pr: &PrSummary, c: &Columns, ctx: &Ctx<'_>) -> Line<'static> {
    let t = ctx.theme;
    let ell = t.icons.ellipsis;
    let (ci, ci_style) = t.ci(pr.details.as_ref().map(|d| d.ci_state));
    let (rv, rv_style) = t.review(pr.details.as_ref().map(|d| d.review_decision));
    let mut spans = vec![
        Span::raw(" "),
        Span::styled(ci, ci_style),
        Span::raw(" "),
        Span::styled(rv, rv_style),
        Span::raw(" "),
    ];
    let mut text = String::new();
    if c.repo > 0 {
        let name = pr.pr_ref.full_name.as_str();
        let short = if c.repo >= 28 {
            name
        } else {
            name.rsplit('/').next().unwrap_or(name)
        };
        text.push_str(&fit(short, c.repo, ell));
        text.push(' ');
    }
    text.push_str(&right(&format!("#{}", pr.id.number), c.number, ell));
    text.push(' ');
    // What the host says about the PR's state, even in an `is:open` section:
    // the search index can lag behind during GitHub incidents.
    let title = match (pr.state, pr.is_draft) {
        (PrState::Merged, _) => format!("[merged] {}", pr.title),
        (PrState::Closed, _) => format!("[closed] {}", pr.title),
        (PrState::Open, true) => format!("[draft] {}", pr.title),
        (PrState::Open, false) => pr.title.clone(),
    };
    text.push_str(&fit(&title, c.title, ell));
    text.push(' ');
    if c.labels > 0 {
        let labels: Vec<&str> = pr.labels.iter().map(|l| l.name.as_str()).collect();
        text.push_str(&fit(&labels.join(","), c.labels, ell));
        text.push(' ');
    }
    if c.author > 0 {
        let author = match (&pr.author_login, pr.author_is_bot) {
            (None, _) => "(deleted)".to_owned(),
            (Some(a), true) => format!("({a})"),
            (Some(a), false) => a.clone(),
        };
        text.push_str(&fit(&author, c.author, ell));
        text.push(' ');
    }
    if c.comments > 0 {
        text.push_str(&right(&pr.comments_count.to_string(), c.comments, ell));
        text.push(' ');
    }
    if c.created > 0 {
        text.push_str(&right(&age(ctx.now_ms, pr.created_at_ms), c.created, ell));
        text.push(' ');
    }
    text.push_str(&right(&age(ctx.now_ms, pr.updated_at_ms), c.updated, ell));
    spans.push(Span::raw(text));
    Line::from(spans).style(Style::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fit_every_width_without_panic() {
        for w in 0..=260u16 {
            let c = columns(w);
            let used = 5
                + [
                    c.repo, c.number, c.author, c.labels, c.comments, c.created, c.updated,
                ]
                .iter()
                .filter(|x| **x > 0)
                .map(|x| x + 1)
                .sum::<usize>()
                + c.title
                + 1;
            if w >= 40 {
                assert!(used <= usize::from(w), "width {w}: {c:?}");
            }
        }
        let c80 = columns(80);
        assert_eq!(
            (c80.repo, c80.author, c80.title, c80.labels),
            (14, 10, 36, 0)
        );
        assert!(columns(200).labels > 0);
    }
}
