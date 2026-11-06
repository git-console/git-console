//! A finished job's log (NEX-31): `l` or Enter on a job in the CI view. A
//! failed job's log opens at the first error (founder's choice): the first
//! line a runner or a tool marked, which is the cause, not the closing
//! "exit code 1". Any other job's log opens at its end: its marked lines
//! can be quoted text (a PR body a workflow prints), not a failure.
//! `n`/`N` go between errors, `t` shows the lines' times, `G` goes to the
//! end. At most the log's last 4 MiB are read; the header says what was
//! left out. A job that still runs has no log yet, and it says so. From a
//! landing's runs (NEX-290) it names the commit and the run, not a PR.

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::KeyCode;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use ngt_core::cache::CheckRecord;
use ngt_core::ci_log::{Kind, LogRows};
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::status::NOT_KNOWN;
use super::text::{clean, fit, visible, wrap_line};
use super::{Component, Ctx, Fact};
use crate::action::Action;
use crate::event::AppEvent;
use crate::keys::{Entry, Group, HELP_ONLY, Key};

pub const NAME: &str = "Log";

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
        keys: &[Key::char('n'), Key::char('N')],
        hint: "n/N",
        label: "next/previous error",
        priority: 1,
        group: Group::Navigate,
        short: "errors",
    },
    Entry {
        keys: &[Key::char('t')],
        hint: "t",
        label: "times",
        priority: 2,
        group: Group::View,
        short: "times",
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
        priority: 2,
        group: Group::Navigate,
        short: "ends",
    },
    Entry {
        keys: &[Key::char('h'), Key::char('l'), Key::char('0')],
        hint: "h/l/0",
        label: "left/right/back",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "sideways",
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        // It reads the log from GitHub again: "sync", as every `r` that
        // asks the host (NEX-231, docs/specs/keys.md).
        label: "sync",
        priority: 3,
        group: Group::View,
        short: "sync",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 4,
        group: Group::Act,
        short: "browser",
    },
    crate::keys::COPY,
];

const SCROLL: usize = 0;
const ERRORS: usize = 1;
const TIMES: usize = 2;
const PAGE: usize = 3;
const ENDS: usize = 4;
const SIDEWAYS: usize = 5;
const READ: usize = 6;
const BROWSE: usize = 7;

/// Cells a sideways step moves.
const SIDE_STEP: usize = 8;
/// Lines shown above an error when the view jumps to it.
const ABOVE: usize = 3;

/// What the job belongs to: where `o` goes, and what the header names.
enum Source {
    Pr(u64),
    /// A landing's run; `more`: how many other jobs of it failed.
    Landing {
        oid: String,
        run_id: u64,
        more: usize,
    },
}

pub struct LogView {
    repo: String,
    source: Source,
    job_id: u64,
    check: CheckRecord,
    log: Option<Arc<LogRows>>,
    error: Option<String>,
    not_ready: bool,
    /// A read of the log runs (NEX-157): from the open, and after `r`.
    reading: bool,
    top: usize,
    /// The row the screen ends at, whatever the height: render places
    /// it. `usize::MAX` is the log's end.
    ends_at: Option<usize>,
    left: usize,
    /// The error the view last went to, as an index into `log.errors`.
    at_error: Option<usize>,
    times: bool,
    page: Cell<usize>,
    tz: TimeZone,
}

impl LogView {
    /// `check` is a GitHub Actions job: its key is `run:<job ID>`.
    pub fn new(repo: String, number: u64, job_id: u64, check: CheckRecord, tz: TimeZone) -> Self {
        Self::of(repo, Source::Pr(number), job_id, check, tz)
    }

    /// The failing job of a landing's run; `more` other jobs failed too.
    pub fn of_landing(
        repo: String,
        oid: String,
        run_id: u64,
        job_id: u64,
        check: CheckRecord,
        more: usize,
        tz: TimeZone,
    ) -> Self {
        let source = Source::Landing { oid, run_id, more };
        Self::of(repo, source, job_id, check, tz)
    }

    fn of(repo: String, source: Source, job_id: u64, check: CheckRecord, tz: TimeZone) -> Self {
        Self {
            repo,
            source,
            job_id,
            check,
            log: None,
            error: None,
            not_ready: false,
            reading: true,
            top: 0,
            ends_at: None,
            left: 0,
            at_error: None,
            times: false,
            page: Cell::new(20),
            tz,
        }
    }

    fn rows(&self) -> usize {
        self.log.as_ref().map_or(0, |l| l.rows.len())
    }

    fn last_top(&self) -> usize {
        self.rows().saturating_sub(self.page.get().max(1))
    }

    fn scroll_to(&mut self, top: usize) {
        self.top = top.min(self.last_top());
    }

    /// The first row drawn when the screen of `height` rows ends at `row`.
    fn top_ending_at(&self, row: usize, height: usize) -> usize {
        let rows = self.rows();
        (row.min(rows.saturating_sub(1)) + 1)
            .saturating_sub(height)
            .min(rows.saturating_sub(height))
    }

    /// Show error `i` (an index into the log's errors) near the top. The
    /// runner's "exit code" line goes at the bottom: its cause is the
    /// output above it, as GitHub's own log page shows it.
    fn go_to_error(&mut self, i: usize) {
        let Some(log) = self.log.clone() else {
            return;
        };
        let Some(row) = log.errors.get(i).copied() else {
            return;
        };
        self.at_error = Some(i);
        if log.only_exit_code(row) {
            self.ends_at = Some(row);
        } else {
            self.ends_at = None;
            self.scroll_to(row.saturating_sub(ABOVE));
        }
    }

    /// Where a new log opens: a failed job's first error, else the end.
    fn place(&mut self) {
        let failed = ngt_core::checks::outcome(&self.check) == ngt_core::checks::Outcome::Failed;
        match self
            .log
            .as_ref()
            .and_then(|l| l.first_error)
            .filter(|_| failed)
        {
            Some(row) => {
                if let Some(i) = self
                    .log
                    .as_ref()
                    .and_then(|l| l.errors.iter().position(|&e| e == row))
                {
                    self.go_to_error(i);
                }
            }
            None => {
                self.at_error = None;
                self.ends_at = Some(usize::MAX);
            }
        }
    }

    fn local_time(&self, time: &str) -> String {
        time.parse::<Timestamp>().map_or_else(
            |_| "--:--:--".into(),
            |t| t.to_zoned(self.tz.clone()).strftime("%H:%M:%S").to_string(),
        )
    }

    fn header(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let workflow = self
            .check
            .workflow
            .as_deref()
            .map_or(String::new(), |w| format!(" · {}", clean(w)));
        let whence = match &self.source {
            Source::Pr(number) => format!("{}#{number}{workflow}", self.repo),
            Source::Landing { oid, more: 0, .. } => {
                format!("{}@{:.7}{workflow}", self.repo, oid)
            }
            Source::Landing { oid, more, .. } => {
                let jobs = if *more == 1 { "job" } else { "jobs" };
                format!(
                    "{}@{:.7}{workflow} · {more} more {jobs} failed",
                    self.repo, oid
                )
            }
        };
        let mut out = vec![Line::from(vec![
            Span::styled(format!(" {} ", clean(&self.check.name)), t.title),
            Span::styled(whence, t.muted),
        ])];
        // Whether the log is read, and why not, is in the app's header
        // (NEX-157); what to do about a running job stays here.
        if self.not_ready {
            out.push(Line::styled(
                " The job still runs: GitHub writes its log when it ends. r reads again.",
                t.warn,
            ));
        } else if let Some(e) = &self.error {
            out.push(Line::styled(
                format!(" {} cannot read the log: {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        let Some(log) = &self.log else {
            return out;
        };
        let errors = match (log.errors.len(), self.at_error) {
            (0, _) => "no error marked".to_owned(),
            (n, Some(i)) => format!("error {} of {n}", i + 1),
            (n, None) => format!("{n} errors marked"),
        };
        let mut spans = vec![Span::raw(format!(" {} lines · {errors}", log.rows.len()))];
        if log.skipped > 0 {
            let mb = |b: u64| format!("{:.1} MB", b as f64 / 1_000_000.0);
            spans.push(Span::styled(
                format!(
                    " · the first {} of {} were not read",
                    mb(log.skipped),
                    mb(log.total)
                ),
                t.warn,
            ));
        }
        out.push(Line::from(spans));
        out
    }

    fn row_line(&self, i: usize, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let Some(row) = self.log.as_ref().and_then(|l| l.rows.get(i)) else {
            return Line::raw("");
        };
        let is_error = self
            .log
            .as_ref()
            .is_some_and(|l| l.errors.binary_search(&i).is_ok());
        let (mark, style) = match row.kind {
            _ if is_error => (t.icons.bad, t.alert),
            Kind::Warning => (t.icons.expected, t.warn),
            // A group's lines follow it: the open-group glyph, not the
            // crumb, which reads as the cursor (NEX-259).
            Kind::Group => (t.icons.unfolded, t.body),
            Kind::Command => (" ", t.muted),
            Kind::Plain | Kind::Error => (" ", ratatui::style::Style::new()),
        };
        let mut spans = Vec::new();
        let mut room = cols.saturating_sub(2);
        if self.times {
            let time = row
                .time
                .as_deref()
                .map_or_else(|| " ".repeat(8), |s| self.local_time(s));
            spans.push(Span::styled(format!("{time} "), t.muted));
            room = room.saturating_sub(9);
        }
        spans.push(Span::styled(format!("{mark} "), style));
        let shown = visible(&row.text, self.left, room);
        spans.push(Span::styled(fit(shown, room, t.icons.ellipsis), style));
        Line::from(spans)
    }
}

impl Component for LogView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("log").with(clean(&self.check.name)))
    }

    /// NEX-291: the job, and the log's lines and marked errors once it is
    /// read.
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let (lines, errors) = match &self.log {
            None => (NOT_KNOWN.to_owned(), NOT_KNOWN.to_owned()),
            Some(log) => (
                // A big log is read from its end.
                if log.skipped > 0 {
                    format!("{}, start cut", log.rows.len())
                } else {
                    log.rows.len().to_string()
                },
                match log.errors.len() {
                    0 => "none marked".to_owned(),
                    n => format!("{n} marked"),
                },
            ),
        };
        vec![
            Fact::new("job", clean(&self.check.name)),
            Fact::new("lines", lines),
            Fact::new("errors", errors),
        ]
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::JobLog {
            repo: self.repo.clone(),
            job_id: self.job_id,
        })
    }

    /// `reopen` fetches the log from the host: Back reads nothing.
    fn on_back(&self) -> Option<Command> {
        None
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        match index {
            ERRORS => self.log.as_ref().is_some_and(|l| !l.errors.is_empty()),
            SCROLL | PAGE | ENDS | SIDEWAYS | TIMES => self.log.is_some(),
            _ => true,
        }
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        let page = self.page.get().max(1);
        // Keys move from where the view is; the last frame knew the height.
        if let Some(row) = self.ends_at.take() {
            self.top = self.top_ending_at(row, page);
        }
        match (index, key.code) {
            (SCROLL, KeyCode::Char('k') | KeyCode::Up) => {
                self.scroll_to(self.top.saturating_sub(1))
            }
            (SCROLL, _) => self.scroll_to(self.top + 1),
            (PAGE, KeyCode::PageUp) => self.scroll_to(self.top.saturating_sub(page)),
            (PAGE, _) => self.scroll_to(self.top + page),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.top = 0,
            (ENDS, _) => self.ends_at = Some(usize::MAX),
            (ERRORS, code) => {
                let n = self.log.as_ref().map_or(0, |l| l.errors.len());
                if n > 0 {
                    let next = match (self.at_error, code) {
                        (Some(i), KeyCode::Char('N')) => (i + n - 1) % n,
                        (Some(i), _) => (i + 1) % n,
                        (None, KeyCode::Char('N')) => n - 1,
                        (None, _) => 0,
                    };
                    self.go_to_error(next);
                }
            }
            (TIMES, _) => self.times = !self.times,
            (SIDEWAYS, KeyCode::Char('h')) => self.left = self.left.saturating_sub(SIDE_STEP),
            (SIDEWAYS, KeyCode::Char('l')) => self.left += SIDE_STEP,
            (SIDEWAYS, _) => self.left = 0,
            (READ, _) => {
                self.error = None;
                self.not_ready = false;
                self.reading = true;
                return Action::Send(Command::JobLog {
                    repo: self.repo.clone(),
                    job_id: self.job_id,
                });
            }
            (BROWSE, _) => {
                let repo = self.repo.clone();
                return Action::Send(Command::Browse(match self.source {
                    Source::Pr(number) => Page::Checks {
                        repo,
                        number,
                        check_run: Some(self.job_id),
                    },
                    Source::Landing { run_id, .. } => Page::Run {
                        repo,
                        run_id,
                        job: Some(self.job_id),
                    },
                }));
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    /// Whether the log is read (NEX-157). A finished job's log does not
    /// change, so it has no age.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        // The view says why.
        if self.error.is_some() {
            return Line::styled(format!(" {} log not read", t.icons.bad), t.alert);
        }
        if self.reading {
            return Line::styled(format!(" reading the log{}", t.icons.ellipsis), t.muted);
        }
        if self.not_ready {
            return Line::styled(" no log yet", t.muted);
        }
        // A finished job's log does not change: it has no age.
        Line::styled(" job finished", t.muted)
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::JobLog { job_id, log } if *job_id == self.job_id => {
                self.reading = false;
                self.log = Some(Arc::clone(log));
                self.ends_at = None;
                self.error = None;
                self.not_ready = false;
                self.place();
            }
            Update::JobLogFailed {
                job_id,
                not_ready,
                message,
            } if *job_id == self.job_id => {
                self.reading = false;
                self.not_ready = *not_ready;
                self.error = (!*not_ready).then(|| message.clone());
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
        let height = usize::from(body.height);
        // A page that grew leaves no empty space below the last row.
        let last = self.rows().saturating_sub(height.max(1));
        let first = match self.ends_at {
            Some(row) => self.top_ending_at(row, height.max(1)),
            None => self.top.min(last),
        };
        self.page.set(height.max(1));
        let lines: Vec<Line> = (first..self.rows())
            .take(height)
            .map(|i| self.row_line(i, usize::from(body.width), ctx))
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}
