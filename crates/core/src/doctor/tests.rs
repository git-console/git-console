//! The doctor rules: one test per decision a person relies on.

use super::*;

const NOW: i64 = 1_790_244_672_000;
const MIN: i64 = 60_000;

fn host(name: &str, source: Option<&str>, error: Option<Problem>) -> HostAuth {
    HostAuth {
        host: name.into(),
        token_source: source.map(str::to_owned),
        token_error: error,
        gh_active_login: source.filter(|s| *s == "gh").map(|_| "me".into()),
        check: None,
    }
}

fn account(name: &str, synced_ago: Option<i64>, error: Option<&str>) -> Account {
    Account {
        account: name.into(),
        cache: CacheState {
            path: format!("/c/{name}/cache.db"),
            bytes: 4096,
            schema: Some("current"),
            sections: vec![SectionState {
                section: Section::review_queue().key,
                last_synced_at_ms: synced_ago.map(|a| NOW - a),
                last_attempt_at_ms: Some(NOW - MIN),
                last_error_code: error.map(str::to_owned),
                hidden: None,
            }],
            error: None,
            integrity: None,
        },
        token_source: Some("gh".into()),
        token_error: None,
        check: None,
        verify: None,
        history: None,
    }
}

fn problem(code: ErrorCode, message: &str) -> Problem {
    Problem {
        code,
        message: message.into(),
        remediation: Some("fix it".into()),
    }
}

/// A healthy setup: config absent, gh logged in, one synced account.
fn base() -> Report {
    Report {
        version: "0.0.0",
        os: "linux",
        arch: "x86_64",
        paths: Paths::new(
            Path::new("/cfg/config.toml"),
            Path::new("/cache"),
            Path::new("/state"),
        ),
        config: ConfigState::default(),
        selected_account: None,
        gh_host: None,
        last_account: Some("me@github.com".into()),
        gh: Gh {
            installed: true,
            version: Some("2.100.0".into()),
        },
        hosts: vec![host("github.com", Some("gh"), None)],
        accounts: vec![account("me@github.com", Some(2 * MIN), None)],
        sections: vec![(&Section::review_queue()).into()],
        last_run: None,
        online: false,
        checks: Vec::new(),
        ok: false,
        checked_at_ms: 0,
    }
}

fn run(mut r: Report) -> Report {
    evaluate(&mut r, NOW);
    r
}

fn check<'a>(r: &'a Report, id: &str) -> &'a Check {
    r.checks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no check {id}: {:#?}", r.checks))
}

#[test]
fn a_healthy_setup_passes_every_check() {
    let r = run(base());
    assert!(r.ok, "{:#?}", r.checks);
    assert_eq!(exit_status(&r), 0);
    assert!(
        r.checks.iter().all(|c| c.status == Status::Ok),
        "{:#?}",
        r.checks
    );
    assert_eq!(
        check(&r, "token:github.com").message,
        "token from gh, active account me"
    );
    assert_eq!(
        check(&r, "cache:me@github.com").message,
        "Needs my review data from 2m ago"
    );
    assert_eq!(r.checked_at_ms, NOW);
}

#[test]
fn a_broken_config_fails_first_and_sets_the_exit_status() {
    let mut r = base();
    r.config.exists = true;
    r.config.error = Some(problem(ErrorCode::Config, "invalid config file"));
    r.hosts = vec![host(
        "github.com",
        None,
        Some(problem(ErrorCode::Auth, "gh is not logged in")),
    )];
    let r = run(r);
    assert!(!r.ok);
    assert_eq!(r.checks[0].id, "config");
    assert_eq!(r.checks[0].code, Some(ErrorCode::Config));
    // The first failure decides: config (1), not auth (3).
    assert_eq!(exit_status(&r), 1);
}

#[test]
fn unknown_config_keys_warn_but_pass() {
    let mut r = base();
    r.config.exists = true;
    r.config.unknown_keys = vec!["ui.sparkle".into()];
    let r = run(r);
    assert!(r.ok);
    let c = check(&r, "config");
    assert_eq!(c.status, Status::Warn);
    assert!(c.message.contains("ui.sparkle"), "{}", c.message);
}

#[test]
fn no_token_fails_only_on_the_host_a_session_would_use() {
    let mut r = base();
    r.hosts.push(host(
        "ghe.example.com",
        None,
        Some(problem(
            ErrorCode::Auth,
            "gh is not logged in to ghe.example.com",
        )),
    ));
    let r = run(r);
    assert!(r.ok, "another host's missing token is a warning");
    assert_eq!(check(&r, "token:ghe.example.com").status, Status::Warn);

    // The last session used the enterprise host: now that host is required.
    let mut r = base();
    r.last_account = Some("me@ghe.example.com".into());
    r.hosts = vec![host(
        "ghe.example.com",
        None,
        Some(problem(
            ErrorCode::Auth,
            "gh is not logged in to ghe.example.com",
        )),
    )];
    let r = run(r);
    assert!(!r.ok);
    assert_eq!(check(&r, "token:ghe.example.com").status, Status::Fail);
    assert_eq!(exit_status(&r), 3);
}

#[test]
fn a_selected_account_decides_the_host() {
    assert_eq!(
        primary_host(Some("me@ghe.example.com"), None, Some("me@github.com")),
        "ghe.example.com"
    );
    assert_eq!(
        primary_host(None, None, Some("me@ghe.example.com")),
        "ghe.example.com"
    );
    assert_eq!(primary_host(None, None, None), "github.com");
    // GH_HOST (NEX-245): before the last account, after a selected one.
    assert_eq!(
        primary_host(None, Some("ghe.example.com"), Some("me@github.com")),
        "ghe.example.com"
    );
    assert_eq!(
        primary_host(Some("me@github.com"), Some("ghe.example.com"), None),
        "github.com"
    );
}

#[test]
fn an_env_token_says_it_overrides_gh() {
    let mut r = base();
    r.hosts = vec![host("github.com", Some("GH_TOKEN"), None)];
    let r = run(r);
    assert!(
        check(&r, "token:github.com").message.contains("GH_TOKEN"),
        "{:#?}",
        r.checks
    );
}

#[test]
fn missing_gh_warns() {
    let mut r = base();
    r.gh = Gh::default();
    let r = run(r);
    assert!(r.ok);
    assert_eq!(check(&r, "gh").status, Status::Warn);
}

#[test]
fn a_failed_last_sync_warns_with_the_data_age() {
    let mut r = base();
    r.accounts = vec![account(
        "me@github.com",
        Some(47 * MIN),
        Some("rate_limited"),
    )];
    let r = run(r);
    let c = check(&r, "cache:me@github.com");
    assert_eq!(c.status, Status::Warn);
    assert_eq!(
        c.message,
        "the last sync of Needs my review failed (rate_limited) 1m ago; data from 47m ago"
    );
}

/// NEX-153: every configured section counts, not only the review
/// queue: a failed sync of any of them warns, and the message gives the
/// oldest data and the sections never synced.
#[test]
fn each_configured_section_has_an_age() {
    let state = |key: &str, ago: Option<i64>, error: Option<&str>| SectionState {
        section: key.into(),
        last_synced_at_ms: ago.map(|a| NOW - a),
        last_attempt_at_ms: Some(NOW - MIN),
        last_error_code: error.map(str::to_owned),
        hidden: None,
    };
    let configured = |title: &str, key: &str| ConfiguredSection {
        title: title.into(),
        key: key.into(),
    };
    let mut r = base();
    r.sections = vec![
        configured("Mine", "a"),
        configured("Team", "b"),
        configured("Later", "c"),
    ];
    r.accounts[0].cache.sections = vec![
        state("a", Some(2 * MIN), None),
        state("b", Some(90 * MIN), None),
        // Not configured: `:next`'s built-in searches are not judged.
        state("is:pr x", Some(9 * 60 * MIN), Some("network")),
    ];
    let c = check(&run(r.clone()), "cache:me@github.com").clone();
    assert_eq!(c.status, Status::Ok);
    assert_eq!(
        c.message,
        "2 sections, the oldest data from 1h ago (Team); 1 section not synced yet"
    );
    r.accounts[0].cache.sections[1] = state("b", Some(90 * MIN), Some("network"));
    let c = check(&run(r.clone()), "cache:me@github.com").clone();
    assert_eq!(c.status, Status::Warn);
    assert_eq!(
        c.message,
        "the last sync of Team failed (network) 1m ago; data from 1h ago"
    );
    r.accounts[0].cache.sections = vec![];
    assert_eq!(
        check(&run(r), "cache:me@github.com").message,
        "no section synced yet"
    );
}

#[test]
fn an_unreadable_cache_fails() {
    let mut r = base();
    r.accounts[0].cache = CacheState::unreadable(
        Path::new("/c/x/cache.db"),
        &Error::Internal("file is not a database".into()),
    );
    let r = run(r);
    assert!(!r.ok);
    assert_eq!(check(&r, "cache:me@github.com").status, Status::Fail);
}

#[test]
fn no_accounts_yet_is_fine() {
    let mut r = base();
    r.accounts.clear();
    let r = run(r);
    assert!(r.ok);
    assert_eq!(check(&r, "cache").status, Status::Ok);
}

#[test]
fn online_checks_judge_the_token() {
    let online = |error: Option<Problem>, scopes: &str| OnlineCheck {
        ok: error.is_none(),
        login: error.is_none().then(|| "me".into()),
        scopes: error.is_none().then(|| scopes.into()),
        error,
    };
    let with = |c: OnlineCheck| {
        let mut r = base();
        r.online = true;
        r.hosts[0].check = Some(c);
        run(r)
    };

    let r = with(online(None, "gist, read:org, repo"));
    assert_eq!(check(&r, "online:github.com").status, Status::Ok);

    // A classic token without `repo` sees no private repositories.
    let r = with(online(None, "read:org"));
    let c = check(&r, "online:github.com");
    assert_eq!(c.status, Status::Warn);
    assert!(c.message.contains("no `repo` scope"), "{}", c.message);

    // Fine-grained tokens report no scopes; nothing to judge.
    let r = with(online(None, ""));
    assert_eq!(check(&r, "online:github.com").status, Status::Ok);

    // A rejected token on the host the session uses fails with auth.
    let r = with(online(
        Some(problem(ErrorCode::Auth, "bad credentials")),
        "",
    ));
    assert!(!r.ok);
    assert_eq!(exit_status(&r), 3);

    // Online results are not judged unless --online ran.
    let mut r = base();
    r.hosts[0].check = Some(online(Some(problem(ErrorCode::Auth, "bad")), ""));
    assert!(run(r).ok);
}

/// Security audit 2026-12-30: doctor names the config's unknown keys. A
/// terminal gets no escape sequence from them.
#[test]
fn doctor_for_a_person_holds_no_escape_sequence() {
    let mut r = base();
    r.config.unknown_keys = vec!["x\u{1b}]0;y\u{7}".into()];
    let text = human(&run(r), None, "gic doctor");
    assert!(text.contains("x ]0;y"), "{text}");
    assert!(
        !text.chars().any(|c| c.is_control() && c != '\n'),
        "{text:?}"
    );
}

/// NEX-165: paths show with the system's separator only. Windows
/// showed the log folder as `~/AppData\Local\gic\state\logs`.
#[test]
fn paths_use_one_separator() {
    let home = std::env::temp_dir().join("u");
    let state = home.join("local").join("gic");
    let mut r = base();
    r.paths = Paths::new(&home.join("config.toml"), &home, &state);
    let text = human(&r, Some(&home), "gic doctor");
    let sep = std::path::MAIN_SEPARATOR;
    let logs = format!("  logs   ~{sep}local{sep}gic{sep}logs\n");
    assert!(text.contains(&logs), "{text}");
    assert!(
        text.contains(&format!("  config ~{sep}config.toml")),
        "{text}"
    );
}

#[test]
fn the_json_uses_stable_names() {
    let r = run(base());
    let v = serde_json::to_value(&r).unwrap();
    assert_eq!(v["checks"][0]["status"], "ok");
    // The logs folder is inside the state folder, in the system's form.
    let logs = Path::new("/state").join("logs");
    assert_eq!(v["paths"]["log_dir"], logs.display().to_string());
    let mut r = base();
    r.config.error = Some(problem(ErrorCode::Config, "bad"));
    let v = serde_json::to_value(run(r)).unwrap();
    assert_eq!(v["checks"][0]["code"], "config");
    assert_eq!(v["config"]["error"]["code"], "config");
}

/// NEX-63: a review queue with PRs an organization keeps from the token
/// warns, names the cause and says what to do; the personal authorize
/// link stays out of doctor output, which goes into bug reports.
#[test]
fn hidden_prs_are_named_without_the_link() {
    let info = crate::cache::inspect::CacheInfo {
        path: "/c/me/cache.db".into(),
        bytes: 1,
        host: Some("github.com".into()),
        user_db_id: Some(1),
        login: Some("me".into()),
        scopes: None,
        schema: crate::cache::inspect::SchemaState::Current,
        sections: vec![crate::cache::inspect::SectionSync {
            section_key: Section::review_queue().key,
            last_synced_at_ms: Some(NOW - 2 * MIN),
            last_attempt_at_ms: Some(NOW - 2 * MIN),
            last_error_code: None,
            hidden: Some(crate::provider::Hidden {
                count: 3,
                why: "an organization on github.com requires SAML single sign-on for this token"
                    .into(),
                hint: "Authorize the token in the browser (the link works for 1 hour): https://github.com/orgs/acme/sso?authorization_request=A1".into(),
            }),
        }],
        integrity: Default::default(),
    };
    let mut r = base();
    r.accounts[0].cache = CacheState::from_info(&info);
    let r = run(r);
    let c = check(&r, "cache:me@github.com");
    assert_eq!(c.status, Status::Warn);
    assert_eq!(
        c.message,
        "Needs my review data from 2m ago; 3 PRs hidden: an organization on github.com requires SAML single sign-on for this token"
    );
    assert_eq!(
        c.remediation.as_deref(),
        Some(
            "Authorize the token in the browser (the link works for 1 hour): (the link is in the TUI status line)"
        )
    );
    assert!(r.ok, "a warning is not a failure");
}

fn integrity(problems: &[&str], broken: &[(&str, u64)], future: &[(&str, u64)]) -> IntegrityState {
    let map = |v: &[(&str, u64)]| v.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect();
    IntegrityState {
        check: "quick_check",
        problems: problems.iter().map(|p| (*p).to_owned()).collect(),
        broken_refs: map(broken),
        future_times: map(future),
    }
}

/// NEX-92: damage (SQLite's check, broken references) fails the cache
/// check and says to rebuild; a time in the future only warns, and never
/// hides another finding.
#[test]
fn a_damaged_cache_says_rebuild_and_a_future_time_warns() {
    let with = |i: IntegrityState, error: Option<&str>| {
        let mut r = base();
        r.accounts = vec![account("me@github.com", Some(2 * MIN), error)];
        r.accounts[0].cache.integrity = Some(i);
        run(r)
    };
    let id = "cache:me@github.com";

    let r = with(integrity(&["*** in database main ***"], &[], &[]), None);
    let c = check(&r, id);
    assert_eq!(c.status, Status::Fail);
    assert!(
        c.message.contains("damaged (quick_check found 1 problem)"),
        "{}",
        c.message
    );
    assert!(
        c.remediation
            .as_deref()
            .unwrap()
            .contains("delete the folder")
    );
    assert_eq!(c.code, Some(ErrorCode::Cache));
    assert!(!r.ok);

    let r = with(
        integrity(&[], &[("section_members", 2), ("pr_checks", 1)], &[]),
        None,
    );
    let c = check(&r, id);
    assert_eq!(c.status, Status::Fail);
    assert!(
        c.message
            .contains("3 references to rows that are gone (pr_checks, section_members)"),
        "{}",
        c.message
    );

    let r = with(
        integrity(&[], &[], &[("sync_state.last_attempt_at_ms", 1)]),
        None,
    );
    let c = check(&r, id);
    assert_eq!(c.status, Status::Warn);
    assert!(c.message.contains("1 stored time lie"), "{}", c.message);
    assert!(r.ok, "a warning keeps doctor's status");

    // A failed sync's warning stays the finding.
    let r = with(
        integrity(&[], &[], &[("world.last_in_world_ms", 3)]),
        Some("network"),
    );
    assert!(
        check(&r, id).message.contains("the last sync of"),
        "{:?}",
        check(&r, id)
    );
}

/// NEX-92: only damage says rebuild. A plain I/O or busy error does not:
/// a rebuild would throw good data away.
#[test]
fn only_damage_says_rebuild() {
    let err = |code: rusqlite::ffi::ErrorCode| {
        Error::cache(
            "open read-only",
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error {
                    code,
                    extended_code: std::num::NonZero::new(1).unwrap(),
                },
                None,
            ),
        )
    };
    let damaged = CacheState::unreadable(
        Path::new("/c"),
        &err(rusqlite::ffi::ErrorCode::DatabaseCorrupt),
    );
    assert!(
        damaged
            .error
            .unwrap()
            .remediation
            .unwrap()
            .contains("delete the folder")
    );
    for code in [
        rusqlite::ffi::ErrorCode::SystemIoFailure,
        rusqlite::ffi::ErrorCode::DatabaseBusy,
    ] {
        let other = CacheState::unreadable(Path::new("/c"), &err(code));
        let p = other.error.unwrap();
        assert!(
            p.remediation
                .as_deref()
                .is_none_or(|r| !r.contains("delete")),
            "{code:?}: {p:?}"
        );
    }
}

/// NEX-92: `--verify` drift warns and names the fields; no drift is ok;
/// no answer warns with the reason. The exit status stays.
#[test]
fn verify_warns_on_drift_and_names_the_fields() {
    let with = |v: VerifyState| {
        let mut r = base();
        r.accounts[0].verify = Some(v);
        run(r)
    };
    let id = "verify:me@github.com";
    let mut clean = crate::verify::Verify::default();
    clean.prs.checked = 20;
    clean.landed.checked = 5;
    let r = with(VerifyState {
        result: Some(clean.clone()),
        error: None,
    });
    assert_eq!(check(&r, id).status, Status::Ok);
    assert!(
        check(&r, id)
            .message
            .starts_with("matches the host: 20 PRs"),
        "{:?}",
        check(&r, id)
    );

    let mut drift = clean;
    drift.prs.drifted = 2;
    drift.prs.fields = [("labels".to_owned(), 1), ("title".to_owned(), 1)].into();
    drift.landed.drifted = 1;
    let r = with(VerifyState {
        result: Some(drift),
        error: None,
    });
    let c = check(&r, id);
    assert_eq!(c.status, Status::Warn);
    assert!(
        c.message
            .starts_with("differs from the host: 2 PRs (labels 1, title 1), 1 landed commits"),
        "{}",
        c.message
    );
    assert!(
        c.remediation
            .as_deref()
            .unwrap()
            .contains("gic sync --full")
    );
    assert!(r.ok);

    let r = with(VerifyState {
        result: None,
        error: Some(problem(ErrorCode::Auth, "no token")),
    });
    assert_eq!(check(&r, id).message, "cannot verify: no token");
}

/// NEX-224: `--verify` with no cache to compare says so, and why.
#[test]
fn nothing_verified_says_why() {
    let mut r = base();
    r.last_account = Some("other@github.com".into());
    let c = nothing_verified(&r);
    assert_eq!((c.id.as_str(), c.status), ("verify", Status::Warn));
    assert_eq!(
        c.message,
        "nothing verified: there is no cache of other@github.com yet"
    );
    r.last_account = None;
    assert_eq!(
        nothing_verified(&r).message,
        "nothing verified: no account selected and no earlier session"
    );
    r.accounts.clear();
    assert_eq!(
        nothing_verified(&r).message,
        "nothing verified: there is no cache yet"
    );
    assert_eq!(label("verify"), "cache against the host");
}

fn history(newer: bool, error: Option<&str>, landings: Option<u64>) -> crate::history_file::Info {
    crate::history_file::Info {
        path: "/state/stats/github.com-1/history.db".into(),
        exists: true,
        version: Some(1),
        newer,
        landings,
        repos: landings.map(|_| 2),
        oldest_ms: landings.map(|_| NOW - 33 * 24 * 60 * MIN),
        bytes: Some(98_304),
        error: error.map(str::to_owned),
    }
}

/// ADR 0037: the history file warns only when this gic cannot use it (a
/// newer gic's file, or one it cannot read), and never fails a check.
/// A file that does not exist yet, or a good one, adds no check.
#[test]
fn a_history_file_warns_only_when_gic_cannot_use_it() {
    let with = |h: Option<crate::history_file::Info>| {
        let mut r = base();
        r.accounts[0].history = h;
        run(r)
    };
    let absent = crate::history_file::Info {
        exists: false,
        version: None,
        landings: None,
        repos: None,
        oldest_ms: None,
        bytes: None,
        ..history(false, None, None)
    };
    for h in [None, Some(absent), Some(history(false, None, Some(12)))] {
        let r = with(h);
        assert!(r.checks.iter().all(|c| !c.id.starts_with("history:")));
        assert!(r.ok);
    }
    let r = with(Some(history(true, None, None)));
    let c = check(&r, "history:me@github.com");
    assert_eq!(c.status, Status::Warn);
    assert!(c.message.contains("newer gic"), "{}", c.message);
    assert!(r.ok);
    assert_eq!(exit_status(&r), 0);
    let r = with(Some(history(false, Some("file is not a database"), None)));
    let c = check(&r, "history:me@github.com");
    assert_eq!(c.status, Status::Warn);
    assert!(
        c.remediation
            .as_deref()
            .unwrap()
            .contains("gic stats forget --confirm")
    );
}

/// ADR 0037, founder 2026-12-05: under each account one line says where
/// the history file is and what it holds, in counts: never a repo name.
#[test]
fn the_history_line_says_counts_only() {
    let line = |h: Option<crate::history_file::Info>| {
        let mut r = base();
        r.accounts[0].history = h;
        let r = run(r);
        human(&r, Some(Path::new("/state")), "gic doctor")
            .lines()
            .find(|l| l.trim_start().starts_with("history "))
            .map(str::to_owned)
    };
    assert_eq!(line(None), None);
    assert_eq!(
        line(Some(history(false, None, Some(1_204)))).as_deref(),
        Some(&*format!(
            "    history  {}: 1204 landings of 2 repos, the oldest 4w ago (96 KB)",
            Path::new("~")
                .join("stats/github.com-1/history.db")
                .display()
        ))
    );
    let absent = crate::history_file::Info {
        exists: false,
        ..history(false, None, None)
    };
    assert_eq!(line(Some(absent)).as_deref(), Some("    history  none yet"));
    assert!(
        line(Some(history(true, None, None)))
            .unwrap()
            .ends_with("from a newer gic; not read or written")
    );
}
