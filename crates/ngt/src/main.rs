//! `ngt`: one binary for the TUI and the headless CLI (ADR 0011).

mod log;
mod mode;
mod panic;
mod session;

use std::ffi::OsString;
use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser};
use ngt_cli::Cli;
use ngt_cli::output::{self, OutputMode};
use ngt_core::account::Selector;
use ngt_core::paths::{self, Dirs};
use ngt_core::{Error, Result, config, grammar};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::log::LogHandle;
use crate::mode::{Mode, launch_mode};

fn main() -> ExitCode {
    panic::install();

    let args: Vec<OsString> = std::env::args_os().collect();
    let stdin_tty = std::io::stdin().is_terminal();
    let stdout_tty = std::io::stdout().is_terminal();
    let out = OutputMode::detect(&args, stdout_tty);

    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(e) if e.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            // `ngt pr`: clap's text starts with the help title, which is no
            // error message. Name the missing part instead.
            let err = Error::Usage(grammar::missing_subcommand(&Cli::command(), &args[1..]));
            return fail(&err, out);
        }
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            // A closed pipe (`ngt --help | head -1`) is not an error.
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            let message = e.render().to_string();
            let first = message.lines().next().unwrap_or_default();
            let err = Error::Usage(first.strip_prefix("error: ").unwrap_or(first).to_owned());
            return fail(&err, out);
        }
    };

    match run(&cli, stdin_tty, stdout_tty) {
        Ok(status) => ExitCode::from(status),
        Err(err) => fail(&err, out),
    }
}

/// Returns the exit status on success: 0, or 128 + signal number when a
/// signal stopped the TUI.
fn run(cli: &Cli, stdin_tty: bool, stdout_tty: bool) -> Result<u8> {
    let env_account = std::env::var("NGT_ACCOUNT").ok();
    let account = Selector::from_flag_or_env(cli.account.as_deref(), env_account.as_deref())?;

    let dirs = Dirs::from_env()?;
    start_logging(&dirs)?;
    debug_panic_switch();

    let loaded = config::load(&dirs.config_file())?;
    for key in &loaded.unknown_keys {
        tracing::warn!(
            "unknown config key `{key}` in {}",
            dirs.config_file().display()
        );
    }

    match (
        launch_mode(cli.command.is_some(), stdin_tty, stdout_tty),
        &cli.command,
    ) {
        (Mode::Cli, Some(command)) => runtime(false)?.block_on(ngt_cli::run(command)).map(|()| 0),
        (Mode::Tui, _) => {
            let rt = runtime(true)?;
            let exit = rt.block_on(ngt_tui::run(
                loaded.config.ui.icons,
                // https://no-color.org: set and not empty means no colour.
                std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
                &ngt_core::session::Section::review_queue().title,
                session::start(dirs.clone(), account),
            ));
            // A dropped runtime waits for its blocking tasks. A hung `gh`
            // must not keep the process alive after the user quit.
            rt.shutdown_timeout(std::time::Duration::from_millis(500));
            match exit? {
                ngt_tui::Exit::Quit => Ok(0),
                ngt_tui::Exit::Signal(status) => {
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

/// Multi-thread for the TUI, so workers never share the render thread;
/// current-thread for one-shot commands, which start faster.
fn runtime(tui: bool) -> Result<tokio::runtime::Runtime> {
    let mut builder = if tui {
        let mut b = tokio::runtime::Builder::new_multi_thread();
        b.worker_threads(2);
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
/// `NGT_LOG` sets the level, for example `debug` or `ngt_core=trace,info`.
fn start_logging(dirs: &Dirs) -> Result<()> {
    let log_dir = dirs.state.join("logs");
    paths::ensure_private_dir(&log_dir)?;
    let log = LogHandle::start(log_dir.clone())
        .map_err(|e| Error::io("cannot start the log writer", e))?;
    let filter: Targets = std::env::var("NGT_LOG")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| Targets::new().with_default(tracing::Level::INFO));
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

/// Development-only way to test the crash path end to end.
fn debug_panic_switch() {
    if cfg!(debug_assertions) && std::env::var_os("NGT_DEBUG_PANIC").is_some() {
        panic!("NGT_DEBUG_PANIC is set");
    }
}

/// Log the error, make sure it reaches the file, then report it.
fn fail(err: &Error, out: OutputMode) -> ExitCode {
    tracing::error!(code = err.code().as_str(), "{err}");
    crate::log::flush_global(Duration::from_millis(500));
    output::print_error(err, out);
    ExitCode::from(err.code().exit_status())
}
