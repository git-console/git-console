//! The doctor report as text (NEX-23, NEX-153): what `gic doctor` prints
//! and what the TUI's doctor view shows and copies. It is for reading and
//! for pasting into a bug report: plain ASCII status words, plain labels
//! for the check IDs, the home directory as `~`. The JSON keeps the IDs.

use std::fmt::Write as _;
use std::path::Path;

use super::{Report, Status, section_data};
use crate::time::ago;

/// `command` is how the user runs doctor here: `gic doctor` in a shell,
/// `:doctor` in the TUI.
pub fn human(r: &Report, home: Option<&Path>, command: &str) -> String {
    // The rest keeps the system's separator: `~\AppData\Local\gic` on
    // Windows, never `~/AppData\Local\gic` (NEX-165).
    let tilde = |p: &str| -> String {
        match home.and_then(|h| Path::new(p).strip_prefix(h).ok()) {
            Some(rest) => Path::new("~").join(rest).display().to_string(),
            None => p.to_owned(),
        }
    };
    let mut out = String::new();
    let _ = writeln!(out, "gic {} ({} {})", r.version, r.os, r.arch);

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
    let title_w = r
        .sections
        .iter()
        .map(|s| s.title.chars().count())
        .max()
        .unwrap_or(0);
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
        if let Some(h) = &a.history {
            let _ = writeln!(out, "    history  {}", history(h, &tilde, r.checked_at_ms));
        }
        // The age of each configured section (NEX-153).
        if a.cache.error.is_some() {
            continue;
        }
        for s in &r.sections {
            let state = a.cache.sections.iter().find(|st| st.section == s.key);
            let mut text = match state {
                Some(st) if st.last_synced_at_ms.is_some() => section_data(st, r.checked_at_ms),
                _ => "not synced yet".to_owned(),
            };
            if let Some(st) = state {
                if let (Some(code), Some(at)) = (&st.last_error_code, st.last_attempt_at_ms) {
                    let _ = write!(
                        text,
                        "; the last sync failed ({code}) {}",
                        ago(r.checked_at_ms, at)
                    );
                }
                if let Some(h) = &st.hidden {
                    let _ = write!(text, "; {} PR{} hidden", h.count, plural(h.count as usize));
                }
            }
            let pad = title_w - s.title.chars().count();
            let _ = writeln!(out, "    {}{}  {text}", s.title, " ".repeat(pad));
        }
    }

    if let Some(run) = &r.last_run {
        last_run(&mut out, run);
    }

    let _ = writeln!(out, "\nChecks");
    // Online checks with the same result are one line: the host's and
    // the account's are usually the same token (NEX-153).
    let mut merged = vec![false; r.checks.len()];
    for (i, c) in r.checks.iter().enumerate() {
        if merged[i] {
            continue;
        }
        let label = match c.id.strip_prefix("online:") {
            Some(first) => {
                let mut targets = vec![first];
                for (j, d) in r.checks.iter().enumerate().skip(i + 1) {
                    if let Some(t) = d.id.strip_prefix("online:")
                        && !merged[j]
                        && (d.status, &d.message, &d.remediation)
                            == (c.status, &c.message, &c.remediation)
                    {
                        merged[j] = true;
                        targets.push(t);
                    }
                }
                format!("token test for {}", and_list(&targets))
            }
            None => label(&c.id),
        };
        let word = match c.status {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "FAIL",
        };
        let _ = writeln!(out, "  {word:<5} {label}: {}", c.message);
        if let Some(fix) = &c.remediation {
            let _ = writeln!(out, "        hint: {fix}");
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
            "Run `{command} --online` to test each token with the host: one GraphQL call per token."
        );
    }
    let _ = writeln!(
        out,
        "This output holds your login and local paths, never a token. Read it before you share it."
    );
    // The config and the environment give some of this text.
    crate::text::clean_lines(&out)
}

/// A check's ID in plain words: `token:github.com` is "token for
/// github.com". The JSON keeps the ID (a contract).
pub fn label(id: &str) -> String {
    match id.split_once(':') {
        Some(("token", host)) => format!("token for {host}"),
        Some(("cache", account)) => format!("cache of {account}"),
        Some(("history", account)) => format!("history file of {account}"),
        Some(("verify", account)) => format!("cache of {account} against the host"),
        Some(("online", target)) => format!("token test for {target}"),
        _ => match id {
            "config" => "config file".to_owned(),
            "gh" => "gh CLI".to_owned(),
            "cache" => "caches".to_owned(),
            "verify" => "cache against the host".to_owned(),
            other => other.to_owned(),
        },
    }
}

/// `a`, `a and b`, `a, b and c`.
fn and_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The last TUI run (NEX-93): startup phases in order, then frame and key
/// times.
fn last_run(out: &mut String, run: &crate::timing::LastRun) {
    const PHASES: [(&str, &str); 5] = [
        ("config", "config"),
        ("cache_open", "cache open"),
        ("first_rows", "cached rows"),
        ("first_frame", "first frame"),
        ("first_fresh", "fresh data"),
    ];
    let ms = |v: u64| match v {
        v if v < 1000 => format!("{v} ms"),
        v => format!("{:.1} s", v as f64 / 1000.0),
    };
    let us = |v: u64| format!("{:.1} ms", v as f64 / 1000.0);
    let _ = writeln!(out, "\nLast TUI run");
    let phases: Vec<String> = PHASES
        .iter()
        .filter_map(|(key, label)| run.phases.get(*key).map(|v| format!("{label} {}", ms(*v))))
        .collect();
    if !phases.is_empty() {
        let _ = writeln!(out, "  start   {}", phases.join(" · "));
    }
    for (label, times) in [("frames", &run.frames), ("keys", &run.keys)] {
        if let Some(t) = times {
            let _ = writeln!(
                out,
                "  {label:<7} {} · p50 {} · p95 {} · max {} · {} over 16 ms",
                t.count,
                us(t.p50_us),
                us(t.p95_us),
                us(t.max_us),
                t.over_budget
            );
        }
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// A file size for people: `512 B`, `4 KB`, `1.5 MB`.
/// The history file in one line (ADR 0037): where it is and what it
/// holds, as counts. Never a repo name.
fn history(h: &crate::history_file::Info, tilde: &dyn Fn(&str) -> String, now_ms: i64) -> String {
    if !h.exists {
        return "none yet".into();
    }
    let path = tilde(&h.path);
    if h.newer {
        return format!("{path}: from a newer gic; not read or written");
    }
    if h.error.is_some() {
        return format!("{path}: cannot be read");
    }
    let bytes = h
        .bytes
        .map(|b| format!(" ({})", size(b)))
        .unwrap_or_default();
    match (h.landings, h.repos, h.oldest_ms) {
        (Some(n), Some(repos), Some(oldest)) => format!(
            "{path}: {n} landing{} of {repos} repo{}, the oldest {}{bytes}",
            plural(usize::try_from(n).unwrap_or(usize::MAX)),
            plural(usize::try_from(repos).unwrap_or(usize::MAX)),
            ago(now_ms, oldest)
        ),
        _ => format!("{path}: no landings yet{bytes}"),
    }
}

pub(super) fn size(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{} KB", b / 1024),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_plainly() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(4096), "4 KB");
        assert_eq!(size(1_572_864), "1.5 MB");
    }

    /// NEX-153: the human text names checks in words; the JSON keeps IDs.
    #[test]
    fn check_ids_read_as_words() {
        assert_eq!(label("token:github.com"), "token for github.com");
        assert_eq!(label("cache:me@github.com"), "cache of me@github.com");
        assert_eq!(label("gh"), "gh CLI");
        assert_eq!(label("config"), "config file");
        assert_eq!(and_list(&["a", "b", "c"]), "a, b and c");
    }
}
