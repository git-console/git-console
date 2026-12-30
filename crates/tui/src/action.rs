//! What a key press asks the app to do. Components return an `Action`.
//! Only `App::handle_action` changes the drill stack.

use gic_core::cache::PrSummary;
use gic_core::grammar::PrTarget;
use gic_core::session::Command;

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
    /// Open a top-level view (NEX-158): it replaces every view above the
    /// list. When the same view is open already, go back to it and read
    /// it again instead.
    Top(Box<dyn Component>),
    /// Back out to the previous view. Does nothing on the root view.
    Back,
    /// Show again the view that the last `Back` left.
    Forward,
    /// Open one PR: show its detail view and load its body.
    Open(Box<PrSummary>),
    /// Show one PR's checks (NEX-31) and keep its detail fresh.
    Ci(Box<PrSummary>),
    /// Show one PR's diff and keep its detail fresh, for its thread marks
    /// (NEX-158: `d` in the list).
    Diff(Box<PrSummary>),
    /// `y`: the menu of what to copy of the page `o` opens, with the PR's
    /// title and branch when the page is the view's chosen PR (NEX-158,
    /// NEX-170).
    CopyMenu(Box<gic_core::web::Page>, Option<ChosenPr>),
    /// Open one PR and start a write on it, as its key in the PR view
    /// would (NEX-167: `m` in the list).
    Write(Box<PrSummary>, gic_core::review::WriteKind),
    /// Find a PR in the cache or on the host, then open its view, its
    /// diff or its checks on top of the current view (NEX-51, NEX-289).
    Find(PrTarget, Goal),
    /// Open one issue's view (NEX-423): by its stable ID or its ref, with
    /// the row it was chosen from when there is one (its facts show until
    /// the cache read comes).
    OpenIssue(
        Box<gic_core::grammar::IssueTarget>,
        Option<Box<gic_core::cache::StoredIssue>>,
    ),
    /// Ask the session to do something, for example sync now.
    Send(Command),
    /// Ctrl-Z: give the terminal back to the shell until `fg`.
    Suspend,
    /// Open `$EDITOR` with this text; the view on top gets what was
    /// written (`Component::edited`), as a write's text does (ADR 0019).
    Edit(String),
}

impl std::fmt::Debug for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "None",
            Self::Consumed => "Consumed",
            Self::Quit => "Quit",
            Self::Push(_) => "Push",
            Self::Top(_) => "Top",
            Self::Back => "Back",
            Self::Forward => "Forward",
            Self::Open(_) => "Open",
            Self::Ci(_) => "Ci",
            Self::Diff(_) => "Diff",
            Self::CopyMenu(..) => "CopyMenu",
            Self::Write(..) => "Write",
            Self::Find(..) => "Find",
            Self::OpenIssue(..) => "OpenIssue",
            Self::Send(_) => "Send",
            Self::Suspend => "Suspend",
            Self::Edit(_) => "Edit",
        })
    }
}

/// Which view of a found PR `Action::Find` opens (NEX-289): the same
/// views Enter, `d` and `C` open from a row that holds the PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    /// The PR view (`Action::Open`).
    Pr,
    /// The diff (`Action::Diff`).
    Diff,
    /// The checks (`Action::Ci`).
    Checks,
    /// The x-ray (NEX-423: `T` on an issue's fix PR).
    Xray,
}

impl Goal {
    /// What the header says while PR `number` is found.
    pub fn opening(self, number: u64) -> String {
        match self {
            Self::Pr => format!("opening #{number}"),
            Self::Diff => format!("opening the diff of #{number}"),
            Self::Checks => format!("opening the checks of #{number}"),
            Self::Xray => format!("opening the x-ray of #{number}"),
        }
    }

    /// The action that opens this view of `pr`.
    pub fn open(self, pr: Box<PrSummary>) -> Action {
        match self {
            Self::Pr => Action::Open(pr),
            Self::Diff => Action::Diff(pr),
            Self::Checks => Action::Ci(pr),
            Self::Xray => Action::Push(Box::new(crate::components::xray::XrayView::new(*pr, None))),
        }
    }
}

/// What the copy menu may offer of the view's chosen PR: host text, which
/// `web::copy_text` checks or cleans before it copies anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenPr {
    pub title: String,
    /// Its head branch name, when stored (NEX-170).
    pub branch: Option<String>,
}
