//! Glyphs and styles. Views take every glyph from here, never from a literal
//! (ADR 0005). Borders count as glyphs. Colour is only an extra cue: every
//! state also has its own glyph (WCAG 1.4.1). `NO_COLOR` turns colour off.

use ngt_core::config::{IconSet, Palette};
use ngt_core::review::ReviewNow;
use ngt_proto::{CiState, ReviewDecision};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::Line;
use ratatui::widgets::Block;

/// Borders for consoles without box-drawing characters.
const ASCII_BORDER: border::Set<'static> = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

/// The glyphs a view can draw. Every glyph is one cell wide in a normal
/// terminal. The unicode set also avoids East Asian Ambiguous glyphs, which
/// terminals set to "ambiguous = wide" (common with CJK) draw two cells
/// wide; only the box-drawing border and rule remain, as in every TUI
/// (NEX-55). `icons = "ascii"` avoids them too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icons {
    /// Marks the selected row in a list.
    pub cursor: &'static str,
    pub border: border::Set<'static>,
    /// A horizontal rule, for title lines.
    pub rule: &'static str,
    pub ok: &'static str,
    pub bad: &'static str,
    pub error: &'static str,
    pub pending: &'static str,
    pub expected: &'static str,
    /// Reviewers approved, but GitHub gives no review decision (NEX-151).
    pub approved: &'static str,
    /// After GitHub's approved, when every approval is a bot's (NEX-248).
    pub by_bots: &'static str,
    /// The PR's head conflicts with its base (NEX-160).
    pub conflict: &'static str,
    /// Before the lines a PR removes (NEX-160).
    pub minus: &'static str,
    /// The host reported nothing (no checks, no review decision).
    pub none: &'static str,
    /// Not fetched yet: we do not know.
    pub unknown: &'static str,
    pub sort_desc: &'static str,
    /// An order with the smaller value first (NEX-159).
    pub sort_asc: &'static str,
    pub ellipsis: &'static str,
    /// Between the parts of the breadcrumb.
    pub crumb: &'static str,
    /// After a pre-release's tag name (NEX-65). Not one cell in ascii.
    pub pre: &'static str,
    /// A file marked viewed on GitHub, and one changed since (NEX-156).
    pub viewed: &'static str,
    pub changed: &'static str,
    /// Before a fold that hides lines, and one that shows them (NEX-161).
    pub folded: &'static str,
    pub unfolded: &'static str,
    /// Before the rest of a wrapped line (NEX-177).
    pub wrapped: &'static str,
    /// Beside a line of code with characters that do not show (NEX-242).
    pub hidden: &'static str,
}

impl Icons {
    pub fn for_set(set: IconSet) -> Self {
        let unicode = Self {
            cursor: "›",
            border: border::PLAIN,
            rule: "─",
            ok: "✓",
            bad: "✗",
            error: "!",
            pending: "◉",
            expected: "◦",
            approved: "☑",
            by_bots: "ᵇ",
            conflict: "↯",
            minus: "−",
            none: "-",
            unknown: "?",
            sort_desc: "▾",
            sort_asc: "▴",
            ellipsis: "⋯",
            crumb: "›",
            pre: "ᵖ",
            viewed: "✓",
            changed: "↻",
            folded: "▸",
            unfolded: "▾",
            wrapped: "↪",
            hidden: "◌",
        };
        match set {
            IconSet::Unicode => unicode,
            // nf-fa-chevron_right. It needs a Nerd Font, so it is opt-in.
            IconSet::Nerd => Self {
                cursor: "\u{f054}",
                ..unicode
            },
            IconSet::Ascii => Self {
                cursor: ">",
                border: ASCII_BORDER,
                rule: "-",
                ok: "+",
                bad: "x",
                error: "!",
                pending: "*",
                expected: "o",
                approved: "a",
                // Not `*`: that is CI running in this set.
                by_bots: "b",
                conflict: "X",
                minus: "-",
                none: "-",
                unknown: "?",
                sort_desc: "v",
                sort_asc: "^",
                ellipsis: "~",
                crumb: ">",
                pre: "+pre",
                viewed: "v",
                changed: "c",
                folded: ">",
                unfolded: "v",
                wrapped: ">",
                hidden: "%",
            },
        }
    }
}

/// Whether the terminal's background is dark or light (NEX-61).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    Dark,
    Light,
}

impl Background {
    pub fn name(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

/// The background tints of changed diff lines (NEX-61): one behind a
/// changed line's code, a stronger one behind its changed words. GitHub's
/// own diff colours (Primer `diffBlob`); the dark ones are blended over
/// GitHub's dark background, as ngt knows only dark or light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tints {
    pub added: Color,
    pub added_word: Color,
    pub removed: Color,
    pub removed_word: Color,
}

/// `0xRRGGBB` as a 24-bit colour.
const fn rgb(v: u32) -> Color {
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Styles and glyphs for one run. There are no skins yet.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub icons: Icons,
    pub title: Style,
    pub key: Style,
    pub selected: Style,
    pub dim: Style,
    pub good: Style,
    /// Only for data that may be incomplete or untrue (NEX-157): stale,
    /// cut, not known. Never for "new" or for key feedback.
    pub warn: Style,
    pub alert: Style,
    /// New since the user last looked (NEX-157).
    pub new: Style,
    /// Worth a look, not a problem: a force push, a change with no PR, a
    /// check that passed on retry (NEX-157, NEX-231).
    pub notable: Style,
    /// Running or waiting: CI that runs, a check or a merge queue that
    /// waits, an open thread (NEX-231). A fact, not a doubt: never `warn`.
    /// The same colour as `new`, as both share the pending glyph.
    pub pending: Style,
    /// Text that matches the `/` filter: underlined, so it shows without
    /// colour too (ADR 0005).
    pub matched: Style,
    /// Diff lines (NEX-29). The `+` and `-` markers tell them apart
    /// without colour.
    pub added: Style,
    pub removed: Style,
    pub hunk: Style,
    /// Diff syntax colour is on (NEX-72): not with `NO_COLOR`, not in the
    /// ascii set.
    pub syntax: bool,
    /// The terminal's background (NEX-61): from `[ui] background`, or
    /// from the terminal's answer once the probe is read, before keys.
    /// `None` is unknown: draw no tint, never guess.
    pub background: Option<Background>,
    /// Colour is on and the terminal draws 24-bit colour (`COLORTERM`).
    pub truecolor: bool,
    /// The colour-blind palette is on (NEX-85).
    pub colorblind: bool,
}

impl Theme {
    /// `color: false` when `NO_COLOR` is set; glyphs still tell every state.
    pub fn new(set: IconSet, color: bool) -> Self {
        let syntax = color && set != IconSet::Ascii;
        let fg = |c: Color| {
            if color {
                Style::new().fg(c)
            } else {
                Style::new()
            }
        };
        Self {
            icons: Icons::for_set(set),
            title: Style::new().add_modifier(Modifier::BOLD),
            key: Style::new().add_modifier(Modifier::BOLD),
            selected: Style::new().add_modifier(Modifier::REVERSED),
            dim: Style::new().add_modifier(Modifier::DIM),
            // The 16 ANSI colours, so terminal themes apply (k9s #1234).
            good: fg(Color::Green),
            warn: fg(Color::Yellow),
            alert: fg(Color::Red).add_modifier(Modifier::BOLD),
            new: fg(Color::Cyan),
            notable: fg(Color::Magenta),
            pending: fg(Color::Cyan),
            matched: fg(Color::Yellow).add_modifier(Modifier::UNDERLINED | Modifier::BOLD),
            added: fg(Color::Green),
            removed: fg(Color::Red),
            hunk: fg(Color::Cyan),
            syntax,
            background: None,
            truecolor: false,
            colorblind: false,
        }
    }

    /// The terminal draws 24-bit colour (NEX-61). Not with `NO_COLOR`.
    pub fn truecolor(mut self, on: bool) -> Self {
        // Without colour no style has one.
        self.truecolor = on && self.removed.fg.is_some();
        self
    }

    /// The colour-blind palette (NEX-85): pass and added in blue, not
    /// green, as GitHub's colour-blind themes do. Red stays red: red and
    /// blue stay apart for red-green colour blindness. No colour stays
    /// no colour.
    pub fn palette(mut self, palette: Palette) -> Self {
        if palette == Palette::Colorblind {
            self.colorblind = true;
            for style in [&mut self.good, &mut self.added] {
                if style.fg.is_some() {
                    *style = style.fg(Color::Blue);
                }
            }
        }
        self
    }

    /// The diff's line tints (NEX-61), only with 24-bit colour and a known
    /// background: never a guess. The colour-blind palette tints added
    /// lines blue, as it draws them; removed lines stay red.
    pub fn tints(&self) -> Option<Tints> {
        if !self.truecolor {
            return None;
        }
        let (added, added_word, removed, removed_word) = match (self.background?, self.colorblind) {
            (Background::Dark, false) => (0x12261e, 0x1a4a29, 0x25181c, 0x6b2b2b),
            (Background::Dark, true) => (0x132339, 0x1e4273, 0x25181c, 0x6b2b2b),
            (Background::Light, false) => (0xdafbe1, 0xaceebb, 0xffebe9, 0xffcecb),
            (Background::Light, true) => (0xddf4ff, 0xb6e3ff, 0xffebe9, 0xffcecb),
        };
        Some(Tints {
            added: rgb(added),
            added_word: rgb(added_word),
            removed: rgb(removed),
            removed_word: rgb(removed_word),
        })
    }

    /// Syntax colour `index` of the terminal's palette (NEX-72): 0–15 as
    /// the 16 named colours, so the terminal's theme applies. Code never
    /// takes the colour of added or removed lines (NEX-155): core's theme
    /// avoids red and green, and the colour-blind palette's blue becomes
    /// the terminal's own colour.
    pub fn syntax_colour(&self, index: u8) -> Style {
        const NAMED: [Color; 16] = [
            Color::Black,
            Color::Red,
            Color::Green,
            Color::Yellow,
            Color::Blue,
            Color::Magenta,
            Color::Cyan,
            Color::Gray,
            Color::DarkGray,
            Color::LightRed,
            Color::LightGreen,
            Color::LightYellow,
            Color::LightBlue,
            Color::LightMagenta,
            Color::LightCyan,
            Color::White,
        ];
        let c = NAMED
            .get(usize::from(index))
            .copied()
            .unwrap_or(Color::Indexed(index));
        if [self.added.fg, self.removed.fg].contains(&Some(c)) {
            return Style::new();
        }
        Style::new().fg(c)
    }

    /// A bordered block with a title, drawn with this theme's border glyphs.
    pub fn block(&self, title: &str) -> Block<'static> {
        Block::bordered()
            .border_set(self.icons.border)
            .title(Line::styled(format!(" {title} "), self.title))
    }

    /// Glyph and style for CI state. `None` inside `Some`: no checks.
    /// Outer `None`: not fetched.
    pub fn ci(&self, ci: Option<Option<CiState>>) -> (&'static str, Style) {
        let i = &self.icons;
        match ci {
            None => (i.unknown, self.dim),
            Some(None) => (i.none, self.dim),
            Some(Some(CiState::Success)) => (i.ok, self.good),
            Some(Some(CiState::Failure)) => (i.bad, self.alert),
            Some(Some(CiState::Error)) => (i.error, self.alert),
            Some(Some(CiState::Pending)) => (i.pending, self.pending),
            Some(Some(CiState::Expected)) => (i.expected, self.pending),
        }
    }

    /// Glyph and style for the review state (NEX-151). With no decision
    /// from GitHub, a change request shows as one, and approvals get
    /// their own glyph: they are not GitHub's "approved".
    pub fn review(&self, review: ReviewNow) -> (&'static str, Style) {
        let i = &self.icons;
        match review {
            ReviewNow::Unknown => (i.unknown, self.dim),
            ReviewNow::Decision(ReviewDecision::Approved) => (i.ok, self.good),
            ReviewNow::Decision(ReviewDecision::ChangesRequested) => (i.bad, self.alert),
            ReviewNow::Decision(ReviewDecision::ReviewRequired) => (i.expected, Style::new()),
            ReviewNow::NoDecision(o) if o.changes_requested > 0 => (i.bad, self.alert),
            // A bot's approval alone is not "approved" (NEX-237).
            ReviewNow::NoDecision(o) if o.approved_counted() > 0 => (i.approved, self.good),
            ReviewNow::NoDecision(_) => (i.none, self.dim),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-85: the colour-blind palette turns green into blue, and only
    /// that. Without colour it adds none.
    #[test]
    fn the_colorblind_palette_swaps_green_for_blue() {
        let blind = Theme::new(IconSet::Unicode, true).palette(Palette::Colorblind);
        assert_eq!(
            (blind.good.fg, blind.added.fg),
            (Some(Color::Blue), Some(Color::Blue))
        );
        assert_eq!(blind.removed.fg, Some(Color::Red));
        assert_eq!(blind.alert.fg, Some(Color::Red));
        assert_eq!(blind.warn.fg, Some(Color::Yellow));
        let plain = Theme::new(IconSet::Unicode, false).palette(Palette::Colorblind);
        assert_eq!((plain.good.fg, plain.added.fg), (None, None));
        let default = Theme::new(IconSet::Unicode, true).palette(Palette::Default);
        assert_eq!(default.good.fg, Some(Color::Green));
        // NEX-155: code never takes the colour of added lines; blue code
        // keeps blue only where blue does not mark them.
        assert_eq!(blind.syntax_colour(4).fg, None);
        assert_eq!(default.syntax_colour(4).fg, Some(Color::Blue));
        assert_eq!(default.syntax_colour(2).fg, None);
        assert_eq!(blind.syntax_colour(3).fg, Some(Color::Yellow));
    }
    use ratatui::text::Span;

    /// NEX-61: 24-bit colour only with colour on; the background is
    /// unknown until the config or the terminal says it.
    #[test]
    fn truecolor_needs_colour_and_the_background_starts_unknown() {
        let on = Theme::new(IconSet::Unicode, true);
        assert_eq!(on.background, None);
        assert!(on.truecolor(true).truecolor);
        assert!(!on.truecolor(false).truecolor);
        assert!(
            !Theme::new(IconSet::Unicode, false)
                .truecolor(true)
                .truecolor
        );
    }

    #[test]
    fn every_glyph_is_one_cell_and_unknown_differs_from_none() {
        for set in [IconSet::Unicode, IconSet::Nerd, IconSet::Ascii] {
            let i = Icons::for_set(set);
            for g in [
                i.cursor,
                i.rule,
                i.ok,
                i.bad,
                i.error,
                i.pending,
                i.expected,
                i.approved,
                i.by_bots,
                i.conflict,
                i.minus,
                i.none,
                i.unknown,
                i.sort_desc,
                i.sort_asc,
                i.ellipsis,
                i.viewed,
                i.changed,
                i.folded,
                i.unfolded,
                i.hidden,
            ] {
                assert_eq!(Span::raw(g).width(), 1, "{set:?} {g:?}");
            }
            assert_ne!(i.none, i.unknown, "{set:?}");
            // NEX-151: approvals with no decision are not GitHub's
            // "approved", nor "none".
            assert!(
                ![i.ok, i.bad, i.expected, i.none, i.unknown].contains(&i.approved),
                "{set:?}"
            );
            // NEX-160: a conflict is no other state.
            assert!(
                ![
                    i.ok, i.bad, i.error, i.expected, i.none, i.unknown, i.approved
                ]
                .contains(&i.conflict),
                "{set:?}"
            );
        }
        assert_eq!(Span::raw(Icons::for_set(IconSet::Unicode).pre).width(), 1);
        assert!(Icons::for_set(IconSet::Ascii).pre.is_ascii());
        for g in [
            Icons::for_set(IconSet::Ascii).ok,
            Icons::for_set(IconSet::Ascii).bad,
        ] {
            assert!(g.is_ascii());
        }
    }

    /// East Asian Ambiguous code points from U+00A0 to U+2BFF (Unicode 15,
    /// EastAsianWidth.txt). Terminals set to "ambiguous = wide", as many CJK
    /// setups are, draw these two cells wide (NEX-55).
    const AMBIGUOUS: &[(u32, u32)] = &[
        (0x00A1, 0x00A1),
        (0x00A4, 0x00A4),
        (0x00A7, 0x00A8),
        (0x00AA, 0x00AA),
        (0x00AD, 0x00AE),
        (0x00B0, 0x00B4),
        (0x00B6, 0x00BA),
        (0x00BC, 0x00BF),
        (0x00C6, 0x00C6),
        (0x00D0, 0x00D0),
        (0x00D7, 0x00D8),
        (0x00DE, 0x00E1),
        (0x00E6, 0x00E6),
        (0x00E8, 0x00EA),
        (0x00EC, 0x00ED),
        (0x00F0, 0x00F0),
        (0x00F2, 0x00F3),
        (0x00F7, 0x00FA),
        (0x00FC, 0x00FC),
        (0x00FE, 0x00FE),
        (0x0101, 0x0101),
        (0x0111, 0x0111),
        (0x0113, 0x0113),
        (0x011B, 0x011B),
        (0x0126, 0x0127),
        (0x012B, 0x012B),
        (0x0131, 0x0133),
        (0x0138, 0x0138),
        (0x013F, 0x0142),
        (0x0144, 0x0144),
        (0x0148, 0x014B),
        (0x014D, 0x014D),
        (0x0152, 0x0153),
        (0x0166, 0x0167),
        (0x016B, 0x016B),
        (0x01CE, 0x01CE),
        (0x01D0, 0x01D0),
        (0x01D2, 0x01D2),
        (0x01D4, 0x01D4),
        (0x01D6, 0x01D6),
        (0x01D8, 0x01D8),
        (0x01DA, 0x01DA),
        (0x01DC, 0x01DC),
        (0x0251, 0x0251),
        (0x0261, 0x0261),
        (0x02C4, 0x02C4),
        (0x02C7, 0x02C7),
        (0x02C9, 0x02CB),
        (0x02CD, 0x02CD),
        (0x02D0, 0x02D0),
        (0x02D8, 0x02DB),
        (0x02DD, 0x02DD),
        (0x02DF, 0x02DF),
        (0x0300, 0x036F),
        (0x0391, 0x03A1),
        (0x03A3, 0x03A9),
        (0x03B1, 0x03C1),
        (0x03C3, 0x03C9),
        (0x0401, 0x0401),
        (0x0410, 0x044F),
        (0x0451, 0x0451),
        (0x2010, 0x2010),
        (0x2013, 0x2016),
        (0x2018, 0x2019),
        (0x201C, 0x201D),
        (0x2020, 0x2022),
        (0x2024, 0x2027),
        (0x2030, 0x2030),
        (0x2032, 0x2033),
        (0x2035, 0x2035),
        (0x203B, 0x203B),
        (0x203E, 0x203E),
        (0x2074, 0x2074),
        (0x207F, 0x207F),
        (0x2081, 0x2084),
        (0x20AC, 0x20AC),
        (0x2103, 0x2103),
        (0x2105, 0x2105),
        (0x2109, 0x2109),
        (0x2113, 0x2113),
        (0x2116, 0x2116),
        (0x2121, 0x2122),
        (0x2126, 0x2126),
        (0x212B, 0x212B),
        (0x2153, 0x2154),
        (0x215B, 0x215E),
        (0x2160, 0x216B),
        (0x2170, 0x2179),
        (0x2189, 0x2189),
        (0x2190, 0x2199),
        (0x21B8, 0x21B9),
        (0x21D2, 0x21D2),
        (0x21D4, 0x21D4),
        (0x21E7, 0x21E7),
        (0x2200, 0x2200),
        (0x2202, 0x2203),
        (0x2207, 0x2208),
        (0x220B, 0x220B),
        (0x220F, 0x220F),
        (0x2211, 0x2211),
        (0x2215, 0x2215),
        (0x221A, 0x221A),
        (0x221D, 0x2220),
        (0x2223, 0x2223),
        (0x2225, 0x2225),
        (0x2227, 0x222C),
        (0x222E, 0x222E),
        (0x2234, 0x2237),
        (0x223C, 0x223D),
        (0x2248, 0x2248),
        (0x224C, 0x224C),
        (0x2252, 0x2252),
        (0x2260, 0x2261),
        (0x2264, 0x2267),
        (0x226A, 0x226B),
        (0x226E, 0x226F),
        (0x2282, 0x2283),
        (0x2286, 0x2287),
        (0x2295, 0x2295),
        (0x2299, 0x2299),
        (0x22A5, 0x22A5),
        (0x22BF, 0x22BF),
        (0x2312, 0x2312),
        (0x2460, 0x24E9),
        (0x24EB, 0x254B),
        (0x2550, 0x2573),
        (0x2580, 0x258F),
        (0x2592, 0x2595),
        (0x25A0, 0x25A1),
        (0x25A3, 0x25A9),
        (0x25B2, 0x25B3),
        (0x25B6, 0x25B7),
        (0x25BC, 0x25BD),
        (0x25C0, 0x25C1),
        (0x25C6, 0x25C8),
        (0x25CB, 0x25CB),
        (0x25CE, 0x25D1),
        (0x25E2, 0x25E5),
        (0x25EF, 0x25EF),
        (0x2605, 0x2606),
        (0x2609, 0x2609),
        (0x260E, 0x260F),
        (0x261C, 0x261C),
        (0x261E, 0x261E),
        (0x2640, 0x2640),
        (0x2642, 0x2642),
        (0x2660, 0x2661),
        (0x2663, 0x2665),
        (0x2667, 0x266A),
        (0x266C, 0x266D),
        (0x266F, 0x266F),
        (0x269E, 0x269F),
        (0x26BF, 0x26BF),
        (0x26C6, 0x26CD),
        (0x26CF, 0x26D3),
        (0x26D5, 0x26E1),
        (0x26E3, 0x26E3),
        (0x26E8, 0x26E9),
        (0x26EB, 0x26F1),
        (0x26F4, 0x26F4),
        (0x26F6, 0x26F9),
        (0x26FB, 0x26FC),
        (0x26FE, 0x26FF),
        (0x273D, 0x273D),
        (0x2776, 0x277F),
        (0x2B56, 0x2B59),
    ];

    /// NEX-55: no status glyph is drawn two cells wide in a CJK terminal.
    /// Only the box-drawing border and rule may be ambiguous.
    #[test]
    fn status_glyphs_are_not_ambiguous_width() {
        let ambiguous = |c: char| {
            let c = c as u32;
            AMBIGUOUS.iter().any(|(a, b)| (*a..=*b).contains(&c))
        };
        for set in [IconSet::Unicode, IconSet::Ascii] {
            let i = Icons::for_set(set);
            for g in [
                i.cursor,
                i.ok,
                i.bad,
                i.error,
                i.pending,
                i.expected,
                i.approved,
                i.by_bots,
                i.conflict,
                i.minus,
                i.none,
                i.unknown,
                i.sort_desc,
                i.sort_asc,
                i.ellipsis,
                i.crumb,
                i.pre,
                i.viewed,
                i.changed,
                i.folded,
                i.unfolded,
                i.hidden,
            ] {
                assert!(!g.chars().any(ambiguous), "{set:?} {g:?}");
            }
        }
        assert!(ambiguous('●') && ambiguous('–') && !ambiguous('◉'));
    }
}
