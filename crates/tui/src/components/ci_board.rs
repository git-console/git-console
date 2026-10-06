//! `:ci` alone (NEX-31, founder's choice): the PRs of the section on
//! screen whose CI fails or runs, failing first, each with the checks
//! that fail or run as its last detail read them. Only the cache: the
//! header says how old it is. Enter or `C` opens a PR's checks.

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::KeyCode;
use ngt_core::checks::Outcome;
use ngt_core::ci::{BoardRow, CiBoard};
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ngt_proto::CiState;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::checks;
use super::status::{Fresh, count as plural};
use super::text::{clean, fit, wrap_line};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, HELP_ONLY, Key};

pub const NAME: &str = "CI board";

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
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter), Key::char('C')],
        hint: "enter",
        label: "checks",
        priority: 1,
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
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "read again",
        priority: 2,
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 3,
    },
    crate::keys::COPY,
];

const MOVE: usize = 0;
const OPEN: usize = 1;
const ENDS: usize = 2;
const READ: usize = 3;
const BROWSE: usize = 4;

/// Checks shown under one PR; the rest are counted.
const CHECKS_SHOWN: usize = 5;

pub struct CiBoardView {
    board: Option<Arc<CiBoard>>,
    error: Option<String>,
    /// The section syncs now (NEX-157).
    syncing: bool,
    /// The first PR drawn, and the chosen PR (indices into the rows).
    top: Cell<usize>,
    sel: usize,
}

impl Default for CiBoardView {
    fn default() -> Self {
        Self::new()
    }
}

impl CiBoardView {
    pub fn new() -> Self {
        Self {
            board: None,
            error: None,
            syncing: false,
            top: Cell::new(0),
            sel: 0,
        }
    }

    fn chosen(&self) -> Option<&BoardRow> {
        self.board.as_ref()?.rows.get(self.sel)
    }

    fn len(&self) -> usize {
        self.board.as_ref().map_or(0, |b| b.rows.len())
    }

    /// The lines under a PR: what fails or runs, workflows that wait for
    /// approval, or why that is not known.
    fn notes(row: &BoardRow, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut out: Vec<Line<'static>> = Vec::new();
        if let Some(d) = &row.detail {
            let (sorted, _) = checks::newest_sorted(d);
            let bad: Vec<_> = sorted
                .iter()
                .filter(|(o, _)| matches!(o, Outcome::Failed | Outcome::Running))
                .collect();
            out.extend(bad.iter().take(CHECKS_SHOWN).map(|(o, c)| {
                let (mark, style) = checks::mark(*o, t);
                let workflow = c
                    .workflow
                    .as_deref()
                    .map_or(String::new(), |w| format!(" · {}", clean(w)));
                Line::from(vec![
                    Span::raw("      "),
                    Span::styled(mark, style),
                    Span::raw(format!(" {}{workflow} ", clean(&c.name))),
                    Span::styled(Self::status(*o, c, ctx.now_ms), t.dim),
                ])
            }));
            if bad.len() > CHECKS_SHOWN {
                out.push(Line::styled(
                    format!("      and {} more", bad.len() - CHECKS_SHOWN),
                    t.dim,
                ));
            }
        }
        // The row knows this without a detail read (NEX-89).
        if let Some(mut line) = checks::waiting_note(row.pr.details.as_ref(), t) {
            line.spans.insert(0, Span::raw("   "));
            out.push(line);
        }
        let head = row.pr.details.as_ref().and_then(|x| x.head_sha.as_deref());
        match &row.detail {
            Some(d)
                if d.head_sha.as_deref().is_some_and(|snap| Some(snap) != head)
                    && head.is_some() =>
            {
                out.push(Line::styled(
                    "      these checks are for an older commit; enter reads them again",
                    t.warn,
                ));
            }
            _ if !out.is_empty() => {}
            None => out.push(Line::styled(
                "      its checks were not read yet; enter reads them",
                t.dim,
            )),
            Some(d) => out.push(Line::styled(
                format!(
                    "      the last detail read ({}) shows none failing: enter reads them again",
                    ago(ctx.now_ms, d.checks_at_ms)
                ),
                t.dim,
            )),
        }
        out
    }

    /// `failed 2m ago`, `running, started 2m ago`.
    fn status(o: Outcome, c: &ngt_core::cache::CheckRecord, now: i64) -> String {
        let (word, when) = (checks::word(o, c), checks::when(o, c, now));
        match (o, when.is_empty()) {
            (_, true) => word,
            (Outcome::Running, false) => format!("{word}, {when}"),
            _ => format!("{word} {when}"),
        }
    }

    /// A new board keeps the cursor on the same PR if it is still there.
    fn keep(&mut self, before: Option<ngt_proto::PrId>) {
        self.sel = before
            .and_then(|id| {
                self.board
                    .as_ref()
                    .and_then(|b| b.rows.iter().position(|r| r.pr.id == id))
            })
            .unwrap_or(0);
    }

    fn header(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(b) = &self.board else {
            return vec![match &self.error {
                Some(e) => Line::styled(format!(" {} {}", t.icons.bad, clean(e)), t.alert),
                None => Line::styled(format!(" Reading{}", t.icons.ellipsis), t.dim),
            }];
        };
        let count = |f: fn(&CiState) -> bool| b.rows.iter().filter(|r| f(&r.ci)).count();
        let failing = count(|s| matches!(s, CiState::Failure | CiState::Error));
        let waiting = count(|s| *s == CiState::Expected);
        let running = b.rows.len() - failing - waiting;
        let mut counts = format!(
            "{}: {failing} failing, {running} running",
            plural(b.total as u64, "PR", "PRs")
        );
        if waiting > 0 {
            counts.push_str(&format!(", {waiting} waiting"));
        }
        if b.unknown > 0 {
            counts.push_str(&format!(", {} unknown", b.unknown));
        }
        let spans = vec![
            Span::styled(format!(" {} · ", clean(&b.section)), t.title),
            Span::raw(counts),
        ];
        let mut out = vec![Line::from(spans)];
        // The header says it failed; here is why.
        if let Some(e) = &self.error {
            out.push(Line::styled(
                format!(" {} {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        out
    }

    fn pr_line(row: &BoardRow, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let (mark, style, word) = match row.ci {
            CiState::Failure | CiState::Error => (t.icons.bad, t.alert, "failing"),
            CiState::Expected => (t.icons.expected, t.warn, "waiting"),
            _ => (t.icons.pending, t.warn, "running"),
        };
        let pr_ref = row.pr.pr_ref.to_string();
        let age = ago(ctx.now_ms, row.pr.updated_at_ms);
        let title_w = cols.saturating_sub(4 + pr_ref.len() + 2 + 9 + 2 + age.len() + 1);
        Line::from(vec![
            Span::raw(" "),
            Span::styled(mark, style),
            Span::raw(" "),
            Span::styled(pr_ref, t.title),
            Span::raw("  "),
            Span::raw(fit(&row.pr.title, title_w, t.icons.ellipsis)),
            Span::raw("  "),
            Span::styled(fit(word, 9, t.icons.ellipsis), style),
            Span::styled(format!("  {age}"), t.dim),
        ])
    }
}

impl Component for CiBoardView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn crumb(&self) -> Option<String> {
        Some("ci".into())
    }

    fn view_key(&self) -> Option<String> {
        Some("ci".into())
    }

    fn chosen_pr(&self) -> Option<&ngt_core::cache::PrSummary> {
        self.chosen().map(|r| &r.pr)
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::CiBoard)
    }

    fn on_section_changed(&self) -> Option<Command> {
        Some(Command::CiBoard)
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        index == READ || self.chosen().is_some()
    }

    /// The section's sync, as the list shows it (NEX-157). A failed read
    /// of the board says why.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let sync = self.board.as_ref().and_then(|b| b.sync.as_ref());
        // Short: the board says why a read failed, the list why a sync did.
        let failed = if self.error.is_some() {
            Some("read failed")
        } else {
            sync.and_then(|s| s.last_error.as_ref())
                .map(|_| "sync failed")
        };
        Fresh {
            at_ms: sync.and_then(|s| s.last_synced_at_ms),
            reading: self.syncing,
            failed,
            stale_after_ms: super::pr_list::STALE_AFTER_MS,
            ended_ms: sync.and_then(|s| s.last_synced_end_ms),
            no_age: None,
        }
        .line(ctx)
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        match (index, key.code) {
            (MOVE, KeyCode::Char('k') | KeyCode::Up) => self.sel = self.sel.saturating_sub(1),
            (MOVE, _) => self.sel = (self.sel + 1).min(self.len().saturating_sub(1)),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.sel = 0,
            (ENDS, _) => self.sel = self.len().saturating_sub(1),
            (OPEN, _) => {
                return self
                    .chosen()
                    .map_or(Action::Consumed, |r| Action::Ci(Box::new(r.pr.clone())));
            }
            (READ, _) => return Action::Send(Command::CiBoard),
            (BROWSE, _) => {
                return self.chosen().map_or(Action::Consumed, |r| {
                    Action::Send(Command::Browse(Page::Checks {
                        repo: r.pr.pr_ref.full_name.clone(),
                        number: r.pr.pr_ref.number,
                        check_run: None,
                    }))
                });
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::CiBoard(board) => {
                let before = self.chosen().map(|r| r.pr.id.clone());
                self.board = Some(Arc::clone(board));
                self.error = None;
                self.keep(before);
            }
            Update::CiBoardFailed(e) => self.error = Some(e.clone()),
            Update::Syncing(on) => self.syncing = *on,
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width.max(1));
        let head: Vec<Line<'static>> = self
            .header(ctx)
            .iter()
            .flat_map(|l| wrap_line(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        let height = usize::from(body.height);
        let Some(b) = &self.board else {
            return;
        };
        let t = ctx.theme;
        if b.rows.is_empty() {
            frame.render_widget(
                Line::styled("   No PR in this section has failing or running CI.", t.dim),
                body,
            );
            return;
        }
        // Each PR with its lines, from the first PR drawn; the chosen PR
        // and its lines stay on screen. Only rows on screen are built.
        // The lines, whether the chosen PR fits, and its line (NEX-85).
        let lines_from = |top: usize| -> (Vec<Line<'static>>, bool, Option<usize>) {
            let mut lines: Vec<Line<'static>> = Vec::new();
            let mut shown = false;
            let mut chosen = None;
            for (i, r) in b.rows.iter().enumerate().skip(top) {
                if lines.len() >= height {
                    break;
                }
                let line = Self::pr_line(r, cols, ctx);
                if i == self.sel {
                    chosen = Some(lines.len());
                    lines.push(line.style(t.selected));
                } else {
                    lines.push(line);
                }
                lines.extend(Self::notes(r, ctx));
                shown |= i == self.sel && lines.len() <= height;
            }
            lines.truncate(height);
            (lines, shown, chosen)
        };
        let mut top = self.top.get().min(self.sel);
        let (mut lines, shown, mut chosen) = lines_from(top);
        if !shown {
            // Scroll by as little as it takes: the chosen PR and its lines
            // end at the bottom, or start at the top if they do not fit.
            top = self.sel;
            let mut used = 1 + Self::notes(&b.rows[top], ctx).len();
            while top > 0 {
                let above = 1 + Self::notes(&b.rows[top - 1], ctx).len();
                if used + above > height {
                    break;
                }
                used += above;
                top -= 1;
            }
            (lines, _, chosen) = lines_from(top);
        }
        self.top.set(top);
        frame.render_widget(Paragraph::new(lines), body);
        if let Some(at) = chosen {
            ctx.select_row(body, at);
        }
    }
}
