//! Host text is untrusted data. One cleaning for every front-end, the
//! cache and error messages (NEX-35, NEX-52).

mod marks;

use marks::combining;

/// Host text is data. Before it reaches the screen or an agent (JSON,
/// MCP), control characters (escape sequences, newlines, tabs) and the
/// invisible format characters that can stand between words (bidi
/// controls, zero-width spaces and joiners) become spaces. Every other
/// character a person cannot see (`ignorable`) goes: Tags (NEX-77),
/// variation selectors, Hangul fillers and the rest carry text that a
/// model reads (NEX-240). One U+FE0E or U+FE0F right after a character
/// that shows stays (❤️), as `hidden_in_sent_text` lets it through: what
/// `clean` gives, that check passes. A subdivision flag (🏴 + tags) shows
/// as 🏴. Other spaces (`odd_space`: no-break, em, ideographic, line
/// separator) become plain spaces (NEX-242).
///
/// A character keeps at most `MARKS` combining marks, and a text never
/// starts with one: terminals draw a tall stack of marks over the rows
/// above and below, so host text could cover gic's own words.
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cleaner = Cleaner::default();
    out.extend(s.chars().filter_map(|c| cleaner.step(c)));
    out
}

/// `clean` for gic's own output of more than one line, when parts of it
/// come from a config or an argument: the line breaks stay.
pub fn clean_lines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&clean(line));
    }
    out
}

/// A name that the user wrote (a section's title in the config): as it is
/// when all of it shows, an emoji's joiners too, else `clean`.
pub fn clean_name(s: &str) -> String {
    if s.contains(char::is_control) || hidden_in_sent_text(s).is_some() {
        clean(s)
    } else {
        s.to_owned()
    }
}

/// The most combining marks one character keeps. Real scripts take 4 or
/// fewer (Vietnamese 2, Hebrew with cantillation 3 to 4).
const MARKS: usize = 8;

/// `clean`, char by char: what it knows of the chars before.
#[derive(Default)]
struct Cleaner {
    /// The char before (in the raw text) shows: one selector after it
    /// may stay.
    after_base: bool,
    marks: Marks,
}

impl Cleaner {
    /// What `c` shows as: itself, a space, or nothing.
    fn step(&mut self, c: char) -> Option<char> {
        let after_base = std::mem::take(&mut self.after_base);
        let shown = if c.is_control() || odd_space(c) {
            ' '
        } else if ignorable(c) {
            if invisible(c) {
                ' '
            } else {
                // A char that is dropped does not end a stack of marks.
                return (after_base && emoji_style(c)).then_some(c);
            }
        } else {
            if !self.marks.fits(c) {
                return None;
            }
            self.after_base = !c.is_whitespace();
            return Some(c);
        };
        self.marks.fits(shown);
        Some(shown)
    }
}

/// How many more combining marks the last character takes. None at the
/// start of a text: a mark there would sit on gic's own character.
#[derive(Default)]
struct Marks {
    left: usize,
}

impl Marks {
    /// Whether `c`, the next char that shows, stays.
    fn fits(&mut self, c: char) -> bool {
        if !combining(c) {
            self.left = MARKS;
            return true;
        }
        let fits = self.left > 0;
        self.left = self.left.saturating_sub(1);
        fits
    }
}

/// What every view and the CLI's text show for an author GitHub gave
/// no account for (NEX-311): the PR list's author cell. Never a login:
/// `ghost` is GitHub's real user for a deleted account. JSON keeps
/// `null`.
pub const UNKNOWN_AUTHOR: &str = "(unknown)";

/// Code from a diff: tabs become 4 spaces, so indentation survives; the
/// rest is cleaned like any host text. Hidden characters go here too: a
/// thread's diff hunk reaches agents (`pr threads`).
pub fn clean_code(s: &str) -> String {
    clean(&s.replace('\t', "    "))
}

/// Code from a diff as a terminal shows it: `clean_code`, then
/// `same_on_every_terminal`. The diff's rows are built with it off the UI
/// loop (NEX-109), so the TUI shows exactly this text.
pub fn shown_code(s: &str) -> String {
    same_on_every_terminal(&clean_code(s))
}

/// The hidden characters of a line of code (NEX-242): those that
/// `hidden_in_sent_text` would refuse, less control characters. So a
/// joiner in an emoji sequence or a Persian word, a subdivision flag's
/// tags and one emoji selector do not count, nor tabs or a CRLF file's
/// `\r`; variation-selector runs, Tags, bidi and zero-width characters
/// and odd spaces do. `clean` drops or blanks each one it counts.
/// `first_line`: the line is a file's first, where a byte-order mark
/// (U+FEFF) at its start is part of the file's encoding.
pub fn hidden_chars(s: &str, first_line: bool) -> usize {
    // ASCII holds no ignorable char and no odd space.
    if s.is_ascii() {
        return 0;
    }
    let s = if first_line {
        s.strip_prefix('\u{FEFF}').unwrap_or(s)
    } else {
        s
    };
    // Only these count; a text holds one rarely, and this reads it once.
    if !s
        .chars()
        .any(|c| c >= '\u{A0}' && (ignorable(c) || odd_space(c) || combining(c)))
    {
        return 0;
    }
    let chars: Vec<char> = s.chars().collect();
    let mut n = 0;
    each_refused(&chars, |i| {
        n += usize::from(!chars[i].is_control());
        true
    });
    n
}

/// `shown_code`, and for each shown char the index of the raw char it
/// comes from: syntax colour is found on the raw text (NEX-72). A tab
/// shows as four chars; a dropped modifier as none.
pub fn clean_code_from(s: &str) -> (String, Vec<usize>) {
    let mut shown = String::with_capacity(s.len());
    let mut from = Vec::with_capacity(s.len());
    let mut cleaner = Cleaner::default();
    for (i, c) in s.chars().enumerate() {
        // As `clean_code`: a tab is 4 spaces.
        let (c, times) = if c == '\t' { (' ', 4) } else { (c, 1) };
        for _ in 0..times {
            if let Some(d) = cleaner.step(c).filter(|d| !resized(*d)) {
                shown.push(d);
                from.push(i);
            }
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
    s.chars().filter(|c| !resized(*c)).collect()
}

/// The characters `same_on_every_terminal` drops.
fn resized(c: char) -> bool {
    matches!(c, '\u{1F3FB}'..='\u{1F3FF}') || emoji_style(c)
}

/// The first character of a text the user sends (a review body, a reply)
/// that a person cannot see, as its place (from 1) and the char
/// (NEX-230). It is a control character, one of `ignorable` or an
/// `odd_space` (NEX-242; `review::check_body` makes those plain spaces
/// first), the tables `clean` reads too, except what
/// people type: line breaks (also
/// `\r\n`), tabs, one U+FE0E or U+FE0F right after a character that
/// shows (❤️, keycaps), a joiner between two visible non-ASCII
/// characters (emoji sequences such as 👩‍💻, Persian and Indic words) and
/// the tags of the three subdivision flags (🏴 England, Scotland, Wales).
/// A joiner between ASCII letters, or two in a row, does not pass, nor a
/// run of variation selectors ("emoji smuggling" hides 4 bits in each of
/// VS1–16), nor a combining mark that `clean` drops.
pub fn hidden_in_sent_text(s: &str) -> Option<(usize, char)> {
    let chars: Vec<char> = s.chars().collect();
    let mut first = None;
    each_refused(&chars, |i| {
        first = Some((i + 1, chars[i]));
        false
    });
    first
}

/// Calls `at` with the index of each char of `chars` that
/// `hidden_in_sent_text` refuses, in order, until `at` returns false.
fn each_refused(chars: &[char], mut at: impl FnMut(usize) -> bool) {
    let bad = |c: char| c.is_control() || ignorable(c) || odd_space(c);
    let base = |c: char| !c.is_whitespace() && !bad(c);
    let shows = |c: char| !c.is_ascii() && base(c);
    let mut marks = Marks::default();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // A mark more than `clean` keeps. An ignorable char is no base
        // and has its own rule below.
        let stacked = !ignorable(c) && !marks.fits(c);
        if c == '\u{1F3F4}'
            && let Some(n) = subdivision_tags(&chars[i + 1..])
        {
            i += 1 + n;
            continue;
        }
        let typed = match c {
            '\n' | '\t' => true,
            '\r' => chars.get(i + 1) == Some(&'\n'),
            c if emoji_style(c) => i > 0 && base(chars[i - 1]),
            '\u{200C}' | '\u{200D}' => {
                // A selector before the joiner counts with its base; it
                // passed the arm above already.
                let before = match i.checked_sub(1).map(|j| chars[j]) {
                    Some(v) if emoji_style(v) => i.checked_sub(2).map(|j| chars[j]),
                    other => other,
                };
                before.is_some_and(shows) && chars.get(i + 1).is_some_and(|n| shows(*n))
            }
            c => !bad(c) && !stacked,
        };
        if !typed && !at(i) {
            return;
        }
        i += 1;
    }
}

/// The emoji and text style selectors (VS15, VS16).
fn emoji_style(c: char) -> bool {
    matches!(c, '\u{FE0E}' | '\u{FE0F}')
}

/// Unicode's Default_Ignorable_Code_Point characters (Unicode 16; the same in 17
/// and 18) and
/// the invisible format controls: fonts draw none of them, so they can
/// carry text a person cannot see but a model reads. The one table for
/// both sides: `clean` drops or blanks them in host text (NEX-240), and
/// `hidden_in_sent_text` refuses them in a text the user sends (review
/// of #270). Unicode Tags (U+E0000–E007F, once for language tags) and
/// the Variation Selectors Supplement (U+E0100–E01EF) hide whole texts
/// (NEX-77, ATR-2026-00258); VS1–16 hide 4 bits each ("emoji
/// smuggling"). Also Hangul fillers (blank letters), Mongolian
/// selectors, the combining grapheme joiner, invisible operators, the
/// unassigned ignorables, shorthand, musical and hieroglyph format
/// controls.
fn ignorable(c: char) -> bool {
    matches!(c,
        '\u{00AD}'
        | '\u{034F}'
        | '\u{061C}'
        | '\u{115F}'..='\u{1160}'
        | '\u{17B4}'..='\u{17B5}'
        | '\u{180B}'..='\u{180F}'
        | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}'
        | '\u{3164}'
        | '\u{FE00}'..='\u{FE0F}'
        | '\u{FEFF}'
        | '\u{FFA0}'
        | '\u{FFF0}'..='\u{FFFB}'
        | '\u{13430}'..='\u{1343F}'
        | '\u{1BCA0}'..='\u{1BCA3}'
        | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// The space characters other than U+0020 that are not `ignorable`:
/// Unicode's Zs (no-break, Ogham, en to hair, narrow no-break, medium
/// mathematical, ideographic), Zl and Zp (NEX-242). Each shows as a gap,
/// so a mix of them carries about 3.5 bits a char that a person cannot
/// see, and U+2028 can draw zero wide. `clean` shows them as U+0020;
/// `hidden_in_sent_text` refuses them. U+180E and U+200B are `ignorable`
/// already.
pub fn odd_space(c: char) -> bool {
    matches!(c,
        '\u{00A0}'
        | '\u{1680}'
        | '\u{2000}'..='\u{200A}'
        | '\u{2028}'..='\u{2029}'
        | '\u{202F}'
        | '\u{205F}'
        | '\u{3000}'
    )
}

/// The tags after a black flag that make one of the three subdivision
/// flags Unicode recommends (`gbeng`, `gbsct`, `gbwls`), and how many
/// chars they take.
fn subdivision_tags(after: &[char]) -> Option<usize> {
    ["gbeng", "gbsct", "gbwls"].into_iter().find_map(|code| {
        let tags: Vec<char> = code
            .chars()
            .filter_map(|c| char::from_u32(0xE0000 + c as u32))
            .chain(['\u{E007F}'])
            .collect();
        after.starts_with(&tags).then_some(tags.len())
    })
}

/// The `ignorable` characters that `clean` makes a space, not drops:
/// they can stand between two words, and some change how text reads
/// without being seen (CVE-2021-42574, "Trojan Source"). A space shows
/// as a gap and holds nothing the host could not send as plain spaces.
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

    /// NEX-240: the default-ignorable characters that hide text ("emoji
    /// smuggling" in VS1–16, Hangul filler chains, the combining grapheme
    /// joiner, the unassigned ignorables) never reach the screen or an
    /// agent, in plain text and in code. One emoji selector after a char
    /// that shows stays.
    #[test]
    fn hidden_carriers_never_pass() {
        // 1 KB hidden in VS1–16 after `LGTM`: 4 bits a selector.
        let smuggled: String = (0..2048)
            .map(|i| char::from_u32(0xFE00 + i % 16).unwrap())
            .collect();
        assert_eq!(clean(&format!("LGTM{smuggled}")), "LGTM");
        let evil = "Fix\u{3164}\u{3164}\u{115F}\u{1160}\u{FFA0} the\u{034F}\u{034F} \
                    bug\u{E0080}\u{E00FF}\u{E01F0}\u{E0FFF}\u{FFF0}\u{FFF8}\u{17B4}\u{17B5}\
                    \u{180B}\u{180F}\u{2065}\u{206A}\u{206F}\u{1BCA0}\u{1BCA3}\u{1D173}\
                    \u{1D17A}\u{13430}\u{1343F}";
        assert_eq!(clean(evil), "Fix the bug");
        assert_eq!(clean_code(evil), "Fix the bug");
        // People type these: one selector after a char that shows.
        for kept in ["❤\u{FE0F} thanks", "☺\u{FE0E}", "1\u{FE0F}\u{20E3}"] {
            assert_eq!(clean(kept), kept);
        }
        // A second selector, or one after a dropped or blanked char, goes.
        assert_eq!(clean("❤\u{FE0F}\u{FE0F}"), "❤\u{FE0F}");
        assert_eq!(clean("❤\u{034F}\u{FE0F}"), "❤");
        assert_eq!(clean("a\u{200B}\u{FE0F}b"), "a b");
        assert_eq!(clean("\u{FE0F}x"), "x");
    }

    /// NEX-240: one table for both sides. What `clean` gives, the check
    /// of a text the user sends passes, for every char twice in a row and
    /// once after a char that shows. A second clean changes nothing
    /// (`filter::complete` offers a value only if `clean` keeps it).
    #[test]
    fn what_clean_gives_is_never_refused_as_hidden() {
        // Planes 4 to 13, 15 and 16 hold no ignorable char and no control.
        let planes = (0..=0x3FFFF).chain(0xE0000..=0xEFFFF);
        for c in planes.filter_map(char::from_u32) {
            // `clean` blanks only chars of the one table.
            assert!(!invisible(c) || ignorable(c), "U+{:04X}", c as u32);
            for raw in [format!("x{c}{c}y"), format!("\u{2764}{c}")] {
                let shown = clean(&raw);
                assert_eq!(
                    hidden_in_sent_text(&shown),
                    None,
                    "U+{:04X}: {shown:?}",
                    c as u32
                );
                assert_eq!(clean(&shown), shown, "U+{:04X}", c as u32);
            }
        }
    }

    /// NEX-242: spaces other than U+0020 show as U+0020, in plain text and
    /// in code; tabs, line breaks and emoji stay as `clean` had them. The
    /// table holds every white space char that is not a control, U+0020
    /// or `ignorable`.
    /// The text that is read once counts as the one that is read by
    /// rules: each char alone, after a letter, and between two emoji.
    #[test]
    fn hidden_chars_are_counted_as_by_the_rules() {
        let by_rules = |s: &str| {
            let chars: Vec<char> = s.chars().collect();
            let mut n = 0;
            each_refused(&chars, |i| {
                n += usize::from(!chars[i].is_control());
                true
            });
            n
        };
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            let text = format!("\u{e9}{c}");
            assert_eq!(hidden_chars(&text, false), by_rules(&text), "{text:?}");
        }
        for text in [
            "\u{1F468}\u{200D}\u{1F469}",
            "\u{e9}\u{200D}x",
            "\u{2764}\u{FE0F}",
            "\u{e9}\r\n",
            "\u{e9}\r",
            "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
            "\u{FEFF}\u{e9}",
        ] {
            assert_eq!(hidden_chars(text, false), by_rules(text), "{text:?}");
        }
    }

    #[test]
    fn odd_spaces_show_as_plain_spaces() {
        let odd =
            "a\u{00A0}b\u{1680}c\u{2000}d\u{200A}e\u{2028}f\u{2029}g\u{202F}h\u{205F}i\u{3000}j";
        assert_eq!(clean(odd), "a b c d e f g h i j");
        assert_eq!(clean_code(odd), "a b c d e f g h i j");
        assert_eq!(clean("a\tb\nc"), "a b c", "controls as before");
        assert_eq!(clean_code("\tx"), "    x", "tabs as before");
        assert_eq!(clean("❤\u{FE0F} 👋🏽 ok"), "❤\u{FE0F} 👋🏽 ok");
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            let space = c.is_whitespace() && !c.is_control() && c != ' ' && !ignorable(c);
            assert_eq!(space, odd_space(c), "U+{:04X}", c as u32);
        }
    }

    /// NEX-242: a text the user sends with an odd space is refused, at
    /// its place, like other hidden characters. Plain spaces, tabs and
    /// line breaks pass.
    #[test]
    fn odd_spaces_are_refused_in_sent_text() {
        let odd = [
            0x00A0, 0x1680, 0x2000, 0x2005, 0x200A, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000,
        ];
        for c in odd.into_iter().filter_map(char::from_u32) {
            assert_eq!(
                hidden_in_sent_text(&format!("à{c}bientôt")),
                Some((2, c)),
                "U+{:04X}",
                c as u32
            );
        }
        assert_eq!(hidden_in_sent_text("a b\tc\r\nd\ne"), None);
    }

    /// NEX-242: a code line counts what a sender could not have typed
    /// (selector runs, Tags, bidi controls, odd spaces), not controls,
    /// tabs, emoji sequences, joiners in words, subdivision flags or a
    /// file's byte-order mark (review of #276).
    #[test]
    fn code_counts_what_a_sender_could_not_type() {
        assert_eq!(
            hidden_chars("\tx\u{FE01}\u{FE02}\u{202E}y\u{00A0}z\r", false),
            4
        );
        assert_eq!(hidden_chars("plain", false), 0);
        assert_eq!(hidden_chars("a\u{E0041}\u{E0042}", false), 2);
        for typed in [
            "❤\u{FE0F} 👋🏽",
            "👩\u{200D}💻 and ❤\u{FE0F}\u{200D}🔥",
            "می\u{200C}خواهم",
            "🏴\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
        ] {
            assert_eq!(hidden_chars(typed, false), 0, "{typed:?}");
        }
        // A joiner between ASCII letters is no word's.
        assert_eq!(hidden_chars("a\u{200D}b é", false), 1);
        // A byte-order mark only at the start of a file's first line.
        assert_eq!(hidden_chars("\u{FEFF}fn main() {}", true), 0);
        assert_eq!(hidden_chars("\u{FEFF}fn main() {}", false), 1);
        assert_eq!(hidden_chars("x\u{FEFF}", true), 1);
        // Each counted char is one `clean` drops or blanks.
        assert_eq!(
            shown_code("\tx\u{FE01}\u{FE02}\u{202E}y\u{00A0}z\r"),
            "    x y z "
        );
    }

    /// A stack of combining marks draws over the rows around it, and a
    /// mark with no base sits on gic's own character (security audit
    /// 2026-12-30). Real scripts keep all of their marks.
    #[test]
    fn a_character_keeps_a_few_combining_marks() {
        let tall = format!("a{}b", "\u{301}".repeat(3_000));
        assert_eq!(clean(&tall), format!("a{}b", "\u{301}".repeat(MARKS)));
        assert_eq!(clean("\u{301}\u{20DD}x"), "x");
        // A dropped char between the marks starts no new stack.
        let split = format!("a{}", "\u{301}\u{34F}".repeat(50));
        assert_eq!(clean(&split), format!("a{}", "\u{301}".repeat(MARKS)));
        // Code: the same text char by char, and each dropped mark counts.
        assert_eq!(clean_code_from(&tall).0, shown_code(&tall));
        assert_eq!(hidden_chars(&tall, false), 3_000 - MARKS);
        assert_eq!(hidden_chars("\u{301}x", false), 1);
        assert_eq!(hidden_in_sent_text(&clean(&tall)), None);
        for real in [
            "Tie\u{302}\u{301}ng Vie\u{323}\u{302}t",
            "ש\u{5C1}\u{5B8}\u{596}ל\u{5D5}\u{5B9}ם",
            "ท\u{E35}\u{E48}น\u{E35}\u{E48}",
            "क\u{94D}ष\u{93F}",
            "한국어 日本語 e\u{301}",
        ] {
            assert_eq!(clean(real), real);
            assert_eq!(clean_code_from(real).0, real);
            assert_eq!(hidden_chars(real, false), 0, "{real:?}");
        }
    }

    #[test]
    fn only_marks_combine() {
        for c in [
            '\u{300}', '\u{5B0}', '\u{E31}', '\u{20DD}', '\u{1AB0}', '\u{FE20}',
        ] {
            assert!(combining(c), "{c:?}");
        }
        for c in [
            'a',
            'é',
            '中',
            '👋',
            '\u{E0B0}',
            '\u{F0000}',
            '\u{378}',
            ' ',
        ] {
            assert!(!combining(c), "{c:?}");
        }
    }

    #[test]
    fn code_keeps_its_indentation() {
        assert_eq!(clean_code("\tif x {\t// y"), "    if x {    // y");
        assert!(!clean_code("a\u{1b}[2Jb").contains('\u{1b}'));
    }
}
