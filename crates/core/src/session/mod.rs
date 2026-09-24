//! One session: what the front-end shows and when (NEX-11).
//!
//! The controller runs in a worker, never on the render path. It paints from
//! the cache first, then connects, then syncs. Every result reaches the
//! front-end as an [`Update`]; every sync success or failure is recorded in
//! the cache first, so the front-end reads freshness from one place.

use std::future::Future;
use std::time::Duration;

use ngt_proto::PrId;
use tokio::sync::mpsc;

use crate::cache::{Cache, PrView, SectionFetch, SectionView};
use crate::provider::Provider;
use crate::time::now_ms;
use crate::{Error, Result};

/// How many PRs a list shows at most. GitHub returns at most 1,000 per query.
pub const LIST_LIMIT: usize = 1_000;

/// A saved section: a host query with a title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The normalized query text; also the cache key.
    pub key: String,
    pub title: String,
}

impl Section {
    /// Pull requests that request my review (the M1 section).
    pub fn review_queue() -> Self {
        Self {
            key: "is:pr is:open review-requested:@me archived:false".into(),
            title: "Needs my review".into(),
        }
    }
}

/// How often the session syncs while it runs (ADR 0007: 60 s while focused).
/// Focus-based slowdown and the multi-process lease come with NEX-15.
pub const POLL_INTERVAL: Duration = Duration::from_secs(60);

/// What the front-end should show next.
#[derive(Debug, Clone)]
pub enum Update {
    /// The account the session shows, as `login@host`. `previous` is set when
    /// it differs from the last session's account, so the UI can say so and
    /// drop everything it shows for the old account.
    Account {
        label: String,
        previous: Option<String>,
    },
    /// A section with its freshness, read from the cache in one go.
    Section(SectionView),
    /// A sync started (`true`) or ended (`false`).
    Syncing(bool),
    /// One PR with its body, after the user opened it.
    Pr(Box<PrView>),
    /// The PR the user opened is not in this account's cache.
    PrMissing(PrId),
    /// The session cannot reach the account: no token, the host refused it,
    /// or the network is down. Cached data, if any, stays on screen with its
    /// age. `r` tries again.
    Blocked {
        code: &'static str,
        message: String,
        remediation: Option<String>,
    },
}

impl Update {
    fn blocked(err: &Error) -> Self {
        Self::Blocked {
            code: err.code().as_str(),
            message: err.to_string(),
            remediation: err.remediation(),
        }
    }
}

/// What the front-end asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Sync the section now (or connect again, if connecting failed).
    Refresh,
    /// Load one PR with its body.
    Open(PrId),
}

/// A provider with its account's cache, ready to sync.
pub struct Connected<P> {
    pub provider: P,
    pub cache: Cache,
    /// `login@host`.
    pub label: String,
}

/// Fetch one section and record the result, success or failure.
pub async fn sync_section<P: Provider>(
    provider: &P,
    cache: &Cache,
    section: &Section,
) -> Result<()> {
    let started_ms = now_ms();
    match provider.search_prs(&section.key).await {
        Ok(found) => {
            cache
                .record_section_fetch(SectionFetch {
                    section_key: section.key.clone(),
                    started_ms,
                    complete: found.complete,
                    total: found.total,
                    prs: found.prs,
                })
                .await?;
            Ok(())
        }
        Err(err) => {
            tracing::warn!(
                code = err.code().as_str(),
                "sync of `{}` failed: {err}",
                section.title
            );
            cache
                .record_section_failure(section.key.clone(), started_ms, &err)
                .await?;
            Err(err)
        }
    }
}

struct Session<'a, P, C> {
    section: &'a Section,
    updates: mpsc::Sender<Update>,
    connect: C,
    connected: Option<Connected<P>>,
    /// The cache on screen: the preload until connected, then the account's.
    shown: Option<(Cache, String)>,
}

impl<P, C, F> Session<'_, P, C>
where
    P: Provider,
    C: FnMut() -> F,
    F: Future<Output = Result<Connected<P>>>,
{
    async fn send(&self, u: Update) -> bool {
        self.updates.send(u).await.is_ok()
    }

    async fn show_section(&self, cache: &Cache) -> bool {
        match cache.section(self.section.key.clone(), LIST_LIMIT).await {
            Ok(view) => self.send(Update::Section(view)).await,
            Err(e) => self.send(Update::blocked(&e)).await,
        }
    }

    /// Connect; on success show the account and its cached list at once, then
    /// sync. On failure report it; `r` calls this again.
    async fn connect_and_sync(&mut self) -> bool {
        match (self.connect)().await {
            Err(err) => self.send(Update::blocked(&err)).await,
            Ok(c) => {
                let previous = self.shown.as_ref().map(|(_, l)| l.clone());
                let same = self
                    .shown
                    .as_ref()
                    .is_some_and(|(cache, _)| cache.path() == c.cache.path());
                if !same {
                    // Another account than last time (or the first start):
                    // name it, then show its own cache before any sync, so no
                    // row of the old account stays under the new name.
                    let label = c.label.clone();
                    if !self
                        .send(Update::Account {
                            label: label.clone(),
                            previous: previous.filter(|p| *p != label),
                        })
                        .await
                        || !self.show_section(&c.cache).await
                    {
                        return false;
                    }
                }
                self.shown = Some((c.cache.clone(), c.label.clone()));
                self.connected = Some(c);
                self.sync().await
            }
        }
    }

    /// Sync, then show the section as stored. Returns `false` when the UI is gone.
    async fn sync(&mut self) -> bool {
        let Some(c) = &self.connected else {
            return true;
        };
        if !self.send(Update::Syncing(true)).await {
            return false;
        }
        let result = sync_section(&c.provider, &c.cache, self.section).await;
        if let Err(e) = &result
            && matches!(e.code(), crate::ErrorCode::Auth)
            && !self.send(Update::blocked(e)).await
        {
            return false;
        }
        let cache = c.cache.clone();
        // Success or failure, show what the cache now says: the list with its
        // age and the last error, if any.
        self.show_section(&cache).await && self.send(Update::Syncing(false)).await
    }

    async fn open(&self, id: PrId) -> bool {
        let Some((cache, _)) = &self.shown else {
            return self.send(Update::PrMissing(id)).await;
        };
        let _ = cache.mark_opened(id.clone(), now_ms()).await;
        match cache.get_pr(id.clone()).await {
            Ok(Some(pr)) => self.send(Update::Pr(Box::new(pr))).await,
            Ok(None) => self.send(Update::PrMissing(id)).await,
            Err(e) => self.send(Update::blocked(&e)).await,
        }
    }
}

/// Run a session until the front-end closes its command channel.
///
/// `preload` is the last session's account and cache, if known: it paints
/// before any network call. `connect` resolves the token and the account; it
/// runs at start and again on `r` while it fails. The section is synced at
/// start, every `poll`, and on `r`.
pub async fn run<P, C, F>(
    preload: Option<(Cache, String)>,
    connect: C,
    section: Section,
    mut commands: mpsc::Receiver<Command>,
    updates: mpsc::Sender<Update>,
    poll: Duration,
) where
    P: Provider,
    C: FnMut() -> F,
    F: Future<Output = Result<Connected<P>>>,
{
    let mut s = Session {
        section: &section,
        updates,
        connect,
        connected: None,
        shown: preload,
    };
    if let Some((cache, label)) = s.shown.clone()
        && (!s
            .send(Update::Account {
                label,
                previous: None,
            })
            .await
            || !s.show_section(&cache).await)
    {
        return;
    }
    if !s.connect_and_sync().await {
        return;
    }
    let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + poll, poll);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let alive = tokio::select! {
            cmd = commands.recv() => match cmd {
                None => return,
                Some(Command::Open(id)) => s.open(id).await,
                Some(Command::Refresh) => {
                    // Presses queued during a sync add nothing: one sync
                    // answers them all. Opens queued with them still run.
                    let mut opens = Vec::new();
                    while let Ok(next) = commands.try_recv() {
                        if let Command::Open(id) = next {
                            opens.push(id);
                        }
                    }
                    let mut alive = if s.connected.is_some() {
                        s.sync().await
                    } else {
                        s.connect_and_sync().await
                    };
                    for id in opens {
                        alive = alive && s.open(id).await;
                    }
                    alive
                }
            },
            _ = ticks.tick() => {
                if s.connected.is_some() { s.sync().await } else { s.connect_and_sync().await }
            }
        };
        if !alive {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
