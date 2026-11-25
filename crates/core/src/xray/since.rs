//! The diff narrowed to what changed since my last review (NEX-299; doc
//! 41 P2.2, founder 2026-11-03: D6, `i` as in `:next`).
//!
//! The range runs from an older head to the head of the diff on screen.
//! The view picks the older head: the commit of my latest review on
//! GitHub, else the head of the diff I last opened (`seen::Looked`). The
//! range is read as the versions compare reads two versions (NEX-233),
//! so the base's work stays out:
//! - A plain push: GitHub's compare of the two heads, with its patches
//!   and counts (`own_change` of the older head and the newer one: the
//!   newer descends from the older, so that is the push alone).
//! - A rewritten history or a new base: the PR's own change at each head,
//!   against its own merge base, as a patch of patches per file
//!   (NEX-247). A file only the new base changed is left out.
//! - The older head is gone from GitHub (collected after a force push),
//!   or a head is in the base: not known. The view shows the whole PR.
//!
//! The compare is stored as the versions compare stores it; the patches
//! are not. Nothing here runs on the UI loop.

use std::time::Duration;

use crate::diff::order::Order;
use crate::diff::rows::{DiffRows, Inner, Row};
use crate::diff::{FileDiff, LineKind, PrDiff};
use crate::xray::compare::{
    Compare, CompareFile, How, Lines, OwnChange, OwnPair, Size, head_gone, is_oid, own_pairs,
};
use crate::xray::interdiff::{self, NoLines};
use crate::{Error, Result};

/// Why the change in a range cannot be told. The whole PR shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotKnown {
    /// The older head is gone from GitHub: a force push, and GitHub
    /// collected the old commits.
    ForcePush,
    /// A head is in the base (a merged PR): its merge base says nothing.
    InBase,
}

impl NotKnown {
    /// Why, in a few words.
    pub fn words(self) -> &'static str {
        match self {
            Self::ForcePush => "force push",
            Self::InBase => "a head is in the base",
        }
    }
}

/// What GitHub said came after my review (NEX-38), read for this range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pushes {
    /// Commits after the reviewed one. `None`: it is not among the PR's
    /// last 100 commits (a force push, or a long PR).
    pub commits: Option<u64>,
    pub force_pushes: u64,
}

/// What the range shows.
#[derive(Debug, Clone)]
pub enum Shown {
    /// The change as rows: GitHub's patches after a plain push, else a
    /// patch of patches per file.
    Rows {
        how: How,
        rows: std::sync::Arc<DiffRows>,
    },
    NotKnown(NotKnown),
}

/// The change from one head to another of a PR.
#[derive(Debug, Clone)]
pub struct Since {
    pub shown: Shown,
    /// `None`: no read of my review's changes for this range.
    pub pushes: Option<Pushes>,
}

/// The change from head `from` to head `to` of PR `id`, its files in
/// `order`. The compare comes from the cache, else from the host (and is
/// stored); the patches from the host.
pub async fn read<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &crate::cache::Cache,
    id: &ngt_proto::PrId,
    from: &str,
    to: &str,
    order: Order,
    clock: crate::session::Clock,
) -> Result<Since> {
    if !is_oid(from) || !is_oid(to) || from == to {
        return Err(Error::Internal("a range needs two object IDs".into()));
    }
    let pr = cache
        .get_pr(id.clone())
        .await?
        .ok_or_else(|| Error::NotFound {
            what: "the PR in the cache".into(),
        })?;
    // What GitHub said came after my review, for exactly this range.
    let since_review = pr
        .since_review
        .as_ref()
        .filter(|s| s.reviewed.commit_oid == from && s.head_oid == to);
    let pushes = since_review.map(|s| Pushes {
        commits: s.new_commits.as_ref().map(|c| c.len() as u64),
        force_pushes: s.force_pushes,
    });
    let not_known = |why| {
        Ok(Since {
            shown: Shown::NotKnown(why),
            pushes,
        })
    };
    // GitHub no longer has the reviewed commit: no compare can find it.
    if since_review.is_some_and(|s| !s.reviewed_found) {
        return not_known(NotKnown::ForcePush);
    }
    let compare = match cache
        .version_compare(id.clone(), from.to_owned(), to.to_owned())
        .await?
    {
        Some(c) => c,
        None => {
            let provider = connected(provider)?;
            crate::events::not_held(cache, clock).await?;
            match crate::xray::compare::read(provider, cache, id, from, to, clock).await {
                Ok(_) => {}
                Err(e) if head_gone(&e) => {
                    return not_known(NotKnown::ForcePush);
                }
                Err(e) => return Err(e),
            }
            cache
                .version_compare(id.clone(), from.to_owned(), to.to_owned())
                .await?
                .ok_or_else(|| Error::Internal("the compare was not stored".into()))?
        }
    };
    let started = clock();
    let how = compare.how;
    let rows = match how {
        How::BaseNotKnown => return not_known(NotKnown::InBase),
        // The newer head descends from the older: GitHub's compare of the
        // two is the push alone, with its patches and counts.
        How::Pushed => {
            crate::events::not_held(cache, clock).await?;
            let own = connected(provider)?
                .own_change(id.repo_db_id, from, to)
                .await?;
            let diff = pushed(&own, from, to, started);
            tokio::task::spawn_blocking(move || DiffRows::ordered(diff, order))
                .await
                .map_err(|e| Error::stopped("the diff worker", &e))?
        }
        How::Rewritten | How::NewBase => {
            let (Some(ma), Some(mb)) = (&compare.a_base, &compare.b_base) else {
                return Err(Error::Internal(
                    "a compare of two versions without their merge bases".into(),
                ));
            };
            let provider = connected(provider)?;
            crate::events::not_held(cache, clock).await?;
            let own_a = provider.own_change(id.repo_db_id, ma, from).await?;
            let own_b = provider.own_change(id.repo_db_id, mb, to).await?;
            tokio::task::spawn_blocking(move || {
                patches(
                    &compare,
                    &own_a,
                    &own_b,
                    started,
                    order,
                    crate::xray::version_diff::DIFF_DEADLINE,
                )
            })
            .await
            .map_err(|e| Error::stopped("the diff worker", &e))?
        }
    };
    Ok(Since {
        shown: Shown::Rows {
            how,
            rows: std::sync::Arc::new(rows),
        },
        pushes,
    })
}

fn connected<P>(provider: Option<&P>) -> Result<&P> {
    provider.ok_or_else(|| Error::Internal("not connected to the host".into()))
}

/// A plain push's files as a diff: GitHub's patches and counts. A cut
/// list says only that it is cut.
pub fn pushed(own: &OwnChange, from: &str, to: &str, fetched_at_ms: i64) -> PrDiff {
    let files: Vec<FileDiff> = own
        .files
        .iter()
        .map(|f| {
            let (additions, deletions) = match f.lines {
                Lines::Counted {
                    additions,
                    deletions,
                } => (additions, deletions),
                _ => (0, 0),
            };
            FileDiff {
                path: f.path.clone(),
                previous_path: f.previous_path.clone(),
                status: f.status.clone(),
                additions,
                deletions,
                patch: f.patch.clone(),
                blob_oid: None,
            }
        })
        .collect();
    let listed = files.len() as u64;
    PrDiff {
        head_oid: to.to_owned(),
        base_oid: from.to_owned(),
        base_ref: None,
        files,
        files_total: if own.complete { listed } else { listed + 1 },
        fetched_at_ms,
        blob_oids_known: false,
    }
}

/// After a rewrite or a new base: each of the PR's files as a patch of
/// patches of its own change at the two heads (`own_a`, `own_b`), in
/// `order`. Its counts are the lines the rows mark new and dropped.
pub fn patches(
    compare: &Compare,
    own_a: &OwnChange,
    own_b: &OwnChange,
    fetched_at_ms: i64,
    order: Order,
    deadline: Duration,
) -> DiffRows {
    let pairs = own_pairs(own_a, own_b);
    let mut files = Vec::new();
    let mut rows = Vec::new();
    for i in compare.pr_files() {
        let f = &compare.files[i];
        let (patch, size, file_rows) = file_patches(compare.how, f, &pairs, own_a, own_b, deadline);
        files.push(FileDiff {
            path: f.path.clone(),
            previous_path: f.previous_path.clone(),
            status: f.status.clone(),
            additions: size.additions,
            deletions: size.deletions,
            patch,
            blob_oid: None,
        });
        rows.push(file_rows);
    }
    let listed = files.len() as u64;
    let diff = PrDiff {
        head_oid: compare.b.clone(),
        base_oid: compare.a.clone(),
        base_ref: None,
        files,
        files_total: if compare.complete { listed } else { listed + 1 },
        fetched_at_ms,
        blob_oids_known: false,
    };
    DiffRows::ordered_rows(diff, rows, order)
}

/// One file's patch of patches: its text, the lines it marks new and
/// dropped, and its rows; or a note that says why it has no lines.
fn file_patches(
    how: How,
    f: &CompareFile,
    pairs: &[OwnPair<'_>],
    own_a: &OwnChange,
    own_b: &OwnChange,
    deadline: Duration,
) -> (Option<String>, Size, Vec<Row>) {
    let note = |n: String| (None, Size::default(), vec![Row::Note(n)]);
    if f.dir {
        return note("a whole directory: no line diff".to_owned());
    }
    if how == How::NewBase && f.from_base.is_none() && f.lines == Lines::NotCounted {
        return note(
            "base not checked for this path (a submodule, or a file that became a directory): no line diff"
                .to_owned(),
        );
    }
    let pair = pairs.iter().find(|p| p.path == f.path);
    let sides = interdiff::patch_of(own_a, pair.and_then(|p| p.a), "older").and_then(|(a, ..)| {
        interdiff::patch_of(own_b, pair.and_then(|p| p.b), "newer").map(|(b, ..)| (a, b))
    });
    let (a, b) = match sides {
        Ok(sides) => sides,
        Err(e) => return note(e.to_string()),
    };
    match interdiff::compared(&a, &b, deadline) {
        Ok(d) => {
            let rows = interdiff::rows_of(&d);
            let mut size = Size::default();
            for r in &rows {
                let Row::Line(l) = r else { continue };
                if matches!(l.inner, Some(Inner::Hunk | Inner::NoNewline)) {
                    continue;
                }
                match l.kind {
                    LineKind::Added => size.additions += 1,
                    LineKind::Removed => size.deletions += 1,
                    _ => {}
                }
            }
            (Some(d.text()), size, rows)
        }
        Err(NoLines { note: n, .. }) => note(n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::FileStatus;
    use crate::xray::compare::{CompareFile, OwnFile};

    fn own(path: &str, patch: &str) -> OwnFile {
        OwnFile {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            blob: None,
            lines: Lines::Counted {
                additions: 1,
                deletions: 1,
            },
            patch: Some(patch.into()),
        }
    }

    fn file(path: &str, from_base: Option<bool>) -> CompareFile {
        CompareFile {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            dir: false,
            a_blob: None,
            b_blob: None,
            lines: Lines::NotCounted,
            from_base,
        }
    }

    /// After a new base, only the PR's own files show, each as a patch of
    /// patches: the base's file stays out, and the counts are the lines
    /// the rows mark new and dropped.
    #[test]
    fn a_new_base_shows_the_prs_own_change_only() {
        let compare = Compare {
            a: "a".repeat(40),
            b: "b".repeat(40),
            base_oid: "c".repeat(40),
            a_base: Some("d".repeat(40)),
            b_base: Some("e".repeat(40)),
            how: How::NewBase,
            files: vec![file("base.rs", Some(true)), file("lib.rs", Some(false))],
            complete: true,
            own_complete: Some(true),
            fetched_at_ms: 0,
        };
        let own_a = OwnChange {
            files: vec![own("lib.rs", "@@ -1,2 +1,2 @@ fn x\n a\n-b\n+c")],
            complete: true,
        };
        let own_b = OwnChange {
            files: vec![own("lib.rs", "@@ -5,2 +5,2 @@ fn x\n a\n-b\n+d")],
            complete: true,
        };
        let rows = patches(
            &compare,
            &own_a,
            &own_b,
            7,
            Order::Path,
            Duration::from_secs(30),
        );
        let paths: Vec<&str> = rows.files().iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["lib.rs"], "the base's file stays out");
        let f = &rows.files()[0];
        assert_eq!((f.additions, f.deletions), (1, 1), "+d new, +c dropped");
        let lines: Vec<(LineKind, &str)> = rows
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Line(l) if l.kind != LineKind::Context => Some((l.kind, l.raw.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            [(LineKind::Removed, "+c"), (LineKind::Added, "+d")],
            "the moved hunk's numbers do not count: only the changed line"
        );
        assert_eq!(rows.diff.head_oid, "b".repeat(40));
        assert_eq!(rows.diff.base_oid, "a".repeat(40));
    }

    /// A plain push keeps GitHub's patches and counts; a binary keeps
    /// 0/0 and no patch; a cut list says it is cut.
    #[test]
    fn a_push_is_githubs_compare() {
        let mut png = own("logo.png", "");
        png.patch = None;
        png.lines = Lines::NotGiven;
        let list = OwnChange {
            files: vec![own("a.rs", "@@ -1 +1 @@\n-a\n+b"), png],
            complete: false,
        };
        let d = pushed(&list, &"a".repeat(40), &"b".repeat(40), 3);
        assert_eq!(d.files.len(), 2);
        assert_eq!((d.files[0].additions, d.files[0].deletions), (1, 1));
        assert_eq!(d.files[1].patch, None);
        assert_eq!((d.files[1].additions, d.files[1].deletions), (0, 0));
        assert!(!d.complete(), "a cut list");
        assert_eq!(d.base_oid, "a".repeat(40));
    }
}
