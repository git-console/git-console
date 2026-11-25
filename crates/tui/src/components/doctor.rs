//! `:doctor` (NEX-153): the shell's `ngt doctor` report in the TUI. The
//! session runs it on the blocking pool and sends the report and its
//! text; this view shows the text, each check's status word in colour,
//! with how old it is. `r` runs it again, `y` copies the text. The text
//! holds the login and local paths, never a token: the view says so.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use crossterm::event::KeyCode;
use ngt_core::doctor::{Shown, Status};
use ngt_core::grammar::{self, DoctorArgs};
use ngt_core::session::{Command, Update};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::status::{NOT_KNOWN, count};
use super::text::{clean, width, wrap_line};
use super::{Component, Ctx, Fact};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, Group, HELP_ONLY, Key};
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
        group: Group::Navigate,
        short: "scroll",
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "run again",
        priority: 1,
        group: Group::View,
        short: "run",
    },
    Entry {
        keys: &[Key::char('y')],
        hint: "y",
        label: "copy the report",
        priority: 2,
        group: Group::Act,
        short: "copy",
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
        label: "start/end",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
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
    top: usize,
    /// Rows the last frame had room for, and the report's rows then.
    page: Cell<usize>,
    total: Cell<usize>,
    /// The text wrapped for a width: wrapped once, not per frame.
    rows: RefCell<Option<(usize, u32, Rows)>>,
    /// The report with the theme's facts, as the last frame drew it:
    /// what `y` copies.
    text: RefCell<String>,
}

impl DoctorView {
    /// Pushed, it asks the session to run doctor (`reopen`).
    pub fn new(args: DoctorArgs) -> Self {
        Self {
            args,
            shown: None,
            running: true,
            error: None,
            top: 0,
            page: Cell::new(20),
            total: Cell::new(0),
            rows: RefCell::new(None),
            text: RefCell::new(String::new()),
        }
    }

    fn run_again(&mut self) -> Action {
        self.running = true;
        self.error = None;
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
        let mut out = vec![
            Line::styled(format!(" :doctor{flags} "), t.title),
            Line::styled(
                " y copies the report. It holds your login and local paths, never a token.",
                t.muted,
            ),
            Line::styled(
                " Cost: --online, one GraphQL call per token; --verify, a few points.",
                t.muted,
            ),
        ];
        if let Some(e) = &self.error {
            out.push(Line::styled(
                format!(" {} doctor did not run: {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        out
    }

    /// The report's text wrapped for `room` cells; cached per width.
    fn rows(&self, room: usize, t: &Theme) -> Rows {
        if let Some((w, stamp, rows)) = &*self.rows.borrow()
            && *w == room
            && *stamp == t.stamp()
        {
            return Rc::clone(rows);
        }
        let text = self
            .shown
            .as_ref()
            .map(|s| with_theme(&s.text, t))
            .unwrap_or_default();
        let rows: Rows = Rc::new(
            text.lines()
                .flat_map(|l| styled_rows(&clean(l), room, t))
                .collect(),
        );
        *self.text.borrow_mut() = text;
        *self.rows.borrow_mut() = Some((room, t.stamp(), Rc::clone(&rows)));
        rows
    }
}

/// The report with a section on the theme before its checks (founder,
/// 2026-11-05): only the TUI knows what the terminal said and whether
/// the theme draws.
fn with_theme(report: &str, t: &Theme) -> String {
    use crate::theme::Heard;
    let name = t.look_name();
    let terminal = match t.heard() {
        Heard::Answered(kind) => format!("answered {}", kind.name()),
        Heard::NoAnswer => "no answer".to_owned(),
        Heard::NotAsked => "not asked".to_owned(),
    };
    // NO_COLOR first: then not even the terminal's own colours draw
    // (review of #422).
    let draws = if !t.has_colour() {
        "no: NO_COLOR is set".to_owned()
    } else if name == ngt_core::config::ThemeName::Terminal {
        "the terminal's own colours".to_owned()
    } else if !t.can_paint() {
        "no: needs 24-bit colour (COLORTERM=truecolor)".to_owned()
    } else if let (true, Some(kind)) = (t.painted(), t.background()) {
        format!("yes, the {} variant", kind.name())
    } else if t.painted() {
        "yes, the dark variant until the background is known".to_owned()
    } else {
        "not yet: a transparent theme waits for the background".to_owned()
    };
    let transparent = if t.transparent() { "yes" } else { "no" };
    let mut section = String::from("\nTheme\n");
    for (label, value) in [
        ("theme", name.name().to_owned()),
        ("mode", t.mode().name().to_owned()),
        ("terminal", terminal),
        ("draws", draws),
        ("transparent", transparent.to_owned()),
    ] {
        section.push_str(&format!("  {label:<12}{value}\n"));
    }
    match report.find("\nChecks\n") {
        Some(at) => format!("{}{section}{}", &report[..at], &report[at..]),
        None => format!("{report}{section}"),
    }
}

/// One line of the report as rows: the version line in the title style,
/// a section head in faint capitals as in the other views (NEX-259; the
/// copied report keeps its text), a check's status word in its colour, a
/// hint dim. Rows after the first start under the text they continue.
fn styled_rows(line: &str, room: usize, t: &Theme) -> Vec<Line<'static>> {
    let head = !line.starts_with(' ') && !line.starts_with("ngt ");
    let text = if head {
        line.to_uppercase()
    } else {
        line.to_owned()
    };
    let rows = grammar::wrap_help_line(&text, room.saturating_sub(1).max(1), width);
    let (lead, style): (Option<(usize, Style)>, Style) = if head {
        (None, t.faint)
    } else if !line.starts_with(' ') {
        (None, t.body)
    } else if line.starts_with("        hint: ") {
        (None, t.muted)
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

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("doctor"))
    }

    /// `:doctor` opens through `Action::Top`, so its crumb starts with it
    /// (NEX-282); it has no view key, as each `:doctor` is a new run.
    fn top_level(&self) -> bool {
        true
    }

    /// NEX-291: the overall result, the checks run and the flags.
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let flags = self.flags();
        let flags = if flags.is_empty() {
            "none".to_owned()
        } else {
            flags
        };
        let Some(s) = &self.shown else {
            return vec![
                Fact::new("result", NOT_KNOWN.to_owned()),
                Fact::new("checks", NOT_KNOWN.to_owned()),
                Fact::new("flags", flags),
            ];
        };
        let checks = &s.report.checks;
        let n = |want: Status| checks.iter().filter(|c| c.status == want).count() as u64;
        let result = match (n(Status::Fail), n(Status::Warn)) {
            (0, 0) => "all ok".to_owned(),
            (0, w) => count(w, "warning", "warnings"),
            (f, 0) => format!("{f} failed"),
            (f, w) => format!("{f} failed, {}", count(w, "warning", "warnings")),
        };
        vec![
            Fact::new("result", result),
            Fact::new("checks", checks.len().to_string()),
            Fact::new("flags", flags),
        ]
    }

    /// Only until the first answer: going forward to a report shows it
    /// with its age and asks the host for nothing.
    /// While a run is due, also when the session did not take it
    /// (NEX-145).
    fn reopen(&self) -> Option<Command> {
        (self.shown.is_none() || self.running).then(|| Command::Doctor(self.args.clone()))
    }

    /// A run's answer reaches the view while hidden, and `reopen` runs
    /// the checks again: Back reads nothing.
    fn on_back(&self) -> Option<Command> {
        None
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

    fn local(&self) -> bool {
        true
    }

    /// When the checks ran, or that they run now (NEX-157).
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        match (&self.shown, &self.error) {
            _ if self.running => Line::styled(format!(" running{}", t.icons.ellipsis), t.muted),
            (_, Some(_)) => Line::styled(format!(" {} did not run", t.icons.bad), t.alert),
            (Some(s), None) => Line::styled(
                format!(" checks ran {}", ago(ctx.now_ms, s.report.checked_at_ms)),
                t.muted,
            ),
            (None, None) => Line::styled(" not run", t.muted),
        }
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
                if self.shown.is_none() {
                    return Action::None;
                }
                return Action::Send(Command::CopyText(self.text.borrow().clone()));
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
                // Until a frame adds the theme's facts.
                *self.text.borrow_mut() = shown.text.clone();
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
