//! `:landed` (NEX-50): what landed on my repos' default branches, newest
//! first, grouped by local day. Each commit shows its PR, the CI on it
//! (`push` and `merge_group` workflows) and the first release that holds
//! it (NEX-65). What is not known says so; the header says how far to
//! trust the list.

use crossterm::event::KeyCode;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use ngt_core::landed::{Ci, Feed, Filter, LandedRow, PrLink, Release};
use ngt_core::session::{Command, Update};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::text::{clean, fit, width};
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

/// Cells of the release column.
const RELEASE_W: usize = 12;

const SCROLL: usize = 0;
const PAGE: usize = 1;
const ENDS: usize = 2;
const SYNC: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Day(Date),
    Commit(usize),
}

pub struct LandedView {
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

impl LandedView {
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

    /// Day headers between the commits.
    fn build(&mut self) {
        let Some(feed) = &self.feed else {
            return;
        };
        let mut rows = Vec::new();
        let mut day = None;
        for (i, r) in feed.rows.iter().enumerate() {
            if let Some(d) = local(r.landed_at_ms, &self.tz).map(|z| z.date())
                && Some(d) != day
            {
                rows.push(Row::Day(d));
                day = Some(d);
            }
            rows.push(Row::Commit(i));
        }
        self.rows = rows;
        self.top = self.top.min(self.rows.len().saturating_sub(1));
    }

    /// The summary line, and the notes that say how far to trust it,
    /// most important first.
    fn header(&self, ctx: &Ctx<'_>) -> (Line<'static>, Option<Line<'static>>) {
        let t = ctx.theme;
        let Some(f) = &self.feed else {
            let line = match &self.error {
                Some(e) => Line::styled(format!(" {} {}", t.icons.bad, clean(e)), t.alert),
                None => Line::styled(format!(" Loading what landed{}", t.icons.ellipsis), t.dim),
            };
            return (line, None);
        };
        let s = self.filter.since.as_secs();
        let window = match (s % 86_400, s % 3_600) {
            (0, _) if s == 86_400 => "last 24 hours".to_owned(),
            (0, _) => format!("last {} days", s / 86_400),
            (_, 0) => format!("last {} hours", s / 3_600),
            _ => format!("last {} minutes", s / 60),
        };
        let mut spans = vec![Span::styled(" Landed ", t.title)];
        // Red first, so a narrow terminal cuts the counts, not this.
        let red = f.rows.iter().filter(|r| r.ci == Ci::Fail).count();
        if red > 0 {
            spans.push(Span::styled(
                format!("· {} {red} failed CI ", t.icons.bad),
                t.alert,
            ));
        }
        let count =
            |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        spans.push(Span::raw(format!(
            "· {window} · {} · {}",
            count(f.total, "commit", "commits"),
            count(f.repos, "repo", "repos")
        )));
        if let Some(r) = &self.filter.repo {
            spans.push(Span::raw(format!(" · repo {}", clean(r))));
        }
        spans.push(Span::styled(
            match f.synced_at_ms {
                Some(at) => format!(" · synced {}", ago(ctx.now_ms, at)),
                None => " · not all repos synced yet".into(),
            },
            t.dim,
        ));
        let plural =
            |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut notes: Vec<Span<'static>> = Vec::new();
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
                    plural(f.failing, "repo", "repos")
                ),
                t.alert,
            ));
        }
        if f.releases_failing > 0 {
            notes.push(Span::styled(
                format!(
                    "{} releases of {} failed to sync",
                    t.icons.bad,
                    plural(f.releases_failing, "repo", "repos")
                ),
                t.alert,
            ));
        }
        if f.complete_since_ms.is_none_or(|from| from > f.since_ms) {
            notes.push(Span::styled(
                match f.complete_since_ms {
                    Some(from) => format!("complete only from {}", ago(ctx.now_ms, from)),
                    None => "history not complete yet".into(),
                },
                t.warn,
            ));
        }
        if f.pending > 0 {
            notes.push(Span::styled(
                format!("{} not read yet", plural(f.pending, "landing", "landings")),
                t.warn,
            ));
        }
        if f.unreached > 0 {
            notes.push(Span::styled(
                format!(
                    "{} too deep in the history",
                    plural(f.unreached, "landing", "landings")
                ),
                t.warn,
            ));
        }
        if f.gone > 0 {
            notes.push(Span::styled(
                format!(
                    "{} since removed by a force push",
                    plural(f.gone, "landing", "landings")
                ),
                t.dim,
            ));
        }
        if (f.rows.len() as u64) < f.total {
            notes.push(Span::styled(
                format!("showing the newest {}", f.rows.len()),
                t.warn,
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

    fn commit_line(r: &LandedRow, ctx: &Ctx<'_>, tz: &TimeZone, repo_w: usize) -> Line<'static> {
        let t = ctx.theme;
        // Later commits of one landing share its time.
        let time = if r.position == 0 {
            local(r.landed_at_ms, tz)
                .map_or_else(|| "--:--".into(), |z| z.strftime("%H:%M").to_string())
        } else {
            "     ".into()
        };
        let pr = match r.pr {
            PrLink::Pr(n) => format!("#{n}"),
            PrLink::None => "direct".into(),
            PrLink::Unknown => format!("{} PR", t.icons.unknown),
        };
        let (icon, word, style) = match r.ci {
            Ci::Pass => (t.icons.ok, "pass", t.good),
            Ci::Fail => (t.icons.bad, "fail", t.alert),
            Ci::Running => (t.icons.pending, "running", t.warn),
            Ci::Cancelled => (t.icons.none, "cancelled", t.dim),
            Ci::NoRuns => (t.icons.none, "no runs", t.dim),
            Ci::Unknown => (t.icons.unknown, "unknown", t.dim),
        };
        let (release, release_style) = match &r.release {
            Release::Tag { name, prerelease } => {
                let mark = if *prerelease { t.icons.pre } else { "" };
                let room = RELEASE_W.saturating_sub(width(mark));
                let name = fit(name, room, t.icons.ellipsis);
                (format!("{}{mark}", name.trim_end()), t.good)
            }
            Release::NotYet => ("unreleased".into(), t.warn),
            Release::NoReleases => ("no releases".into(), t.dim),
            Release::Unknown => (format!("{} release", t.icons.unknown), t.dim),
        };
        let oid: String = r.oid.chars().take(7).collect();
        let mut spans = vec![
            Span::styled(format!("   {time}  "), t.dim),
            Span::raw(fit(&r.repo, repo_w, t.icons.ellipsis)),
            Span::raw("  "),
            Span::raw(fit(&pr, 8, t.icons.ellipsis)),
            Span::raw(" "),
            Span::styled(fit(&format!("{icon} {word}"), 11, t.icons.ellipsis), style),
            Span::raw(" "),
            Span::styled(fit(&release, RELEASE_W, t.icons.ellipsis), release_style),
            Span::styled(format!(" {oid} "), t.dim),
            Span::raw(clean(&r.headline)),
        ];
        if !r.failed.is_empty() {
            let names: Vec<String> = r.failed.iter().map(|n| clean(n)).collect();
            spans.push(Span::styled(format!("  ({})", names.join(", ")), t.alert));
        }
        if r.kind == "force_push" {
            spans.push(Span::styled("  force push", t.warn));
        }
        Line::from(spans)
    }
}

impl Component for LandedView {
    fn name(&self) -> &'static str {
        "Landed"
    }

    fn crumb(&self) -> Option<String> {
        Some("landed".into())
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::Landed(self.filter.clone()))
    }

    fn on_events_changed(&self) -> Option<Command> {
        Some(Command::Landed(self.filter.clone()))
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
            // New data comes back through `on_events_changed`.
            (SYNC, _) => return Action::Send(Command::SyncEvents),
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Landed(feed) => {
                self.feed = Some((**feed).clone());
                self.error = None;
                self.build();
            }
            Update::LandedFailed(e) => self.error = Some(e.clone()),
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
                "   Nothing read yet. ngt reads the default branches of your sections' repos."
            } else {
                "   Nothing landed in this window."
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
                Row::Commit(i) => Self::commit_line(&feed.rows[*i], ctx, &self.tz, repo_w),
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}
