//! `gic config import-gh-dash` (#673): read a gh-dash config, show what
//! the import adds, and write it with `--confirm`.

use std::io::Read;
use std::path::Path;

use gic_core::gh_dash::{self, Report, Row};
use gic_core::grammar::ImportGhDashArgs;
use gic_core::text::clean;
use gic_core::{Error, Result};

use crate::output::OutputMode;
use crate::{Cli, Printed};

/// Run the import into the config at `config`. `env` and `home` find
/// gh-dash's own file when the command names none.
pub fn import(
    cli: &Cli,
    args: &ImportGhDashArgs,
    out: OutputMode,
    config: &Path,
    env: impl Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Result<Printed> {
    if cli.feed_flags() {
        return Err(Error::Usage(
            "`config import-gh-dash` takes --json, and none of --ndjson, --after, --fields, \
             --limit or --sync"
                .into(),
        ));
    }
    let source = match &args.file {
        Some(file) => file.clone(),
        None => gh_dash::default_path(env, home).ok_or_else(|| {
            Error::Usage("no home folder to find gh-dash's config in: name the file".into())
        })?,
    };
    let text = read(&source)?;
    let report = gh_dash::import(config, &source, &text, args.confirm)?;
    Ok(Printed {
        text: render(&report, out),
        status: report.exit_status(),
    })
}

/// The file's text: a regular file of at most `gh_dash::MAX_BYTES`.
/// A device (`/dev/zero`), a FIFO or a file that grows is refused, never
/// read without end.
fn read(path: &Path) -> Result<String> {
    let refuse = |message: String| Error::Import {
        path: path.to_owned(),
        message,
    };
    let io = |e: std::io::Error| refuse(format!("cannot read it: {e}"));
    let plain = "it is not a regular file";
    // The type first, through a symlink: opening a FIFO waits for a
    // writer.
    if !std::fs::metadata(path).map_err(io)?.is_file() {
        return Err(refuse(plain.into()));
    }
    let file = std::fs::File::open(path).map_err(io)?;
    // Then the file that opened: the path can name another one by now.
    if !file.metadata().map_err(io)?.is_file() {
        return Err(refuse(plain.into()));
    }
    let mut bytes = Vec::new();
    file.take(gh_dash::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > gh_dash::MAX_BYTES {
        return Err(refuse(format!(
            "it has more than {} KiB; gic reads a gh-dash config of at most that",
            gh_dash::MAX_BYTES / 1024
        )));
    }
    String::from_utf8(bytes).map_err(|_| refuse("it is not UTF-8 text".into()))
}

/// The report as JSON, or as lines for people. Every text from the
/// gh-dash file is cleaned of control characters before a terminal
/// shows it.
pub fn render(report: &Report, out: OutputMode) -> String {
    if out != OutputMode::Human {
        return serde_json::to_value(report).unwrap_or_default().to_string();
    }
    let mut lines = vec![
        format!("gh-dash config: {}", clean(&report.source)),
        format!("gic config:     {}", clean(&report.config)),
    ];
    for (heading, rows) in [
        ("Sections", &report.sections),
        ("Issue tabs", &report.issue_tabs),
    ] {
        if rows.is_empty() {
            continue;
        }
        lines.push(String::new());
        lines.push(format!("{heading}:"));
        lines.extend(rows.iter().map(row));
    }
    let defaults = [
        (report.defaults_added.sections, "[[sections]]", "sections"),
        (
            report.defaults_added.issue_tabs,
            "[[issues.tabs]]",
            "issue tabs",
        ),
    ];
    for (added, key, what) in defaults {
        if added {
            lines.push(format!(
                "The config has no {key}, so it shows the default {what}: they are written \
                 first and stay."
            ));
        }
    }
    if !report.not_imported.is_empty() {
        lines.push(String::new());
        lines.push("Not imported:".into());
        for s in &report.not_imported {
            lines.push(format!("  {}: {}", clean(&s.name), clean(&s.why)));
        }
    }
    if !report.clashes.is_empty() {
        lines.push(String::new());
        lines.push("Clashes:".into());
        for c in &report.clashes {
            let kind = if c.kind == "section" {
                "section"
            } else {
                "issue tab"
            };
            lines.push(format!(
                "  {kind} \"{}\" ({}): the config has this title with the query {}",
                clean(&c.title),
                clean(&c.query),
                clean(&c.with_query)
            ));
        }
    }
    lines.push(String::new());
    lines.push(match report.outcome {
        "preview" => "Nothing was written. Run the command again with --confirm to add the \
                      sections marked \"add\"."
            .into(),
        "written" => format!("Written to {}.", clean(&report.config)),
        "refused" => "Nothing was written: rename or remove the section in one of the two \
                      files, then import again."
            .into(),
        _ => "Nothing to add: the config has every section.".into(),
    });
    lines.join("\n")
}

fn row(r: &Row) -> String {
    let action = if r.action == "add" {
        "add"
    } else {
        "already there"
    };
    let mut line = format!("  {action:<13}  {}  {}", clean(&r.title), clean(&r.query));
    if let Some(t) = &r.as_title {
        line.push_str(&format!("  (as \"{}\")", clean(t)));
    }
    line
}
