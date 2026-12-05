//! `ngt stats forget` (ADR 0037): list the history files, and remove them
//! with `--confirm`.

use std::path::Path;

use ngt_core::grammar::StatsForgetArgs;
use ngt_core::history_file::{self, ForgetReport};
use ngt_core::{Error, Result};
use ngt_proto::AccountId;

use crate::output::OutputMode;
use crate::{Cli, Printed};

/// Run the forget over `state_dir`: every account's file, or `only`'s.
pub fn forget(
    cli: &Cli,
    args: &StatsForgetArgs,
    out: OutputMode,
    state_dir: &Path,
    only: Option<&AccountId>,
) -> Result<Printed> {
    if cli.feed_flags() {
        return Err(Error::Usage(
            "`stats forget` takes --json and --account, and none of --ndjson, --after, \
             --fields, --limit or --sync"
                .into(),
        ));
    }
    let report = history_file::forget_all(state_dir, only, args.confirm)?;
    Ok(Printed {
        text: render(&report, out),
        status: report.exit_status(),
    })
}

/// The report as JSON, or as lines for people: paths and counts only.
pub fn render(report: &ForgetReport, out: OutputMode) -> String {
    if out != OutputMode::Human {
        return serde_json::to_value(report).unwrap_or_default().to_string();
    }
    if report.files.is_empty() {
        return "No history file to remove.".into();
    }
    let mut lines = Vec::new();
    for f in &report.files {
        let landings = match f.landings {
            Some(1) => "1 landing".to_owned(),
            Some(n) => format!("{n} landings"),
            None => "cannot be read".to_owned(),
        };
        lines.push(format!("{}  {}  ({landings})", f.account, f.path));
        for r in &f.removed {
            lines.push(format!("  removed {r}"));
        }
    }
    lines.push(String::new());
    lines.push(match report.outcome {
        "preview" => {
            "Nothing was removed. Run the command again with --confirm to remove these files."
                .into()
        }
        _ => "Removed. ngt starts a new history file at its next sync.".into(),
    });
    lines.join("\n")
}
