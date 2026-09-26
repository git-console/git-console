//! Host text is untrusted data. One cleaning for every front-end, the
//! cache and error messages (NEX-35, NEX-52).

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
