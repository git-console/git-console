//! The first release that holds a merged PR which Landed does not hold
//! (#42): one that merged more than 30 days ago, or in a repo that is not
//! synced. Landed names the release of each landing it holds; this asks
//! the host for one PR, when the user opens it or runs `pr status --sync`.
//!
//! GitHub has no field for it. The read takes the releases published after
//! the merge and asks, for 25 of them in one query, whether each one holds
//! the merge commit. Ancestry decides, never a date or a version: a
//! release from an older branch comes later and does not hold the change.
//! cli/cli#15001, cli/cli#9000 (2024) and kubernetes/kubernetes#125000
//! took 3 to 4 points and 2 to 4 s (2027-01-02).
//!
//! A release keeps the commits it holds, so an answer that names one is
//! final. Every other answer is asked again after `FRESH_MS`.

use crate::landed::{Tag, TagSource, is_prerelease, moving_name};
use crate::provider::Provider;
use crate::{Error, Result};
use gic_proto::PrId;

/// An answer with no release is asked again after this, as often as
/// Landed reads a repo's releases.
pub const FRESH_MS: i64 = crate::landed::TAGS_EVERY.as_millis() as i64;

/// Releases count from a day before the merge: a git tag's time is its
/// commit's, and a merge made on a laptop is older than its push.
const MARGIN_MS: i64 = 24 * 3_600_000;

/// Releases asked in one query: 1 point, 1 to 3 s.
const PER_QUERY: usize = 25;

/// Queries at most. No release among the first 100 after the merge: not
/// known, never "not released".
const QUERIES: usize = 4;

/// A release by its tag (host text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    /// When it was published. `None`: a git tag, which has no such time.
    pub at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The first stable release that holds the merge commit. `pre`: the
    /// repo has only ever published prereleases, and it is the first of
    /// them (#904).
    Released { release: Named, pre: bool },
    /// The default branch or a prerelease holds it, and no stable release
    /// does.
    NotYet,
    /// The repo has no release and no tag.
    NoReleases,
    /// The host cannot tell, or not in the requests this read may use.
    NotKnown,
}

impl Answer {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Released { .. } => "released",
            Self::NotYet => "not_yet",
            Self::NoReleases => "no_releases",
            Self::NotKnown => "not_known",
        }
    }
}

/// What the last read of a PR's first release said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstRelease {
    pub answer: Answer,
    /// The first prerelease that holds it, before any stable release: a
    /// stop on the way (#904). Never beside `pre`.
    pub prerelease: Option<Named>,
    /// When the read started.
    pub read_at_ms: i64,
}

impl FirstRelease {
    /// It needs no new read at `now_ms`.
    fn holds(&self, now_ms: i64) -> bool {
        matches!(self.answer, Answer::Released { .. })
            || (0..FRESH_MS).contains(&(now_ms - self.read_at_ms))
    }
}

/// A merged PR with no landing in the cache, as the read asks for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub id: PrId,
    pub repo_node_id: String,
    pub merge_oid: String,
    pub merged_at_ms: i64,
    /// The last answer for this merge commit.
    pub stored: Option<FirstRelease>,
}

impl Target {
    pub fn due(&self, now_ms: i64) -> bool {
        !self.stored.as_ref().is_some_and(|f| f.holds(now_ms))
    }
}

/// Which of the tags asked hold a commit, and whether the default branch
/// does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holders {
    /// `None`: the repo has no default branch.
    pub default_branch: Option<bool>,
    /// In the order asked. `None`: the tag is gone.
    pub tags: Vec<Option<bool>>,
}

/// Ask the host and store the answer. A read that fails stores nothing:
/// the answer before it stays.
pub async fn read<P: Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    target: &Target,
    clock: crate::session::Clock,
) -> Result<()> {
    let read_at_ms = clock();
    let (answer, prerelease) = ask(provider, target).await?;
    tracing::info!(
        answer = answer.as_str(),
        "first release of a merged PR read"
    );
    let first = FirstRelease {
        answer,
        prerelease,
        read_at_ms,
    };
    cache
        .record_first_release(target.id.clone(), target.merge_oid.clone(), first)
        .await
}

/// `read` for `pr status --sync`, when it is due. Nothing while a stored
/// rate limit holds the account; a limit it meets is stored for every
/// process. A host error is logged and does not fail the command, whose
/// record then says that the release is not known.
pub async fn read_for_command<P: Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    id: PrId,
    clock: crate::session::Clock,
) -> Result<()> {
    let Some(target) = cache.first_release_target(id).await? else {
        return Ok(());
    };
    if !target.due(clock()) {
        tracing::info!("first release: the stored answer holds");
        return Ok(());
    }
    if crate::events::rate_limit_held(cache, clock)
        .await?
        .is_some()
    {
        tracing::info!("first release not read: a rate limit holds the account");
        return Ok(());
    }
    match read(provider, cache, &target, clock).await {
        Err(e) if e.code() == crate::ErrorCode::Cache => Err(e),
        Err(e) => {
            tracing::warn!("first release not read: {}", e.log_text());
            crate::events::hold_rate_limit(cache, &e, clock).await;
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

async fn ask<P: Provider>(provider: &P, t: &Target) -> Result<(Answer, Option<Named>)> {
    let from = t.merged_at_ms - MARGIN_MS;
    let list = provider.releases_from(&t.repo_node_id, from).await?;
    if list.source == TagSource::None {
        return Ok((Answer::NoReleases, None));
    }
    // Cut before the merge: an older release can hold it too.
    if list.complete_from_ms > t.merged_at_ms {
        return Ok((Answer::NotKnown, None));
    }
    let mut after: Vec<&Tag> = (list.tags.iter())
        .filter(|tag| tag.at_ms >= from && !moving_name(&tag.name))
        .collect();
    after.sort_by(|a, b| (a.at_ms, &a.name).cmp(&(b.at_ms, &b.name)));
    let named = |tag: &Tag| Named {
        name: tag.name.clone(),
        at_ms: (list.source == TagSource::Releases).then_some(tag.at_ms),
    };
    let mut on_default = None;
    let mut gone = false;
    let mut pre: Option<&Tag> = None;
    // With no release after the merge, one query still says whether the
    // default branch holds it.
    let mut asked = 0;
    for _ in 0..QUERIES {
        let batch = &after[asked..after.len().min(asked + PER_QUERY)];
        let names: Vec<String> = batch.iter().map(|tag| tag.name.clone()).collect();
        let holders = provider
            .holders(&t.repo_node_id, &t.merge_oid, &names)
            .await?;
        if holders.tags.len() != batch.len() {
            return Err(Error::Internal("an answer for other tags".into()));
        }
        on_default = holders.default_branch;
        for (tag, held) in batch.iter().zip(holders.tags) {
            match held {
                None => gone = true,
                Some(false) => {}
                Some(true) if is_prerelease(tag) => pre = pre.or(Some(tag)),
                Some(true) => {
                    let release = named(tag);
                    return Ok((
                        Answer::Released {
                            release,
                            pre: false,
                        },
                        pre.map(named),
                    ));
                }
            }
        }
        asked += batch.len();
        if asked == after.len() {
            break;
        }
    }
    if let Some(first) = pre {
        let stable = |t: &Tag| !is_prerelease(t) && !moving_name(&t.name);
        let only = if list.whole || list.tags.iter().any(stable) {
            list.only_prereleases()
        } else {
            // Only the whole list says that the repo publishes nothing else.
            let whole = provider.releases_from(&t.repo_node_id, i64::MIN).await?;
            whole.only_prereleases()
        };
        if only {
            let release = named(first);
            return Ok((Answer::Released { release, pre: true }, None));
        }
    }
    // A repo that stopped making releases ships by plain tags (#1016),
    // and a merge commit on another branch says nothing of its change: a
    // squash of the branch makes a new commit.
    let all = asked == after.len() && !gone;
    let bare = list.bare.as_ref().is_some_and(|b| b.at_ms >= from);
    let landed = pre.is_some() || on_default == Some(true);
    Ok(match all && !bare && landed {
        true => (Answer::NotYet, pre.map(named)),
        false => (Answer::NotKnown, None),
    })
}
