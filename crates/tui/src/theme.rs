//! Glyphs and styles. Views take every glyph from here, never from a literal
//! (ADR 0005). Borders count as glyphs. Colour is only an extra cue: every
//! state also has its own glyph (WCAG 1.4.1). `NO_COLOR` turns colour off.

use ngt_core::config::IconSet;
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

/// The glyphs a view can draw. Every glyph in every set is one cell wide.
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
    /// The host reported nothing (no checks, no review policy).
    pub none: &'static str,
    /// Not fetched yet: we do not know.
    pub unknown: &'static str,
    pub sort_desc: &'static str,
    pub ellipsis: &'static str,
    /// Between the parts of the breadcrumb.
    pub crumb: &'static str,
}

impl Icons {
    pub fn for_set(set: IconSet) -> Self {
        let unicode = Self {
            cursor: "▶",
            border: border::PLAIN,
            rule: "─",
            ok: "✓",
            bad: "✗",
            error: "!",
            pending: "●",
            expected: "○",
            none: "–",
            unknown: "?",
            sort_desc: "↓",
            ellipsis: "…",
            crumb: "›",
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
                none: "-",
                unknown: "?",
                sort_desc: "v",
                ellipsis: "~",
                crumb: ">",
            },
        }
    }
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
    pub warn: Style,
    pub alert: Style,
    /// Text that matches the `/` filter: underlined, so it shows without
    /// colour too (ADR 0005).
    pub matched: Style,
    /// Diff lines (NEX-29). The `+` and `-` markers tell them apart
    /// without colour.
    pub added: Style,
    pub removed: Style,
    pub hunk: Style,
}

impl Theme {
    /// `color: false` when `NO_COLOR` is set; glyphs still tell every state.
    pub fn new(set: IconSet, color: bool) -> Self {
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
            matched: fg(Color::Yellow).add_modifier(Modifier::UNDERLINED | Modifier::BOLD),
            added: fg(Color::Green),
            removed: fg(Color::Red),
            hunk: fg(Color::Cyan),
        }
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
            Some(Some(CiState::Pending)) => (i.pending, self.warn),
            Some(Some(CiState::Expected)) => (i.expected, self.warn),
        }
    }

    /// Glyph and style for the review decision, same `Option` rules as `ci`.
    pub fn review(&self, review: Option<Option<ReviewDecision>>) -> (&'static str, Style) {
        let i = &self.icons;
        match review {
            None => (i.unknown, self.dim),
            Some(None) => (i.none, self.dim),
            Some(Some(ReviewDecision::Approved)) => (i.ok, self.good),
            Some(Some(ReviewDecision::ChangesRequested)) => (i.bad, self.alert),
            Some(Some(ReviewDecision::ReviewRequired)) => (i.expected, Style::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::text::Span;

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
                i.none,
                i.unknown,
                i.sort_desc,
                i.ellipsis,
            ] {
                assert_eq!(Span::raw(g).width(), 1, "{set:?} {g:?}");
            }
            assert_ne!(i.none, i.unknown, "{set:?}");
        }
        for g in [
            Icons::for_set(IconSet::Ascii).ok,
            Icons::for_set(IconSet::Ascii).bad,
        ] {
            assert!(g.is_ascii());
        }
    }
}
