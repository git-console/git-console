//! How `ngt doctor` prints its report (NEX-23).
//!
//! JSON is the report as is. Human text is for reading and for pasting into
//! a bug report: plain ASCII status words, the home directory as `~`.

use std::fmt::Write as _;
use std::path::Path;

use ngt_core::doctor::{Report, Status};

use crate::output::OutputMode;

pub fn render(report: &Report, mode: OutputMode, home: Option<&Path>) -> String {
    match mode {
        OutputMode::Json => serde_json::to_string_pretty(report).expect("the report is plain data"),
        OutputMode::Human => human(report, home),
    }
}

fn human(r: &Report, home: Option<&Path>) -> String {
    let tilde = |p: &str| -> String {
        match home.and_then(|h| Path::new(p).strip_prefix(h).ok()) {
            Some(rest) => format!("~/{}", rest.display()),
            None => p.to_owned(),
        }
    };
    let mut out = String::new();
    let _ = writeln!(out, "ngt {} ({} {})", r.version, r.os, r.arch);

    let _ = writeln!(out, "\nPaths");
    let config_note = if r.config.exists {
        ""
    } else {
        " (not present)"
    };
    for (name, path, note) in [
        ("config", &r.paths.config_file, config_note),
        ("cache", &r.paths.cache_dir, ""),
        ("state", &r.paths.state_dir, ""),
        ("logs", &r.paths.log_dir, ""),
    ] {
        let _ = writeln!(out, "  {name:<7}{}{note}", tilde(path));
    }

    let _ = writeln!(out, "\nAccounts");
    if r.accounts.is_empty() {
        let _ = writeln!(out, "  none cached yet");
    }
    for a in &r.accounts {
        let mut notes = Vec::new();
        if r.last_account.as_deref() == Some(a.account.as_str()) {
            notes.push("last used".to_owned());
        }
        if r.selected_account.as_deref() == Some(a.account.as_str()) {
            notes.push("selected".to_owned());
        }
        notes.push(format!("cache {}", size(a.cache.bytes)));
        let _ = writeln!(out, "  {}  {}", a.account, notes.join(", "));
    }

    let _ = writeln!(out, "\nChecks");
    let width = r.checks.iter().map(|c| c.id.len()).max().unwrap_or(0);
    for c in &r.checks {
        let word = match c.status {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "FAIL",
        };
        let _ = writeln!(out, "  {word:<5}{:<width$}  {}", c.id, c.message);
        if let Some(fix) = &c.remediation {
            let _ = writeln!(out, "  {:<5}{:<width$}  hint: {fix}", "", "");
        }
    }

    let failed = r.checks.iter().filter(|c| c.status == Status::Fail).count();
    let warned = r.checks.iter().filter(|c| c.status == Status::Warn).count();
    let _ = writeln!(
        out,
        "\n{}",
        match (failed, warned) {
            (0, 0) => "All checks passed.".to_owned(),
            (0, w) => format!("No check failed; {w} warning{}.", plural(w)),
            (f, _) => format!("{f} check{} failed.", plural(f)),
        }
    );
    if !r.online {
        let _ = writeln!(
            out,
            "Run `ngt doctor --online` to test each token with the host."
        );
    }
    let _ = writeln!(
        out,
        "This output holds your login and local paths, never a token. Read it before you share it."
    );
    out
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{} KB", b / 1024),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::size;

    #[test]
    fn sizes_read_plainly() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(4096), "4 KB");
        assert_eq!(size(1_572_864), "1.5 MB");
    }
}
