//! The one command grammar (brief, "Command grammar"; ADR 0011).
//!
//! What a person types after `:` in the TUI is what an agent runs as a CLI
//! subcommand. Both parse into [`Command`]. Output flags such as `--json`
//! belong to the CLI wrapper, not to this grammar.

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use gic_proto::{Host, PrId};

use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Pull requests.
    #[command(subcommand)]
    Pr(PrCommand),
    /// GitHub issues: a tab's issues, one issue, its fix chain, and
    /// triage writes.
    #[command(subcommand)]
    Issue(IssueCommand),
    /// Check the setup and print what a bug report needs.
    #[command(long_about = DOCTOR_HELP, after_long_help = EXAMPLES_DOCTOR)]
    Doctor(DoctorArgs),
    /// The TUI on demo data: no token, no network, nothing sent or stored.
    #[command(long_about = DEMO_HELP, after_long_help = EXAMPLES_DEMO)]
    Demo,
    /// Fetch fresh data from the host now: every section, the queue and my world.
    #[command(after_long_help = EXAMPLES_SYNC)]
    Sync(SyncArgs),
    /// What happened in my repos: pushes, force pushes and merges.
    #[command(after_long_help = EXAMPLES_ACTIVITY)]
    Activity(ActivityArgs),
    /// What landed on my repos' default branches, with its PR, CI and release.
    #[command(after_long_help = EXAMPLES_LANDED)]
    Landed(LandedArgs),
    /// The PRs that wait on me, each with its reasons.
    #[command(long_about = NEXT_HELP, after_long_help = EXAMPLES_NEXT)]
    Next(NextArgs),
    /// My PRs of a window: what I opened, merged and closed, what shipped,
    /// what was reverted, and what waits.
    #[command(long_about = SHIPPED_HELP, after_long_help = EXAMPLES_SHIPPED)]
    Shipped(ShippedArgs),
    /// One line for tmux or a statusline: what I follow off track, my PRs
    /// that wait on me, my merged PRs not released.
    #[command(long_about = STATUS_HELP, after_long_help = EXAMPLES_STATUS)]
    Status(StatusArgs),
    /// Issues assigned to me, reported by me or that mention me, each with
    /// the PR that fixes it and the release that ships it.
    // NEX-422: a view of the TUI only (`TUI_ONLY`): hidden in the shell.
    #[command(hide = true)]
    Issues,
    /// A pull request's checks, or the CI board without one; `ci rerun`
    /// re-runs their failed jobs.
    #[command(long_about = CI_HELP, after_long_help = EXAMPLES_CI)]
    Ci(CiArgs),
    /// Find cached PRs (title, body, comments, commits) and landed commits.
    #[command(long_about = SEARCH_HELP, after_long_help = EXAMPLES_SEARCH)]
    Search(SearchArgs),
    /// A pull request as a tree: its commits, files and review threads.
    #[command(subcommand)]
    Xray(XrayCommand),
    /// The JSON Schema of the records each command prints.
    #[command(long_about = SCHEMA_HELP, after_long_help = EXAMPLES_SCHEMA)]
    Schema(SchemaArgs),
    /// Wait for a state and print each change (for agents' monitors).
    #[command(subcommand)]
    Watch(WatchCommand),
    /// The agent skill that teaches coding agents to use gic.
    #[command(subcommand)]
    Skill(SkillCommand),
    /// The config file: an example with every key.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Print a shell completion script: bash, zsh, fish, powershell or
    /// elvish.
    #[command(long_about = COMPLETIONS_HELP, after_long_help = EXAMPLES_COMPLETIONS)]
    Completions(CompletionsArgs),
    /// The history file that keeps landings past the cache.
    #[command(subcommand)]
    Stats(StatsCommand),
    /// Serve the agent commands as MCP tools on stdin and stdout.
    #[command(long_about = mcp_help(), after_long_help = EXAMPLES_MCP)]
    Mcp(McpArgs),
    /// One bounded document about a pull request, for an agent's first
    /// call: status, threads, CI failures, commits, areas and overlap.
    #[command(long_about = AGENT_CONTEXT_HELP, after_long_help = EXAMPLES_AGENT_CONTEXT)]
    AgentContext(AgentContextArgs),
}

const AGENT_CONTEXT_HELP: &str = "One bounded document about a pull request, for an agent's first call: status, threads, CI failures, commits, areas and overlap.

From the cache; --sync reads the PR, its CI failures, its commits and its changed files from GitHub first (1 point for the PR, 1 for each 100 threads after its first 100, 1 for each 100 commits, 1 for the first 100 files, and one REST call for each failed check's annotations and log, at most 10; with a failed check, the reads `gic ci failures --help` lists for the base branch, the commits below it and the PR's older pushes: at least 1 point, at most 64). The document starts with a summary that ends with the exact next commands, built from IDs only. Then one section each: status (why the PR waits), threads (the unresolved review threads), ci_failures (the failed checks with annotations and log lines; read only with --sync), commits (versions, pushes and my review), areas and overlap. Each section says whether it is complete, cut (listed of total), filtered, stale (read for an older head), partial, unknown or not_read, and when its data was read. A count gic cannot know whole (threads not all read, checks not all listed) is \"unknown\", with the floor it read. Everything fits in --max-bytes (32 KB by default): a section that does not fit is left out and named, never cut without a word.

--format md (the default) prints Markdown: host text (titles, paths, names, bodies, logs) only inside fenced blocks whose first line and closing line name a word that is new in each run, never in a heading or a next command. --format json (or --json, --ndjson) prints records, as the other commands do. Hidden text in comments (HTML comments, <details>, `[//]: # (…)` comments) is left out and counted; --include-hidden keeps it. --trusted-only keeps only thread comments by the repo's owners, members and collaborators (GitHub's author association): it also drops bots and apps, and the PR author's own replies when GitHub ties the author to the repo as NONE or CONTRIBUTOR.";

/// How `agent-context` prints its document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ContextFormat {
    /// Markdown, host text in fenced blocks.
    Md,
    /// Records: meta, the summary, the next commands, each section, end.
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct AgentContextArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    /// md: Markdown; json: records (also --json and --ndjson).
    #[arg(long, value_enum, default_value_t = ContextFormat::Md)]
    pub format: ContextFormat,
    /// The budget for the whole document, in bytes (at least 8192).
    #[arg(long, value_name = "BYTES", default_value_t = crate::threads::DEFAULT_MAX_BYTES)]
    pub max_bytes: usize,
    /// Only thread comments by the repo's owners, members and
    /// collaborators (drops bots and outside authors).
    #[arg(long)]
    pub trusted_only: bool,
    /// Keep hidden text in comments (HTML comments, <details>, `[//]: #`
    /// comments).
    #[arg(long)]
    pub include_hidden: bool,
}

/// `gic mcp --help`: the Claude Code line is the one `gic skill
/// install` prints (NEX-224).
fn mcp_help() -> String {
    format!(
        "Serve the agent commands as MCP tools on stdin and stdout.

For MCP clients such as Claude Code, Codex, VS Code and Cursor: the client starts `gic mcp` and talks JSON-RPC to it. Stdout carries only MCP messages; logs go to the log file. Each tool runs the CLI command of the same name and returns its `--json` object: next, agent_context, pr_status, pr_threads, pr_overlap, pr_show, xray_pr, xray_compare, xray_path, ci, ci_checks (the checks of `gic ci <PR>`), ci_failures, activity, landed, search, sync, issues (`gic issue list`), issue_show and issue_status, and pr_write_plan, which shows what a review write, a CI re-run or an issue write would send and sends nothing. By default the server sends no writes. --account (or GIC_ACCOUNT) fixes the account for the whole process.

To add it to Claude Code, run:
  {}
`gic skill install` prints this line and the lines for Codex, VS Code and Cursor. {}

With --allow-writes the server adds pr_write_send. It sends the write that a pr_write_plan call planned, once, as you, and only when the plan_id still matches (else plan_stale, and nothing is sent). Writes go to GitHub as you: allow them only in a client that asks you before each call. Read-only mode (GIC_READ_ONLY, [safety] read_only) still wins: pr_write_send then refuses every call.

With --trusted-only every tool leaves out text by people outside the repo: titles, descriptions, comments, reviews, commit messages, diff lines and CI output, unless GitHub names the author as the repo's owner, a member or a collaborator, or the author is you. An author whose tie to the repo is not known counts as outside. The row stays, `text_left_out` names what is missing, and end.text_left_out counts it. The agent cannot turn this off. Names stay: logins, branches, paths, checks and labels.",
        crate::skill::MCP_SETUP[0].1,
        crate::skill::MCP_SETUP_NOTE
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct McpArgs {
    /// Add the tool pr_write_send, which sends a planned write as you.
    #[arg(long)]
    pub allow_writes: bool,
    /// Leave out text by people outside the repo, in every tool.
    #[arg(long)]
    pub trusted_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct CompletionsArgs {
    /// The shell to print the script for.
    #[arg(value_enum)]
    pub shell: CompletionShell,
}

/// The shells `gic completions` prints a script for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
}

const COMPLETIONS_HELP: &str = "Print a shell completion script: bash, zsh, fish, powershell or elvish.

The script completes commands, flags and their fixed values, such as `--type` or `--until`. It does not complete PRs, repos or logins. Save it where your shell loads completions, then open a new shell. Print it again after you update gic: a new command or flag is not in the old script.

  bash        gic completions bash > ~/.local/share/bash-completion/completions/gic
  zsh         gic completions zsh > ~/.zfunc/_gic
              (in ~/.zshrc, before compinit: fpath=(~/.zfunc $fpath))
  fish        gic completions fish > ~/.config/fish/completions/gic.fish
  powershell  add to $PROFILE: gic completions powershell | Out-String | Invoke-Expression
  elvish      add to rc.elv: eval (gic completions elvish | slurp)

The release archives have these scripts in their completions folder. Prints the script to stdout, also into a pipe or a file. Output flags are usage errors. No account, no config, no cache, no network.";

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ConfigCommand {
    /// Print a commented example config with every key and the default
    /// sections. Writes nothing.
    #[command(long_about = CONFIG_EXAMPLE_HELP, after_long_help = EXAMPLES_CONFIG_EXAMPLE)]
    Example,
    /// Import the PR and issue sections of a gh-dash config. Shows what
    /// it would add; --confirm writes it.
    #[command(long_about = CONFIG_IMPORT_GH_DASH_HELP, after_long_help = EXAMPLES_CONFIG_IMPORT_GH_DASH)]
    ImportGhDash(ImportGhDashArgs),
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ImportGhDashArgs {
    /// The gh-dash config to read. Default: GH_DASH_CONFIG, else
    /// gh-dash/config.yml under XDG_CONFIG_HOME, else
    /// ~/.config/gh-dash/config.yml.
    pub file: Option<std::path::PathBuf>,
    /// Write the sections into gic's config. Without it, nothing is
    /// written.
    #[arg(long)]
    pub confirm: bool,
}

const CONFIG_IMPORT_GH_DASH_HELP: &str = "Import the PR and issue sections of a gh-dash config. Shows what it would add; --confirm writes it.

Reads gh-dash's prSections and issuesSections and adds each as a [[sections]] or [[issues.tabs]] entry of gic's config. The query is gh-dash's filters, with archived:false added unless they name archived: (gh-dash adds it too). Everything else is listed by name with why it is not imported: other keys (theme, keybindings, defaults, notificationsSections), each section's layout and limit, and a section whose filters use a Go template ({{ nowModify \"-2w\" }}): gic does not run templates.

It adds and never changes a section. A section whose query the config has already, also under another title, is already there. A section whose title the config has with another query is a clash: the whole import is refused and nothing is written. When the config has no [[sections]] it shows the defaults, so the import writes the defaults first and they stay; the same for [[issues.tabs]]. The write keeps every byte of the config, as `:theme` does, and the result must load.

Exit status: 6 for a preview (nothing written), 0 when written or when nothing is to add, 1 when refused or when either file cannot be read. No account, no cache, no network.";

const CONFIG_EXAMPLE_HELP: &str = "Print a commented example config with every key and the default sections. Writes nothing.

Prints TOML to stdout, also when stdout is not a terminal, so you can save it: `gic config example > ~/.config/gic/config.toml` (`gic doctor` names the file). Every key is commented out with its default, so the printed file changes nothing until you edit it. [[sections]] replaces the default sections: the example lists the four defaults, to keep them when you add your own. No account, no cache, no network.";

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum StatsCommand {
    /// Remove the history file of every account on this machine (with
    /// --account, of that one). Shows what it would remove; --confirm
    /// removes it.
    #[command(long_about = STATS_FORGET_HELP, after_long_help = EXAMPLES_STATS_FORGET)]
    Forget(StatsForgetArgs),
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct StatsForgetArgs {
    /// Remove the files. Without it, nothing is removed.
    #[arg(long)]
    pub confirm: bool,
}

const STATS_FORGET_HELP: &str = "Remove the history file of every account on this machine (with --account, of that one). Shows what it would remove; --confirm removes it.

The history file (history.db in the state directory, one per account) keeps one row of numbers and IDs per landed commit for 400 days, so numbers such as how long CI usually takes outlive the 30-day cache. It holds repo IDs, PR numbers, commit IDs and times, also of private repos; no titles, logins, branch names or tag names. gic starts a new file at its next sync.

--account narrows it to one account, which a cache on this machine must name. The file goes with its -wal and -shm files. A gic that runs now keeps writing only to the removed file, which is gone when it quits.

Exit status: 6 when it shows files and removes nothing, 0 when it removed them or found none, 1 when a file cannot be removed. No token, no cache and no network.";

const EXAMPLES_STATS_FORGET: &str = "Examples:
  # See which history files would go
  gic stats forget

  # Remove them
  gic stats forget --confirm

  # Only one account's
  gic stats forget --account me@github.com --confirm";

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum SkillCommand {
    /// Write the agent skill where coding agents read it.
    #[command(long_about = SKILL_INSTALL_HELP, after_long_help = EXAMPLES_SKILL_INSTALL)]
    Install(SkillInstallArgs),
    /// Remove the agent skill that `skill install` wrote.
    #[command(long_about = SKILL_UNINSTALL_HELP, after_long_help = EXAMPLES_SKILL_UNINSTALL)]
    Uninstall(SkillUninstallArgs),
}

const SKILL_UNINSTALL_HELP: &str = "Remove the agent skill that `skill install` wrote.

Removes the files of the skill from the same directories as `skill install` with the same --agent and --scope, and prints each file. Codex and GitHub Copilot read one copy (.agents/skills/gic): --agent codex or copilot removes it for both. Only files that still hold what gic wrote are removed; then the record of them, and each directory when it is empty. A file you added stays, and so does its directory. A file that changed since gic wrote it stops the command: nothing is removed, and it exits 6. Add --force to remove such files too. It never removes through a symbolic link at the skill directory or its files, nor, with --scope project, at a folder above it in the project. It edits no agent's config: remove the MCP server with your client (for Claude Code, `claude mcp remove gic`).";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct SkillUninstallArgs {
    /// The agent to remove the skill for.
    #[arg(long, value_enum, default_value_t = SkillAgent::All)]
    pub agent: SkillAgent,
    /// user: your home directory; project: this repository.
    #[arg(long, value_enum, default_value_t = SkillScope::User)]
    pub scope: SkillScope,
    /// Also remove files that changed since gic wrote them.
    #[arg(long)]
    pub force: bool,
}

const SKILL_INSTALL_HELP: &str = "Write the agent skill where coding agents read it.

Writes the skill built into this gic (SKILL.md and its references) into each agent's skill directory, and prints each file it wrote. User scope: ~/.claude/skills/gic (Claude Code) and ~/.agents/skills/gic (Codex, GitHub Copilot). Project scope: the same directories under the root of the git repository that holds the current directory (else the current directory). It edits no other file, and no agent's config.

Run it again after an update of gic: it replaces the files that gic wrote before. A file that changed since gic wrote it stays as it is: then nothing is written, and it exits 6. Add --force to replace such files. It never writes through a symbolic link at the skill directory or its files, nor, with --scope project, at a folder above it in the project.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct SkillInstallArgs {
    /// The agent to install for.
    #[arg(long, value_enum, default_value_t = SkillAgent::All)]
    pub agent: SkillAgent,
    /// user: for all your projects; project: for this repository only.
    #[arg(long, value_enum, default_value_t = SkillScope::User)]
    pub scope: SkillScope,
    /// Replace files that changed since gic wrote them.
    #[arg(long)]
    pub force: bool,
}

/// The coding agents `skill install` knows (NEX-164).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SkillAgent {
    /// Claude Code, Codex and GitHub Copilot.
    All,
    /// Claude Code.
    Claude,
    /// OpenAI Codex.
    Codex,
    /// GitHub Copilot (CLI, cloud agent, VS Code and JetBrains).
    Copilot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SkillScope {
    /// Your home directory: every project.
    User,
    /// The current git repository.
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum XrayCommand {
    /// A pull request's commits, each with its review threads.
    #[command(long_about = XRAY_HELP, after_long_help = EXAMPLES_XRAY_PR)]
    Pr(XrayPrArgs),
    // NEX-345.
    /// Two versions of a pull request compared: the files the PR changed
    /// between them.
    #[command(long_about = XRAY_COMPARE_HELP, after_long_help = EXAMPLES_XRAY_COMPARE)]
    Compare(XrayCompareArgs),
    /// A path of a repo: open PRs on it, merged PRs, owners, and files
    /// that change with it.
    #[command(long_about = XRAY_PATH_HELP, after_long_help = EXAMPLES_XRAY_PATH)]
    Path(XrayPathArgs),
}

const XRAY_PATH_HELP: &str = "A path of a repo: open PRs on it, merged PRs, owners, and files that change with it.

From the cache; --sync reads GitHub first: the repo's default branch, what the path is there and its CODEOWNERS file (1 point), then the PRs merged into the default branch in the window that the cache does not hold yet, each with its first 100 files and reviews (1 point and about 3 s for each 50 PRs, at most 20 pages; the newest first). A path matches a file that is the path or under it, so a folder works too. Renames are not followed: a file under its old name is another path. Four sections, each a `section` record with its state (complete, partial, cut, unknown or not_read) and its own read time, then its rows. open_prs: the open PRs in your sections and `gic next`'s searches whose stored file list holds the path, with CI, review and conflict state; a PR whose files gic does not know is `open_not_known`: it may touch the path. merged_prs: the PRs merged in the window (--since 30d by default, 12h to 90d, by merge time), newest first, with CI on the branch, reverts and release from `gic landed` when it holds the merge commit; a PR with more than 100 files that does not list the path is counted as cut. owners: the CODEOWNERS rule that matches (file, line, pattern, owners; the last match wins), `no_rule` (no owner), or unknown when GitHub reports errors in the file, a line uses syntax GitHub does not take, the file cannot be read, or the path is a folder. recent_hands: who wrote and who reviewed the merged PRs on the path, with dates, newest first: facts, not a ranking. co_change: files that the same merged PRs changed, as counts (`7 of 9`), from 3 PRs on, from PRs with at most 50 files; never a probability. In the TUI, `T` on a file opens the same view.";

const XRAY_HELP: &str = "A pull request's commits, each with its review threads.

From the cache; --sync reads the PR and its commits from GitHub first (1 point for the PR, 1 for each 100 threads after its first 100, 1 for each 100 commits). One record per commit, oldest first: its oid, headline, author, times, lines added and removed, how many files it changes (\"unknown\" when GitHub does not count them), and its review threads with their IDs. A thread goes under the commit its first comment was written on. A thread whose commit is no longer in the PR (a force push) is in a `gone` record of that commit; a thread whose commit gic does not know is in a `not_known` record that says why. --limit N prints at most N commits (1 to 250); --after takes the `next` of the last `end` record and goes on from there. GitHub lists at most 250 commits of a PR. In the TUI, `:xray pr` opens the tree, which also reads a commit's files when you unfold it.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct XrayPathArgs {
    /// The repo: owner/name.
    pub repo: String,
    /// A file or folder in it, such as src/main.rs.
    pub path: String,
    /// How far back merged PRs reach, by merge time: 12h, 30d or 2w, at
    /// most 90d. Default: 30d.
    #[arg(long, value_name = "WHEN")]
    pub since: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct XrayPrArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
}

const XRAY_COMPARE_HELP: &str = "Two versions of a pull request compared: the files the PR changed between them.

A version is vN (such as v3, the numbers `xray pr` prints) or a head commit's oid (7 to 40 hex characters; a short oid must start the head of one version). A number names a version as gic stored it: a sync that learns of a new push can number the versions again. The output always prints both head oids: pass them to repeat the exact compare. The older version comes first, whatever the order you give.

From the cache: a compare of two commits never changes, so gic keeps it. --sync reads the PR and its commits from GitHub first (as `xray pr --sync`), then the compare when it is not stored (1 GraphQL query and 1 to 3 REST compares), then counts the lines of an amended or squashed history from the two versions' files (at most 20 MB of file text a run). Without --sync and no stored compare: not_found, with the hint to pass --sync.

Records: meta (both heads and versions, how the two relate, the merge bases, the totals, whether the compare is a rebase only, and when it was read), then one `file` record for each file the PR changed: its path, its change, its line counts, or why it has none. With one merge base the counts are between the two heads. After a new base they are the PR's own change at each version (each head against its merge base): the base's lines are never counted. Files that only moved with the new base, and files only the new base changed, are counted in meta; --all lists them too, after the PR's files. --limit N prints at most N files (1 to 300); --after takes the `next` of the `end` record. In the TUI, `:xray compare` opens the versions compared over the PR's x-ray.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct XrayCompareArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    /// One version: vN (such as v2) or a head commit's oid.
    #[arg(value_name = "A")]
    pub a: String,
    /// The other version: vN or a head commit's oid.
    #[arg(value_name = "B")]
    pub b: String,
    /// Also list the files that only moved with a new base, and the
    /// files only the new base changed.
    #[arg(long)]
    pub all: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum WatchCommand {
    /// Wait until a pull request reaches a state; one line per change.
    #[command(long_about = WATCH_HELP, after_long_help = EXAMPLES_WATCH)]
    Pr(WatchPrArgs),
    /// Print what happens to every change I follow, as it comes.
    #[command(long_about = WATCH_MINE_HELP, after_long_help = EXAMPLES_WATCH_MINE)]
    Mine(WatchMineArgs),
}

const WATCH_HELP: &str = "Wait until a pull request reaches a state; one line per change.

Reads the PR from GitHub every --interval (1 point each) and prints a JSON record per line: `meta`, a `state` record each time the checks, the verdict or the newest review or comment change (no heartbeat), and `end`. It stops when the --until state comes (exit 0), when the PR closes or merges first (exit 9), or at --timeout (exit 10); a rate limit or a refused token stops it with that error. Built for monitors that turn each line into an event.

States: checks (every check finished), failure (a check failed), ready (pr status says ready), merged, review (a new review or review comment).";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct WatchPrArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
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

const WATCH_MINE_HELP: &str = "Print what happens to every change I follow, as it comes: my PRs, and the PRs and issues I chose with `*` in the TUI.

One JSON record per line: `meta` (the cursor it starts at, what is followed, what it may ask GitHub in an hour), a `change` record for each new event, as `gic next --following` prints it, a `state` record when the source changes (GitHub, the cache, a rate limit, no network, reads that keep failing), and `end` with the cursor to go on from. No heartbeat. Without --after it starts now; with --after CURSOR, after that event. A cursor of another log is cursor_gone (exit 7).

It shares the schedule with the TUI: while another gic reads GitHub, it reads only the cache. Else it reads every 60 seconds while something moved in the last hour, then every 5 minutes; --interval and many open PRs only make it slower, so it stays under 1,000 GraphQL points an hour (meta.budget). A rate limit and a lost network do not end it, also not at the start. It ends at --timeout (exit 10; 8 hours by default), at Ctrl-C (exit 130), when nobody reads its output (exit 0), or with an error, such as a refused token (exit 3). For one look, run `gic next --following --sync`.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct WatchMineArgs {
    /// Seconds between reads of GitHub, at least 60.
    #[arg(long, value_name = "SECS", default_value_t = crate::session::mine::ACTIVE_SECS)]
    pub interval: u64,
    /// Seconds before it ends (exit 10).
    #[arg(long, value_name = "SECS", default_value_t = crate::session::mine::DEFAULT_TIMEOUT_SECS)]
    pub timeout: u64,
}

impl WatchMineArgs {
    /// The loop's settings; a too short interval or no time at all is a
    /// usage error. `after`: the text of `--after`.
    pub fn plan(&self, after: Option<&str>) -> crate::Result<crate::session::mine::Plan> {
        use crate::session::mine::ACTIVE_SECS;
        if self.interval < ACTIVE_SECS {
            return Err(crate::Error::Usage(format!(
                "--interval must be at least {ACTIVE_SECS} seconds"
            )));
        }
        if self.timeout == 0 {
            return Err(crate::Error::Usage(
                "--timeout must be at least 1 second".into(),
            ));
        }
        Ok(crate::session::mine::Plan {
            after: after.map(crate::agent::Cursor::parse).transpose()?,
            interval_secs: self.interval,
            timeout_ms: self.timeout.saturating_mul(1000),
            spent_ms: 0,
        })
    }
}

const SCHEMA_HELP: &str = "The JSON Schema of the records each command prints.

Prints one JSON document: per command, the JSON Schema (2020-12) of its records (`meta`, the rows, `end`); the error line on stderr; and the exit status of each error code. Every field the schema lists as required is always present; `null` and `\"unknown\"` are values its type names. One field is there only when it applies: `meta.repo_from`, where the repo of a bare PR or issue number came from. Field names only grow. No account and no network.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct SchemaArgs {
    /// Only this command, for example `next` or `pr status`. Default:
    /// every command that prints records.
    #[arg(value_name = "COMMAND", num_args = 0..)]
    pub command: Vec<String>,
}

const NEXT_HELP: &str = "The PRs that wait on me, each with its reasons.

Derived from what gic stored, never guessed: review requested of me, new commits since my review, my PRs with changes requested or failing CI, my PRs blocked (and why), and my PRs ready to merge or in the merge queue. Others' PRs come first. Three built-in searches feed it; --sync reads them, and the details of my PRs, first. What gic could not tell is counted in the meta record, never shown as a reason.

--following prints what changed on what I follow instead (my PRs, and the PRs and issues I chose with `*` in the TUI): one record per event of the change log, oldest first, each with the change's standing as of the last pass (meta.passed_ms) and the command that shows it now. With --after CURSOR (the `next` of an `end` record), the events after it; without, those of the last 24 hours. A cursor of another log (a rebuilt cache) is cursor_gone (exit 7). --sync reads the searches, then the repos of my world and of what I follow, then runs the log's pass.";

const SHIPPED_HELP: &str = "My PRs of a window: what I opened, merged and closed, what shipped, what was reverted, and what waits.

From the cache; --sync reads it from GitHub first: four searches for my PRs (merged, closed without a merge, opened in the window, and still open from before it), 100 a page, about 1 point and 1.5 s a page, with state, times, branches, merge commit, repo and URL only. A search is complete only when the rows equal GitHub's count and none is hidden from the token; else it says how many of how many it read. Complete means complete for what this token can see: GitHub leaves the repos a token cannot reach out of its count, and the meta record says the token's reach. A window that holds more than the 1,000 rows a search lists is read in parts.

The counts come in this order: opened, merged, released, reverted, closed, open, and how many of the open ones wait on me; then my PRs still open from before the window, with their own split. A draft never waits on me. Each count keeps its PRs. Not known is a count of its own, never a guess: whether a release holds a merged PR (the repo is not in my world, or its CI on main has not settled), whether a commit reverted it, and whether an open PR waits on me. Release, revert and CI on main come from Landed, for repos in my world. --repo, --head-prefix and --label choose rows (an agent's branch prefix or label); gic never guesses who typed the code, and never estimates cost. Each PR has its stable URL.

To share: --format md prints Markdown with local dates, the counts and each PR's link by outcome; --receipt prints the counts and bars in a box. Neither has titles. --public leaves private repos out, of the records too.";

const SEARCH_HELP: &str = "Find cached PRs (title, body, comments, commits) and landed commits.

Local only: it reads the cache, never the host, so it finds what a sync stored. A PR must hold every term in its title, body, review comments or commit messages (read with its detail); a landed commit in its headline. PRs come first, then landed commits. A term matches a word, the start of a word (`codespace` finds `codespaces`), a part of a name joined by - or _ (`token` finds `refresh_token`), or, from 3 characters, text inside a word (`token` finds `accessToken`). Search syntax is text: `OR`, quotes and `*` are searched as typed. To search for a term that starts with -, put -- first: `gic search -- --json`.

Qualifiers test what the cache stores, alone or with terms: `author:lena`, `repo:cli/cli`, `org:cli` (a part of the text), `is:pr`, `is:commit`, `is:open`, `is:closed`, `is:merged`, `is:draft`, `#123` and `since:7d` (30m, 12h, 7d, 2w). `|` is OR (`author:lena|sam`), a leading - excludes (`gic search -- token -is:draft`). A landed commit has no PR state: `is:open` and `-is:open` both leave it out. Any other `name:value` is a term.";

const STATUS_HELP: &str = "One line for tmux, herdr or a statusline: what I follow that is off track, my PRs that wait on me, and my merged PRs not seen in a release, then how old the oldest part is.

From the cache only: it never reads GitHub, and it is fast enough to run every few seconds. Off track is the Following tab's count. Wait on you and not released come from the stored census of my PRs (`gic shipped --sync` reads it, or the Shipped tab of :next), whatever its window: wait on you counts my open PRs of the window and from before it; not released counts my merged PRs of the window that no release holds.

A count is never a guess: ? is not known (no census is stored), and 6+ is at least 6 (a search did not read every row, or some rows' track, wait or release is not known). --line prints only the line, also when stdout is not a terminal; without it, the records (--json, --ndjson), or the line and why a part is ? or a floor.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct StatusArgs {
    /// Print only the line, also when stdout is not a terminal.
    #[arg(long)]
    pub line: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ShippedArgs {
    /// The window: 7d, 30d or 90d, up to now.
    #[arg(long, value_name = "DAYS", default_value = "30d", value_parser = crate::shipped::parse_since)]
    pub since: u32,
    /// Only PRs of this repo (owner/name).
    #[arg(long, value_name = "OWNER/NAME")]
    pub repo: Option<String>,
    /// Only PRs whose head branch starts with this text, such as an
    /// agent's prefix (codex/).
    #[arg(long, value_name = "PREFIX")]
    pub head_prefix: Option<String>,
    /// Only PRs with this label.
    #[arg(long, value_name = "NAME")]
    pub label: Option<String>,
    /// md: Markdown to share: the counts and each PR's link, no titles.
    #[arg(long, value_enum, conflicts_with = "receipt")]
    pub format: Option<ShippedFormat>,
    /// Counts and bars only, in a box, to share: no titles, no links.
    #[arg(long)]
    pub receipt: bool,
    /// Leave out PRs of private repos.
    #[arg(long)]
    pub public: bool,
}

/// How `shipped` prints text to share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ShippedFormat {
    /// Markdown: the counts and each PR's link, no titles.
    Md,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct SearchArgs {
    /// The terms to find (a PR must hold them all) and qualifiers.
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
    /// one: the CI board, what is red in my work.
    pub pr: Option<String>,
    /// With a PR: only the checks that need a look (failing, running,
    /// unknown, cancelled), as the board lists them; `meta.counts` counts
    /// every check.
    #[arg(long)]
    pub needs_look: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum CiAction {
    /// Re-run the failed jobs of every failed workflow run on the PR's
    /// head (a write).
    #[command(long_about = RERUN_HELP, after_long_help = EXAMPLES_CI_RERUN)]
    Rerun(CiRerunArgs),
    /// Why the PR's CI failed: file annotations and the log lines around
    /// each error, inside a byte budget.
    #[command(long_about = FAILURES_HELP, after_long_help = EXAMPLES_CI_FAILURES)]
    Failures(CiFailuresArgs),
}

const CI_HELP: &str = "A pull request's checks, or the CI board without one; `ci rerun` re-runs their failed jobs.

`gic ci` prints the CI board, as the TUI shows it: my open PRs whose CI fails, runs or waits for approval, each with the checks that need a look as its last detail read them; the default branches of my world that are red now, or that passed only on a re-run; and my PRs in a merge queue. A PR or a branch whose CI gic does not know is counted, never listed as passing. `gic ci <PR>` prints the PR's checks: the newest run of each, worst first; with --needs-look only those the board lists (failing, running, unknown, cancelled; at most 20 running and 48 KiB of checks, `meta.left_out` counts the rest), and `meta.counts` counts every check. The board lists at most 10 checks per PR and counts the rest; --json and --ndjson keep it under 54 KiB: 5 checks per PR, then fewer rows. My failing PRs keep their place first, then red default branches, my running and waiting PRs, my PRs in a merge queue, and branches green after a re-run; `meta.mine_left_out`, `meta.branches_left_out` and `meta.queue_left_out` count the rows left out. Human output lists every row.

Both read the cache. --sync reads GitHub first: for the board, the reads of `gic next --sync` and then those of `gic landed --sync`, as `r` on the board does; for a PR, its detail (about 1 point). In the TUI, `:ci` and `:ci <PR>` open the same views. `gic ci failures <PR>` says why a check failed.";

const FAILURES_HELP: &str = "Why the PR's CI failed: file annotations and the log lines around each error, inside a byte budget.

Reads the PR's checks from GitHub now, then for each failed check its annotations on a file and line, and, for a GitHub Actions job, its log: the lines around each error first, then the log's last lines. Everything fits in --max-bytes (32 KB by default); what did not fit is marked `truncated`. At most 10 failed jobs are read. A job that is still running has no log yet; a failed job's log is there as soon as the job ends.

Is the failure the PR's? Each failed job also says how the same job (workflow and name) is on the tip of the PR's base branch now: `base_state` red, green, running, not_run (the tip ran no such job and nothing that could start it still runs: no comparison) or unknown. And `push_range`: the PR's pushes from its last green run of the job to its first red one. Each read is a GraphQL request of 1 point, and a commit with more than 100 checks takes up to 4 more pages: the base tip 1 request (at most 5); for a job that still runs there, the 4 commits below it 1 more (at most 17); the PR's commits, when gic has none for its head, 1 for each 100; the runs of at most 10 older pushes that gic has no run of the job for, 2 (at most 42). A rate limit or a refused token stops these reads.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct CiFailuresArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    /// The budget for all text printed, in bytes (at least 1024).
    #[arg(long, value_name = "BYTES", default_value_t = crate::failures::DEFAULT_MAX_BYTES)]
    pub max_bytes: usize,
}

const RERUN_HELP: &str = "Re-run the failed jobs of every failed workflow run on the PR's head.

Without --confirm nothing is sent: it prints each run it would re-run, with its jobs and a plan_id, and exits with status 6 (refused_write). With --confirm <plan_id> it checks that the runs to re-run are still the ones that plan named (else exit 11, plan_stale, and nothing is sent), then sends one run at a time, each once (GitHub has no idempotency key), and reports whether each re-run started. Needs the repo scope, or Actions write for a fine-grained token.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct CiRerunArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    /// Send the re-runs the dry run named: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct NextArgs {
    // NEX-438, ADR 0036.
    /// What changed on what I follow, from the change log: the news
    /// after --after, or of the last 24 hours.
    #[arg(long)]
    pub following: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct SyncArgs {
    // NEX-92.
    /// Also read my world's events and landings again and replace them.
    /// Agent cursors then answer cursor_gone once.
    #[arg(long)]
    pub full: bool,
    /// With --full: only this repo (owner/name).
    #[arg(long, value_name = "OWNER/NAME", requires = "full", value_parser = repo_name)]
    pub repo: Option<String>,
}

/// Whether `name` is `owner/name` as GitHub names a repo: two parts of
/// ASCII letters, digits, `-`, `_` and `.`, neither `.` nor `..`.
pub fn is_repo_name(name: &str) -> bool {
    name.split_once('/').is_some_and(|(owner, repo)| {
        let part = |s: &str| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        part(owner) && part(repo)
    })
}

/// A `--repo` value (NEX-224): anything but `owner/name` is a usage error,
/// never a filter that matches nothing.
fn repo_name(text: &str) -> std::result::Result<String, String> {
    if is_repo_name(text) {
        Ok(text.to_owned())
    } else {
        Err("a repo is owner/name, such as cli/cli".into())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct LandedArgs {
    /// Only this repo (owner/name); --sync then reads only it.
    #[arg(long, value_name = "OWNER/NAME", value_parser = repo_name)]
    pub repo: Option<String>,
    /// How far back: 30m, 12h or 7d, at most 30d, or `last` (mapped
    /// since I last looked). Default: 1d.
    #[arg(long, value_name = "WHEN")]
    pub since: Option<String>,
    /// Only the rows that pass this line, as `/` filters the view: words, `repo:`, `@author`, `ci:fail`, `is:unreleased`, `-is:bot` and the view's other fields.
    // NEX-414: a term can start with `-`.
    #[arg(long, value_name = "LINE", allow_hyphen_values = true)]
    pub filter: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct ActivityArgs {
    /// Only this repo (owner/name); --sync then reads only it.
    #[arg(long, value_name = "OWNER/NAME", value_parser = repo_name)]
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
    /// Only the rows that pass this line, as `/` filters the view: words, `repo:`, `@actor`, `kind:force-push`, `pr:`, `-author-kind:bot` and the view's other fields.
    // NEX-414: a term can start with `-`.
    #[arg(long, value_name = "LINE", allow_hyphen_values = true)]
    pub filter: Option<String>,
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

const DEMO_HELP: &str = "The TUI on demo data: no token, no network, nothing sent or stored.

Opens the TUI with a made-up organization and a made-up account (ana-oc), so you can try gic before you give it a token. The header says \"demo data\" on every screen.

It needs no gh and no token, and it reads none. It opens no network connection and starts no other program. It does not read or write your config, cache, state, history or log, and it leaves no file behind. A write opens its dialog and then answers \"demo data: nothing is sent\". The update check is off. Only NO_COLOR and the terminal's own variables are read.

The demo holds one week of one organization: the review queue, `:next`, what landed, the CI board, activity, the issues with the PRs that fix them, and each open pull request with its diff and its history. api-gateway#4812 has threads, a failing check with its log, and a new version since your review. What the demo does not hold says \"this part is not in the demo\". `:search` finds only `lock`.

It needs a terminal, as `gic` does. An agent gets a usage error: the demo answers no command and prints no JSON.

Exit status: 0 after you quit; 2 without a terminal, for an agent, or with an output flag or --account; 128 plus the signal number when a signal stopped it.";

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
    /// points, 1 more per 50 PRs merged in each repo of the landed sample,
    /// and one read of the first section.
    #[arg(long)]
    pub verify: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum PrCommand {
    /// A section's pull requests from the cache, each with its state.
    #[command(long_about = PR_LIST_HELP, after_long_help = EXAMPLES_PR_LIST)]
    List(PrListArgs),
    /// One pull request: its body, reviews and conversation.
    #[command(long_about = PR_SHOW_HELP, after_long_help = EXAMPLES_PR_SHOW)]
    Show(PrShowTextArgs),
    /// Why a pull request waits, and what blocks it.
    ///
    /// The TUI opens the PR; its Merge line says it. The CLI prints a
    /// record from the cache; --sync reads the PR from GitHub first, then
    /// what landed on its base branch since its merge base.
    #[command(after_long_help = EXAMPLES_PR_STATUS)]
    Status(PrShowArgs),
    /// A pull request's review threads, with the ID to resolve each.
    #[command(long_about = THREADS_HELP, after_long_help = EXAMPLES_PR_THREADS)]
    Threads(PrThreadsArgs),
    /// Open pull requests that change the same files.
    #[command(long_about = OVERLAP_HELP, after_long_help = EXAMPLES_PR_OVERLAP)]
    Overlap(PrOverlapArgs),
    /// Approve the pull request, for its head commit. A write.
    #[command(after_long_help = write_help(EXAMPLES_APPROVE))]
    Approve(PrTextWriteArgs),
    /// Request changes on the pull request, with a text. A write.
    #[command(after_long_help = write_help(EXAMPLES_REQUEST_CHANGES))]
    RequestChanges(PrTextWriteArgs),
    /// Comment on the pull request, or on lines of its diff. A write.
    #[command(after_long_help = write_help(EXAMPLES_COMMENT))]
    Comment(PrCommentArgs),
    /// Reply to a review thread (its ID from `pr threads`). A write.
    #[command(after_long_help = write_help(EXAMPLES_REPLY))]
    Reply(PrThreadTextArgs),
    /// Resolve a review thread (its ID from `pr threads`). A write.
    #[command(after_long_help = write_help(EXAMPLES_RESOLVE))]
    Resolve(PrThreadWriteArgs),
    /// Unresolve a review thread (its ID from `pr threads`). A write.
    #[command(after_long_help = write_help(EXAMPLES_UNRESOLVE))]
    Unresolve(PrThreadWriteArgs),
    /// Mark a draft pull request ready for review. A write.
    #[command(after_long_help = write_help(EXAMPLES_READY))]
    Ready(PrWriteArgs),
    /// Convert the pull request to a draft. A write.
    #[command(after_long_help = write_help(EXAMPLES_DRAFT))]
    Draft(PrWriteArgs),
    /// Ask someone for a review: a past reviewer, or anyone the repo can
    /// assign. A write.
    #[command(after_long_help = write_help(EXAMPLES_REQUEST_REVIEW))]
    RequestReview(PrReviewerArgs),
    /// Merge the pull request the repo's way, when its merge line says
    /// ready. A write.
    #[command(long_about = MERGE_HELP, after_long_help = write_help(EXAMPLES_MERGE))]
    Merge(PrWriteArgs),
    /// Close the pull request without merging it. A write.
    #[command(after_long_help = write_help(EXAMPLES_CLOSE))]
    Close(PrWriteArgs),
    /// Reopen a closed pull request. A write.
    #[command(after_long_help = write_help(EXAMPLES_REOPEN))]
    Reopen(PrWriteArgs),
}

const MERGE_HELP: &str = "Merge the pull request the repo's way, when its merge line says ready.

It reads the PR from GitHub first; `pr status` shows the same merge line. Only a ready PR merges: into the merge queue when its base branch has one, else at once with your default merge method (the one you used last, or the repo's default). One exception: a PR that waits only for required checks that still run gets auto-merge, when the repo allows it; GitHub then merges it after they pass. A blocked PR, or one whose state GitHub has not computed yet, is refused with the reason, and nothing is sent. The merge names the head commit it read (`expectedHeadOid`): GitHub refuses it if the head moves first.";

const OVERLAP_HELP: &str = "Open pull requests that change the same files.

Reads only the cache: the open PRs in your sections and `gic next`'s searches, grouped by the files they share. Only PRs on the same repo and base branch can overlap. A group is a set of PRs and the files every one of them changes; a PR can be in several groups. Each PR shows GitHub's mergeable for its own head against the base: it says nothing about the other PRs. A sync reads each open PR's first 100 changed files when its head moves (1 point for 50 PRs); a PR with more files, or whose files were not read yet, is listed as not known: it may overlap, gic cannot tell. Opening such a PR in the TUI reads all its files. Run `gic sync` first for fresh data.";

const WRITE_HELP: &str = "Without --confirm nothing is sent: it reads the PR from GitHub, prints what it would send and a plan_id, and exits with status 6 (refused_write). With --confirm <plan_id> it sends the write once, if it is still the one that plan named: same head commit, same text, same thread or reviewer (else exit 11, plan_stale, and nothing is sent). In the TUI's : bar the command opens the confirmation dialog instead.";

const EXAMPLES_DOCTOR: &str = "Examples:
  # Check the setup offline
  gic doctor

  # Also ask GitHub whose each token is
  gic doctor --online

  # Check each cache whole, and compare a sample with GitHub
  gic doctor --full --verify";

const EXAMPLES_DEMO: &str = "Examples:
  # Try the TUI before you give gic a token
  gic demo";

const EXAMPLES_SYNC: &str = "Examples:
  # Read every section, what waits on me and my world from GitHub
  gic sync

  # Read one repo's events and landings again
  gic sync --full --repo cli/cli";

const EXAMPLES_ACTIVITY: &str = "Examples:
  # What happened in my repos in the last 12 hours
  gic activity --since 12h

  # Force pushes no bot made, read from GitHub first; `/` in the TUI
  gic activity --filter 'kind:force-push -author-kind:bot' --sync

  # The next page: the `next` of the last `end` record
  gic activity --ndjson --after CURSOR";

const EXAMPLES_LANDED: &str = "Examples:
  # What landed in the last week
  gic landed --since 7d

  # One repo, read from GitHub first
  gic landed --repo cli/cli --sync

  # Red landings that no bot wrote, filtered as `/` filters the view
  gic landed --filter 'ci:fail -is:bot'";

const EXAMPLES_NEXT: &str = "Examples:
  # The PRs that wait on me
  gic next

  # Read the searches from GitHub first; the first 10 only
  gic next --sync --limit 10

  # What changed on what I follow since the last call
  gic next --following --json --after v1.0123456789abcdef0123456789abcdef.42";

const EXAMPLES_SHIPPED: &str = "Examples:
  # My PRs of the last 30 days, read from GitHub first
  gic shipped --sync --json

  # Markdown for a stand-up: counts and links, public repos only
  gic shipped --since 7d --format md --public

  # Counts only, in a box
  gic shipped --receipt";

const EXAMPLES_STATUS: &str = "Examples:
  # The line for a statusline
  gic status --line

  # In tmux, every 15 seconds
  set -g status-interval 15
  set -g status-right '#(gic status --line)'

  # The records, with why a part is not whole
  gic status --json";

const EXAMPLES_CI: &str = "Examples:
  # What is red in my work
  gic ci

  # The checks of a PR that need a look, read from GitHub first
  gic ci cli/cli#123 --needs-look --sync

  # Why they failed
  gic ci failures cli/cli#123";

const EXAMPLES_SEARCH: &str = "Examples:
  # PRs and landed commits that hold both words
  gic search token refresh

  # Lena's merged PRs of the last week
  gic search author:lena is:merged since:7d

  # A term that starts with -
  gic search -- --json";

const EXAMPLES_SCHEMA: &str = "Examples:
  # The schema of every command
  gic schema

  # Only that of `pr status`
  gic schema pr status";

const EXAMPLES_AGENT_CONTEXT: &str = "Examples:
  # One document about a PR, read from GitHub first
  gic agent-context cli/cli#123 --sync

  # As records, in at most 16 KB
  gic agent-context cli/cli#123 --format json --max-bytes 16384";

const EXAMPLES_MCP: &str = "Examples:
  # Serve the tools, with the write tool
  gic mcp --allow-writes";

const EXAMPLES_SKILL_INSTALL: &str = "Examples:
  # For every agent, in your home directory
  gic skill install

  # For Claude Code, in this repository only
  gic skill install --agent claude --scope project";

const EXAMPLES_SKILL_UNINSTALL: &str = "Examples:
  # Remove the skill from your home directory
  gic skill uninstall

  # And from this repository
  gic skill uninstall --scope project";

const EXAMPLES_COMPLETIONS: &str = "Examples:
  # Completion for zsh
  gic completions zsh > ~/.zfunc/_gic

  # Completion for fish
  gic completions fish > ~/.config/fish/completions/gic.fish";

const EXAMPLES_CONFIG_EXAMPLE: &str = "Examples:
  # Save it as your config (it changes nothing until you edit it)
  gic config example > ~/.config/gic/config.toml";

const EXAMPLES_CONFIG_IMPORT_GH_DASH: &str = "Examples:
  # See what would be added from gh-dash's own config
  gic config import-gh-dash

  # Add it
  gic config import-gh-dash --confirm

  # Another file
  gic config import-gh-dash ~/dotfiles/gh-dash.yml";

const EXAMPLES_XRAY_PR: &str = "Examples:
  # A PR's commits and their threads, read from GitHub first
  gic xray pr cli/cli#123 --sync

  # 50 commits a page; the next page from the `end` record
  gic xray pr cli/cli#123 --limit 50 --after CURSOR";

const EXAMPLES_XRAY_COMPARE: &str = "Examples:
  # What changed between the first and the third push
  gic xray compare cli/cli#123 v1 v3 --sync";

const EXAMPLES_XRAY_PATH: &str = "Examples:
  # Who works on a folder, and what changes with it
  gic xray path cli/cli pkg/cmd/pr --sync

  # Merged PRs of the last 90 days
  gic xray path cli/cli go.mod --since 90d";

const EXAMPLES_WATCH: &str = "Examples:
  # Wait until a PR's checks end
  gic watch pr cli/cli#123 --until checks

  # Wait at most an hour for a review
  gic watch pr cli/cli#123 --until review --timeout 3600";

const EXAMPLES_WATCH_MINE: &str = "Examples:
  # What happens from now on, for 8 hours
  gic watch mine

  # Go on after the last event, for one hour
  gic watch mine --after v1.0123456789abcdef0123456789abcdef.42 --timeout 3600";

const EXAMPLES_PR_LIST: &str = "Examples:
  # My open PRs
  gic pr list --mine

  # A saved section, read from GitHub first
  gic pr list --section 'My PRs' --sync

  # Agents' PRs that ask for my review
  gic pr list --needs-review --head-prefix copilot/";

const EXAMPLES_PR_SHOW: &str = "Examples:
  # A PR's body, reviews and comments, read from GitHub first
  gic pr show cli/cli#123 --sync

  # In a clone: PR 123 of its repo
  gic pr show 123";

const EXAMPLES_PR_STATUS: &str = "Examples:
  # Why a PR waits, read from GitHub first
  gic pr status cli/cli#123 --sync

  # In a clone: PR 123 of its repo
  gic pr status 123";

const EXAMPLES_PR_THREADS: &str = "Examples:
  # The threads not resolved yet, read from GitHub first
  gic pr threads cli/cli#123 --unresolved --sync

  # Only threads with a comment since the last read
  gic pr threads cli/cli#123 --after CURSOR";

const EXAMPLES_PR_OVERLAP: &str = "Examples:
  # Open PRs of one repo that change the same files
  gic pr overlap --repo cli/cli";

const EXAMPLES_CI_RERUN: &str = "Examples:
  # See what it would re-run, and its plan_id (exit 6)
  gic ci rerun cli/cli#123

  # Send exactly that plan
  gic ci rerun cli/cli#123 --confirm PLAN_ID";

const EXAMPLES_CI_FAILURES: &str = "Examples:
  # Why the checks of a PR failed
  gic ci failures cli/cli#123

  # In at most 8 KB
  gic ci failures cli/cli#123 --max-bytes 8192";

/// A review write's notes and its examples (NEX-245): the dry run, then
/// the send with the plan it printed.
fn write_help(examples: &str) -> String {
    format!("{WRITE_HELP}\n\n{examples}")
}

const EXAMPLES_APPROVE: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr approve cli/cli#123

  # Send exactly that plan
  gic pr approve cli/cli#123 --confirm PLAN_ID";

const EXAMPLES_REQUEST_CHANGES: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr request-changes cli/cli#123 --body-file review.md

  # Send exactly that plan
  gic pr request-changes cli/cli#123 --body-file review.md --confirm PLAN_ID";

const EXAMPLES_COMMENT: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr comment cli/cli#123 --body 'Looks good to me.'

  # Send exactly that plan
  gic pr comment cli/cli#123 --body 'Looks good to me.' --confirm PLAN_ID

  # On lines 40 to 42 of a file in the diff (--side old: on removed lines)
  gic pr comment cli/cli#123 --path pkg/cmd/root.go --line 40-42 --body 'Why?'";

const EXAMPLES_REPLY: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr reply cli/cli#123 PRRT_kwDOabc --body 'Done.'

  # Send exactly that plan
  gic pr reply cli/cli#123 PRRT_kwDOabc --body 'Done.' --confirm PLAN_ID";

const EXAMPLES_RESOLVE: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr resolve cli/cli#123 PRRT_kwDOabc

  # Send exactly that plan
  gic pr resolve cli/cli#123 PRRT_kwDOabc --confirm PLAN_ID";

const EXAMPLES_UNRESOLVE: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr unresolve cli/cli#123 PRRT_kwDOabc

  # Send exactly that plan
  gic pr unresolve cli/cli#123 PRRT_kwDOabc --confirm PLAN_ID";

const EXAMPLES_READY: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr ready cli/cli#123

  # Send exactly that plan
  gic pr ready cli/cli#123 --confirm PLAN_ID";

const EXAMPLES_DRAFT: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr draft cli/cli#123

  # Send exactly that plan
  gic pr draft cli/cli#123 --confirm PLAN_ID";

const EXAMPLES_REQUEST_REVIEW: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr request-review cli/cli#123 lena

  # Send exactly that plan
  gic pr request-review cli/cli#123 lena --confirm PLAN_ID";

const EXAMPLES_MERGE: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr merge cli/cli#123

  # Send exactly that plan
  gic pr merge cli/cli#123 --confirm PLAN_ID";

const EXAMPLES_CLOSE: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr close cli/cli#123

  # Send exactly that plan
  gic pr close cli/cli#123 --confirm PLAN_ID";

const EXAMPLES_REOPEN: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic pr reopen cli/cli#123

  # Send exactly that plan
  gic pr reopen cli/cli#123 --confirm PLAN_ID";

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
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    #[command(flatten)]
    pub text: BodyArgs,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrCommentArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    /// Comment on a file of the diff, by its path at the head; needs
    /// `--line`.
    #[arg(long, value_name = "FILE", requires = "line")]
    pub path: Option<String>,
    /// The line, or a range such as `40-42`. It must be in the diff.
    #[arg(long, value_name = "N[-M]", requires = "path", value_parser = line_range)]
    pub line: Option<LineRange>,
    /// Which file the line's number is of: `new`, at the head, or `old`,
    /// before the pull request.
    #[arg(long, value_name = "SIDE", requires = "line", default_value = "new")]
    pub side: DiffSide,
    #[command(flatten)]
    pub text: BodyArgs,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

/// `--line`: one line, or the first and the last of a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineRange {
    pub first: u32,
    pub last: u32,
}

/// `42` or `40-42`.
fn line_range(s: &str) -> Result<LineRange, String> {
    let number = |s: &str| s.parse::<u32>().ok().filter(|n| *n > 0);
    let (first, last) = s.split_once('-').unwrap_or((s, s));
    match (number(first), number(last)) {
        (Some(first), Some(last)) if first <= last => Ok(LineRange { first, last }),
        (Some(_), Some(_)) => Err("the range ends before it starts".into()),
        _ => Err("a line number, or a range such as 40-42".into()),
    }
}

/// `--side`: which file a line's number is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum DiffSide {
    /// The file at the head.
    New,
    /// The file before the pull request.
    Old,
}

impl PrCommentArgs {
    /// The lines the comment is on; `None`: on the pull request.
    fn place(&self) -> Option<crate::writes::Lines> {
        use crate::web::DiffLine;
        let (path, range) = (self.path.as_ref()?, self.line?);
        let at = |n| match self.side {
            DiffSide::New => DiffLine::New(n),
            DiffSide::Old => DiffLine::Old(n),
        };
        Some(crate::writes::Lines {
            path: path.clone(),
            start: (range.first < range.last).then(|| at(range.first)),
            line: at(range.last),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrThreadTextArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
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
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    /// The review thread's ID (`PRRT_…`, from `pr threads`).
    pub thread: String,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrWriteArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrReviewerArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    /// The login of the person to ask: a past reviewer, or anyone the
    /// repo can assign.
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
    /// The lines a comment on the diff is on.
    pub place: Option<crate::writes::Lines>,
    pub login: Option<String>,
    pub text: BodyArgs,
    pub confirm: Option<String>,
}

impl Command {
    /// The `<PR>` argument of a command that names one pull request, to
    /// fill in the repo of a bare number in the shell (NEX-245).
    pub fn pr_arg_mut(&mut self) -> Option<&mut String> {
        Some(match self {
            Self::Pr(p) => match p {
                PrCommand::List(_) | PrCommand::Overlap(_) => return None,
                PrCommand::Show(a) => &mut a.pr,
                PrCommand::Status(a) => &mut a.pr,
                PrCommand::Threads(a) => &mut a.pr,
                PrCommand::Comment(a) => &mut a.pr,
                PrCommand::Approve(a) | PrCommand::RequestChanges(a) => &mut a.pr,
                PrCommand::Reply(a) => &mut a.pr,
                PrCommand::Resolve(a) | PrCommand::Unresolve(a) => &mut a.pr,
                PrCommand::Ready(a)
                | PrCommand::Draft(a)
                | PrCommand::Merge(a)
                | PrCommand::Close(a)
                | PrCommand::Reopen(a) => &mut a.pr,
                PrCommand::RequestReview(a) => &mut a.pr,
            },
            Self::Xray(XrayCommand::Pr(a)) => &mut a.pr,
            Self::Xray(XrayCommand::Compare(a)) => &mut a.pr,
            Self::AgentContext(a) => &mut a.pr,
            Self::Ci(a) => match &mut a.action {
                Some(CiAction::Rerun(r)) => &mut r.pr,
                Some(CiAction::Failures(f)) => &mut f.pr,
                None => a.pr.as_mut()?,
            },
            Self::Watch(WatchCommand::Pr(a)) => &mut a.pr,
            Self::Xray(XrayCommand::Path(_))
            | Self::Watch(WatchCommand::Mine(_))
            | Self::Doctor(_)
            | Self::Demo
            | Self::Sync(_)
            | Self::Activity(_)
            | Self::Landed(_)
            | Self::Next(_)
            | Self::Shipped(_)
            | Self::Status(_)
            | Self::Issues
            | Self::Search(_)
            | Self::Schema(_)
            | Self::Skill(_)
            | Self::Config(_)
            | Self::Completions(_)
            | Self::Stats(_)
            | Self::Issue(_)
            | Self::Mcp(_) => return None,
        })
    }
}

impl IssueCommand {
    /// The `<ISSUE>` argument of a command that names one issue, to fill
    /// in the repo of a bare number in the shell, as gh does (NEX-425).
    /// `issue list` names none: its `--repo` keeps one repo's rows of a
    /// tab that spans repos, so the folder never narrows it; nor does
    /// `issue triage`, whose `--repo` is explicit.
    pub fn issue_arg_mut(&mut self) -> Option<&mut String> {
        Some(match self {
            Self::List(_) | Self::Triage(_) => return None,
            Self::Show(a) => &mut a.issue,
            Self::Status(a) => &mut a.issue,
            Self::Comment(a) => &mut a.issue,
            Self::Label(a) | Self::Assign(a) => &mut a.issue,
            Self::Close(a) => &mut a.issue,
            Self::Reopen(a) => &mut a.issue,
            Self::Transfer(a) => &mut a.issue,
        })
    }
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
                place: None,
                login: None,
                text: text.cloned().unwrap_or_default(),
                confirm: confirm.clone(),
            };
        Some(match self {
            Self::List(_)
            | Self::Show(_)
            | Self::Status(_)
            | Self::Threads(_)
            | Self::Overlap(_) => return None,
            Self::Approve(a) => call(&a.pr, K::Approve, Some(&a.text), &a.confirm),
            Self::RequestChanges(a) => call(&a.pr, K::RequestChanges, Some(&a.text), &a.confirm),
            Self::Comment(a) => {
                let place = a.place();
                let kind = if place.is_some() {
                    K::LineComment
                } else {
                    K::Comment
                };
                WriteCall {
                    place,
                    ..call(&a.pr, kind, Some(&a.text), &a.confirm)
                }
            }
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
            Self::Merge(a) => call(&a.pr, K::Merge, None, &a.confirm),
            Self::Close(a) => call(&a.pr, K::Close, None, &a.confirm),
            Self::Reopen(a) => call(&a.pr, K::Reopen, None, &a.confirm),
        })
    }
}

const THREADS_HELP: &str = "A pull request's review threads, with the ID to resolve each.

From the cache; --sync reads the PR from GitHub first. Each thread has its ID (PRRT_…), file and line, whether it is resolved or outdated, whether you may resolve it, the end of its diff, and its comments with each author's tie to the repo. Pending comments (your unsent review) are left out. Bodies are host text: cleaned, cut at 4 KB, and marked `hidden_markup` when they hold HTML comments or <details>. Everything fits in --max-bytes (32 KB by default). `--after` takes the `next` of the last `end` record: only threads with a comment since then.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrThreadsArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    /// Only threads that are not resolved.
    #[arg(long)]
    pub unresolved: bool,
    /// The budget for all text printed, in bytes (at least 8192).
    #[arg(long, value_name = "BYTES", default_value_t = crate::threads::DEFAULT_MAX_BYTES)]
    pub max_bytes: usize,
}

const PR_LIST_HELP: &str = "A section's pull requests from the cache, each with its state.

Reads the cache: the rows the last sync of the section stored, newest update first. --mine lists your open PRs and --needs-review the PRs that ask for your review (the searches `gic next` reads); --section names a saved section by its title; without one, the first section of the config. --sync reads the section from GitHub first (1 point for each 10 to 25 PRs). Each row has the fields of a `next` row (CI, review, mergeable, size, areas) and `head_at_ms`: the date GitHub gives the head commit. gic says no PR is stale: compare that date with `meta.read_at_ms` yourself. --head-prefix keeps the PRs whose head branch starts with the text (agents' branches such as `copilot/`); a PR whose branch gic does not know (a fork) is left out and counted. --limit N prints the first N rows; --fields keeps only those row fields.";

const PR_SHOW_HELP: &str = "One pull request: its body, reviews and conversation.

From the cache; --sync reads the PR from GitHub first (1 point). Prints the PR (state, branches, head, times), its body, each reviewer's latest approval or change request with its text (GitHub's latestOpinionatedReviews: reviews that only comment keep no text), and the last 50 comments of its conversation (not the review threads: see `pr threads`). Bodies are host text: cleaned, each cut at 4 KB (the PR body at 8 KB), and marked `hidden_markup` when they hold text a reader of the page does not see (HTML comments, <details>, `[//]: # (…)` comments). That hidden text is left out and counted (`hidden_left_out`); --include-hidden keeps it. --max-bytes (32 KB by default) is the budget for the text of the bodies: the PR body first, then reviews, then the newest comments; the end record counts what was left out.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrListArgs {
    /// Only pull requests that request your review.
    #[arg(long)]
    pub needs_review: bool,
    /// Your open pull requests.
    #[arg(long, conflicts_with_all = ["needs_review", "section"])]
    pub mine: bool,
    /// The saved section with this title (case is ignored).
    #[arg(long, value_name = "TITLE", conflicts_with = "needs_review")]
    pub section: Option<String>,
    /// Only PRs whose head branch starts with this text.
    #[arg(long, value_name = "PREFIX")]
    pub head_prefix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrShowTextArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
    pub pr: String,
    /// The budget for the text of the bodies, in bytes (at least 8192).
    #[arg(long, value_name = "BYTES", default_value_t = crate::threads::DEFAULT_MAX_BYTES)]
    pub max_bytes: usize,
    /// Keep hidden text in bodies (HTML comments, <details>, `[//]: #`
    /// comments).
    #[arg(long)]
    pub include_hidden: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct PrOverlapArgs {
    /// Only this repo (owner/name).
    #[arg(long, value_name = "OWNER/NAME")]
    pub repo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PrShowArgs {
    /// A pull request: `owner/repo#123`, a URL, a stable ID, or a number
    /// of the repo in GH_REPO or the current folder's git remote.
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
        if text.starts_with("pr:") {
            return text
                .parse()
                .map(Self::Id)
                .map_err(|e: gic_proto::IdError| Error::Usage(e.to_string()));
        }
        let (host, full_name, number) = parse_ref(text, "pull").ok_or_else(|| {
            Error::Usage(format!(
                "`{text}` is not a pull request; use owner/repo#123, a PR URL or a pr: ID"
            ))
        })?;
        Ok(Self::Ref {
            host,
            full_name,
            number,
        })
    }

    /// [`parse`](Self::parse), and in the TUI's bar a bare number (`123`)
    /// is that PR of `repo` (`owner/name`): the selected row's repo
    /// (NEX-153).
    pub fn parse_in(text: &str, repo: Option<&str>) -> Result<Self> {
        let trimmed = text.trim();
        let number = !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit());
        match (number, repo) {
            (true, Some(repo)) => Self::parse(&format!("{repo}#{trimmed}")),
            (true, None) => Err(Error::Usage(format!(
                "`{trimmed}` needs a repo: select a PR of that repo first, or use owner/repo#{trimmed}"
            ))),
            (false, _) => Self::parse(text),
        }
    }
}

/// `owner/repo#123` (no host) or `https://<host>/owner/repo/<kind>/123`
/// with any tail: the host, `owner/repo` and the number. `kind` is the
/// URL's path word: `pull` for a PR, `issues` for an issue.
fn parse_ref(text: &str, kind: &str) -> Option<(Option<Host>, String, u64)> {
    let (host, full_name, number) = if let Some(rest) = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
    {
        let mut parts = rest.split(['/', '?', '#']);
        let host = parts.next().and_then(|h| Host::parse(h).ok());
        let (owner, repo, word, number) = (parts.next(), parts.next(), parts.next(), parts.next());
        match (host, owner, repo, word, number) {
            (Some(host), Some(owner), Some(repo), Some(word), Some(number)) if word == kind => {
                (Some(host), format!("{owner}/{repo}"), number)
            }
            _ => return None,
        }
    } else {
        let (name, number) = text.rsplit_once('#')?;
        (None, name.to_owned(), number)
    };
    let number = number
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && !number.starts_with(['0', '+']))?;
    let ok_name = full_name.split_once('/').is_some_and(|(owner, repo)| {
        let part = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        part(owner) && part(repo)
    });
    ok_name.then_some((host, full_name, number))
}

/// An issue a command names (ADR 0034): its stable ID, or a readable
/// reference. `owner/repo#123` can also be a pull request: issue and PR
/// numbers share one sequence per repo, so the caller asks the cache,
/// then the host, which one it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueTarget {
    /// A stable ID such as `issue:gh:212613049:15063`.
    Id(gic_proto::IssueId),
    /// `owner/repo#123` (host: the account's) or an issue URL (host: the
    /// URL's).
    Ref {
        host: Option<Host>,
        full_name: String,
        number: u64,
    },
}

impl IssueTarget {
    /// Parse `owner/repo#123`, `https://<host>/owner/repo/issues/123` (any
    /// tail such as `#issuecomment-1` is ignored) or a stable ID.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.starts_with("issue:") {
            return text
                .parse()
                .map(Self::Id)
                .map_err(|e: gic_proto::IdError| Error::Usage(e.to_string()));
        }
        let (host, full_name, number) = parse_ref(text, "issues").ok_or_else(|| {
            Error::Usage(format!(
                "`{text}` is not an issue; use owner/repo#123, an issue URL or an issue: ID"
            ))
        })?;
        Ok(Self::Ref {
            host,
            full_name,
            number,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum IssueCommand {
    /// An issue tab's issues from the cache, each with its fix.
    #[command(long_about = ISSUE_LIST_HELP, after_long_help = EXAMPLES_ISSUE_LIST)]
    List(IssueListArgs),
    /// One issue: its description and conversation.
    #[command(long_about = ISSUE_SHOW_HELP, after_long_help = EXAMPLES_ISSUE_SHOW)]
    Show(IssueShowArgs),
    /// The triage queue: open issues in repos you can triage that wait
    /// on a member, each with the rule that holds and its facts.
    #[command(long_about = ISSUE_TRIAGE_HELP, after_long_help = EXAMPLES_ISSUE_TRIAGE)]
    Triage(IssueTriageArgs),
    /// Is it fixed, and where: the issue's state, how it closed, the PRs
    /// that fix it and whether the fix shipped.
    #[command(long_about = ISSUE_STATUS_HELP, after_long_help = EXAMPLES_ISSUE_STATUS)]
    Status(IssueArgs),
    /// Comment on the issue. A write.
    #[command(after_long_help = issue_write_help(EXAMPLES_ISSUE_COMMENT))]
    Comment(IssueTextWriteArgs),
    /// Add or remove labels. A write.
    #[command(after_long_help = issue_write_help(EXAMPLES_ISSUE_LABEL))]
    Label(IssueEditArgs),
    /// Assign or unassign people. A write.
    #[command(after_long_help = issue_write_help(EXAMPLES_ISSUE_ASSIGN))]
    Assign(IssueEditArgs),
    /// Close the issue with a reason. A write.
    #[command(after_long_help = issue_write_help(EXAMPLES_ISSUE_CLOSE))]
    Close(IssueCloseArgs),
    /// Reopen a closed issue. A write.
    #[command(after_long_help = issue_write_help(EXAMPLES_ISSUE_REOPEN))]
    Reopen(IssueWriteArgs),
    /// Move the issue to another repo of the same owner. A write.
    #[command(long_about = ISSUE_TRANSFER_HELP, after_long_help = issue_write_help(EXAMPLES_ISSUE_TRANSFER))]
    Transfer(IssueTransferArgs),
}

const EXAMPLES_ISSUE_LIST: &str = "Examples:
  # The first tab's issues, read from GitHub first
  gic issue list --sync

  # The issues I reported in one repo
  gic issue list --tab Reported --repo cli/cli";

const ISSUE_TRIAGE_HELP: &str = "The triage queue (the issues view's Triage tab), from the cache.

The repos are those of my world and `[issues.triage] repos`, less `skip`, where GitHub gives you triage permission or more and issues are on. An open issue waits on a member when no member spoke or acted since it opened, when the reporter answered a request for information, when someone who is not a member wrote after the last member (in the window, 30 days by default), when it has the repo's intake label, or when someone who is not a member reopened it. Each row names the rule that holds, who spoke last and when, and how long it waited. Facts that gic did not read are `unknown` with a reason, never a guess. Staged decisions and snoozes are the TUI's: rows with them say so. Nothing is sent: an agent proposes writes with the write plan, and a person sends them.";

const EXAMPLES_ISSUE_TRIAGE: &str = "Examples:
  # What waits on a member in the repos I triage, read from GitHub first
  gic issue triage --sync

  # One repo's queue
  gic issue triage --repo cli/cli";

const EXAMPLES_ISSUE_SHOW: &str = "Examples:
  # An issue's description and newest comments, read from GitHub first
  gic issue show cli/cli#14053 --sync

  # In a clone: issue 14053 of its repo
  gic issue show 14053";

const EXAMPLES_ISSUE_STATUS: &str = "Examples:
  # Is it fixed, and in which release; read from GitHub first
  gic issue status cli/cli#14053 --sync

  # In a clone: issue 14053 of its repo
  gic issue status 14053";

const EXAMPLES_ISSUE_COMMENT: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic issue comment cli/cli#14053 --body 'Fixed in v2.104.0.'

  # Send exactly that plan
  gic issue comment cli/cli#14053 --body 'Fixed in v2.104.0.' --confirm PLAN_ID";

const EXAMPLES_ISSUE_LABEL: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic issue label cli/cli#14053 --add bug --remove needs-triage

  # Send exactly that plan
  gic issue label cli/cli#14053 --add bug --remove needs-triage --confirm PLAN_ID";

const EXAMPLES_ISSUE_ASSIGN: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic issue assign cli/cli#14053 --add lena

  # Send exactly that plan
  gic issue assign cli/cli#14053 --add lena --confirm PLAN_ID";

const EXAMPLES_ISSUE_CLOSE: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic issue close cli/cli#14053 --reason not_planned

  # Send exactly that plan
  gic issue close cli/cli#14053 --reason not_planned --confirm PLAN_ID";

const EXAMPLES_ISSUE_REOPEN: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic issue reopen cli/cli#14053

  # Send exactly that plan
  gic issue reopen cli/cli#14053 --confirm PLAN_ID";

const EXAMPLES_ISSUE_TRANSFER: &str = "Examples:
  # See what it would send, and its plan_id (exit 6, nothing sent)
  gic issue transfer cli/cli#14053 cli/go-gh

  # Send exactly that plan
  gic issue transfer cli/cli#14053 cli/go-gh --confirm PLAN_ID";

/// An issue write's notes and its examples: the dry run, then the send
/// with the plan it printed.
fn issue_write_help(examples: &str) -> String {
    format!("{ISSUE_WRITE_HELP}\n\n{examples}")
}

const ISSUE_LIST_HELP: &str = "An issue tab's issues from the cache, each with its fix.

Reads the cache: the rows the last sync of the tab stored, newest update first. --tab names a tab by its title (the defaults: Assigned, Reported, Mentioned; or the config's [[issues.tabs]]); without one, the first tab. --repo keeps the issues of one repo. --sync reads the tab from GitHub first (1 point for each 25 issues). Each row has the issue's state and reason, its labels and assignees, its fix (the PR GitHub links as closing it, with that PR's own state) and whether the fix shipped, as the issues view shows them. A fix or a ship gic does not know is \"unknown\" with the reason. --limit N prints the first N rows.";

const ISSUE_SHOW_HELP: &str = "One issue: its description and conversation.

From the cache; --sync reads the issue from GitHub first (1 point, and 1 for each 100 older comments). Prints the issue (state and reason, author, labels, assignees, type, times), its description, and its newest comments, oldest first. Bodies are host text: cleaned, each cut at 4 KB (the description at 8 KB), and marked `hidden_markup` when they hold text a reader of the page does not see (HTML comments, <details>, `[//]: # (…)` comments). That hidden text is left out and counted (`hidden_left_out`); --include-hidden keeps it. --max-bytes (32 KB by default) is the budget for the text of the bodies: the description first, then the newest comments; the end record counts what was left out.";

const ISSUE_STATUS_HELP: &str = "Is it fixed, and where: the issue's state, how it closed, the PRs that fix it and whether the fix shipped.

From the cache; --sync reads the issue from GitHub first (1 point). One record: the state and GitHub's reason; how it closed (by a PR, by a commit, or with no visible closer, and who closed it); `fix`, the state of the PR the issues view shows as its fix (merged, failing, approved, open, draft or closed; `no_linked_pr` when GitHub links none); `ship`, whether that fix shipped, as the issues view says it: `released` with the release that holds the merge commit (of the PR's own repo), `unreleased`, `no_releases`, `reverted` (a later commit reverts the merge), `merged_open` (merged, and the issue is open), `not_claimed` (closed as not planned or as a duplicate: the PR that links it did not fix it), `not_merged`, or \"unknown\" with the reason; and each PR GitHub links as closing it, with its state, CI, review and merge commit. GitHub gives no closer both when a person closed the issue and when the token cannot see the PR or commit that did, so gic never says \"closed by hand\".";

const ISSUE_TRANSFER_HELP: &str = "Move the issue to another repo of the same owner.

The issue leaves its repo: it gets a new number in the other repo, and the old number redirects to it. Labels the other repo does not have (by name) are dropped. GitHub moves an issue only between repos of one owner, never from a private repo to a public one, and only with write access to the other repo: gic refuses these before it sends anything.";

const ISSUE_WRITE_HELP: &str = "Without --confirm nothing is sent: it reads the issue from GitHub, prints what it would send and a plan_id, and exits with status 6 (refused_write). With --confirm <plan_id> it reads the issue again and sends the write once, if it is still the one that plan named: the issue unchanged on GitHub since the dry run (no new comment, label, assignee or state), and the same write (else exit 11, plan_stale, and nothing is sent). A write of two steps (add and remove) sends one at a time; after a failed step the rest is not sent, and the output says which steps were sent.";

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct IssueListArgs {
    /// The issue tab with this title (case is ignored). Default: the
    /// first tab.
    #[arg(long, value_name = "TITLE")]
    pub tab: Option<String>,
    /// Only issues of this repo (owner/name).
    #[arg(long, value_name = "OWNER/NAME", value_parser = repo_name)]
    pub repo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct IssueTriageArgs {
    /// Only issues of this repo (owner/name).
    #[arg(long, value_name = "OWNER/NAME", value_parser = repo_name)]
    pub repo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct IssueArgs {
    /// An issue: `owner/repo#123`, an issue URL, a stable ID, or a
    /// number of the repo in GH_REPO or the current folder's git remote.
    pub issue: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct IssueShowArgs {
    /// An issue: `owner/repo#123`, an issue URL, a stable ID, or a
    /// number of the repo in GH_REPO or the current folder's git remote.
    pub issue: String,
    /// The budget for the text of the bodies, in bytes (at least 8192).
    #[arg(long, value_name = "BYTES", default_value_t = crate::threads::DEFAULT_MAX_BYTES)]
    pub max_bytes: usize,
    /// Keep hidden text in bodies (HTML comments, <details>, `[//]: #`
    /// comments).
    #[arg(long)]
    pub include_hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct IssueTextWriteArgs {
    /// An issue: `owner/repo#123`, an issue URL, a stable ID, or a
    /// number of the repo in GH_REPO or the current folder's git remote.
    pub issue: String,
    #[command(flatten)]
    pub text: BodyArgs,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct IssueEditArgs {
    /// An issue: `owner/repo#123`, an issue URL, a stable ID, or a
    /// number of the repo in GH_REPO or the current folder's git remote.
    pub issue: String,
    /// A label (`issue label`) or login (`issue assign`) to add; repeat
    /// for more.
    #[arg(long, value_name = "NAME")]
    pub add: Vec<String>,
    /// A label or login to remove; repeat for more.
    #[arg(long, value_name = "NAME")]
    pub remove: Vec<String>,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct IssueCloseArgs {
    /// An issue: `owner/repo#123`, an issue URL, a stable ID, or a
    /// number of the repo in GH_REPO or the current folder's git remote.
    pub issue: String,
    /// Why it closes. Default: completed, or duplicate with
    /// --duplicate-of.
    #[arg(long, value_enum)]
    pub reason: Option<crate::issue_writes::CloseReason>,
    /// The issue this one duplicates: owner/repo#123, #123 (the same
    /// repo) or an issue URL.
    #[arg(long, value_name = "ISSUE")]
    pub duplicate_of: Option<String>,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct IssueWriteArgs {
    /// An issue: `owner/repo#123`, an issue URL, a stable ID, or a
    /// number of the repo in GH_REPO or the current folder's git remote.
    pub issue: String,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct IssueTransferArgs {
    /// An issue: `owner/repo#123`, an issue URL, a stable ID, or a
    /// number of the repo in GH_REPO or the current folder's git remote.
    pub issue: String,
    /// The repo to move it to (owner/name), of the same owner.
    #[arg(value_name = "OWNER/NAME", value_parser = repo_name)]
    pub to: String,
    /// Send what the dry run showed: pass the `plan_id` it printed.
    #[arg(long, value_name = "PLAN_ID")]
    pub confirm: Option<String>,
}

/// An issue write the grammar names, whatever its command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueWriteCall {
    pub issue: String,
    pub request: crate::issue_writes::Request,
    pub text: BodyArgs,
    pub confirm: Option<String>,
}

impl IssueCommand {
    /// The write this command asks for; `None` for a read.
    pub fn write(&self) -> Option<IssueWriteCall> {
        use crate::issue_writes::{Kind, Request};
        let call = |issue: &String, kind, confirm: &Option<String>| IssueWriteCall {
            issue: issue.clone(),
            request: Request {
                kind: Some(kind),
                ..Request::default()
            },
            text: BodyArgs::default(),
            confirm: confirm.clone(),
        };
        let edit = |a: &IssueEditArgs, kind| {
            let mut c = call(&a.issue, kind, &a.confirm);
            c.request.add = a.add.clone();
            c.request.remove = a.remove.clone();
            c
        };
        Some(match self {
            Self::List(_) | Self::Show(_) | Self::Status(_) | Self::Triage(_) => return None,
            Self::Comment(a) => IssueWriteCall {
                text: a.text.clone(),
                ..call(&a.issue, Kind::Comment, &a.confirm)
            },
            Self::Label(a) => edit(a, Kind::Label),
            Self::Assign(a) => edit(a, Kind::Assign),
            Self::Close(a) => {
                let mut c = call(&a.issue, Kind::Close, &a.confirm);
                c.request.reason = a.reason;
                c.request.duplicate_of = a.duplicate_of.clone();
                c
            }
            Self::Reopen(a) => call(&a.issue, Kind::Reopen, &a.confirm),
            Self::Transfer(a) => {
                let mut c = call(&a.issue, Kind::Transfer, &a.confirm);
                c.request.to = Some(a.to.clone());
                c
            }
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
pub const SHELL_ONLY: &[&str] = &[
    "demo",
    "completions",
    "schema",
    "watch",
    "skill",
    "mcp",
    "agent-context",
    "config",
    "stats",
    "issue",
    // NEX-440: one line for a statusline; the views show their own counts.
    "status",
];

/// Commands that are views of the TUI only (NEX-422): the shell hides
/// them and says where they run; the bar offers them.
pub const TUI_ONLY: &[&str] = &["issues"];

/// The bar's one-line help where the shell's does not fit the TUI, and
/// whether the command writes (NEX-153): `(parent, name, help, write)`.
/// The popup shows a `write` tag, not the words "A write".
const BAR_ABOUT: &[(&str, &str, &str, bool)] = &[
    (
        "",
        "doctor",
        "Check the setup: config, token, gh and each cache",
        false,
    ),
    (
        "pr",
        "list",
        "Go to the list, a --section, or your PRs with --mine",
        false,
    ),
    ("pr", "show", "Open a pull request", false),
    (
        "pr",
        "status",
        "Open a pull request; its Merge line says why it waits",
        false,
    ),
    (
        "pr",
        "threads",
        "Open a pull request with its review threads",
        false,
    ),
    (
        "pr",
        "overlap",
        "Show the open PRs that change the same files",
        false,
    ),
    (
        "xray",
        "pr",
        "Show a pull request's x-ray: commits, files and threads",
        false,
    ),
    (
        "xray",
        "compare",
        "Compare two versions of a pull request: v2 v3, or two heads",
        false,
    ),
    (
        "pr",
        "approve",
        "Approve the pull request, for its head commit",
        true,
    ),
    (
        "pr",
        "request-changes",
        "Request changes, with a text",
        true,
    ),
    (
        "pr",
        "comment",
        "Comment on the pull request or on its diff",
        true,
    ),
    ("pr", "reply", "Reply to a review thread", true),
    ("pr", "resolve", "Resolve a review thread", true),
    ("pr", "unresolve", "Unresolve a review thread", true),
    ("pr", "ready", "Mark a draft ready for review", true),
    ("pr", "draft", "Convert the pull request to a draft", true),
    ("pr", "request-review", "Ask someone for a review", true),
    (
        "pr",
        "merge",
        "Merge the pull request the repo's way, when it is ready",
        true,
    ),
    ("pr", "close", "Close the pull request", true),
    ("pr", "reopen", "Reopen a closed pull request", true),
    (
        "ci",
        "rerun",
        "Open the checks; R re-runs the failed jobs, after asking",
        true,
    ),
    (
        "ci",
        "failures",
        "Open the checks; l opens a failed job's log",
        false,
    ),
];

/// The bar's help for a `<PR>` it can leave out (NEX-153).
const BAR_PR_HELP: &str = "A pull request: owner/repo#123, a number in the selected row's repo, a URL or a stable ID. Without one: the selected PR";

/// Whether the bar command `name` under `parent` (`""` at the root)
/// writes: the popup tags it (NEX-153).
pub fn bar_writes(parent: &str, name: &str) -> bool {
    BAR_ABOUT
        .iter()
        .any(|(p, n, _, write)| *p == parent && *n == name && *write)
}

/// Flags the bar refuses (NEX-45): a write there opens its dialog;
/// `pr list --head-prefix` filters only in a shell (NEX-236); `xray
/// compare --all` lists folded files only in a shell, the view unfolds
/// them (NEX-345); `ci --needs-look` cuts records only, the checks view
/// shows every check (NEX-404); `activity` and `landed --filter` is the
/// view's own `/` (NEX-414).
const SHELL_ONLY_FLAGS: &[&str] = &[
    "all",
    "confirm",
    "body_file",
    "head_prefix",
    "max_bytes",
    "include_hidden",
    "needs_look",
    "filter",
];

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
    /// The bar's help for `c` under `parent`, when it has its own.
    fn about(c: clap::Command, parent: &str) -> clap::Command {
        match BAR_ABOUT
            .iter()
            .find(|(p, n, ..)| *p == parent && *n == c.get_name())
        {
            Some((.., about, _)) => c.about(*about),
            None => c,
        }
    }
    // `mut_subcommands` and `mut_args` keep the order; `mut_subcommand`
    // and `mut_arg` move the changed item to the end.
    let mut cmd = hide_flags(Bar::command()).mut_subcommands(|c| {
        let hidden = SHELL_ONLY.contains(&c.get_name());
        let parent = c.get_name().to_owned();
        about(c.hide(hidden), "").mut_subcommands(move |s| {
            // The bar fills in a left-out <PR> with the selected one.
            about(s, &parent).mut_args(|a| {
                if a.get_id() == "pr" && a.is_required_set() {
                    a.help(BAR_PR_HELP)
                } else {
                    a
                }
            })
        })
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
    /// The line needs a subcommand (`pr`): put this text in the bar, so
    /// its popup lists the subcommands (NEX-153).
    Choose(String),
}

/// `line` with each `#` that starts a word kept as text. The shell reads
/// a comment there, and `:search #4772` lost its number.
fn numbers_are_words(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 1);
    let (mut quote, mut escaped, mut starts) = (None, false, true);
    for c in line.chars() {
        if c == '#' && starts {
            out.push('\\');
        }
        starts = quote.is_none() && !escaped && c.is_whitespace();
        match (quote, c) {
            _ if escaped => escaped = false,
            (None | Some('"'), '\\') => escaped = true,
            (Some(q), c) if c == q => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            _ => {}
        }
        out.push(c);
    }
    out
}

/// Parse one command-bar line. Errors are short, plain text for the status line.
pub fn parse_bar(line: &str) -> Result<BarOutcome> {
    parse_bar_in(line, None)
}

/// [`parse_bar`] with the PR the TUI has selected (NEX-153), as its
/// stable ID: a command that needs a `<PR>` and was given none takes it,
/// and `pr <PR>` is `pr show <PR>`.
pub fn parse_bar_in(line: &str, selected: Option<&str>) -> Result<BarOutcome> {
    let mut words = shlex::split(&numbers_are_words(line))
        .ok_or_else(|| Error::Usage("unbalanced quotes in command".into()))?;
    if words.is_empty() {
        return Err(Error::Usage("empty command".into()));
    }
    let root = Bar::command();
    // `pr <PR>` and `issue <issue>` (NEX-423) show it.
    if let [noun, target] = words.as_slice()
        && (noun == "pr" || noun == "issue")
        && root
            .find_subcommand(noun)
            .is_some_and(|p| p.find_subcommand(target).is_none())
        && looks_like_pr(target)
    {
        words.insert(1, "show".into());
    }
    match Bar::try_parse_from(&words) {
        Ok(bar) => Ok(BarOutcome::Run(bar.command)),
        Err(e) if e.kind() == clap::error::ErrorKind::DisplayHelp => {
            Ok(BarOutcome::Help(bar_help(&words)))
        }
        Err(e) if e.kind() == clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            Ok(BarOutcome::Choose(format!("{} ", words.join(" "))))
        }
        Err(e) if e.kind() == clap::error::ErrorKind::MissingRequiredArgument => {
            // The selected PR fills a left-out <PR>: it goes right after
            // the subcommand's name, before every other argument.
            let (at, takes_pr) = subcommand_end(&root, &words);
            match selected {
                Some(pr) if takes_pr => {
                    words.insert(at, pr.to_owned());
                    match Bar::try_parse_from(&words) {
                        Ok(bar) => Ok(BarOutcome::Run(bar.command)),
                        Err(again) => Err(Error::Usage(usage_error(&again))),
                    }
                }
                _ => Err(Error::Usage(usage_error(&e))),
            }
        }
        Err(e) => Err(Error::Usage(usage_error(&e))),
    }
}

/// A word that names a PR rather than a subcommand: `123`, `o/r#1`, a URL
/// or a stable ID.
fn looks_like_pr(word: &str) -> bool {
    (!word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()))
        || word.contains('#')
        || word.starts_with("https://")
        || word.starts_with("http://")
        || word.starts_with("pr:")
}

/// Where the subcommand names in `words` end, and whether that command
/// has a required `<PR>`.
fn subcommand_end(root: &clap::Command, words: &[String]) -> (usize, bool) {
    let mut cmd = root;
    let mut at = 0;
    for word in words {
        match cmd.find_subcommand(word) {
            Some(sub) => {
                cmd = sub;
                at += 1;
            }
            None => break,
        }
    }
    let takes_pr = cmd
        .get_arguments()
        .any(|a| a.get_id() == "pr" && a.is_positional() && a.is_required_set());
    (at, takes_pr)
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

/// The hint of a person's usage error (NEX-245): the `--help` of the
/// deepest command the words name (`gic pr approve --help`), as gh
/// names the subcommand's help; `gic --help` when they name none.
pub fn usage_hint<S: AsRef<std::ffi::OsStr>>(root: &clap::Command, words: &[S]) -> String {
    let mut cmd = root;
    let mut path = vec![root.get_bin_name().unwrap_or(root.get_name()).to_owned()];
    for word in words {
        let Some(word) = word.as_ref().to_str() else {
            break;
        };
        if let Some(sub) = cmd.find_subcommand(word) {
            path.push(sub.get_name().to_owned());
            cmd = sub;
        }
    }
    format!("Run `{} --help` for usage.", path.join(" "))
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
    // Building sets each subcommand's full name (`gic ci rerun`) for its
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
                mine: false,
                section: None,
                head_prefix: None
            })))
        );
        assert_eq!(
            parse_bar(r#"pr show "o/r#12""#).unwrap(),
            BarOutcome::Run(Command::Pr(PrCommand::Show(PrShowTextArgs {
                pr: "o/r#12".into(),
                max_bytes: crate::threads::DEFAULT_MAX_BYTES,
                include_hidden: false
            })))
        );
        // NEX-31: a `#` inside a word is not a comment.
        assert_eq!(
            parse_bar("ci o/r#12").unwrap(),
            BarOutcome::Run(Command::Ci(CiArgs {
                action: None,
                pr: Some("o/r#12".into()),
                needs_look: false
            }))
        );
        assert_eq!(
            parse_bar("ci rerun o/r#12 --confirm p1.abc.1234").unwrap(),
            BarOutcome::Run(Command::Ci(CiArgs {
                action: Some(CiAction::Rerun(CiRerunArgs {
                    pr: "o/r#12".into(),
                    confirm: Some("p1.abc.1234".into())
                })),
                pr: None,
                needs_look: false
            }))
        );
        assert_eq!(
            parse_bar("ci").unwrap(),
            BarOutcome::Run(Command::Ci(CiArgs {
                action: None,
                pr: None,
                needs_look: false
            })),
            "the board"
        );
    }

    /// NEX-345: `xray compare <PR> <A> <B>` is one grammar for the bar
    /// and the shell; in the bar a left-out PR is the selected one, and
    /// `--all` is for the shell (hidden there, but it parses).
    #[test]
    fn xray_compare_takes_a_pr_and_two_versions() {
        let compare = |pr: &str, all| {
            BarOutcome::Run(Command::Xray(XrayCommand::Compare(XrayCompareArgs {
                pr: pr.into(),
                a: "v2".into(),
                b: "v3".into(),
                all,
            })))
        };
        assert_eq!(
            parse_bar("xray compare o/r#1 v2 v3").unwrap(),
            compare("o/r#1", false)
        );
        assert_eq!(
            parse_bar_in("xray compare v2 v3", Some("pr:gh:1:7")).unwrap(),
            compare("pr:gh:1:7", false)
        );
        assert_eq!(
            parse_bar_in("xray compare v2 v3 --all", Some("pr:gh:1:7")).unwrap(),
            compare("pr:gh:1:7", true)
        );
        assert_eq!(
            parse_bar("xray compare o/r#1 v2").unwrap_err().to_string(),
            "missing argument: <B>; usage: xray compare <PR> <A> <B>"
        );
        let cli = Bar::try_parse_from(["xray", "compare", "o/r#1", "v2", "v3", "--all"]).unwrap();
        assert_eq!(BarOutcome::Run(cli.command), compare("o/r#1", true));
        let help = bar_help(&["xray".into(), "compare".into()]);
        assert!(!help.contains("--all"), "{help}");
    }

    /// A `#` starts no comment in the bar: `search #4772` lost its number
    /// and searched for nothing.
    #[test]
    fn a_number_sign_is_text_in_the_bar() {
        let words = |line: &str| shlex::split(&numbers_are_words(line)).unwrap();
        assert_eq!(words("search #4772"), ["search", "#4772"]);
        assert_eq!(words("#7 a#b  #8"), ["#7", "a#b", "#8"]);
        assert_eq!(words("x 'a #1' \"b #2\" #3"), ["x", "a #1", "b #2", "#3"]);
        assert_eq!(words(r"x \#1 a\ #2"), ["x", "#1", "a #2"]);
        let BarOutcome::Run(Command::Search(args)) = parse_bar("search #4772").unwrap() else {
            panic!("search runs");
        };
        assert_eq!(args.terms, ["#4772"]);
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
            other => panic!("{line}: no help: {other:?}"),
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
                .any(|l| l.starts_with("Local only:") && l.ends_with("`gic search -- --json`.")),
            "{search}"
        );
    }

    /// Whether `text` names an issue or an ADR (`NEX-92`, `ADR 0024`).
    fn names_internal_id(text: &str) -> bool {
        ["NEX-", "ADR "].into_iter().any(|tag| {
            text.match_indices(tag)
                .any(|(at, _)| text[at + tag.len()..].starts_with(|c: char| c.is_ascii_digit()))
        })
    }

    /// NEX-224: help text is for users. Issue and ADR numbers stay in
    /// code comments, never in the shell's or the bar's help.
    #[test]
    fn no_help_names_an_issue_or_an_adr() {
        fn walk(cmd: &mut clap::Command, path: &str, out: &mut Vec<(String, String)>) {
            out.push((path.to_owned(), cmd.render_long_help().to_string()));
            out.push((path.to_owned(), cmd.render_help().to_string()));
            for sub in cmd.get_subcommands_mut() {
                let name = format!("{path} {}", sub.get_name());
                walk(sub, &name, out);
            }
        }
        let mut texts = Vec::new();
        let mut shell = Bar::command();
        shell.build();
        walk(&mut shell, "shell:", &mut texts);
        walk(&mut bar_command(), "bar:", &mut texts);
        assert!(
            texts.len() > 40,
            "the walk found {} help texts",
            texts.len()
        );
        for (path, text) in &texts {
            assert!(!names_internal_id(text), "{path}:\n{text}");
        }
        assert!(names_internal_id("a (NEX-92) b") && names_internal_id("(a write, ADR 0024)"));
        assert!(!names_internal_id("NEX-x, ADR x"));
    }

    /// NEX-224: a `--repo` that is not `owner/name` is a usage error in
    /// the shell and the bar, before anything is read.
    #[test]
    fn a_repo_must_be_owner_slash_name() {
        for line in [
            "activity --repo cli",
            "landed --repo cli",
            "landed --repo cli/cli/x",
            "activity --repo /cli",
            "activity --repo ../x",
            "sync --full --repo cli",
        ] {
            let err = parse_bar(line).unwrap_err();
            assert_eq!(err.code(), crate::ErrorCode::Usage, "{line}");
            assert!(err.to_string().contains("owner/name"), "{line}: {err}");
        }
        assert!(matches!(
            parse_bar("landed --repo cli/cli").unwrap(),
            BarOutcome::Run(Command::Landed(LandedArgs { repo: Some(r), .. })) if r == "cli/cli"
        ));
        assert!(matches!(
            parse_bar("activity --repo my-org/my.repo_2").unwrap(),
            BarOutcome::Run(Command::Activity(_))
        ));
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

    /// The shell names the subcommands; the bar (NEX-153) keeps the line
    /// open, so its popup lists them with their help.
    #[test]
    fn missing_subcommand_names_the_choices() {
        assert_eq!(
            missing_subcommand(&Bar::command(), &["pr"]),
            "`pr` needs a subcommand: list, show, status, threads, overlap, approve, request-changes, comment, reply, resolve, unresolve, ready, draft, request-review, merge, close, reopen"
        );
        assert_eq!(parse_bar("pr").unwrap(), BarOutcome::Choose("pr ".into()));
        assert_eq!(parse_bar(" pr ").unwrap(), BarOutcome::Choose("pr ".into()));
    }

    /// NEX-153: in the bar, a left-out <PR> is the selected PR; it goes
    /// before the other arguments. `pr <PR>` shows the PR.
    #[test]
    fn a_left_out_pr_is_the_selected_one() {
        let sel = Some("pr:gh:1:7");
        let run = |line: &str, sel: Option<&str>| match parse_bar_in(line, sel) {
            Ok(BarOutcome::Run(Command::Pr(p))) => p,
            other => panic!("{line}: {other:?}"),
        };
        let write = |line: &str| run(line, sel).write().expect("a write");
        assert_eq!(write("pr approve").pr, "pr:gh:1:7");
        let reply = write("pr reply PRRT_x --body hi");
        assert_eq!(
            (
                reply.pr.as_str(),
                reply.thread.as_deref(),
                reply.text.body.as_deref()
            ),
            ("pr:gh:1:7", Some("PRRT_x"), Some("hi"))
        );
        assert_eq!(
            write("pr request-review alice").login.as_deref(),
            Some("alice")
        );
        assert_eq!(write("pr approve o/r#2").pr, "o/r#2", "a given PR wins");
        assert_eq!(
            run("pr show", sel),
            PrCommand::Show(PrShowTextArgs {
                pr: "pr:gh:1:7".into(),
                max_bytes: crate::threads::DEFAULT_MAX_BYTES,
                include_hidden: false
            })
        );
        assert_eq!(
            run("pr 123", None),
            PrCommand::Show(PrShowTextArgs {
                pr: "123".into(),
                max_bytes: crate::threads::DEFAULT_MAX_BYTES,
                include_hidden: false
            })
        );
        assert_eq!(
            run("pr o/r#5", None),
            PrCommand::Show(PrShowTextArgs {
                pr: "o/r#5".into(),
                max_bytes: crate::threads::DEFAULT_MAX_BYTES,
                include_hidden: false
            })
        );
        assert!(matches!(
            parse_bar_in("ci rerun", sel),
            Ok(BarOutcome::Run(Command::Ci(CiArgs {
                action: Some(CiAction::Rerun(CiRerunArgs { pr, .. })),
                ..
            }))) if pr == "pr:gh:1:7"
        ));
        // Nothing selected: the argument is missing, as before.
        assert_eq!(
            parse_bar_in("pr approve", None).unwrap_err().to_string(),
            "missing argument: <PR>; usage: pr approve <PR>"
        );
        // Still missing after the selected PR: say what is left.
        assert_eq!(
            parse_bar_in("pr reply", sel).unwrap_err().to_string(),
            "missing argument: <THREAD>; usage: pr reply <PR> <THREAD>"
        );
        // A word that is no PR stays a wrong subcommand.
        assert!(
            parse_bar_in("pr lst", sel)
                .unwrap_err()
                .to_string()
                .contains("similar subcommand exists: 'list'")
        );
        assert_eq!(
            run("pr list", sel),
            PrCommand::List(PrListArgs {
                needs_review: false,
                mine: false,
                section: None,
                head_prefix: None
            })
        );
        // The shell's grammar is unchanged.
        assert!(Bar::try_parse_from(["pr", "approve"]).is_err());
    }

    /// NEX-153: a bare number is a PR of the selected row's repo.
    #[test]
    fn a_bare_number_is_in_the_selected_repo() {
        assert_eq!(
            PrTarget::parse_in("123", Some("cli/cli")).unwrap(),
            PrTarget::Ref {
                host: None,
                full_name: "cli/cli".into(),
                number: 123
            }
        );
        assert_eq!(
            PrTarget::parse_in("o/r#2", Some("cli/cli")).unwrap(),
            PrTarget::parse("o/r#2").unwrap()
        );
        let err = PrTarget::parse_in("123", None).unwrap_err().to_string();
        assert!(err.contains("owner/repo#123"), "{err}");
        assert!(PrTarget::parse_in("0", Some("cli/cli")).is_err());
    }

    /// NEX-153: the popup's `write` tag says what the grammar says: a
    /// `pr` subcommand writes when it names a write. Each has bar help.
    #[test]
    fn the_bar_tags_exactly_the_writes() {
        let bar = bar_command();
        let pr = bar.find_subcommand("pr").unwrap();
        for sub in pr.get_subcommands() {
            let name = sub.get_name();
            assert!(
                BAR_ABOUT.iter().any(|(p, n, ..)| *p == "pr" && *n == name),
                "{name} has no bar help"
            );
            let mut line = vec!["pr".to_owned(), name.to_owned()];
            for a in sub.get_positionals() {
                line.push(if a.get_id() == "pr" { "o/r#1" } else { "x" }.to_owned());
            }
            let Ok(BarOutcome::Run(Command::Pr(p))) = parse_bar(&line.join(" ")) else {
                panic!("{line:?} does not parse");
            };
            assert_eq!(p.write().is_some(), bar_writes("pr", name), "{name}");
            let about = sub.get_about().unwrap().to_string();
            assert!(!about.contains("A write"), "{name}: {about}");
        }
        assert!(bar_writes("ci", "rerun"));
        assert!(!bar_writes("", "doctor"));
    }

    #[test]
    fn section_and_needs_review_do_not_mix() {
        assert_eq!(
            parse_bar("pr list --section 'My PRs'").unwrap(),
            BarOutcome::Run(Command::Pr(PrCommand::List(PrListArgs {
                needs_review: false,
                mine: false,
                section: Some("My PRs".into()),
                head_prefix: None
            })))
        );
        assert!(parse_bar("pr list --section x --needs-review").is_err());
        // NEX-236: --mine names one list, as the other two do.
        assert!(parse_bar("pr list --mine --needs-review").is_err());
        assert!(parse_bar("pr list --mine --section x").is_err());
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
            "issue:gh:1:2",
            "",
        ] {
            assert!(PrTarget::parse(bad).is_err(), "{bad}");
        }
    }

    /// NEX-425: each issue command that names one issue gives its
    /// argument for the repo of a bare number, as each PR command does;
    /// `issue list` gives none, and a PR command's is no issue's.
    #[test]
    fn issue_commands_give_their_issue_for_a_bare_number() {
        for line in [
            "issue show 12",
            "issue status 12",
            "issue comment 12 --body x",
            "issue label 12 --add a",
            "issue assign 12 --remove a",
            "issue close 12 --reason not_planned",
            "issue reopen 12",
            "issue transfer 12 o/r",
        ] {
            let words: Vec<&str> = line.split(' ').collect();
            let Command::Issue(mut issue) = Bar::try_parse_from(&words).unwrap().command else {
                panic!("{line}");
            };
            let arg = issue.issue_arg_mut().unwrap_or_else(|| panic!("{line}"));
            assert_eq!(arg, "12", "{line}");
            *arg = "o/r#12".into();
            assert_eq!(issue.issue_arg_mut().unwrap(), "o/r#12", "{line}");
        }
        let words = ["issue", "list", "--repo", "o/r"];
        let mut cmd = Bar::try_parse_from(words).unwrap().command;
        assert!(cmd.pr_arg_mut().is_none());
        let Command::Issue(mut list) = cmd else {
            panic!("not an issue command");
        };
        assert!(list.issue_arg_mut().is_none());
    }

    /// ADR 0034: one parser for issues too: `issue:` IDs, issue URLs and
    /// `owner/repo#n`. A PR's ID or URL is not an issue.
    #[test]
    fn issue_targets() {
        let r = |host: Option<&str>, name: &str, number| IssueTarget::Ref {
            host: host.map(|h| Host::parse(h).unwrap()),
            full_name: name.into(),
            number,
        };
        assert_eq!(
            IssueTarget::parse(" cli/cli#15063 ").unwrap(),
            r(None, "cli/cli", 15063)
        );
        assert_eq!(
            IssueTarget::parse("https://github.com/astral-sh/uv/issues/23202#issuecomment-1")
                .unwrap(),
            r(Some("github.com"), "astral-sh/uv", 23202)
        );
        assert_eq!(
            IssueTarget::parse("http://GHE.corp:8443/o/r/issues/3?q=1").unwrap(),
            r(Some("ghe.corp:8443"), "o/r", 3)
        );
        assert_eq!(
            IssueTarget::parse("issue:gh:212613049:15063").unwrap(),
            IssueTarget::Id("issue:gh:212613049:15063".parse().unwrap())
        );
        for bad in [
            "cli/cli",
            "cli/cli#0",
            "cli/cli#012",
            "cli#1",
            "https://github.com/o/r/pull/1",
            "https://github.com/o/r/issues/",
            "https://github.com/o/r/issues/x",
            "pr:gh:1:2",
            "issue:gh:1",
            "",
        ] {
            let err = IssueTarget::parse(bad).unwrap_err().to_string();
            assert!(!err.is_empty(), "{bad}");
        }
        let err = IssueTarget::parse("o/r").unwrap_err().to_string();
        assert!(err.contains("not an issue"), "{err}");
    }
}
