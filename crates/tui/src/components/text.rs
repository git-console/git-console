//! Fitting untrusted host text into cells.

use crate::theme::Theme;
use ngt_core::text::{UNKNOWN_AUTHOR, same_on_every_terminal};
use ngt_proto::AuthorKind;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// Display width of `s` in terminal cells.
pub fn width(s: &str) -> usize {
    Span::raw(s).width()
}

/// Host text for the screen: cleaned in core, as every front-end cleans
/// it (NEX-52), then made to take the same cells on every terminal.
pub fn clean(s: &str) -> String {
    same_on_every_terminal(&ngt_core::text::clean(s))
}

/// Who wrote something, for the screen: the cleaned login, or
/// `(unknown)` when GitHub gave no account (NEX-311). Never `ghost`:
/// that is GitHub's real user for a deleted account.
pub fn author(login: Option<&str>) -> String {
    login.map_or_else(|| UNKNOWN_AUTHOR.to_owned(), clean)
}

/// The PR list's author text (NEX-259, NEX-311), and whether a person
/// wrote it: a person's login; a bot `(name)`; an author not known
/// `(unknown)`.
pub fn author_label(login: Option<&str>, kind: AuthorKind) -> (String, bool) {
    match (login, kind) {
        (None, _) => (UNKNOWN_AUTHOR.to_owned(), false),
        (Some(a), AuthorKind::Bot) => (format!("({})", clean(a)), false),
        (Some(a), _) => (clean(a), true),
    }
}

/// Who wrote something, in a line of text such as a preview's head
/// (NEX-376): a person's login; a bot `name (bot)`; an author not known
/// `(unknown)`. A kind not known adds nothing: it is not "person".
pub fn author_in_text(login: Option<&str>, kind: AuthorKind) -> String {
    match (login, kind) {
        (Some(a), AuthorKind::Bot) => format!("{} (bot)", clean(a)),
        (login, _) => author(login),
    }
}

/// The PR list's author cell: `author_label`, a person muted, a bot or
/// an author not known faint and italic. Every author column draws
/// through it.
pub fn author_cell(login: Option<&str>, kind: AuthorKind, t: &Theme) -> (String, Style) {
    let (who, person) = author_label(login, kind);
    let style = if person {
        t.muted
    } else {
        t.faint.add_modifier(Modifier::ITALIC)
    };
    (who, style)
}

/// The part of `text` from char `left` that `fit(…, room, …)` needs: it
/// fits the same as the whole rest, but its cost follows the screen, not
/// the line (NEX-146). `text` must be cleaned already (`clean`,
/// `shown_code`): a skin tone or variation selector that `clean` drops
/// would count here and not in `fit`. `fit` cuts char by char, so a part whose chars
/// pass `room` holds the cut. A part is used only when it is wider than
/// `room` as a whole too: a ligature (Arabic lam-alef) takes fewer cells
/// than its chars, so a narrow part grows until it is wide, or is the
/// whole rest.
pub fn visible(text: &str, left: usize, room: usize) -> &str {
    // Chars past `room` before a cut: a ligature at the cut changes the
    // width by a cell or two, never by this many.
    const SLACK: usize = 8;
    if room == 0 {
        return "";
    }
    let Some((start, _)) = text.char_indices().nth(left) else {
        return "";
    };
    let rest = &text[start..];
    let mut want = room + 2 * SLACK;
    loop {
        let mut chars = 0;
        let mut buf = [0; 4];
        let Some(end) = rest.char_indices().find_map(|(at, c)| {
            chars += width(c.encode_utf8(&mut buf));
            (chars > want).then_some(at + c.len_utf8())
        }) else {
            return rest;
        };
        let part = &rest[..end];
        if width(&clean(part)) > room + SLACK {
            return part;
        }
        want *= 2;
    }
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

/// `text` in a column of `w` cells, cut to leave a space before the
/// next column (review of #316: a value that filled its column ran into
/// the next one). Every view's column grid uses it (NEX-288).
pub fn cell(text: &str, w: usize, ell: &str) -> String {
    format!("{} ", fit(text, w.saturating_sub(1), ell))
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

/// A context fact's value in `max` cells (NEX-291): cut only between
/// parts (`, `), else between words, so a count stays whole or goes;
/// the ellipsis says more was there. One word too long for `max` (a
/// name, a path) is cut in the middle.
pub fn fit_fact(s: &str, max: usize, ellipsis: &str) -> String {
    let s = clean(s);
    if width(&s) <= max {
        return s;
    }
    for sep in [", ", " "] {
        let parts: Vec<&str> = s.split(sep).collect();
        for k in (1..parts.len()).rev() {
            let head = format!("{}{ellipsis}", parts[..k].join(sep));
            if width(&head) <= max {
                return head;
            }
        }
    }
    fit_middle(&s, max, ellipsis)
}

/// `text` in lines of at most `room` cells, broken at spaces where it can.
/// Leading spaces stay (help text is indented).
pub fn wrap(text: &str, room: usize) -> Vec<String> {
    let room = room.max(1);
    // The common case is measured once, not once per word.
    if width(text) <= room {
        return vec![text.trim_end().to_owned()];
    }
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

/// `wrap_line`, with the line's leading spaces as a hanging indent: the
/// rows after the first start under its text, not at the screen's edge.
pub fn wrap_indented(line: &Line<'_>, room: usize) -> Vec<Line<'static>> {
    let lead = line
        .spans
        .iter()
        .flat_map(|s| s.content.chars())
        .take_while(|c| *c == ' ')
        .count();
    if lead == 0 || line.width() <= room || lead * 2 >= room {
        return wrap_line(line, room);
    }
    // The indent keeps the style its first space had (a tinted line).
    let indent = line
        .style
        .patch(line.spans.first().map_or_else(Style::new, |s| s.style));
    let mut left = lead;
    let spans: Vec<Span<'static>> = line
        .spans
        .iter()
        .filter_map(|s| {
            let text: String = s
                .content
                .chars()
                .skip_while(|c| {
                    let skip = left > 0 && *c == ' ';
                    left -= usize::from(skip);
                    skip
                })
                .collect();
            (!text.is_empty()).then(|| Span::styled(text, s.style))
        })
        .collect();
    let stripped = Line::from(spans).style(line.style);
    wrap_line(&stripped, room - lead)
        .into_iter()
        .map(|row| {
            let mut spans = vec![Span::styled(" ".repeat(lead), indent)];
            spans.extend(row.spans);
            Line::from(spans)
        })
        .collect()
}

/// A styled line wrapped at word boundaries into rows of at most `room`
/// cells, styles kept (NEX-55). A word longer than a row is split. The
/// caller renders the rows without ratatui's `Wrap`, so the rows it counts
/// are the rows on screen.
pub fn wrap_line(line: &Line<'_>, room: usize) -> Vec<Line<'static>> {
    let room = room.max(1);
    let owned = || {
        Line::from(
            line.spans
                .iter()
                .map(|s| Span::styled(s.content.to_string(), line.style.patch(s.style)))
                .collect::<Vec<_>>(),
        )
    };
    if line.width() <= room {
        return vec![owned()];
    }
    let cells: Vec<(char, Style, usize)> = line
        .spans
        .iter()
        .flat_map(|s| {
            let style = line.style.patch(s.style);
            s.content
                .chars()
                .map(move |c| (c, style, width(c.encode_utf8(&mut [0; 4]))))
        })
        .collect();
    let mut rows: Vec<Vec<(char, Style)>> = Vec::new();
    let mut row: Vec<(char, Style)> = Vec::new();
    let mut used = 0;
    let mut i = 0;
    while i < cells.len() {
        let start = i;
        while i < cells.len() && cells[i].0 != ' ' {
            i += 1;
        }
        let word_end = i;
        while i < cells.len() && cells[i].0 == ' ' {
            i += 1;
        }
        let word: usize = cells[start..word_end].iter().map(|c| c.2).sum();
        if used > 0 && used + word > room {
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
        for &(c, style, w) in &cells[start..i] {
            let space = c == ' ';
            if !space && used > 0 && used + w > room {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            // Spaces that end a row are dropped.
            if space && used >= room {
                continue;
            }
            row.push((c, style));
            used += w;
        }
    }
    rows.push(row);
    rows.into_iter()
        .map(|cells| {
            let mut spans: Vec<Span<'static>> = Vec::new();
            for (c, style) in cells {
                match spans.last_mut() {
                    Some(last) if last.style == style => last.content.to_mut().push(c),
                    _ => spans.push(Span::styled(c.to_string(), style)),
                }
            }
            // Trailing spaces carry no information.
            if let Some(last) = spans.last_mut() {
                let trimmed = last.content.trim_end().to_owned();
                last.content = trimmed.into();
            }
            Line::from(spans)
        })
        .collect()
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

    /// NEX-262: a wrapped line keeps its margin: the rows after the first
    /// start under its text, with the style its first space had.
    #[test]
    fn wrap_indented_keeps_the_margin() {
        let alert = Style::new().fg(ratatui::style::Color::Red);
        let line = Line::from(vec![Span::styled(" one two three four", alert)]);
        let rows: Vec<String> = wrap_indented(&line, 10)
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(rows, [" one two", " three", " four"]);
        let second = &wrap_indented(&line, 10)[1];
        assert_eq!(second.spans[0].style, alert);
        // A line with no margin wraps as before.
        let plain = Line::raw("one two three");
        assert_eq!(wrap_indented(&plain, 8), wrap_line(&plain, 8));
    }

    /// NEX-146: the part `visible` keeps fits exactly as the whole rest
    /// of the line, at every offset and width, for lines much longer
    /// than the screen: wide, combining, ligature (lam-alef), Hangul,
    /// emoji with joiners and skin tones, controls and hidden chars.
    #[test]
    fn the_visible_part_fits_as_the_whole_line() {
        for unit in [
            "hello world ",
            "界面 log text ",
            "cafe\u{301} log text ",
            "لا لا لا ",
            "لالالالالالا",
            "가가 log text ",
            "👨\u{200d}👩\u{200d}👧 👋🏽 ❤\u{fe0f} ",
            "a\tb\u{7}c\u{200b}d\u{e0041} ",
            "🇩🇪🇫🇷 ",
            "✓ ",
        ] {
            let text = format!("{}{}", unit.repeat(12), "x".repeat(40));
            let chars = text.chars().count();
            for left in (0..=chars + 1).step_by(3) {
                let suffix: String = text.chars().skip(left).collect();
                for room in 0..=60 {
                    assert_eq!(
                        fit(visible(&text, left, room), room, "…"),
                        fit(&suffix, room, "…"),
                        "{unit:?}, offset {left}, width {room}"
                    );
                }
            }
        }
        // The cost follows the screen: a part, not the whole line.
        let long = format!("✓ {}", "x".repeat(100_000));
        assert!(visible(&long, 0, 200).len() < 1_000);
        let arabic = "لا".repeat(50_000);
        assert!(visible(&arabic, 0, 200).len() < 5_000);
    }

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

    /// NEX-55: rows are exact, so a count of them is the screen's count.
    #[test]
    fn styled_lines_wrap_at_words_and_keep_their_styles() {
        let word = "x".repeat(50);
        let long = Line::raw(format!("{word} {word} {word}"));
        let rows = wrap_line(&long, 80);
        assert_eq!(rows.len(), 3, "a word that does not fit starts a row");
        assert!(rows.iter().all(|r| r.width() <= 80));

        let bold = Style::new().add_modifier(ratatui::style::Modifier::BOLD);
        let mixed = Line::from(vec![Span::styled("head ", bold), Span::raw("a b c d e")]);
        let rows = wrap_line(&mixed, 6);
        let text: Vec<String> = rows.iter().map(|r| r.to_string()).collect();
        assert_eq!(text, ["head a", "b c d", "e"]);
        assert_eq!(rows[0].spans[0].style, bold);

        let split = wrap_line(&Line::raw("abcdefgh"), 3);
        let text: Vec<String> = split.iter().map(|r| r.to_string()).collect();
        assert_eq!(text, ["abc", "def", "gh"]);

        let wide = wrap_line(&Line::raw("日本語テキスト"), 5);
        assert!(wide.iter().all(|r| r.width() <= 5), "{wide:?}");
        assert_eq!(wrap_line(&Line::raw("short"), 80).len(), 1);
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

    /// NEX-67: after cleaning, the width of the text is the sum of its code
    /// points' widths, as tmux and Terminal.app count it; so a cut or a pad
    /// by code point matches what ratatui draws, on every terminal.
    #[test]
    fn emoji_take_the_same_cells_on_every_terminal() {
        let per_char =
            |s: &str| -> usize { s.chars().map(|c| width(c.encode_utf8(&mut [0; 4]))).sum() };
        for raw in [
            "👩\u{200d}💻 at work",
            "👋🏽 hello",
            "❤\u{fe0f} thanks",
            "☺\u{fe0e} text style",
            "1\u{fe0f}\u{20e3} first",
            "🇩🇪 flag",
            "e\u{301}t\u{e9}",
        ] {
            let shown = clean(raw);
            assert_eq!(width(&shown), per_char(&shown), "{raw:?} → {shown:?}");
            let cut = fit(raw, 7, "…");
            assert_eq!(per_char(&cut), 7, "{raw:?} cut to {cut:?}");
        }
        assert_eq!(clean("👋🏽 hi"), "👋 hi");
        assert_eq!(clean("❤\u{fe0f}"), "❤");
        assert_eq!(
            clean("👩\u{200d}💻"),
            "👩 💻",
            "the joiner stays a space (NEX-35)"
        );
    }
}
