//! The Triage tab in the session (NEX-424): the queue as stored, the
//! viewer's decisions (staged, taken back, snoozed), the saved replies,
//! and the send (ADR 0019's three steps for a batch). The tab's sync
//! runs as an issue tab's (`issue_tabs`): on screen, on `r`, on the poll.

use std::sync::Arc;

use super::{Done, Pending, Session, Update};
use crate::provider::Provider;
use crate::triage::TriageConfig;

/// The Triage tab's state in the session.
#[derive(Debug, Default)]
pub(super) struct Triage {
    pub(super) config: TriageConfig,
    /// The viewer's saved replies on GitHub, read once a session (per
    /// cache).
    replies: Option<(std::path::PathBuf, Vec<(String, String)>)>,
    /// The last prepared batch and its plans, for the account it was
    /// read for: only it may be sent (ADR 0019).
    pub(super) prepared: Option<(
        Arc<crate::triage::Batch>,
        Vec<crate::triage::send::Plan>,
        std::path::PathBuf,
    )>,
}

impl Triage {
    pub(super) fn new(config: TriageConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    /// Another account: nothing of the old one's holds.
    pub(super) fn forget(&mut self) {
        self.replies = None;
        self.prepared = None;
    }
}

impl<P: Provider + Send + Sync> Session<P> {
    /// Whether tab `index` of the issues view is the Triage tab.
    pub(super) fn is_triage(&self, index: usize) -> bool {
        self.issue_tabs
            .tabs
            .get(index)
            .is_some_and(|t| t.key == crate::triage::TAB_KEY)
    }

    /// Send the Triage tab as stored. A failed read sends why; the view
    /// keeps what it shows.
    pub(super) async fn send_triage(&self) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        let now = (self.clock)();
        let config = self.triage.config.clone();
        let queue = async {
            let (repos, unknown) = crate::triage::shown_repos(&cache, &config, now).await?;
            cache
                .triage_queue(crate::cache::QueueAsk {
                    repos,
                    unknown,
                    config,
                    viewer: Some(cache.login().to_owned()),
                    now_ms: now,
                })
                .await
        }
        .await;
        match queue {
            Ok(q) => self.send(Update::TriageQueue(Arc::new(q))).await,
            Err(e) => {
                let message = super::logged("cannot read the triage queue", &e);
                self.send(Update::TriageFailed(message)).await
            }
        }
    }

    /// Stage a decision on issues: in the cache only.
    pub(super) async fn triage_stage(&mut self, items: Vec<crate::triage::Stage>) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        // A new decision makes an earlier prepared batch stale.
        self.triage.prepared = None;
        let now = (self.clock)();
        let items: Vec<_> = (items.into_iter())
            .map(|s| crate::triage::Stage {
                writes: crate::triage::ordered(s.writes),
                ..s
            })
            .collect();
        match cache.stage_decisions(items.clone(), now).await {
            Ok(replaced) => {
                let done = (items.into_iter().zip(replaced))
                    .map(|(s, before)| crate::triage::StagedNow {
                        id: s.id,
                        before,
                        seen_updated: s.seen_updated,
                        writes: s.writes,
                    })
                    .collect();
                self.send(Update::TriageStaged(done)).await && self.send_triage().await
            }
            Err(e) => {
                let message = super::logged("cannot stage the decision", &e);
                self.send(Update::TriageStaged(Vec::new())).await
                    && self.send(Update::TriageFailed(message)).await
                    && self.send_triage().await
            }
        }
    }

    /// Take back staged decisions, and restore the ones they replaced.
    pub(super) async fn triage_unstage(
        &mut self,
        items: Vec<(gic_proto::IssueId, Option<crate::triage::Staged>)>,
    ) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        self.triage.prepared = None;
        if let Err(e) = cache.unstage_triage(items).await {
            let message = super::logged("cannot take back the decision", &e);
            return self.send(Update::TriageFailed(message)).await && self.send_triage().await;
        }
        self.send_triage().await
    }

    /// Snooze issues, each at its activity.
    pub(super) async fn triage_snooze(
        &self,
        items: Vec<(gic_proto::IssueId, i64, String)>,
    ) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        let now = (self.clock)();
        for (id, until, activity) in items {
            if let Err(e) = cache.snooze_triage(id, Some((until, activity)), now).await {
                let message = super::logged("cannot store the snooze", &e);
                return self.send(Update::TriageFailed(message)).await && self.send_triage().await;
            }
        }
        self.send_triage().await
    }

    /// "Needs info" was sent on an issue.
    pub(super) async fn triage_asked(&self, id: gic_proto::IssueId) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        if let Err(e) = cache.record_triage_ask(id, (self.clock)()).await {
            tracing::warn!("cannot store the ask: {}", e.log_text());
        }
        true
    }

    /// The saved replies: the config's, and the viewer's on GitHub, read
    /// once per account. A failed read, or one that a stored rate limit
    /// holds, sends the config's and why; the next ask reads again.
    pub(super) async fn triage_replies(&mut self) -> bool {
        let path = self.shown.as_ref().map(|(c, _)| c.path().to_owned());
        let cached = self
            .triage
            .replies
            .as_ref()
            .filter(|(p, _)| Some(p) == path.as_ref())
            .map(|(_, r)| r.clone());
        let (github, error) = match (cached, self.provider.clone()) {
            (Some(r), _) => (r, None),
            (None, Some(provider)) => {
                let read = async {
                    // A stored rate limit holds (#740): the config's only.
                    if let Some((cache, _)) = &self.shown {
                        crate::events::not_held(cache, self.clock).await?;
                    }
                    crate::provider::as_user(provider.saved_replies()).await
                };
                match read.await {
                    Ok(r) => {
                        if let Some(p) = path {
                            self.triage.replies = Some((p, r.clone()));
                        }
                        (r, None)
                    }
                    Err(e) => {
                        tracing::warn!(
                            code = e.code().as_str(),
                            "cannot read the saved replies: {}",
                            e.log_text()
                        );
                        (Vec::new(), Some(e.to_string()))
                    }
                }
            }
            (None, None) => (Vec::new(), Some("not connected to the host".into())),
        };
        let replies = crate::triage::replies(&self.triage.config, &github);
        self.send(Update::TriageReplies {
            replies: Arc::new(replies),
            error,
        })
        .await
    }

    /// `w`: read every staged issue again and plan its writes (ADR
    /// 0019's prepare step), in the user lane. Nothing is sent. `only`:
    /// the issue view's issue alone; the other decisions stay staged,
    /// not read.
    pub(super) async fn triage_prepare<'a>(
        &mut self,
        only: Option<gic_proto::IssueId>,
    ) -> std::result::Result<Pending<'a, P>, Box<Update>>
    where
        P: 'a,
    {
        let refused = |m: String| Box::new(Update::TriageRefused(m));
        let (Some(provider), Some((cache, _))) = (self.provider.clone(), self.shown.clone()) else {
            return Err(refused(
                "not connected to the host; nothing was sent".into(),
            ));
        };
        self.triage.prepared = None;
        let staged = match cache.triage_staged().await {
            Ok(mut s) => {
                if let Some(id) = &only {
                    s.retain(|d| d.issue == *id);
                }
                if s.is_empty() {
                    return Err(refused("nothing is staged".into()));
                }
                s
            }
            Err(e) => {
                return Err(refused(super::logged(
                    "cannot read the staged decisions",
                    &e,
                )));
            }
        };
        // Each repo's "needs info" label, from its stored facts.
        let mut needs_info = std::collections::HashMap::new();
        for s in &staged {
            let id = s.issue.repo_db_id;
            if needs_info.contains_key(&id) {
                continue;
            }
            let label = match cache.triage_repo(id, self.triage.config.clone()).await {
                Ok(Some(repo)) => {
                    crate::triage::Rules::of(&self.triage.config, &repo, None).needs_info
                }
                _ => None,
            };
            needs_info.insert(id, label);
        }
        let clock = self.clock;
        Ok(Box::pin(crate::provider::as_user(async move {
            let path = cache.path().to_owned();
            let result =
                crate::triage::send::prepare(&*provider, &cache, staged, &needs_info, clock).await;
            Done::TriagePrepared(path, result)
        })))
    }

    /// The prepare step's answer: show the batch, and keep its plans.
    pub(super) async fn triage_prepared(
        &mut self,
        cache: std::path::PathBuf,
        result: crate::Result<crate::triage::send::Prepared>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        match result {
            Ok(p) => {
                let batch = Arc::new(p.batch);
                self.triage.prepared = Some((batch.clone(), p.plans, cache));
                self.send(Update::TriagePrepared(batch)).await && self.send_triage().await
            }
            Err(e) => {
                let message = if e.code() == crate::ErrorCode::Usage {
                    e.to_string()
                } else {
                    super::logged("cannot prepare the triage send", &e)
                };
                let message = format!("{message}; nothing was sent");
                let message = self.said_with_token(message, &e);
                self.send(Update::TriageRefused(message)).await
            }
        }
    }

    /// `y`: send the prepared batch once, one write at a time, without
    /// the held issues. Only the batch this session prepared for this
    /// account is sent (ADR 0019).
    pub(super) fn triage_send<'a>(
        &mut self,
        batch: Arc<crate::triage::Batch>,
        held: Vec<gic_proto::IssueId>,
    ) -> std::result::Result<Pending<'a, P>, Box<Update>>
    where
        P: 'a,
    {
        let prepared = self.triage.prepared.take();
        let (provider, cache, plans) = match (self.provider.clone(), self.shown.clone(), prepared) {
            (Some(p), Some((cache, _)), Some((b, plans, path)))
                if *b == *batch && path == cache.path() =>
            {
                (p, cache, plans)
            }
            _ => {
                return Err(Box::new(Update::TriageRefused(
                    "the batch was not prepared for this account; nothing was sent".into(),
                )));
            }
        };
        let clock = self.clock;
        let updates = self.updates.clone();
        Ok(Box::pin(crate::provider::as_user(async move {
            let path = cache.path().to_owned();
            // Each issue as it is sent; a full queue skips one: the end
            // comes whole.
            let progress = |sent: &crate::triage::Sent| {
                let _ = updates.try_send(Update::TriageSent(Arc::new(sent.clone())));
            };
            let sent =
                crate::triage::send::send(&*provider, &cache, &plans, &held, clock, &progress)
                    .await;
            Done::TriageSent(path, sent)
        })))
    }

    /// The batch was sent: say what happened, show the queue, and sync
    /// the tab so its rows say what GitHub says now.
    pub(super) async fn triage_sent(
        &mut self,
        cache: std::path::PathBuf,
        sent: crate::triage::Sent,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true;
        }
        let mut sent = sent;
        if let Some(why) = &mut sent.stopped
            && sent.token_refused
            && self.reread_token()
        {
            why.push_str(&format!(" ({}: try again)", super::TOKEN_READ_AGAIN));
        }
        let told = self.send(Update::TriageSent(Arc::new(sent))).await && self.send_triage().await;
        if let Some(index) = (0..self.issue_tabs.tabs.len()).find(|i| self.is_triage(*i)) {
            self.issue_tabs.queue(index, super::issue_tabs::Ask::Shown);
        }
        told
    }
}
