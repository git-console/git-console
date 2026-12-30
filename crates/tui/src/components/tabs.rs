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
    /// The count is short of the whole (the PR list's incomplete read,
    /// NEX-405): its tone holds on screen too, not the accent.
    pub short: bool,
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
    let (mut spans, _) = self::spans(t, tabs, on, cols);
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

/// How much of the tabs `spans` could show in its width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// The tab on screen lost its name, or the tabs show nothing.
    Cut,
    /// The other tabs lost their counts.
    Short,
    /// Every count shows.
    Whole,
}

/// How much of another tab shows, from all of it down to none.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Shows {
    /// In an elided run (`⋯`), with its neighbours.
    Nothing,
    Number,
    Count,
    All,
}

/// The tabs alone, as `line` draws them in `cols`, with the gap after the
/// last one: a view that puts more on the line around them (the PR list)
/// gives them the room that is left. A tab with no count gives its name
/// last: a number alone says nothing. They never pass `cols`: when the
/// names of the others are gone, their counts go, all together, then
/// whole tabs from the right (an elided run shows `⋯`), then the tab on
/// screen's name is cut. A count is never cut.
pub fn spans(t: &Theme, tabs: &[Tab<'_>], on: usize, cols: usize) -> (Vec<Span<'static>>, Fit) {
    let mut used = tabs
        .iter()
        .map(|tab| 2 + width(tab.name) + 1 + width(&tab.count) + 3)
        .sum::<usize>()
        + 2;
    let mut shows = vec![Shows::All; tabs.len()];
    let mut others: Vec<usize> = (0..tabs.len()).rev().filter(|i| *i != on).collect();
    others.sort_by_key(|&i| tabs[i].count.is_empty());
    for &i in &others {
        if used <= cols {
            break;
        }
        shows[i] = Shows::Count;
        used -= width(tabs[i].name) + 1;
    }
    // The estimate above keeps each view's look where the tabs fit; from
    // here, the drawn width decides (review of #576).
    let wide = |spans: &[Span]| spans.iter().map(|s| width(&s.content)).sum::<usize>();
    let name = tabs.get(on).map_or("", |tab| tab.name);
    let mut drawn = draw(t, tabs, on, &shows, name);
    for &i in &others {
        if wide(&drawn) <= cols {
            break;
        }
        if shows[i] > Shows::Count {
            shows[i] = Shows::Count;
            drawn = draw(t, tabs, on, &shows, name);
        }
    }
    // The counts of the others go all together: next to a bare number,
    // `2 3   3  4` reads as "tab 2 has 3" (review of #576).
    if wide(&drawn) > cols {
        for &i in &others {
            shows[i] = Shows::Number;
        }
        drawn = draw(t, tabs, on, &shows, name);
    }
    others.sort_by_key(|&i| std::cmp::Reverse(i));
    for &i in &others {
        if wide(&drawn) <= cols {
            break;
        }
        shows[i] = Shows::Nothing;
        drawn = draw(t, tabs, on, &shows, name);
    }
    let mut fit = if shows.iter().all(|s| *s >= Shows::Count) {
        Fit::Whole
    } else {
        Fit::Short
    };
    if wide(&drawn) > cols {
        fit = Fit::Cut;
        // Only the tab on screen is left: its name gives way, then its
        // gap; its count stays whole or the tabs show nothing.
        let without = wide(&draw(t, tabs, on, &shows, ""));
        let short = super::text::fit(name, cols.saturating_sub(without), t.icons.ellipsis);
        drawn = draw(t, tabs, on, &shows, &short);
        if wide(&drawn) > cols
            && let Some(gap) = drawn.pop()
        {
            let trimmed = gap.content.trim_end().to_owned();
            drawn.push(Span::styled(trimmed, gap.style));
        }
        if wide(&drawn) > cols {
            drawn.clear();
        }
    }
    (drawn, fit)
}

/// The tabs as `shows` says, with the tab on screen named `name`.
fn draw(t: &Theme, tabs: &[Tab<'_>], on: usize, shows: &[Shows], name: &str) -> Vec<Span<'static>> {
    let mut spans = vec![Span::raw(" ")];
    for (i, tab) in tabs.iter().enumerate() {
        // A tab with no count leaves out the space before it too.
        let n = &match tab.count.is_empty() {
            true => String::new(),
            false => format!(" {}", tab.count),
        };
        if i == on && t.has_colour() {
            spans.push(Span::styled(
                format!("{} {name}", i + 1),
                t.body.add_modifier(Modifier::UNDERLINED),
            ));
            let tone = if tab.short { tab.tone } else { t.accent };
            spans.push(Span::styled(n.clone(), tone));
            spans.push(Span::raw("   "));
        } else if i == on {
            spans.push(Span::styled(format!("[{} {name}{n}]", i + 1), t.body));
            spans.push(Span::raw("  "));
        } else {
            match shows[i] {
                Shows::Nothing => {
                    // One mark for a run of elided tabs.
                    if i == 0 || shows[i - 1] != Shows::Nothing {
                        spans.push(Span::styled(t.icons.ellipsis, t.faint));
                        spans.push(Span::raw("  "));
                    }
                }
                Shows::Number => {
                    spans.push(Span::styled(format!("{}", i + 1), t.faint));
                    spans.push(Span::raw("  "));
                }
                Shows::Count | Shows::All => {
                    spans.push(Span::styled(format!("{}", i + 1), t.faint));
                    if shows[i] == Shows::All {
                        spans.push(Span::styled(format!(" {}", tab.name), t.muted));
                    }
                    spans.push(Span::styled(n.clone(), tab.tone));
                    spans.push(Span::raw("   "));
                }
            }
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_core::config::IconSet;

    /// Review of #576: at every width the tabs stay within it, and a
    /// count shows whole or not at all, never cut (`123` read as `12`).
    /// The tab on screen keeps its name while it fits.
    #[test]
    fn the_tabs_never_pass_their_width_or_cut_a_count() {
        let names: Vec<String> = (1..=9).map(|i| format!("Section {i}")).collect();
        for colour in [false, true] {
            let t = Theme::new(IconSet::Unicode, colour);
            let tabs: Vec<Tab<'_>> = names
                .iter()
                .map(|name| Tab {
                    name,
                    count: "123".into(),
                    tone: t.muted,
                    short: false,
                })
                .collect();
            for on in [0, 4, 8] {
                for cols in 0..=140 {
                    let (spans, _) = spans(&t, &tabs, on, cols);
                    let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
                    // Other tabs show their counts all together or none:
                    // `2 3   3  4` would read as "tab 2 has 3".
                    let counted = spans.iter().filter(|s| s.content == "123").count();
                    let bare = spans
                        .iter()
                        .filter(|s| {
                            !s.content.is_empty() && s.content.chars().all(|c| c.is_ascii_digit())
                        })
                        .filter(|s| s.content != "123")
                        .count();
                    assert!(counted == 0 || bare == 0, "{cols}: mixed: {text:?}");
                    assert!(width(&text) <= cols, "{cols}: {text:?}");
                    assert_eq!(
                        text.matches("12").count(),
                        text.matches("123").count(),
                        "{cols}: {text:?}"
                    );
                    let active = format!("{} Section {}", on + 1, on + 1);
                    if cols >= 40 {
                        assert!(text.contains(&active), "{cols}: {text:?}");
                        assert!(text.contains(&format!("{active} 123")), "{cols}: {text:?}");
                    }
                }
            }
        }
    }
}
