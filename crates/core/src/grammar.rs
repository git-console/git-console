//! The one command grammar (brief, "Command grammar"; ADR 0011).
//!
//! What a person types after `:` in the TUI is what an agent runs as a CLI
//! subcommand. Both parse into [`Command`]. Output flags such as `--json`
//! belong to the CLI wrapper, not to this grammar.

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use ngt_proto::{Host, PrId};

use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Pull requests.
    #[command(subcommand)]
    Pr(PrCommand),
    /// Check the setup and print what a bug report needs.
    #[command(long_about = DOCTOR_HELP)]
    Doctor(DoctorArgs),
    /// Fetch fresh data from the host now: every section and my world.
    Sync(SyncArgs),
    /// What happened in my repos: pushes, force pushes and merges.
    Activity(ActivityArgs),
    /// What landed on my repos' default branches, with its PR, CI and release.
    Landed(LandedArgs),
    /// The PRs that wait on me, each with its reasons.
    #[command(long_about = NEXT_HELP)]
    Next,
    /// A pull request's checks, grouped by workflow (TUI only for now);
    /// `ci rerun` re-runs their failed jobs.
    Ci(CiArgs),
    /// Find cached PRs (title, body, comments, commits) and landed commits.
    #[command(long_about = SEARCH_HELP)]
    Search(SearchArgs),
    /// The JSON Schema of the records each command prints.
    #[command(long_about = SCHEMA_HELP)]
    Schema(SchemaArgs),
    /// Wait for a state and print each change (for agents' monitors).
    #[command(subcommand)]
    Watch(WatchCommand),
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum WatchCommand {
    /// Wait until a pull request reaches a state; one line per change.
    #[command(long_about = WATCH_HELP)]
    Pr(WatchPrArgs),
}

const WATCH_HELP: &str = "Wait until a pull request reaches a state; one line per change.

Reads the PR from GitHub every --interval (1 point each) and prints a JSON record per line: `meta`, a `state` record each time the checks, the verdict or the newest review or comment change (no heartbeat), and `end`. It stops when the --until state comes (exit 0), when the PR closes or merges first (exit 9), or at --timeout (exit 10); a rate limit or a refused token stops it with that error. Built for monitors that turn each line into an event.

States: checks (every check finished), failure (a check failed), ready (pr status says ready), merged, review (a new review or review comment).";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct WatchPrArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
    /// The state to wait for.
    #[arg(long, value_enum)]
    pub until: crate::watch::Until,
    /// Seconds between reads (at least 10).
    #[arg(long, value_name = "SECS", default_value_t = crate::watch::DEFAULT_INTERVAL_SECS)]
    pub interval: u64,
    /// Seconds before it gives up (exit 10).
    #[arg(long, value_name = "SECS", default_value_t = crate::watch::DEFAULT_TIMEOUT_SECS)]
    pub timeout: u64,
}

impl WatchPrArgs {
    /// The watch's settings; a too short interval or a timeout shorter
    /// than one interval is a usage error.
    pub fn plan(&self) -> crate::Result<crate::watch::Plan> {
        use crate::watch::MIN_INTERVAL_SECS;
        if self.interval < MIN_INTERVAL_SECS {
            return Err(crate::Error::Usage(format!(
                "--interval must be at least {MIN_INTERVAL_SECS} seconds"
            )));
        }
        if self.timeout < self.interval {
            return Err(crate::Error::Usage(
                "--timeout must be at least one --interval".into(),
            ));
        }
        Ok(crate::watch::Plan {
            until: self.until,
            interval_ms: self.interval * 1000,
            timeout_ms: self.timeout * 1000,
        })
    }
}

const SCHEMA_HELP: &str = "The JSON Schema of the records each command prints.

Prints one JSON document: per command, the JSON Schema (2020-12) of its records (`meta`, the rows, `end`); the error line on stderr; and the exit status of each error code. Every field is always present; `null` and `\"unknown\"` are values its type names. Field names only grow. No account and no network.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct SchemaArgs {
    /// Only this command, for example `next` or `pr status`. Default:
    /// every command that prints records.
    #[arg(value_name = "COMMAND", num_args = 0..)]
    pub command: Vec<String>,
}

const NEXT_HELP: &str = "The PRs that wait on me, each with its reasons.

Derived from what ngt stored, never guessed: review requested of me, new commits since my review, my PRs with changes requested or failing CI, my PRs blocked (and why), and my PRs ready to merge or in the merge queue. Others' PRs come first. Three built-in searches feed it; --sync reads them, and the details of my PRs, first. What ngt could not tell is counted in the meta record, never shown as a reason.";

const SEARCH_HELP: &str = "Find cached PRs (title, body, comments, commits) and landed commits.

Local only: it reads the cache, never the host, so it finds what a sync stored. A PR must hold every term in its title, body, review comments or commit messages (read with its detail); a landed commit in its headline. PRs come first, then landed commits. A term matches a word, the start of a word (`codespace` finds `codespaces`), a part of a name joined by - or _ (`token` finds `refresh_token`), or, from 3 characters, text inside a word (`token` finds `accessToken`). Search syntax is text: `OR`, quotes and `*` are searched as typed. To search for a term that starts with -, put -- first: `ngt search -- --json`.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct SearchArgs {
    /// The terms to find; a PR must hold them all.
    #[arg(required = true, num_args = 1.., value_name = "TERM")]
    pub terms: Vec<String>,
}

impl SearchArgs {
    /// The terms as one query.
    pub fn query(&self) -> String {
        self.terms.join(" ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub struct CiArgs {
    #[command(subcommand)]
    pub action: Option<CiAction>,
    /// A pull request: `owner/repo#123`, a URL, or a stable ID. Without
    /// one: the section's PRs whose CI fails or runs (the TUI).
    pub pr: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum CiAction {
    /// Re-run the failed jobs of every failed workflow run on the PR's
    /// head (a write, ADR 0024).
    #[command(long_about = RERUN_HELP)]
    Rerun(CiRerunArgs),
    /// Why the PR's CI failed: file annotations and the log lines around
    /// each error, inside a byte budget.
    #[command(long_about = FAILURES_HELP)]
    Failures(CiFailuresArgs),
}

const FAILURES_HELP: &str = "Why the PR's CI failed: file annotations and the log lines around each error, inside a byte budget.

Reads the PR's checks from GitHub now, then for each failed check its annotations on a file and line, and, for a GitHub Actions job, its log: the lines around each error first, then the log's last lines. Everything fits in --max-bytes (32 KB by default); what did not fit is marked `truncated`. At most 10 failed jobs are read. A job that is still running has no log yet; a failed job's log is there as soon as the job ends.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct CiFailuresArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
    /// The budget for all text printed, in bytes (at least 1024).
    #[arg(long, value_name = "BYTES", default_value_t = crate::failures::DEFAULT_MAX_BYTES)]
    pub max_bytes: usize,
}

const RERUN_HELP: &str = "Re-run the failed jobs of every failed workflow run on the PR's head.

Without --confirm nothing is sent: it prints each run it would re-run, with its jobs and a plan_id, and exits with status 6 (refused_write). With --confirm <plan_id> it checks that the runs to re-run are still the ones that plan named (else exit 11, plan_stale, and nothing is sent), then sends one run at a time, each once (GitHub has no idempotency key), and reports whether each re-run started. Needs the repo scope, or Actions write for a fine-grained token.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct CiRerunArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
    /// Send the re-runs the dry run named: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct SyncArgs {
    /// Also read my world's events and landings again and replace them
    /// (NEX-92). Agent cursors then answer cursor_gone once.
    #[arg(long)]
    pub full: bool,
    /// With --full: only this repo (owner/name).
    #[arg(long, value_name = "OWNER/NAME", requires = "full")]
    pub repo: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct LandedArgs {
    /// Only this repo (owner/name).
    #[arg(long, value_name = "OWNER/NAME")]
    pub repo: Option<String>,
    /// How far back: 30m, 12h or 7d, at most 30d. Default: 1d.
    #[arg(long, value_name = "WHEN")]
    pub since: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct ActivityArgs {
    /// Only this repo (owner/name).
    #[arg(long, value_name = "OWNER/NAME")]
    pub repo: Option<String>,
    /// Only this person (login).
    #[arg(long, value_name = "LOGIN")]
    pub actor: Option<String>,
    /// Only these kinds; repeat for more. Branch events show only when asked.
    #[arg(long = "type", value_enum, value_name = "TYPE")]
    pub types: Vec<EventType>,
    /// How far back: 30m, 12h, 7d, or `last` (since I last looked).
    /// Default: 7d.
    #[arg(long, value_name = "WHEN")]
    pub since: Option<String>,
}

/// A kind of event, as the grammar names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum EventType {
    Push,
    ForcePush,
    Merge,
    Branch,
}

impl EventType {
    /// The host's activity kinds this type covers.
    pub fn kinds(self) -> &'static [&'static str] {
        match self {
            Self::Push => &["push"],
            Self::ForcePush => &["force_push"],
            Self::Merge => &["pr_merge", "merge_queue_merge"],
            Self::Branch => &["branch_creation", "branch_deletion"],
        }
    }
}

const DOCTOR_HELP: &str = "Check the setup and print what a bug report needs.

Checks the config file, where the token comes from (never the token), the gh CLI, and every cached account with its sync age. Nothing is changed and, by default, nothing is sent over the network.

The output holds your login and local paths. Read it before you share it.

Exit status: 0 when no check failed. Otherwise the exit status of the first failed check's error code, as for any command: 1 config, io, cache, network, host or internal; 2 usage; 3 auth; 5 rate limited.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct DoctorArgs {
    /// Also ask the host whose token each one is, and its scopes.
    #[arg(long)]
    pub online: bool,
    /// Check each cache with SQLite's full integrity check (slower; also
    /// checks UNIQUE, CHECK and NOT NULL rules).
    #[arg(long)]
    pub full: bool,
    /// Compare a sample of the cache with the host now: about 3 GraphQL
    /// points and one read of the first section.
    #[arg(long)]
    pub verify: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum PrCommand {
    /// List pull requests (TUI only for now).
    List(PrListArgs),
    /// Show one pull request (TUI only for now).
    Show(PrShowArgs),
    /// Why a pull request waits, and what blocks it.
    ///
    /// The TUI opens the PR; its Merge line says it. The CLI prints a
    /// record from the cache; --sync reads the PR from GitHub first.
    Status(PrShowArgs),
    /// A pull request's review threads, with the ID to resolve each.
    #[command(long_about = THREADS_HELP)]
    Threads(PrThreadsArgs),
    /// Approve the pull request, for its head commit. A write.
    #[command(after_long_help = WRITE_HELP)]
    Approve(PrTextWriteArgs),
    /// Request changes on the pull request, with a text. A write.
    #[command(after_long_help = WRITE_HELP)]
    RequestChanges(PrTextWriteArgs),
    /// Comment on the pull request (not on a line). A write.
    #[command(after_long_help = WRITE_HELP)]
    Comment(PrTextWriteArgs),
    /// Reply to a review thread (its ID from `pr threads`). A write.
    #[command(after_long_help = WRITE_HELP)]
    Reply(PrThreadTextArgs),
    /// Resolve a review thread (its ID from `pr threads`). A write.
    #[command(after_long_help = WRITE_HELP)]
    Resolve(PrThreadWriteArgs),
    /// Unresolve a review thread (its ID from `pr threads`). A write.
    #[command(after_long_help = WRITE_HELP)]
    Unresolve(PrThreadWriteArgs),
    /// Mark a draft pull request ready for review. A write.
    #[command(after_long_help = WRITE_HELP)]
    Ready(PrWriteArgs),
    /// Convert the pull request to a draft. A write.
    #[command(after_long_help = WRITE_HELP)]
    Draft(PrWriteArgs),
    /// Ask a user who reviewed the pull request to review it again. A write.
    #[command(after_long_help = WRITE_HELP)]
    RequestReview(PrReviewerArgs),
}

const WRITE_HELP: &str = "Without --confirm nothing is sent: it reads the PR from GitHub, prints what it would send and a plan_id, and exits with status 6 (refused_write). With --confirm <plan_id> it sends the write once, if it is still the one that plan named: same head commit, same text, same thread or reviewer (else exit 11, plan_stale, and nothing is sent). In the TUI's : bar the command opens the confirmation dialog instead.";

/// A write's text: `--body` or `--body-file`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct BodyArgs {
    /// The text to send.
    #[arg(long, value_name = "TEXT", conflicts_with = "body_file")]
    pub body: Option<String>,
    /// Read the text from this file; `-` reads stdin.
    #[arg(long, value_name = "PATH")]
    pub body_file: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrTextWriteArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
    #[command(flatten)]
    pub text: BodyArgs,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrThreadTextArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
    /// The review thread's ID (`PRRT_…`, from `pr threads`).
    pub thread: String,
    #[command(flatten)]
    pub text: BodyArgs,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrThreadWriteArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
    /// The review thread's ID (`PRRT_…`, from `pr threads`).
    pub thread: String,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrWriteArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrReviewerArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
    /// The login of a user who reviewed it.
    pub login: String,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

/// A review write the grammar names (NEX-45), whatever its command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteCall {
    pub pr: String,
    pub kind: crate::review::WriteKind,
    pub thread: Option<String>,
    pub login: Option<String>,
    pub text: BodyArgs,
    pub confirm: Option<String>,
}

impl PrCommand {
    /// The write this command asks for; `None` for a read.
    pub fn write(&self) -> Option<WriteCall> {
        use crate::review::WriteKind as K;
        let call =
            |pr: &String, kind, text: Option<&BodyArgs>, confirm: &Option<String>| WriteCall {
                pr: pr.clone(),
                kind,
                thread: None,
                login: None,
                text: text.cloned().unwrap_or_default(),
                confirm: confirm.clone(),
            };
        Some(match self {
            Self::List(_) | Self::Show(_) | Self::Status(_) | Self::Threads(_) => return None,
            Self::Approve(a) => call(&a.pr, K::Approve, Some(&a.text), &a.confirm),
            Self::RequestChanges(a) => call(&a.pr, K::RequestChanges, Some(&a.text), &a.confirm),
            Self::Comment(a) => call(&a.pr, K::Comment, Some(&a.text), &a.confirm),
            Self::Reply(a) => WriteCall {
                thread: Some(a.thread.clone()),
                ..call(&a.pr, K::Reply, Some(&a.text), &a.confirm)
            },
            Self::Resolve(a) => WriteCall {
                thread: Some(a.thread.clone()),
                ..call(&a.pr, K::Resolve, None, &a.confirm)
            },
            Self::Unresolve(a) => WriteCall {
                thread: Some(a.thread.clone()),
                ..call(&a.pr, K::Unresolve, None, &a.confirm)
            },
            Self::Ready(a) => call(&a.pr, K::Ready, None, &a.confirm),
            Self::Draft(a) => call(&a.pr, K::Draft, None, &a.confirm),
            Self::RequestReview(a) => WriteCall {
                login: Some(a.login.clone()),
                ..call(&a.pr, K::RequestReview, None, &a.confirm)
            },
        })
    }
}

const THREADS_HELP: &str = "A pull request's review threads, with the ID to resolve each.

From the cache; --sync reads the PR from GitHub first. Each thread has its ID (PRRT_…), file and line, whether it is resolved or outdated, whether you may resolve it, the end of its diff, and its comments with each author's tie to the repo. Pending comments (your unsent review) are left out. Bodies are host text: cleaned, cut at 4 KB, and marked `hidden_markup` when they hold HTML comments or <details>. Everything fits in --max-bytes (32 KB by default). `--after` takes the `next` of the last `end` record: only threads with a comment since then.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrThreadsArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
    /// Only threads that are not resolved.
    #[arg(long)]
    pub unresolved: bool,
    /// The budget for all text printed, in bytes (at least 8192).
    #[arg(long, value_name = "BYTES", default_value_t = crate::threads::DEFAULT_MAX_BYTES)]
    pub max_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrListArgs {
    /// Only pull requests that request your review.
    #[arg(long)]
    pub needs_review: bool,
    /// The saved section with this title (case is ignored).
    #[arg(long, value_name = "TITLE", conflicts_with = "needs_review")]
    pub section: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrShowArgs {
    /// A pull request: `owner/repo#123`, a URL, or a stable ID.
    pub pr: String,
}

/// The pull request that `pr show` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrTarget {
    /// A stable ID such as `pr:gh:20580498:1234`.
    Id(PrId),
    /// `owner/repo#123` (host: the account's) or a PR URL (host: the URL's).
    Ref {
        host: Option<Host>,
        full_name: String,
        number: u64,
    },
}

impl PrTarget {
    /// Parse `owner/repo#123`, `https://<host>/owner/repo/pull/123` (any
    /// tail such as `/files` or `#discussion` is ignored) or a stable ID.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        let err = || {
            Error::Usage(format!(
                "`{text}` is not a pull request; use owner/repo#123, a PR URL or a pr: ID"
            ))
        };
        if text.starts_with("pr:") {
            return text
                .parse()
                .map(Self::Id)
                .map_err(|e: ngt_proto::IdError| Error::Usage(e.to_string()));
        }
        let (host, full_name, number) = if let Some(rest) = text
            .strip_prefix("https://")
            .or_else(|| text.strip_prefix("http://"))
        {
            let mut parts = rest.split(['/', '?', '#']);
            let host = parts.next().and_then(|h| Host::parse(h).ok());
            let (owner, repo, pull, number) =
                (parts.next(), parts.next(), parts.next(), parts.next());
            match (host, owner, repo, pull, number) {
                (Some(host), Some(owner), Some(repo), Some("pull"), Some(number)) => {
                    (Some(host), format!("{owner}/{repo}"), number)
                }
                _ => return Err(err()),
            }
        } else {
            let (name, number) = text.rsplit_once('#').ok_or_else(err)?;
            (None, name.to_owned(), number)
        };
        let number = number
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0 && !number.starts_with(['0', '+']))
            .ok_or_else(err)?;
        let ok_name = full_name.split_once('/').is_some_and(|(owner, repo)| {
            let part = |s: &str| {
                !s.is_empty()
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            };
            part(owner) && part(repo)
        });
        if !ok_name {
            return Err(err());
        }
        Ok(Self::Ref {
            host,
            full_name,
            number,
        })
    }
}

/// Replace a leading alias with its line: `mine --x` becomes
/// `pr list --section 'My PRs' --x`. One level; config forbids more.
pub fn expand_alias(line: &str, aliases: &std::collections::BTreeMap<String, String>) -> String {
    let trimmed = line.trim_start();
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    match aliases.get(&trimmed[..end]) {
        Some(expansion) => format!("{expansion}{}", &trimmed[end..]),
        None => line.to_owned(),
    }
}

/// Commands that run only in a shell. The bar says so when one is run, and
/// does not offer them (NEX-153).
pub const SHELL_ONLY: &[&str] = &["doctor", "schema", "watch"];

/// Flags the bar refuses (NEX-45): a write there opens its dialog.
const SHELL_ONLY_FLAGS: &[&str] = &["confirm", "body_file"];

/// The parser behind the command bar, for completion and help. Shell-only
/// commands and flags are hidden: they still parse, and the bar says
/// where they run.
pub fn bar_command() -> clap::Command {
    fn hide_flags(cmd: clap::Command) -> clap::Command {
        cmd.mut_args(|a| {
            let hidden = SHELL_ONLY_FLAGS.contains(&a.get_id().as_str());
            a.hide(hidden)
        })
        .mut_subcommands(hide_flags)
    }
    let mut cmd = hide_flags(Bar::command()).mut_subcommands(|c| {
        let hidden = SHELL_ONLY.contains(&c.get_name());
        c.hide(hidden)
    });
    cmd.build();
    cmd
}

/// The bar's help for the deepest subcommand the words name: the short
/// help, without the shell-only commands, flags and notes (NEX-153).
fn bar_help(words: &[String]) -> String {
    let mut cmd = &bar_command();
    for word in words {
        if let Some(sub) = cmd.find_subcommand(word) {
            cmd = sub;
        }
    }
    // The bar has no program name: clap leaves its place empty. Its
    // `--help` is this short help too, so clap's pointer to it goes.
    cmd.clone()
        .render_help()
        .to_string()
        .replacen("Usage:  ", "Usage: ", 1)
        .replace(" (see more with '--help')", "")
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
            Ok(BarOutcome::Help(bar_help(&words)))
        }
        Err(e) if e.kind() == clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            Err(Error::Usage(missing_subcommand(&Bar::command(), &words)))
        }
        Err(e) => Err(Error::Usage(usage_error(&e))),
    }
}

/// A clap error in one line: its first line, plus its tip when it has
/// one ("unrecognized subcommand 'lst'; a similar subcommand exists:
/// 'list'"). A missing argument names the argument and the usage, which
/// clap puts on later lines (NEX-153): "missing argument: <PR>; usage: pr
/// show <PR>".
pub fn usage_error(e: &clap::Error) -> String {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    if e.kind() == ErrorKind::MissingRequiredArgument
        && let Some(ContextValue::Strings(missing)) = e.get(ContextKind::InvalidArg)
    {
        let what = if missing.len() == 1 {
            "argument"
        } else {
            "arguments"
        };
        let mut text = format!("missing {what}: {}", missing.join(" "));
        if let Some(ContextValue::StyledStr(usage)) = e.get(ContextKind::Usage) {
            let usage = usage.to_string();
            let first = usage.lines().next().unwrap_or_default().trim();
            let first = first.strip_prefix("Usage:").unwrap_or(first).trim();
            if !first.is_empty() {
                text.push_str(&format!("; usage: {first}"));
            }
        }
        return text;
    }
    let text = e.render().to_string();
    let first = first_line(&text);
    match text
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("tip: "))
    {
        Some(tip) => format!("{first}; {tip}"),
        None => first,
    }
}

/// Where the rows after the first go when a help line wraps: under the
/// help text of an option or command row ("  --x <V>  help"), else under
/// the line's own start.
pub fn help_indent(line: &str) -> usize {
    let lead = line.len() - line.trim_start_matches(' ').len();
    if lead == 0 {
        return 0;
    }
    let end = match line[lead..].find("  ") {
        Some(gap) => line.len() - line[lead + gap..].trim_start_matches(' ').len(),
        None => lead,
    };
    line[..end].chars().count()
}

/// One help line in rows of at most `room` cells (`width` counts them),
/// broken at spaces, with the rows after the first indented as
/// [`help_indent`] says. A word longer than a row is not cut.
pub fn wrap_help_line(line: &str, room: usize, width: impl Fn(&str) -> usize) -> Vec<String> {
    let line = line.trim_end();
    if width(line) <= room {
        return vec![line.to_owned()];
    }
    let mut indent = help_indent(line);
    if indent * 2 > room {
        // Too deep for the room: indent as the line starts.
        indent = (line.len() - line.trim_start_matches(' ').len()).min(room / 2);
    }
    let pad = " ".repeat(indent);
    let mut rows = Vec::new();
    let mut row = String::new();
    for word in line.split_inclusive(' ') {
        let fits = width(&row) + width(word.trim_end()) <= room;
        if !fits && !row.trim().is_empty() {
            rows.push(row.trim_end().to_owned());
            row = pad.clone();
        }
        // A continuation row starts at the indent, not with the gap.
        if row == pad && !rows.is_empty() && word.trim().is_empty() {
            continue;
        }
        row.push_str(word);
    }
    rows.push(row.trim_end().to_owned());
    rows
}

/// Help text for the shell, wrapped at `room` columns (NEX-153). clap
/// wraps only with its `wrap_help` feature, which adds a dependency.
pub fn wrap_help(text: &str, room: usize) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        for row in wrap_help_line(line, room, |s| s.chars().count()) {
            out.push_str(&row);
            out.push('\n');
        }
    }
    out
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

/// The full help of the deepest subcommand the words name, for an agent
/// that misused it (NEX-82): gh prints the same instead of a short usage
/// line. Words that name no subcommand (flags, values) are skipped.
pub fn help_for<S: AsRef<std::ffi::OsStr>>(root: &clap::Command, words: &[S]) -> String {
    let mut root = root.clone();
    // Building sets each subcommand's full name (`ngt ci rerun`) for its
    // usage line.
    root.build();
    let mut cmd = &mut root;
    for word in words {
        let Some(word) = word.as_ref().to_str() else {
            break;
        };
        if cmd.find_subcommand(word).is_some() {
            cmd = cmd.find_subcommand_mut(word).expect("found above");
        }
    }
    cmd.render_long_help().to_string()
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
                needs_review: true,
                section: None
            })))
        );
        assert_eq!(
            parse_bar(r#"pr show "o/r#12""#).unwrap(),
            BarOutcome::Run(Command::Pr(PrCommand::Show(PrShowArgs {
                pr: "o/r#12".into()
            })))
        );
        // NEX-31: a `#` inside a word is not a comment.
        assert_eq!(
            parse_bar("ci o/r#12").unwrap(),
            BarOutcome::Run(Command::Ci(CiArgs {
                action: None,
                pr: Some("o/r#12".into())
            }))
        );
        assert_eq!(
            parse_bar("ci rerun o/r#12 --confirm p1.abc.1234").unwrap(),
            BarOutcome::Run(Command::Ci(CiArgs {
                action: Some(CiAction::Rerun(CiRerunArgs {
                    pr: "o/r#12".into(),
                    confirm: Some("p1.abc.1234".into())
                })),
                pr: None
            }))
        );
        assert_eq!(
            parse_bar("ci").unwrap(),
            BarOutcome::Run(Command::Ci(CiArgs {
                action: None,
                pr: None
            })),
            "the board"
        );
    }

    /// NEX-32: `search` takes the rest of the line as terms; at least one.
    #[test]
    fn search_takes_its_terms() {
        let BarOutcome::Run(Command::Search(args)) = parse_bar("search token  refresh").unwrap()
        else {
            panic!("not a search");
        };
        assert_eq!(args.terms, ["token", "refresh"]);
        assert_eq!(args.query(), "token refresh");
        let BarOutcome::Run(Command::Search(args)) = parse_bar("search \"token refresh\"").unwrap()
        else {
            panic!("not a search");
        };
        assert_eq!(
            args.query(),
            "token refresh",
            "quotes group, the query is the same"
        );
        assert!(parse_bar("search").is_err(), "a term is needed");
        let BarOutcome::Run(Command::Search(args)) = parse_bar("search -- --json").unwrap() else {
            panic!("not a search");
        };
        assert_eq!(args.terms, ["--json"], "-- lets a term start with -");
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
        assert!(err.contains("similar subcommand exists: 'list'"), "{err}");
        assert!(parse_bar("pr show \"open").is_err());
        assert!(parse_bar("   ").is_err());
    }

    /// NEX-153: a missing argument is named, with a one-line usage.
    #[test]
    fn a_missing_argument_is_named_with_its_usage() {
        let err = |line: &str| parse_bar(line).unwrap_err().to_string();
        assert_eq!(
            err("pr show"),
            "missing argument: <PR>; usage: pr show <PR>"
        );
        assert_eq!(
            err("search"),
            "missing argument: <TERM>...; usage: search <TERM>..."
        );
        assert_eq!(
            err("ci rerun"),
            "missing argument: <PR>; usage: ci rerun <PR>"
        );
        assert_eq!(
            err("pr reply"),
            "missing arguments: <PR> <THREAD>; usage: pr reply <PR> <THREAD>"
        );
    }

    /// NEX-153: the bar's help is the short help: no shell-only notes
    /// (exit statuses, the dry run and `--confirm`, `-- --json`), and no
    /// paragraph broken by hand.
    #[test]
    fn bar_help_is_short_and_leaves_out_the_shell() {
        let help = |line: &str| match parse_bar(line).unwrap() {
            BarOutcome::Help(text) => text,
            BarOutcome::Run(_) => panic!("{line}: no help"),
        };
        for (line, shell_only) in [
            ("doctor --help", "Exit status"),
            ("pr approve --help", "--confirm"),
            ("pr approve -h", "plan_id"),
            ("ci rerun --help", "--confirm"),
            ("search --help", "-- --json"),
            ("pr reply --help", "--body-file"),
        ] {
            let text = help(line);
            assert!(!text.contains(shell_only), "{line}:\n{text}");
            assert!(!text.contains("see more"), "{line}:\n{text}");
            assert!(text.contains("Usage:"), "{line}:\n{text}");
        }
        assert!(help("search --help").contains("Find cached PRs"));
        let root = help("pr --help");
        assert!(root.contains("approve"), "{root}");
        // The shell's long help keeps them, each paragraph on one line.
        let long = help_for(&Bar::command(), &["pr", "approve"]);
        assert!(
            long.contains("--confirm") && long.contains("plan_id"),
            "{long}"
        );
        let search = help_for(&Bar::command(), &["search"]);
        assert!(
            search
                .lines()
                .any(|l| l.starts_with("Local only:") && l.ends_with("`ngt search -- --json`.")),
            "{search}"
        );
    }

    /// NEX-153: help wraps at spaces; an option's rows after the first
    /// start under its help text.
    #[test]
    fn help_wraps_under_the_text_of_its_option() {
        let width = |s: &str| s.chars().count();
        assert_eq!(help_indent("      --account <A>  Account to use"), 21);
        assert_eq!(help_indent("  0    success"), 7);
        assert_eq!(help_indent("Plain text"), 0);
        assert_eq!(help_indent("    indented text"), 4);
        assert_eq!(
            wrap_help_line("  --x <V>  one two three four five", 24, width),
            ["  --x <V>  one two three", "           four five"]
        );
        // Too deep for the room: the rows start as the line does.
        assert_eq!(
            wrap_help_line("  --x <V>  one two three four", 20, width),
            ["  --x <V>  one two", "  three four"]
        );
        assert_eq!(
            wrap_help_line("one two three four", 9, width),
            ["one two", "three", "four"]
        );
        let text = wrap_help(&help_for(&Bar::command(), &["search"]), 100);
        assert!(text.lines().all(|l| l.chars().count() <= 100), "{text}");
        assert!(
            text.contains("Local only: it reads the cache"),
            "the paragraph stays: {text}"
        );
    }

    #[test]
    fn missing_subcommand_names_the_choices() {
        let err = parse_bar("pr").unwrap_err().to_string();
        assert_eq!(
            err,
            "`pr` needs a subcommand: list, show, status, threads, approve, request-changes, comment, reply, resolve, unresolve, ready, draft, request-review"
        );
    }

    #[test]
    fn section_and_needs_review_do_not_mix() {
        assert_eq!(
            parse_bar("pr list --section 'My PRs'").unwrap(),
            BarOutcome::Run(Command::Pr(PrCommand::List(PrListArgs {
                needs_review: false,
                section: Some("My PRs".into())
            })))
        );
        assert!(parse_bar("pr list --section x --needs-review").is_err());
        assert_eq!(
            parse_bar("sync").unwrap(),
            BarOutcome::Run(Command::Sync(SyncArgs::default()))
        );
        assert_eq!(
            parse_bar("sync --full --repo cli/cli").unwrap(),
            BarOutcome::Run(Command::Sync(SyncArgs {
                full: true,
                repo: Some("cli/cli".into()),
            }))
        );
        assert!(
            parse_bar("sync --repo cli/cli").is_err(),
            "--repo needs --full"
        );
    }

    #[test]
    fn aliases_expand_the_first_word_only() {
        let aliases = [("mine".to_owned(), "pr list --section 'My PRs'".to_owned())].into();
        assert_eq!(
            expand_alias("  mine --help", &aliases),
            "pr list --section 'My PRs' --help"
        );
        assert_eq!(expand_alias("minex", &aliases), "minex");
        assert_eq!(expand_alias("sync mine", &aliases), "sync mine");
    }

    #[test]
    fn pr_targets() {
        let r = |host: Option<&str>, name: &str, number| PrTarget::Ref {
            host: host.map(|h| Host::parse(h).unwrap()),
            full_name: name.into(),
            number,
        };
        assert_eq!(
            PrTarget::parse("org/api#12").unwrap(),
            r(None, "org/api", 12)
        );
        assert_eq!(
            PrTarget::parse("https://github.com/org/my.repo/pull/7/files?w=1#r9").unwrap(),
            r(Some("github.com"), "org/my.repo", 7)
        );
        assert_eq!(
            PrTarget::parse("http://GHE.corp/o/r/pull/3").unwrap(),
            r(Some("ghe.corp"), "o/r", 3)
        );
        assert!(matches!(
            PrTarget::parse("pr:gh:20580498:1234").unwrap(),
            PrTarget::Id(_)
        ));
        for bad in [
            "org/api",
            "org/api#0",
            "org/api#012",
            "org/api#+1",
            "api#12",
            "org/api/x#1",
            "o/r#1 2",
            "https://github.com/o/r/issues/1",
            "https://github.com/o/r/pull/",
            "pr:gh:x:1",
            "",
        ] {
            assert!(PrTarget::parse(bad).is_err(), "{bad}");
        }
    }
}
