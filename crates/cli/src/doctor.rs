//! How `gic doctor` prints its report (NEX-23).
//!
//! JSON is the report as is. Human text is core's (`doctor::human`), the
//! same text the TUI's doctor view shows (NEX-153).

use std::path::Path;

use gic_core::doctor::Report;

use crate::output::OutputMode;

pub fn render(report: &Report, mode: OutputMode, home: Option<&Path>) -> String {
    match mode {
        OutputMode::Json => serde_json::to_string_pretty(report).expect("the report is plain data"),
        // One record, on one line.
        OutputMode::Ndjson => serde_json::to_string(report).expect("the report is plain data"),
        OutputMode::Human => gic_core::doctor::human(report, home, "gic doctor"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_core::ErrorCode;
    use gic_core::doctor::{
        Account, CacheState, Check, ConfigState, ConfiguredSection, Gh, HostAuth, OnlineCheck,
        Paths, SectionState, Status,
    };

    const NOW: i64 = 1_790_000_000_000;
    const MIN: i64 = 60_000;

    fn section(title: &str, key: &str) -> ConfiguredSection {
        ConfiguredSection {
            title: title.into(),
            key: key.into(),
        }
    }

    /// A setup with one failure and one warning, under a home directory.
    fn report() -> Report {
        let home = Path::new("/home/u");
        Report {
            version: "0.1.0",
            os: "linux",
            arch: "x86_64",
            paths: Paths::new(
                &home.join(".config/gic/config.toml"),
                &home.join(".cache/gic"),
                &home.join(".local/state/gic"),
            ),
            config: ConfigState::default(),
            selected_account: None,
            gh_host: None,
            last_account: Some("me@github.com".into()),
            last_run: Some(gic_core::timing::LastRun {
                at_ms: 1_790_000_000_000,
                phases: [
                    ("config".to_owned(), 4),
                    ("cache_open".to_owned(), 9),
                    ("first_rows".to_owned(), 31),
                    ("first_frame".to_owned(), 47),
                    ("first_fresh".to_owned(), 1_830),
                ]
                .into(),
                frames: Some(gic_core::timing::TimeSummary {
                    count: 1_204,
                    p50_us: 400,
                    p95_us: 2_100,
                    max_us: 19_300,
                    over_budget: 1,
                }),
                keys: Some(gic_core::timing::TimeSummary {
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
                    path: "/home/u/.cache/gic/github.com/1/cache.db".into(),
                    bytes: 589_824,
                    schema: Some("current"),
                    sections: vec![
                        SectionState {
                            section: "q".into(),
                            last_synced_at_ms: Some(NOW - 60 * MIN),
                            last_attempt_at_ms: Some(NOW - 2 * MIN),
                            last_error_code: Some("network".into()),
                            hidden: None,
                        },
                        SectionState {
                            section: "mine".into(),
                            last_synced_at_ms: Some(NOW - 5 * MIN),
                            last_attempt_at_ms: Some(NOW - 5 * MIN),
                            last_error_code: None,
                            hidden: None,
                        },
                    ],
                    error: None,
                    integrity: None,
                },
                token_source: Some("gh".into()),
                token_error: None,
                check: None,
                verify: None,
                history: None,
            }],
            sections: vec![
                section("Needs my review", "q"),
                section("My PRs", "mine"),
                section("Involved", "involved"),
            ],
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
                    message: "the last sync of Needs my review failed (network) 2m ago; \
                              data from 1h ago"
                        .into(),
                    remediation: None,
                    code: None,
                },
            ],
            ok: false,
            checked_at_ms: NOW,
        }
    }

    /// NEX-35: the human text is what users paste into bug reports.
    /// NEX-153: plain labels, and the age of each configured section.
    #[test]
    fn human_text_for_a_bug_report() {
        let text = render(&report(), OutputMode::Human, Some(Path::new("/home/u")));
        // One text on every system: Windows shows `~\.config\gic`. Core
        // tests the separators (`paths_use_one_separator`).
        let text = text.replace(std::path::MAIN_SEPARATOR, "/");
        assert!(text.contains("~/.config/gic/config.toml"), "{text}");
        assert!(!text.contains("/home/u"), "home is shown as ~: {text}");
        assert!(text.contains("1 check failed."), "{text}");
        assert!(!text.contains("token:github.com"), "plain labels: {text}");
        assert!(
            text.contains("    Involved         not synced yet"),
            "{text}"
        );
        insta::assert_snapshot!(text);
    }

    /// NEX-153: with `--online`, the host's and the account's token test
    /// say the same when they use one token: one line, not two.
    #[test]
    fn one_line_for_the_same_token_test() {
        let mut r = report();
        let works = OnlineCheck {
            ok: true,
            login: Some("me".into()),
            scopes: Some("repo".into()),
            error: None,
        };
        r.online = true;
        r.hosts[0].check = Some(works.clone());
        r.accounts[0].check = Some(works);
        let ok = |id: &str| Check {
            id: id.into(),
            status: Status::Ok,
            message: "the token works for me (scopes: repo)".into(),
            remediation: None,
            code: None,
        };
        r.checks = vec![ok("online:github.com"), ok("online:me@github.com")];
        let text = render(&r, OutputMode::Human, None);
        let lines: Vec<&str> = text.lines().filter(|l| l.contains("token test")).collect();
        assert_eq!(
            lines,
            [
                "  ok    token test for github.com and me@github.com: the token works for me (scopes: repo)"
            ],
            "{text}"
        );
        // The JSON keeps both checks, under their IDs.
        let v: serde_json::Value =
            serde_json::from_str(&render(&r, OutputMode::Json, None)).unwrap();
        assert_eq!(v["checks"][0]["id"], "online:github.com");
        assert_eq!(v["checks"][1]["id"], "online:me@github.com");
        // Different results stay apart.
        r.checks[1].message = "the token works for you".into();
        let text = render(&r, OutputMode::Human, None);
        assert_eq!(text.matches("token test for").count(), 2, "{text}");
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
}
