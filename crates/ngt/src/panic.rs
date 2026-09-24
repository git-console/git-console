//! Crash handling (ADR 0011).
//!
//! On a panic: restore the terminal first, so the user's shell works; log the
//! panic with a backtrace; flush the log; print one line that says where the
//! details are. The process then exits with Rust's panic status, 101.

use std::backtrace::Backtrace;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use crate::log::LogHandle;

static LOG: OnceLock<(LogHandle, PathBuf)> = OnceLock::new();

/// Install before anything else can panic.
pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ngt_tui::terminal::restore_if_active();
        tracing::error!(target: "panic", "{info}\n{}", Backtrace::force_capture());
        match LOG.get() {
            Some((log, dir)) => {
                log.flush(Duration::from_millis(500));
                eprintln!("ngt crashed. Details are in the log in {}", dir.display());
            }
            None => eprintln!("ngt crashed: {info}"),
        }
        // Keep the standard message and backtrace in development builds.
        if cfg!(debug_assertions) {
            previous(info);
        }
    }));
}

/// Let the hook flush the log and name its directory.
pub fn attach_log(log: LogHandle, dir: PathBuf) {
    let _ = LOG.set((log, dir));
}
