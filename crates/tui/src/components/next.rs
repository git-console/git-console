//! `:next` (NEX-64): the PRs that wait on me, each with its reasons, in
//! the founder's order: others first, then mine. From the cache; the
//! session syncs the three built-in searches when they are stale, and on
//! `r`. `z` snoozes the chosen PR until its head, CI or review changes.
//! Two tabs, with the PR list's tab keys (NEX-158): what waits on me, and
//! the snoozed PRs, where `z` wakes one. `Z` switches too.

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::merge::Blocker;
use ngt_core::next::{NextRow, Reason, Shown};
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::status::Fresh;
use super::text::{clean, fit, width, wrap_line};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, HELP_ONLY, Key};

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
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "open",
        priority: 1,
    },
    Entry {
        keys: &[Key::char('z')],
        hint: "z",
        label: "snooze/wake",
        priority: 2,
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
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 2,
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
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 3,
    },
    // The key before the tabs (NEX-64): it stays.
    Entry {
        keys: &[Key::char('Z')],
        hint: "Z",
        label: "other tab",
        priority: HELP_ONLY,
    },
    crate::keys::COPY,
];

const MOVE: usize = 0;
const OPEN: usize = 1;
const SNOOZE: usize = 2;
const TABS: usize = 3;
const SYNC: usize = 4;
const ENDS: usize = 5;
const BROWSE: usize = 6;
const SWITCH: usize = 7;

/// Older than two missed alert rounds, `:next`'s data is stale.
const STALE_AFTER_MS: i64 = 2 * ngt_core::alert::EVERY.as_millis() as i64;

/// Cells for the reasons column.
const REASONS_W: usize = 24;

pub struct NextView {
    shown: Option<Arc<Shown>>,
    syncing: bool,
    problem: Option<String>,
    /// The snoozed tab is on screen, not the queue.
    snoozed: bool,
    sel: usize,
    top: Cell<usize>,
}

impl Default for NextView {
    fn default() -> Self {
        Self::new()
    }
}

impl NextView {
    pub fn new() -> Self {
        Self {
            shown: None,
            syncing: false,
            problem: None,
            snoozed: false,
            sel: 0,
            top: Cell::new(0),
        }
    }

    fn rows(&self) -> &[NextRow] {
        match &self.shown {
            Some(s) if self.snoozed => &s.snoozed,
            Some(s) => &s.queue.rows,
            None => &[],
        }
    }

    fn chosen(&self) -> Option<&NextRow> {
        self.rows().get(self.sel)
    }

    /// The reasons in words: `review requested`, `blocked: conflicts`.
    fn reasons(row: &NextRow) -> String {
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
        row.reasons
            .iter()
            .map(|r| match r {
                Reason::ReviewRequested => "review requested".to_owned(),
                Reason::ReReview => "re-review".to_owned(),
                Reason::ChangesRequestedOnMine => "changes requested".to_owned(),
                Reason::CiFailedOnMine => "CI failed".to_owned(),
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

    fn row_line(row: &NextRow, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let style = match row.group() {
            1 | 2 => t.title,
            3 => t.alert,
            4 => t.warn,
            _ => t.good,
        };
        let pr_ref = row.pr.pr_ref.to_string();
        // A merge reason on old facts says how old they are, instead of
        // when the PR changed (founder, 2026-10-01; NEX-126).
        let (age, age_style) = match row.old_facts(ctx.now_ms) {
            Some(at) => (format!("facts {}", ago(ctx.now_ms, at)), t.warn),
            None => (ago(ctx.now_ms, row.pr.updated_at_ms), t.dim),
        };
        let reasons = fit(&Self::reasons(row), REASONS_W, ctx.theme.icons.ellipsis);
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
        // The tags share the title's room: the age always shows.
        let fixed = 1 + REASONS_W + 2 + width(&pr_ref) + 2 + 2 + width(&age) + 1;
        let room = cols.saturating_sub(fixed);
        // `fit` pads to its width: cut the tags only when they do not fit.
        let tag = if width(&tag) > room {
            fit(&tag, room, t.icons.ellipsis)
        } else {
            tag
        };
        let title = fit(
            &row.pr.title,
            room.saturating_sub(width(&tag)),
            t.icons.ellipsis,
        );
        let dim = |s: ratatui::style::Style| {
            if row.not_seen_since_ms.is_some() {
                t.dim
            } else {
                s
            }
        };
        // Old facts keep their warning on a dim row.
        let age_style = if row.old_facts(ctx.now_ms).is_some() {
            age_style
        } else {
            dim(age_style)
        };
        Line::from(vec![
            Span::raw(" "),
            Span::styled(format!("{reasons:<REASONS_W$}"), dim(style)),
            Span::raw("  "),
            Span::styled(pr_ref, dim(t.title)),
            Span::raw("  "),
            Span::styled(tag, dim(t.title)),
            Span::styled(title, dim(ratatui::style::Style::default())),
            Span::styled(format!("  {age}"), age_style),
        ])
    }

    fn header(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(s) = &self.shown else {
            // Nothing read yet: no count, which would claim 0 PRs.
            let mut out = vec![Line::styled(format!(" Reading{}", t.icons.ellipsis), t.dim)];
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
        let tab = |gap: &str, n: usize, name: &str, count: usize, on: bool| {
            if on {
                Span::styled(format!("{gap}[{n} {name} ({count})]"), t.title)
            } else {
                Span::styled(format!("{gap}{n} {name} ({count})"), t.dim)
            }
        };
        let mut spans = vec![
            tab(" ", 1, "Waiting on me", q.rows.len(), !self.snoozed),
            tab("  ", 2, "Snoozed", s.snoozed.len(), self.snoozed),
        ];
        if self.snoozed {
            spans.push(Span::raw(" · each comes back when it changes"));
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

    /// Keep the cursor on the same PR when the rows change.
    fn keep(&mut self, before: Option<ngt_proto::PrId>) {
        self.sel = before
            .and_then(|id| self.rows().iter().position(|r| r.pr.id == id))
            .unwrap_or(0)
            .min(self.rows().len().saturating_sub(1));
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

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        matches!(index, SYNC | TABS | SWITCH) || self.chosen().is_some()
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
            failed: self.problem.as_ref().map(|_| "sync failed"),
            stale_after_ms: STALE_AFTER_MS,
            ended_ms: None,
            no_age: None,
        }
        .line(ctx)
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        let len = self.rows().len();
        match (index, key.code) {
            (MOVE, KeyCode::Char('k') | KeyCode::Up) => self.sel = self.sel.saturating_sub(1),
            (MOVE, _) => self.sel = (self.sel + 1).min(len.saturating_sub(1)),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.sel = 0,
            (ENDS, _) => self.sel = len.saturating_sub(1),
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
                    self.snoozed = snoozed;
                    self.sel = 0;
                    self.top.set(0);
                }
            }
            (SYNC, _) => return Action::Send(Command::Next { sync: true }),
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
        if let Update::Next {
            shown,
            syncing,
            problem,
        } = event
        {
            let before = self.chosen().map(|r| r.pr.id.clone());
            self.shown = Some(Arc::clone(shown));
            self.syncing = *syncing;
            self.problem = problem.clone();
            self.keep(before);
        }
        if let Update::NextFailed { problem } = event {
            self.syncing = false;
            self.problem = Some(problem.clone());
        }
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
        if self.shown.is_none() {
            return;
        }
        let rows = self.rows();
        if rows.is_empty() {
            let text = if self.snoozed {
                "   No PR is snoozed."
            } else {
                "   Nothing waits on you."
            };
            frame.render_widget(Line::styled(text, t.dim), body);
            return;
        }
        let height = usize::from(body.height).max(1);
        let mut top = self.top.get();
        if self.sel < top {
            top = self.sel;
        } else if self.sel >= top + height {
            top = self.sel + 1 - height;
        }
        self.top.set(top);
        let lines: Vec<Line> = rows
            .iter()
            .enumerate()
            .skip(top)
            .take(height)
            .map(|(i, r)| {
                let line = Self::row_line(r, cols, ctx);
                if i == self.sel {
                    ctx.select_row(body, i - top);
                    line.style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        // Each row's ref links to its PR (NEX-84).
        for (r, y) in rows
            .iter()
            .skip(top)
            .take(height)
            .zip(body.y..body.bottom())
        {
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
