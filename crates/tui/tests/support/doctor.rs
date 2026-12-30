//! A doctor report as `:doctor --online` gives it (NEX-153): the host
//! and `accounts` cached accounts, each with the default sections, some
//! synced, one failed. The first account uses the host's token.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gic_core::doctor::{
    Account, CacheState, ConfigState, ConfiguredSection, Gh, HostAuth, OnlineCheck, Paths, Report,
    Runner, SectionState, Shown,
};
use gic_core::grammar::DoctorArgs;
use gic_core::session::Section;

const MIN: i64 = 60_000;

pub fn online() -> DoctorArgs {
    DoctorArgs {
        online: true,
        full: false,
        verify: false,
    }
}

pub fn report(accounts: usize, now: i64) -> Report {
    let home = Path::new("/home/u");
    let sections: Vec<ConfiguredSection> = Section::defaults()
        .iter()
        .map(ConfiguredSection::from)
        .collect();
    let works = |login: &str| OnlineCheck {
        ok: true,
        login: Some(login.into()),
        scopes: Some("gist, read:org, repo".into()),
        error: None,
    };
    let account = |i: usize| {
        let login = if i == 0 {
            "torben".to_owned()
        } else {
            format!("user{i}")
        };
        let states = sections
            .iter()
            .enumerate()
            .filter(|(j, _)| *j < 3)
            .map(|(j, s)| SectionState {
                section: s.key.clone(),
                last_synced_at_ms: Some(now - (j as i64 + 1) * 7 * MIN),
                last_attempt_at_ms: Some(now - 3 * MIN),
                last_error_code: (i == 1 && j == 1).then(|| "network".to_owned()),
                hidden: None,
            })
            .collect();
        Account {
            account: format!("{login}@github.com"),
            cache: CacheState {
                path: format!("/home/u/.cache/gic/github.com/{i}/cache.db"),
                bytes: 2_400_000 + i as u64 * 4096,
                schema: Some("current"),
                sections: states,
                error: None,
                integrity: None,
            },
            token_source: Some("gh".into()),
            token_error: None,
            check: Some(works(&login)),
            verify: None,
            history: None,
        }
    };
    let mut report = Report {
        version: "0.1.0",
        os: "macos",
        arch: "aarch64",
        paths: Paths::new(
            &home.join(".config/gic/config.toml"),
            &home.join(".cache/gic"),
            &home.join(".local/state/gic"),
        ),
        config: ConfigState {
            exists: true,
            error: None,
            unknown_keys: Vec::new(),
            read_only: Some(true),
        },
        selected_account: None,
        gh_host: None,
        last_account: Some("torben@github.com".into()),
        gh: Gh {
            installed: true,
            version: Some("2.100.0".into()),
        },
        hosts: vec![HostAuth {
            host: "github.com".into(),
            token_source: Some("gh".into()),
            token_error: None,
            gh_active_login: Some("torben".into()),
            check: Some(works("torben")),
        }],
        accounts: (0..accounts).map(account).collect(),
        sections,
        last_run: None,
        online: true,
        checks: Vec::new(),
        ok: false,
        checked_at_ms: 0,
    };
    gic_core::doctor::evaluate(&mut report, now - 2 * MIN);
    report
}

/// What the session sends: the report through the same runner.
pub fn shown(report: Report) -> Arc<Shown> {
    let runner = Runner::new(Some(PathBuf::from("/home/u")), move |_| report.clone());
    Arc::new(runner.shown(&online()))
}
