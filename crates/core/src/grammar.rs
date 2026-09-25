//! The one command grammar (brief, "Command grammar"; ADR 0011).
//!
//! What a person types after `:` in the TUI is what an agent runs as a CLI
//! subcommand. Both parse into [`Command`]. Output flags such as `--json`
//! belong to the CLI wrapper, not to this grammar.

use clap::{Args, CommandFactory, Parser, Subcommand};

use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Pull requests.
    #[command(subcommand)]
    Pr(PrCommand),
    /// Check the setup and print what a bug report needs.
    #[command(long_about = DOCTOR_HELP)]
    Doctor(DoctorArgs),
}

const DOCTOR_HELP: &str = "Check the setup and print what a bug report needs.

Checks the config file, where the token comes from (never the token), the gh
CLI, and every cached account with its sync age. Nothing is changed and, by
default, nothing is sent over the network.

The output holds your login and local paths. Read it before you share it.

Exit status: 0 when no check failed. Otherwise the exit status of the first
failed check's error code, as for any command: 1 config, io, cache,
network, host or internal; 2 usage; 3 auth; 5 rate limited.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct DoctorArgs {
    /// Also ask the host whose token each one is, and its scopes.
    #[arg(long)]
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum PrCommand {
    /// List pull requests.
    List(PrListArgs),
    /// Show one pull request.
    Show(PrShowArgs),
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrListArgs {
    /// Only pull requests that request your review.
    #[arg(long)]
    pub needs_review: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrShowArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
}

/// Parser for the TUI command bar. `multicall` makes the first word the
/// command, so `pr list` parses without a program name.
#[derive(Debug, Parser)]
#[command(multicall = true, disable_help_subcommand = true)]
struct Bar {
    #[command(subcommand)]
    command: Command,
}

/// Result of a command-bar line that is not a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BarOutcome {
    Run(Command),
    /// `--help` was asked for; show this text in a pane.
    Help(String),
}

/// Parse one command-bar line. Errors are short, plain text for the status line.
pub fn parse_bar(line: &str) -> Result<BarOutcome> {
    let words =
        shlex::split(line).ok_or_else(|| Error::Usage("unbalanced quotes in command".into()))?;
    if words.is_empty() {
        return Err(Error::Usage("empty command".into()));
    }
    match Bar::try_parse_from(&words) {
        Ok(bar) => Ok(BarOutcome::Run(bar.command)),
        Err(e) if e.kind() == clap::error::ErrorKind::DisplayHelp => {
            Ok(BarOutcome::Help(e.render().to_string()))
        }
        Err(e) if e.kind() == clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            Err(Error::Usage(missing_subcommand(&Bar::command(), &words)))
        }
        Err(e) => Err(Error::Usage(first_line(&e.render().to_string()))),
    }
}

/// A clear message for input such as `pr` that stops before a required
/// subcommand: "`pr` needs a subcommand: list, show".
pub fn missing_subcommand<S: AsRef<std::ffi::OsStr>>(root: &clap::Command, words: &[S]) -> String {
    let mut cmd = root;
    let mut path = Vec::new();
    for word in words {
        let Some(word) = word.as_ref().to_str() else {
            break;
        };
        match cmd.find_subcommand(word) {
            Some(sub) => {
                path.push(sub.get_name().to_owned());
                cmd = sub;
            }
            None => continue,
        }
    }
    let names: Vec<&str> = cmd
        .get_subcommands()
        .filter(|c| !c.is_hide_set())
        .map(|c| c.get_name())
        .collect();
    let what = if path.is_empty() {
        "the command".to_owned()
    } else {
        format!("`{}`", path.join(" "))
    };
    format!("{what} needs a subcommand: {}", names.join(", "))
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    line.strip_prefix("error: ").unwrap_or(line).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_parses_the_grammar() {
        assert_eq!(
            parse_bar("pr list --needs-review").unwrap(),
            BarOutcome::Run(Command::Pr(PrCommand::List(PrListArgs {
                needs_review: true
            })))
        );
        assert_eq!(
            parse_bar(r#"pr show "o/r#12""#).unwrap(),
            BarOutcome::Run(Command::Pr(PrCommand::Show(PrShowArgs {
                pr: "o/r#12".into()
            })))
        );
    }

    #[test]
    fn bar_help_is_text_not_an_error() {
        let BarOutcome::Help(text) = parse_bar("pr --help").unwrap() else {
            panic!("expected help");
        };
        assert!(text.contains("list"), "{text}");
    }

    #[test]
    fn bar_errors_are_one_line() {
        let err = parse_bar("pr lst").unwrap_err().to_string();
        assert!(!err.contains('\n'), "{err}");
        assert!(err.contains("lst"), "{err}");
        assert!(parse_bar("pr show \"open").is_err());
        assert!(parse_bar("   ").is_err());
    }

    #[test]
    fn missing_subcommand_names_the_choices() {
        let err = parse_bar("pr").unwrap_err().to_string();
        assert_eq!(err, "`pr` needs a subcommand: list, show");
    }
}
