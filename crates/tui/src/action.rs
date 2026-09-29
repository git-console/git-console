//! What a key press asks the app to do. Components return an `Action`.
//! Only `App::handle_action` changes the drill stack.

use ngt_core::cache::PrSummary;
use ngt_core::grammar::PrTarget;
use ngt_core::session::Command;

use crate::components::Component;

/// The names follow the command grammar in `docs/handoff-brief.md`.
pub enum Action {
    /// Nothing for the app to do; the key falls through to global keys.
    None,
    /// The view used the key (for example typing into an input); global keys
    /// must not see it.
    Consumed,
    /// Leave the TUI.
    Quit,
    /// Drill down: show this view on top of the current one.
    Push(Box<dyn Component>),
    /// Back out to the previous view. Does nothing on the root view.
    Back,
    /// Show again the view that the last `Back` left.
    Forward,
    /// Open one PR: show its detail view and load its body.
    Open(Box<PrSummary>),
    /// Show one PR's checks (NEX-31) and keep its detail fresh.
    Ci(Box<PrSummary>),
    /// Find a PR in the cache or on the host, then open it on top of the
    /// current view (NEX-51).
    Find(PrTarget),
    /// Ask the session to do something, for example sync now.
    Send(Command),
    /// Ctrl-Z: give the terminal back to the shell until `fg`.
    Suspend,
}

impl std::fmt::Debug for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "None",
            Self::Consumed => "Consumed",
            Self::Quit => "Quit",
            Self::Push(_) => "Push",
            Self::Back => "Back",
            Self::Forward => "Forward",
            Self::Open(_) => "Open",
            Self::Ci(_) => "Ci",
            Self::Find(_) => "Find",
            Self::Send(_) => "Send",
            Self::Suspend => "Suspend",
        })
    }
}
