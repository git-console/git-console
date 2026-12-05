//! `ngt doctor` (NEX-23): gather the facts, then let core judge them.
//!
//! The GitHub parts live here because only the binary knows the provider.
//! Offline, the only processes are `gh --version`, `gh config get` (the
//! active login, no token) and `gh auth token`, whose output stays in a
//! `SecretString`. `--online` makes one small GraphQL call per token, the
//! same call the TUI makes at start; a token that two checks share is
//! asked once. The TUI's `:doctor` runs [`report`] on the blocking pool
//! (NEX-153).

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::process::Output;

use ngt_core::account::Selector;
use ngt_core::cache::inspect::CacheInfo;
use ngt_core::config::Loaded;
use ngt_core::doctor::{
    self, Account, CacheState, ConfigState, ConfiguredSection, Gh, HostAuth, OnlineCheck, Paths,
    Problem, Report,
};
use ngt_core::grammar::DoctorArgs;
use ngt_core::paths::Dirs;
use ngt_core::provider::Provider;
use ngt_core::{Result, accounts};
use ngt_github::auth::{self, Token, TokenSource};
use ngt_github::{Client, GitHub};
use ngt_proto::Host;

/// gh and the environment, passed in the way `auth::resolve` takes them.
pub struct World<G, E> {
    /// Runs gh with the given arguments.
    pub gh: G,
    /// Reads an environment variable.
    pub env: E,
}

/// A token found offline. It stays out of the report.
pub struct Found {
    target: Target,
    host: Host,
    token: Token,
}

enum Target {
    Host(usize),
    Account(usize),
}

/// Gather every offline fact. Blocks on gh: call it outside async code.
pub fn gather<G, E>(
    world: &World<G, E>,
    dirs: &Dirs,
    config: &Result<Loaded>,
    (selected, gh_host): (Option<&Selector>, Option<&Host>),
    full: bool,
) -> (Report, Vec<Found>)
where
    G: Fn(&[&str]) -> std::io::Result<Output>,
    E: Fn(&str) -> Option<String>,
{
    let config_file = dirs.config_file();
    let selected_account = selected.map(|s| format!("{}@{}", s.login, s.host));
    let gh_host = gh_host.map(|h| h.domain().to_owned());
    let last_account =
        accounts::last(&dirs.state).map(|o| format!("{}@{}", o.login, o.account.host));

    let gh = match (world.gh)(&["--version"]) {
        Ok(out) if out.status.success() => Gh {
            installed: true,
            version: gh_version(&String::from_utf8_lossy(&out.stdout)),
        },
        Ok(_) => Gh {
            installed: true,
            version: None,
        },
        Err(_) => Gh::default(),
    };

    let mut found = Vec::new();
    let mut accounts = Vec::new();
    for (path, info) in doctor::accounts_from_caches(&dirs.cache, full, ngt_core::time::now_ms()) {
        let account = match &info {
            Ok(i) => account_name(i).unwrap_or_else(|| path.display().to_string()),
            Err(_) => path.display().to_string(),
        };
        let cache = match &info {
            Ok(i) => CacheState::from_info(i),
            Err(e) => CacheState::unreadable(&path, e),
        };
        // Each account's own token comes from gh, by login.
        let lookup = info.as_ref().ok().and_then(|i| {
            let host = Host::parse(i.host.as_deref()?).ok()?;
            let login = i.login.clone()?;
            Some((host, login))
        });
        let (token_source, token_error) = match lookup {
            Some((host, login)) => {
                match auth::resolve(&host, Some(&login), &world.env, &world.gh) {
                    Ok(token) => {
                        found.push(Found {
                            target: Target::Account(accounts.len()),
                            host,
                            token,
                        });
                        (Some("gh".to_owned()), None)
                    }
                    Err(e) => (None, Some(Problem::from(&e))),
                }
            }
            None => (None, None),
        };
        // ADR 0037: read-only, and never created; `none yet` when absent.
        let history = info.as_ref().ok().and_then(|i| {
            let host = Host::parse(i.host.as_deref()?).ok()?;
            let id = ngt_proto::AccountId {
                host,
                user_db_id: i.user_db_id?,
            };
            Some(ngt_core::history_file::inspect(
                &ngt_core::history_file::path(&dirs.state, &id),
            ))
        });
        accounts.push(Account {
            account,
            cache,
            token_source,
            token_error,
            check: None,
            verify: None,
            history,
        });
    }

    // The hosts a session could use: the selected or last one, and every
    // host with a cached account.
    let primary = doctor::primary_host(
        selected_account.as_deref(),
        gh_host.as_deref(),
        last_account.as_deref(),
    );
    let mut names: BTreeSet<String> = accounts
        .iter()
        .filter_map(|a| a.account.rsplit_once('@').map(|(_, h)| h.to_owned()))
        .collect();
    names.insert(primary.clone());
    let mut hosts = Vec::new();
    for name in names {
        let mut entry = HostAuth {
            host: name.clone(),
            token_source: None,
            token_error: None,
            gh_active_login: None,
            check: None,
        };
        match Host::parse(&name) {
            Err(e) => {
                entry.token_error = Some(Problem::from(&ngt_core::Error::Usage(e.to_string())));
            }
            Ok(host) => {
                if gh.installed {
                    entry.gh_active_login = gh_active_login(&world.gh, &host);
                }
                // As a session resolves it: the selected login on its host,
                // else environment variables, else gh's active account.
                let login = selected
                    .filter(|s| s.host == host.domain())
                    .map(|s| s.login.as_str());
                match auth::resolve(&host, login, &world.env, &world.gh) {
                    Ok(token) => {
                        entry.token_source = Some(source_name(&token.source));
                        found.push(Found {
                            target: Target::Host(hosts.len()),
                            host,
                            token,
                        });
                    }
                    Err(e) => entry.token_error = Some(Problem::from(&e)),
                }
            }
        }
        hosts.push(entry);
    }

    let report = Report {
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        paths: Paths::new(&config_file, &dirs.cache, &dirs.state),
        config: match config {
            Ok(loaded) => {
                let read_only =
                    ngt_core::config::read_only(loaded.config.safety.read_only, &world.env);
                ConfigState {
                    exists: config_file.is_file(),
                    error: read_only.as_ref().err().map(Problem::from),
                    unknown_keys: loaded.unknown_keys.clone(),
                    read_only: read_only.ok(),
                }
            }
            Err(e) => ConfigState {
                exists: config_file.is_file(),
                error: Some(Problem::from(e)),
                unknown_keys: Vec::new(),
                read_only: None,
            },
        },
        selected_account,
        gh_host,
        last_account,
        gh,
        hosts,
        accounts,
        sections: match config {
            Ok(loaded) => loaded
                .sections
                .iter()
                .map(ConfiguredSection::from)
                .collect(),
            Err(_) => ngt_core::session::Section::defaults()
                .iter()
                .map(ConfiguredSection::from)
                .collect(),
        },
        last_run: ngt_core::timing::load(&dirs.state),
        online: false,
        checks: Vec::new(),
        ok: false,
        checked_at_ms: 0,
    };
    (report, found)
}

/// A future `report` waits for: the network checks.
pub type Step<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;

/// The whole of `ngt doctor`: gather, then `--verify` and `--online` when
/// asked, then judge. Blocks on gh and files; `block_on` drives the
/// network checks. Call it outside async code: the shell's main thread,
/// or the TUI's blocking pool.
pub fn report<G, E>(
    world: &World<G, E>,
    dirs: &Dirs,
    loaded: &Result<Loaded>,
    selected: (Option<&Selector>, Option<&Host>),
    args: &DoctorArgs,
    block_on: &dyn Fn(Step<'_>),
) -> Report
where
    G: Fn(&[&str]) -> std::io::Result<Output>,
    E: Fn(&str) -> Option<String>,
{
    let (mut report, found) = gather(world, dirs, loaded, selected, args.full);
    if args.verify {
        let section = loaded
            .as_ref()
            .ok()
            .and_then(|l| l.sections.first().cloned())
            .unwrap_or_else(ngt_core::session::Section::review_queue);
        block_on(Box::pin(verify(&mut report, &found, &section)));
    }
    if args.online {
        block_on(Box::pin(check_online(&mut report, found)));
    }
    ngt_core::doctor::evaluate(&mut report, ngt_core::time::now_ms());
    if args.verify && report.accounts.iter().all(|a| a.verify.is_none()) {
        let check = ngt_core::doctor::nothing_verified(&report);
        report.checks.push(check);
    }
    report
}

/// With `--verify`: compare a sample of the cache of the account a session
/// would use with the host (NEX-92). `section`: the first configured one.
pub async fn verify(report: &mut Report, found: &[Found], section: &ngt_core::session::Section) {
    let primary = report
        .selected_account
        .clone()
        .or_else(|| report.last_account.clone());
    let Some(i) = report
        .accounts
        .iter()
        .position(|a| Some(&a.account) == primary.as_ref())
    else {
        return;
    };
    let token = found
        .iter()
        .find(|f| matches!(f.target, Target::Account(j) if j == i));
    let result = match token {
        None => Err(ngt_core::Error::Usage(
            "no token for this account; run `gh auth login`".into(),
        )),
        Some(f) => match ngt_core::cache::inspect::sample(
            std::path::Path::new(&report.accounts[i].cache.path),
            &f.host,
            &section.key,
        ) {
            Err(e) => Err(e),
            Ok(sample) => match Client::new(f.host.clone(), f.token.secret.clone()) {
                Ok(client) => ngt_core::verify::check(&GitHub::new(client), &sample, section).await,
                Err(e) => Err(e),
            },
        },
    };
    report.accounts[i].verify = Some(match result {
        Ok(r) => ngt_core::doctor::VerifyState {
            result: Some(r),
            error: None,
        },
        Err(e) => {
            tracing::warn!(code = e.code().as_str(), "verify failed: {}", e.log_text());
            ngt_core::doctor::VerifyState {
                result: None,
                error: Some((&e).into()),
            }
        }
    });
}

/// With `--online`: ask the host whose each token is. One call per
/// token: a host and an account with the same token share the answer.
pub async fn check_online(report: &mut Report, found: Vec<Found>) {
    report.online = true;
    let mut asked: Vec<(Found, OnlineCheck)> = Vec::new();
    for f in found {
        let same = asked
            .iter()
            .find(|(a, _)| a.host == f.host && a.token.same_secret(&f.token));
        let check = match same {
            Some((_, check)) => check.clone(),
            None => match Client::new(f.host.clone(), f.token.secret.clone()) {
                Ok(client) => viewer_check(&GitHub::new(client)).await,
                Err(e) => failed(&e),
            },
        };
        match f.target {
            Target::Host(i) => report.hosts[i].check = Some(check.clone()),
            Target::Account(i) => report.accounts[i].check = Some(check.clone()),
        }
        asked.push((f, check));
    }
}

async fn viewer_check<P: Provider>(provider: &P) -> OnlineCheck {
    match provider.viewer().await {
        Ok(v) => OnlineCheck {
            ok: true,
            login: Some(v.login),
            scopes: Some(v.scopes),
            error: None,
        },
        Err(e) => failed(&e),
    }
}

fn failed(e: &ngt_core::Error) -> OnlineCheck {
    OnlineCheck {
        ok: false,
        login: None,
        scopes: None,
        error: Some(e.into()),
    }
}

fn account_name(info: &CacheInfo) -> Option<String> {
    Some(format!(
        "{}@{}",
        info.login.as_deref()?,
        info.host.as_deref()?
    ))
}

fn source_name(source: &TokenSource) -> String {
    match source {
        TokenSource::Env(var) => (*var).to_owned(),
        TokenSource::GhCli => "gh".to_owned(),
    }
}

/// `gh version 2.100.0 (2026-09-03)` → `2.100.0`.
fn gh_version(text: &str) -> Option<String> {
    let first = text.lines().next()?;
    let rest = first.strip_prefix("gh version ")?;
    rest.split_whitespace().next().map(str::to_owned)
}

/// The login gh uses for `host`. Offline; gh prints no token here.
fn gh_active_login<G>(gh: &G, host: &Host) -> Option<String>
where
    G: Fn(&[&str]) -> std::io::Result<Output>,
{
    let out = gh(&["config", "get", "--host", host.domain(), "user"]).ok()?;
    let login = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !login.is_empty()).then_some(login)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gh_version_reads_the_first_line() {
        assert_eq!(
            gh_version(
                "gh version 2.100.0 (2026-09-03)\nhttps://github.com/cli/cli/releases/tag/v2.100.0\n"
            ),
            Some("2.100.0".into())
        );
        assert_eq!(gh_version("something else"), None);
    }
}
