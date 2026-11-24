//! Shared layout and line-count columns for the change feeds.

use super::text::right;
use crate::format::compact;
use crate::theme::Theme;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use ngt_core::cache::Size;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

/// A local day as the feeds' day heads name it: `Today`, `Yesterday`,
/// `Tue 22 Sep`; the year too when it is not this year's.
pub fn day(d: Date, now_ms: i64, tz: &TimeZone) -> String {
    let today = local(now_ms, tz).map(|z| z.date());
    match today {
        Some(t) if t == d => "Today".into(),
        Some(t) if t.yesterday().ok() == Some(d) => "Yesterday".into(),
        Some(t) if t.year() != d.year() => d.strftime("%a %-d %b %Y").to_string(),
        _ => d.strftime("%a %-d %b").to_string(),
    }
}

/// When the selected row happened, in the words of its day head
/// (`Today 11:51`, the landed mockup): it names the day even when the
/// head has scrolled away. Landed and activity say it the same way.
pub fn when(ms: i64, now_ms: i64, tz: &TimeZone) -> String {
    local(ms, tz).map_or_else(
        || "date unknown".into(),
        |z| format!("{} {}", day(z.date(), now_ms, tz), z.strftime("%H:%M")),
    )
}

fn local(ms: i64, tz: &TimeZone) -> Option<jiff::Zoned> {
    jiff::Timestamp::from_millisecond(ms)
        .ok()
        .map(|t| t.to_zoned(tz.clone()))
}

/// A view's header lines, each wrapped inside the view (coverage and
/// failure notes, tabs; NEX-262). Leave room for rows.
pub fn header_lines(frame: &mut Frame, area: Rect, head: Vec<Line<'static>>, t: &Theme) -> Rect {
    let cols = usize::from(area.width.max(1));
    let mut lines: Vec<_> = head
        .iter()
        .flat_map(|l| super::text::wrap_indented(l, cols))
        .collect();
    let limit = usize::from((area.height / 3).max(1));
    if lines.len() > limit {
        lines.truncate(limit);
        lines[limit - 1] = Line::styled(
            super::text::fit(" More feed notes do not fit here", cols, t.icons.ellipsis),
            t.warn,
        );
    }
    let [head, body] =
        Layout::vertical([Constraint::Length(lines.len() as u16), Constraint::Fill(1)]).areas(area);
    frame.render_widget(Paragraph::new(lines), head);
    body
}

pub const SIZE_W: usize = 12;

/// The detail's PR size: `PR +8 −5 · 2 files`. `later`: the PR's size
/// at a later head than the event's, `PR later +8 −5 · 2 files`
/// (founder report 2026-11-06): the newest size read, not a live one.
pub fn size_detail(size: Size, later: bool, t: &Theme) -> String {
    let files = if size.changed_files == 1 {
        "file"
    } else {
        "files"
    };
    let later = if later { "later " } else { "" };
    format!(
        "PR {later}+{} {}{} · {} {files}",
        size.additions, t.icons.minus, size.deletions, size.changed_files
    )
}

/// The SIZE cell. `later`: the PR's size at a later head than the row's,
/// muted, as it is not the size at this row (founder report 2026-11-06).
pub fn size(size: Option<Size>, later: bool, t: &Theme) -> Vec<Span<'static>> {
    let (added, removed) = if later {
        (t.muted, t.muted)
    } else {
        (t.added, t.removed)
    };
    match size {
        Some(s) => vec![
            Span::styled(
                right(&format!("+{}", compact(s.additions)), 6, t.icons.ellipsis),
                added,
            ),
            Span::raw(" "),
            Span::styled(
                right(
                    &format!("{}{}", t.icons.minus, compact(s.deletions)),
                    5,
                    t.icons.ellipsis,
                ),
                removed,
            ),
        ],
        None => vec![Span::styled(right("?", SIZE_W, t.icons.ellipsis), t.muted)],
    }
}

/// What an empty feed knows of its repos (NEX-337).
pub(crate) struct Unread<'a> {
    /// The repo the feed asks for by name, if one, and why it is not read.
    pub repo: Option<&'a str>,
    pub asked: ngt_core::events::RepoAsked,
    /// Repos the feed covers that were tried, and those that wait for
    /// their first read.
    pub repos: u64,
    pub unsynced: u64,
    /// The scope hides this many repos (NEX-321).
    pub outside: u64,
    /// The feed's first line when it covers no repo (`No events yet.`),
    /// and what the first reads bring after each repo's newest events.
    pub nothing: &'static str,
    pub then: &'static str,
}

/// A feed with no row in its window: why, in one form (doc 73). `quiet`
/// and its keys: nothing happened there.
pub(crate) fn empty(
    u: &Unread<'_>,
    partial: Option<&str>,
    quiet: String,
    hints: &[super::form::Hint],
    scope: &ngt_core::scope::Active,
    t: &crate::theme::Theme,
) -> Vec<Line<'static>> {
    use super::form;
    let all = u.repos + u.unsynced == 0;
    let (lines, hints) = match (unread(u), partial) {
        (Some(lines), _) => (lines, &[][..]),
        (None, Some(why)) => (vec![why.to_owned()], &[][..]),
        (None, None) => (vec![quiet], hints),
    };
    if let Some(text) = super::empty_in_scope(&lines[0], scope, u.outside, all) {
        let mut keys = hints.to_vec();
        keys.push(form::SCOPE);
        return vec![form::says(&text, &keys, t)];
    }
    let last = lines.len() - 1;
    (lines.iter().enumerate())
        .map(|(i, l)| form::says(l, if i == last { hints } else { &[] }, t))
        .collect()
}

/// An empty feed's lines while repos are not read (NEX-337): a repo
/// asked for that ngt does not read, and how to add it; repos that wait
/// for their first read, and what ngt reads first. `None`: every repo
/// was tried; the view says why the window is empty.
fn unread(u: &Unread<'_>) -> Option<Vec<String>> {
    use ngt_core::events::RepoAsked;
    use ngt_core::text::clean;
    Some(match (u.repo, u.asked) {
        (Some(r), RepoAsked::NotRead) => vec![
            format!("ngt does not read {}.", clean(r)),
            "To read it, add it to [changes] repos in the config.".to_owned(),
        ],
        (Some(r), RepoAsked::Queued) => vec![format!(
            "{} is in [changes] repos: the next sync reads it.",
            clean(r)
        )],
        (Some(r), RepoAsked::NotFound) => vec![
            format!(
                "GitHub did not find {}, or this account cannot see it.",
                clean(r)
            ),
            "Check its name in [changes] repos in the config.".to_owned(),
        ],
        _ if u.repos + u.unsynced == 0 => vec![
            u.nothing.to_owned(),
            "ngt reads the repos of your sections, of :next and of [changes] repos.".to_owned(),
        ],
        _ if u.repos == 0 => vec![
            format!(
                "Nothing read yet: {} {}.",
                plural(u.unsynced, "repo", "repos"),
                if u.unsynced == 1 { "waits" } else { "wait" }
            ),
            format!(
                "ngt reads the newest events of each repo first, {}.",
                u.then
            ),
        ],
        _ if u.unsynced > 0 => vec![format!(
            "Nothing stored for this window yet: {} of {} repos {} to be read.",
            u.unsynced,
            u.repos + u.unsynced,
            if u.unsynced == 1 { "waits" } else { "wait" }
        )],
        _ => return None,
    })
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-286: the detail says when in its day head's words, and keeps
    /// the year for data from another year.
    #[test]
    fn when_names_the_day_as_its_head() {
        let tz = TimeZone::fixed(jiff::tz::offset(2));
        let now = 1_790_244_672_000; // 2026-09-24T10:11:12Z, 12:11 at +2
        let hour = 3_600_000;
        assert_eq!(when(now, now, &tz), "Today 12:11");
        assert_eq!(when(now - 24 * hour, now, &tz), "Yesterday 12:11");
        assert_eq!(when(now - 48 * hour, now, &tz), "Tue 22 Sep 12:11");
        assert_eq!(
            when(now - 365 * 24 * hour, now, &tz),
            "Wed 24 Sep 2025 12:11"
        );
    }

    /// The day words follow the user's zone, not UTC: at 23:30 UTC it is
    /// 01:30 the next day at +2, so 22:30 UTC is today there and 21:30
    /// UTC (the same UTC day as now) is yesterday.
    #[test]
    fn the_day_follows_the_local_zone() {
        let tz = TimeZone::fixed(jiff::tz::offset(2));
        let midnight = 1_790_208_000_000; // 2026-09-24T00:00Z
        let now = midnight + 23 * 3_600_000 + 30 * 60_000; // 23:30Z
        assert_eq!(when(now, now, &tz), "Today 01:30");
        assert_eq!(when(now - 3_600_000, now, &tz), "Today 00:30");
        assert_eq!(when(now - 2 * 3_600_000, now, &tz), "Yesterday 23:30");
        assert_eq!(when(now - 26 * 3_600_000, now, &tz), "Wed 23 Sep 23:30");
    }
}
