//! One commit of a PR as a diff (NEX-258, F3 commit steps; founder
//! 2026-11-02): `C` in the diff walks the PR one commit at a time.
//!
//! The commits come from the stored list (`pr_commit_lists`), read again
//! when there is none or it is for another head. A commit's files and
//! their patches come from the cache when its list was stored with them
//! (step 55), else from the host, and are stored: a commit never changes
//! once made, so a stored patch is never stale. The rows are built as the
//! PR's diff builds its rows (`DiffRows::ordered`), off the UI loop.

use crate::diff::order::Order;
use crate::diff::rows::DiffRows;
use crate::diff::{FileDiff, PrDiff};
use crate::xray::{Commit, CommitFiles};
use crate::{Error, Result};

/// One commit of the PR, for the steps' header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub oid: String,
    /// Host text.
    pub headline: String,
    /// The GitHub login, else the git author's name; host text.
    pub author: Option<String>,
    pub at_ms: i64,
    /// More than one parent: a merge, often of the base (founder: labelled
    /// and skipped). `false` also when the parents are not known.
    pub merge: bool,
    pub additions: u64,
    pub deletions: u64,
    /// `None`: GitHub did not count them.
    pub files: Option<u64>,
}

impl Step {
    fn of(c: &Commit) -> Self {
        Self {
            oid: c.oid.clone(),
            headline: c.headline.clone(),
            author: c.author_login.clone().or_else(|| c.author_name.clone()),
            at_ms: c.authored_at_ms.unwrap_or(c.committed_at_ms),
            merge: c.facts.as_ref().is_some_and(|f| f.parent_count > 1),
            additions: c.additions,
            deletions: c.deletions,
            files: c.changed_files,
        }
    }
}

/// A commit's diff and where it is among the PR's commits.
#[derive(Debug, Clone)]
pub struct CommitDiff {
    /// Every commit of the PR, oldest first.
    pub steps: Vec<Step>,
    /// The place of the commit shown in `steps`.
    pub at: usize,
    /// The PR's commits as GitHub counts them: more than `steps` when it
    /// lists only the first 250.
    pub total: u64,
    pub rows: DiffRows,
}

/// The commit to show: `oid` when the list has it, else the first that is
/// not a merge, else the first.
pub fn pick(steps: &[Step], oid: Option<&str>) -> Option<usize> {
    if let Some(at) = oid.and_then(|o| steps.iter().position(|s| s.oid == o)) {
        return Some(at);
    }
    steps
        .iter()
        .position(|s| !s.merge)
        .or_else(|| (!steps.is_empty()).then_some(0))
}

/// A commit's files as a diff, its parent as the base. `total`: GitHub's
/// count of the commit's files, when known.
pub fn as_diff(oid: &str, parent: Option<&str>, files: &CommitFiles, total: Option<u64>) -> PrDiff {
    let listed = files.files.len() as u64;
    PrDiff {
        head_oid: oid.to_owned(),
        base_oid: parent.unwrap_or_default().to_owned(),
        base_ref: None,
        files: files
            .files
            .iter()
            .map(|f| FileDiff {
                path: f.path.clone(),
                previous_path: f.previous_path.clone(),
                status: f.status.clone(),
                additions: f.lines.map_or(0, |l| l.additions),
                deletions: f.lines.map_or(0, |l| l.deletions),
                patch: f.patch.clone(),
                blob_oid: None,
            })
            .collect(),
        // A cut list with no count from GitHub says only that it is cut.
        files_total: match total {
            Some(n) => n.max(listed),
            None if files.complete => listed,
            None => listed + 1,
        },
        fetched_at_ms: files.fetched_at_ms,
        blob_oids_known: false,
    }
}

/// Commit `oid` of PR `id` (`None`: the first that is not a merge), with
/// the PR's commits. Reads the host only for what the cache lacks, and
/// nothing while a stored rate limit holds (#659).
pub async fn read<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &crate::cache::Cache,
    id: &gic_proto::PrId,
    oid: Option<String>,
    order: Order,
    clock: crate::session::Clock,
) -> Result<CommitDiff> {
    let pr = cache
        .get_pr(id.clone())
        .await?
        .ok_or_else(|| Error::NotFound {
            what: "the PR in the cache".into(),
        })?;
    let head = pr
        .summary
        .details
        .as_ref()
        .and_then(|d| d.head_sha.as_deref());
    let base = pr.detail.as_ref().and_then(|d| d.seen_base());
    let mut stored = cache.xray(id.clone()).await?;
    // A list for an older head or base (NEX-382) is not the PR's now. A
    // list read after the detail names the newer base: it stays.
    let stale = stored.commits.as_ref().is_none_or(|l| l.older(head, base));
    if stale {
        let provider =
            provider.ok_or_else(|| Error::Internal("not connected to the host".into()))?;
        crate::events::not_held(cache, clock).await?;
        crate::xray::read_commits(provider, cache, id, &pr.node_id, clock).await?;
        stored = cache.xray(id.clone()).await?;
    }
    let list = stored.commits.ok_or_else(|| Error::NotFound {
        what: "the PR's commits".into(),
    })?;
    let steps: Vec<Step> = list.commits.iter().map(Step::of).collect();
    let at = pick(&steps, oid.as_deref()).ok_or_else(|| Error::NotFound {
        what: "a commit in the PR".into(),
    })?;
    let commit = &list.commits[at];
    // A merge's changes are mostly the base's (founder: labelled and
    // skipped): its files are not read, and the step says so.
    if steps[at].merge {
        let none = CommitFiles {
            files: Vec::new(),
            complete: true,
            fetched_at_ms: clock(),
            patches: true,
        };
        let parent = commit.facts.as_ref().and_then(|f| f.first_parent.clone());
        let rows = DiffRows::ordered(as_diff(&commit.oid, parent.as_deref(), &none, None), order);
        return Ok(CommitDiff {
            steps,
            at,
            total: list.total,
            rows,
        });
    }
    let files = match cache
        .commit_patches(id.repo_db_id, commit.oid.clone())
        .await?
    {
        Some(files) => files,
        None => {
            let provider =
                provider.ok_or_else(|| Error::Internal("not connected to the host".into()))?;
            crate::events::not_held(cache, clock).await?;
            let files = provider
                .commit_files(&pr.summary.pr_ref.full_name, &commit.oid, clock())
                .await?;
            cache
                .record_commit_files(id.repo_db_id, commit.oid.clone(), files.clone())
                .await?;
            files
        }
    };
    let parent = commit.facts.as_ref().and_then(|f| f.first_parent.clone());
    let diff = as_diff(&commit.oid, parent.as_deref(), &files, commit.changed_files);
    let rows = tokio::task::spawn_blocking(move || DiffRows::ordered(diff, order))
        .await
        .map_err(|e| Error::stopped("the diff worker", &e))?;
    Ok(CommitDiff {
        steps,
        at,
        total: list.total,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xray::{CommitFile, LineCounts};

    fn step(oid: &str, merge: bool) -> Step {
        Step {
            oid: oid.into(),
            headline: oid.into(),
            author: None,
            at_ms: 0,
            merge,
            additions: 1,
            deletions: 0,
            files: Some(1),
        }
    }

    /// The asked commit when the list has it; else the first that is not
    /// a merge; a list of merges only starts at its first.
    #[test]
    fn the_commit_to_show() {
        let steps = [step("m", true), step("a", false), step("b", false)];
        assert_eq!(pick(&steps, Some("b")), Some(2));
        assert_eq!(pick(&steps, Some("gone")), Some(1));
        assert_eq!(pick(&steps, None), Some(1));
        assert_eq!(pick(&[step("m", true)], None), Some(0));
        assert_eq!(pick(&[], None), None);
    }

    /// A commit's files become a diff with their patches; a file GitHub
    /// counted none for keeps 0/0 and no patch. A cut list with no count
    /// says it is cut.
    #[test]
    fn a_commits_files_as_a_diff() {
        let files = CommitFiles {
            files: vec![
                CommitFile {
                    path: "a.rs".into(),
                    previous_path: None,
                    status: crate::diff::FileStatus::Modified,
                    lines: Some(LineCounts {
                        additions: 1,
                        deletions: 1,
                    }),
                    patch: Some("@@ -1 +1 @@\n-a\n+b".into()),
                },
                CommitFile {
                    path: "logo.png".into(),
                    previous_path: None,
                    status: crate::diff::FileStatus::Added,
                    lines: None,
                    patch: None,
                },
            ],
            complete: false,
            fetched_at_ms: 7,
            patches: true,
        };
        let d = as_diff(&"c".repeat(40), Some(&"p".repeat(40)), &files, None);
        assert_eq!(d.files.len(), 2);
        assert_eq!(d.files[0].patch.as_deref(), Some("@@ -1 +1 @@\n-a\n+b"));
        assert_eq!((d.files[1].additions, d.files[1].deletions), (0, 0));
        assert!(!d.complete(), "a cut list");
        assert_eq!(d.base_oid, "p".repeat(40));
        assert!(as_diff("c", None, &files, Some(9)).files_total == 9);
    }
}
