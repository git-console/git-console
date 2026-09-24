//! Fitting untrusted host text into cells.

use ratatui::text::Span;

/// Display width of `s` in terminal cells.
pub fn width(s: &str) -> usize {
    Span::raw(s).width()
}

/// Host text is data: control characters (escape sequences, newlines, tabs)
/// become spaces before it reaches the screen.
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// `s` cut to at most `max` cells, ending in `ellipsis` when cut, padded with
/// spaces to exactly `max` cells.
pub fn fit(s: &str, max: usize, ellipsis: &str) -> String {
    let mut out = String::new();
    let mut used = 0;
    let s = clean(s);
    if width(&s) <= max {
        out.push_str(&s);
        used = width(&s);
    } else if max > 0 {
        let room = max.saturating_sub(width(ellipsis));
        for c in s.chars() {
            let w = width(c.encode_utf8(&mut [0; 4]));
            if used + w > room {
                break;
            }
            out.push(c);
            used += w;
        }
        out.push_str(ellipsis);
        used += width(ellipsis);
    }
    out.push_str(&" ".repeat(max.saturating_sub(used)));
    out
}

/// `s` right-aligned in `max` cells (cut from the left side's end if too long).
pub fn right(s: &str, max: usize, ellipsis: &str) -> String {
    let w = width(s);
    if w >= max {
        fit(s, max, ellipsis)
    } else {
        format!("{}{s}", " ".repeat(max - w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_cuts_by_cells_and_pads() {
        assert_eq!(fit("abc", 5, "…"), "abc  ");
        assert_eq!(fit("abcdef", 4, "…"), "abc…");
        assert_eq!(fit("abcdef", 0, "…"), "");
        // Wide characters count as two cells and are never split.
        assert_eq!(fit("日本語テキスト", 6, "…"), "日本… ");
        assert_eq!(width(&fit("日本語テキスト", 6, "…")), 6);
        assert_eq!(right("42", 5, "…"), "   42");
    }

    #[test]
    fn control_characters_never_reach_the_screen() {
        let evil = "fix\u{1b}[2J\u{1b}]52;c;cHduZWQ=\u{7}\nbug";
        let shown = fit(evil, 40, "…");
        assert!(!shown.chars().any(char::is_control), "{shown:?}");
    }
}
