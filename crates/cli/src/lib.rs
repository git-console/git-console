//! Headless front-end: the shared grammar plus output flags.
//!
//! Output rules (brief, "Command grammar"): human text on a terminal, JSON
//! when `--json` is given or stdout is not a terminal. Errors go to stderr.

pub mod doctor;
pub mod feeds;
pub mod gh_dash;
pub mod issues;
pub mod output;
pub mod skill;
pub mod stats;

use clap::Parser;
use gic_core::grammar::{Command, IssueCommand, PrCommand};
use gic_core::{Error, Result};

use crate::output::OutputMode;

/// Exit statuses and environment variables, for scripts and agents
/// (`docs/specs/cli.md`).
const AFTER_HELP: &str = "\
Examples:
  # Check the setup, then open the TUI
  gic doctor
  gic

  # The PRs that wait on you, read from GitHub first
  gic next --sync

  # In a clone: PR 123 of its repo, and why it waits
  gic pr status 123 --sync

  # Each command has its own examples
  gic pr approve --help

Exit status:
  0    success
  1    other error (config, io, cache, network, host, not_implemented,
       internal)
  2    usage: a bad command line
  3    auth: no token, or the host refused it
  4    not_found: not on the host, or not in the local cache (the hint
       says which, and what to run)
  5    rate_limited
  6    refused_write: a write without --confirm (a dry run), or skill
       install over a changed file without --force; nothing was written
  7    cursor_gone: list again without --after
  8    read_only: a write in read-only mode; nothing was sent
  9    watch_ended: the PR closed or merged before the watched state
  10   watch_timeout: the watched state had not come at --timeout
  11   plan_stale: the write changed since its dry run; nothing was sent
  12   host_refused: GitHub refused the write as it is; nothing was applied
  101  crash; the message names the log
  128+n  the TUI stopped by signal n
Errors are one JSON object on stderr when stdout is not a terminal.

Environment:
  GIC_ACCOUNT      account as login@host (like --account)
  GH_HOST          the host when no account is named, as in gh
  GH_REPO          OWNER/REPO of a bare PR or issue number (`gic pr show
                   123`); else the current folder's git remote, as in gh
  GIC_CONFIG_DIR   config directory (default ~/.config/gic)
  GIC_CACHE_DIR    cache directory (default ~/.cache/gic)
  GIC_STATE_DIR    state and logs (default ~/.local/state/gic)
  GIC_LOG          log level, for example debug
  GIC_NO_UPDATE_NOTIFIER  set: no daily check for a new gic (also
                   DO_NOT_TRACK, and never in CI)
  GIC_KITTY_KEYBOARD  0: no kitty keyboard protocol (also [ui]
                   kitty_keyboard)
  GIC_READ_ONLY    1: refuse every write (also [safety] read_only)
  GIC_ALLOW_WRITES 1: let an agent send a write with --confirm (only a
                   person sets it; also [safety] agent_writes)
  NO_COLOR         set and not empty: no colour
  CLAUDECODE, CODEX_THREAD_ID, AI_AGENT, AGENT and other agent variables:
                   JSON output, no TUI, full help on a usage error
  GH_TOKEN, GITHUB_TOKEN  a token instead of the gh CLI's
                   (GH_ENTERPRISE_TOKEN for the GitHub Enterprise Server
                   that GH_HOST names)
  GH_EDITOR, GIT_EDITOR, VISUAL, EDITOR  the editor for a write's text,
                   in gh's order, after gh's editor setting";

/// What `gic --help` says first: where to start, and the words the
/// other pages use (NEX-224).
const LONG_ABOUT: &str = "\
Git Console: pull requests, reviews and CI in the terminal.

Start here: `gic doctor` checks the setup, then `gic` opens the TUI. `gic demo` opens the TUI on \
demo data, with no token.

Run without a command on a terminal to open the TUI. Commands print JSON when stdout is not a \
terminal or with --json.

Sections are the PR lists of the TUI: GitHub searches, the defaults or the [[sections]] in the \
config. My world is \
the repos of the PRs in your sections and in `gic next`'s searches, the repos in \
[changes] repos, and the repos of what you follow, until it ends: `activity` and `landed` show \
only these repos.";

/// The CLI wraps the shared grammar with flags that only make sense here.
#[derive(Debug, Parser)]
#[command(
    name = "gic",
    // Not argv[0]: Windows names the binary `gic.exe` there (NEX-165).
    bin_name = "gic",
    version,
    about = "Git Console: pull requests, reviews and CI in the terminal",
    long_about = LONG_ABOUT,
    after_long_help = AFTER_HELP,
    mut_subcommands = place_feed_flags
)]
pub struct Cli {
    /// Account to use, as login@host. Default: the gh CLI's active account.
    #[arg(long, global = true, value_name = "LOGIN@HOST")]
    pub account: Option<String>,

    /// Print JSON. This is the default when stdout is not a terminal.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(flatten)]
    pub feed: FeedFlags,

    #[command(subcommand)]
    pub command: Option<Command>,

    /// Where the binary took the repo of a bare PR or issue number from
    /// (NEX-245, NEX-425): `GH_REPO` or `git remote <name>`. Commands
    /// put it in `meta.repo_from`. Never parsed.
    #[arg(skip)]
    pub repo_from: Option<String>,
}

/// The flags of the commands that print records. They parse on every
/// command, as they always did; each command checks the ones it takes
/// when it runs, and its help lists only those (NEX-224).
#[derive(Debug, Default, clap::Args)]
pub struct FeedFlags {
    /// Print one JSON record per line: meta, then the rows, then end.
    #[arg(long, global = true, hide = true, conflicts_with = "json")]
    pub ndjson: bool,

    /// Only the records after this cursor: the `next` of an `end`
    /// record. Resumes without gaps (activity: events; pr threads:
    /// threads; xray pr: commits; xray compare: files).
    #[arg(long, global = true, hide = true, value_name = "CURSOR")]
    pub after: Option<String>,

    /// Only these row fields, comma-separated.
    #[arg(
        long,
        global = true,
        hide = true,
        value_name = "FIELDS",
        value_delimiter = ','
    )]
    pub fields: Option<Vec<String>>,

    /// At most N rows. activity: 1 to 2000 rows per page (default 500);
    /// next, pr list: the first N, 1 to 2000; search: at most 200 PRs;
    /// xray pr: 1 to 250 commits per page; xray compare: 1 to 300 files
    /// per page.
    #[arg(long, global = true, hide = true, value_name = "N")]
    pub limit: Option<usize>,

    /// Read GitHub first, then print from the cache. Default: the cache
    /// only.
    #[arg(long, global = true, hide = true)]
    pub sync: bool,
}

/// The feed flags each command takes, by its words (NEX-224). `run`
/// refuses the others, except `doctor`, which always ignored them.
fn feed_flags_of(words: &[&str]) -> &'static [&'static str] {
    match words {
        ["activity"] => &["after", "fields", "limit", "ndjson", "sync"],
        ["landed"] => &["fields", "ndjson", "sync"],
        ["search"] => &["fields", "limit", "ndjson"],
        ["next"] => &["after", "limit", "ndjson", "sync"],
        ["pr", "list"] => &["fields", "limit", "ndjson", "sync"],
        ["pr", "show" | "status"] | ["xray", "path"] | ["agent-context"] | ["ci"] | ["shipped"] => {
            &["ndjson", "sync"]
        }
        ["pr", "threads"] => &["after", "ndjson", "sync"],
        ["status"] => &["ndjson"],
        ["issue", "list" | "triage"] => &["limit", "ndjson", "sync"],
        ["issue", "show" | "status"] => &["ndjson", "sync"],
        // The issue writes.
        ["issue", _] => &["ndjson"],
        ["xray", "pr" | "compare"] => &["after", "limit", "ndjson", "sync"],
        ["watch", "mine"] => &["after", "ndjson"],
        // `pr overlap` and the review writes.
        ["pr", _] | ["ci", _] | ["watch", _] | ["sync"] => &["ndjson"],
        _ => &[],
    }
}

/// The help of `--limit` and `--after` for one command; `None` keeps
/// the shared text.
fn own_help(id: &str, words: &[&str]) -> Option<&'static str> {
    Some(match (id, words) {
        ("limit", ["activity"]) => "At most N rows per page, 1 to 2000 (default 500)",
        ("limit", ["next"]) => {
            "Only the first N rows, 1 to 2000; with --following, at most N per page (default 500)"
        }
        ("limit", ["pr", "list"] | ["issue", "list"]) => "Only the first N rows, 1 to 2000",
        ("limit", ["issue", "triage"]) => "Only the first N rows, 1 to 1000",
        ("limit", ["search"]) => "At most N PRs, up to 200",
        ("limit", ["xray", "pr"]) => "At most N commits per page, 1 to 250",
        ("limit", ["xray", "compare"]) => "At most N files per page, 1 to 300",
        ("after", ["next"]) => {
            "With --following: only the changes after this cursor, the `next` of an `end` record"
        }
        ("after", ["watch", "mine"]) => {
            "Go on after this cursor: the `next` of an `end` record, also of `next --following`"
        }
        ("after", ["activity"]) => {
            "Only the events after this cursor: the `next` of an `end` record"
        }
        ("after", ["pr", "threads"]) => {
            "Only the threads with a comment since this cursor: the `next` of an `end` record"
        }
        ("after", ["xray", "pr"]) => {
            "Only the commits after this cursor: the `next` of an `end` record"
        }
        ("after", ["xray", "compare"]) => {
            "Only the files after this cursor: the `next` of an `end` record"
        }
        _ => return None,
    })
}

/// Give each command its own copy of the feed flags: shown where the
/// command takes them, hidden elsewhere. A command still parses all of
/// them, so no command line that parsed before fails now; the root's
/// global flags carry the values (clap matches them by id).
fn place_feed_flags(cmd: clap::Command) -> clap::Command {
    fn place(mut cmd: clap::Command, parent: &[String]) -> clap::Command {
        let mut path = parent.to_vec();
        path.push(cmd.get_name().to_owned());
        let words: Vec<&str> = path.iter().map(String::as_str).collect();
        let takes = feed_flags_of(&words);
        let defs = <FeedFlags as clap::Args>::augment_args(clap::Command::new("feed"));
        for arg in defs.get_arguments() {
            let id = arg.get_id().as_str();
            let shown = takes.contains(&id);
            let mut arg = arg.clone().global(false).hide(!shown);
            // The command's own words, not the list of every command's
            // (NEX-398).
            if let Some(help) = own_help(id, &words) {
                arg = arg.help(help).long_help(None::<&str>);
            }
            cmd = cmd.arg(arg);
        }
        cmd.mut_subcommands(|sub| place(sub, &path))
    }
    place(cmd, &[])
}

impl Cli {
    /// Output flags need a command: without one, `gic --json` on a
    /// terminal would open the TUI and ignore the flag.
    pub fn output_flags(&self) -> bool {
        self.json || self.feed_flags()
    }

    /// The command sends a write: a review write or `ci rerun` with
    /// `--confirm`. A dry run sends nothing.
    pub fn confirms_write(&self) -> bool {
        match &self.command {
            Some(Command::Pr(p)) => p.write().is_some_and(|w| w.confirm.is_some()),
            Some(Command::Issue(i)) => i.write().is_some_and(|w| w.confirm.is_some()),
            Some(Command::Ci(gic_core::grammar::CiArgs {
                action: Some(gic_core::grammar::CiAction::Rerun(r)),
                ..
            })) => r.confirm.is_some(),
            _ => false,
        }
    }

    fn options(&self) -> feeds::Options {
        feeds::Options {
            after: self.feed.after.clone(),
            fields: self.feed.fields.clone(),
            limit: self.feed.limit,
        }
    }

    /// Flags that only `activity` and `landed` read.
    fn feed_flags(&self) -> bool {
        self.feed.ndjson
            || self.feed.after.is_some()
            || self.feed.fields.is_some()
            || self.feed.limit.is_some()
            || self.feed.sync
    }
}

/// What to read from the host before a command reads the cache
/// (`--sync`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetch {
    /// The cache only.
    Nothing,
    /// My world's events and landings (`activity`, `landed`), or with
    /// `--repo` those of this one repo.
    World(Option<String>),
    /// One PR's detail (`pr status`).
    Pr(gic_core::grammar::PrTarget),
    /// One PR's detail, read once (`pr threads`, NEX-81).
    Detail(gic_core::grammar::PrTarget),
    /// One PR's detail and its commits (`xray pr`, NEX-33).
    Xray(gic_core::grammar::PrTarget),
    /// One PR's detail and commits, then the compare of two of its
    /// versions when it is not stored, and its line counts (`xray
    /// compare`, NEX-345). `a` and `b` as the command line names them.
    XrayCompare {
        target: gic_core::grammar::PrTarget,
        a: String,
        b: String,
    },
    /// A path's facts and the merged PRs of its repo (`xray path`,
    /// NEX-234).
    XrayPath(gic_core::xray::path::Ask),
    /// Every section and my world (`sync`, NEX-92); with `--full` also
    /// the resync.
    All(gic_core::grammar::SyncArgs),
    /// `:next`'s three built-in searches, then my PRs' details (NEX-64).
    Next,
    /// `next --following` (NEX-438): `Next`'s reads, then my world's with
    /// the repos of what I follow, then the change log's pass.
    Following,
    /// Shipped's census of this many days (`shipped --sync`, NEX-440).
    Shipped(u32),
    /// What the CI board shows (`ci --sync`, NEX-403), as its `r` in the
    /// TUI reads it: `:next`'s searches with my PRs' details, then my
    /// world's events and landings.
    Board,
    /// Prepare the re-runs of a PR's failed runs, and send them with
    /// `confirm` (`ci rerun`, NEX-31, ADR 0024).
    Rerun {
        target: gic_core::grammar::PrTarget,
        /// The dry run's `plan_id`; `None`: a dry run.
        confirm: Option<String>,
    },
    /// Plan a review write, and send it with the dry run's `plan_id`
    /// (`pr approve`, `pr reply` …, NEX-45).
    Write {
        target: gic_core::grammar::PrTarget,
        call: gic_core::grammar::WriteCall,
    },
    /// Why a PR's CI failed (`ci failures`, NEX-81).
    Failures {
        target: gic_core::grammar::PrTarget,
        max_bytes: usize,
    },
    /// The search of the section `pr list` names (`--sync`, NEX-236).
    List(gic_core::grammar::PrListArgs),
    /// The issue tab `issue list` names (`--sync`, NEX-425).
    IssueList(gic_core::grammar::IssueListArgs),
    /// The triage queue (`issue triage --sync`, NEX-424).
    Triage,
    /// One issue's detail (`issue show|status --sync`, NEX-425).
    Issue(gic_core::grammar::IssueTarget),
    /// Plan an issue write, and send it with the dry run's `plan_id`
    /// (`issue comment`, `issue close` …, NEX-425).
    IssueWrite {
        target: gic_core::grammar::IssueTarget,
        call: gic_core::grammar::IssueWriteCall,
    },
    /// One PR's detail, CI failures and commits (`agent-context --sync`,
    /// NEX-236); `max_bytes` bounds the failures' text.
    Context {
        target: gic_core::grammar::PrTarget,
        max_bytes: usize,
    },
}

/// What a command prints, and the exit status: 0, or the status of the
/// first failure when a command prints its records despite one (`sync`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printed {
    pub text: String,
    pub status: u8,
}

impl From<String> for Printed {
    fn from(text: String) -> Self {
        Self { text, status: 0 }
    }
}

/// `watch` takes `--json` or `--ndjson` (it prints one record per line
/// either way), and none of the paging flags or `--sync`: it reads
/// GitHub at every interval.
pub fn watch_flags(cli: &Cli) -> Result<()> {
    if cli.feed.after.is_some()
        || cli.feed.fields.is_some()
        || cli.feed.limit.is_some()
        || cli.feed.sync
    {
        return Err(Error::Usage(
            "`watch` takes none of --after, --fields, --limit or --sync: it reads GitHub at \
             every --interval"
                .into(),
        ));
    }
    Ok(())
}

/// `watch mine` takes `--after`, and `--json` or `--ndjson` as `watch pr`
/// does; no other output flag.
pub fn watch_mine_flags(cli: &Cli) -> Result<()> {
    if cli.feed.fields.is_some() || cli.feed.limit.is_some() || cli.feed.sync {
        return Err(Error::Usage(
            "`watch mine` takes none of --fields, --limit or --sync: it reads GitHub itself and \
             prints every event; for one page, use `next --following`"
                .into(),
        ));
    }
    Ok(())
}

/// One `watch mine` record as printed: the JSON line, or a line for
/// people. `now_ms`: for the age of an event.
pub fn watch_mine_line(record: &serde_json::Value, out: OutputMode, now_ms: i64) -> Option<String> {
    use gic_core::text::clean;
    if out != OutputMode::Human {
        return Some(record.to_string());
    }
    let text = |v: &serde_json::Value| clean(v.as_str().unwrap_or_default());
    match record["type"].as_str()? {
        "meta" => {
            let what = match &record["following"] {
                serde_json::Value::Null => "what I follow (how many is not known yet)".to_owned(),
                f => format!(
                    "{} of my PRs, {} PRs and {} issues I chose",
                    f["mine"], f["chosen_prs"], f["issues"]
                ),
            };
            Some(format!(
                "watching {what} (every {} s, at most {} s; about {} points an hour at most)",
                record["budget"]["mine_interval_secs"],
                record["timeout_secs"],
                record["budget"]["points_per_hour_estimate"]
            ))
        }
        "change" => {
            let at = record["at_ms"]
                .as_i64()
                .or_else(|| record["seen_ms"].as_i64())
                .map_or(String::new(), |at| gic_core::time::ago(now_ms, at));
            let place = match record["repo"].as_str() {
                Some(repo) => format!("{}#{}", clean(repo), record["number"]),
                None => format!("{} (repo not stored)", text(&record["pr"])),
            };
            let subject = text(&record["subject"]);
            let subject = match subject.get(..7) {
                Some(short)
                    if subject.len() == 40 && subject.bytes().all(|b| b.is_ascii_hexdigit()) =>
                {
                    short
                }
                _ => subject.as_str(),
            };
            let stands = match &record["standing"] {
                serde_json::Value::Null => String::new(),
                s => format!(
                    "  ({} · {})",
                    gic_core::standing::stage_word(&text(&s["stage"])),
                    text(&s["track"])
                ),
            };
            Some(format!(
                "{at}  {}  {place}  {subject}{stands}",
                text(&record["kind"])
            ))
        }
        "state" => Some(match record["state"].as_str()? {
            "github" => "reading GitHub".to_owned(),
            "cache" => "another gic reads GitHub; reading the cache".to_owned(),
            "details_failing" => format!(
                "the details of {} PRs cannot be read now: news of the merge queue can be missing",
                record["details_failing"]
            ),
            "rate_limited" => {
                let left = record["until_ms"].as_i64().map_or(0, |t| t - now_ms);
                format!(
                    "GitHub's rate limit: no read for {} s",
                    (left.max(0) + 999) / 1000
                )
            }
            "offline" => "no network; trying again".to_owned(),
            "host_error" => "GitHub answered with an error; trying again".to_owned(),
            "follow_file" => format!("{}: no news until it can", text(&record["follows_error"])),
            "repos_failing" => format!("{} repos cannot be read now", record["repos_failing"]),
            _ => return None,
        }),
        "end" => Some(format!(
            "{}: {} events, {} reads of GitHub{}",
            match record["outcome"].as_str().unwrap_or_default() {
                "timeout" => "timed out",
                "interrupted" => "stopped",
                _ => "ended with an error",
            },
            record["count"],
            record["syncs"],
            record["next"]
                .as_str()
                .map_or(String::new(), |c| format!(" · go on: --after {c}"))
        )),
        _ => None,
    }
}

/// One `watch` record as printed: the JSON line, or a line for people.
pub fn watch_line(record: &serde_json::Value, out: OutputMode) -> Option<String> {
    if out != OutputMode::Human {
        return Some(record.to_string());
    }
    match record["type"].as_str()? {
        "meta" => Some(format!(
            "watching {} until {} (every {} s, at most {} s)",
            record["pr"].as_str().unwrap_or_default(),
            record["until"].as_str().unwrap_or_default(),
            record["interval_secs"],
            record["timeout_secs"]
        )),
        "state" => {
            let c = &record["checks"];
            let failed = record["failed_checks"]
                .as_array()
                .filter(|a| !a.is_empty())
                .map_or(String::new(), |a| {
                    let names: Vec<&str> = a.iter().filter_map(|n| n.as_str()).collect();
                    format!(" ({})", names.join(", "))
                });
            // Why the checks are not finished, besides the ones that run.
            let not_done = c["not_done"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|code| code.as_str())
                        .filter(|code| *code != "running")
                        .map(gic_core::watch::not_done_words)
                        .collect::<Vec<_>>()
                })
                .filter(|a| !a.is_empty())
                .map_or(String::new(), |a| format!(" ({})", a.join("; ")));
            // What has not finished, apart as `gic ci` says it (#881):
            // only the parts that are not 0.
            let open: String = ["running", "queued", "pending"]
                .iter()
                .filter_map(|word| {
                    let n = c[*word].as_u64().filter(|n| *n > 0)?;
                    Some(format!(", {n} {word}"))
                })
                .collect();
            Some(format!(
                "{} · checks: {} passed, {} failed{failed}{open} of {}{not_done} · {}",
                record["pr_state"].as_str().unwrap_or_default(),
                c["passed"],
                c["failed"],
                c["total"],
                record["verdict"].as_str().unwrap_or_default()
            ))
        }
        "end" => Some(format!(
            "{} after {} reads",
            match record["outcome"].as_str().unwrap_or_default() {
                "reached" => "reached",
                "pr_closed" => "the PR closed first",
                "pr_merged" => "the PR merged first",
                _ => "timed out",
            },
            record["polls"]
        )),
        _ => None,
    }
}

/// Run one headless command and return what it prints. `source` opens the
/// account's cache, after reading from the host what `Fetch` names.
pub async fn run<F, Fut>(cli: &Cli, out: OutputMode, source: F) -> Result<Printed>
where
    F: FnOnce(Fetch) -> Fut,
    Fut: std::future::Future<Output = Result<feeds::Source>>,
{
    let Some(command) = &cli.command else {
        return Err(Error::Internal("no command to run".into()));
    };
    // NEX-245: the commands say in `meta` where a bare number's repo
    // came from.
    let source = |fetch| {
        let read = source(fetch);
        async move {
            let mut src = read.await?;
            src.repo_from.clone_from(&cli.repo_from);
            Ok(src)
        }
    };
    let feed = matches!(
        command,
        Command::Activity(_) | Command::Landed(_) | Command::Sync(_)
    );
    let status = matches!(command, Command::Pr(PrCommand::Status(_)));
    let overlap = matches!(command, Command::Pr(PrCommand::Overlap(_)));
    let paging = cli.feed.after.is_some() || cli.feed.fields.is_some() || cli.feed.limit.is_some();
    if overlap && (paging || cli.feed.sync) {
        return Err(Error::Usage(
            "`pr overlap` reads only the cache and prints every group: it takes --json or \
             --ndjson, and none of --after, --fields, --limit or --sync; run `gic sync` first \
             for fresh data"
                .into(),
        ));
    }
    let xray = matches!(
        command,
        Command::Xray(gic_core::grammar::XrayCommand::Pr(_))
    );
    // NEX-234: every section whole, or say why.
    let xray_path = matches!(
        command,
        Command::Xray(gic_core::grammar::XrayCommand::Path(_))
    );
    if xray_path && paging {
        return Err(Error::Usage(
            "`xray path` prints every section: it takes --since, --sync, --json and --ndjson; \
             --after, --fields and --limit work only with the list commands"
                .into(),
        ));
    }
    // NEX-345: files a page, at most GitHub's 300.
    let compare = match command {
        Command::Xray(gic_core::grammar::XrayCommand::Compare(args)) => Some(args),
        _ => None,
    };
    if compare.is_some() && cli.feed.fields.is_some() {
        return Err(Error::Usage(
            "`xray compare` takes --all, --after, --limit, --sync, --json and --ndjson; \
             --fields works only with `activity`, `landed` and `search`"
                .into(),
        ));
    }
    let most = gic_core::agent::COMPARE_PAGE_MAX;
    if compare.is_some() && cli.feed.limit.is_some_and(|n| !(1..=most).contains(&n)) {
        return Err(Error::Usage(format!(
            "`xray compare --limit` takes 1 to {most} files"
        )));
    }
    if xray && cli.feed.fields.is_some() {
        return Err(Error::Usage(
            "`xray pr` takes --after, --limit, --sync, --json and --ndjson; --fields works only \
             with `activity`, `landed` and `search`"
                .into(),
        ));
    }
    // A page of commits (NEX-228): GitHub lists at most 250.
    let most = gic_core::xray::MAX_COMMITS as usize;
    if xray && cli.feed.limit.is_some_and(|n| !(1..=most).contains(&n)) {
        return Err(Error::Usage(format!(
            "`xray pr --limit` takes 1 to {most} commits"
        )));
    }
    let threads = matches!(command, Command::Pr(PrCommand::Threads(_)));
    if threads && (cli.feed.fields.is_some() || cli.feed.limit.is_some()) {
        return Err(Error::Usage(
            "`pr threads` takes --after, --sync and --max-bytes; --fields and --limit work \
             only with `activity`, `landed` and `search`"
                .into(),
        ));
    }
    // `ci rerun` and `ci failures` print records and always read GitHub.
    let rerun = matches!(
        command,
        Command::Ci(gic_core::grammar::CiArgs {
            action: Some(
                gic_core::grammar::CiAction::Rerun(_) | gic_core::grammar::CiAction::Failures(_)
            ),
            ..
        })
    );
    // Review writes (NEX-45) print records and always read GitHub.
    let write = match command {
        Command::Pr(p) => p.write(),
        _ => None,
    };
    if write.is_some() && (paging || cli.feed.sync) {
        return Err(Error::Usage(
            "review writes take --ndjson or --json, and none of --after, --fields, --limit \
             or --sync: they always read GitHub"
                .into(),
        ));
    }
    if let Some(call) = write {
        let target = gic_core::grammar::PrTarget::parse(&call.pr)?;
        if call.kind.needs_body() && call.text.body.is_none() && call.text.body_file.is_none() {
            return Err(Error::Usage(format!(
                "`{}` needs a text: --body TEXT or --body-file PATH (- reads stdin)",
                gic_core::writes::command(call.kind)
            )));
        }
        let src = source(Fetch::Write { target, call }).await?;
        let Some(report) = &src.write else {
            return Err(Error::Internal("the write was not planned".into()));
        };
        // After a send, the result must reach the caller: an error here
        // reads as "nothing was sent", and a retry sends again (NEX-210).
        // Trust labels it cannot read are `unknown`.
        let vis = match src.cache.visibility().await {
            Ok(vis) => vis,
            Err(e) if report.outcome.is_some() => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "repo visibility unread after a send: {}",
                    e.log_text()
                );
                gic_core::records::Visibility::default()
            }
            Err(e) => return Err(e),
        };
        return Ok(Printed {
            text: feeds::write(
                report,
                out,
                (&src.account, src.repo_from.as_deref()),
                src.now_ms,
                &vis,
            ),
            status: report.exit_status(),
        });
    }
    // NEX-425: issue writes print records and always read GitHub.
    let issue_write = match command {
        Command::Issue(i) => i.write(),
        _ => None,
    };
    if issue_write.is_some() && (paging || cli.feed.sync) {
        return Err(Error::Usage(
            "issue writes take --ndjson or --json, and none of --after, --fields, --limit \
             or --sync: they always read GitHub"
                .into(),
        ));
    }
    if let Some(call) = issue_write {
        let target = gic_core::grammar::IssueTarget::parse(&call.issue)?;
        let comment = call.request.kind == Some(gic_core::issue_writes::Kind::Comment);
        if comment && call.text.body.is_none() && call.text.body_file.is_none() {
            return Err(Error::Usage(
                "`issue comment` needs a text: --body TEXT or --body-file PATH (- reads stdin)"
                    .into(),
            ));
        }
        let src = source(Fetch::IssueWrite { target, call }).await?;
        let Some(report) = &src.issue_write else {
            return Err(Error::Internal("the issue write was not planned".into()));
        };
        // The write may be sent already: its result must print. A failed
        // read only makes a duplicate's repo `unknown` (#621).
        let vis = src.cache.visibility().await.unwrap_or_else(|e| {
            tracing::warn!(code = ?e.code(), "repo visibility not read for an issue write");
            gic_core::records::Visibility::default()
        });
        return Ok(Printed {
            text: issues::write(report, out, &src, &vis),
            status: report.exit_status(),
        });
    }
    let issue_read = matches!(
        command,
        Command::Issue(
            IssueCommand::List(_)
                | IssueCommand::Show(_)
                | IssueCommand::Status(_)
                | IssueCommand::Triage(_)
        )
    );
    if let Command::Issue(IssueCommand::Triage(_)) = command {
        if cli.feed.after.is_some() || cli.feed.fields.is_some() {
            return Err(Error::Usage(
                "`issue triage` prints the queue from the top: --limit N cuts it; it takes \
                 --sync, --json and --ndjson, and none of --after or --fields"
                    .into(),
            ));
        }
        if cli
            .feed
            .limit
            .is_some_and(|n| !(1..=gic_core::issue_records::TRIAGE_MAX).contains(&n))
        {
            return Err(Error::Usage(format!(
                "`issue triage --limit` takes 1 to {} rows",
                gic_core::issue_records::TRIAGE_MAX
            )));
        }
    } else if let Command::Issue(IssueCommand::List(_)) = command {
        if cli.feed.after.is_some() || cli.feed.fields.is_some() {
            return Err(Error::Usage(
                "`issue list` prints a tab from the top: --limit N cuts it; it takes --sync, \
                 --json and --ndjson, and none of --after or --fields"
                    .into(),
            ));
        }
        if cli
            .feed
            .limit
            .is_some_and(|n| !(1..=gic_core::issue_records::LIST_MAX).contains(&n))
        {
            return Err(Error::Usage(format!(
                "`issue list --limit` takes 1 to {} rows",
                gic_core::issue_records::LIST_MAX
            )));
        }
    } else if issue_read && paging {
        return Err(Error::Usage(
            "`issue show` and `issue status` print one issue: they take --sync, --json and \
             --ndjson; --after, --fields and --limit work only with the list commands"
                .into(),
        ));
    }
    // NEX-236: `pr show`, `pr list` and `agent-context`.
    let show = matches!(command, Command::Pr(PrCommand::Show(_)));
    if show && paging {
        return Err(Error::Usage(
            "`pr show` prints one PR: it takes --sync, --max-bytes, --json and --ndjson; \
             --after, --fields and --limit work only with the list commands"
                .into(),
        ));
    }
    let list = matches!(command, Command::Pr(PrCommand::List(_)));
    if list && cli.feed.after.is_some() {
        return Err(Error::Usage(
            "`pr list` prints a section from the top: --limit N cuts it; --after works only \
             with `activity`"
                .into(),
        ));
    }
    let context = matches!(command, Command::AgentContext(_));
    if context && paging {
        return Err(Error::Usage(
            "`agent-context` prints one bounded document: it takes --sync, --max-bytes, \
             --format, --json and --ndjson; --after, --fields and --limit work only with the \
             list commands"
                .into(),
        ));
    }
    // NEX-403: `ci` (the board) and `ci <PR>` (one PR's checks).
    let ci_view = matches!(
        command,
        Command::Ci(gic_core::grammar::CiArgs { action: None, .. })
    );
    if ci_view && paging {
        return Err(Error::Usage(
            "`ci` and `ci <PR>` print everything they hold: they take --sync, --json and \
             --ndjson; --after, --fields and --limit work only with the list commands"
                .into(),
        ));
    }
    // NEX-404: only one PR's checks are cut to those that need a look.
    if let Command::Ci(args) = command
        && args.needs_look
        && (args.action.is_some() || args.pr.is_none())
    {
        return Err(Error::Usage(
            "--needs-look works only with `ci <PR>`: the board lists only the checks that \
             need a look already"
                .into(),
        ));
    }
    let search = matches!(command, Command::Search(_));
    let next = matches!(command, Command::Next(_));
    let following = matches!(command, Command::Next(a) if a.following);
    if next && (cli.feed.fields.is_some() || (cli.feed.after.is_some() && !following)) {
        return Err(Error::Usage(
            "`next` prints the queue from the top: --limit N cuts it; --after works with \
             `next --following` (and `activity`), --fields with `activity`, `landed` and \
             `search`"
                .into(),
        ));
    }
    let shipped = matches!(command, Command::Shipped(_));
    if shipped && paging {
        return Err(Error::Usage(
            "`shipped` prints every count and PR of its window: it takes --sync, --json and \
             --ndjson; --after, --fields and --limit work only with the list commands"
                .into(),
        ));
    }
    // NEX-440: one line from the cache only; never a read of GitHub.
    let status_line = matches!(command, Command::Status(_));
    if status_line && (paging || cli.feed.sync) {
        return Err(Error::Usage(
            "`status` reads only the cache and prints one line or its records: it takes \
             --line, --json or --ndjson; run `gic shipped --sync` for a fresh census"
                .into(),
        ));
    }
    if let Command::Status(args) = command
        && args.line
        && (cli.json || cli.feed.ndjson)
    {
        return Err(Error::Usage(
            "`status --line` prints the line as text: drop --json and --ndjson, or drop \
             --line for the records"
                .into(),
        ));
    }
    // `search` reads only the cache; `gic sync` first refreshes it.
    if search && cli.feed.sync {
        return Err(Error::Usage(
            "`search` reads only the cache: run `gic sync` first for fresh data".into(),
        ));
    }
    if status && paging {
        return Err(Error::Usage(
            "`pr status` prints one record: --after, --fields and --limit work only with \
             `activity` and `landed`"
                .into(),
        ));
    }
    if rerun && (paging || cli.feed.sync) {
        return Err(Error::Usage(
            "`ci rerun` and `ci failures` take --ndjson or --json, and none of --after, \
             --fields, --limit or --sync: they always read GitHub"
                .into(),
        ));
    }
    if !feed
        && !status
        && !threads
        && !rerun
        && !search
        && !next
        && !overlap
        && !xray
        && compare.is_none()
        && !xray_path
        && !show
        && !list
        && !context
        && !ci_view
        && !issue_read
        && !shipped
        && !status_line
        && cli.feed_flags()
    {
        return Err(Error::Usage(
            "--ndjson, --after, --fields, --limit and --sync work only with the commands that \
             print records: `activity`, `landed`, `search`, `next`, `pr status`, `pr show`, \
             `pr list`, `pr threads`, `pr overlap`, `xray pr`, `xray compare`, `xray path`, \
             `agent-context`, `ci`, `ci <PR>`, `ci rerun`, \
             `ci failures`, `sync`, `issue list`, `issue show`, `issue status`, `shipped`, \
             `status`, the review writes and the issue writes"
                .into(),
        ));
    }
    match command {
        Command::Pr(PrCommand::List(args)) => {
            if let Some(f) = &cli.feed.fields {
                gic_core::agent::check_fields("pr list", f)?;
            }
            let src = source(if cli.feed.sync {
                Fetch::List(args.clone())
            } else {
                Fetch::Nothing
            })
            .await?;
            feeds::pr_list(args, &cli.options(), out, &src)
                .await
                .map(Printed::from)
        }
        Command::AgentContext(args) => {
            gic_core::context::check_budget(args.max_bytes)?;
            let target = gic_core::grammar::PrTarget::parse(&args.pr)?;
            let src = source(if cli.feed.sync {
                Fetch::Context {
                    target: target.clone(),
                    max_bytes: feeds::context_failures_budget(args.max_bytes),
                }
            } else {
                Fetch::Nothing
            })
            .await?;
            let format = if cli.feed.ndjson {
                feeds::ContextOut::Ndjson
            } else if cli.json || args.format == gic_core::grammar::ContextFormat::Json {
                feeds::ContextOut::Json
            } else {
                feeds::ContextOut::Md
            };
            feeds::agent_context(&target, args, format, &src)
                .await
                .map(Printed::from)
        }
        Command::Ci(args) => match &args.action {
            Some(gic_core::grammar::CiAction::Failures(f)) => {
                gic_core::failures::check_budget(f.max_bytes)?;
                let target = gic_core::grammar::PrTarget::parse(&f.pr)?;
                let src = source(Fetch::Failures {
                    target,
                    max_bytes: f.max_bytes,
                })
                .await?;
                let Some(report) = &src.failures else {
                    return Err(Error::Internal("the failures were not read".into()));
                };
                Ok(Printed::from(feeds::failures(
                    report,
                    out,
                    (&src.account, src.repo_from.as_deref()),
                    src.now_ms,
                    &src.cache.visibility().await?,
                )))
            }
            Some(gic_core::grammar::CiAction::Rerun(r)) => {
                let target = gic_core::grammar::PrTarget::parse(&r.pr)?;
                let src = source(Fetch::Rerun {
                    target,
                    confirm: r.confirm.clone(),
                })
                .await?;
                let Some(report) = &src.rerun else {
                    return Err(Error::Internal("the re-run did not run".into()));
                };
                Ok(Printed {
                    text: feeds::rerun(
                        report,
                        out,
                        (&src.account, src.repo_from.as_deref()),
                        src.now_ms,
                        &src.cache.visibility().await?,
                    ),
                    status: report.exit_status(),
                })
            }
            None => match &args.pr {
                None => {
                    let src = source(if cli.feed.sync {
                        Fetch::Board
                    } else {
                        Fetch::Nothing
                    })
                    .await?;
                    feeds::ci_board(out, &src).await.map(Printed::from)
                }
                Some(pr) => {
                    let target = gic_core::grammar::PrTarget::parse(pr)?;
                    let src = source(if cli.feed.sync {
                        Fetch::Detail(target.clone())
                    } else {
                        Fetch::Nothing
                    })
                    .await?;
                    feeds::ci_checks(&target, args.needs_look, out, &src)
                        .await
                        .map(Printed::from)
                }
            },
        },
        Command::Pr(
            PrCommand::Approve(_)
            | PrCommand::RequestChanges(_)
            | PrCommand::Comment(_)
            | PrCommand::Reply(_)
            | PrCommand::Resolve(_)
            | PrCommand::Unresolve(_)
            | PrCommand::Ready(_)
            | PrCommand::Draft(_)
            | PrCommand::RequestReview(_)
            | PrCommand::Merge(_)
            | PrCommand::Close(_)
            | PrCommand::Reopen(_),
        ) => Err(Error::Internal("a review write was not run".into())),
        Command::Issue(IssueCommand::List(args)) => {
            let src = source(if cli.feed.sync {
                Fetch::IssueList(args.clone())
            } else {
                Fetch::Nothing
            })
            .await?;
            issues::list(args, cli.feed.limit, out, &src)
                .await
                .map(Printed::from)
        }
        Command::Issue(IssueCommand::Triage(args)) => {
            let src = source(if cli.feed.sync {
                Fetch::Triage
            } else {
                Fetch::Nothing
            })
            .await?;
            issues::triage(args, cli.feed.limit, out, &src)
                .await
                .map(Printed::from)
        }
        Command::Issue(IssueCommand::Status(args)) => {
            let target = gic_core::grammar::IssueTarget::parse(&args.issue)?;
            let src = source(if cli.feed.sync {
                Fetch::Issue(target.clone())
            } else {
                Fetch::Nothing
            })
            .await?;
            issues::status(&target, out, &src).await.map(Printed::from)
        }
        Command::Issue(IssueCommand::Show(args)) => {
            gic_core::threads::check_budget(args.max_bytes)?;
            let target = gic_core::grammar::IssueTarget::parse(&args.issue)?;
            let src = source(if cli.feed.sync {
                Fetch::Issue(target.clone())
            } else {
                Fetch::Nothing
            })
            .await?;
            issues::show(&target, (args.max_bytes, args.include_hidden), out, &src)
                .await
                .map(Printed::from)
        }
        Command::Issue(
            IssueCommand::Comment(_)
            | IssueCommand::Label(_)
            | IssueCommand::Assign(_)
            | IssueCommand::Close(_)
            | IssueCommand::Reopen(_)
            | IssueCommand::Transfer(_),
        ) => Err(Error::Internal("an issue write was not run".into())),
        Command::Pr(PrCommand::Show(args)) => {
            gic_core::threads::check_budget(args.max_bytes)?;
            let target = gic_core::grammar::PrTarget::parse(&args.pr)?;
            let src = source(if cli.feed.sync {
                Fetch::Detail(target.clone())
            } else {
                Fetch::Nothing
            })
            .await?;
            feeds::pr_show(&target, (args.max_bytes, args.include_hidden), out, &src)
                .await
                .map(Printed::from)
        }
        Command::Pr(PrCommand::Threads(args)) => {
            gic_core::threads::check_budget(args.max_bytes)?;
            let target = gic_core::grammar::PrTarget::parse(&args.pr)?;
            let after = cli
                .feed
                .after
                .as_deref()
                .map(gic_core::threads::Cursor::parse)
                .transpose()?;
            let src = source(if cli.feed.sync {
                Fetch::Detail(target.clone())
            } else {
                Fetch::Nothing
            })
            .await?;
            feeds::threads(&target, args, after, out, &src)
                .await
                .map(Printed::from)
        }
        // Both refuse --sync: a not-cached hint names `gic sync`.
        Command::Pr(PrCommand::Overlap(args)) => {
            let src = source(Fetch::Nothing)
                .await
                .map_err(Error::for_cache_only)?;
            feeds::overlap(args, out, &src)
                .await
                .map(Printed::from)
                .map_err(Error::for_cache_only)
        }
        Command::Xray(gic_core::grammar::XrayCommand::Pr(args)) => {
            let target = gic_core::grammar::PrTarget::parse(&args.pr)?;
            let after = cli
                .feed
                .after
                .as_deref()
                .map(gic_core::xray::Cursor::parse)
                .transpose()?;
            let src = source(if cli.feed.sync {
                Fetch::Xray(target.clone())
            } else {
                Fetch::Nothing
            })
            .await?;
            feeds::xray(&target, (after.as_ref(), cli.feed.limit), out, &src)
                .await
                .map(Printed::from)
        }
        Command::Xray(gic_core::grammar::XrayCommand::Compare(args)) => {
            let target = gic_core::grammar::PrTarget::parse(&args.pr)?;
            // A bad version or cursor reads nothing first.
            gic_core::xray::pair::Named::parse(&args.a)?;
            gic_core::xray::pair::Named::parse(&args.b)?;
            let after = cli
                .feed
                .after
                .as_deref()
                .map(gic_core::agent::CompareCursor::parse)
                .transpose()?;
            let src = source(if cli.feed.sync {
                Fetch::XrayCompare {
                    target: target.clone(),
                    a: args.a.clone(),
                    b: args.b.clone(),
                }
            } else {
                Fetch::Nothing
            })
            .await?;
            feeds::xray_compare(
                &target,
                args,
                (after.as_ref(), cli.feed.limit),
                cli.feed.sync,
                out,
                &src,
            )
            .await
            .map(Printed::from)
        }
        Command::Xray(gic_core::grammar::XrayCommand::Path(args)) => {
            let ask =
                gic_core::xray::path::Ask::new(&args.repo, &args.path, args.since.as_deref())?;
            let src = source(if cli.feed.sync {
                Fetch::XrayPath(ask.clone())
            } else {
                Fetch::Nothing
            })
            .await?;
            feeds::xray_path(&ask, out, &src).await.map(Printed::from)
        }
        Command::Pr(PrCommand::Status(args)) => {
            let target = gic_core::grammar::PrTarget::parse(&args.pr)?;
            let fetch = if cli.feed.sync {
                Fetch::Pr(target.clone())
            } else {
                Fetch::Nothing
            };
            let src = source(fetch).await?;
            feeds::pr_status(&target, out, &src)
                .await
                .map(Printed::from)
        }
        Command::Sync(args) => {
            if cli.feed.after.is_some()
                || cli.feed.fields.is_some()
                || cli.feed.limit.is_some()
                || cli.feed.sync
            {
                return Err(Error::Usage(
                    "`sync` takes none of --after, --fields, --limit or --sync: it always \
                     reads the host"
                        .into(),
                ));
            }
            let src = source(Fetch::All(args.clone())).await?;
            let Some(report) = &src.sync else {
                return Err(Error::Internal("the sync did not run".into()));
            };
            Ok(Printed {
                text: feeds::sync(
                    report,
                    out,
                    &src.account,
                    src.now_ms,
                    &src.cache.visibility().await?,
                ),
                status: report.exit_status(),
            })
        }
        Command::Activity(args) => {
            let query = feeds::query(args.filter.as_deref())?;
            let src = source(world(cli.feed.sync, args.repo.as_deref())).await?;
            feeds::activity(args, query, &cli.options(), out, &src)
                .await
                .map(Printed::from)
        }
        // What changed on what I follow (NEX-438, ADR 0036). A cursor that
        // gic did not give is a usage error before any read.
        Command::Next(args) if args.following => {
            let after = (cli.feed.after.as_deref())
                .map(gic_core::agent::Cursor::parse)
                .transpose()?;
            let src = source(if cli.feed.sync {
                Fetch::Following
            } else {
                Fetch::Nothing
            })
            .await?;
            feeds::following(after, cli.feed.limit, out, &src)
                .await
                .map(Printed::from)
        }
        Command::Next(_) => {
            let src = source(if cli.feed.sync {
                Fetch::Next
            } else {
                Fetch::Nothing
            })
            .await?;
            feeds::next(cli.feed.limit, out, &src)
                .await
                .map(Printed::from)
        }
        Command::Shipped(args) => {
            if (args.format.is_some() || args.receipt) && (cli.json || cli.feed.ndjson) {
                return Err(Error::Usage(
                    "`shipped --format md` and `--receipt` print text to share: drop --json \
                     and --ndjson, or drop them for records"
                        .into(),
                ));
            }
            let src = source(if cli.feed.sync {
                Fetch::Shipped(args.since)
            } else {
                Fetch::Nothing
            })
            .await?;
            feeds::shipped(args, out, &src).await.map(Printed::from)
        }
        Command::Status(args) => {
            let src = source(Fetch::Nothing)
                .await
                .map_err(Error::for_cache_only)?;
            feeds::status(args, out, &src)
                .await
                .map(Printed::from)
                .map_err(Error::for_cache_only)
        }
        Command::Search(args) => {
            let src = source(Fetch::Nothing)
                .await
                .map_err(Error::for_cache_only)?;
            feeds::search(args, &cli.options(), out, &src)
                .await
                .map(Printed::from)
                .map_err(Error::for_cache_only)
        }
        Command::Landed(args) => {
            let query = feeds::query(args.filter.as_deref())?;
            let src = source(world(cli.feed.sync, args.repo.as_deref())).await?;
            feeds::landed(args, query, &cli.options(), out, &src)
                .await
                .map(Printed::from)
        }
        Command::Schema(args) => {
            let command = (!args.command.is_empty()).then(|| args.command.join(" "));
            let doc = gic_core::records::document(command.as_deref())?;
            Ok(Printed {
                text: match out {
                    OutputMode::Human => serde_json::to_string_pretty(&doc),
                    OutputMode::Json | OutputMode::Ndjson => serde_json::to_string(&doc),
                }
                .map_err(|e| Error::Internal(format!("the schema does not print: {e}")))?,
                status: 0,
            })
        }
        // `watch` streams its lines: the binary runs it (`watch_flags`).
        Command::Watch(_) => Err(Error::Internal("watch runs before this point".into())),
        // It needs no account, cache or config: the binary runs it
        // first (`skill::install`).
        Command::Skill(_) => Err(Error::Internal("skill runs before this point".into())),
        // It needs no account, cache or config: the binary prints it.
        Command::Config(_) => Err(Error::Internal("config runs before this point".into())),
        // It needs no account, cache or config: the binary runs it.
        Command::Stats(_) => Err(Error::Internal("stats runs before this point".into())),
        // It serves until stdin closes: the binary runs it (`gic_mcp`).
        Command::Mcp(_) => Err(Error::Internal("mcp runs before this point".into())),
        // It opens the TUI and reads nothing of the user's: the binary
        // runs it before the config, the log and the cache.
        Command::Demo => Err(Error::Internal("demo runs before this point".into())),
        // It needs no account, cache or config: the binary prints it.
        Command::Completions(_) => {
            Err(Error::Internal("completions runs before this point".into()))
        }
        // NEX-422: a view of the TUI; the CLI's issue commands come later.
        Command::Issues => Err(Error::Usage(
            "issues is a view of the TUI: run gic, then press I or type :issues".into(),
        )),
        // Doctor must run even when the config is broken, so the binary
        // runs it before loading the config (`crates/gic/src/doctor.rs`).
        Command::Doctor(_) => Err(Error::Internal("doctor runs before this point".into())),
    }
}

fn world(sync: bool, repo: Option<&str>) -> Fetch {
    if sync {
        Fetch::World(repo.map(str::to_owned))
    } else {
        Fetch::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-449: the line for a person names the path's first stage "PR",
    /// as the TUI does; the record keeps the code.
    #[test]
    fn a_followed_change_names_the_first_stage_pr() {
        let record = serde_json::json!({
            "type": "change", "at_ms": 0, "repo": "o/r", "number": 7,
            "kind": "ci_failed", "subject": "test",
            "standing": { "stage": "review", "track": "off" }
        });
        let line = watch_mine_line(&record, OutputMode::Human, 0).unwrap();
        assert!(line.ends_with("  (PR · off)"), "{line}");
        let json = watch_mine_line(&record, OutputMode::Json, 0).unwrap();
        assert!(json.contains(r#""stage":"review""#), "{json}");
    }

    /// #692: a `state` line for people says why the checks are not
    /// finished when none runs; `running` is in the counts already.
    #[test]
    fn a_watch_state_line_says_why_the_checks_are_not_finished() {
        let state = |not_done: &[&str]| {
            serde_json::json!({
                "type": "state", "pr_state": "open", "verdict": "blocked",
                "failed_checks": [],
                "checks": { "passed": 2, "failed": 0, "running": 0, "total": 2,
                            "not_done": not_done },
            })
        };
        let line = |not_done: &[&str]| watch_line(&state(not_done), OutputMode::Human).unwrap();
        assert_eq!(
            line(&["workflows_waiting_approval", "required_checks_missing"]),
            "open · checks: 2 passed, 0 failed of 2 (workflows wait for approval; \
             a required check has not reported) · blocked"
        );
        let plain = "open · checks: 2 passed, 0 failed of 2 · blocked";
        assert_eq!(line(&[]), plain);
        assert_eq!(line(&["running"]), plain);
    }

    /// #881: the line says what runs, waits to start and is pending
    /// apart, as `gic ci` does, and only the parts that are not 0.
    #[test]
    fn a_watch_state_line_splits_running_queued_and_pending() {
        let line = |running: u64, queued: u64, pending: u64| {
            let record = serde_json::json!({
                "type": "state", "pr_state": "open", "verdict": "blocked",
                "failed_checks": [],
                "checks": { "passed": 1, "failed": 0, "running": running,
                            "queued": queued, "pending": pending, "total": 5,
                            "not_finished": running + queued + pending,
                            "not_done": ["running"] },
            });
            watch_line(&record, OutputMode::Human).unwrap()
        };
        assert_eq!(
            line(1, 2, 1),
            "open · checks: 1 passed, 0 failed, 1 running, 2 queued, 1 pending of 5 · blocked"
        );
        assert_eq!(
            line(0, 4, 0),
            "open · checks: 1 passed, 0 failed, 4 queued of 5 · blocked"
        );
        assert_eq!(
            line(0, 0, 4),
            "open · checks: 1 passed, 0 failed, 4 pending of 5 · blocked"
        );
    }
    use clap::CommandFactory;

    const FEED: [&str; 5] = ["after", "fields", "limit", "ndjson", "sync"];

    /// One valid command line for each command that runs (the words
    /// after `gic`), with the feed flags it takes (NEX-224).
    const COMMANDS: &[(&[&str], &[&str])] = &[
        (
            &["activity"],
            &["after", "fields", "limit", "ndjson", "sync"],
        ),
        (&["landed"], &["fields", "ndjson", "sync"]),
        (&["search", "x"], &["fields", "limit", "ndjson"]),
        (&["next"], &["after", "limit", "ndjson", "sync"]),
        (&["pr", "list"], &["fields", "limit", "ndjson", "sync"]),
        (&["pr", "show", "o/r#1"], &["ndjson", "sync"]),
        (&["pr", "status", "o/r#1"], &["ndjson", "sync"]),
        (&["pr", "threads", "o/r#1"], &["after", "ndjson", "sync"]),
        (&["pr", "overlap"], &["ndjson"]),
        (&["pr", "approve", "o/r#1"], &["ndjson"]),
        (&["pr", "request-changes", "o/r#1"], &["ndjson"]),
        (&["pr", "comment", "o/r#1"], &["ndjson"]),
        (&["pr", "reply", "o/r#1", "T"], &["ndjson"]),
        (&["pr", "resolve", "o/r#1", "T"], &["ndjson"]),
        (&["pr", "unresolve", "o/r#1", "T"], &["ndjson"]),
        (&["pr", "ready", "o/r#1"], &["ndjson"]),
        (&["pr", "draft", "o/r#1"], &["ndjson"]),
        (&["pr", "request-review", "o/r#1", "me"], &["ndjson"]),
        (&["pr", "merge", "o/r#1"], &["ndjson"]),
        (&["pr", "close", "o/r#1"], &["ndjson"]),
        (&["pr", "reopen", "o/r#1"], &["ndjson"]),
        (&["issue", "list"], &["limit", "ndjson", "sync"]),
        (&["issue", "show", "o/r#1"], &["ndjson", "sync"]),
        (&["issue", "status", "o/r#1"], &["ndjson", "sync"]),
        (&["issue", "triage"], &["limit", "ndjson", "sync"]),
        (&["issue", "comment", "o/r#1"], &["ndjson"]),
        (&["issue", "label", "o/r#1"], &["ndjson"]),
        (&["issue", "assign", "o/r#1"], &["ndjson"]),
        (&["issue", "close", "o/r#1"], &["ndjson"]),
        (&["issue", "reopen", "o/r#1"], &["ndjson"]),
        (&["issue", "transfer", "o/r#1", "o/s"], &["ndjson"]),
        (
            &["xray", "pr", "o/r#1"],
            &["after", "limit", "ndjson", "sync"],
        ),
        (
            &["xray", "compare", "o/r#1", "v1", "v2"],
            &["after", "limit", "ndjson", "sync"],
        ),
        (&["xray", "path", "o/r", "src"], &["ndjson", "sync"]),
        (&["agent-context", "o/r#1"], &["ndjson", "sync"]),
        (&["shipped"], &["ndjson", "sync"]),
        (&["status"], &["ndjson"]),
        (&["ci", "rerun", "o/r#1"], &["ndjson"]),
        (&["ci", "failures", "o/r#1"], &["ndjson"]),
        (&["ci", "o/r#1"], &["ndjson", "sync"]),
        (&["ci"], &["ndjson", "sync"]),
        (&["sync"], &["ndjson"]),
        (&["watch", "pr", "o/r#1", "--until", "checks"], &["ndjson"]),
        (&["watch", "mine"], &["after", "ndjson"]),
        (&["doctor"], &[]),
        (&["schema"], &[]),
        (&["skill", "install"], &[]),
        (&["skill", "uninstall"], &[]),
        (&["config", "example"], &[]),
        (&["config", "import-gh-dash"], &[]),
        (&["stats", "forget"], &[]),
        (&["mcp"], &[]),
        (&["demo"], &[]),
        (&["completions", "zsh"], &[]),
        // NEX-422: a view of the TUI; it takes no feed flag.
        (&["issues"], &[]),
    ];

    /// The command words of a command line: up to the first argument.
    fn words(line: &[&str]) -> Vec<String> {
        let mut cmd = Cli::command();
        let mut out = Vec::new();
        for w in line {
            let Some(sub) = cmd.find_subcommand(w).cloned() else {
                break;
            };
            out.push((*w).to_owned());
            cmd = sub;
        }
        out
    }

    /// Every command path in the tree, the root as `[]`.
    fn paths(cmd: &clap::Command, at: &[String], all: &mut Vec<Vec<String>>) {
        all.push(at.to_vec());
        for sub in cmd.get_subcommands().filter(|s| s.get_name() != "help") {
            let mut next = at.to_vec();
            next.push(sub.get_name().to_owned());
            paths(sub, &next, all);
        }
    }

    /// The feed flags a help page lists as options.
    fn shown(path: &[String]) -> Vec<&'static str> {
        let mut root = Cli::command();
        root.build();
        let mut cmd = &mut root;
        for w in path {
            cmd = cmd.find_subcommand_mut(w).unwrap();
        }
        let text = cmd.render_long_help().to_string();
        FEED.into_iter()
            .filter(|f| {
                text.lines().any(|l| {
                    l.strip_prefix(&format!("      --{f}"))
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '<']))
                })
            })
            .collect()
    }

    /// NEX-398: each command's help gives its own `--limit` and
    /// `--after`, not the list of every command's.
    #[test]
    fn limit_and_after_help_speak_of_their_own_command() {
        let help = |path: &[&str]| {
            let mut root = Cli::command();
            root.build();
            let mut cmd = &mut root;
            for w in path {
                cmd = cmd.find_subcommand_mut(w).unwrap();
            }
            cmd.render_long_help().to_string()
        };
        let next = help(&["next"]);
        assert!(next.contains("Only the first N rows, 1 to 2000"), "{next}");
        assert!(
            next.contains("With --following: only the changes after this cursor"),
            "{next}"
        );
        assert!(!next.contains("xray"), "{next}");
        let xray = help(&["xray", "pr"]);
        assert!(
            xray.contains("At most N commits per page, 1 to 250"),
            "{xray}"
        );
        assert!(
            xray.contains("Only the commits after this cursor"),
            "{xray}"
        );
        assert!(!xray.contains("activity:"), "{xray}");
        let threads = help(&["pr", "threads"]);
        assert!(
            threads.contains("Only the threads with a comment since this cursor"),
            "{threads}"
        );
    }

    /// NEX-224: `gic --help` says where to start, what "sections" and
    /// "my world" mean, and lists GIC_ALLOW_WRITES; `gic ci --help` says
    /// what `ci` and `ci <PR>` print (NEX-403).
    #[test]
    fn root_help_says_where_to_start_and_what_its_words_mean() {
        let mut root = Cli::command();
        root.build();
        let help = root.render_long_help().to_string();
        assert!(
            help.contains("Start here: `gic doctor` checks the setup, then `gic` opens the TUI."),
            "{help}"
        );
        assert!(
            // A first run has no config: the default sections count too.
            help.contains(
                "Sections are the PR lists of the TUI: GitHub searches, the defaults or the \
                 [[sections]] in the config."
            ),
            "{help}"
        );
        assert!(help.contains("My world is the repos of the PRs"), "{help}");
        // A followed change's repo is in it until the change ends (NEX-438).
        assert!(
            help.contains("and the repos of what you follow, until it ends:"),
            "{help}"
        );
        assert!(help.contains("  GIC_ALLOW_WRITES "), "{help}");
        let ci = root.find_subcommand_mut("ci").unwrap().render_long_help();
        assert!(
            ci.to_string().contains("`gic ci` prints the CI board"),
            "{ci}"
        );
    }

    /// The command lines of a help page's `Examples:` block (NEX-245):
    /// each line that starts with `gic`, without a `>` redirection.
    fn examples(help: &str) -> Vec<String> {
        let Some((_, block)) = help.split_once("\nExamples:\n") else {
            return Vec::new();
        };
        block
            .lines()
            .take_while(|l| l.is_empty() || l.starts_with("  "))
            .map(str::trim)
            .filter(|l| *l == "gic" || l.starts_with("gic "))
            .map(|l| l.split(" > ").next().unwrap_or(l).to_owned())
            .collect()
    }

    /// Words as a shell splits them, for the examples: spaces, and
    /// text in single quotes as one word.
    fn shell_words(line: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut word = String::new();
        let mut quoted = false;
        for c in line.chars() {
            match c {
                '\'' => quoted = !quoted,
                ' ' if !quoted => {
                    if !word.is_empty() {
                        words.push(std::mem::take(&mut word));
                    }
                }
                c => word.push(c),
            }
        }
        if !word.is_empty() {
            words.push(word);
        }
        words
    }

    /// NEX-245: every command that runs shows 1 to 3 examples in its
    /// `--help`, a review write and `ci rerun` the dry run and then the
    /// send. Each one parses as the command it is under, and fits the
    /// wrapped help whole.
    #[test]
    fn every_command_has_examples_that_parse() {
        let mut root = Cli::command();
        root.build();
        let help = root.render_long_help().to_string();
        assert!(!examples(&help).is_empty(), "{help}");
        let mut checked = 0;
        for (line, _) in COMMANDS {
            let words = words(line);
            // A view of the TUI (NEX-422) is hidden in the shell: it has
            // no shell use to show.
            if gic_core::grammar::TUI_ONLY.contains(&words[0].as_str()) {
                continue;
            }
            let mut cmd = &mut root;
            for w in &words {
                cmd = cmd.find_subcommand_mut(w).unwrap();
            }
            let help = cmd.render_long_help().to_string();
            let found = examples(&help);
            let path = words.join(" ");
            assert!(
                (1..=3).contains(&found.len()),
                "gic {path}: {} examples\n{help}",
                found.len()
            );
            for example in &found {
                let args = shell_words(example);
                let at = args
                    .iter()
                    .skip(1)
                    .take(words.len())
                    .cloned()
                    .collect::<Vec<_>>();
                assert!(at == words || path == "ci", "gic {path}: {example}");
                if let Err(e) = Cli::try_parse_from(&args) {
                    panic!("gic {path}: `{example}` does not parse: {e}");
                }
                checked += 1;
            }
            if path.starts_with("pr ")
                && words.len() == 2
                && found.iter().any(|e| e.contains("--confirm"))
            {
                assert!(
                    found.iter().any(|e| !e.contains("--confirm")),
                    "{path}: a dry run first"
                );
            }
            let wrapped = gic_core::grammar::wrap_help(&help, 100);
            for example in &found {
                assert!(
                    wrapped.contains(&format!("  {example}")),
                    "{path}: {example} wraps"
                );
            }
        }
        assert!(checked > 60, "{checked} examples");
    }

    /// NEX-224: a help page lists only the feed flags its command takes.
    /// Pages of commands that run nothing (`gic`, `gic pr`) list none.
    #[test]
    fn help_lists_each_feed_flag_only_where_the_command_takes_it() {
        let mut all = Vec::new();
        paths(&Cli::command(), &[], &mut all);
        let leaves: Vec<Vec<String>> = COMMANDS.iter().map(|(l, _)| words(l)).collect();
        for path in &all {
            let want: &[&str] = COMMANDS
                .iter()
                .zip(&leaves)
                .find(|(_, w)| *w == path)
                .map_or(&[], |((_, flags), _)| flags);
            assert_eq!(shown(path), want, "gic {}", path.join(" "));
        }
        // A new command gets a line in COMMANDS.
        let groups = [
            "pr", "xray", "ci", "watch", "skill", "config", "stats", "issue",
        ];
        for path in all.iter().filter(|p| !p.is_empty()) {
            if path.len() == 1 && groups.contains(&path[0].as_str()) && path[0] != "ci" {
                continue;
            }
            assert!(
                leaves.contains(path),
                "gic {} is not in COMMANDS",
                path.join(" ")
            );
        }
    }

    /// NEX-224: hiding a flag from help changes no command line. Each
    /// command still parses each feed flag, after its words or before
    /// them, as before; the commands check them when they run.
    #[test]
    fn every_command_still_parses_every_feed_flag() {
        for (line, _) in COMMANDS {
            for (flag, value) in [
                ("--after", Some("c")),
                ("--fields", Some("a,b")),
                ("--limit", Some("5")),
                ("--ndjson", None),
                ("--sync", None),
            ] {
                let mut after: Vec<&str> = vec!["gic"];
                after.extend_from_slice(line);
                after.push(flag);
                after.extend(value);
                let mut before: Vec<&str> = vec!["gic", flag];
                before.extend(value);
                before.extend_from_slice(line);
                for args in [after, before] {
                    let cli = Cli::try_parse_from(&args)
                        .unwrap_or_else(|e| panic!("{args:?}: {}", e.render()));
                    let set = match flag {
                        "--after" => cli.feed.after.as_deref() == Some("c"),
                        "--fields" => cli.feed.fields == Some(vec!["a".to_owned(), "b".to_owned()]),
                        "--limit" => cli.feed.limit == Some(5),
                        "--ndjson" => cli.feed.ndjson,
                        _ => cli.feed.sync,
                    };
                    assert!(set, "{args:?}");
                    assert!(cli.feed_flags(), "{args:?}");
                }
            }
        }
        // A flag between a group's words parses too.
        let cli = Cli::try_parse_from(["gic", "pr", "--limit", "5", "list"]).unwrap();
        assert_eq!(cli.feed.limit, Some(5));
        let cli = Cli::try_parse_from(["gic", "xray", "--after", "c", "pr", "o/r#1"]).unwrap();
        assert_eq!(cli.feed.after.as_deref(), Some("c"));
    }

    /// Windows starts the binary as `gic.exe`; usage and help still say
    /// `gic` (NEX-165).
    #[test]
    fn usage_names_gic_whatever_the_file_is_called() {
        let e = Cli::try_parse_from(["C:\\bin\\gic.exe", "pr", "show"]).unwrap_err();
        assert_eq!(
            gic_core::grammar::usage_error(&e),
            "missing argument: <PR>; usage: gic pr show <PR>"
        );
        let help = Cli::try_parse_from(["gic.exe", "--help"]).unwrap_err();
        assert!(help.render().to_string().contains("Usage: gic [OPTIONS]"));
        assert!(!help.render().to_string().contains("gic.exe"));
    }
}
