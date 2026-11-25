//! One form each for what a view says beside or in place of its rows
//! (NEX-441, doc 73 rule 10): loading, empty, no match, failed, held and
//! stale. A view gives the words; the indent, the tone, the key hints and
//! the order are here.

use ngt_core::cache::SyncStatus;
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

/// The rows are on their way: the words and the place of every wait.
pub fn loading(what: &str, t: &Theme) -> Line<'static> {
    Line::styled(super::status::reading(what, t.icons.ellipsis), t.muted)
}

/// A read failed: why, under the header that says that it failed.
pub fn failed(why: &str, t: &Theme) -> Line<'static> {
    Line::styled(format!(" {} {}", t.icons.bad, clean(why)), t.alert)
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

/// The view cannot be read at all.
pub fn banner(text: &str, t: &Theme) -> Line<'static> {
    Line::styled(
        format!(" {} {text} ", t.icons.bad),
        t.surface.patch(t.alert),
    )
    .style(t.surface)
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
    /// Why nothing can be read, and what helps.
    pub blocked: Option<&'a (String, Option<String>)>,
    /// A read runs.
    pub reading: bool,
    pub stale: bool,
    pub host: &'a str,
}

impl NoRows<'_> {
    /// Never "none" without a good sync. A failed sync's reason is in the
    /// banner over it, so it is not said again; a key that a rate limit
    /// holds is not offered.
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
        let retry = ("r", "retries");
        let now = ("r", "syncs now");
        if self.sync.is_none()
            && let Some((why, hint)) = self.blocked
        {
            let mut out = vec![says(&format!("Could not read “{name}”: {why}"), &[], t)];
            out.extend(hint.as_ref().map(|h| says(h, &[], t)));
            return out;
        }
        let Some(at) = read_at else {
            return vec![match (failed, self.reading) {
                (_, true) => loading(&format!("from {}", self.host), t),
                (true, false) => line("Not read yet · the last sync failed".into(), retry),
                (false, false) => line("Not read yet".into(), now),
            }];
        };
        let as_of = format!("No {what} in “{name}” as of {}", ago(now_ms, at));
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
        vec![if self.blocked.is_some() || self.stale {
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
fn wrap(line: &Line<'static>, cols: usize) -> Vec<Line<'static>> {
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
