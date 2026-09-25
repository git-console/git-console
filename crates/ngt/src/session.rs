//! Wiring the TUI's session: which account, which cache, which provider
//! (NEX-11, ADR 0010). Runs in workers, never on the render path.

use ngt_core::account::Selector;
use ngt_core::cache::{Cache, Owner};
use ngt_core::paths::Dirs;
use ngt_core::session::{self, Command, Connected, Section, Update};
use ngt_core::{Error, Result, accounts};
use ngt_github::{Client, GitHub, auth};
use ngt_proto::Host;
use tokio::sync::mpsc;

fn label(owner: &Owner) -> String {
    format!("{}@{}", owner.login, owner.account.host)
}

/// Start the session worker for the TUI.
pub fn start(
    dirs: Dirs,
    selector: Option<Selector>,
    sections: Vec<Section>,
    repos: Vec<String>,
) -> impl FnOnce(mpsc::Sender<Update>, mpsc::Receiver<Command>) {
    move |updates, commands| {
        tokio::spawn(async move {
            let (preload, last_host) = {
                let (dirs, selector) = (dirs.clone(), selector.clone());
                tokio::task::spawn_blocking(move || {
                    let last = accounts::last(&dirs.state);
                    let host = last.as_ref().map(|o| o.account.host.clone());
                    (
                        last.and_then(|o| preload(&dirs, &o, selector.as_ref())),
                        host,
                    )
                })
                .await
                .unwrap_or_default()
            };
            // Without --account, stay on the last session's host; gh's active
            // account there decides the login.
            let state_dir = dirs.state.clone();
            let connect = move || connect(dirs.clone(), selector.clone(), last_host.clone());
            let setup = session::Setup {
                sections,
                state_dir: Some(state_dir),
                repos,
            };
            session::run(
                preload,
                setup,
                connect,
                commands,
                updates,
                ngt_core::time::now_ms,
            )
            .await;
        });
    }
}

/// The last session's account and cache, so the first frame shows data
/// before any network call. Only if it matches `--account`, when given.
fn preload(dirs: &Dirs, last: &Owner, selector: Option<&Selector>) -> Option<(Cache, String)> {
    if let Some(s) = selector
        && (!s.login.eq_ignore_ascii_case(&last.login) || s.host != last.account.host.domain())
    {
        return None;
    }
    match Cache::open(&dirs.cache, last) {
        Ok(cache) => Some((cache, label(last))),
        Err(e) => {
            tracing::warn!("cannot open the last account's cache: {e}");
            None
        }
    }
}

/// Token, provider, account and cache. The account is the token's owner as
/// GitHub reports it, never a guess.
async fn connect(
    dirs: Dirs,
    selector: Option<Selector>,
    last_host: Option<Host>,
) -> Result<Connected<GitHub>> {
    let host = match &selector {
        Some(s) => Host::parse(&s.host).map_err(|e| Error::Usage(e.to_string()))?,
        None => last_host.unwrap_or_else(Host::github_com),
    };
    // Token lookup runs gh; building the HTTP client loads the system's TLS
    // settings. Both block, so they run on the blocking pool, never on an
    // async worker (a blocked worker also delays the UI's timers).
    let provider = {
        let host = host.clone();
        let login = selector.as_ref().map(|s| s.login.clone());
        tokio::task::spawn_blocking(move || -> Result<GitHub> {
            let token = auth::resolve(
                &host,
                login.as_deref(),
                |k| std::env::var(k).ok(),
                auth::run_gh,
            )?;
            tracing::info!(source = ?token.source, host = %host, "token found");
            Ok(GitHub::new(Client::new(host, token.secret)?))
        })
        .await
        .map_err(|e| Error::Internal(format!("client setup stopped: {e}")))??
    };
    let viewer = ngt_core::provider::Provider::viewer(&provider).await?;
    if let Some(s) = &selector
        && !s.login.eq_ignore_ascii_case(&viewer.login)
    {
        return Err(Error::Auth {
            message: format!("the token belongs to {}, not {}", viewer.login, s.login),
            remediation: format!("Run `gh auth login --hostname {host}` for {}.", s.login),
        });
    }
    let owner = Owner {
        account: viewer.account,
        login: viewer.login,
        scopes: viewer.scopes,
    };
    let cache = {
        let (root, owner) = (dirs.cache.clone(), owner.clone());
        tokio::task::spawn_blocking(move || Cache::open(&root, &owner))
            .await
            .map_err(|e| Error::Internal(format!("cache open stopped: {e}")))??
    };
    {
        let (state, owner) = (dirs.state.clone(), owner.clone());
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(e) = accounts::remember(&state, &owner) {
                tracing::warn!("cannot remember the account: {e}");
            }
        })
        .await;
    }
    Ok(Connected {
        provider,
        cache,
        label: label(&owner),
    })
}
