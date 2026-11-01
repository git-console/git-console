//! Shared layout and line-count columns for the change feeds.

use super::text::right;
use crate::format::compact;
use crate::theme::Theme;
use ngt_core::cache::Size;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

/// The selected row always names its local date, even when its day
/// heading has scrolled away. Keep the year for older retained data.
pub fn date(ms: i64, tz: &jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .ok()
        .map(|t| {
            t.to_zoned(tz.clone())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "date unknown".into())
}

/// Wrap coverage and failure notes inside the view. Leave room for rows.
pub fn header(
    frame: &mut Frame,
    area: Rect,
    summary: Line<'static>,
    notes: Option<Line<'static>>,
    t: &Theme,
) -> Rect {
    header_lines(
        frame,
        area,
        std::iter::once(summary).chain(notes).collect(),
        t,
    )
}

/// `header` with any number of lines, each wrapped (NEX-262).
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

pub fn size_detail(size: Size, t: &Theme) -> String {
    let files = if size.changed_files == 1 {
        "file"
    } else {
        "files"
    };
    format!(
        "PR +{} {}{} · {} {files}",
        size.additions, t.icons.minus, size.deletions, size.changed_files
    )
}

pub fn size(size: Option<Size>, t: &Theme) -> Vec<Span<'static>> {
    match size {
        Some(s) => vec![
            Span::styled(
                right(&format!("+{}", compact(s.additions)), 6, t.icons.ellipsis),
                t.added,
            ),
            Span::raw(" "),
            Span::styled(
                right(
                    &format!("{}{}", t.icons.minus, compact(s.deletions)),
                    5,
                    t.icons.ellipsis,
                ),
                t.removed,
            ),
        ],
        None => vec![Span::styled(right("?", SIZE_W, t.icons.ellipsis), t.muted)],
    }
}
