//! Wiring the TUI's session: which account, which cache, which provider
//! (NEX-11, ADR 0010). Runs in workers, never on the render path.

use ngt_core::account::Selector;
use ngt_core::cache::{Cache, Owner};
use ngt_core::paths::Dirs;
use ngt_core::provider::Guarded;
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
    read_only: bool,
) -> impl FnOnce(mpsc::Sender<Update>, mpsc::Receiver<Command>) -> tokio::task::JoinHandle<()> {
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
            let connect =
                move || connect(dirs.clone(), selector.clone(), last_host.clone(), read_only);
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
        })
    }
}

/// The account's cache for `ngt activity|landed|pr status` (NEX-62,
/// NEX-101). By default the last session's account, with no network call:
/// fast and inert, and the output says how old the data is. With a fetch:
/// the token's account, and a read of my world, or of one PR's detail,
/// first. A sync that stops (rate limit, refused token) is the command's
/// error; a repo that fails is counted in `meta`.
pub async fn source(
    dirs: Dirs,
    selector: Option<Selector>,
    sections: Vec<Section>,
    repos: Vec<String>,
    read_only: bool,
    fetch: ngt_cli::Fetch,
) -> Result<ngt_cli::feeds::Source> {
    let state_dir = dirs.state.clone();
    // A refused write reads nothing first; the provider refuses it too.
    let confirmed = match &fetch {
        ngt_cli::Fetch::Rerun { confirm, .. } => confirm.is_some(),
        ngt_cli::Fetch::Write { call, .. } => call.confirm.is_some(),
        _ => false,
    };
    if read_only && confirmed {
        return Err(Error::ReadOnly);
    }
    // The text first: a bad file needs no token and no read.
    let body = match &fetch {
        ngt_cli::Fetch::Write { call, .. } => {
            let text = call.text.clone();
            tokio::task::spawn_blocking(move || ngt_core::writes::read_body(&text))
                .await
                .map_err(|e| Error::Internal(format!("reading the text stopped: {e}")))??
        }
        _ => None,
    };
    let last = {
        let state = dirs.state.clone();
        tokio::task::spawn_blocking(move || accounts::last(&state))
            .await
            .map_err(|e| Error::Internal(format!("account lookup stopped: {e}")))?
    };
    let mut sync = None;
    let mut rerun = None;
    let mut write = None;
    let mut failures = None;
    let (cache, account) = if fetch != ngt_cli::Fetch::Nothing {
        let host = last.map(|o| o.account.host);
        let c = connect(dirs, selector, host, read_only).await?;
        match &fetch {
            ngt_cli::Fetch::All(args) => {
                sync = Some(sync_all(&c.provider, &c.cache, &sections, &repos, args).await);
            }
            ngt_cli::Fetch::Rerun { target, confirm } => {
                rerun = Some(rerun_pr(&c.provider, &c.cache, target, confirm.as_deref()).await?);
            }
            ngt_cli::Fetch::Write { target, call } => {
                let req = ngt_core::writes::Request {
                    kind: call.kind,
                    thread: call.thread.clone(),
                    login: call.login.clone(),
                    body,
                };
                write = Some(
                    ngt_core::writes::run(
                        &c.provider,
                        &c.cache,
                        target,
                        &req,
                        call.confirm.as_deref(),
                        ngt_core::time::now_ms,
                    )
                    .await?,
                );
            }
            ngt_cli::Fetch::Failures { target, max_bytes } => {
                failures = Some(
                    ngt_core::agent::read_failures(
                        &c.provider,
                        &c.cache,
                        target,
                        *max_bytes,
                        ngt_core::time::now_ms,
                    )
                    .await?,
                );
            }
            ngt_cli::Fetch::Next => {
                next_sync(&c.provider, &c.cache, &sections).await?;
            }
            ngt_cli::Fetch::Detail(target) => {
                let (name, number) = ngt_core::agent::name_and_number(&c.cache, target).await?;
                ngt_core::agent::read_pr(
                    &c.provider,
                    &c.cache,
                    &name,
                    number,
                    ngt_core::time::now_ms,
                )
                .await?;
                tracing::info!("PR detail read once for a command");
            }
            ngt_cli::Fetch::Pr(target) => {
                ngt_core::agent::fetch_pr(&c.provider, &c.cache, target, ngt_core::time::now_ms)
                    .await?;
                tracing::info!("PR detail read for a command");
            }
            _ => {
                let w = ngt_core::events::sync_world(
                    &c.provider,
                    &c.cache,
                    &repos,
                    ngt_core::time::now_ms,
                )
                .await?;
                tracing::info!(
                    repos = w.repos,
                    new = w.new_events,
                    landed = w.landed,
                    failed = w.failed.len(),
                    "events synced for a command"
                );
            }
        }
        (c.cache, c.label)
    } else {
        let Some(owner) = last.filter(|o| {
            selector.as_ref().is_none_or(|s| {
                s.login.eq_ignore_ascii_case(&o.login) && s.host == o.account.host.domain()
            })
        }) else {
            return Err(Error::NotFound {
                what: "a local cache for this account; run the command with --sync once, \
                       or open the TUI"
                    .into(),
            });
        };
        let label = label(&owner);
        let root = dirs.cache.clone();
        // Inert: never create or rebuild a cache it cannot fill (NEX-108).
        let cache = tokio::task::spawn_blocking(move || Cache::open_existing(&root, &owner))
            .await
            .map_err(|e| Error::Internal(format!("cache open stopped: {e}")))??;
        (cache, label)
    };
    let now = ngt_core::time::now_ms();
    let stay = i64::try_from(ngt_core::events::STAY.as_millis()).unwrap_or(i64::MAX);
    let world = cache.world_repos(now - stay).await?;
    Ok(ngt_cli::feeds::Source {
        cache,
        account,
        world,
        now_ms: now,
        sync,
        rerun,
        write,
        failures,
        state_dir,
    })
}

/// `ngt watch pr` (NEX-81): connect as the token's account, then read
/// the PR every interval until the state comes (`watch::run`).
pub async fn watch_pr(
    dirs: Dirs,
    selector: Option<Selector>,
    read_only: bool,
    target: ngt_core::grammar::PrTarget,
    plan: ngt_core::watch::Plan,
    emit: impl FnMut(serde_json::Value),
) -> Result<ngt_core::watch::Outcome> {
    let last = {
        let state = dirs.state.clone();
        tokio::task::spawn_blocking(move || accounts::last(&state))
            .await
            .map_err(|e| Error::Internal(format!("account lookup stopped: {e}")))?
    };
    let c = connect(dirs, selector, last.map(|o| o.account.host), read_only).await?;
    ngt_core::watch::run(
        &c.provider,
        &c.cache,
        &target,
        plan,
        ngt_core::time::now_ms,
        emit,
        &c.label,
    )
    .await
}

/// `ngt next --sync` (NEX-64): the three built-in searches, then the
/// details of my PRs, so their merge state is known. A search that stops
/// is the command's error; a detail that fails is logged, and its PR
/// counts as not read.
async fn next_sync<P: ngt_core::provider::Provider>(
    provider: &P,
    cache: &Cache,
    sections: &[Section],
) -> Result<()> {
    let configured: Vec<String> = sections.iter().map(|s| s.key.clone()).collect();
    for source in ngt_core::next::Source::ALL {
        let section = source.section();
        ngt_core::session::sync_section(
            provider,
            cache,
            &section,
            &configured,
            ngt_core::time::now_ms,
            0,
        )
        .await
        .map_err(|f| f.error)?;
    }
    let inputs = cache.next_inputs(ngt_core::session::LIST_LIMIT).await?;
    for pr in inputs.mine.iter().take(ngt_core::next::DETAILS) {
        let target = ngt_core::grammar::PrTarget::Id(pr.id.clone());
        if let Err(e) =
            ngt_core::agent::fetch_pr(provider, cache, &target, ngt_core::time::now_ms).await
        {
            tracing::warn!(
                code = e.code().as_str(),
                "next: a detail failed: {}",
                e.log_text()
            );
        }
    }
    tracing::info!(mine = inputs.mine.len(), "next synced for a command");
    Ok(())
}

/// `ngt ci rerun` (NEX-31, ADR 0024): read the PR fresh, list the failed
/// runs of its head, and with `confirm` send each once, one at a time.
async fn rerun_pr<P: ngt_core::provider::Provider>(
    provider: &P,
    cache: &Cache,
    target: &ngt_core::grammar::PrTarget,
    confirm: Option<&str>,
) -> Result<ngt_core::agent::RerunReport> {
    ngt_core::agent::fetch_pr(provider, cache, target, ngt_core::time::now_ms).await?;
    let pr = ngt_core::agent::pr_for_status(cache, target).await?;
    let head = pr
        .detail
        .as_ref()
        .and_then(|d| d.head_sha.clone())
        .or_else(|| pr.summary.details.as_ref().and_then(|d| d.head_sha.clone()))
        .ok_or_else(|| Error::NotFound {
            what: "the PR's head commit".into(),
        })?;
    let plans = ngt_core::rerun::plans(provider, &pr.summary.id, &pr.summary.pr_ref, &head).await?;
    // Only the plan the dry run showed is sent (NEX-45): nothing goes out
    // when the head or the runs changed since.
    let plan_id = ngt_core::rerun::plan_id(&pr.summary.id, &head, &plans);
    if let Some(given) = confirm {
        ngt_core::plan::check(given, &plan_id)?;
    }
    let mut runs = Vec::with_capacity(plans.len());
    for plan in plans {
        let outcome = if confirm.is_some() {
            let o = ngt_core::rerun::send(provider, &plan).await;
            // The kind only: a failure's text is the host's (ADR 0008).
            tracing::info!(
                run = plan.run.id,
                outcome = o.kind(),
                "re-run sent for a command"
            );
            Some(o)
        } else {
            None
        };
        runs.push((plan, outcome));
    }
    Ok(ngt_core::agent::RerunReport {
        pr_ref: pr.summary.pr_ref,
        head,
        confirm: confirm.is_some(),
        plan_id,
        runs,
    })
}

/// `ngt sync` (NEX-92): each section, then my world, as the TUI syncs
/// them. A failure is kept in the report and the rest goes on; the cache
/// keeps each failure as a failed sync does in the TUI.
async fn sync_all<P: ngt_core::provider::Provider>(
    provider: &P,
    cache: &Cache,
    sections: &[Section],
    repos: &[String],
    args: &ngt_core::grammar::SyncArgs,
) -> ngt_core::agent::SyncReport {
    use ngt_core::agent::{Failed, RepoResynced, SectionSynced, SyncReport};
    let keys: Vec<String> = sections.iter().map(|s| s.key.clone()).collect();
    let mut out = Vec::new();
    for s in sections {
        let synced =
            ngt_core::session::sync_section(provider, cache, s, &keys, ngt_core::time::now_ms, 0)
                .await;
        let result = match synced {
            Err(f) => Err(Failed::from(&f.error)),
            Ok(()) => match cache.section(s.key.clone(), 0).await {
                Ok(view) => {
                    let sync = view.sync.as_ref();
                    Ok((
                        sync.and_then(|s| s.complete).unwrap_or(false),
                        sync.and_then(|s| s.total).unwrap_or(0),
                    ))
                }
                Err(e) => Err(Failed::from(&e)),
            },
        };
        tracing::info!(
            section = s.title,
            ok = result.is_ok(),
            "section synced for a command"
        );
        out.push(SectionSynced {
            key: s.key.clone(),
            title: s.title.clone(),
            result,
        });
    }
    let world = ngt_core::events::sync_world(provider, cache, repos, ngt_core::time::now_ms)
        .await
        .map_err(|e| Failed::from(&e));
    // `--full`: read my world's history again and swap it in (NEX-92).
    let resync = if !args.full {
        Vec::new()
    } else {
        match ngt_core::events::resync(
            provider,
            cache,
            args.repo.as_deref(),
            ngt_core::time::now_ms,
        )
        .await
        {
            Ok(done) => done
                .into_iter()
                .map(|(repo, r)| RepoResynced {
                    repo,
                    result: r
                        .map(|x| (x.events, x.landed))
                        .map_err(|e| Failed::from(&e)),
                })
                .collect(),
            Err(e) => vec![RepoResynced {
                repo: args.repo.clone().unwrap_or_else(|| "my world".into()),
                result: Err(Failed::from(&e)),
            }],
        }
    };
    SyncReport {
        sections: out,
        world,
        resync,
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
        Ok(cache) => {
            ngt_core::timing::phase("cache_open");
            Some((cache, label(last)))
        }
        Err(e) => {
            tracing::warn!("cannot open the last account's cache: {}", e.log_text());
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
    read_only: bool,
) -> Result<Connected<Guarded<GitHub>>> {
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
                tracing::warn!("cannot remember the account: {}", e.log_text());
            }
        })
        .await;
    }
    Ok(Connected {
        provider: Guarded::new(provider, read_only),
        cache,
        label: label(&owner),
    })
}
