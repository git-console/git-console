//! `:activity` (NEX-49): what happened in my repos — pushes, force pushes
//! and merges — newest first, grouped by local day, with a rule where I
//! last looked. Branch events show only when asked for (founder,
//! 2026-09-26). The header says how far the feed can be trusted.

use crossterm::event::KeyCode;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use ngt_core::events::{Feed, FeedRow, Filter, Since};
use ngt_core::session::{Command, Update};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::text::{clean, fit};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, HELP_ONLY, Key};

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
        label: "newest/oldest",
        priority: HELP_ONLY,
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 2,
    },
];

const SCROLL: usize = 0;
const PAGE: usize = 1;
const ENDS: usize = 2;
const SYNC: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Day(Date),
    /// Where I last looked; events above it are new.
    Looked(i64),
    Event(usize),
}

pub struct ActivityView {
    filter: Filter,
    feed: Option<Feed>,
    error: Option<String>,
    rows: Vec<Row>,
    top: usize,
    page: std::cell::Cell<usize>,
    /// The user's time zone: days and clock times are local.
    tz: TimeZone,
}

fn local(ms: i64, tz: &TimeZone) -> Option<jiff::Zoned> {
    Timestamp::from_millisecond(ms)
        .ok()
        .map(|t| t.to_zoned(tz.clone()))
}

impl ActivityView {
    pub fn new(filter: Filter, tz: TimeZone) -> Self {
        Self {
            filter,
            feed: None,
            error: None,
            rows: Vec::new(),
            top: 0,
            page: std::cell::Cell::new(20),
            tz,
        }
    }

    /// Day headers and the "last looked" rule between the events.
    fn build(&mut self) {
        let tz = &self.tz;
        let Some(feed) = &self.feed else {
            return;
        };
        let mut rows = Vec::new();
        let mut day = None;
        let mut looked = feed.last_looked_ms.filter(|at| {
            // Only a rule with new events above it says anything.
            feed.rows
                .first()
                .is_some_and(|r| r.event.occurred_at_ms > *at)
        });
        for (i, r) in feed.rows.iter().enumerate() {
            if let Some(at) = looked
                && r.event.occurred_at_ms <= at
            {
                rows.push(Row::Looked(at));
                looked = None;
            }
            if let Some(d) = local(r.event.occurred_at_ms, tz).map(|z| z.date())
                && Some(d) != day
            {
                rows.push(Row::Day(d));
                day = Some(d);
            }
            rows.push(Row::Event(i));
        }
        self.rows = rows;
        self.top = self.top.min(self.rows.len().saturating_sub(1));
    }

    /// The summary line, and the notes that say how far to trust it,
    /// most important first: failures, a gap, a cut list, hidden events.
    fn header(&self, ctx: &Ctx<'_>) -> (Line<'static>, Option<Line<'static>>) {
        let t = ctx.theme;
        let Some(f) = &self.feed else {
            let line = match &self.error {
                Some(e) => Line::styled(format!(" {} {}", t.icons.bad, clean(e)), t.alert),
                None => Line::styled(" Loading the activity…", t.dim),
            };
            return (line, None);
        };
        let window = match self.filter.since {
            Since::LastLooked => "since you last looked".to_owned(),
            Since::Ago(d) => {
                let s = d.as_secs();
                match (s % 86_400, s % 3_600) {
                    (0, _) => format!("last {} days", s / 86_400),
                    (_, 0) => format!("last {} hours", s / 3_600),
                    _ => format!("last {} minutes", s / 60),
                }
            }
        };
        let mut spans = vec![
            Span::styled(" Activity ", t.title),
            Span::raw(format!(
                "· {window} · {} events · {} repos",
                f.total, f.repos
            )),
        ];
        if let Some(r) = &self.filter.repo {
            spans.push(Span::raw(format!(" · repo {}", clean(r))));
        }
        if let Some(a) = &self.filter.actor {
            spans.push(Span::raw(format!(" · by {}", clean(a))));
        }
        spans.push(Span::styled(
            match f.synced_at_ms {
                Some(at) => format!(" · synced {}", ago(ctx.now_ms, at)),
                None => " · not all repos synced yet".into(),
            },
            t.dim,
        ));
        let mut notes: Vec<Span<'static>> = Vec::new();
        if f.failing > 0 {
            let repos = if f.failing == 1 { "repo" } else { "repos" };
            notes.push(Span::styled(
                format!("{} {} {repos} failed to sync", t.icons.bad, f.failing),
                t.alert,
            ));
        }
        if let Some(from) = f.complete_since_ms.filter(|from| *from > f.since_ms) {
            notes.push(Span::styled(
                format!("complete only from {}", ago(ctx.now_ms, from)),
                t.warn,
            ));
        }
        if (f.rows.len() as u64) < f.total {
            notes.push(Span::styled(
                format!("showing the newest {}", f.rows.len()),
                t.warn,
            ));
        }
        if f.hidden > 0 {
            notes.push(Span::styled(
                format!("{} branch events hidden (--type branch)", f.hidden),
                t.dim,
            ));
        }
        let notes = (!notes.is_empty()).then(|| {
            let mut line = vec![Span::raw(" ")];
            for (i, n) in notes.into_iter().enumerate() {
                if i > 0 {
                    line.push(Span::styled(" · ", t.dim));
                }
                line.push(n);
            }
            Line::from(line)
        });
        (Line::from(spans), notes)
    }

    fn day_label(d: Date, ctx: &Ctx<'_>, tz: &TimeZone) -> String {
        let today = local(ctx.now_ms, tz).map(|z| z.date());
        match today {
            Some(t) if t == d => "Today".into(),
            Some(t) if t.yesterday().ok() == Some(d) => "Yesterday".into(),
            _ => d.strftime("%a %-d %b").to_string(),
        }
    }

    fn event_line(r: &FeedRow, ctx: &Ctx<'_>, tz: &TimeZone, repo_w: usize) -> Line<'static> {
        let t = ctx.theme;
        let e = &r.event;
        let time = local(e.occurred_at_ms, tz)
            .map_or_else(|| "--:--".into(), |z| z.strftime("%H:%M").to_string());
        let (word, style) = match e.kind.as_str() {
            "push" => ("push", Style::new()),
            "force_push" => ("force-push", t.warn),
            "pr_merge" => ("merged", t.good),
            "merge_queue_merge" => ("merged (queue)", t.good),
            "branch_creation" => ("new branch", t.dim),
            "branch_deletion" => ("deleted branch", t.dim),
            other => (other, t.dim),
        };
        let git_ref = e
            .git_ref
            .strip_prefix("refs/heads/")
            .map(str::to_owned)
            .or_else(|| {
                e.git_ref
                    .strip_prefix("refs/tags/")
                    .map(|t| format!("tag {t}"))
            })
            .unwrap_or_else(|| e.git_ref.clone());
        let short = |oid: &Option<String>| {
            oid.as_deref()
                .filter(|o| !o.bytes().all(|b| b == b'0'))
                .map(|o| o.chars().take(7).collect::<String>())
        };
        let shas = match (short(&e.before_oid), short(&e.after_oid)) {
            (Some(b), Some(a)) => format!("{b}{}{a}", t.icons.crumb),
            (None, Some(a)) => a,
            (Some(b), None) => b,
            (None, None) => String::new(),
        };
        let who = e
            .actor_login
            .as_deref()
            .map_or("a deleted user".into(), clean);
        Line::from(vec![
            Span::styled(format!("   {time}  "), t.dim),
            Span::raw(fit(&r.repo, repo_w, t.icons.ellipsis)),
            Span::raw("  "),
            Span::styled(fit(word, 14, t.icons.ellipsis), style),
            Span::raw(" "),
            Span::raw(fit(&git_ref, 22, t.icons.ellipsis)),
            Span::raw(" "),
            Span::raw(fit(&who, 16, t.icons.ellipsis)),
            Span::styled(format!(" {shas}"), t.dim),
        ])
    }
}

impl Component for ActivityView {
    fn name(&self) -> &'static str {
        "Activity"
    }

    fn crumb(&self) -> Option<String> {
        Some("activity".into())
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::Activity {
            filter: self.filter.clone(),
            look: true,
        })
    }

    fn on_events_changed(&self) -> Option<Command> {
        Some(Command::Activity {
            filter: self.filter.clone(),
            look: false,
        })
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        let last = self.rows.len().saturating_sub(1);
        let page = self.page.get().max(1);
        match (index, key.code) {
            (SCROLL, KeyCode::Char('k') | KeyCode::Up) => self.top = self.top.saturating_sub(1),
            (SCROLL, _) => self.top = (self.top + 1).min(last),
            (PAGE, KeyCode::PageUp) => self.top = self.top.saturating_sub(page),
            (PAGE, _) => self.top = (self.top + page).min(last),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.top = 0,
            (ENDS, _) => self.top = self.rows.len().saturating_sub(page),
            (SYNC, _) => {
                return Action::Send(Command::Activity {
                    filter: self.filter.clone(),
                    look: false,
                });
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Activity(feed) => {
                self.feed = Some((**feed).clone());
                self.error = None;
                self.build();
            }
            Update::ActivityFailed(e) => self.error = Some(e.clone()),
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let (summary, notes) = self.header(ctx);
        let head_rows = if notes.is_some() { 2 } else { 1 };
        let [head, body] =
            Layout::vertical([Constraint::Length(head_rows), Constraint::Fill(1)]).areas(area);
        let mut head_lines = vec![summary];
        head_lines.extend(notes);
        frame.render_widget(Paragraph::new(head_lines), head);
        let height = usize::from(body.height);
        self.page.set(height.saturating_sub(1).max(1));
        let Some(feed) = &self.feed else {
            return;
        };
        if feed.rows.is_empty() {
            let text = if feed.repos == 0 {
                "   No events yet. ngt reads them for the repos of your sections."
            } else {
                "   Nothing happened in this window."
            };
            frame.render_widget(Line::styled(text, ctx.theme.dim), body);
            return;
        }
        let repo_w = feed
            .rows
            .iter()
            .map(|r| r.repo.chars().count())
            .max()
            .unwrap_or(0)
            .min(28);
        let t = ctx.theme;
        let lines: Vec<Line> = self
            .rows
            .iter()
            .skip(self.top)
            .take(height)
            .map(|row| match row {
                Row::Day(d) => {
                    Line::styled(format!(" {}", Self::day_label(*d, ctx, &self.tz)), t.title)
                }
                Row::Looked(at) => {
                    let when = local(*at, &self.tz)
                        .map_or_else(String::new, |z| z.strftime("%H:%M").to_string());
                    let text = format!(
                        " {} new since you last looked ({}, {when}) ",
                        t.icons.rule.repeat(2),
                        ago(ctx.now_ms, *at)
                    );
                    let fill = usize::from(body.width).saturating_sub(text.chars().count());
                    Line::styled(format!("{text}{}", t.icons.rule.repeat(fill)), t.warn)
                }
                Row::Event(i) => Self::event_line(&feed.rows[*i], ctx, &self.tz, repo_w),
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}
