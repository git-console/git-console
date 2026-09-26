//! Headless front-end: the shared grammar plus output flags.
//!
//! Output rules (brief, "Command grammar"): human text on a terminal, JSON
//! when `--json` is given or stdout is not a terminal. Errors go to stderr.

pub mod doctor;
pub mod output;

use clap::Parser;
use ngt_core::grammar::{Command, PrCommand};
use ngt_core::{Error, Result};

/// The CLI wraps the shared grammar with flags that only make sense here.
#[derive(Debug, Parser)]
#[command(
    name = "ngt",
    version,
    about = "Pull requests, reviews and CI in the terminal",
    long_about = "Pull requests, reviews and CI in the terminal.\n\n\
                  Run without a command on a terminal to open the TUI. \
                  Commands print JSON when stdout is not a terminal or with --json."
)]
pub struct Cli {
    /// Account to use, as login@host. Default: the gh CLI's active account.
    #[arg(long, global = true, value_name = "LOGIN@HOST")]
    pub account: Option<String>,

    /// Print JSON. This is the default when stdout is not a terminal.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Run one headless command.
pub async fn run(command: &Command) -> Result<()> {
    match command {
        Command::Pr(PrCommand::List(_)) => Err(Error::NotImplemented("pr list (NEX-11)")),
        Command::Pr(PrCommand::Show(_)) => Err(Error::NotImplemented("pr show (NEX-11)")),
        Command::Sync => Err(Error::NotImplemented("sync")),
        Command::Activity(_) => Err(Error::NotImplemented("activity")),
        Command::Landed(_) => Err(Error::NotImplemented("landed")),
        // Doctor must run even when the config is broken, so the binary
        // runs it before loading the config (`crates/ngt/src/doctor.rs`).
        Command::Doctor(_) => Err(Error::Internal("doctor runs before this point".into())),
    }
}
