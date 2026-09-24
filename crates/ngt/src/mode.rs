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

#[cfg(test)]
mod tests {
    use super::*;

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
