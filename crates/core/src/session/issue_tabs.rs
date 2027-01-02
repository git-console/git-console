//! The issues view's tabs in the session (NEX-422, ADR 0034): which tab
//! is on screen, which tabs sync next, and when the one on screen syncs
//! again. The sync itself is core's `issues::sync_tab`, under the shared
//! schedule, the account's rate-limit hold and the GraphQL budget.
//!
//! A tab syncs when the view shows it and its last good read is older
//! than a focused poll, on `r`, and on a timer while the view is on
//! screen (a focused or away poll after its last good read; none once
//! the user is gone). When the view opens, the other tabs that are due sync once
//! after it, so each tab counts its issues. A failed sync keeps every row
//! and stores why: the view shows the error and the data's age from the
//! tab's sync state.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::{Done, Failure, Pending, Session, Update, ms, schedule};
use crate::issues::{Skipped, Synced, Tab};
use crate::provider::Provider;

/// The rows one tab shows at most (as the PR list's `LIST_LIMIT`).
pub const ISSUES_LIMIT: usize = super::LIST_LIMIT;

/// Who waits for a tab's sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Ask {
    /// The poll, or a tab not on screen: the background lane.
    Background,
    /// The tab the view shows now: the user waits for it, so it goes in
    /// the user lane (NEX-154), and a background read never holds it.
    Shown,
    /// `r`: as `Shown`, and it takes the tab's slot from another process.
    Manual,
}

/// The issues view's state in the session.
#[derive(Debug, Default)]
pub(super) struct IssueTabs {
    /// The tabs, in the config's order.
    pub(super) tabs: Vec<Tab>,
    /// The tab on screen, while the issues view is on screen.
    pub(super) on: Option<usize>,
    /// Tabs to sync next, in order, and who waits for each.
    queue: VecDeque<(usize, Ask)>,
    /// The running sync.
    running: Option<Running>,
    /// Syncs that go on beside it (#70): the user asked for another tab
    /// before their lists were read.
    beside: Vec<Running>,
    /// When the tab on screen syncs again on its own.
    next_ms: Option<i64>,
    /// Failures in a row, per tab key: the backoff grows with them.
    failures: HashMap<String, u32>,
    /// `on` for the running sync's pages (`NONE`: no tab on screen). An
    /// account change gives a new one: the old account's pages never
    /// reach the new account's screen.
    screen: Arc<AtomicUsize>,
}

/// `IssueTabs::screen` with no tab on screen.
const NONE: usize = usize::MAX;

/// The running sync of one tab.
#[derive(Debug)]
struct Running {
    tab: usize,
    /// Who asked when it started: its lane, budget and slot.
    ask: Ask,
    /// The highest ask it meets: a later ask of the same tab while it
    /// runs (review of NEX-422: a second walk of 290 issues for an `r`
    /// on a sync just started).
    wanted: Ask,
    /// Its pages' priority among background requests (NEX-220): a sync
    /// the user starts to wait for goes first, for `first_pages` pages.
    walk: crate::provider::Walk,
    first_pages: Arc<AtomicUsize>,
    /// Whether it stores each page as it comes (`issues::Showing::store`).
    store: Arc<AtomicBool>,
}

impl Running {
    /// The user waits for it from now: its next pages go first, and are
    /// stored and shown as they come (second review of NEX-422).
    fn go_first(&self) {
        self.first_pages
            .store(super::WALK_FIRST_PAGES, Ordering::Relaxed);
        self.store.store(true, Ordering::Relaxed);
        self.walk.go_first();
    }
}

impl IssueTabs {
    /// The tabs, then the Triage tab (NEX-424).
    pub(super) fn new(mut tabs: Vec<Tab>) -> Self {
        tabs.push(crate::triage::tab());
        Self {
            tabs,
            screen: Arc::new(AtomicUsize::new(NONE)),
            ..Self::default()
        }
    }

    /// The tab on screen is `on` now.
    fn set_on(&mut self, on: Option<usize>) {
        self.on = on;
        self.screen.store(on.unwrap_or(NONE), Ordering::Relaxed);
    }

    pub(super) fn queue(&mut self, tab: usize, ask: Ask) {
        // The running sync of the tab meets the ask: it read the host after
        // its own checks of the slot and the budget, which an ask of the
        // user's would pass too. A background read the user now waits for
        // goes before other background requests.
        let mut running = self.running.iter_mut().chain(&mut self.beside);
        if let Some(r) = running.find(|r| r.tab == tab) {
            if ask > r.wanted {
                r.wanted = ask;
                if ask > Ask::Background && r.ask == Ask::Background {
                    r.go_first();
                }
            }
            return;
        }
        if let Some(at) = self.queue.iter().position(|(t, _)| *t == tab) {
            let (_, was) = self.queue.remove(at).expect("found");
            self.queue.push_front((tab, was.max(ask)));
        } else if ask > Ask::Background || Some(tab) == self.on {
            self.queue.push_front((tab, ask));
        } else {
            self.queue.push_back((tab, ask));
        }
    }

    /// Another account: nothing of the old one's schedule holds. Its
    /// running sync meets no ask of the new account's (review of NEX-422):
    /// the session starts the next only after it ends.
    pub(super) fn forget(&mut self) {
        self.queue.clear();
        self.running = None;
        self.beside.clear();
        self.screen.store(NONE, Ordering::Relaxed);
        self.screen = Arc::new(AtomicUsize::new(self.on.unwrap_or(NONE)));
        self.next_ms = None;
        self.failures.clear();
    }

    /// A sync waits to start.
    pub(super) fn wants_start(&self) -> bool {
        !self.queue.is_empty()
    }

    /// The running sync makes room for the tab the user waits for (#70):
    /// a list of hundreds of issues takes a minute to read. It goes on
    /// beside; its tab. `None`: no user waits, or enough run already.
    pub(super) fn make_room(&mut self) -> Option<usize> {
        let waits = self
            .queue
            .front()
            .is_some_and(|(_, a)| *a > Ask::Background);
        if !waits || self.beside.len() >= super::MAX_BESIDE {
            return None;
        }
        let running = self.running.take()?;
        let tab = running.tab;
        self.beside.push(running);
        Some(tab)
    }

    /// The tab that syncs now: the one on screen first.
    fn syncing(&self) -> Option<usize> {
        let mut running = self.running.iter().chain(&self.beside).map(|r| r.tab);
        running
            .clone()
            .find(|t| Some(*t) == self.on)
            .or_else(|| running.next())
    }

    /// Take the next queued tab as the running sync: its index, who asked
    /// and its walk.
    fn start(&mut self) -> Option<(usize, Ask, crate::provider::Walk)> {
        let (tab, ask) = self.queue.pop_front()?;
        let walk = crate::provider::Walk::new();
        let first_pages = Arc::new(AtomicUsize::new(super::WALK_FIRST_PAGES));
        if ask == Ask::Background {
            walk.end();
            first_pages.store(0, Ordering::Relaxed);
        }
        self.running = Some(Running {
            tab,
            ask,
            wanted: ask,
            walk: walk.clone(),
            first_pages,
            store: Arc::new(AtomicBool::new(ask > Ask::Background)),
        });
        Some((tab, ask, walk))
    }

    /// The sync of `tab` ended with `result`: queue it again when an ask of
    /// the user's came while it ran, its own checks turned it away, and
    /// the ask would pass them (`r` takes the slot; the user's ask skips
    /// the budget). The tab on screen's ask holds only while it is on
    /// screen; `r` holds after the view left, as when it waits in the
    /// queue (`issues_left`). Whether it queued.
    fn finished(&mut self, tab: usize, result: &std::result::Result<Synced, Failure>) -> bool {
        let ended = match self.beside.iter().position(|r| r.tab == tab) {
            Some(at) => Some(self.beside.remove(at)),
            None => self.running.take(),
        };
        let Some(r) = ended else {
            return false;
        };
        if r.wanted == Ask::Shown && self.on != Some(r.tab) {
            return false;
        }
        let again = match result {
            Ok(Synced::Skipped(Skipped::Claimed)) => {
                r.wanted == Ask::Manual && r.ask != Ask::Manual
            }
            Ok(Synced::Skipped(Skipped::Budget)) => {
                r.wanted > Ask::Background && r.ask == Ask::Background
            }
            _ => false,
        };
        if again {
            self.queue(r.tab, r.wanted);
        }
        again
    }
}

impl<P: Provider + Send + Sync> Session<P> {
    /// The keys of every issue tab, in order.
    fn issue_keys(&self) -> Vec<String> {
        self.issue_tabs.tabs.iter().map(|t| t.key.clone()).collect()
    }

    /// Send tab `index` as stored, and every tab's size. A failed read
    /// sends why; the view keeps what it shows.
    pub(super) async fn send_issue_tab(&self, index: usize) -> bool {
        let Some(tab) = self.issue_tabs.tabs.get(index) else {
            return true;
        };
        if self.is_triage(index) {
            return self.send_triage().await && self.send_issue_sizes().await;
        }
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        let key = tab.key.clone();
        let rows = cache
            .issue_rows(key.clone(), super::issue_tabs::ISSUES_LIMIT)
            .await;
        let sent = match rows {
            Ok(view) => {
                self.send(Update::IssueTab {
                    key,
                    view: Arc::new(view),
                })
                .await
            }
            Err(e) => {
                let message = super::logged("cannot read the issue tab", &e);
                self.send(Update::IssueTabFailed { key, message }).await
            }
        };
        sent && self.send_issue_sizes().await
    }

    /// Every tab's stored size (NEX-405 rules), for the tabs' counts.
    async fn send_issue_sizes(&self) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        match cache.issue_tab_sizes(self.issue_keys()).await {
            Ok(sizes) => self.send(Update::IssueTabSizes(sizes)).await,
            Err(e) => {
                // The tabs keep their counts; the log says why.
                tracing::warn!("cannot count the issue tabs: {}", e.log_text());
                true
            }
        }
    }

    /// The view shows tab `index` (`Command::IssueTab`): send it as
    /// stored, then queue its sync when `manual` (`r`) or when it is due,
    /// and the other tabs that are due when the view opens.
    pub(super) async fn issue_tab_shown(&mut self, index: usize, manual: bool) -> bool {
        if index >= self.issue_tabs.tabs.len() {
            return true;
        }
        let opened = self.issue_tabs.on.is_none();
        self.issue_tabs.set_on(Some(index));
        // `r` needs no read of the cache to sync (second review of
        // NEX-422: a failed read dropped it).
        if manual {
            self.issue_tabs.queue(index, Ask::Manual);
            // Not connected: `r` connects again, as the list's does
            // (NEX-224).
            if !self.reads_host() {
                self.refresh_wanted = true;
                self.want_slot();
            }
        }
        if !self.send_issue_tab(index).await {
            return false;
        }
        let now = (self.clock)();
        let Some(synced) = self.issue_tabs_synced().await else {
            // Not known whether the tab is due: the poll tries again,
            // after the sync of `r`, or a poll from now.
            self.issue_tabs.next_ms = if manual {
                None
            } else {
                schedule::interval(self.presence())
                    .map(|d| now + ms(schedule::jitter(d, self.jitter_unit)))
            };
            return self.send_issue_syncing().await;
        };
        let fresh = ms(schedule::jitter(schedule::FOCUSED, 0.0));
        let due: Vec<usize> = synced
            .iter()
            .enumerate()
            .filter(|(_, at)| at.is_none_or(|at| now - at >= fresh))
            .map(|(i, _)| i)
            .collect();
        let queued = manual || due.contains(&index);
        if queued && !manual {
            self.issue_tabs.queue(index, Ask::Shown);
        }
        if opened {
            for t in due.into_iter().filter(|t| *t != index) {
                self.issue_tabs.queue(t, Ask::Background);
            }
        }
        // The timer serves the tab on screen from now on: after its sync
        // ends, or a poll after its last good read when its data is fresh
        // now. Not a poll from now: a switch between tabs would move it on
        // each time (review of NEX-422).
        self.issue_tabs.next_ms = if queued {
            None
        } else {
            let last = synced[index].unwrap_or(now);
            schedule::interval(self.presence())
                .map(|d| last + ms(schedule::jitter(d, self.jitter_unit)))
        };
        self.send_issue_syncing().await
    }

    /// The issues view left the screen: no tab syncs on its own any more,
    /// and a sync that waits for the view does not start. A sync that runs
    /// goes on and stores its read; an `r` that waits still syncs.
    pub(super) fn issues_left(&mut self) {
        self.issue_tabs.set_on(None);
        self.issue_tabs.queue.retain(|(_, ask)| *ask == Ask::Manual);
        self.issue_tabs.next_ms = None;
    }

    /// When each tab's last good read started (`None`: never), in order;
    /// `None` when the cache cannot tell.
    async fn issue_tabs_synced(&self) -> Option<Vec<Option<i64>>> {
        let (cache, _) = self.shown.clone()?;
        match cache.issue_tab_sizes(self.issue_keys()).await {
            Ok(sizes) => Some(
                sizes
                    .iter()
                    .map(|s| s.sync.as_ref().and_then(|s| s.last_synced_at_ms))
                    .collect(),
            ),
            Err(e) => {
                tracing::warn!("cannot read the issue tabs' syncs: {}", e.log_text());
                None
            }
        }
    }

    /// Which tab syncs now, for the view's "updating".
    async fn send_issue_syncing(&self) -> bool {
        let tab = self.issue_tabs.syncing();
        let key = tab
            .and_then(|t| self.issue_tabs.tabs.get(t))
            .map(|t| t.key.clone());
        self.send(Update::IssueSyncing(key)).await
    }

    /// When the tab on screen syncs again on its own; `None`: it does not.
    pub(super) fn issues_wake_ms(&self) -> Option<i64> {
        if self.issue_tabs.on.is_none() || self.provider.is_none() || self.blocked {
            return None;
        }
        self.issue_tabs.next_ms
    }

    /// The timer: queue the tab on screen.
    pub(super) fn issues_woke(&mut self) {
        self.issue_tabs.next_ms = None;
        if let Some(on) = self.issue_tabs.on {
            self.issue_tabs.queue(on, Ask::Background);
        }
    }

    /// Start the next queued tab's sync, if one waits and the session
    /// can read the host. `pages` hears of each page it stores
    /// (`issue_page_stored`).
    pub(super) async fn start_issue_sync<'a>(
        &mut self,
        pages: &tokio::sync::mpsc::UnboundedSender<(PathBuf, usize)>,
    ) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let provider = self.provider.clone()?;
        if self.blocked {
            return None;
        }
        let (cache, _) = self.shown.clone()?;
        let (index, ask, walk) = self.issue_tabs.start()?;
        let Some(tab) = self.issue_tabs.tabs.get(index).cloned() else {
            self.issue_tabs.running = None;
            return None;
        };
        let failures = self.issue_tabs.failures.get(&tab.key).copied().unwrap_or(0);
        let clock = self.clock;
        self.send_issue_syncing().await;
        // The user waits for the tab on screen: the user lane, so the
        // world sync's catch-up never holds it (NEX-154).
        let turn = (ask > Ask::Background).then(crate::provider::next_turn);
        let asked = crate::issues::Asked {
            take_slot: ask == Ask::Manual,
            by_user: ask > Ask::Background,
        };
        // The user waits for the tab: its pages show as they come. A
        // background read is stored once, at its end, unless the user
        // starts to wait for it.
        let running = self.issue_tabs.running.as_ref()?;
        let showing = crate::issues::Showing {
            store: running.store.clone(),
            pages: pages.clone(),
            screen: self.issue_tabs.screen.clone(),
            tab: index,
            walk: walk.clone(),
            first_pages: running.first_pages.clone(),
            claimed: Arc::default(),
        };
        let claim = (cache.clone(), tab.scope(), showing.claimed.clone());
        self.issue_claims.push((index, claim));
        if tab.key == crate::triage::TAB_KEY {
            let config = self.triage.config.clone();
            return Some(Box::pin(async move {
                let sync = crate::provider::as_walk(
                    &walk,
                    crate::triage::sync(
                        &*provider,
                        &cache,
                        &config,
                        clock,
                        failures,
                        asked,
                        Some(&showing),
                    ),
                );
                let result = match turn {
                    Some(turn) => crate::provider::as_user_at(turn, sync).await,
                    None => sync.await,
                };
                Done::IssuesSynced(cache.path().to_owned(), index, result)
            }));
        }
        Some(Box::pin(async move {
            let sync = crate::provider::as_walk(
                &walk,
                crate::issues::sync_tab(
                    &*provider,
                    &cache,
                    &tab,
                    clock,
                    failures,
                    asked,
                    Some(&showing),
                ),
            );
            let result = match turn {
                Some(turn) => crate::provider::as_user_at(turn, sync).await,
                None => sync.await,
            };
            Done::IssuesSynced(cache.path().to_owned(), index, result)
        }))
    }

    /// A page of tab `index`'s walk is stored in `cache`: send the tab when
    /// that cache and tab are on screen. Never the old account's (second
    /// review of NEX-422): the rows come from the cache on screen. A
    /// failed read is logged; the whole read is sent when the walk ends.
    pub(super) async fn issue_page_stored(&self, cache: PathBuf, index: usize) -> bool {
        let Some((shown, _)) = self.shown.clone() else {
            return true;
        };
        if shown.path() != cache || self.issue_tabs.on != Some(index) {
            return true;
        }
        if self.is_triage(index) {
            return self.send_triage().await;
        }
        let Some(tab) = self.issue_tabs.tabs.get(index) else {
            return true;
        };
        let key = tab.key.clone();
        match shown.issue_rows(key.clone(), ISSUES_LIMIT).await {
            Ok(view) => {
                self.send(Update::IssueTab {
                    key,
                    view: Arc::new(view),
                })
                .await
            }
            Err(e) => {
                tracing::warn!("cannot read the issue tab to show it: {}", e.log_text());
                true
            }
        }
    }

    /// A tab's sync ended: send it as stored when it is on screen, and
    /// every tab's size; set when the tab on screen syncs again.
    pub(super) async fn issue_synced(
        &mut self,
        cache: PathBuf,
        index: usize,
        result: std::result::Result<Synced, Failure>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            // The old account's sync: `forget` dropped it already.
            return self.send_issue_syncing().await;
        }
        // The walk ended: its claim is the tab's schedule now.
        self.issue_claims.retain(|(tab, _)| *tab != index);
        let requeue = self.issue_tabs.finished(index, &result);
        let now = (self.clock)();
        let key = self.issue_tabs.tabs[index].key.clone();
        let poll = schedule::interval(self.presence())
            .map(|d| now + ms(schedule::jitter(d, self.jitter_unit)));
        let next = match &result {
            Ok(Synced::Stored(_)) => {
                self.issue_tabs.failures.remove(&key);
                poll
            }
            // A hold ends at its time; the sync tries then.
            Ok(Synced::Skipped(Skipped::Held(until))) => Some(*until),
            Ok(Synced::Skipped(Skipped::Claimed | Skipped::Budget)) => poll,
            Err(f) => {
                *self.issue_tabs.failures.entry(key).or_insert(0) += 1;
                // Only `r` tries again after a refused token.
                f.retry_in.and(poll)
            }
        };
        if self.issue_tabs.on == Some(index) {
            self.issue_tabs.next_ms = if requeue { None } else { next };
        }
        let sent = match self.issue_tabs.on {
            Some(on) if on == index => self.send_issue_tab(index).await,
            _ => self.send_issue_sizes().await,
        };
        sent && self.send_issue_syncing().await
    }

    /// Another account is on screen: send its stored tab, and sync the
    /// tab on screen when it is due.
    pub(super) async fn issues_reconnected(&mut self, same_account: bool) -> bool {
        if !same_account {
            // NEX-423: the old account's issue view reads no more.
            self.issue_view = None;
            self.issue_tabs.forget();
            self.triage.forget();
        }
        match self.issue_tabs.on {
            Some(on) => {
                self.issue_tabs.set_on(None);
                self.issue_tab_shown(on, false).await
            }
            None => true,
        }
    }
}

impl<P: Provider + Send + Sync> Session<P> {
    /// The issues view's preview of issue `id`, from the cache only.
    pub(super) async fn send_issue_preview(&self, id: gic_proto::IssueId) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        match cache.issue_preview(id.clone()).await {
            Ok(preview) => {
                self.send(Update::IssuePreview {
                    id,
                    preview: preview.map(Arc::new),
                })
                .await
            }
            Err(e) => {
                let message = super::logged("cannot read the issue to preview it", &e);
                self.send(Update::IssuePreviewFailed { id, message }).await
            }
        }
    }

    /// The issues PR `id` closes, as stored, for the PR view's Fixes line
    /// (NEX-422). A failed read is logged: the line then says nothing,
    /// which claims nothing.
    pub(super) async fn send_pr_fixes(
        &self,
        cache: &crate::cache::Cache,
        id: gic_proto::PrId,
        links: Option<crate::links::Links>,
    ) -> bool {
        match cache.issues_closed_by(id.clone(), links).await {
            Ok(issues) => {
                self.send(Update::PrFixes {
                    id,
                    issues: Arc::new(issues),
                })
                .await
            }
            Err(e) => {
                tracing::warn!("cannot read the issues a PR closes: {}", e.log_text());
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs() -> IssueTabs {
        IssueTabs::new(Tab::defaults())
    }

    fn skipped(why: Skipped) -> std::result::Result<Synced, Failure> {
        Ok(Synced::Skipped(why))
    }

    /// Review of NEX-422: a switch of accounts while a tab syncs. The new
    /// account's tab on screen queues and starts, though the old sync of
    /// the same index still runs.
    #[test]
    fn a_new_account_queues_its_tab_while_the_old_sync_runs() {
        let mut t = tabs();
        t.queue(0, Ask::Shown);
        assert_eq!(t.start().map(|(i, a, _)| (i, a)), Some((0, Ask::Shown)));
        t.forget();
        t.queue(0, Ask::Shown);
        assert!(t.wants_start(), "the new account's tab waits to start");
        assert_eq!(t.start().map(|(i, a, _)| (i, a)), Some((0, Ask::Shown)));
    }

    /// Review of NEX-422: an ask for the tab that syncs now is met by that
    /// sync: `r` queues no second walk, and a background sync the user
    /// starts to wait for goes before other background requests. When
    /// its own checks turned it away and the ask would pass them, it
    /// queues again.
    #[test]
    fn the_running_sync_meets_an_ask_for_its_tab() {
        let mut t = tabs();
        t.queue(0, Ask::Shown);
        let (_, _, walk) = t.start().unwrap();
        t.queue(0, Ask::Manual);
        assert!(!t.wants_start(), "no second walk for `r`");
        assert!(!t.finished(0, &Ok(Synced::Stored(Default::default()))));
        assert!(!t.wants_start());
        drop(walk);
        // A background sync of tab 1, which the user then looks at.
        t.queue(1, Ask::Background);
        let (_, _, walk) = t.start().unwrap();
        assert!(!walk.goes_first());
        let store = t.running.as_ref().unwrap().store.clone();
        assert!(!store.load(Ordering::Relaxed), "stored once, at its end");
        t.set_on(Some(1));
        t.queue(1, Ask::Shown);
        assert!(!t.wants_start());
        assert!(walk.goes_first(), "it goes first now");
        assert!(store.load(Ordering::Relaxed), "its pages show from now");
        // The budget turned it away; the user's ask skips the budget.
        assert!(t.finished(1, &skipped(Skipped::Budget)));
        assert_eq!(t.queue.front(), Some(&(1, Ask::Shown)));
        // Second review: once the view left, the ask of the tab on screen
        // is gone; `r` still holds.
        let mut t = tabs();
        t.set_on(Some(1));
        t.queue(1, Ask::Background);
        t.start().unwrap();
        t.queue(1, Ask::Shown);
        t.set_on(None);
        assert!(!t.finished(1, &skipped(Skipped::Budget)));
        assert!(!t.wants_start(), "no sync for a view that left");
        t.queue(1, Ask::Background);
        t.start().unwrap();
        t.queue(1, Ask::Manual);
        assert!(t.finished(1, &skipped(Skipped::Budget)));
        assert_eq!(t.queue.front(), Some(&(1, Ask::Manual)));
        // Another process held the slot: only `r` takes it.
        let mut t = tabs();
        t.queue(2, Ask::Background);
        t.start().unwrap();
        t.queue(2, Ask::Shown);
        assert!(!t.finished(2, &skipped(Skipped::Claimed)));
        t.queue(2, Ask::Background);
        t.start().unwrap();
        t.queue(2, Ask::Manual);
        assert!(t.finished(2, &skipped(Skipped::Claimed)));
        assert_eq!(t.queue.front(), Some(&(2, Ask::Manual)));
    }
}
