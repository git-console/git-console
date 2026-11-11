//! Tabs over a view's rows (NEX-286): landed's quick filters and
//! `:next`'s queues draw through this one helper, so they look the same.

use super::text::width;
use crate::theme::Theme;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// One tab: its name, how many rows it shows, and the tone of that count
/// while the tab is not on screen.
pub struct Tab<'a> {
    pub name: &'a str,
    pub count: String,
    pub tone: Style,
}

/// The tabs, numbered from 1, as the PR list's sections: the one on
/// screen (`on`) underlined with its count in the accent (in brackets
/// without colour); the others a faint number, a muted name and the
/// count in its tone. When the tabs do not fit in `cols`, the names of
/// the others give way one at a time, from the right (NEX-340), so the
/// nearest keep their words. `more` (each part starts with ` · `) follows the
/// tabs, and a rule fills the rest of the line when it has room.
pub fn line(
    t: &Theme,
    tabs: &[Tab<'_>],
    on: usize,
    more: Vec<Span<'static>>,
    cols: usize,
) -> Line<'static> {
    let mut used = tabs
        .iter()
        .map(|tab| 2 + width(tab.name) + 1 + width(&tab.count) + 3)
        .sum::<usize>()
        + 2;
    let mut named = vec![true; tabs.len()];
    for i in (0..tabs.len()).rev() {
        if used <= cols {
            break;
        }
        if i != on {
            named[i] = false;
            used -= width(tabs[i].name) + 1;
        }
    }
    let mut spans = vec![Span::raw(" ")];
    for (i, tab) in tabs.iter().enumerate() {
        let (name, n) = (tab.name, &tab.count);
        if i == on && t.has_colour() {
            spans.push(Span::styled(
                format!("{} {name}", i + 1),
                t.body.add_modifier(Modifier::UNDERLINED),
            ));
            spans.push(Span::styled(format!(" {n}"), t.accent));
            spans.push(Span::raw("   "));
        } else if i == on {
            spans.push(Span::styled(format!("[{} {name} {n}]", i + 1), t.body));
            spans.push(Span::raw("  "));
        } else {
            spans.push(Span::styled(format!("{} ", i + 1), t.faint));
            if named[i] {
                spans.push(Span::styled(format!("{name} "), t.muted));
            }
            spans.push(Span::styled(n.clone(), tab.tone));
            spans.push(Span::raw("   "));
        }
    }
    // `more` brings its own ` · `: no gap before it, and one before the
    // rule, as after the last tab.
    let gap = if more.is_empty() {
        ""
    } else {
        spans.pop();
        spans.extend(more);
        "   "
    };
    let used: usize = spans.iter().map(|s| width(&s.content)).sum::<usize>() + gap.len();
    if used + 1 < cols {
        if !gap.is_empty() {
            spans.push(Span::raw(gap));
        }
        spans.push(Span::styled(t.icons.rule.repeat(cols - used - 1), t.rule));
    }
    Line::from(spans)
}
