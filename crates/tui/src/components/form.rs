//! One form each for what a view says beside or in place of its rows
//! (NEX-441, doc 73 rule 10): loading, empty, no match, failed, held and
//! stale. A view gives the words; the indent, the tone, the key hints and
//! the order are here.

use gic_core::ErrorCode;
use gic_core::cache::SyncStatus;
use gic_core::session::Update;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::text::{clean, line_width, span_width};
use crate::format::ago;
use crate::theme::Theme;

/// A key and what it does there: `esc clears the filter`.
pub type Hint = (&'static str, &'static str);

/// Between the text and its keys.
const SEP: &str = " · ";

/// Characters of a filter that `:search` is offered for at most: the line
/// then fits 80 columns.
const SEARCH_MAX: usize = 12;

/// The key after a failure.
pub const RETRY: Hint = ("r", "retries");

/// The scope's key, where the scope hides rows.
pub const SCOPE: Hint = ("S", "changes the scope");

/// A line in place of rows: what is so, then the keys that help.
pub fn says(text: &str, hints: &[(&'static str, &str)], t: &Theme) -> Line<'static> {
    let mut spans = vec![Span::styled(format!("   {}", clean(text)), t.muted)];
    for (key, does) in hints {
        spans.push(Span::styled(SEP, t.muted));
        spans.push(Span::styled(*key, t.key));
        spans.push(Span::styled(format!(" {does}"), t.muted));
    }
    Line::from(spans)
}

/// Rows are there, and `/` hides all of them. `within` names the scope.
pub fn no_match(what: &str, query: &str, within: &str, more: &[Hint], t: &Theme) -> Line<'static> {
    let mut hints = vec![("esc", "clears the filter")];
    hints.extend(more);
    says(&format!("No {what} matches /{query}{within}"), &hints, t)
}

/// `no_match` in a view of what the cache holds: `/` looks at its own
/// rows only, so a plain word that none of them has gets the command that
/// looks everywhere. A filter term (`author:`) means nothing to it.
pub fn no_match_here(
    what: &str,
    query: &str,
    within: &str,
    more: &[Hint],
    t: &Theme,
) -> Line<'static> {
    let mut line = no_match(what, query, within, more, t);
    let word = query.trim();
    let plain = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '_' | '.' | '/');
    if !word.is_empty() && word.chars().count() <= SEARCH_MAX && word.chars().all(plain) {
        line.spans.extend([
            Span::styled(SEP, t.muted),
            Span::styled(format!(":search {word}"), t.key),
            Span::styled(" looks everywhere", t.muted),
        ]);
    }
    line
}

/// The rows are on their way: the words and the place of every wait.
pub fn loading(what: &str, t: &Theme) -> Line<'static> {
    Line::styled(super::status::reading(what, t.icons.ellipsis), t.muted)
}

/// A view that has nothing yet: the wait's words, or, while nothing can
/// be read, that nothing was and the key that connects again (#774). As
/// quiet as the wait: an answer from the cache comes first.
pub fn waiting(wait: &super::status::Wait, what: &str, ctx: &super::Ctx<'_>) -> Line<'static> {
    let t = ctx.theme;
    let label = wait.label(what, t.icons.ellipsis, ctx.now_ms);
    match ctx.blocked {
        Some(blocked) if !label.is_empty() => blocked.not_read(t),
        _ => Line::styled(label, t.muted),
    }
}

/// `waiting` for a part of a view that has more: the key is at another.
pub fn waiting_part(wait: &super::status::Wait, what: &str, ctx: &super::Ctx<'_>) -> String {
    let label = wait.label(what, ctx.theme.icons.ellipsis, ctx.now_ms);
    if ctx.blocked.is_some() && !label.is_empty() {
        return " Not read yet".to_owned();
    }
    label
}

/// A read failed: why, under the header that says that it failed.
pub fn failed(why: &str, t: &Theme) -> Line<'static> {
    Line::styled(format!(" {} {}", t.icons.bad, clean(why)), t.alert)
}

/// `failed`, then the keys that help, as `says` gives them.
pub fn failed_keys(why: &str, hints: &[Hint], t: &Theme) -> Line<'static> {
    let mut line = failed(why, t);
    for (key, does) in hints {
        line.spans.push(Span::styled(SEP, t.alert));
        line.spans.push(Span::styled(*key, t.key));
        line.spans.push(Span::styled(format!(" {does}"), t.alert));
    }
    line
}

/// A fact that needs care, in the place of rows: `says` in the warn tone.
pub fn warns(text: &str, t: &Theme) -> Line<'static> {
    Line::styled(format!("   {}", clean(text)), t.warn)
}

/// The last sync failed: when, why and when the next one can be.
pub fn sync_failed(s: &SyncStatus, now_ms: i64, t: &Theme) -> Option<String> {
    let err = s.last_error.as_ref()?;
    let mut why = format!(
        " {} sync failed {}: {}",
        t.icons.error,
        ago(now_ms, s.last_attempt_at_ms),
        clean(&err.message)
    );
    if let Some(at) = s.next_allowed_at_ms.filter(|at| *at > now_ms) {
        why.push_str(&format!(
            " · next try in {}",
            super::pr_list::wait(now_ms, at)
        ));
    }
    Some(why)
}

/// `sync_failed` over the rows, which are from the last good sync.
pub fn sync_banner(s: &SyncStatus, now_ms: i64, t: &Theme) -> Option<Line<'static>> {
    let on = |style: Style| t.surface.patch(style);
    let mut spans = vec![Span::styled(sync_failed(s, now_ms, t)?, on(t.warn))];
    if let Some(at) = s.last_synced_at_ms {
        spans.push(Span::styled(
            format!(" · showing data from {} ", ago(now_ms, at)),
            on(t.body),
        ));
    }
    Some(Line::from(spans).style(t.surface))
}

/// Why the session sent `Update::Blocked`, and what helps (NEX-224).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    code: &'static str,
    why: String,
    hint: Option<String>,
    cache_read: bool,
}

impl Blocked {
    pub fn of(event: &Update) -> Option<Self> {
        let Update::Blocked {
            code,
            message,
            remediation,
            cache_read,
        } = event
        else {
            return None;
        };
        Some(Self {
            code,
            why: message.clone(),
            hint: remediation.clone(),
            cache_read: *cache_read,
        })
    }

    /// The list's read of the cache failed, not the connection: another
    /// view's read can work.
    pub fn is_read(&self) -> bool {
        self.cache_read
    }

    /// The header's words.
    pub fn header(&self) -> &'static str {
        if self.is_read() {
            super::status::READ_FAILED
        } else {
            super::status::NOT_CONNECTED
        }
    }

    /// The key that tries again. The session connects by itself after a
    /// rate limit, and `r` waits for it too.
    pub fn keys(&self) -> &'static [Hint] {
        if self.code == ErrorCode::RateLimited.as_str() {
            &[]
        } else {
            &[RETRY]
        }
    }

    /// Nothing was read, and nothing can be now; the banner says why.
    /// Without a token that works, the demo still does: say so to who
    /// starts here.
    pub fn not_read(&self, t: &Theme) -> Line<'static> {
        let mut hints = self.keys().to_vec();
        if self.code == ErrorCode::Auth.as_str() {
            hints.push(("gic demo", "needs no token"));
        }
        says("Not read yet", &hints, t)
    }

    /// The banner: the one place that says the cause and what helps. With
    /// no rows under it, it shows whole, in at most half of `area`. Over
    /// rows it takes at most `OVER_ROWS` lines. If it needs more, the cause
    /// has the first one, so what helps is always on screen.
    pub fn lines(&self, over_rows: bool, area: Rect, t: &Theme) -> Vec<Line<'static>> {
        let cols = usize::from(area.width.max(1));
        let most = match over_rows {
            true => OVER_ROWS,
            false => usize::from(area.height / 2).max(OVER_ROWS),
        };
        let why = clean(&self.why);
        let text = |why: &str| match &self.hint {
            Some(h) => format!("{why} · {}", clean(h)),
            None => why.to_owned(),
        };
        let rows = wrapped(&banner(&text(&why), t), cols);
        if rows.len() <= most {
            return rows;
        }
        let Some(hint) = &self.hint else {
            return cut(rows, most, cols, t);
        };
        // The mark and a space at each end.
        let room = cols.saturating_sub(3 + super::text::width(t.icons.bad));
        let why = super::text::fit(&why, room, t.icons.ellipsis);
        let mut out = wrapped(&banner(why.trim_end(), t), cols);
        let hint = Line::styled(format!("   {}", clean(hint)), t.surface.patch(t.alert));
        out.extend(wrapped(&hint.style(t.surface), cols));
        cut(out, most, cols, t)
    }
}

/// The most lines a banner takes over rows.
const OVER_ROWS: usize = 3;

/// `line` in rows of `cols`, each in its line's style.
fn wrapped(line: &Line<'static>, cols: usize) -> Vec<Line<'static>> {
    (super::text::wrap_indented(line, cols).into_iter())
        .map(|row| row.style(line.style))
        .collect()
}

/// The first `most` of `rows`; the last one says that more follows.
fn cut(mut rows: Vec<Line<'static>>, most: usize, cols: usize, t: &Theme) -> Vec<Line<'static>> {
    let more = rows.len() > most;
    rows.truncate(most);
    if more && let Some(last) = rows.last_mut() {
        let style = last.style;
        let mark = format!(" {}", t.icons.ellipsis);
        let room = cols.saturating_sub(super::text::width(&mark));
        let text: String = last.spans.iter().map(|s| s.content.as_ref()).collect();
        let text = super::text::fit(&text, room.min(super::text::width(&text)), "");
        *last = Line::styled(format!("{text}{mark}"), t.surface.patch(t.alert)).style(style);
    }
    rows
}

/// A banner's rows. Over rows it takes one line; with none under it, it
/// shows whole, in as many lines as it needs (NEX-224).
pub fn banner_lines(
    banner: Option<Line<'static>>,
    over_rows: bool,
    cols: u16,
) -> Vec<Line<'static>> {
    match banner {
        None => Vec::new(),
        Some(line) if over_rows => vec![line],
        Some(line) => wrapped(&line, usize::from(cols.max(1))),
    }
}

/// The view cannot be read at all.
pub fn banner(text: &str, t: &Theme) -> Line<'static> {
    Line::styled(
        format!(" {} {text} ", t.icons.bad),
        t.surface.patch(t.alert),
    )
    .style(t.surface)
}

/// A pane's facts are not in this account's cache: what helps, in the
/// keys' tone (the preview, the issues view's pane).
pub fn pane_missing(hint: Hint, cols: usize, t: &Theme) -> Vec<Line<'static>> {
    missing("Not in this account's cache", hint, cols, t)
}

/// `pane_missing` with the view's own words: the PR view and the issue
/// view say what is not there, and what helps.
pub fn missing(words: &str, hint: Hint, cols: usize, t: &Theme) -> Vec<Line<'static>> {
    let line = Line::from(vec![
        Span::styled(clean(words), t.warn),
        Span::styled(SEP, t.warn),
        Span::styled(hint.0, t.key),
        Span::styled(format!(" {}", hint.1), t.warn),
    ]);
    super::preview::padded(&line, cols)
}

/// A pane's read failed: what it could not read, and why.
pub fn pane_failed(what: &str, why: &str, cols: usize, t: &Theme) -> Vec<Line<'static>> {
    let text = format!("{} cannot read {what}: {}", t.icons.bad, clean(why));
    super::preview::padded(&Line::styled(text, t.alert), cols)
}

/// A rate limit holds the next sync.
pub fn held(until_ms: i64, now_ms: i64) -> String {
    format!(
        "rate limited: next sync in {}",
        super::pr_list::wait(now_ms, until_ms)
    )
}

/// A list of one search with no rows.
pub struct NoRows<'a> {
    /// One of its rows (`PR`), and the search's name.
    pub what: &'a str,
    pub name: &'a str,
    pub sync: Option<&'a SyncStatus>,
    /// Nothing can be read: the banner says why, and what helps.
    pub blocked: Option<&'a Blocked>,
    /// A read runs.
    pub reading: bool,
    pub stale: bool,
    pub host: &'a str,
}

impl NoRows<'_> {
    /// Never "none" without a good sync. Why a sync failed, or why nothing
    /// can be read, is in the banner over it, so it is not said again; a
    /// key that a rate limit holds is not offered.
    pub fn lines(&self, now_ms: i64, t: &Theme) -> Vec<Line<'static>> {
        let Self { what, name, .. } = self;
        let read_at = self.sync.and_then(|s| s.last_synced_at_ms);
        let failed = self.sync.is_some_and(|s| s.last_error.is_some());
        let wait = self
            .sync
            .and_then(|s| s.next_allowed_at_ms)
            .filter(|at| *at > now_ms);
        // Said here once: the row under the list leaves it out.
        let wait = wait.map(|at| (!failed).then(|| held(at, now_ms)));
        let line = |text: String, key: Hint| match &wait {
            Some(Some(held)) => says(&format!("{text} · {held}"), &[], t),
            Some(None) => says(&text, &[], t),
            None => says(&text, &[key], t),
        };
        let retry = RETRY;
        let now = ("r", "syncs now");
        // First: no read runs, and the last sync's wait is not what holds
        // the next one.
        if let Some(blocked) = self.blocked
            && read_at.is_none()
        {
            return vec![blocked.not_read(t)];
        }
        let Some(at) = read_at else {
            return vec![match (failed, self.reading) {
                (_, true) => loading(&format!("from {}", self.host), t),
                (true, false) => line("Not read yet · the last sync failed".into(), retry),
                (false, false) => line("Not read yet".into(), now),
            }];
        };
        let as_of = format!("No {what} in “{name}” as of {}", ago(now_ms, at));
        if let Some(blocked) = self.blocked {
            let text = format!("{as_of} · this may be out of date");
            return vec![says(&text, blocked.keys(), t)];
        }
        if failed {
            return vec![line(format!("{as_of} · the last sync failed"), retry)];
        }
        if let Some(h) = self.sync.and_then(|s| s.hidden.as_ref()) {
            let are = if h.count == 1 { "is" } else { "are" };
            let n = h.count;
            return vec![
                says(
                    &format!("No {what} that you can see: {n} {are} hidden from this token"),
                    &[],
                    t,
                ),
                says(&format!("Why: {}", h.why), &[], t),
                says(&h.hint, &[], t),
            ];
        }
        vec![if self.stale {
            line(format!("{as_of} · this may be out of date"), now)
        } else {
            line(as_of, now)
        }]
    }
}

/// The lines in place of the rows: a long one goes on under its indent,
/// and a key stays with what it does.
pub fn draw(frame: &mut Frame, area: Rect, lines: Vec<Line<'static>>) {
    let cols = usize::from(area.width.max(1));
    let lines: Vec<Line<'static>> = (lines.iter()).flat_map(|l| wrap(l, cols)).collect();
    frame.render_widget(Paragraph::new(lines), area);
}

/// `line` in rows of `cols`: broken between its keys, else between words.
pub fn wrap(line: &Line<'static>, cols: usize) -> Vec<Line<'static>> {
    if line_width(line) <= cols {
        return vec![line.clone()];
    }
    // What stays together: the text, and each key with what it does.
    let mut units: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    for span in &line.spans {
        if span.content == SEP {
            units.push(Vec::new());
        } else if let Some(unit) = units.last_mut() {
            unit.push(span.clone());
        }
    }
    let sep = Span::styled(SEP, line.spans.first().map_or_else(Style::new, |s| s.style));
    let indent = Span::raw("   ");
    let mut rows: Vec<Vec<Span<'static>>> = vec![units.remove(0)];
    for unit in units {
        let used = rows.last().map_or(0, |r| r.iter().map(span_width).sum());
        let wide: usize = unit.iter().map(span_width).sum();
        match rows.last_mut() {
            Some(row) if used + span_width(&sep) + wide <= cols => {
                row.push(sep.clone());
                row.extend(unit);
            }
            _ => rows.push(std::iter::once(indent.clone()).chain(unit).collect()),
        }
    }
    (rows.into_iter())
        .flat_map(|r| super::text::wrap_indented(&Line::from(r).style(line.style), cols))
        .collect()
}
