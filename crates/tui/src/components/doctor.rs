//! `:doctor` (NEX-153): the shell's `ngt doctor` report in the TUI. The
//! session runs it on the blocking pool and sends the report and its
//! text; this view shows the text, each check's status word in colour,
//! with how old it is. `r` runs it again, `y` copies the text. The text
//! holds the login and local paths, never a token: the view says so.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use crossterm::event::KeyCode;
use ngt_core::doctor::Shown;
use ngt_core::grammar::{self, DoctorArgs};
use ngt_core::session::{Command, Update};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::text::{clean, width, wrap_line};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, HELP_ONLY, Key};
use crate::theme::Theme;

pub const NAME: &str = "Doctor";

const KEYS: &[Entry] = &[
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "scroll",
        priority: 1,
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "run again",
        priority: 1,
    },
    Entry {
        keys: &[Key::char('y')],
        hint: "y",
        label: "copy the report",
        priority: 2,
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
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "start/end",
        priority: HELP_ONLY,
    },
];

const SCROLL: usize = 0;
const RUN: usize = 1;
const COPY: usize = 2;
const PAGE: usize = 3;
const ENDS: usize = 4;

/// The report's rows wrapped for one width.
type Rows = Rc<Vec<Line<'static>>>;

pub struct DoctorView {
    args: DoctorArgs,
    shown: Option<Arc<Shown>>,
    /// A run was asked for and has not answered yet.
    running: bool,
    error: Option<String>,
    /// What the last `y` did, from the app.
    notice: Option<(String, bool)>,
    top: usize,
    /// Rows the last frame had room for, and the report's rows then.
    page: Cell<usize>,
    total: Cell<usize>,
    /// The text wrapped for a width: wrapped once, not per frame.
    rows: RefCell<Option<(usize, Rows)>>,
}

impl DoctorView {
    /// Pushed, it asks the session to run doctor (`reopen`).
    pub fn new(args: DoctorArgs) -> Self {
        Self {
            args,
            shown: None,
            running: true,
            error: None,
            notice: None,
            top: 0,
            page: Cell::new(20),
            total: Cell::new(0),
            rows: RefCell::new(None),
        }
    }

    fn run_again(&mut self) -> Action {
        self.running = true;
        self.error = None;
        self.notice = None;
        Action::Send(Command::Doctor(self.args.clone()))
    }

    fn last_top(&self) -> usize {
        self.total.get().saturating_sub(self.page.get().max(1))
    }

    /// The flags as typed: `--online --verify`.
    fn flags(&self) -> String {
        let a = &self.args;
        [
            (a.online, "--online"),
            (a.verify, "--verify"),
            (a.full, "--full"),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, f)| *f)
        .collect::<Vec<_>>()
        .join(" ")
    }

    fn header(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let flags = self.flags();
        let flags = if flags.is_empty() {
            String::new()
        } else {
            format!(" {flags}")
        };
        let state = match (&self.shown, self.running) {
            (_, true) => format!("running the checks{}", t.icons.ellipsis),
            (Some(s), false) => format!("checks ran {}", ago(ctx.now_ms, s.report.checked_at_ms)),
            (None, false) => "not run".into(),
        };
        let mut out = vec![
            Line::from(vec![
                Span::styled(format!(" :doctor{flags} "), t.title),
                Span::styled(format!("{} {state}", t.icons.crumb), t.dim),
            ]),
            Line::styled(
                " y copies the report. It holds your login and local paths, never a token.",
                t.dim,
            ),
            Line::styled(
                " Cost: --online, one GraphQL call per token; --verify, about 3 points.",
                t.dim,
            ),
        ];
        if let Some(e) = &self.error {
            out.push(Line::styled(
                format!(" {} doctor did not run: {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        if let Some((text, bad)) = &self.notice {
            out.push(Line::styled(
                format!(" {}", clean(text)),
                if *bad { t.alert } else { t.dim },
            ));
        }
        out
    }

    /// The report's text wrapped for `room` cells; cached per width.
    fn rows(&self, room: usize, t: &Theme) -> Rows {
        if let Some((w, rows)) = &*self.rows.borrow()
            && *w == room
        {
            return Rc::clone(rows);
        }
        let rows: Rows = Rc::new(
            self.shown
                .as_ref()
                .map(|s| {
                    s.text
                        .lines()
                        .flat_map(|l| styled_rows(&clean(l), room, t))
                        .collect()
                })
                .unwrap_or_default(),
        );
        *self.rows.borrow_mut() = Some((room, Rc::clone(&rows)));
        rows
    }
}

/// One line of the report as rows: a heading in the title style, a
/// check's status word in its colour, a hint dim. Rows after the first
/// start under the text they continue.
fn styled_rows(line: &str, room: usize, t: &Theme) -> Vec<Line<'static>> {
    let rows = grammar::wrap_help_line(line, room.saturating_sub(1).max(1), width);
    let (lead, style): (Option<(usize, Style)>, Style) = if !line.starts_with(' ') {
        (None, t.title)
    } else if line.starts_with("        hint: ") {
        (None, t.dim)
    } else {
        let word = line.trim_start().split(' ').next().unwrap_or_default();
        let lead = match word {
            "ok" => Some((2 + word.len(), t.good)),
            "warn" => Some((2 + word.len(), t.warn)),
            "FAIL" => Some((2 + word.len(), t.alert)),
            _ => None,
        };
        (lead, Style::new())
    };
    rows.into_iter()
        .enumerate()
        .map(|(i, row)| match lead {
            Some((end, word)) if i == 0 && row.len() >= end => Line::from(vec![
                Span::raw(format!(" {}", &row[..2])),
                Span::styled(row[2..end].to_owned(), word),
                Span::raw(row[end..].to_owned()),
            ]),
            _ => Line::styled(format!(" {row}"), style),
        })
        .collect()
}

impl Component for DoctorView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn crumb(&self) -> Option<String> {
        Some("doctor".into())
    }

    /// Only until the first answer: going forward to a report shows it
    /// with its age and asks the host for nothing.
    fn reopen(&self) -> Option<Command> {
        self.shown
            .is_none()
            .then(|| Command::Doctor(self.args.clone()))
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        match index {
            RUN => !self.running,
            COPY => self.shown.is_some(),
            _ => self.shown.is_some(),
        }
    }

    fn say(&mut self, text: String, bad: bool) {
        self.notice = Some((text, bad));
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        let page = self.page.get().max(1);
        match (index, key.code) {
            (SCROLL, KeyCode::Char('k') | KeyCode::Up) => self.top = self.top.saturating_sub(1),
            (SCROLL, _) => self.top = (self.top + 1).min(self.last_top()),
            (PAGE, KeyCode::PageUp) => self.top = self.top.saturating_sub(page),
            (PAGE, _) => self.top = (self.top + page).min(self.last_top()),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.top = 0,
            (ENDS, _) => self.top = self.last_top(),
            (RUN, _) => return self.run_again(),
            (COPY, _) => {
                let Some(s) = &self.shown else {
                    return Action::None;
                };
                return Action::Send(Command::CopyText(s.text.clone()));
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Doctor(shown) if shown.args == self.args => {
                self.shown = Some(Arc::clone(shown));
                self.running = false;
                self.error = None;
                *self.rows.borrow_mut() = None;
            }
            Update::DoctorFailed(message) if self.running => {
                self.running = false;
                self.error = Some(message.clone());
            }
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
        let rows = self.rows(cols, ctx.theme);
        let height = usize::from(body.height).max(1);
        self.page.set(height);
        self.total.set(rows.len());
        let first = self.top.min(rows.len().saturating_sub(height));
        let shown: Vec<Line> = rows.iter().skip(first).take(height).cloned().collect();
        frame.render_widget(Paragraph::new(shown), body);
    }
}
