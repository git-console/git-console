//! Views and the parts they share.
//!
//! A component never calls another component. It returns an `Action`, and
//! `App::handle_action` acts on it. `render` takes `&self`, so it cannot start
//! work or wait for I/O.

pub mod input;
pub mod list_view;
pub mod pr_detail;
pub mod pr_list;
mod text;

use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::Rect;

use crate::action::Action;
use crate::event::AppEvent;
use crate::theme::Theme;

/// One key hint in the header, for example `<enter> open`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub key: &'static str,
    pub label: &'static str,
}

/// What every view needs to draw: the theme and the time the frame shows.
/// Views never read the clock themselves, so frames are reproducible.
#[derive(Debug, Clone, Copy)]
pub struct Ctx<'a> {
    pub theme: &'a Theme,
    pub now_ms: i64,
}

pub trait Component {
    /// Handle a key press. Return `Action::None` for keys the view does not use.
    fn handle_key(&mut self, key: KeyEvent) -> Action;

    /// Pasted text (bracketed paste). Views without an input ignore it.
    fn handle_paste(&mut self, _text: &str) -> Action {
        Action::None
    }

    /// Take a result that a worker posted.
    fn update(&mut self, event: &AppEvent);

    /// Draw the view into `area`.
    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>);

    /// The keys this view uses, for the header.
    fn keybindings(&self) -> &[Binding] {
        &[]
    }
}
