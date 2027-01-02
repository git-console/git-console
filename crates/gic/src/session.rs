//! Wiring the TUI's session: which account, which cache, which provider
//! (NEX-11, ADR 0010). Runs in workers, never on the render path.

use gic_core::account::Selector;
use gic_core::cache::{Cache, Owner, Rebuild};
use gic_core::paths::Dirs;
use gic_core::provider::Guarded;
use gic_core::sent_plans::SentPlans;
use gic_core::session::{self, Command, Connected, Section, Update};
use gic_core::{Error, Result, accounts};
use gic_github::{Client, GitHub, auth};
use gic_proto::Host;
use tokio::sync::mpsc;

fn label(owner: &Owner) -> String {
    format!("{}@{}", owner.login, owner.account.host)
}

/// Whether `owner` is an account the run may use (NEX-245): the named
/// account, else one on `GH_HOST`'s host, else any.
fn wanted(owner: &Owner, selector: Option<&Selector>, gh_host: Option<&Host>) -> bool {
    match (selector, gh_host) {
        (Some(s), _) => {
            s.login.eq_ignore_ascii_case(&owner.login) && s.host == owner.account.host.domain()
        }
        (None, Some(host)) => *host == owner.account.host,
        (None, None) => true,
    }
}

/// Start the session worker for the TUI.
pub fn start(
    dirs: Dirs,
    selector: Option<Selector>,
    gh_host: Option<Host>,
    loaded: &gic_core::config::Loaded,
    read_only: bool,
    doctor: gic_core::doctor::Runner,
) -> impl FnOnce(mpsc::Sender<Update>, mpsc::Receiver<Command>) -> tokio::task::JoinHandle<()> {
    let sections = loaded.sections.clone();
    let repos = loaded.config.changes.repos.clone();
    let alerts = loaded.config.alerts.kinds().0;
    let scopes = loaded.scopes.clone();
    let issue_tabs = loaded.issue_tabs.clone();
    let triage = loaded.config.issues.triage.clone();
    move |updates, commands| {
        tokio::spawn(async move {
            let (preload, last_host) = {
                let (dirs, selector, gh_host) = (dirs.clone(), selector.clone(), gh_host.clone());
                tokio::task::spawn_blocking(move || {
                    let last = accounts::last(&dirs.state);
                    let host = last.as_ref().map(|o| o.account.host.clone());
                    (
                        last.filter(|o| wanted(o, selector.as_ref(), gh_host.as_ref()))
                            .and_then(|o| preload(&dirs, &o)),
                        host,
                    )
                })
                .await
                .unwrap_or_default()
            };
            // Without --account, use GH_HOST, else stay on the last
            // session's host; gh's active account there decides the login.
            let last_host = gh_host.or(last_host);
            let state_dir = dirs.state.clone();
            let config_file = dirs.config_file();
            let kept = gic_core::issues::Tab::kept(&issue_tabs);
            let connect = move |rebuild| {
                let connected = connect(
                    dirs.clone(),
                    selector.clone(),
                    last_host.clone(),
                    read_only,
                    rebuild,
                );
                let kept = kept.clone();
                async move {
                    let c = connected.await?;
                    c.cache.keep_issue_tabs(kept);
                    Ok(c)
                }
            };
            let setup = session::Setup {
                sections,
                state_dir: Some(state_dir),
                repos,
                alerts,
                doctor: Some(doctor),
                config_file: Some(config_file),
                scopes,
                warm_sections: true,
                issue_tabs,
                triage,
            };
            session::run(
                preload,
                setup,
                connect,
                commands,
                updates,
                gic_core::time::now_ms,
            )
            .await;
        })
    }
}

/// The account's cache for `gic activity|landed|pr status` (NEX-62,
/// NEX-101). By default the last session's account, with no network call:
/// fast and inert, and the output says how old the data is. With a fetch:
/// the token's account, and a read of my world, or of one PR's detail,
/// first. A sync that stops (rate limit, refused token) is the command's
/// error; a repo that fails is counted in `meta`.
///
/// `wanted`: the named account, and `GH_HOST` when none is named.
// The config's lists, each its own argument, as the commands need them.
#[allow(clippy::too_many_arguments)]
pub async fn source(
    dirs: Dirs,
    (selector, gh_host): (Option<Selector>, Option<Host>),
    sections: Vec<Section>,
    repos: Vec<String>,
    (issue_tabs, triage): (Vec<gic_core::issues::Tab>, gic_core::triage::TriageConfig),
    read_only: bool,
    fetch: gic_cli::Fetch,
    progress: bool,
) -> Result<gic_cli::feeds::Source> {
    let state_dir = dirs.state.clone();
    let config_file = dirs.config_file();
    // A refused write reads nothing first; the provider refuses it too.
    let confirmed = match &fetch {
        gic_cli::Fetch::Rerun { confirm, .. } => confirm.is_some(),
        gic_cli::Fetch::Write { call, .. } => call.confirm.is_some(),
        gic_cli::Fetch::IssueWrite { call, .. } => call.confirm.is_some(),
        _ => false,
    };
    if read_only && confirmed {
        return Err(Error::ReadOnly);
    }
    // The text first: a bad file needs no token and no read.
    let body = match &fetch {
        gic_cli::Fetch::Write { call, .. } => {
            let text = call.text.clone();
            tokio::task::spawn_blocking(move || gic_core::writes::read_body(&text))
                .await
                .map_err(|e| Error::stopped("reading the text", &e))??
        }
        gic_cli::Fetch::IssueWrite { call, .. } => {
            let text = call.text.clone();
            tokio::task::spawn_blocking(move || gic_core::writes::read_body(&text))
                .await
                .map_err(|e| Error::stopped("reading the text", &e))??
        }
        _ => None,
    };
    let last = {
        let state = dirs.state.clone();
        tokio::task::spawn_blocking(move || accounts::last(&state))
            .await
            .map_err(|e| Error::stopped("account lookup", &e))?
    };
    let mut sync = None;
    let mut rerun = None;
    let mut write = None;
    let mut failures = None;
    let mut issue_write = None;
    let mut follows_error = None;
    let synced = fetch != gic_cli::Fetch::Nothing;
    let (cache, account) = if synced {
        let host = gh_host.or(last.map(|o| o.account.host));
        let c = connect(dirs, selector, host, read_only, Rebuild::Allowed).await?;
        // The daily prune forgets the others, as it does the sections. A
        // config that does not load never comes this far.
        c.cache
            .keep_issue_tabs(gic_core::issues::Tab::kept(&issue_tabs));
        // What is followed keeps its repos in my world (NEX-438), for every
        // world sync below. A follow file that cannot be read keeps none
        // of them: the sync does not wait for it.
        let follows = {
            let file = gic_core::follows::file(&state_dir, c.cache.account());
            let read = tokio::task::spawn_blocking(move || gic_core::follows::load(&file))
                .await
                .map_err(|e| Error::stopped("reading the follow file", &e))?;
            read.unwrap_or_else(|e| {
                tracing::warn!("{}", e.log_text());
                // Its words name no path.
                follows_error = Some(e.to_string());
                Default::default()
            })
        };
        match &fetch {
            gic_cli::Fetch::All(args) => {
                // NEX-224: a person on a terminal sees each step; a
                // sync can take a minute. A closed stderr is no error.
                let say = |step: gic_core::agent::SyncStep<'_>| {
                    if progress {
                        use std::io::Write;
                        let line = gic_cli::feeds::sync_step(&step);
                        let _ = writeln!(std::io::stderr().lock(), "{line}");
                    }
                };
                sync = Some(
                    gic_core::agent::sync_all_with(
                        &c.provider,
                        &c.cache,
                        &sections,
                        &repos,
                        &follows,
                        args,
                        gic_core::time::now_ms,
                        say,
                    )
                    .await,
                );
            }
            gic_cli::Fetch::Rerun { target, confirm } => {
                let sent = SentPlans::new(&state_dir, c.cache.account());
                rerun =
                    Some(rerun_pr(&c.provider, &c.cache, &sent, target, confirm.as_deref()).await?);
            }
            gic_cli::Fetch::Write { target, call } => {
                let req = gic_core::writes::Request {
                    kind: call.kind,
                    thread: call.thread.clone(),
                    login: call.login.clone(),
                    body,
                    place: call.place.clone(),
                };
                write = Some(
                    gic_core::writes::run(
                        &c.provider,
                        &c.cache,
                        &SentPlans::new(&state_dir, c.cache.account()),
                        target,
                        &req,
                        call.confirm.as_deref(),
                        gic_core::time::now_ms,
                    )
                    .await?,
                );
            }
            gic_cli::Fetch::IssueWrite { target, call } => {
                let req = gic_core::issue_writes::Request {
                    body: body.clone(),
                    ..call.request.clone()
                };
                issue_write = Some(
                    gic_core::issue_writes::run(
                        &c.provider,
                        &c.cache,
                        &SentPlans::new(&state_dir, c.cache.account()),
                        target,
                        &req,
                        call.confirm.as_deref(),
                        gic_core::time::now_ms,
                    )
                    .await?,
                );
            }
            gic_cli::Fetch::Triage => {
                // As the TUI's tab: holds, the slot, the backoff; a read
                // that cannot run prints what is stored, and `meta` says
                // how old it is.
                let synced = gic_core::triage::sync(
                    &c.provider,
                    &c.cache,
                    &triage,
                    gic_core::time::now_ms,
                    0,
                    gic_core::issues::Asked::user(),
                    None,
                )
                .await
                .map_err(|f| f.error)?;
                tracing::info!(
                    stored = matches!(synced, gic_core::issues::Synced::Stored(_)),
                    "the triage queue synced for a command"
                );
            }
            gic_cli::Fetch::IssueList(args) => {
                let tab = gic_core::issue_records::list_tab(args, &issue_tabs)?;
                // A stored rate limit binds the account (NEX-350).
                if let Some(e) =
                    gic_core::events::rate_limit_held(&c.cache, gic_core::time::now_ms).await?
                {
                    return Err(e);
                }
                // A tab another process reads now, or held by its own
                // backoff, prints what is stored; `meta` says how old.
                let synced = gic_core::issues::sync_tab(
                    &c.provider,
                    &c.cache,
                    &tab,
                    gic_core::time::now_ms,
                    0,
                    gic_core::issues::Asked::user(),
                    None,
                )
                .await
                .map_err(|f| f.error)?;
                tracing::info!(
                    stored = matches!(synced, gic_core::issues::Synced::Stored(_)),
                    "one issue tab synced for a command"
                );
            }
            gic_cli::Fetch::Issue(target) => {
                gic_core::issue_records::read_issue(
                    &c.provider,
                    &c.cache,
                    target,
                    gic_core::time::now_ms,
                )
                .await?;
                tracing::info!("one issue read for a command");
            }
            gic_cli::Fetch::Failures { target, max_bytes } => {
                failures = Some(
                    gic_core::agent::read_failures(
                        &c.provider,
                        &c.cache,
                        target,
                        *max_bytes,
                        gic_core::time::now_ms,
                    )
                    .await?,
                );
            }
            // NEX-440 (review of #854): the census, then what the rows'
            // standings rest on, as `ci --sync` reads it: my PRs with their
            // details (`:next`'s searches) and my world's landings. Else a
            // landing read more than 20 minutes ago makes every merged row
            // "release not known".
            gic_cli::Fetch::Shipped(days) => {
                gic_core::shipped::sync(&c.provider, &c.cache, *days, gic_core::time::now_ms)
                    .await?;
                next_sync(&c.provider, &c.cache, &sections).await?;
                let w = gic_core::events::sync_world(
                    &c.provider,
                    &c.cache,
                    &repos,
                    &follows,
                    gic_core::time::now_ms,
                )
                .await?;
                tracing::info!(
                    repos = w.repos,
                    failed = w.failed.len(),
                    "the census, my PRs and my world synced for shipped"
                );
            }
            gic_cli::Fetch::Next => {
                next_sync(&c.provider, &c.cache, &sections).await?;
            }
            // NEX-438, ADR 0036: what `next --following` reads, then the
            // change log's pass. With no choices read, no pass: it would
            // find every chosen change gone.
            gic_cli::Fetch::Following => {
                next_sync(&c.provider, &c.cache, &sections).await?;
                let w = gic_core::events::sync_world(
                    &c.provider,
                    &c.cache,
                    &repos,
                    &follows,
                    gic_core::time::now_ms,
                )
                .await?;
                tracing::info!(
                    repos = w.repos,
                    failed = w.failed.len(),
                    "my PRs and my world synced for what is followed"
                );
                if follows_error.is_none() {
                    let pass = c
                        .cache
                        .follow_pass(follows.clone(), gic_core::time::now_ms())
                        .await?;
                    tracing::info!(events = pass.events, "the change log's pass ran");
                }
            }
            // NEX-403: what the CI board's `r` reads: my PRs (with
            // their details), then my world's default branches.
            gic_cli::Fetch::Board => {
                next_sync(&c.provider, &c.cache, &sections).await?;
                let w = gic_core::events::sync_world(
                    &c.provider,
                    &c.cache,
                    &repos,
                    &follows,
                    gic_core::time::now_ms,
                )
                .await?;
                tracing::info!(
                    repos = w.repos,
                    failed = w.failed.len(),
                    "my PRs and my world synced for the CI board"
                );
            }
            gic_cli::Fetch::List(args) => {
                let (_, section) = gic_core::agent::list_section(args, &sections)?;
                // A stored rate limit binds the account: ask the host for
                // nothing until it ends (NEX-350).
                if let Some(e) =
                    gic_core::events::rate_limit_held(&c.cache, gic_core::time::now_ms).await?
                {
                    return Err(e);
                }
                let configured: Vec<String> = sections.iter().map(|s| s.key.clone()).collect();
                gic_core::session::sync_section(
                    &c.provider,
                    &c.cache,
                    &section,
                    &configured,
                    gic_core::time::now_ms,
                    0,
                )
                .await
                .map_err(|f| f.error)?;
                tracing::info!("one section synced for a command");
            }
            gic_cli::Fetch::Context { target, max_bytes } => {
                failures = Some(
                    gic_core::agent::read_context(
                        &c.provider,
                        &c.cache,
                        target,
                        *max_bytes,
                        gic_core::time::now_ms,
                    )
                    .await?,
                );
                tracing::info!("PR detail, CI failures and commits read for a command");
            }
            gic_cli::Fetch::Detail(target) => {
                let (name, number) = gic_core::agent::name_and_number(&c.cache, target).await?;
                gic_core::agent::read_pr(
                    &c.provider,
                    &c.cache,
                    &name,
                    number,
                    gic_core::time::now_ms,
                )
                .await?;
                tracing::info!("PR detail read once for a command");
            }
            gic_cli::Fetch::Xray(target) => {
                gic_core::agent::read_xray(&c.provider, &c.cache, target, gic_core::time::now_ms)
                    .await?;
                tracing::info!("PR detail and commits read for a command");
            }
            gic_cli::Fetch::XrayCompare { target, a, b } => {
                gic_core::agent::read_xray_compare(
                    &c.provider,
                    &c.cache,
                    target,
                    (a, b),
                    gic_core::time::now_ms,
                )
                .await?;
                tracing::info!("PR detail, commits and a compare read for a command");
            }
            gic_cli::Fetch::XrayPath(ask) => {
                let out = gic_core::agent::read_xray_path(
                    &c.provider,
                    &c.cache,
                    ask,
                    gic_core::time::now_ms,
                )
                .await?;
                tracing::info!(
                    pages = out.pages,
                    complete = out.complete,
                    "path facts and merged PRs read for a command"
                );
            }
            gic_cli::Fetch::Pr(target) => {
                gic_core::agent::fetch_pr_status(
                    &c.provider,
                    &c.cache,
                    target,
                    gic_core::time::now_ms,
                )
                .await?;
                tracing::info!("PR detail read for a command");
            }
            _ => {
                let now = gic_core::time::now_ms;
                let w = match fetch {
                    gic_cli::Fetch::World(Some(repo)) => {
                        gic_core::events::sync_repo(
                            &c.provider,
                            &c.cache,
                            &repos,
                            &follows,
                            &repo,
                            now,
                        )
                        .await?
                    }
                    _ => {
                        gic_core::events::sync_world(&c.provider, &c.cache, &repos, &follows, now)
                            .await?
                    }
                };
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
        let last_host = gh_host
            .clone()
            .or_else(|| last.as_ref().map(|o| o.account.host.clone()));
        let Some(owner) = last.filter(|o| wanted(o, selector.as_ref(), gh_host.as_ref())) else {
            token_before_no_cache(selector.as_ref(), last_host).await?;
            return Err(Error::not_cached(
                "there is no local cache for this account yet",
            ));
        };
        let label = label(&owner);
        let root = dirs.cache.clone();
        // Inert: never create or rebuild a cache it cannot fill (NEX-108).
        let opened = tokio::task::spawn_blocking(move || Cache::open_existing(&root, &owner))
            .await
            .map_err(|e| Error::stopped("cache open", &e))?;
        let cache = match opened {
            Ok(cache) => cache,
            // The last account's cache is gone, or from another version.
            Err(e @ Error::NotCached { .. }) => {
                token_before_no_cache(selector.as_ref(), last_host).await?;
                return Err(e);
            }
            Err(e) => return Err(e),
        };
        (cache, label)
    };
    let now = gic_core::time::now_ms();
    let stay = i64::try_from(gic_core::events::STAY.as_millis()).unwrap_or(i64::MAX);
    let world = cache.world_repos(now - stay).await?;
    // Stored by the world sync, this run's or an earlier one (NEX-312).
    let config_not_found = cache.config_not_found().await?;
    Ok(gic_cli::feeds::Source {
        cache,
        account,
        world,
        now_ms: now,
        sync,
        rerun,
        write,
        failures,
        state_dir,
        sections,
        config_file,
        synced,
        config_repos: repos,
        config_not_found,
        issue_tabs,
        triage,
        issue_write,
        repo_from: None,
        follows_error,
    })
}

/// No cache to read: without a token, a sync could not fill one either,
/// so say that first (NEX-398), as `doctor` does. It asks for the token
/// a sync would use (`connect`): the selected account's, else the default
/// one of the last account's host. The lookup reads the environment and
/// runs gh; it sends nothing to GitHub.
async fn token_before_no_cache(selector: Option<&Selector>, last_host: Option<Host>) -> Result<()> {
    let (host, login) = match selector {
        Some(s) => (
            Host::parse(&s.host).map_err(|e| Error::Usage(e.to_string()))?,
            Some(s.login.clone()),
        ),
        None => (last_host.unwrap_or_else(Host::github_com), None),
    };
    tokio::task::spawn_blocking(move || {
        auth::resolve(
            &host,
            login.as_deref(),
            |k| std::env::var(k).ok(),
            auth::run_gh,
        )
    })
    .await
    .map_err(|e| Error::stopped("token lookup", &e))??;
    Ok(())
}

/// `gic watch pr` (NEX-81): connect as the token's account, then read
/// the PR every interval until the state comes (`watch::run`). A refused
/// token is resolved again through the same connect (#665).
pub async fn watch_pr(
    dirs: Dirs,
    selector: Option<Selector>,
    gh_host: Option<Host>,
    read_only: bool,
    target: gic_core::grammar::PrTarget,
    plan: gic_core::watch::Plan,
    mut emit: impl AsyncFnMut(serde_json::Value),
) -> Result<gic_core::watch::Outcome> {
    let start = std::time::Instant::now();
    let last = {
        let state = dirs.state.clone();
        tokio::task::spawn_blocking(move || accounts::last(&state))
            .await
            .map_err(|e| Error::stopped("account lookup", &e))?
    };
    // --timeout covers the connect too (NEX-148): gh can wait a minute on
    // a locked keyring. The watch then ends as at its timeout, with no
    // read.
    let limit = std::time::Duration::from_millis(plan.timeout_ms);
    let host = gh_host.or(last.map(|o| o.account.host));
    // The first connect, and each one after a refused token (#665): the
    // token is resolved the same way, and the account is read again.
    let connect = || {
        connect(
            dirs.clone(),
            selector.clone(),
            host.clone(),
            read_only,
            Rebuild::Allowed,
        )
    };
    let connected = tokio::time::timeout(limit, connect()).await;
    let Ok(c) = connected else {
        tracing::warn!("watch: could not connect within the timeout");
        let outcome = gic_core::watch::Outcome::Timeout;
        let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        // The first record: it never waits for room.
        emit(gic_core::agent::watch_end(plan.until, outcome, 0, elapsed)).await;
        return Ok(outcome);
    };
    let c = c?;
    // The watch has what the connect left of the timeout.
    let spent = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    let plan = gic_core::watch::Plan {
        timeout_ms: plan.timeout_ms.saturating_sub(spent),
        ..plan
    };
    gic_core::watch::run(c, connect, &target, plan, gic_core::time::now_ms, emit).await
}

/// `gic watch mine` (#670): connect as the token's account, then run the
/// loop (`session::mine::run`) until `--timeout`, a signal, or until
/// nobody reads the output. With no network or a failing host the connect
/// is tried again, as a later read is, and a `state` record says so once.
/// `--timeout` and a signal end the connect too (gh can wait a minute on a
/// locked keyring): then only `end` follows.
pub async fn watch_mine(
    dirs: Dirs,
    (selector, gh_host): (Option<Selector>, Option<Host>),
    read_only: bool,
    issue_tabs: Vec<String>,
    setup: session::mine::Setup,
    plan: session::mine::Plan,
    mut emit: impl AsyncFnMut(serde_json::Value) -> bool,
) -> Result<session::mine::Ended> {
    use session::mine::{Ended, Summary};
    let start = std::time::Instant::now();
    let last = {
        let state = dirs.state.clone();
        tokio::task::spawn_blocking(move || accounts::last(&state))
            .await
            .map_err(|e| Error::stopped("account lookup", &e))?
    };
    let host = gh_host.or(last.map(|o| o.account.host));
    // The first connect, and the one after a refused token (#665).
    let connect = || {
        let connected = connect(
            dirs.clone(),
            selector.clone(),
            host.clone(),
            read_only,
            Rebuild::Allowed,
        );
        let kept = issue_tabs.clone();
        async move {
            let c = connected.await?;
            // The daily prune forgets the others, as in `source`.
            c.cache.keep_issue_tabs(kept);
            Ok::<_, Error>(c)
        }
    };
    let mut stop = std::pin::pin!(stopped()?);
    let limit = std::time::Duration::from_millis(plan.timeout_ms);
    let (mut failures, mut said) = (0, None);
    let connected = loop {
        let left = limit.saturating_sub(start.elapsed());
        let tried = tokio::select! {
            biased;
            why = &mut stop => break Err(why),
            () = tokio::time::sleep(left) => break Err(Ended::Timeout),
            connected = connect() => connected,
        };
        let e = match tried {
            Ok(c) => break Ok(c),
            Err(e) => e,
        };
        failures += 1;
        let now = gic_core::time::now_ms();
        let Some((state, wait)) = session::mine::connect_again(&e, failures, now) else {
            return Err(e);
        };
        tracing::warn!(
            code = e.code().as_str(),
            "watch mine: cannot connect, trying again: {}",
            e.log_text()
        );
        if said.replace(state.as_str()) != Some(state.as_str()) {
            let ages = session::mine::Ages::default();
            if !emit(gic_core::agent::watch_mine_state(state, ages, None, now)).await {
                return Ok(Ended::Closed);
            }
        }
        let left = limit.saturating_sub(start.elapsed());
        tokio::select! {
            biased;
            why = &mut stop => break Err(why),
            () = tokio::time::sleep(left.min(wait)) => {}
        }
    };
    let c = match connected {
        Ok(c) => c,
        Err(why) => {
            tracing::warn!("watch mine: it ended before it could connect");
            emit(gic_core::agent::watch_mine_end(&Summary {
                outcome: why.as_str(),
                events: 0,
                syncs: 0,
                elapsed_ms: i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX),
                next: plan.after.as_ref().map(gic_core::agent::Cursor::encode),
            }))
            .await;
            return Ok(why);
        }
    };
    // The loop has what the connect left of the timeout.
    let plan = session::mine::Plan {
        spent_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
        ..plan
    };
    session::mine::run(c, connect, setup, plan, gic_core::time::now_ms, stop, emit).await
}

/// Resolves when `watch mine` must end: at a signal, or when nobody reads
/// stdout any more. A stream with no news writes nothing for hours, so a
/// write alone would not tell.
fn stopped() -> Result<impl Future<Output = session::mine::Ended>> {
    use session::mine::Ended;
    let fail = |e| Error::io("cannot wait for a signal", e);
    let mut signals = Signals::new().map_err(fail)?;
    Ok(async move {
        let closed = async {
            while !stdout_closed() {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        };
        tokio::select! {
            n = signals.recv() => Ended::Signal(n),
            () = closed => Ended::Closed,
        }
    })
}

/// The reader of the pipe or socket on stdout is gone. A terminal or a
/// file never says so; macOS answers `NVAL` for `/dev/null`, which is no
/// closed reader.
#[cfg(unix)]
fn stdout_closed() -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let stdout = std::io::stdout();
    // macOS tells of a closed reader only when asked for `OUT`.
    let mut fds = [PollFd::new(&stdout, PollFlags::OUT)];
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    matches!(poll(&mut fds, Some(&now)), Ok(n) if n > 0)
        && (fds[0].revents()).intersects(PollFlags::HUP | PollFlags::ERR)
}

/// Windows: the next write tells.
#[cfg(not(unix))]
fn stdout_closed() -> bool {
    false
}

/// SIGINT (Ctrl-C), SIGTERM and SIGHUP, by number.
#[cfg(unix)]
struct Signals {
    int: tokio::signal::unix::Signal,
    term: tokio::signal::unix::Signal,
    hup: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl Signals {
    fn new() -> std::io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            int: signal(SignalKind::interrupt())?,
            term: signal(SignalKind::terminate())?,
            hup: signal(SignalKind::hangup())?,
        })
    }

    async fn recv(&mut self) -> u8 {
        tokio::select! {
            _ = self.int.recv() => 2,
            _ = self.term.recv() => 15,
            _ = self.hup.recv() => 1,
        }
    }
}

/// Windows: Ctrl-C.
#[cfg(not(unix))]
struct Signals(tokio::signal::windows::CtrlC);

#[cfg(not(unix))]
impl Signals {
    fn new() -> std::io::Result<Self> {
        Ok(Self(tokio::signal::windows::ctrl_c()?))
    }

    async fn recv(&mut self) -> u8 {
        let _ = self.0.recv().await;
        2
    }
}

/// `gic next --sync` (NEX-64): see [`gic_core::next::sync`].
async fn next_sync<P: gic_core::provider::Provider>(
    provider: &P,
    cache: &Cache,
    sections: &[Section],
) -> Result<()> {
    let configured: Vec<String> = sections.iter().map(|s| s.key.clone()).collect();
    gic_core::next::sync(
        provider,
        cache,
        &configured,
        gic_core::time::now_ms,
        gic_core::next::Details::All,
    )
    .await
}

/// `gic ci rerun` (NEX-31, ADR 0024): read the PR fresh, list the failed
/// runs of its head, and with `confirm` send each once, one at a time.
async fn rerun_pr<P: gic_core::provider::Provider>(
    provider: &P,
    cache: &Cache,
    sent_plans: &SentPlans,
    target: &gic_core::grammar::PrTarget,
    confirm: Option<&str>,
) -> Result<gic_core::agent::RerunReport> {
    gic_core::agent::fetch_pr(provider, cache, target, gic_core::time::now_ms).await?;
    let pr = gic_core::agent::pr_for_status(cache, target).await?;
    let head = pr
        .detail
        .as_ref()
        .and_then(|d| d.head_sha.clone())
        .or_else(|| pr.summary.details.as_ref().and_then(|d| d.head_sha.clone()))
        .ok_or_else(|| Error::NotFound {
            what: "the PR's head commit".into(),
        })?;
    let plans = gic_core::rerun::plans(provider, &pr.summary.id, &pr.summary.pr_ref, &head).await?;
    // Only the plan the dry run showed is sent (NEX-45): nothing goes out
    // when the head or the runs changed since.
    let key = gic_core::sent_plans::Key {
        plan: gic_core::rerun::plan_id(cache.account(), &pr.summary.id, &head, &plans),
        text: None,
    };
    let before = sent_plans.before(&key).await?.plan;
    let plan_id = gic_core::sent_plans::id(&key.plan, before.as_ref());
    let (runs, stopped) = if let Some(given) = confirm {
        let now = gic_core::time::now_ms();
        let ticket = sent_plans
            .begin(given, &key, before, gic_core::plan::check, now)
            .await?;
        let (sent, stopped) = gic_core::rerun::send_all(provider, plans).await;
        sent_plans
            .end(ticket, gic_core::rerun::known(sent.iter().map(|(_, o)| o)))
            .await;
        let runs = sent.into_iter().map(|(plan, o)| (plan, Some(o))).collect();
        (runs, stopped)
    } else {
        (plans.into_iter().map(|plan| (plan, None)).collect(), None)
    };
    Ok(gic_core::agent::RerunReport {
        pr_ref: pr.summary.pr_ref,
        pr_id: pr.summary.id,
        head,
        confirm: confirm.is_some(),
        plan_id,
        sent_before: before,
        runs,
        stopped,
    })
}

/// The last session's account and cache, so the first frame shows data
/// before any network call. The caller checks that it is the account the
/// run asks for (`wanted`).
fn preload(dirs: &Dirs, last: &Owner) -> Option<(Cache, String)> {
    match Cache::open(&dirs.cache, last) {
        Ok(cache) => {
            gic_core::timing::phase("cache_open");
            Some((cache, label(last)))
        }
        Err(e) => {
            tracing::warn!("cannot open the last account's cache: {}", e.log_text());
            None
        }
    }
}

/// Development-only way to run the real binary against a fake GitHub on
/// a loopback address, to test writes and host failures end to end
/// (NEX-174). `Client::for_local_test` refuses any other address; a
/// release build ignores the variable.
fn debug_github_url() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("GIC_DEBUG_GITHUB_URL") {
        return Some(url);
    }
    None
}

/// No waits between requests and no retries, so tests stay fast and
/// count every request. `GIC_DEBUG_READ_TIMEOUT_MS` shortens the read
/// and request timeouts, to test a write whose answer never comes
/// (NEX-425).
fn debug_pacing() -> gic_github::Pacing {
    let pacing = gic_github::Pacing {
        min_gap: std::time::Duration::ZERO,
        mutation_gap: std::time::Duration::ZERO,
        retries: 0,
        ..gic_github::Pacing::default()
    };
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("GIC_DEBUG_READ_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return gic_github::Pacing {
            read_timeout: std::time::Duration::from_millis(ms),
            request_timeout: std::time::Duration::from_millis(ms),
            ..pacing
        };
    }
    pacing
}

/// Token, provider, account and cache. The account is the token's owner as
/// GitHub reports it, never a guess.
async fn connect(
    dirs: Dirs,
    selector: Option<Selector>,
    default_host: Option<Host>,
    read_only: bool,
    rebuild: gic_core::cache::Rebuild,
) -> Result<Connected<Guarded<GitHub>>> {
    let host = match &selector {
        Some(s) => Host::parse(&s.host).map_err(|e| Error::Usage(e.to_string()))?,
        None => default_host.unwrap_or_else(Host::github_com),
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
            let from_gh = token.source == auth::TokenSource::GhCli;
            let client = match debug_github_url() {
                Some(url) => Client::for_local_test(&url, token.secret, debug_pacing())?,
                None => Client::new(host.clone(), token.secret)?,
            };
            if !from_gh {
                return Ok(GitHub::new(client));
            }
            // gh's token can expire while gic runs (#1020).
            let again = move || {
                let env = |k: &str| std::env::var(k).ok();
                auth::resolve(&host, login.as_deref(), env, auth::run_gh).map(|t| t.secret)
            };
            Ok(GitHub::new(client.renewed_by(std::sync::Arc::new(again))))
        })
        .await
        .map_err(|e| Error::stopped("client setup", &e))??
    };
    let viewer = gic_core::provider::Provider::viewer(&provider).await?;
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
        tokio::task::spawn_blocking(move || Cache::open_with(&root, &owner, rebuild))
            .await
            .map_err(|e| Error::stopped("cache open", &e))??
    };
    // ADR 0037: what this process's landed syncs store goes to the history
    // file too, on its own thread. Opens nothing now; a failure to start
    // it is logged, and the sync goes on without it.
    if let Err(e) = cache.keep_history(&dirs.state) {
        tracing::warn!("cannot keep the history file: {}", e.log_text());
    }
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

/// The update check (NEX-191): at most once a day, in the background,
/// never on the render path. A newer release goes to the header now and
/// into `notice`, which the binary prints after the TUI quits.
pub async fn check_for_update(
    state_dir: std::path::PathBuf,
    updates: mpsc::Sender<Update>,
    notice: std::sync::Arc<std::sync::OnceLock<gic_core::update::Notice>>,
) {
    use gic_core::update::{self, Channel, Checked, Notice, Version};
    let now = gic_core::time::now_ms();
    // File reads and the client's TLS setup block: not on a worker (NEX-78).
    let read = {
        let dir = state_dir.clone();
        tokio::task::spawn_blocking(move || {
            let last = update::load(&dir);
            if !update::due(last.as_ref(), now) {
                return None;
            }
            // macOS gives the path as started, often Homebrew's symlink
            // in `bin`; its target is in the Cellar. An installer's
            // receipt names the path it installed to (NEX-432).
            let channel = std::env::current_exe()
                .and_then(std::fs::canonicalize)
                .map_or(Channel::Release, |e| {
                    Channel::find(
                        &e,
                        |k| std::env::var_os(k),
                        cfg!(windows),
                        env!("CARGO_PKG_VERSION"),
                    )
                });
            let api = debug_releases_url().unwrap_or_else(|| "https://api.github.com".to_owned());
            let releases = gic_github::client::Releases::new(&api, &gic_github::Pacing::default());
            Some((last, channel, releases))
        })
    };
    let Ok(Some((last, channel, releases))) = read.await else {
        return;
    };
    let asked = match releases {
        Ok(r) => r.latest(update::RELEASES_REPO_ID).await,
        Err(e) => Err(e),
    };
    let (latest, moved_to) = match asked {
        Ok(release) => release
            .and_then(|r| {
                let version = Version::parse(&r.tag).filter(|v| !v.pre)?;
                let moved_to = (r.repo != update::RELEASES_REPO).then_some(r.repo);
                Some((Some(version.to_string()), moved_to))
            })
            .unwrap_or_default(),
        Err(e) => {
            tracing::warn!("cannot check for a new gic: {}", e.log_text());
            last.map(|c| (c.latest, c.moved_to)).unwrap_or_default()
        }
    };
    // A failed check counts too: at most one request a day.
    let checked = Checked {
        checked_at_ms: now,
        latest: latest.clone(),
        moved_to: moved_to.clone(),
    };
    let save = tokio::task::spawn_blocking(move || update::save(&state_dir, &checked));
    if let Ok(Err(e)) = save.await {
        tracing::warn!("cannot store the update check: {}", e.log_text());
    }
    if let Some(n) = latest
        .and_then(|l| Notice::new(&l, env!("CARGO_PKG_VERSION"), channel))
        .map(|n| n.moved_to(moved_to.as_deref()))
    {
        tracing::info!(latest = %n.latest, "a newer gic was released");
        let text = n.header();
        let _ = notice.set(n);
        let _ = updates.send(Update::NewVersion { text }).await;
    }
}

/// Development-only: the release check asks a fake on a loopback address
/// (NEX-191). `Releases::new` refuses any other address; a release
/// build ignores the variable.
fn debug_releases_url() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("GIC_DEBUG_RELEASES_URL") {
        return Some(url);
    }
    None
}
