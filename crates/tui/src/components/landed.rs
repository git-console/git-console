//! `:landed` (NEX-50): what landed on my repos' default branches, newest
//! first, grouped by local day. Each commit shows its PR, the CI on it
//! (`push` and `merge_group` workflows) and the first release that holds
//! it (NEX-65). What is not known says so; the header says how far to
//! trust the list.

use crossterm::event::KeyCode;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use ngt_core::grammar::PrTarget;
use ngt_core::landed::{Ci, Feed, Filter, LandedRow, PrLink, Release, RevertLink};
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::facets;
use super::filter_line::{self, FilterLine};
use super::status::{
    Fresh, Message, READ_FAILED, SYNC_FAILED, feeds_stale_after_ms, partial_empty,
};
use super::text::{clean, fit, width, wrap_line};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::theme::Theme;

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
    // NEX-159: the list's `/`, with the feed's own fields.
    Entry {
        keys: &[Key::char('/')],
        hint: "/",
        label: "filter",
        priority: HELP_ONLY,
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
];

/// Cells of the release column.
const RELEASE_W: usize = 12;

/// From this width on, rows show the author, the PR's size and how long
/// CI took (NEX-162).
const WIDE: usize = 120;

/// Cells of the author column.
const AUTHOR_W: usize = 14;

/// Red workflows the footer explains at most (NEX-68).
const RED_SHOWN: usize = 3;

const MOVE: usize = 0;
const OPEN: usize = 1;
const PAGE: usize = 2;
const ENDS: usize = 3;
const SYNC: usize = 4;
const BROWSE: usize = 5;
const FILTER: usize = 6;
const CLEAR: usize = 7;
const FACETS: usize = 8;
const OLDER: usize = 9;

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
    /// The first row on screen, and the chosen commit's row.
    top: usize,
    sel: usize,
    page: std::cell::Cell<usize>,
    /// The PR that Enter asked for, until it opens or fails (NEX-51).
    finding: Option<PrTarget>,
    /// What Enter did, for the header (NEX-157).
    note: Option<Message>,
    /// My world's sync runs now (NEX-157).
    reading: bool,
    /// The commit to put the cursor on when the feed first arrives.
    focus: Option<(String, String)>,
    /// The user's time zone: days and clock times are local.
    tz: TimeZone,
    /// The `/` filter over the commits read (NEX-159), and how many pass.
    query: Option<FilterLine<LandedRow>>,
    facets: facets::Picker,
    /// The values the session sent, for the filter's popup (NEX-179).
    values: std::sync::Arc<ngt_core::complete::Values>,
    passing: usize,
    /// The time of the last frame: `ci:` filters on the CI shown then.
    now_ms: std::cell::Cell<i64>,
}

/// A landed commit's CI, as a glyph and a word (also in the PR view).
pub(crate) fn ci_label(ci: Ci, t: &Theme) -> (String, Style) {
    let (icon, word, style) = match ci {
        Ci::Pass => (t.icons.ok, "pass", t.good),
        Ci::Fail => (t.icons.bad, "fail", t.alert),
        Ci::Running => (t.icons.pending, "running", t.pending),
        Ci::Cancelled => (t.icons.none, "cancelled", t.muted),
        Ci::NoRuns => (t.icons.none, "no runs", t.muted),
        Ci::Unknown => (t.icons.unknown, "unknown", t.muted),
    };
    (format!("{icon} {word}"), style)
}

/// A revert link in words (NEX-69): `reverts #14437`, `reverted by
/// 0cf1092`. Nothing when there is no link or it is not known: the view
/// never claims "not reverted".
pub(crate) fn revert_words(what: &str, link: &RevertLink) -> Option<String> {
    let RevertLink::Commit { oid, pr } = link else {
        return None;
    };
    Some(match pr {
        PrLink::Pr(n) => format!("{what} #{n}"),
        PrLink::None | PrLink::Unknown => {
            format!("{what} {}", oid.chars().take(7).collect::<String>())
        }
    })
}

/// A landed commit's first release in at most `max` cells (NEX-65). A
/// pre-release keeps its mark when its name is cut.
pub(crate) fn release_label(r: &Release, max: usize, t: &Theme) -> (String, Style) {
    match r {
        Release::Tag { name, prerelease } => {
            let mark = if *prerelease { t.icons.pre } else { "" };
            let room = max.saturating_sub(width(mark));
            let name = fit(name, room, t.icons.ellipsis);
            (format!("{}{mark}", name.trim_end()), t.good)
        }
        Release::NotYet => ("unreleased".into(), t.muted),
        Release::NoReleases => ("no releases".into(), t.muted),
        Release::Unknown => (format!("{} release", t.icons.unknown), t.muted),
    }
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
            sel: 0,
            page: std::cell::Cell::new(20),
            finding: None,
            note: None,
            reading: false,
            focus: None,
            tz,
            query: None,
            facets: facets::Picker::default(),
            values: std::sync::Arc::default(),
            passing: 0,
            now_ms: std::cell::Cell::new(0),
        }
    }

    fn facet_data(&self) -> ngt_core::filter::Facets {
        ngt_core::filter::Facets::for_rows(
            self.rows.iter().filter_map(|row| match row {
                Row::Commit(i) => self.feed.as_ref()?.rows.get(*i),
                _ => None,
            }),
            self.now_ms.get(),
        )
    }

    /// A step of the `/` filter (NEX-159).
    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        match step {
            filter_line::Step::Changed => self.rebuild(),
            filter_line::Step::Cleared => {
                self.query = None;
                self.rebuild();
            }
            filter_line::Step::Move(KeyCode::Up) => {
                self.select(self.sel.saturating_sub(1), false);
            }
            filter_line::Step::Move(_) => self.select(self.sel + 1, true),
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    /// Build again; the cursor stays on its commit if it still shows.
    fn rebuild(&mut self) {
        let keep = self.chosen().map(|r| (r.repo.clone(), r.oid.clone()));
        self.build(keep);
    }

    /// The view at one commit (a search hit, NEX-32): its repo only, far
    /// enough back to hold it, with the cursor on it once it arrives.
    pub fn at(repo: &str, oid: &str, landed_at_ms: i64, now_ms: i64, tz: TimeZone) -> Self {
        // Whole days, one more than it takes (the header reads "last 4
        // days"), at most as far as ngt keeps; all of it before the first
        // frame gave the time.
        const DAY_MS: u64 = 24 * 3_600_000;
        let back = u64::try_from(now_ms.saturating_sub(landed_at_ms)).unwrap_or(0);
        let since = if now_ms == 0 {
            ngt_core::landed::REACH
        } else {
            std::time::Duration::from_millis((back.div_ceil(DAY_MS) + 1) * DAY_MS)
                .min(ngt_core::landed::REACH)
        };
        let mut view = Self::new(
            Filter {
                limit: ngt_core::landed::FEED_LIMIT,
                repo: Some(repo.to_owned()),
                since,
            },
            tz,
        );
        view.focus = Some((repo.to_owned(), oid.to_owned()));
        view
    }

    /// The commit the cursor is on.
    fn chosen(&self) -> Option<&LandedRow> {
        match self.rows.get(self.sel)? {
            Row::Commit(i) => self.feed.as_ref()?.rows.get(*i),
            Row::Day(_) => None,
        }
    }

    /// Move the cursor to the commit row nearest `to`, looking in the
    /// direction of `down` first, and keep it on screen.
    fn select(&mut self, to: usize, down: bool) {
        let last = self.rows.len().saturating_sub(1);
        let to = to.min(last);
        let commit = |i: &usize| matches!(self.rows.get(*i), Some(Row::Commit(_)));
        let near = if down {
            (to..=last)
                .find(commit)
                .or_else(|| (0..to).rev().find(commit))
        } else {
            (0..=to)
                .rev()
                .find(commit)
                .or_else(|| (to..=last).find(commit))
        };
        self.sel = near.unwrap_or(0);
        let page = self.page.get().max(1);
        // Keep the day header above the first commit of a day in view.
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

    /// Day headers between the commits. The cursor stays on `keep`, the
    /// commit it was on before the feed changed.
    fn build(&mut self, keep: Option<(String, String)>) {
        let Some(feed) = &self.feed else {
            return;
        };
        let filter = self.query.as_ref().map(FilterLine::applied);
        let now = self.now_ms.get();
        let mut rows = Vec::new();
        let mut day = None;
        let mut passing = 0;
        for (i, r) in feed
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| filter.is_none_or(|f| f.matches(r, now)))
        {
            passing += 1;
            if let Some(d) = local(r.landed_at_ms, &self.tz).map(|z| z.date())
                && Some(d) != day
            {
                rows.push(Row::Day(d));
                day = Some(d);
            }
            rows.push(Row::Commit(i));
        }
        self.passing = passing;
        self.rows = rows;
        self.top = self.top.min(self.rows.len().saturating_sub(1));
        let at = keep
            .and_then(|(repo, oid)| {
                self.rows.iter().position(|row| match row {
                    Row::Commit(i) => feed.rows[*i].repo == repo && feed.rows[*i].oid == oid,
                    Row::Day(_) => false,
                })
            })
            .unwrap_or(self.sel);
        self.select(at, true);
    }

    /// The summary line, and the notes that say how far to trust it,
    /// most important first.
    fn header(&self, ctx: &Ctx<'_>) -> (Line<'static>, Option<Line<'static>>) {
        let t = ctx.theme;
        let Some(f) = &self.feed else {
            let line = match &self.error {
                Some(e) => Line::styled(format!(" {} {}", t.icons.bad, clean(e)), t.alert),
                None => Line::styled(
                    super::status::reading("what landed", t.icons.ellipsis),
                    t.muted,
                ),
            };
            return (line, None);
        };
        let s = f.filter.since.as_secs();
        let window = match (s % 86_400, s % 3_600) {
            (0, _) if s == 86_400 => "last 24 hours".to_owned(),
            (0, _) => format!("last {} days", s / 86_400),
            (_, 0) => format!("last {} hours", s / 3_600),
            _ => format!("last {} minutes", s / 60),
        };
        let mut spans = vec![Span::styled(" Landed ", t.title)];
        // Red first, so a narrow terminal cuts the counts, not this.
        // Over the whole window, not the rows loaded (NEX-266).
        let red = f.failed;
        if red > 0 {
            spans.push(Span::styled(
                format!("· {} {red} failed CI ", t.icons.bad),
                t.alert,
            ));
        }
        let count =
            |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        // What the feed covers (NEX-158): my world, or one repo.
        spans.push(Span::raw(format!(
            "· {} · {window} · {}",
            super::activity::scope(self.filter.repo.as_deref(), f.repos),
            count(f.total, "commit", "commits"),
        )));
        let plural = count;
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
        if f.releases_failing > 0 {
            notes.push(Span::styled(
                format!(
                    "{} releases of {} failed to sync",
                    t.icons.bad,
                    count(f.releases_failing, "repo", "repos")
                ),
                t.alert,
            ));
        }
        if f.complete_since_ms.is_none_or(|from| from > f.since_ms) {
            notes.push(Span::styled(
                match f.complete_since_ms {
                    // Older events are still being read (NEX-162).
                    _ if f.history.reading => super::activity::reading(&f.history, ctx.now_ms),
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
                t.muted,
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
                        "narrow with :landed --repo or --since"
                    }
                ),
                t.warn,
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

    /// Selected commit details. A red commit also explains where each
    /// workflow turned red and the changes since it was green (NEX-68).
    fn footer(&self, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(row) = self.chosen() else {
            return Vec::new();
        };
        let short = |s: &str| s.chars().take(7).collect::<String>();
        let title = row
            .pr_facts
            .as_ref()
            .filter(|_| row.position == 0)
            .map_or(row.headline.as_str(), |facts| facts.title.as_str());
        let mut details = vec![
            super::feed::date(row.landed_at_ms, &self.tz),
            format!("{} · {}", clean(&row.repo), short(&row.oid)),
        ];
        let who = row
            .pr_facts
            .as_ref()
            .map_or(row.author_login.as_deref(), |facts| {
                facts.author_login.as_deref()
            });
        if let Some(who) = who {
            details.push(format!("by {}", clean(who)));
        }
        let (release, _) = release_label(&row.release, 80, t);
        details.push(release.trim_end().to_owned());
        if let Some(size) = row.size {
            details.push(super::feed::size_detail(size, t));
        }
        if let Some(took) = row.timing.took_ms {
            let mut text = format!("CI took {}", ngt_core::time::age(took, 0));
            if let Some(waited) = row.timing.queued_ms.filter(|w| *w >= 60_000) {
                text.push_str(&format!(
                    ", waited {} to start",
                    ngt_core::time::age(waited, 0)
                ));
            }
            details.push(text);
        }
        if !row.passed_on_retry.is_empty() {
            details.push(format!(
                "passed on retry ({})",
                row.passed_on_retry
                    .iter()
                    .map(|n| clean(n))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if row.kind == "force_push" {
            details.push("force push".into());
        }
        for words in [
            revert_words("reverts", &row.reverts),
            revert_words("reverted by", &row.reverted_by),
        ]
        .into_iter()
        .flatten()
        {
            details.push(words);
        }
        let mut out = vec![
            Line::styled(format!(" {}", details.join(" · ")), t.muted),
            Line::raw(format!(
                " {}",
                fit(
                    title,
                    cols.saturating_mul(2).saturating_sub(1),
                    t.icons.ellipsis
                )
                .trim_end()
            )),
        ];
        // CI names can be known without streak history, for example after
        // a force push removes a commit from the stored main chain.
        let unexplained: Vec<_> = row
            .failed
            .iter()
            .filter(|name| !row.red.iter().any(|w| w.name == **name))
            .map(|name| clean(name))
            .collect();
        if !unexplained.is_empty() {
            out.insert(
                0,
                Line::styled(format!(" Failed CI: {}", unexplained.join(", ")), t.alert),
            );
        }
        let red: Vec<Line<'static>> = row
            .red
            .iter()
            .take(RED_SHOWN)
            .map(|w| {
                let mut spans = vec![Span::styled(format!(" {}", clean(&w.name)), t.alert)];
                let mut text = match (&w.last_green, &w.red_since) {
                    (None, _) => match w.runs_from_ms.and_then(|ms| local(ms, &self.tz)) {
                        Some(z) => {
                            format!(" has no green run stored since {}", z.strftime("%-d %b"))
                        }
                        None => " has no green run stored".into(),
                    },
                    (Some(_), None) => " first failed here".into(),
                    (Some(_), Some(first)) => format!(" red since {}", short(first)),
                };
                if let Some(green) = &w.last_green {
                    let n = w.changes_total;
                    let names: Vec<String> = w
                        .changes
                        .iter()
                        .map(|c| match c.pr {
                            PrLink::Pr(n) => format!("#{n}"),
                            _ => short(&c.oid),
                        })
                        .collect();
                    let more = n.saturating_sub(w.changes.len() as u64);
                    text.push_str(&format!(
                        " · {n} {} since green at {}: {}{}",
                        if n == 1 { "change" } else { "changes" },
                        short(green),
                        names.join(", "),
                        if more > 0 {
                            format!(" and {more} more")
                        } else {
                            String::new()
                        }
                    ));
                }
                match (&w.green_again, w.still_red) {
                    (Some(g), _) => text.push_str(&format!(" · green again at {}", short(g))),
                    (None, true) => text.push_str(" · still red at the newest run"),
                    (None, false) => {}
                }
                spans.push(Span::raw(text));
                Line::from(spans)
            })
            .collect();
        out.extend(red);
        if row.red.len() > RED_SHOWN {
            out.push(Line::styled(
                format!(" and {} more red workflows", row.red.len() - RED_SHOWN),
                t.muted,
            ));
        }
        out
    }

    fn day_label(d: Date, ctx: &Ctx<'_>, tz: &TimeZone) -> String {
        let today = local(ctx.now_ms, tz).map(|z| z.date());
        match today {
            Some(t) if t == d => "Today".into(),
            Some(t) if t.yesterday().ok() == Some(d) => "Yesterday".into(),
            _ => d.strftime("%a %-d %b").to_string(),
        }
    }

    fn commit_line(
        r: &LandedRow,
        ctx: &Ctx<'_>,
        tz: &TimeZone,
        repo_w: usize,
        cols: usize,
    ) -> Line<'static> {
        let t = ctx.theme;
        // Later commits of one landing share its time.
        let time = if r.position == 0 {
            local(r.landed_at_ms, tz)
                .map_or_else(|| "--:--".into(), |z| z.strftime("%H:%M").to_string())
        } else {
            "     ".into()
        };
        // A change that reached the branch without a PR skipped review
        // (NEX-162): marked, as GitHub's activity view does not.
        let (pr, pr_style) = match r.pr {
            _ if r.no_pr() => ("no PR".to_owned(), t.notable),
            PrLink::Pr(n) => (format!("#{n}"), Style::new()),
            PrLink::None => ("no PR".to_owned(), t.notable),
            PrLink::Unknown => (format!("{} PR", t.icons.unknown), Style::new()),
        };
        let (ci, style) = ci_label(r.ci_at(ctx.now_ms), t);
        let (release, release_style) = release_label(&r.release, RELEASE_W, t);
        let oid: String = r.oid.chars().take(7).collect();
        // Give every column its room before fitting the title. Extra
        // columns disappear together when they would leave no title.
        let repo_w = if cols >= 60 { repo_w.min(cols / 5) } else { 0 };
        let time_w = if cols >= 35 { 10 } else { 0 };
        let pr_w = if cols >= 45 { 9 } else { 0 };
        let ci_w = if cols >= 80 { 12 } else { 0 };
        let size_w = if cols >= 60 {
            super::feed::SIZE_W + 1
        } else {
            0
        };
        let mut release_w = if cols >= WIDE { RELEASE_W + 1 } else { 0 };
        let mut oid_w = if cols >= WIDE { 8 } else { 0 };
        let mut author_w = if cols >= WIDE { AUTHOR_W + 1 } else { 0 };
        let fixed = time_w + pr_w + ci_w + size_w + if repo_w > 0 { repo_w + 2 } else { 0 };
        if cols.saturating_sub(fixed + release_w + oid_w + author_w) < 16 {
            author_w = 0;
        }
        if cols.saturating_sub(fixed + release_w + oid_w + author_w) < 16 {
            release_w = 0;
        }
        if cols.saturating_sub(fixed + release_w + oid_w + author_w) < 16 {
            oid_w = 0;
        }
        let title_w = cols.saturating_sub(fixed + release_w + oid_w + author_w);
        let mut spans = Vec::new();
        if time_w > 0 {
            spans.push(Span::styled(format!("   {time}  "), t.muted));
        }
        if repo_w > 0 {
            spans.push(Span::raw(format!(
                "{}  ",
                fit(&r.repo, repo_w, t.icons.ellipsis)
            )));
        }
        if pr_w > 0 {
            spans.push(Span::styled(
                format!("{} ", fit(&pr, pr_w - 1, t.icons.ellipsis)),
                pr_style,
            ));
        }
        if ci_w > 0 {
            spans.push(Span::styled(
                format!("{} ", fit(&ci, ci_w - 1, t.icons.ellipsis)),
                style,
            ));
        }
        if release_w > 0 {
            spans.push(Span::styled(
                format!("{} ", fit(&release, release_w - 1, t.icons.ellipsis)),
                release_style,
            ));
        }
        if oid_w > 0 {
            spans.push(Span::styled(format!("{oid} "), t.muted));
        }
        if author_w > 0 {
            let who = r
                .pr_facts
                .as_ref()
                .map_or(r.author_login.as_deref(), |f| f.author_login.as_deref())
                .map_or_else(|| "?".to_owned(), clean);
            spans.push(Span::styled(
                format!("{} ", fit(&who, AUTHOR_W, t.icons.ellipsis)),
                t.muted,
            ));
        }
        let text = match &r.pr_facts {
            Some(f) if r.position == 0 => &f.title,
            _ => &r.headline,
        };
        let mut tags = Vec::new();
        if !r.passed_on_retry.is_empty() {
            tags.push("retry".to_owned());
        }
        if r.kind == "force_push" {
            tags.push("force push".to_owned());
        }
        for words in [
            revert_words("reverts", &r.reverts),
            revert_words("reverted by", &r.reverted_by),
        ]
        .into_iter()
        .flatten()
        {
            tags.push(words);
        }
        let suffix = if tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", tags.join("; "))
        };
        let title = if width(text) + width(&suffix) <= title_w {
            format!("{text}{suffix}")
        } else {
            text.to_owned()
        };
        spans.push(Span::styled(
            fit(&title, title_w, t.icons.ellipsis),
            if tags.is_empty() {
                Style::new()
            } else {
                t.notable
            },
        ));
        if size_w > 0 {
            spans.push(Span::raw(" "));
            spans.extend(super::feed::size(r.size, t));
        }
        Line::from(spans)
    }
}

/// The key of the landed view with `filter` (NEX-158): the app hides the
/// key that opens this view while it is on top (NEX-231).
pub(crate) fn view_key(filter: &Filter) -> String {
    format!("landed {filter:?}")
}

impl Component for LandedView {
    fn name(&self) -> &'static str {
        "Landed"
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
            f.filter(|f| f.problem.is_some() || f.failing > 0 || f.releases_failing > 0)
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

    fn available(&self, index: usize) -> bool {
        match index {
            BROWSE => self.chosen().is_some(),
            // While the `/` input has the keys, Enter applies the filter
            // (NEX-231): the header must not offer "open PR".
            OPEN => !self.typing(),
            CLEAR => self.query.is_some(),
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

    fn crumb(&self) -> Option<String> {
        Some("landed".into())
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::Landed(self.filter.clone()))
    }

    fn view_key(&self) -> Option<String> {
        Some(view_key(&self.filter))
    }

    fn on_events_changed(&self) -> Option<Command> {
        Some(Command::Landed(self.filter.clone()))
    }

    /// As in the activity feed: my world follows my sections (NEX-185).
    fn on_section_changed(&self) -> Option<Command> {
        Some(Command::Landed(self.filter.clone()))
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
            (OPEN, _) => {
                let Some(row) = self.chosen() else {
                    return Action::Consumed;
                };
                match row.pr {
                    PrLink::Pr(number) => {
                        let target = PrTarget::Ref {
                            host: None,
                            full_name: row.repo.clone(),
                            number,
                        };
                        self.finding = Some(target.clone());
                        self.note = Some(Message::info(format!("opening #{number}")));
                        return Action::Find(target);
                    }
                    PrLink::None => {
                        self.note = Some(Message::info(
                            "no PR: this commit was pushed to the branch directly",
                        ));
                    }
                    PrLink::Unknown => {
                        self.note = Some(Message::info("this commit's PR is not known"));
                    }
                }
            }
            // New data comes back through `on_events_changed`.
            (SYNC, _) => return Action::Send(Command::SyncEvents),
            // The PR, or the commit when it has none (NEX-70).
            (BROWSE, _) => {
                let Some(row) = self.chosen() else {
                    return Action::Consumed;
                };
                return Action::Send(Command::Browse(match row.pr {
                    PrLink::Pr(number) => Page::Pr {
                        repo: row.repo.clone(),
                        number,
                        files: false,
                    },
                    PrLink::None | PrLink::Unknown => Page::Commit {
                        repo: row.repo.clone(),
                        oid: row.oid.clone(),
                    },
                }));
            }
            (FACETS, _) => self.facets.open(self.facet_data()),
            (OLDER, _) => {
                if self.feed.as_ref().is_some_and(|f| f.filter != self.filter) {
                    self.error = None;
                    return Action::Send(Command::Landed(self.filter.clone()));
                }
                if let Some(filter) = self.feed.as_ref().and_then(|f| self.filter.older(f.total)) {
                    self.filter = filter;
                    self.error = None;
                    return Action::Send(Command::Landed(self.filter.clone()));
                }
            }
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => {
                self.query = None;
                self.rebuild();
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        if let Update::Values(values) = event {
            self.values = values.clone();
        }
        match event {
            // Only the answer to this view's own request (NEX-149).
            Update::Landed(feed) if feed.filter == self.filter => {
                let keep = self
                    .focus
                    .take()
                    .or_else(|| self.chosen().map(|r| (r.repo.clone(), r.oid.clone())));
                self.feed = Some((**feed).clone());
                self.error = None;
                self.build(keep);
            }
            Update::LandedFailed { filter, message } if *filter == self.filter => {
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
            _ => {}
        }
        if self.facets.is_open()
            && matches!(event, Update::Landed(feed) if feed.filter == self.filter)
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
        self.now_ms.set(ctx.now_ms);
        let Some(feed) = &self.feed else {
            return;
        };
        // The filter's row at the bottom (NEX-159): what it hides is
        // always counted.
        let body = match &self.query {
            Some(q) if q.shown() => {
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
        // The footer of a red commit (NEX-68), wrapped, at most half the
        // body; the list keeps the rest.
        let cols = usize::from(body.width.max(1));
        let foot: Vec<Line<'static>> = self
            .footer(ctx, cols)
            .iter()
            .flat_map(|l| wrap_line(l, cols))
            .collect();
        let foot_h = if foot.is_empty() {
            0
        } else {
            (foot.len() + 1).min(usize::from(body.height) / 2)
        };
        let [body, foot_area] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(u16::try_from(foot_h).unwrap_or(0)),
        ])
        .areas(body);
        if foot_h > 0 {
            let mut lines = vec![Line::styled(
                format!(" {}", ctx.theme.icons.rule.repeat(cols.saturating_sub(2))),
                ctx.theme.muted,
            )];
            lines.extend(foot.into_iter().take(foot_h - 1));
            frame.render_widget(Paragraph::new(lines), foot_area);
        }
        let height = usize::from(body.height);
        self.page.set(height.saturating_sub(1).max(1));
        if feed.rows.is_empty() {
            let partial = partial_empty(
                feed.unsynced > 0 || feed.synced_at_ms.is_none(),
                feed.failing > 0 || feed.problem.is_some(),
            );
            let text = match partial {
                _ if feed.repos == 0 => {
                    "   Nothing read yet. ngt reads the default branches of the repos of your sections and of :next."
                }
                Some(why) => why,
                None => "   Nothing landed in this window.",
            };
            frame.render_widget(Line::styled(text, ctx.theme.muted), body);
            return;
        }
        if self.rows.is_empty() {
            frame.render_widget(
                Line::styled(
                    format!(
                        "   No commit matches /{}. Esc clears the filter.",
                        clean(self.query.as_ref().map_or("", FilterLine::text))
                    ),
                    ctx.theme.muted,
                ),
                body,
            );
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
        // A footer that just appeared can cover the chosen row: draw from
        // further down so it stays in view.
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
                Row::Day(d) => {
                    Line::styled(format!(" {}", Self::day_label(*d, ctx, &self.tz)), t.title)
                }
                Row::Commit(i) if at == self.sel => {
                    ctx.select_row(body, at - top);
                    Self::commit_line(&feed.rows[*i], ctx, &self.tz, repo_w, cols).style(t.selected)
                }
                Row::Commit(i) => Self::commit_line(&feed.rows[*i], ctx, &self.tz, repo_w, cols),
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        // Each commit's short ID links to it (NEX-84).
        for (row, y) in self
            .rows
            .iter()
            .skip(top)
            .take(height)
            .zip(body.y..body.bottom())
        {
            if let Row::Commit(i) = row {
                let c = &feed.rows[*i];
                ctx.link(
                    Rect {
                        y,
                        height: 1,
                        ..body
                    },
                    c.oid.chars().take(7).collect(),
                    Page::Commit {
                        repo: c.repo.clone(),
                        oid: c.oid.clone(),
                    },
                );
            }
        }
    }
}
