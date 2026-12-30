//! Which front-end runs (ADR 0011).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// No command, and both stdin and stdout are terminals.
    Tui,
    /// A command was given: run it headless.
    Cli,
    /// No command and no terminal: print a usage error, never wait for input.
    Usage,
}

pub fn launch_mode(has_command: bool, stdin_is_terminal: bool, stdout_is_terminal: bool) -> Mode {
    match (has_command, stdin_is_terminal && stdout_is_terminal) {
        (true, _) => Mode::Cli,
        (false, true) => Mode::Tui,
        (false, false) => Mode::Usage,
    }
}

/// Whether a terminal with this `TERM` can draw the TUI. Unset, empty and
/// `dumb` (Emacs shell-mode, some CI and editor consoles) cannot: they have
/// no cursor movement or alternate screen (NEX-78). Windows consoles set no
/// `TERM`; crossterm drives them through the console API.
pub fn can_draw(term: Option<&str>) -> bool {
    cfg!(windows) || term.is_some_and(|t| !t.trim().is_empty() && t.trim() != "dumb")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dumb_or_missing_term_cannot_draw() {
        for term in [
            "xterm-256color",
            "tmux-256color",
            "screen",
            "linux",
            "xterm-kitty",
        ] {
            assert!(can_draw(Some(term)), "{term}");
        }
        for term in [None, Some(""), Some(" "), Some("dumb")] {
            assert_eq!(can_draw(term), cfg!(windows), "{term:?}");
        }
    }

    #[test]
    fn every_terminal_combination() {
        for stdin in [false, true] {
            for stdout in [false, true] {
                assert_eq!(launch_mode(true, stdin, stdout), Mode::Cli);
                let want = if stdin && stdout {
                    Mode::Tui
                } else {
                    Mode::Usage
                };
                assert_eq!(launch_mode(false, stdin, stdout), want, "{stdin} {stdout}");
            }
        }
    }
}
