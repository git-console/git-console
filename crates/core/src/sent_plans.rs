//! The plans that commands sent (#1021). GitHub has no idempotency key,
//! and a PR comment does not move the PR's head, so its plan would stay
//! valid after the send: an agent that tries again after a lost answer
//! would post the comment twice. Each account has one small file with the
//! plans sent in the last 30 days. A plan goes into it before its write
//! goes out, so a crash or a second process cannot send it again.
//!
//! The same write can still be sent again on purpose: its next dry run
//! has a new plan ID (`<plan>.2`) and says when the write was sent
//! before. A comment can change its own plan: it moves an issue's update
//! time, and joins a pending review. So a write that posts a text is also
//! known by its own hash ([`Key::text`]). The file holds plan IDs,
//! hashes, times and outcomes: no text.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gic_proto::AccountId;
use serde::{Deserialize, Serialize};

use crate::{Error, Result, paths, time};

/// How long a sent plan is remembered, and how many are at most.
const KEEP_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const KEEP: usize = 1000;

/// What is known of the last send of a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Known {
    /// GitHub said it was done.
    Sent,
    /// It went out, and no answer came: it may have happened.
    Unknown,
}

impl Known {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Unknown => "unknown",
        }
    }
}

/// The earlier sends of one write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Before {
    pub times: u32,
    pub at_ms: i64,
    pub outcome: Known,
}

impl Before {
    /// The line a dry run shows, so nobody sends the write twice by
    /// accident.
    pub fn line(&self, now_ms: i64) -> String {
        let when = time::ago(now_ms, self.at_ms);
        match self.outcome {
            Known::Sent => format!("SENT BEFORE: gic sent this same write {when}"),
            Known::Unknown => format!(
                "SENT BEFORE: gic sent this same write {when} and got no answer; it may have \
                 happened: look on GitHub before you send it again"
            ),
        }
    }
}

type Stored = BTreeMap<String, Before>;

/// The plan ID of a write that was sent `before`: `base` the first time,
/// then `base.2`, `base.3`.
pub fn id(base: &str, before: Option<&Before>) -> String {
    match before {
        None => base.to_owned(),
        Some(b) => format!("{base}.{}", b.times.saturating_add(1)),
    }
}

/// The names a write is known by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// Its plan ID: it changes with the PR or the issue.
    pub plan: String,
    /// The account, the target and the text, for a write that posts one:
    /// the same whatever happened to the PR or the issue.
    pub text: Option<String>,
}

impl Key {
    fn names(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.plan).chain(&self.text)
    }
}

/// The name of a write that posts a text, from the parts that say what
/// goes where.
pub fn text_key(parts: &[&str]) -> String {
    format!("t1.{:016x}", crate::plan::fnv(parts))
}

/// What is known of the earlier sends of a [`Key`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Earlier {
    pub plan: Option<Before>,
    text: Option<Before>,
}

impl Earlier {
    /// The last send of the same write, for the dry run to show.
    pub fn send(&self) -> Option<Before> {
        self.text.or(self.plan)
    }
}

/// A plan on its way out; [`SentPlans::end`] says how it went. Each name
/// of the write, with what the file said before.
#[derive(Debug)]
#[must_use]
pub struct Ticket {
    names: Vec<(String, Option<Before>)>,
}

/// One account's file of sent plans.
#[derive(Debug, Clone)]
pub struct SentPlans {
    path: PathBuf,
}

impl SentPlans {
    pub fn new(state_dir: &Path, account: &AccountId) -> Self {
        Self {
            path: state_dir
                .join("sent-plans")
                .join(format!("{}.json", paths::account_name(account))),
        }
    }

    /// The earlier sends of the write `key`.
    pub async fn before(&self, key: &Key) -> Result<Earlier> {
        let (path, key) = (self.path.clone(), key.clone());
        blocking(move || {
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Earlier::default()),
                Err(e) => return Err(Error::io(format!("cannot read {}", path.display()), e)),
            };
            // A file that does not parse is moved aside by the next send.
            let stored: Stored = serde_json::from_str(&text).unwrap_or_default();
            Ok(Earlier {
                plan: stored.get(&key.plan).copied(),
                text: key.text.and_then(|t| stored.get(&t).copied()),
            })
        })
        .await
    }

    /// Check the plan the user confirmed against the write as it is now,
    /// and store it as sent, before anything goes out. `check` compares
    /// two plan IDs. An error means that nothing was sent.
    pub async fn begin(
        &self,
        given: &str,
        key: &Key,
        before: Option<Before>,
        check: fn(&str, &str) -> Result<()>,
        now_ms: i64,
    ) -> Result<Ticket> {
        let (path, key, given) = (self.path.clone(), key.clone(), given.to_owned());
        blocking(move || {
            paths::locked(&path, || {
                let mut stored: Stored = paths::read_to_change(&path, "sent plans")?;
                // First, as the write itself can have changed the plan.
                let sent = |(plan, b): &(&String, &Before)| is_earlier(&given, plan, b.times);
                if let Some((_, b)) = stored.iter().find(sent) {
                    return Err(sent_already(b, now_ms));
                }
                check(&given, &id(&key.plan, before.as_ref()))?;
                let found = stored.get(&key.plan).copied();
                // Another process sent it since `before` was read.
                if let Some(b) = found
                    && found != before
                {
                    return Err(sent_already(&b, now_ms));
                }
                let names = key.names().map(|name| {
                    let old = stored.get(name).copied();
                    let new = Before {
                        times: old.map_or(1, |b| b.times.saturating_add(1)),
                        at_ms: now_ms,
                        outcome: Known::Unknown,
                    };
                    stored.insert(name.clone(), new);
                    (name.clone(), old)
                });
                let names = names.collect();
                forget_old(&mut stored, now_ms);
                save(&path, &stored)?;
                Ok(Ticket { names })
            })
        })
        .await
        .map_err(|e| match e {
            Error::Io { context, source } => Error::Io {
                context: format!("nothing was sent: {context}"),
                source,
            },
            e => e,
        })
    }

    /// Store how the send went. `None`: GitHub refused it, so it did not
    /// happen and the plan can go again. A failure here is logged only:
    /// the plan then stays as `unknown`, and is never sent again.
    pub async fn end(&self, ticket: Ticket, known: Option<Known>) {
        let path = self.path.clone();
        let stored = blocking(move || {
            paths::locked(&path, || {
                let mut stored: Stored = paths::read_to_change(&path, "sent plans")?;
                for (name, before) in ticket.names {
                    match (known, before) {
                        (Some(outcome), _) => {
                            if let Some(b) = stored.get_mut(&name) {
                                b.outcome = outcome;
                            }
                        }
                        (None, Some(before)) => {
                            stored.insert(name, before);
                        }
                        (None, None) => {
                            stored.remove(&name);
                        }
                    }
                }
                save(&path, &stored)
            })
        })
        .await;
        if let Err(e) = stored {
            tracing::warn!(error = %e.log_text(), "how a sent plan went was not stored");
        }
    }
}

/// `given` is this write's plan from before one of its `times` sends.
fn is_earlier(given: &str, base: &str, times: u32) -> bool {
    match given.strip_prefix(base) {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix('.')
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| n <= times),
        None => false,
    }
}

fn sent_already(before: &Before, now_ms: i64) -> Error {
    let when = time::ago(now_ms, before.at_ms);
    Error::PlanStale(match before.outcome {
        Known::Sent => {
            format!("this plan was sent already, {when}; it was not sent again")
        }
        Known::Unknown => format!(
            "this plan was sent already, {when}, and no answer came: it may have happened, so \
             look on GitHub first; it was not sent again"
        ),
    })
}

fn forget_old(stored: &mut Stored, now_ms: i64) {
    stored.retain(|_, b| now_ms.saturating_sub(b.at_ms) < KEEP_MS);
    if stored.len() > KEEP {
        let mut times: Vec<i64> = stored.values().map(|b| b.at_ms).collect();
        times.sort_unstable();
        let oldest = times[times.len() - KEEP];
        stored.retain(|_, b| b.at_ms >= oldest);
    }
}

fn save(path: &Path, stored: &Stored) -> Result<()> {
    let text = serde_json::to_string(stored)
        .map_err(|e| Error::Internal(format!("the sent plans do not serialize: {e}")))?;
    paths::write_private(path, &text)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Error::Internal(format!("the sent plans' worker stopped: {e}")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ErrorCode, plan};

    fn plans(name: &str) -> SentPlans {
        let dir = std::env::temp_dir().join(format!("gic-sent-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let me = AccountId {
            host: gic_proto::Host::github_com(),
            user_db_id: 7,
        };
        SentPlans::new(&dir, &me)
    }

    const BASE: &str = "p1.0123456789ab.0123456789abcdef";

    fn key() -> Key {
        Key {
            plan: BASE.into(),
            text: Some("t1.0".into()),
        }
    }

    /// A comment changes the plan of the write that posted it. The old
    /// plan still says that it was sent, and a new dry run says so too.
    #[tokio::test]
    async fn a_write_that_changed_its_own_plan_is_known() {
        let sent = plans("moved");
        let t = sent
            .begin(BASE, &key(), None, plan::check, 1000)
            .await
            .unwrap();
        sent.end(t, Some(Known::Unknown)).await;
        let moved = Key {
            plan: "p1.0123456789ab.ffffffffffffffff".into(),
            ..key()
        };
        let before = sent.before(&moved).await.unwrap();
        assert_eq!(before.plan, None);
        assert_eq!(before.send().unwrap().outcome, Known::Unknown);
        let err = sent
            .begin(BASE, &moved, None, plan::check, 2000)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("no answer came"), "{err}");
        // On purpose, from its own dry run, it goes out, and GitHub's
        // refusal brings the older send back.
        let t = sent
            .begin(&moved.plan, &moved, None, plan::check, 3000)
            .await
            .unwrap();
        sent.end(t, None).await;
        assert_eq!(sent.before(&moved).await.unwrap(), before);
    }

    /// #1021: a plan goes out once. The next dry run of the same write
    /// has another ID, which goes out once too.
    #[tokio::test]
    async fn a_plan_goes_out_once() {
        let sent = plans("once");
        assert_eq!(sent.before(&key()).await.unwrap(), Earlier::default());
        assert_eq!(id(BASE, None), BASE);
        let t = sent
            .begin(BASE, &key(), None, plan::check, 1000)
            .await
            .unwrap();
        // Also while its answer is not here yet, or never comes.
        let b = sent.before(&key()).await.unwrap().plan.unwrap();
        assert_eq!((b.times, b.outcome), (1, Known::Unknown));
        let err = sent
            .begin(BASE, &key(), Some(b), plan::check, 2000)
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::PlanStale);
        assert!(err.to_string().contains("no answer came"), "{err}");
        sent.end(t, Some(Known::Sent)).await;

        let b = sent.before(&key()).await.unwrap().plan.unwrap();
        assert_eq!((b.times, b.outcome), (1, Known::Sent));
        let err = sent
            .begin(BASE, &key(), Some(b), plan::check, 2000)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("sent already"), "{err}");

        let again = id(BASE, Some(&b));
        assert_eq!(again, format!("{BASE}.2"));
        let t = sent
            .begin(&again, &key(), Some(b), plan::check, 3000)
            .await
            .unwrap();
        sent.end(t, Some(Known::Sent)).await;
        let b = sent.before(&key()).await.unwrap().plan.unwrap();
        assert_eq!((b.times, b.at_ms), (2, 3000));
        for old in [BASE, again.as_str()] {
            let err = sent
                .begin(old, &key(), Some(b), plan::check, 4000)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("sent already"), "{old}: {err}");
        }
        // An ID that no dry run gave is a stale plan, not a sent one.
        let err = sent
            .begin(&format!("{BASE}.9"), &key(), Some(b), plan::check, 4000)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("changed"), "{err}");
    }

    /// A write that GitHub refused did not happen: its plan stays good.
    #[tokio::test]
    async fn a_refused_write_can_go_again() {
        let sent = plans("refused");
        for _ in 0..2 {
            let t = sent
                .begin(BASE, &key(), None, plan::check, 5)
                .await
                .unwrap();
            sent.end(t, None).await;
            assert_eq!(sent.before(&key()).await.unwrap(), Earlier::default());
        }
        let t = sent
            .begin(BASE, &key(), None, plan::check, 5)
            .await
            .unwrap();
        sent.end(t, Some(Known::Sent)).await;
        let first = sent.before(&key()).await.unwrap().plan;
        let t = sent
            .begin(&id(BASE, first.as_ref()), &key(), first, plan::check, 9)
            .await
            .unwrap();
        sent.end(t, None).await;
        assert_eq!(sent.before(&key()).await.unwrap().plan, first);
    }

    /// Two processes that confirm one plan at once: both read "not sent
    /// before", and one of them sends.
    #[tokio::test]
    async fn of_two_at_once_one_sends() {
        let sent = plans("two");
        let key = key();
        let (a, b) = tokio::join!(
            sent.begin(BASE, &key, None, plan::check, 5),
            sent.begin(BASE, &key, None, plan::check, 5),
        );
        assert!(a.is_ok() != b.is_ok(), "{a:?} {b:?}");
    }

    /// With no place to store the plan, nothing goes out.
    #[tokio::test]
    async fn no_file_means_no_send() {
        let sent = plans("no-file");
        let dir = sent.path.parent().unwrap();
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::fs::write(dir, "a file where the folder goes").unwrap();
        let err = sent
            .begin(BASE, &key(), None, plan::check, 5)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("nothing was sent"), "{err}");
    }

    #[test]
    fn old_plans_are_forgotten() {
        let b = |at_ms| Before {
            times: 1,
            at_ms,
            outcome: Known::Sent,
        };
        let now = KEEP_MS + 5000;
        let mut stored: Stored = (0..KEEP as i64 + 10)
            .map(|n| (format!("p{n}"), b(now - n)))
            .collect();
        stored.insert("old".into(), b(4000));
        forget_old(&mut stored, now);
        assert_eq!(stored.len(), KEEP);
        assert!(stored.contains_key("p0") && !stored.contains_key("old"));
    }
}
