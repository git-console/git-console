//! The session's state files (the view choices, the history, the feeds'
//! looks, the seen file, the snoozes), saved and read off the loop
//! (#788, #815). A save flushes the file and its folder to the disk: 9 to
//! 17 ms at the median,
//! and 0.7 s, up to 2.3 s, while the disk is busy (report 75). The loop
//! awaited each one, so a PR opened right after `p` or Esc waited for them.

use tokio::sync::{mpsc, oneshot};

use super::Update;
use crate::Result;

type Job = Box<dyn FnOnce() + Send>;

/// One queue of jobs on the blocking pool, run one after another in the
/// order they came: two saves of a file lose no change, and a read sees
/// every save before it.
#[derive(Clone)]
pub(super) struct StateFiles {
    jobs: mpsc::UnboundedSender<Job>,
    /// Where a failed save says so.
    updates: mpsc::Sender<Update>,
}

/// Ends when the `StateFiles` is dropped and every job it queued has run.
pub(super) type Saved = tokio::task::JoinHandle<()>;

impl StateFiles {
    pub(super) fn start(updates: mpsc::Sender<Update>) -> (Self, Saved) {
        let (jobs, mut rx) = mpsc::unbounded_channel::<Job>();
        let saved = tokio::spawn(async move {
            while let Some(job) = rx.recv().await {
                let _ = tokio::task::spawn_blocking(job).await;
            }
        });
        (Self { jobs, updates }, saved)
    }

    /// Save, and do not wait. A failure is logged, and the status line
    /// says it (`Update::NotSaved`): `cannot save {what}`.
    pub(super) fn save(
        &self,
        what: &'static str,
        job: impl FnOnce() -> Result<()> + Send + 'static,
    ) {
        let updates = self.updates.clone();
        let _ = self.jobs.send(Box::new(move || {
            if let Err(e) = job() {
                tracing::warn!("cannot save {what}: {}", e.log_text());
                // On the blocking pool: it may wait for the front-end.
                let message = format!("cannot save {what}: {e}");
                let _ = updates.blocking_send(Update::NotSaved { message });
            }
        }));
    }

    /// Run `job` after the jobs before it, and do not wait. It reports
    /// its own failure.
    pub(super) fn run(&self, job: impl FnOnce() + Send + 'static) {
        let _ = self.jobs.send(Box::new(job));
    }

    /// Read after the saves before it. The read is in the queue when this
    /// returns; the future only waits for it.
    pub(super) fn read<T: Default + Send + Sync + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = T> + Send + Sync + 'static {
        let (reply, answer) = oneshot::channel();
        let _ = self.jobs.send(Box::new(move || {
            let _ = reply.send(job());
        }));
        async move { answer.await.unwrap_or_default() }
    }
}
