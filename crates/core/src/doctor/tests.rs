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
        },
        token_source: Some("gh".into()),
        token_error: None,
        check: None,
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
        last_account: Some("me@github.com".into()),
        gh: Gh {
            installed: true,
            version: Some("2.100.0".into()),
        },
        hosts: vec![host("github.com", Some("gh"), None)],
        accounts: vec![account("me@github.com", Some(2 * MIN), None)],
        last_run: None,
        online: false,
        checks: Vec::new(),
        ok: false,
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
        "review queue data from 2m ago"
    );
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
        primary_host(Some("me@ghe.example.com"), Some("me@github.com")),
        "ghe.example.com"
    );
    assert_eq!(
        primary_host(None, Some("me@ghe.example.com")),
        "ghe.example.com"
    );
    assert_eq!(primary_host(None, None), "github.com");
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
        "the last sync failed (rate_limited) 1m ago; data from 47m ago"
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

#[test]
fn the_json_uses_stable_names() {
    let r = run(base());
    let v = serde_json::to_value(&r).unwrap();
    assert_eq!(v["checks"][0]["status"], "ok");
    assert_eq!(v["paths"]["log_dir"], "/state/logs");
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
    };
    let mut r = base();
    r.accounts[0].cache = CacheState::from_info(&info);
    let r = run(r);
    let c = check(&r, "cache:me@github.com");
    assert_eq!(c.status, Status::Warn);
    assert_eq!(
        c.message,
        "review queue data from 2m ago; 3 PRs hidden: an organization on github.com requires SAML single sign-on for this token"
    );
    assert_eq!(
        c.remediation.as_deref(),
        Some(
            "Authorize the token in the browser (the link works for 1 hour): (the link is in the TUI status line)"
        )
    );
    assert!(r.ok, "a warning is not a failure");
}
