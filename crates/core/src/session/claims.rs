//! This process's claims on the shared sync schedule (ADR 0015), written
//! beside the session loop (NEX-188). A claim is a write, and a write can
//! wait behind a long one: 29 to 47 ms behind a section's store, 0.5 to
//! 2.3 s behind the daily prune. The loop answers keys meanwhile.

use std::convert::Infallible;
use std::sync::Mutex;

use super::{Clock, RENEW_BEFORE_MS, lock, ms, schedule};
use crate::Result;
use crate::cache::Cache;

/// The slot a claim is for.
enum Slot {
    /// A section's sync, by its key.
    Section(String),
    /// The world sync.
    Events,
}

/// A claim this process makes, or made, on one slot. The sync that runs
/// under it and the session hold it: the sync renews it, and the session
/// gives it back when it quits.
pub(super) struct Claim {
    cache: Cache,
    slot: Slot,
    /// The ends the stored slot can hold while it is ours: none before
    /// the claim is asked and once it is lost, two while a write that
    /// moves it runs. Each write changes the slot only if it holds one of
    /// them, so a claim another process took since stays.
    ends: Mutex<Vec<i64>>,
}

impl Claim {
    pub(super) fn section(cache: Cache, key: String) -> Self {
        Self::new(cache, Slot::Section(key))
    }

    pub(super) fn events(cache: Cache) -> Self {
        Self::new(cache, Slot::Events)
    }

    fn new(cache: Cache, slot: Slot) -> Self {
        Self {
            cache,
            slot,
            ends: Mutex::default(),
        }
    }

    pub(super) fn cache(&self) -> &Cache {
        &self.cache
    }

    /// When it ends; `None` while it is not this process's.
    pub(super) fn end(&self) -> Option<i64> {
        lock(&self.ends).last().copied()
    }

    /// Ask for the slot until `until`. `force`: the user asked, so another
    /// process's claim does not hold it. Returns whether it is ours.
    pub(super) async fn take(&self, now: i64, until: i64, force: bool) -> Result<bool> {
        // Before the write: a quit while it waits gives it back.
        *lock(&self.ends) = vec![until];
        let won = match &self.slot {
            Slot::Section(key) => self.cache.claim_sync(key.clone(), now, until, force).await,
            Slot::Events => self.cache.claim_events(now, until, force).await,
        };
        if !matches!(won, Ok(true)) {
            lock(&self.ends).clear();
        }
        won
    }

    /// Run `sync` under this claim, renewed before it runs out, so another
    /// process does not start the same walk half way (NEX-149). A claim
    /// that cannot be renewed (an `r` elsewhere took it) is used no more;
    /// the sync goes on. When it ends, the claim goes back to `first`, so
    /// the schedule stays as it was.
    pub(super) async fn hold<T>(
        &self,
        first: i64,
        clock: Clock,
        sync: impl Future<Output = T>,
    ) -> T {
        let renewing = async {
            while let Some(end) = self.end() {
                let wait = (end - RENEW_BEFORE_MS - clock()).max(0) as u64;
                tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                self.move_to(clock() + ms(schedule::FOCUSED)).await;
            }
            std::future::pending::<Infallible>().await
        };
        let done = tokio::select! {
            biased;
            done = sync => done,
            never = renewing => match never {},
        };
        self.move_to(first).await;
        done
    }

    /// Move the claim's end to `at`, if the slot still holds this claim.
    async fn move_to(&self, at: i64) {
        // A renewal dropped when its sync ended can still be in the
        // writer's queue, before this write: either end can be stored.
        let from = {
            let mut ends = lock(&self.ends);
            let from = ends.clone();
            if from == [at] {
                return;
            }
            ends.push(at);
            from
        };
        for end in from {
            let moved = match &self.slot {
                Slot::Section(key) => self.cache.move_sync_claim(key.clone(), end, at).await,
                Slot::Events => self.cache.move_events_claim(end, at).await,
            };
            match moved {
                Ok(true) => {
                    *lock(&self.ends) = vec![at];
                    return;
                }
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!("cannot move the sync claim: {}", e.log_text());
                    break;
                }
            }
        }
        lock(&self.ends).clear();
    }

    /// Give the slot back (NEX-96), also while a write of this claim
    /// waits: that write is before this one in the writer's queue.
    pub(super) async fn give_back(&self) {
        let ends = std::mem::take(&mut *lock(&self.ends));
        for end in ends {
            let given = match &self.slot {
                Slot::Section(key) => self.cache.release_sync(key.clone(), end).await,
                Slot::Events => self.cache.release_events(end).await,
            };
            if let Err(e) = given {
                tracing::warn!("cannot give back the sync claim: {}", e.log_text());
            }
        }
    }
}
