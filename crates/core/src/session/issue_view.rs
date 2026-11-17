//! The issue view in the session (NEX-423): the issue on screen, its
//! cache read, and its reads from the host. A read is the CLI's `issue
//! show --sync` read (`issue_records::read_issue`: the body, comments
//! and timeline) and then what the issue names (`read_related`), never a
//! second path. It runs when the view opens and the cache does not hold
//! the issue or its stored detail is older than a focused poll, on `r`,
//! and each poll while the view stays on screen (none once the user is
//! gone). A failed read keeps every stored fact: the view says why and
//! how old they are.
//!
//! The view names its issue as it was asked (`IssueTarget`): a stable
//! ID, or `owner/repo#n` from a PR's closing links or the `:` bar, which
//! the cache may not hold yet. Every answer names that target.

use std::path::PathBuf;
use std::sync::Arc;

use super::{Done, Pending, Session, Update, ms, schedule};
use crate::grammar::IssueTarget;
use crate::provider::Provider;

/// The issue on screen and when it reads next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OnScreen {
    target: IssueTarget,
    /// The issue the target names in the cache; `None`: not stored yet.
    id: Option<ngt_proto::IssueId>,
    /// The next host read; `None`: none waits (the user is gone, or only
    /// `r` tries again).
    next_ms: Option<i64>,
    /// The user waits for the next read (an open, `r`).
    by_user: bool,
}

impl<P: Provider + Send + Sync> Session<P> {
    /// The stored issue `target` names; `None`: not in the cache, or the
    /// cache could not say (logged).
    async fn issue_of(&self, target: &IssueTarget) -> Option<ngt_proto::IssueId> {
        let (cache, _) = self.shown.clone()?;
        match target {
            IssueTarget::Id(id) => Some(id.clone()),
            IssueTarget::Ref {
                full_name, number, ..
            } => match cache.find_issue(full_name.clone(), *number).await {
                Ok(id) => id,
                Err(e) => {
                    tracing::warn!("cannot find the issue in the cache: {}", e.log_text());
                    None
                }
            },
        }
    }

    /// The issue view shows `target`: send it as stored and its last
    /// visit, and read it from the host when `refresh`, when the cache
    /// does not hold it, or when its detail is old. `running`: a read of
    /// it runs now, and meets the ask.
    pub(super) async fn open_issue(
        &mut self,
        target: IssueTarget,
        refresh: bool,
        running: bool,
    ) -> bool {
        let now = (self.clock)();
        let id = self.issue_of(&target).await;
        let Some(stored) = self.send_issue_page(&target, id.as_ref()).await else {
            return false;
        };
        let mut alive = true;
        if let Some(id) = &id {
            // Read the visit after the stored issue, in order, as `Open`
            // does for a PR (NEX-315): a `LeftIssue` sent before is in it.
            let opened = self
                .seen_entry_of(id.to_string())
                .await
                .and_then(|e| e.opened);
            let left = self.left_count;
            alive = self
                .send(Update::IssueOpened {
                    target: target.clone(),
                    opened,
                    left,
                })
                .await;
        }
        // The Triage tab's queue as stored: the view's triage keys act on
        // this issue when the queue lists it (NEX-424).
        alive = alive && self.send_triage().await;
        let fresh = stored.is_some_and(|at| now - at < ms(schedule::FOCUSED));

        let next_ms = if (refresh || !fresh) && !running {
            Some(now)
        } else {
            self.issue_view
                .as_ref()
                .filter(|o| o.target == target)
                .and_then(|o| o.next_ms)
                .or_else(|| stored.map(|at| at + ms(schedule::FOCUSED)))
        };
        self.issue_view = Some(OnScreen {
            target,
            id,
            next_ms,
            by_user: refresh || !fresh,
        });
        alive
    }

    /// Send the issue `target` names as stored (`id`: its row; `None`:
    /// not in the cache). Returns `None` when the session ends, else when
    /// its stored detail was read (`Some(None)`: never).
    async fn send_issue_page(
        &self,
        target: &IssueTarget,
        id: Option<&ngt_proto::IssueId>,
    ) -> Option<Option<i64>> {
        let Some((cache, _)) = self.shown.clone() else {
            return Some(None);
        };
        let page = match id {
            Some(id) => {
                cache
                    .issue_page(id.clone(), self.triage.config.clone())
                    .await
            }
            None => Ok(None),
        };
        match page {
            Ok(page) => {
                let at = page
                    .as_ref()
                    .and_then(|p| p.detail.as_ref())
                    .map(|d| d.fetched_at_ms);
                self.send(Update::IssuePage {
                    target: target.clone(),
                    page: page.map(Arc::new),
                })
                .await
                .then_some(at)
            }
            Err(e) => {
                let message = super::logged("cannot read the issue to show it", &e);
                self.send(Update::IssueRead {
                    target: target.clone(),
                    reading: false,
                    failed: Some(message),
                })
                .await
                .then_some(None)
            }
        }
    }

    /// The issue view of `target` left: its reads stop. Returns whether
    /// it was the one on screen. The view names its issue as it opened
    /// it, so a ref the cache never held stops too.
    pub(super) fn left_issue(&mut self, target: &IssueTarget) -> bool {
        let shown = self
            .issue_view
            .as_ref()
            .is_some_and(|o| o.target == *target);
        if shown {
            self.issue_view = None;
        }
        shown
    }

    /// When the issue on screen reads next.
    pub(super) fn issue_view_wake_ms(&self) -> Option<i64> {
        self.issue_view.as_ref().and_then(|o| o.next_ms)
    }

    /// Start the read of the issue on screen when it is due and the
    /// session can read the host: the user lane for an open or `r`, the
    /// background for the poll, which keeps the GraphQL budget's reserve.
    pub(super) async fn start_issue_read<'a>(
        &mut self,
    ) -> Option<(Pending<'a, P>, IssueTarget, PathBuf)>
    where
        P: 'a,
    {
        let now = (self.clock)();
        let on = self.issue_view.as_ref()?;
        if on.next_ms.is_none_or(|at| at > now) || self.blocked {
            return None;
        }
        let provider = self.provider.clone()?;
        let (cache, _) = self.shown.clone()?;
        let by_user = on.by_user;
        if !by_user
            && provider
                .graphql_budget()
                .is_some_and(|b| !b.allows_background(now))
        {
            return None;
        }
        let target = on.target.clone();
        if let Some(on) = self.issue_view.as_mut() {
            on.next_ms = None;
            on.by_user = false;
        }
        self.send(Update::IssueRead {
            target: target.clone(),
            reading: true,
            failed: None,
        })
        .await;
        let clock = self.clock;
        let path = cache.path().to_owned();
        let asked = target.clone();
        let read = async move {
            let result =
                match crate::issue_records::read_issue(&*provider, &cache, &asked, clock).await {
                    Err(e) => Err((e, false)),
                    Ok(()) => {
                        let id = match &asked {
                            IssueTarget::Id(id) => Ok(Some(id.clone())),
                            IssueTarget::Ref {
                                full_name, number, ..
                            } => cache.find_issue(full_name.clone(), *number).await,
                        };
                        match id {
                            Err(e) => Err((e, true)),
                            Ok(None) => Ok(()),
                            Ok(Some(id)) => {
                                crate::issue_records::read_related(&*provider, &cache, &id, clock)
                                    .await
                                    .map(|_| ())
                                    .map_err(|e| (e, true))
                            }
                        }
                    }
                };
            Done::IssueRead(cache.path().to_owned(), asked, result)
        };
        let read: Pending<'a, P> = if by_user {
            let turn = crate::provider::next_turn();
            Box::pin(crate::provider::as_user_at(turn, read))
        } else {
            Box::pin(read)
        };
        Some((read, target, path))
    }

    /// A read of `target` ended: send it as stored when the view still
    /// shows it on this cache, and when it reads next.
    pub(super) async fn issue_read_done(
        &mut self,
        cache: PathBuf,
        target: IssueTarget,
        result: std::result::Result<(), (crate::Error, bool)>,
    ) -> bool {
        let on_screen = self.issue_view.as_ref().is_some_and(|o| o.target == target)
            && self.shown.as_ref().is_some_and(|(c, _)| c.path() == cache);
        // The detail stored, its links not: the view says which part.
        let failed = match &result {
            Ok(()) => None,
            Err((e, false)) => Some(super::logged("cannot read the issue from the host", e)),
            Err((e, true)) => Some(format!(
                "sub-issues and blockers not read: {}",
                super::logged("cannot read the issue's links from the host", e)
            )),
        };
        if !on_screen {
            return true;
        }
        let poll = schedule::interval(self.presence())
            .map(|d| (self.clock)() + ms(schedule::jitter(d, self.jitter_unit)));
        let id = self.issue_of(&target).await;
        let first = self
            .issue_view
            .as_ref()
            .is_some_and(|o| o.id.is_none() && id.is_some());
        if let Some(on) = self.issue_view.as_mut() {
            on.id = id.clone();
            on.next_ms = match &result {
                // Only `r` tries again after a refused token or a missing
                // issue; a host error waits for the poll.
                Err((crate::Error::Auth { .. } | crate::Error::NotFound { .. }, false)) => None,
                _ => poll,
            };
        }
        let mut alive = self.send_issue_page(&target, id.as_ref()).await.is_some();
        // Stored now for the first time: its visit, as on an open.
        if first && let Some(id) = &id {
            let opened = self
                .seen_entry_of(id.to_string())
                .await
                .and_then(|e| e.opened);
            let left = self.left_count;
            alive = alive
                && self
                    .send(Update::IssueOpened {
                        target: target.clone(),
                        opened,
                        left,
                    })
                    .await;
        }
        // The Triage tab's queue as stored now: a decision staged in the
        // view keeps the issue's newest update, not the one from before
        // this read, which would hold it as changed (review of #611).
        let stored = matches!(result, Ok(()) | Err((_, true)));
        alive = alive && (!stored || self.send_triage().await);
        alive
            && self
                .send(Update::IssueRead {
                    target,
                    reading: false,
                    failed,
                })
                .await
    }
}
