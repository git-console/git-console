//! Crash handling (ADR 0011).
//!
//! On a panic: restore the terminal first, so the user's shell works; log the
//! panic with a backtrace; flush the log; print one line that says where the
//! details are. The process then exits with Rust's panic status, 101.
//!
//! The log gets the panic's place and only a message the code wrote whole.
//! A formatted message can quote data: a string-slice panic quotes up to
//! 256 bytes of the string, which can be a private title (NEX-190).

use std::backtrace::Backtrace;
use std::io::Write;
use std::time::Duration;

/// Install before anything else can panic.
pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ngt_tui::terminal::restore_if_active();
        tracing::error!(target: "panic", "{}\n{}", describe(info), Backtrace::force_capture());
        // `eprintln!` panics when stderr is gone (a closed terminal): a
        // panic in the hook aborts before the log is written. Ignore it.
        let mut err = std::io::stderr();
        let _ = match crate::log::flush_global(Duration::from_millis(500)) {
            Some(dir) => writeln!(
                err,
                "ngt crashed. Details are in the log in {}",
                dir.display()
            ),
            None => writeln!(err, "ngt crashed: {}", describe(info)),
        };
        // Keep the standard message and backtrace in development builds.
        if cfg!(debug_assertions) {
            previous(info);
        }
    }));
}

/// The panic's place, and its message only when it is a literal in the
/// code (`panic!("…")`, `unwrap()` on `None`, an overflow). A formatted
/// message is left out: it can hold host text.
fn describe(info: &std::panic::PanicHookInfo) -> String {
    let at = info
        .location()
        .map_or_else(|| "an unknown place".to_owned(), ToString::to_string);
    match info.payload().downcast_ref::<&'static str>() {
        Some(message) => format!("panicked at {at}: {message}"),
        None => format!("panicked at {at}; its message is left out, as it can hold host text"),
    }
}
