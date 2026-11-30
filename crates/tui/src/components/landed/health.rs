//! Landed's Health tab (NEX-316, option B of the mockup): one row per
//! check of the default branches in the window, its red streaks, how
//! long it was red, re-runs that passed and the landing that last fixed
//! it. The preview (or the detail below) lists each streak. Every number
//! comes from core's `landed::health`; what is not known says so.

use ngt_core::landed::PrLink;
use ngt_core::landed::health::{Check, How, NotCurrent, Now, Point, Skip, Streak};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::super::Ctx;
use super::super::columns::Repos;
use super::super::preview::{Cols, Top, fact, padded};
use super::super::text::{cell, clean, right, width};
use super::{LEAD, REPO_W};
use crate::format::{age, duration};
use crate::theme::Theme;

/// Streaks the detail below the rows lists at most; the rest are
/// counted. The preview lists them all.
const STREAKS_SHOWN: usize = 3;

/// Skipped landings a streak names at most; the rest are counted.
const SKIPPED_SHOWN: usize = 3;

/// The most cells the check column takes before the others give way.
const CHECK_W: usize = 28;

/// Cells of each column; 0: not shown.
pub(super) struct Columns {
    now: usize,
    repo: usize,
    check: usize,
    red: usize,
    red_for: usize,
    retry: usize,
    fix: usize,
}

/// The widest repo and check names, measured when the feed arrives.
#[derive(Debug, Clone, Default)]
pub(super) struct Widest {
    pub repos: Repos,
    pub check: usize,
}

impl Widest {
    pub fn of(checks: &[Check]) -> Self {
        let mut w = Self {
            repos: Repos::of(checks.iter().map(|c| c.repo.as_str())),
            ..Self::default()
        };
        for c in checks {
            w.check = w.check.max(width(&clean(&c.name)));
        }
        w
    }
}

/// The columns at `cols` cells. The last fix, then the retries, then
/// the repo give way before the check's name gets too short.
pub(super) fn columns(cols: usize, w: &Widest, one_repo: bool) -> Columns {
    let now = if cols >= 60 { 12 } else { 2 };
    let mut repo = if one_repo || cols < 50 {
        0
    } else {
        w.repos.widest().min(REPO_W).min(cols / 5) + 2
    };
    let red = 5;
    let red_for = 10;
    let mut retry = 7;
    let mut fix = 14;
    let fixed = |repo, retry, fix| LEAD + now + repo + red + red_for + retry + fix;
    const MIN: usize = 10;
    if cols.saturating_sub(fixed(repo, retry, fix)) < MIN {
        fix = 0;
    }
    if cols.saturating_sub(fixed(repo, retry, fix)) < MIN {
        retry = 0;
    }
    if cols.saturating_sub(fixed(repo, retry, fix)) < MIN {
        repo = 0;
    }
    let check = cols
        .saturating_sub(fixed(repo, retry, fix))
        .min((w.check + 2).clamp(MIN, CHECK_W));
    Columns {
        now,
        repo,
        check,
        red,
        red_for,
        retry,
        fix,
    }
}

/// The column heads, faint.
pub(super) fn heads(c: &Columns, t: &Theme) -> Line<'static> {
    let ell = t.icons.ellipsis;
    let mut text = " ".repeat(LEAD);
    let now = if c.now > 2 { "NOW" } else { "" };
    text.push_str(&cell(now, c.now, ell));
    if c.repo > 0 {
        text.push_str(&cell("REPO", c.repo, ell));
    }
    text.push_str(&cell("CHECK", c.check, ell));
    text.push_str(&format!("{}  ", right("RED", c.red - 2, ell)));
    text.push_str(&cell("RED FOR", c.red_for, ell));
    if c.retry > 0 {
        text.push_str(&format!("{}  ", right("RETRY", c.retry - 2, ell)));
    }
    if c.fix > 0 {
        text.push_str(&cell("LAST FIX", c.fix, ell));
    }
    Line::styled(text, t.faint)
}

/// A landing as a streak names it: its PR, else its short commit.
fn point(p: &Point) -> String {
    match p.pr {
        PrLink::Pr(n) => format!("#{n}"),
        PrLink::None | PrLink::Unknown => p.oid.chars().take(7).collect(),
    }
}

/// Where a check stands now, as a glyph and a word in its tone.
fn now_label(now: Now, t: &Theme) -> (String, Style) {
    match now {
        Now::Green => (format!("{} green", t.icons.ok), t.good),
        Now::Red => (format!("{} red", t.icons.bad), t.alert),
        Now::NotKnown => (format!("{} not known", t.icons.unknown), t.muted),
    }
}

/// How long a check was red in the window: `+` when it was red before
/// the window or a part is not known (at least this long), `not known`
/// when no part is, `-` with no streak.
fn red_for(c: &Check, since_ms: i64, now_ms: i64) -> String {
    if c.streaks.is_empty() {
        return "-".into();
    }
    let (ms, all) = c.red_ms(since_ms, now_ms);
    if !all && ms == 0 {
        return "not known".into();
    }
    let at_least = !all || !c.complete || c.streaks.iter().any(|s| s.before(since_ms));
    format!("{}{}", duration(ms), if at_least { "+" } else { "" })
}

/// One check's row.
pub(super) fn row(
    c: &Check,
    cols: &Columns,
    repos: &Repos,
    since_ms: i64,
    ctx: &Ctx<'_>,
) -> Line<'static> {
    let t = ctx.theme;
    let ell = t.icons.ellipsis;
    let (now, tone) = now_label(c.now, t);
    let now = if cols.now > 2 {
        now
    } else {
        now.chars().next().map(String::from).unwrap_or_default()
    };
    let mut spans = vec![
        Span::raw(" ".repeat(LEAD)),
        Span::styled(cell(&now, cols.now, ell), tone),
    ];
    if cols.repo > 0 {
        let repo = repos.cell(&c.repo, cols.repo - 1, ell);
        spans.push(Span::styled(format!("{repo} "), t.muted));
    }
    spans.push(Span::raw(cell(&clean(&c.name), cols.check, ell)));
    let n = c.streaks.len();
    let count = format!("{n}{}", if c.complete { "" } else { "+" });
    let tone = if n > 0 { t.body } else { t.muted };
    spans.push(Span::styled(
        format!("{}  ", right(&count, cols.red - 2, ell)),
        tone,
    ));
    spans.push(Span::styled(
        cell(&red_for(c, since_ms, ctx.now_ms), cols.red_for, ell),
        tone,
    ));
    if cols.retry > 0 {
        let (text, tone) = match c.retries {
            Some(n) => (n.to_string(), if n > 0 { t.notable } else { t.muted }),
            None => (t.icons.unknown.to_owned(), t.muted),
        };
        spans.push(Span::styled(
            format!("{}  ", right(&text, cols.retry - 2, ell)),
            tone,
        ));
    }
    if cols.fix > 0 {
        let fix = c.last_fix().map_or_else(
            || "-".to_owned(),
            |p| format!("{} · {}", point(p), age(ctx.now_ms, p.landed_at_ms)),
        );
        spans.push(Span::styled(cell(&fix, cols.fix, ell), t.muted));
    }
    Line::from(spans)
}

/// What the marks in the rows mean, under them: only the marks shown.
/// `unsettled`: landings in the window whose CI is not settled, and
/// whether that count is only of the rows read.
pub(super) fn legend(
    checks: &[Check],
    since_ms: i64,
    unsettled: (u64, bool),
    outside: Option<String>,
    t: &Theme,
) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let pad = " ".repeat(LEAD);
    if checks
        .iter()
        .any(|c| c.streaks.iter().any(|s| s.before(since_ms)))
    {
        out.push(Line::styled(
            format!("{pad}+ red before the window: at least this long"),
            t.muted,
        ));
    }
    if checks.iter().any(|c| {
        !c.complete
            || c.streaks
                .iter()
                .any(|s| s.cut || (!s.start_known && !s.before(since_ms)))
    }) {
        out.push(Line::styled(
            format!("{pad}+ at least: the stored data does not reach every landing"),
            t.muted,
        ));
    }
    if checks.iter().any(|c| c.retries.is_none()) {
        out.push(Line::styled(
            format!(
                "{pad}{} not known: ngt reads re-runs of Actions only",
                t.icons.unknown
            ),
            t.muted,
        ));
    }
    let (n, at_least) = unsettled;
    if n > 0 {
        out.push(Line::styled(
            format!(
                "{pad}{}{n} {} not settled (running, not known, cancelled) end no streak",
                if at_least { "at least " } else { "" },
                if n == 1 { "landing" } else { "landings" }
            ),
            t.muted,
        ));
    }
    if let Some(outside) = outside {
        out.push(Line::styled(
            format!("{pad}{outside} · S changes the scope"),
            t.muted,
        ));
    }
    out
}

/// A streak's time in the window, as its head says it.
fn streak_time(s: &Streak, since_ms: i64, now_ms: i64) -> String {
    match s.red_ms(since_ms, now_ms) {
        Some(ms) if s.before(since_ms) => format!("{}+", duration(ms)),
        Some(ms) => duration(ms),
        None => "not known".into(),
    }
}

/// Where a streak started and how it ended: `#16722 · fixed by
/// #16729`. Not `→`: it is East Asian Ambiguous (ADR 0005).
fn streak_words(s: &Streak, since_ms: i64) -> String {
    let from = if s.before(since_ms) {
        "red before the window".to_owned()
    } else {
        point(&s.from)
    };
    let end = match (&s.to, s.cut, s.not_current) {
        (Some((p, How::Commit)), ..) => format!("fixed by {}", point(p)),
        (Some((p, How::Retry)), ..) => format!("passed on retry at {}", point(p)),
        // #907: red from its start until it stopped running on push.
        (None, false, Some(NotCurrent::Stale)) => "stopped running on push: not known now".into(),
        // #905: a newer rollup does not name it.
        (None, false, Some(NotCurrent::NotNamed)) => "not named since: not known now".into(),
        (None, false, None) => "still red".into(),
        (None, true, _) => "end not known".into(),
    };
    format!("{from} · {end}")
}

/// What lies inside a streak: its red landings, where it started when
/// that is not known, and the landings that settled nothing.
fn streak_facts(s: &Streak, since_ms: i64) -> Vec<String> {
    let mut out = vec![format!("{} red", s.red)];
    if !s.start_known && !s.before(since_ms) {
        out.push("start not known".into());
    }
    let named: Vec<String> = s
        .skipped
        .iter()
        .filter(|(_, why)| *why != Skip::NoRun)
        .take(SKIPPED_SHOWN)
        .map(|(p, why)| {
            let why = match why {
                Skip::Cancelled => "cancelled",
                Skip::NotSettled => "not settled",
                Skip::NotNamed => "not named",
                Skip::NoRun => "no run",
            };
            format!("{} {why}, skipped", point(p))
        })
        .collect();
    let listed = s.skipped.iter().filter(|(_, w)| *w != Skip::NoRun).count();
    out.extend(named);
    if listed > SKIPPED_SHOWN {
        out.push(format!("{} more skipped", listed - SKIPPED_SHOWN));
    }
    let no_run = s.skipped.iter().filter(|(_, w)| *w == Skip::NoRun).count();
    if no_run > 0 {
        out.push(format!("{no_run} without a run, skipped"));
    }
    out
}

/// What kind of check, and where its results come from.
fn kind(c: &Check) -> &'static str {
    if c.actions {
        "Actions · newest run per commit"
    } else {
        "other CI · GitHub's rollup per commit"
    }
}

/// Where a check stands now, with since when: `✓ green since #16729, 4h
/// ago`.
fn now_spans(c: &Check, ctx: &Ctx<'_>) -> Vec<Span<'static>> {
    let t = ctx.theme;
    let (now, tone) = now_label(c.now, t);
    let mut spans = vec![Span::styled(now, tone)];
    match (&c.since, c.now) {
        (_, Now::NotKnown) => {}
        (Some(p), _) => spans.push(Span::styled(
            format!(
                " since {}, {} ago",
                point(p),
                age(ctx.now_ms, p.landed_at_ms)
            ),
            t.muted,
        )),
        (None, _) => spans.push(Span::styled(" · since when is not known", t.muted)),
    }
    spans
}

/// The window's sum: `red 2 times · 1h 53m in all`.
fn window_words(c: &Check, since_ms: i64, now_ms: i64) -> String {
    let n = c.streaks.len();
    if n == 0 {
        return if c.complete {
            "no red streak".into()
        } else {
            "no red streak read".into()
        };
    }
    let times = if n == 1 { "once" } else { "times" };
    let count = if n == 1 {
        "red once".to_owned()
    } else {
        format!("red {n} {times}")
    };
    format!("{count} · {} in all", red_for(c, since_ms, now_ms))
}

fn retry_words(c: &Check, t: &Theme) -> String {
    match c.retries {
        Some(n) => format!("retry {n}"),
        None => format!(
            "retry {} · ngt reads re-runs of Actions only",
            t.icons.unknown
        ),
    }
}

/// The preview's top block for a check: where it stands, the window's
/// sum, and each streak, newest first.
pub(super) fn preview_top(c: &Check, since_ms: i64, ctx: &Ctx<'_>, widths: Cols) -> Top {
    let t = ctx.theme;
    let cols = widths.fact;
    let mut lines = padded(&Line::styled(kind(c), t.muted), widths.whole);
    lines.push(Line::raw(""));
    lines.extend(fact("Now", now_spans(c, ctx), cols, t));
    lines.extend(fact(
        "Window",
        vec![Span::raw(window_words(c, since_ms, ctx.now_ms))],
        cols,
        t,
    ));
    lines.extend(fact(
        "",
        vec![Span::styled(retry_words(c, t), t.muted)],
        cols,
        t,
    ));
    let times: Vec<String> = c
        .streaks
        .iter()
        .map(|s| streak_time(s, since_ms, ctx.now_ms))
        .collect();
    let w = times.iter().map(|t| width(t)).max().unwrap_or(0);
    for (s, time) in c.streaks.iter().zip(times) {
        lines.push(Line::raw(""));
        lines.extend(padded(
            &Line::from(vec![
                Span::styled(format!("{} ", t.icons.bad), t.alert),
                Span::raw(format!("{time:<w$}  ")),
                Span::raw(streak_words(s, since_ms)),
            ]),
            cols,
        ));
        let indent = " ".repeat(width(t.icons.bad) + 1 + w + 2);
        for words in streak_facts(s, since_ms) {
            lines.extend(padded(
                &Line::styled(format!("{indent}{words}"), t.muted),
                cols,
            ));
        }
    }
    Top {
        title: Some(format!("{} · {}", clean(&c.repo), clean(&c.name))),
        lines,
        size: None,
        size_later: false,
    }
}

/// The detail below the rows for a check, when the preview does not
/// show: where it stands, then one line per streak.
pub(super) fn footer(c: &Check, since_ms: i64, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
    let t = ctx.theme;
    let mut head = vec![Span::styled(
        format!(
            " {} · {} · {} · ",
            clean(&c.repo),
            clean(&c.name),
            if c.actions { "Actions" } else { "other CI" }
        ),
        t.muted,
    )];
    head.extend(now_spans(c, ctx));
    let mut out = vec![Line::from(head)];
    let shown = &c.streaks[..c.streaks.len().min(STREAKS_SHOWN)];
    let times: Vec<String> = shown
        .iter()
        .map(|s| streak_time(s, since_ms, ctx.now_ms))
        .collect();
    let w = times.iter().map(|t| width(t)).max().unwrap_or(0);
    for (s, time) in shown.iter().zip(times) {
        out.push(Line::from(vec![
            Span::styled(format!(" {} ", t.icons.bad), t.alert),
            Span::raw(format!("{time:<w$}  {}", streak_words(s, since_ms))),
            Span::styled(
                format!(" · {}", streak_facts(s, since_ms).join(", ")),
                t.muted,
            ),
        ]));
    }
    if c.streaks.len() > STREAKS_SHOWN {
        out.push(Line::styled(
            format!(" and {} more streaks", c.streaks.len() - STREAKS_SHOWN),
            t.muted,
        ));
    }
    if c.streaks.is_empty() {
        out.push(Line::styled(
            format!(
                " {} · {}",
                window_words(c, since_ms, ctx.now_ms),
                retry_words(c, t)
            ),
            t.muted,
        ));
    }
    out
}

/// The `/` filter that lists a check's landings: its name whole, and
/// its repo unless the feed reads one. `None`: the name cannot be
/// written as a filter word.
pub(super) fn landings_filter(c: &Check, one_repo: bool) -> Option<String> {
    use ngt_core::filter::{facet_word, writable};
    if !writable(&c.name) {
        return None;
    }
    let check = facet_word("check", &c.name);
    Some(if one_repo {
        check
    } else {
        format!("{} {check}", facet_word("repo", &c.repo))
    })
}
