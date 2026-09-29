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
        // One record, on one line.
        OutputMode::Ndjson => serde_json::to_string(report).expect("the report is plain data"),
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

    if let Some(run) = &r.last_run {
        last_run(&mut out, run);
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

/// The last TUI run (NEX-93): startup phases in order, then frame and key
/// times.
fn last_run(out: &mut String, run: &ngt_core::timing::LastRun) {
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

fn size(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{} KB", b / 1024),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_core::ErrorCode;
    use ngt_core::doctor::{
        Account, CacheState, Check, ConfigState, Gh, HostAuth, Paths, SectionState,
    };

    /// A setup with one failure and one warning, under a home directory.
    fn report() -> Report {
        let home = Path::new("/home/u");
        Report {
            version: "0.1.0",
            os: "linux",
            arch: "x86_64",
            paths: Paths::new(
                &home.join(".config/ngt/config.toml"),
                &home.join(".cache/ngt"),
                &home.join(".local/state/ngt"),
            ),
            config: ConfigState::default(),
            selected_account: None,
            last_account: Some("me@github.com".into()),
            last_run: Some(ngt_core::timing::LastRun {
                at_ms: 1_790_000_000_000,
                phases: [
                    ("config".to_owned(), 4),
                    ("cache_open".to_owned(), 9),
                    ("first_rows".to_owned(), 31),
                    ("first_frame".to_owned(), 47),
                    ("first_fresh".to_owned(), 1_830),
                ]
                .into(),
                frames: Some(ngt_core::timing::TimeSummary {
                    count: 1_204,
                    p50_us: 400,
                    p95_us: 2_100,
                    max_us: 19_300,
                    over_budget: 1,
                }),
                keys: Some(ngt_core::timing::TimeSummary {
                    count: 88,
                    p50_us: 1_200,
                    p95_us: 3_000,
                    max_us: 4_800,
                    over_budget: 0,
                }),
            }),
            gh: Gh {
                installed: true,
                version: Some("2.100.0".into()),
            },
            hosts: vec![HostAuth {
                host: "github.com".into(),
                token_source: None,
                token_error: None,
                gh_active_login: None,
                check: None,
            }],
            accounts: vec![Account {
                account: "me@github.com".into(),
                cache: CacheState {
                    path: "/home/u/.cache/ngt/github.com/1/cache.db".into(),
                    bytes: 589_824,
                    schema: Some("current"),
                    sections: vec![SectionState {
                        section: "q".into(),
                        last_synced_at_ms: Some(0),
                        last_attempt_at_ms: Some(0),
                        last_error_code: None,
                        hidden: None,
                    }],
                    error: None,
                    integrity: None,
                },
                token_source: Some("gh".into()),
                token_error: None,
                check: None,
                verify: None,
            }],
            online: false,
            checks: vec![
                Check {
                    id: "token:github.com".into(),
                    status: Status::Fail,
                    message: "gh is not logged in to github.com".into(),
                    remediation: Some("Run `gh auth login`, or set GH_TOKEN.".into()),
                    code: Some(ErrorCode::Auth),
                },
                Check {
                    id: "gh".into(),
                    status: Status::Ok,
                    message: "gh 2.100.0".into(),
                    remediation: None,
                    code: None,
                },
                Check {
                    id: "cache:me@github.com".into(),
                    status: Status::Warn,
                    message: "the last sync failed (network) 2m ago; data from 1h ago".into(),
                    remediation: None,
                    code: None,
                },
            ],
            ok: false,
        }
    }

    /// NEX-35: the human text is what users paste into bug reports.
    #[test]
    fn human_text_for_a_bug_report() {
        let text = render(&report(), OutputMode::Human, Some(Path::new("/home/u")));
        assert!(text.contains("~/.config/ngt/config.toml"), "{text}");
        assert!(!text.contains("/home/u"), "home is shown as ~: {text}");
        assert!(text.contains("1 check failed."), "{text}");
        insta::assert_snapshot!(text);
    }

    /// Empty optional fields are left out of the JSON, as in errors.
    #[test]
    fn json_leaves_out_empty_fields() {
        let v: serde_json::Value =
            serde_json::from_str(&render(&report(), OutputMode::Json, None)).unwrap();
        assert_eq!(v["checks"][0]["code"], "auth");
        assert!(v["checks"][1].get("code").is_none(), "{}", v["checks"][1]);
        assert!(v["checks"][1].get("remediation").is_none());
    }

    #[test]
    fn sizes_read_plainly() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(4096), "4 KB");
        assert_eq!(size(1_572_864), "1.5 MB");
    }
}
