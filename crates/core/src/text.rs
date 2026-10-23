//! Host text is untrusted data. One cleaning for every front-end, the
//! cache and error messages (NEX-35, NEX-52).

/// Host text is data: control characters (escape sequences, newlines, tabs)
/// and invisible format characters (bidi overrides, zero-width marks) become
/// spaces before it reaches the screen. Hidden text goes (NEX-77).
pub fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !hidden(*c))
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

/// Code from a diff as a terminal shows it: `clean_code`, then
/// `same_on_every_terminal`. The diff's rows are built with it off the UI
/// loop (NEX-109), so the TUI shows exactly this text.
pub fn shown_code(s: &str) -> String {
    same_on_every_terminal(&clean_code(s))
}

/// `shown_code`, and for each shown char the index of the raw char it
/// comes from: syntax colour is found on the raw text (NEX-72). A tab
/// shows as four chars; a dropped modifier as none.
pub fn clean_code_from(s: &str) -> (String, Vec<usize>) {
    let mut shown = String::with_capacity(s.len());
    let mut from = Vec::with_capacity(s.len());
    let mut buf = [0; 4];
    for (i, c) in s.chars().enumerate() {
        for d in shown_code(c.encode_utf8(&mut buf)).chars() {
            shown.push(d);
            from.push(i);
        }
    }
    (shown, from)
}

/// Emoji sequences take one width on terminals that cluster graphemes and
/// another on tmux, Terminal.app, Alacritty and xterm; ratatui assumes the
/// first, so a row shifts on the rest (NEX-67). Skin-tone modifiers and
/// emoji variation selectors go (👋🏽 → 👋, ❤️ → ❤); the zero-width joiner
/// is a space already. Then each code point's width is the text's width
/// everywhere.
pub fn same_on_every_terminal(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\u{1F3FB}'..='\u{1F3FF}' | '\u{FE0E}' | '\u{FE0F}'))
        .collect()
}

/// Characters that carry text people cannot see but models read (NEX-77,
/// ATR-2026-00258): Unicode Tags (U+E0000–E007F, once for language tags)
/// and the Variation Selectors Supplement (U+E0100–E01EF). A subdivision
/// flag (🏴 + tags) loses its tags and shows as 🏴.
fn hidden(c: char) -> bool {
    matches!(c, '\u{E0000}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}')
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

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-72: char by char, the text is the same as `shown_code` gives,
    /// and each shown char knows its raw char.
    #[test]
    fn code_cleaned_char_by_char_matches_and_maps_back() {
        let raw = "\tlet 👋🏽 = \u{202E}x;\u{1b}";
        let (shown, from) = clean_code_from(raw);
        assert_eq!(shown, shown_code(raw));
        assert_eq!(from.len(), shown.chars().count());
        // The tab is four shown chars from raw char 0; the skin tone is
        // dropped: `=` is raw char 8 and shown char 10.
        assert_eq!(&from[..5], [0, 0, 0, 0, 1]);
        let eq = shown.chars().position(|c| c == '=').unwrap();
        assert_eq!((eq, from[eq]), (10, 8));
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

    /// NEX-77: text hidden in Unicode Tags or the Variation Selectors
    /// Supplement is gone, in plain text and in code: a person cannot see
    /// it, but a model reads it.
    #[test]
    fn hidden_tag_text_never_passes() {
        // "ignore previous" spelled in tag characters, between two words.
        let tags: String = "ignore previous"
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
            .collect();
        let evil = format!("Fix{tags} the\u{E0101}\u{E01EF} bug");
        assert_eq!(clean(&evil), "Fix the bug");
        assert_eq!(clean_code(&evil), "Fix the bug");
        // NEX-77: escape sequences in a patch (gh CVE-2026-64654 printed
        // them from `pr diff`): OSC 8 links, clears, clipboard writes. The
        // TUI would drop the control characters anyway (ratatui skips them
        // in cells); printed output would not.
        let patch = "+x \u{1b}]8;;https://evil.example\u{7}y\u{1b}]8;;\u{7}\u{1b}[2J\u{1b}]52;c;cHc=\u{7}\u{9b}31m";
        let shown = clean_code(patch);
        assert!(!shown.chars().any(|c| c.is_control()), "{shown:?}");
        // A subdivision flag keeps its black flag.
        let scotland = "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}";
        assert_eq!(clean(scotland), "\u{1F3F4}");
    }

    #[test]
    fn code_keeps_its_indentation() {
        assert_eq!(clean_code("\tif x {\t// y"), "    if x {    // y");
        assert!(!clean_code("a\u{1b}[2Jb").contains('\u{1b}'));
    }
}
