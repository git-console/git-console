//! What a key press asks the app to do. Components return an `Action`.
//! Only `App::handle_action` changes the drill stack.

use crate::components::Component;

/// The names follow the command grammar in `docs/handoff-brief.md`.
pub enum Action {
    /// Nothing for the app to do.
    None,
    /// Leave the TUI.
    Quit,
    /// Drill down: show this view on top of the current one.
    Push(Box<dyn Component>),
    /// Back out to the previous view. Does nothing on the root view.
    Back,
}

impl std::fmt::Debug for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "None",
            Self::Quit => "Quit",
            Self::Push(_) => "Push",
            Self::Back => "Back",
        })
    }
}
