//! Headless front-end: the shared grammar plus output flags.
//!
//! Output rules (brief, "Command grammar"): human text on a terminal, JSON
//! when `--json` is given or stdout is not a terminal. Errors go to stderr.

pub mod doctor;
pub mod feeds;
pub mod output;

use clap::Parser;
use ngt_core::grammar::{Command, PrCommand};
use ngt_core::{Error, Result};

use crate::output::OutputMode;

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

    /// activity, landed: print one JSON record per line (meta, rows, end).
    #[arg(long, global = true, conflicts_with = "json")]
    pub ndjson: bool,

    /// activity: only events stored after this cursor (the `next` of an
    /// `end` record). Resumes without gaps.
    #[arg(long, global = true, value_name = "CURSOR")]
    pub after: Option<String>,

    /// activity, landed: only these row fields, comma-separated.
    #[arg(long, global = true, value_name = "FIELDS", value_delimiter = ',')]
    pub fields: Option<Vec<String>>,

    /// activity: rows per page, 1 to 2000. Default: 500.
    #[arg(long, global = true, value_name = "N")]
    pub limit: Option<usize>,

    /// activity, landed: read the host first. Default: the cache only.
    #[arg(long, global = true)]
    pub sync: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    fn options(&self) -> feeds::Options {
        feeds::Options {
            after: self.after.clone(),
            fields: self.fields.clone(),
            limit: self.limit,
        }
    }

    /// Flags that only `activity` and `landed` read.
    fn feed_flags(&self) -> bool {
        self.ndjson
            || self.after.is_some()
            || self.fields.is_some()
            || self.limit.is_some()
            || self.sync
    }
}

/// Run one headless command and return what it prints. `source` opens the
/// account's cache, after a sync of the host when asked (`--sync`).
pub async fn run<F, Fut>(cli: &Cli, out: OutputMode, source: F) -> Result<String>
where
    F: FnOnce(bool) -> Fut,
    Fut: std::future::Future<Output = Result<feeds::Source>>,
{
    let Some(command) = &cli.command else {
        return Err(Error::Internal("no command to run".into()));
    };
    let feed = matches!(command, Command::Activity(_) | Command::Landed(_));
    if !feed && cli.feed_flags() {
        return Err(Error::Usage(
            "--ndjson, --after, --fields, --limit and --sync work only with `activity` and `landed`"
                .into(),
        ));
    }
    match command {
        Command::Pr(PrCommand::List(_)) => Err(Error::NotImplemented("pr list (NEX-11)")),
        Command::Pr(PrCommand::Show(_)) => Err(Error::NotImplemented("pr show (NEX-11)")),
        Command::Sync => Err(Error::NotImplemented("sync")),
        Command::Activity(args) => {
            let src = source(cli.sync).await?;
            feeds::activity(args, &cli.options(), out, &src).await
        }
        Command::Landed(args) => {
            let src = source(cli.sync).await?;
            feeds::landed(args, &cli.options(), out, &src).await
        }
        // Doctor must run even when the config is broken, so the binary
        // runs it before loading the config (`crates/ngt/src/doctor.rs`).
        Command::Doctor(_) => Err(Error::Internal("doctor runs before this point".into())),
    }
}
