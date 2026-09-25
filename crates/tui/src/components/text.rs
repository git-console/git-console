//! Fitting untrusted host text into cells.

use ratatui::text::Span;

/// Display width of `s` in terminal cells.
pub fn width(s: &str) -> usize {
    Span::raw(s).width()
}

/// Host text is data: control characters (escape sequences, newlines, tabs)
/// and invisible format characters (bidi overrides, zero-width marks) become
/// spaces before it reaches the screen.
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() || invisible(c) {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// Code from a diff: tabs become 4 spaces, so indentation survives; the
/// rest is cleaned like any host text.
pub fn clean_code(s: &str) -> String {
    clean(&s.replace('\t', "    "))
}

/// Unicode format characters that change how text reads without being seen
/// (CVE-2021-42574, "Trojan Source").
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00AD}'
        | '\u{061C}'
        | '\u{180E}'
        | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{2069}'
        | '\u{FEFF}'
        | '\u{FFF9}'..='\u{FFFB}'
    )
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

/// `s` in at most `max` cells, cut in the middle with `ellipsis`, so the
/// start and the end stay (a breadcrumb keeps its section and its PR).
/// Not padded.
pub fn fit_middle(s: &str, max: usize, ellipsis: &str) -> String {
    let s = clean(s);
    if width(&s) <= max {
        return s;
    }
    let room = max.saturating_sub(width(ellipsis));
    if room == 0 {
        return String::new();
    }
    let take = |chars: &mut dyn Iterator<Item = char>, cells: usize| {
        let mut out = Vec::new();
        let mut used = 0;
        for c in chars {
            let w = width(c.encode_utf8(&mut [0; 4]));
            if used + w > cells {
                break;
            }
            out.push(c);
            used += w;
        }
        out
    };
    let head = take(&mut s.chars(), room - room / 2);
    let mut tail = take(&mut s.chars().rev(), room / 2);
    tail.reverse();
    format!(
        "{}{ellipsis}{}",
        head.into_iter().collect::<String>(),
        tail.into_iter().collect::<String>()
    )
}

/// `text` in lines of at most `room` cells, broken at spaces where it can.
/// Leading spaces stay (help text is indented).
pub fn wrap(text: &str, room: usize) -> Vec<String> {
    let room = room.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_inclusive(' ') {
        if width(&line) + width(word.trim_end()) > room && !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
            line.clear();
        }
        line.push_str(word);
        while width(&line) > room {
            // One word longer than the row: cut it.
            let cut: String = line.chars().take(room).collect();
            line = line[cut.len()..].to_owned();
            lines.push(cut);
        }
    }
    lines.push(line.trim_end().to_owned());
    lines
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

    /// NEX-35: bidi overrides and invisible format characters can make code
    /// or a path read differently from what it is ("Trojan Source",
    /// CVE-2021-42574). Host text never carries them to the screen.
    #[test]
    fn bidi_and_invisible_characters_never_reach_the_screen() {
        let evil = "access\u{202E}resU\u{2066}\u{2069}\u{200B}\u{FEFF}\u{061C}ok";
        let shown = clean(evil);
        assert!(
            !shown.chars().any(|c| c != ' ' && !c.is_alphanumeric()),
            "{shown:?}"
        );
        assert_eq!(
            clean("plain café"),
            "plain café",
            "normal text is untouched"
        );
    }

    #[test]
    fn code_keeps_its_indentation() {
        assert_eq!(clean_code("\tif x {\t// y"), "    if x {    // y");
        assert!(!clean_code("a\u{1b}[2Jb").contains('\u{1b}'));
    }

    #[test]
    fn fit_middle_keeps_both_ends() {
        let crumb = "Needs my review › org/api-gateway#4812";
        assert_eq!(fit_middle(crumb, 60, "…"), crumb);
        assert_eq!(fit_middle(crumb, 21, "…"), "Needs my r…teway#4812");
        assert_eq!(width(&fit_middle(crumb, 21, "…")), 21);
        assert_eq!(
            fit_middle("日本語テキスト", 7, "…"),
            "日…ト",
            "wide characters are never split"
        );
        assert_eq!(fit_middle(crumb, 1, "…"), "");
    }

    #[test]
    fn control_characters_never_reach_the_screen() {
        let evil = "fix\u{1b}[2J\u{1b}]52;c;cHduZWQ=\u{7}\nbug";
        let shown = fit(evil, 40, "…");
        assert!(!shown.chars().any(char::is_control), "{shown:?}");
    }
}
