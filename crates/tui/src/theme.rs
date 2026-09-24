//! Glyphs and styles. Views take every glyph from here, never from a literal
//! (ADR 0005). Borders count as glyphs.

use ngt_core::config::IconSet;
use ratatui::style::{Modifier, Style};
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
}

impl Icons {
    pub fn for_set(set: IconSet) -> Self {
        match set {
            IconSet::Unicode => Self {
                cursor: "▶",
                border: border::PLAIN,
            },
            // nf-fa-chevron_right. It needs a Nerd Font, so it is opt-in.
            IconSet::Nerd => Self {
                cursor: "\u{f054}",
                border: border::PLAIN,
            },
            IconSet::Ascii => Self {
                cursor: ">",
                border: ASCII_BORDER,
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
}

impl Theme {
    pub fn new(set: IconSet) -> Self {
        Self {
            icons: Icons::for_set(set),
            title: Style::new().add_modifier(Modifier::BOLD),
            key: Style::new().add_modifier(Modifier::BOLD),
            selected: Style::new().add_modifier(Modifier::REVERSED),
        }
    }

    /// A bordered block with a title, drawn with this theme's border glyphs.
    pub fn block(&self, title: &str) -> Block<'static> {
        Block::bordered()
            .border_set(self.icons.border)
            .title(Line::styled(format!(" {title} "), self.title))
    }
}
