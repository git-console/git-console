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
        let log = crate::log::flush_global(Duration::from_millis(500));
        let text = said(log, &describe(info));
        let _ = writeln!(std::io::stderr(), "{text}");
        // Keep the standard message and backtrace in development builds.
        if cfg!(debug_assertions) {
            previous(info);
        }
    }));
}

/// What a crash says on stderr: where the details are, or, with no log
/// (it had not started), the panic's place; then where to report it.
fn said(log: Option<&std::path::Path>, what: &str) -> String {
    match log {
        Some(dir) => format!(
            "ngt crashed. Details are in the log in {}\n{REPORT}",
            dir.display()
        ),
        None => format!("ngt crashed: {what}\n{REPORT_NO_LOG}"),
    }
}

/// Where to report a crash (NEX-245): the bug form asks for `ngt
/// doctor`'s output. The repository comes from the build, so a rename
/// follows it.
const REPORT: &str = concat!(
    "Please report it at ",
    env!("CARGO_PKG_REPOSITORY"),
    "/issues/new?template=bug.yml with the output of `ngt doctor` and the log's last lines. \
     Read both first: they hold your login and paths."
);

/// The same, when no log holds the details (review of #605).
const REPORT_NO_LOG: &str = concat!(
    "Please report it at ",
    env!("CARGO_PKG_REPOSITORY"),
    "/issues/new?template=bug.yml with the line above and the output of `ngt doctor`. \
     Read it first: it holds your login and paths."
);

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

#[cfg(test)]
mod tests {
    use super::*;

    /// Review of #605: a crash before the log started also says where
    /// to report it.
    #[test]
    fn a_crash_says_where_to_report_it_with_or_without_a_log() {
        let report = |text: &str| text.contains("/issues/new?template=bug.yml");
        let with = said(
            Some(std::path::Path::new("/s/logs")),
            "panicked at a.rs:1:1",
        );
        assert!(with.starts_with("ngt crashed. Details are in the log in /s/logs\n"));
        assert!(
            report(&with) && with.contains("the log's last lines"),
            "{with}"
        );
        let without = said(None, "panicked at a.rs:1:1: boom");
        assert!(without.starts_with("ngt crashed: panicked at a.rs:1:1: boom\n"));
        assert!(
            report(&without) && !without.contains("the log"),
            "{without}"
        );
    }
}
