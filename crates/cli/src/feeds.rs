//! `ngt activity` and `ngt landed` for agents and scripts (NEX-62).
//!
//! Cache only by default: fast, inert, and the `meta` record says how old
//! the data is. `--sync` reads the host first (the binary does that before
//! it hands over the cache). Records: `docs/specs/cli.md`.

use ngt_core::agent::{self, Cursor};
use ngt_core::cache::Cache;
use ngt_core::events::{self, Since};
use ngt_core::grammar::{ActivityArgs, LandedArgs};
use ngt_core::{Error, Result, landed};
use serde_json::Value;

use crate::output::OutputMode;

/// The account's cache, ready to read.
pub struct Source {
    pub cache: Cache,
    /// `login@host`.
    pub account: String,
    /// The repos of my world now: their sync state goes into `meta`.
    pub world: Vec<u64>,
    pub now_ms: i64,
}

/// The CLI-only options of the two commands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub after: Option<String>,
    pub fields: Option<Vec<String>>,
    pub limit: Option<usize>,
}

fn ms(d: std::time::Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// Events stored after a cursor, or in a window, in insertion order.
pub async fn activity(
    args: &ActivityArgs,
    opts: &Options,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let filter = events::Filter::from_args(args).map_err(Error::Usage)?;
    let after = opts.after.as_deref().map(Cursor::parse).transpose()?;
    // A cursor resumes by insertion: a window by host time would drop an
    // event that GitHub listed late. Only an explicit --since narrows it.
    let since_ms = match (filter.since, &args.since, &after) {
        (Since::LastLooked, _, _) => {
            return Err(Error::Usage(
                "`--since last` works in the TUI; an agent passes --after <cursor> instead".into(),
            ));
        }
        (Since::Ago(d), Some(_), _) | (Since::Ago(d), None, None) => Some(src.now_ms - ms(d)),
        (Since::Ago(_), None, Some(_)) => None,
    };
    let limit = opts.limit.unwrap_or(agent::DEFAULT_LIMIT);
    if !(1..=agent::MAX_LIMIT).contains(&limit) {
        return Err(Error::Usage(format!(
            "--limit must be 1 to {}",
            agent::MAX_LIMIT
        )));
    }
    if let Some(f) = &opts.fields {
        agent::check_fields("activity", f)?;
    }
    let page = src
        .cache
        .event_page(
            filter,
            since_ms,
            after.as_ref().map(|c| c.seq),
            src.world.clone(),
            limit,
        )
        .await?;
    if let Some(c) = &after {
        c.check(&page)?;
    }
    let rows: Vec<Value> = page
        .rows
        .iter()
        .map(|r| agent::project(agent::event(r), opts.fields.as_deref()))
        .collect();
    Ok(render(
        out,
        agent::activity_meta(&src.account, &page, src.now_ms),
        rows,
        agent::activity_end(&page),
    ))
}

/// What landed in the window, as it stands now: a snapshot, no cursor.
pub async fn landed(
    args: &LandedArgs,
    opts: &Options,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    if opts.after.is_some() || opts.limit.is_some() {
        return Err(Error::Usage(
            "`landed` is a snapshot of its window: --after and --limit work only with `activity`"
                .into(),
        ));
    }
    let filter = landed::Filter::from_args(args).map_err(Error::Usage)?;
    if let Some(f) = &opts.fields {
        agent::check_fields("landed", f)?;
    }
    let since = src.now_ms - ms(filter.since);
    let feed = src
        .cache
        .landed_feed(filter, since, src.world.clone())
        .await?;
    let mut rows: Vec<Value> = feed
        .rows
        .iter()
        .map(|r| agent::project(agent::landed(r, src.now_ms), opts.fields.as_deref()))
        .collect();
    rows.extend(agent::branches(&feed.rows, src.now_ms));
    Ok(render(
        out,
        agent::landed_meta(&src.account, &feed, src.now_ms),
        rows,
        agent::landed_end(&feed),
    ))
}

/// Why one PR waits (NEX-101), from the stored detail: GitHub's merge
/// state and what blocks it. Without a stored detail: `not_found`, with
/// the hint to pass `--sync`.
pub async fn pr_status(
    target: &ngt_core::grammar::PrTarget,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let pr = agent::pr_for_status(&src.cache, target).await?;
    let meta = agent::pr_status_meta(&src.account, &pr, src.now_ms);
    let row = agent::pr_status(&pr, src.now_ms);
    let end = agent::pr_status_end();
    Ok(match out {
        OutputMode::Human => {
            let checked = meta["synced_at_ms"]
                .as_i64()
                .map_or("not read yet".to_owned(), |at| {
                    format!("read {}", ngt_core::time::ago(src.now_ms, at))
                });
            format!(
                "{}#{}  {}\n{checked} · {}",
                row["repo"].as_str().unwrap_or_default(),
                row["number"],
                row["summary"].as_str().unwrap_or_default(),
                src.account
            )
        }
        _ => render(out, meta, vec![row], end),
    })
}

/// NDJSON: one record per line. JSON: one object. Human: one line per
/// row, then how far to trust it.
fn render(out: OutputMode, meta: Value, rows: Vec<Value>, end: Value) -> String {
    match out {
        OutputMode::Ndjson => std::iter::once(&meta)
            .chain(&rows)
            .chain(std::iter::once(&end))
            .map(|r| r.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
        OutputMode::Json => {
            serde_json::json!({ "meta": meta, "items": rows, "end": end }).to_string()
        }
        OutputMode::Human => {
            let mut lines: Vec<String> = rows.iter().map(human).collect();
            let now = meta["read_at_ms"].as_i64().unwrap_or_default();
            let synced = meta["synced_at_ms"]
                .as_i64()
                .map_or("not all repos synced yet".to_owned(), |at| {
                    format!("synced {}", ngt_core::time::ago(now, at))
                });
            lines.push(format!(
                "{} rows · {} repos · {synced} · {}",
                end["count"],
                meta["repos"],
                meta["account"].as_str().unwrap_or_default()
            ));
            if let Some(next) = end["next"].as_str() {
                lines.push(format!("next: {next}"));
            }
            lines.join("\n")
        }
    }
}

/// One row as a line of text. Values are cleaned already.
fn human(r: &Value) -> String {
    let s = |k: &str| match &r[k] {
        Value::String(v) => v.clone(),
        Value::Null => "-".into(),
        other => other.to_string(),
    };
    let short = |k: &str| s(k).chars().take(7).collect::<String>();
    match r["type"].as_str() {
        Some("event") => format!(
            "{}  {}  {}  {}  {}",
            s("at"),
            s("repo"),
            s("kind"),
            s("ref"),
            s("actor")
        ),
        Some("landed") => {
            let release = match &r["release"] {
                Value::Object(t) => t["tag"].as_str().unwrap_or_default().to_owned(),
                other => other.as_str().unwrap_or_default().to_owned(),
            };
            format!(
                "{}  {}  {}  {}  {}  {}",
                s("repo"),
                short("oid"),
                s("pr"),
                s("ci"),
                release,
                s("headline")
            )
        }
        Some("branch") => format!("{}  tip {}  {}", s("repo"), short("tip"), s("ci")),
        _ => r.to_string(),
    }
}
