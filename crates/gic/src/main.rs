//! `gic`: one binary for the TUI and the headless CLI (ADR 0011).

mod doctor;
mod log;
mod mode;
mod panic;
mod printer;
mod session;

use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::time::Duration;

use clap::error::ErrorKind;
use clap::{CommandFactory, FromArgMatches};
use gic_cli::Cli;
use gic_cli::output::{self, OutputMode};
use gic_core::account::Selector;
use gic_core::paths::{self, Dirs};
use gic_core::{Error, Result, config, grammar};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::log::LogHandle;
use crate::mode::{Mode, can_draw, launch_mode};

/// `--help` wraps here: clap's own width without `wrap_help`, so its
/// layout and ours agree.
const HELP_WIDTH: usize = 100;

/// `gic --version`: the first line stays `gic <version>` for scripts (`-V`
/// prints only it); the commit and the target come from the build
/// (`build.rs`), or say `unknown`.
const LONG_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "\ncommit: ",
    env!("GIC_BUILD_COMMIT"),
    "\ntarget: ",
    env!("GIC_BUILD_TARGET"),
);

fn main() -> ExitCode {
    gic_core::timing::start();
    panic::install();

    let args: Vec<OsString> = std::env::args_os().collect();
    let stdin_tty = std::io::stdin().is_terminal();
    let stdout_tty = std::io::stdout().is_terminal();
    let agent = output::agent(|k| std::env::var(k).ok(), stdin_tty && stdout_tty);
    let out = OutputMode::detect(&args, stdout_tty, agent);
    // An agent's usage error carries the full help (NEX-82); a person's
    // names the command's own `--help` (NEX-245).
    let fail = |err: &Error| {
        let help = (err.code() == gic_core::ErrorCode::Usage).then(|| {
            if agent {
                grammar::help_for(&Cli::command(), &args[1..])
            } else {
                grammar::usage_hint(&Cli::command(), &args[1..])
            }
        });
        fail(err, out, help.as_deref())
    };

    let parsed = Cli::command()
        .long_version(LONG_VERSION)
        .try_get_matches_from(&args)
        .and_then(|mut m| {
            Cli::from_arg_matches_mut(&mut m).map_err(|e| e.format(&mut Cli::command()))
        });
    let cli = match parsed {
        Ok(cli) => cli,
        Err(e) if e.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            // `gic pr`: clap's text starts with the help title, which is no
            // error message. Name the missing part instead.
            let err = Error::Usage(grammar::missing_subcommand(&Cli::command(), &args[1..]));
            return fail(&err);
        }
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            // clap wraps only with a feature that adds a dependency: wrap
            // here (NEX-153). A closed pipe (`gic --help | head -1`) is
            // not an error.
            let text = grammar::wrap_help(&e.render().to_string(), HELP_WIDTH);
            let _ = std::io::stdout().lock().write_all(text.as_bytes());
            return ExitCode::SUCCESS;
        }
        Err(e) => return fail(&Error::Usage(grammar::usage_error(&e))),
    };

    let mut cli = cli;
    match run(&mut cli, stdin_tty, stdout_tty, out, agent) {
        Ok(status) => {
            // The log writer is a thread: without a flush, the lines of
            // the last moments (the TUI's run times, NEX-93) can be lost.
            crate::log::flush_global(Duration::from_millis(500));
            ExitCode::from(status)
        }
        Err(err) => fail(&err),
    }
}

/// Returns the exit status on success: 0, or 128 + signal number when a
/// signal stopped the TUI.
fn run(
    cli: &mut Cli,
    stdin_tty: bool,
    stdout_tty: bool,
    out: OutputMode,
    agent: bool,
) -> Result<u8> {
    // `gic demo` (ADR 0038): before the account, the folders, the log,
    // the config and the cache. It reads and writes none of them.
    if let Some(grammar::Command::Demo) = &cli.command {
        return run_demo(cli, stdin_tty && stdout_tty, agent);
    }
    // `gic completions`: as the demo, it reads nothing of the user's.
    if let Some(grammar::Command::Completions(args)) = &cli.command {
        return print_completions(cli, args.shell);
    }
    let env_account = std::env::var("GIC_ACCOUNT").ok();
    let account = Selector::from_flag_or_env(cli.account.as_deref(), env_account.as_deref())?;
    // GH_HOST (NEX-245): the host when no account is named, as gh reads it.
    let gh_host = match &account {
        Some(_) => None,
        None => gic_core::account::gh_host(std::env::var("GH_HOST").ok().as_deref())?,
    };
    let dirs = Dirs::from_env()?;
    let logging = dirs.check_owner().and_then(|()| start_logging(&dirs));
    // Doctor runs without a log: its `folders` check says why (#1022).
    let doctor = matches!(cli.command, Some(grammar::Command::Doctor(_)));
    let logs = dirs.state.join("logs");
    let named = || {
        [&dirs.cache, &dirs.state, &logs]
            .iter()
            .any(|d| paths::folder_problem(d).is_some())
    };
    if !(doctor && logging.is_err() && named()) {
        logging?;
    }
    debug_panic_switch();
    debug_host_error()?;
    // After the log starts: it says where the repo came from.
    fill_repo(cli, || {
        account_host(account.as_ref(), gh_host.as_ref(), &dirs)
    })?;
    let cli: &Cli = cli;

    // The skill needs no account, cache or config (NEX-164, NEX-245).
    if let Some(grammar::Command::Skill(skill)) = &cli.command {
        let cwd = std::env::current_dir()
            .map_err(|e| Error::io("cannot read the current directory", e))?;
        let printed = match skill {
            grammar::SkillCommand::Install(args) => {
                gic_cli::skill::install(cli, args, out, home().as_deref(), &cwd)?
            }
            grammar::SkillCommand::Uninstall(args) => {
                gic_cli::skill::uninstall(cli, args, out, home().as_deref(), &cwd)?
            }
        };
        // A closed pipe is not an error.
        let _ = output::print(&printed.text, out);
        return Ok(printed.status);
    }
    // NEX-245: the example config needs no account, cache or config. It
    // prints TOML, also into a pipe or a file, never JSON.
    if let Some(grammar::Command::Config(grammar::ConfigCommand::Example)) = &cli.command {
        if cli.output_flags() {
            return Err(Error::Usage(
                "`config example` prints TOML: it takes no output flag; redirect it to a file"
                    .into(),
            ));
        }
        // A closed pipe is not an error.
        let _ = std::io::stdout()
            .lock()
            .write_all(config::EXAMPLE.as_bytes());
        return Ok(0);
    }
    // #673: the import reads and writes the config itself; it needs no
    // account, cache or network.
    if let Some(grammar::Command::Config(grammar::ConfigCommand::ImportGhDash(args))) = &cli.command
    {
        let printed = gic_cli::gh_dash::import(
            cli,
            args,
            out,
            &dirs.config_file(),
            |k| std::env::var(k).ok(),
            home().as_deref(),
        )?;
        // A closed pipe is not an error.
        let _ = output::print(&printed.text, out);
        return Ok(printed.status);
    }
    // ADR 0037: forget needs no token, cache, config or network. An
    // account it narrows to must be one a cache here names.
    if let Some(grammar::Command::Stats(grammar::StatsCommand::Forget(args))) = &cli.command {
        let only = account.as_ref().map(|s| account_of(&dirs, s)).transpose()?;
        let printed = gic_cli::stats::forget(cli, args, out, &dirs.state, only.as_ref())?;
        // A closed pipe is not an error.
        let _ = output::print(&printed.text, out);
        return Ok(printed.status);
    }
    let loaded = config::load(&dirs.config_file());
    // Doctor reports a broken config instead of stopping at it.
    if let Some(grammar::Command::Doctor(args)) = &cli.command {
        return run_doctor(
            &dirs,
            &loaded,
            account.as_ref(),
            gh_host.as_ref(),
            args,
            out,
        );
    }
    let loaded = loaded?;
    let read_only = config::read_only(loaded.config.safety.read_only, |k| std::env::var(k).ok())?;
    for key in &loaded.unknown_keys {
        tracing::warn!(
            "unknown config key `{key}` in {}",
            dirs.config_file().display()
        );
    }
    // NEX-245: a typo shows where a person looks: one line on a
    // terminal's stderr for a command (never for an agent, a pipe or
    // `gic mcp`, whose stderr is not for people), the header in the TUI.
    // Custom sections are told once that they replace the defaults.
    let person = !agent
        && !matches!(cli.command, Some(grammar::Command::Mcp(_)))
        && (cli.command.is_none() || std::io::stderr().is_terminal());
    let config_notice = match loaded.unknown_keys_warning() {
        Some(text) => Some((text, true)),
        None if person => sections_notice(&loaded, &dirs).map(|text| (text, false)),
        None => None,
    };
    if let Some((text, warning)) = &config_notice
        && cli.command.is_some()
        && person
    {
        let label = if *warning { "warning" } else { "note" };
        let line = format!("{label}: {text}");
        let _ = writeln!(
            std::io::stderr().lock(),
            "{}",
            output::walled(&line, OutputMode::Human)
        );
    }

    // `gic mcp` (NEX-174): stdout carries only MCP messages until the
    // client closes stdin. The account, read-only mode and
    // `--allow-writes` are fixed here for the whole process. Read-only
    // mode wins: `session::source` refuses a confirmed write before it
    // reads anything, and `Guarded` refuses it again.
    if let Some(grammar::Command::Mcp(mcp)) = &cli.command {
        if cli.output_flags() {
            return Err(Error::Usage(
                "`mcp` takes only --account: each tool returns JSON, and its arguments \
                 replace --sync, --after, --fields and --limit"
                    .into(),
            ));
        }
        let (repos, sections) = (loaded.config.changes.repos.clone(), loaded.sections.clone());
        let tabs = (
            loaded.issue_tabs.clone(),
            loaded.config.issues.triage.clone(),
        );
        let (allow_writes, trusted_only) = (mcp.allow_writes, mcp.trusted_only);
        tracing::info!(read_only, allow_writes, trusted_only, "MCP server started");
        if allow_writes && read_only {
            tracing::warn!("read-only mode: pr_write_send refuses every call");
        }
        let run = move |command: Cli| {
            let (dirs, account, gh_host) = (dirs.clone(), account.clone(), gh_host.clone());
            let (sections, repos, tabs) = (sections.clone(), repos.clone(), tabs.clone());
            async move {
                gic_cli::run(&command, OutputMode::Json, |fetch| {
                    // Keep the source future off the MCP call's stack. Each
                    // CLI branch holds one; Windows has a smaller main stack.
                    Box::pin(session::source(
                        dirs,
                        (account, gh_host),
                        sections,
                        repos,
                        tabs,
                        read_only,
                        fetch,
                        false,
                    ))
                })
                .await
            }
        };
        block_on(gic_mcp::serve(run, allow_writes, trusted_only))??;
        return Ok(0);
    }

    // The TUI is for a person; an agent would wait on it for ever.
    if cli.command.is_none() && agent {
        return Err(Error::Usage(
            "an agent runs gic with a command, not the TUI; start with `gic next --json`, \
             or see `gic --help`"
                .into(),
        ));
    }
    if cli.command.is_none() && cli.output_flags() {
        return Err(Error::Usage(
            "--json, --ndjson and the other output flags need a command; see `gic --help`".into(),
        ));
    }
    match (
        launch_mode(cli.command.is_some(), stdin_tty, stdout_tty),
        &cli.command,
    ) {
        // `watch` streams: each record is printed and flushed as it comes.
        (Mode::Cli, Some(grammar::Command::Watch(grammar::WatchCommand::Pr(args)))) => {
            gic_cli::watch_flags(cli)?;
            let plan = args.plan()?;
            let target = grammar::PrTarget::parse(&args.pr)?;
            let printer = printer::Printer::start(out)?;
            let emit = async |mut record: serde_json::Value| {
                if record["type"] == "meta" {
                    gic_cli::feeds::note_repo_from(&mut record, cli.repo_from.as_deref());
                }
                if let Some(line) = gic_cli::watch_line(&record, out) {
                    // A closed pipe is not an error; the watch goes on.
                    let _ = printer.print(line).await;
                }
            };
            let outcome = block_on(session::watch_pr(
                dirs.clone(),
                account.clone(),
                gh_host.clone(),
                read_only,
                target,
                plan,
                emit,
            ));
            printer.finish();
            Ok(outcome??.exit_status())
        }
        // `watch mine` streams too, for hours: it ends also when nobody
        // reads its output any more.
        (Mode::Cli, Some(grammar::Command::Watch(grammar::WatchCommand::Mine(args)))) => {
            gic_cli::watch_mine_flags(cli)?;
            let plan = args.plan(cli.feed.after.as_deref())?;
            let printer = printer::Printer::start(out)?;
            let emit = async |record: serde_json::Value| {
                let now = gic_core::time::now_ms();
                let Some(line) = gic_cli::watch_mine_line(&record, out, now) else {
                    return true;
                };
                printer.print(line).await
            };
            let setup = gic_core::session::mine::Setup {
                state_dir: dirs.state.clone(),
                sections: loaded.sections.iter().map(|s| s.key.clone()).collect(),
                repos: loaded.config.changes.repos.clone(),
            };
            let ended = block_on(session::watch_mine(
                dirs.clone(),
                (account.clone(), gh_host.clone()),
                read_only,
                gic_core::issues::Tab::kept(&loaded.issue_tabs),
                setup,
                plan,
                emit,
            ));
            printer.finish();
            Ok(ended??.exit_status())
        }
        (Mode::Cli, Some(_)) => {
            // NEX-230 (founder, 2026-10-24): in agent mode a confirmed
            // write needs a person's opt-in. Checked before anything is
            // read. Read-only mode answers first, in `session::source`.
            // `gic mcp` returned above: its writes need --allow-writes.
            if agent
                && !read_only
                && cli.confirms_write()
                && !config::agent_writes(loaded.config.safety.agent_writes, |k| {
                    std::env::var(k).ok()
                })?
            {
                return Err(Error::AgentWrites);
            }
            let repos = loaded.config.changes.repos.clone();
            let sections = loaded.sections.clone();
            let tabs = (
                loaded.issue_tabs.clone(),
                loaded.config.issues.triage.clone(),
            );
            let progress = output::sync_progress(out, std::io::stderr().is_terminal());
            let printed = block_on(gic_cli::run(cli, out, |fetch| {
                session::source(
                    dirs.clone(),
                    (account.clone(), gh_host.clone()),
                    sections,
                    repos,
                    tabs,
                    read_only,
                    fetch,
                    progress,
                )
            }))??;
            // A closed pipe (`gic landed --ndjson | head -1`) is not an error.
            let _ = output::print(&printed.text, out);
            Ok(printed.status)
        }
        (Mode::Tui, _) => {
            drawing_terminal()?;
            let kitty =
                config::kitty_keyboard(loaded.config.ui.kitty_keyboard, |k| std::env::var(k).ok())?;
            gic_core::timing::phase("config");
            let rt = runtime(true)?;
            // NEX-191: at most once a day; off with GIC_NO_UPDATE_NOTIFIER,
            // DO_NOT_TRACK or in CI. The TUI never runs in agent mode.
            let check = gic_core::update::enabled(|k| std::env::var(k).ok());
            let notice = std::sync::Arc::new(std::sync::OnceLock::new());
            let session = session::start(
                dirs.clone(),
                account.clone(),
                gh_host.clone(),
                &loaded,
                read_only,
                doctor_runner(dirs.clone(), account, gh_host),
            );
            let start = {
                let (state, notice) = (dirs.state.clone(), notice.clone());
                move |updates: tokio::sync::mpsc::Sender<_>, commands| {
                    if let Some((text, warning)) = config_notice {
                        let notice = gic_core::session::Update::ConfigNotice { text, warning };
                        let _ = updates.try_send(notice);
                    }
                    if check {
                        tokio::spawn(session::check_for_update(state, updates.clone(), notice));
                    }
                    session(updates, commands)
                }
            };
            let exit = rt.block_on(gic_tui::run(
                gic_tui::Options {
                    icons: loaded.config.ui.icons,
                    // https://no-color.org: set and not empty means no colour.
                    color: std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
                    palette: loaded.config.ui.palette,
                    cursor: loaded.config.ui.cursor,
                    kitty_keyboard: kitty,
                    mouse: loaded.config.ui.mouse.unwrap_or(true),
                    read_only,
                    demo: false,
                    background: loaded.config.ui.background,
                    motion: loaded.config.ui.motion,
                    theme: loaded.config.ui.theme,
                    transparent: loaded.config.ui.transparent,
                    start: loaded.config.ui.start,
                },
                loaded.sections.clone(),
                loaded.config.aliases.clone(),
                loaded.scopes.clone(),
                loaded.issue_tabs.clone(),
                start,
            ));
            // A dropped runtime waits for its blocking tasks. A hung `gh`
            // must not keep the process alive after the user quit, nor
            // run on after it (NEX-148).
            gic_core::child::stop_all(EXIT_WAIT);
            rt.shutdown_timeout(EXIT_WAIT);
            // The terminal is back: the run's times go to the log and to
            // `gic doctor` (NEX-93).
            let run = gic_core::timing::summary(gic_core::time::now_ms());
            log_run(&run);
            if let Err(e) = gic_core::timing::save(&dirs.state, &run) {
                tracing::warn!("cannot store the run's times: {}", e.log_text());
            }
            // The terminal is the shell's again: say it there, as gh does.
            // A closed stderr is not an error.
            // Only after a normal end: an error stays the last line.
            if let (Some(n), Ok(_)) = (notice.get(), &exit) {
                let _ = writeln!(std::io::stderr(), "{}", n.after_quit());
            }
            match exit? {
                gic_tui::Exit::Quit => Ok(0),
                gic_tui::Exit::Signal(status) => {
                    tracing::info!(status, "stopped by a signal");
                    Ok(status)
                }
            }
        }
        _ => Err(Error::Usage(
            "no command given and no terminal attached; the TUI needs a terminal".into(),
        )),
    }
}

/// The terminal can draw the TUI (`can_draw`), or a usage error that
/// names it.
fn drawing_terminal() -> Result<()> {
    let term = std::env::var("TERM").ok();
    if can_draw(term.as_deref()) {
        return Ok(());
    }
    let term = term.filter(|t| !t.trim().is_empty());
    Err(Error::Usage(format!(
        "this terminal ({}) cannot show the TUI; run a command instead, \
         for example `gic pr list`, or see `gic --help`",
        term.map_or("TERM is not set".into(), |t| format!("TERM={t}"))
    )))
}

/// `gic demo` (ADR 0038, #673): the TUI with the scripted session of
/// `gic_core::demo` in place of the real one. No token is looked up, no
/// client is built and no gh runs: this path holds no provider. No
/// `Dirs` are resolved, so no config, cache, state, history or log is
/// read or written, and the log is never started. The update check
/// never starts. Read-only mode is on, whatever the environment says.
/// Prints the completion script of the whole grammar to stdout, also
/// into a pipe or a file. A closed pipe is not an error.
fn print_completions(cli: &Cli, shell: grammar::CompletionShell) -> Result<u8> {
    use clap_complete::Shell;
    if cli.output_flags() || cli.account.is_some() {
        return Err(Error::Usage(
            "`completions` prints a shell script: it takes no flag; redirect it to a file".into(),
        ));
    }
    let shell = match shell {
        grammar::CompletionShell::Bash => Shell::Bash,
        grammar::CompletionShell::Zsh => Shell::Zsh,
        grammar::CompletionShell::Fish => Shell::Fish,
        grammar::CompletionShell::Powershell => Shell::PowerShell,
        grammar::CompletionShell::Elvish => Shell::Elvish,
    };
    let mut full = Cli::command();
    full.build();
    // clap takes names as `&'static str`; the process ends after this.
    let full: &'static clap::Command = Box::leak(Box::new(full));
    let mut command = visible(full);
    let name = command.get_name().to_owned();
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut command, name, &mut script);
    let _ = std::io::stdout().lock().write_all(&script);
    Ok(0)
}

/// A copy of a built command with only what its help shows: clap_complete
/// offers hidden flags and commands too, such as the feed flags a command
/// does not take and the TUI's `issues`.
fn visible(cmd: &'static clap::Command) -> clap::Command {
    let mut copy = clap::Command::new(cmd.get_name())
        .disable_help_flag(true)
        .disable_version_flag(true)
        .disable_help_subcommand(true)
        .args(
            cmd.get_arguments()
                .filter(|a| !a.is_hide_set())
                .map(|a| a.clone().global(false)),
        )
        .subcommands(
            cmd.get_subcommands()
                .filter(|s| !s.is_hide_set())
                .map(visible),
        );
    if let Some(about) = cmd.get_about() {
        copy = copy.about(about.clone());
    }
    // `--version` is copied as an argument: clap needs its text.
    if let Some(version) = cmd.get_version() {
        copy = copy.version(version);
    }
    copy.visible_aliases(cmd.get_visible_aliases())
}

fn run_demo(cli: &Cli, terminal: bool, agent: bool) -> Result<u8> {
    // As `gic` alone: the TUI is for a person on a terminal.
    if agent {
        return Err(Error::Usage(
            "an agent runs gic with a command, not the TUI: `gic demo` opens the TUI on demo \
             data and prints no records; see `gic --help`"
                .into(),
        ));
    }
    if cli.output_flags() || cli.account.is_some() {
        return Err(Error::Usage(
            "`demo` takes no flag: it opens the TUI on demo data, with no account and no output"
                .into(),
        ));
    }
    if !terminal {
        return Err(Error::Usage(
            "`gic demo` opens the TUI: it needs a terminal".into(),
        ));
    }
    drawing_terminal()?;
    let env = |k: &str| std::env::var(k).ok();
    // The defaults of a first run, not the user's config.
    let ui = config::UiConfig::default();
    let options = gic_tui::Options {
        icons: ui.icons,
        // https://no-color.org: set and not empty means no colour.
        color: std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
        palette: ui.palette,
        cursor: ui.cursor,
        kitty_keyboard: config::kitty_keyboard(None, env)?,
        mouse: true,
        read_only: true,
        demo: true,
        background: ui.background,
        motion: ui.motion,
        theme: ui.theme,
        transparent: ui.transparent,
        start: ui.start,
    };
    let rt = runtime(true)?;
    let start = |updates, commands| {
        tokio::spawn(gic_core::demo::run(
            commands,
            updates,
            gic_core::time::now_ms,
        ))
    };
    let exit = rt.block_on(gic_tui::run(
        options,
        gic_core::demo::sections(),
        Default::default(),
        Vec::new(),
        gic_core::issues::Tab::defaults(),
        start,
    ));
    rt.shutdown_timeout(EXIT_WAIT);
    match exit? {
        gic_tui::Exit::Quit => Ok(0),
        gic_tui::Exit::Signal(status) => Ok(status),
    }
}

/// Custom `[[sections]]` replace the defaults (NEX-245): say so at the
/// first load, then remember it in the state folder. A marker that
/// cannot be written only means it is said again.
fn sections_notice(loaded: &config::Loaded, dirs: &Dirs) -> Option<String> {
    let text = loaded.sections_notice()?;
    let marker = dirs.state.join("told-custom-sections");
    if marker.exists() {
        return None;
    }
    if let Err(e) = std::fs::write(&marker, b"") {
        tracing::warn!("cannot remember the sections notice: {e}");
    }
    Some(text)
}

/// The host the command's account is on, as `session::source` picks it:
/// `--account`'s, else `GH_HOST`, else the last session's, else
/// github.com.
fn account_host(
    account: Option<&Selector>,
    gh_host: Option<&gic_proto::Host>,
    dirs: &Dirs,
) -> gic_proto::Host {
    account
        .and_then(|s| gic_proto::Host::parse(&s.host).ok())
        .or_else(|| gh_host.cloned())
        .or_else(|| gic_core::accounts::last(&dirs.state).map(|o| o.account.host))
        .unwrap_or_else(gic_proto::Host::github_com)
}

/// A bare PR number (`gic pr show 123`) takes its repo from `GH_REPO`,
/// else from the git checkout of the current folder, as in gh (NEX-245);
/// so does a bare issue number (`gic issue status 12`, NEX-425).
/// Only a command that names a PR or an issue, and only a bare number:
/// any other argument is left as given. Reads files only. Of the
/// checkout's remotes, only those on the account's `host` count, as in
/// gh.
fn fill_repo(cli: &mut Cli, host: impl FnOnce() -> gic_proto::Host) -> Result<()> {
    use gic_core::local_repo;
    use local_repo::{Checkout, Found};
    let (arg, target): (_, fn(&Found, &str) -> String) = match cli.command.as_mut() {
        Some(grammar::Command::Issue(issue)) => match issue.issue_arg_mut() {
            Some(arg) => (arg, Found::issue),
            None => return Ok(()),
        },
        Some(command) => match command.pr_arg_mut() {
            Some(arg) => (arg, Found::pr),
            None => return Ok(()),
        },
        None => return Ok(()),
    };
    if !local_repo::is_bare_number(arg) {
        return Ok(());
    }
    let number = arg.trim().to_owned();
    let checkout = match local_repo::gh_repo(std::env::var("GH_REPO").ok().as_deref())? {
        Some(found) => Checkout::Found(found),
        None => match std::env::current_dir() {
            Ok(dir) => {
                let ceilings = local_repo::ceilings(std::env::var_os("GIT_CEILING_DIRECTORIES"));
                let host = host();
                match local_repo::from_checkout(&dir, &host, &ceilings) {
                    Checkout::OtherHosts(others) => {
                        let others: Vec<String> =
                            others.iter().take(3).map(ToString::to_string).collect();
                        // gh: "none of the git remotes configured for this
                        // repository point to a known GitHub host".
                        return Err(Error::Usage(format!(
                            "`{number}` needs a repo: no git remote of this checkout is on \
                             {host}, the account's host (they are on {}); use --account or \
                             GH_HOST for that host, set GH_REPO=OWNER/REPO, or use \
                             OWNER/REPO#{number}",
                            others.join(", ")
                        )));
                    }
                    other => other,
                }
            }
            Err(_) => Checkout::None,
        },
    };
    let found = match checkout {
        Checkout::Found(found) => found,
        Checkout::None | Checkout::OtherHosts(_) => {
            return Err(Error::Usage(format!(
                "`{number}` needs a repo: run it in a clone of the repo, set \
                 GH_REPO=OWNER/REPO, or use OWNER/REPO#{number}"
            )));
        }
    };
    tracing::info!(from = %found.from, "the repo of a bare PR or issue number");
    *arg = target(&found, &number);
    cli.repo_from = Some(found.from);
    Ok(())
}

fn run_doctor(
    dirs: &Dirs,
    loaded: &Result<config::Loaded>,
    account: Option<&Selector>,
    gh_host: Option<&gic_proto::Host>,
    args: &grammar::DoctorArgs,
    out: OutputMode,
) -> Result<u8> {
    let world = doctor::World {
        gh: gic_github::auth::run_gh,
        env: |k: &str| std::env::var(k).ok(),
    };
    let rt = runtime(false)?;
    let report = doctor::report(&world, dirs, loaded, (account, gh_host), args, &|step| {
        rt.block_on(step)
    });
    let text = gic_cli::doctor::render(&report, out, home().as_deref());
    // A closed pipe (`gic doctor | head -3`) is not an error.
    let _ = output::print(text.trim_end(), out);
    Ok(gic_core::doctor::exit_status(&report))
}

/// The home directory, shown as `~` in doctor's text. Windows sets
/// USERPROFILE, not HOME.
fn home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
}

/// `:doctor` in the TUI (NEX-153): the shell's doctor, run by the
/// session on the blocking pool. It reads the config again, as the shell
/// does, so it shows the file as it is now.
fn doctor_runner(
    dirs: Dirs,
    account: Option<Selector>,
    gh_host: Option<gic_proto::Host>,
) -> gic_core::doctor::Runner {
    gic_core::doctor::Runner::new(home(), move |args| {
        let world = doctor::World {
            gh: gic_github::auth::run_gh,
            env: |k: &str| std::env::var(k).ok(),
        };
        let loaded = config::load(&dirs.config_file());
        // On the blocking pool: the handle drives the network checks.
        let handle = tokio::runtime::Handle::current();
        let wanted = (account.as_ref(), gh_host.as_ref());
        doctor::report(&world, &dirs, &loaded, wanted, args, &|step| {
            handle.block_on(step)
        })
    })
}

/// How long gic waits, when it exits, for programs it stops and for its
/// blocking tasks.
const EXIT_WAIT: Duration = Duration::from_millis(500);

/// Run `work` on a one-shot runtime. Then stop what gic still waits for,
/// such as a gh on a locked keyring (NEX-148): a dropped runtime waits
/// for its blocking tasks, and they wait for those programs. Last, wait
/// for the history file's writes queued (ADR 0037): a command that synced
/// keeps what it read. Its cache handles dropped without waiting.
fn block_on<F: std::future::Future>(work: F) -> Result<F::Output> {
    let rt = runtime(false)?;
    let out = rt.block_on(work);
    gic_core::child::stop_all(EXIT_WAIT);
    rt.shutdown_timeout(EXIT_WAIT);
    gic_core::history_file::flush(gic_core::history_file::EXIT_WAIT);
    Ok(out)
}

/// The stack of each worker: the 8 MiB that the main thread has, where
/// the commands run the same reads. The first read of a repo needs more
/// than 2 MiB (a thread's default) in a debug build, under 0.4 MiB in a
/// release. It is address space: a thread takes only the pages it uses.
const WORKER_STACK: usize = 8 * 1024 * 1024;

/// Multi-thread for the TUI, so workers never share the render thread;
/// current-thread for one-shot commands, which start faster.
fn runtime(tui: bool) -> Result<tokio::runtime::Runtime> {
    let mut builder = if tui {
        let mut b = tokio::runtime::Builder::new_multi_thread();
        b.worker_threads(2).thread_stack_size(WORKER_STACK);
        b
    } else {
        tokio::runtime::Builder::new_current_thread()
    };
    builder
        .enable_all()
        .build()
        .map_err(|e| Error::io("cannot start the async runtime", e))
}

/// Logs go to a file in the state directory, never to the terminal.
/// `GIC_LOG` sets the level, for example `debug` or `gic_core=trace,info`.
fn start_logging(dirs: &Dirs) -> Result<()> {
    let log_dir = dirs.state.join("logs");
    paths::ensure_private_dir(&log_dir)?;
    let log = LogHandle::start(log_dir.clone())
        .map_err(|e| Error::io("cannot start the log writer", e))?;
    let filter: Targets = std::env::var("GIC_LOG")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| Targets::new().with_default(tracing::Level::INFO));
    let filter = rmcp_capped(filter);
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(log.clone()),
        )
        .with(filter)
        .init();
    crate::log::install_global(log, log_dir);
    Ok(())
}

/// rmcp logs request objects and notifications, which may include arbitrary
/// client or host text. Keep all SDK targets silent; gic emits safe lifecycle
/// events itself (ADR 0008, ADR 0028).
fn rmcp_capped(filter: Targets) -> Targets {
    let is_rmcp = |target: &str| target == "rmcp" || target.starts_with("rmcp:");
    let mut capped = match filter.default_level() {
        Some(level) => Targets::new().with_default(level),
        None => Targets::new(),
    };
    for (target, level) in filter.iter() {
        if !is_rmcp(target) {
            capped = capped.with_target(target.to_owned(), level);
        }
    }
    // Explicitly override every rmcp target, including future submodules.
    // The root target also handles SDK targets not present in this version.
    for (target, _) in filter.iter().filter(|(target, _)| is_rmcp(target)) {
        capped = capped.with_target(target.to_owned(), LevelFilter::OFF);
    }
    capped.with_target("rmcp", LevelFilter::OFF)
}

/// One line with the run's frame and key times, in milliseconds.
fn log_run(run: &gic_core::timing::LastRun) {
    let ms = |us: u64| us as f64 / 1000.0;
    for (what, t) in [("frames", &run.frames), ("keys to frame", &run.keys)] {
        if let Some(t) = t {
            tracing::info!(
                count = t.count,
                p50_ms = ms(t.p50_us),
                p95_ms = ms(t.p95_us),
                max_ms = ms(t.max_us),
                over_budget = t.over_budget,
                "{what} this run"
            );
        }
    }
}

/// Development-only way to test the crash path end to end. `1` panics
/// with a literal message; any other value panics with a message that
/// quotes it, as a string-slice panic quotes a title (NEX-190).
fn debug_panic_switch() {
    #[cfg(debug_assertions)]
    match std::env::var("GIC_DEBUG_PANIC").ok().as_deref() {
        None => {}
        Some("1") => panic!("GIC_DEBUG_PANIC is set"),
        Some(data) => panic!("GIC_DEBUG_PANIC quotes {data}"),
    }
}

/// Development-only way to fail a command with a host error, to test that
/// the host's text never reaches the log (NEX-110). The value is the
/// host's message, for example `HTTP 404: Not Found`.
fn debug_host_error() -> Result<()> {
    #[cfg(debug_assertions)]
    if let Ok(message) = std::env::var("GIC_DEBUG_HOST_ERROR") {
        return Err(Error::Host {
            host: "github.com".into(),
            message,
        });
    }
    Ok(())
}

/// Log the error, make sure it reaches the file, then report it. The log
/// gets `log_text`: the host's message stays out of it (ADR 0008).
fn fail(err: &Error, out: OutputMode, help: Option<&str>) -> ExitCode {
    tracing::error!(code = err.code().as_str(), "{}", err.log_text());
    crate::log::flush_global(Duration::from_millis(500));
    output::print_error(err, out, help);
    ExitCode::from(err.code().exit_status())
}

/// The account `login@host` names, by the stable ID a cache on this
/// machine or the last session stored for it (ADR 0037: the history file
/// holds no login). Offline: no token is read.
fn account_of(dirs: &Dirs, s: &Selector) -> Result<gic_proto::AccountId> {
    let named = |login: &str, host: &str| login.eq_ignore_ascii_case(&s.login) && host == s.host;
    if let Some(o) = gic_core::accounts::last(&dirs.state)
        && named(&o.login, o.account.host.domain())
    {
        return Ok(o.account);
    }
    let now = gic_core::time::now_ms();
    for path in gic_core::cache::inspect::find(&dirs.cache) {
        let Ok(info) = gic_core::cache::inspect::inspect(&path, false, now) else {
            continue;
        };
        if let (Some(login), Some(host), Some(id)) = (&info.login, &info.host, info.user_db_id)
            && named(login, host)
            && let Ok(host) = gic_proto::Host::parse(host)
        {
            return Ok(gic_proto::AccountId {
                host,
                user_db_id: id,
            });
        }
    }
    Err(Error::NotFound {
        what: format!(
            "an account ID for {}@{}: no cache on this machine names it; run without \
             --account to forget every account",
            s.login, s.host
        ),
    })
}
