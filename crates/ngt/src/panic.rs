//! Crash handling (ADR 0011).
//!
//! On a panic: restore the terminal first, so the user's shell works; log the
//! panic with a backtrace; flush the log; print one line that says where the
//! details are. The process then exits with Rust's panic status, 101.

use std::backtrace::Backtrace;
use std::time::Duration;

/// Install before anything else can panic.
pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ngt_tui::terminal::restore_if_active();
        tracing::error!(target: "panic", "{info}\n{}", Backtrace::force_capture());
        match crate::log::flush_global(Duration::from_millis(500)) {
            Some(dir) => eprintln!("ngt crashed. Details are in the log in {}", dir.display()),
            None => eprintln!("ngt crashed: {info}"),
        }
        // Keep the standard message and backtrace in development builds.
        if cfg!(debug_assertions) {
            previous(info);
        }
    }));
}
