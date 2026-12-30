//! Activity by PR (NEX-314, part 2): the feed's events grouped by their
//! PR, so "what happened to each change?" has an answer. Events whose PR
//! is not known group by repo and ref. Built when the rows change, never
//! in a frame: the view keeps the groups.

use std::collections::HashMap;

use super::FeedRow;

/// What a group's events are about, by the repo's ID (a name can
/// change).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    /// A PR, by repo and number.
    Pr { repo_db_id: u64, number: u64 },
    /// A ref whose PR is not known (NEX-162: not "no PR").
    Ref { repo_db_id: u64, git_ref: String },
}

impl Key {
    fn of(r: &FeedRow) -> Self {
        match r.pr {
            Some(number) => Self::Pr {
                repo_db_id: r.event.repo_db_id,
                number,
            },
            None => Self::Ref {
                repo_db_id: r.event.repo_db_id,
                git_ref: r.event.git_ref.clone(),
            },
        }
    }
}

/// One PR's events in the feed, or one ref's whose PR is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub key: Key,
    /// The repo's name, as the newest event names it.
    pub repo: String,
    /// Its events, by place in the feed's rows, newest first.
    pub rows: Vec<usize>,
    /// Pushes, force pushes among them. A PR's landing by a push
    /// (`is_merge`) is a merge, not a push.
    pub pushes: u64,
    pub force_pushes: u64,
    /// Merges: of the PR, or every merge on a ref whose PR is not known.
    pub merges: u64,
    /// The newest merge's time, and whether a merge queue made it.
    pub merged: Option<(i64, bool)>,
    /// The newest event's time.
    pub newest_ms: i64,
    /// Who acted, newest first, each once, with the account's kind
    /// (NEX-376: known when any of its events knows it); `None`: an event
    /// with no actor.
    pub actors: Vec<(Option<String>, gic_proto::AuthorKind)>,
    /// The PR's title as stored (host text): a merge's when one has it,
    /// as the landed sync read it at the merge; else the newest row's.
    pub title: Option<String>,
    /// The PR's size from the newest row that has one, and whether it is
    /// a later head's (`FeedRow::pr_size_later`).
    pub size: Option<(crate::cache::Size, bool)>,
    /// The heads the PR's branch moved between in the window (`compare`
    /// reads the change between them). From all of the PR's rows on its
    /// branch, also those `/` hides: the compare holds every push between
    /// them. `None`: no PR, or no push to its branch names two heads.
    pub heads: Option<Heads>,
}

/// The heads before the first push to a PR's branch in the window and
/// after the last, and the pushes between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heads {
    pub first: String,
    pub last: String,
    pub pushes: u64,
    pub force_pushes: u64,
}

impl Group {
    /// The PR's number, when known.
    pub fn pr(&self) -> Option<u64> {
        match self.key {
            Key::Pr { number, .. } => Some(number),
            Key::Ref { .. } => None,
        }
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }
}

/// How many groups `rows[i]` for each `i` in `passing` make, without
/// building them.
pub fn count(rows: &[FeedRow], passing: impl IntoIterator<Item = usize>) -> usize {
    let mut keys = std::collections::HashSet::new();
    for r in passing.into_iter().filter_map(|i| rows.get(i)) {
        match r.pr {
            Some(n) => keys.insert((r.event.repo_db_id, Ok(n))),
            None => keys.insert((r.event.repo_db_id, Err(r.event.git_ref.as_str()))),
        };
    }
    keys.len()
}

/// A commit's ID that names a commit: hex, not all zeros.
fn head(oid: Option<&str>) -> Option<&str> {
    oid.filter(|o| crate::xray::compare::is_oid(o) && o.bytes().any(|b| b != b'0'))
}

/// A merge of the row's PR: GitHub's merge event, or a push of the PR to
/// its repo's default branch (merged by a push): a landing the landed
/// sync mapped, or one on the default branch it names before it mapped
/// it (a fast-forward linked by the PR's head), once the PR is stored as
/// merged. A push of an open PR's commit to main is not its merge.
/// A force push is never a merge: on the default branch it is mostly a
/// rollback, and it reached the branch without a PR (`LandedRow::no_pr`).
fn is_merge(r: &FeedRow) -> bool {
    match r.event.kind.as_str() {
        "pr_merge" | "merge_queue_merge" => true,
        "push" => {
            r.pr.is_some() && !r.pr_branch && (r.commits.is_some() || (r.on_default && r.pr_merged))
        }
        _ => false,
    }
}

/// Group `rows[i]` for each `i` in `passing` (newest first, as the feed
/// sends them) by PR, else by repo and ref. Groups come newest first, by
/// their newest event.
pub fn group(rows: &[FeedRow], passing: impl IntoIterator<Item = usize>) -> Vec<Group> {
    let mut at: HashMap<Key, usize> = HashMap::new();
    let mut out: Vec<Group> = Vec::new();
    for i in passing {
        let Some(r) = rows.get(i) else { continue };
        let key = Key::of(r);
        let g = *at.entry(key.clone()).or_insert_with(|| {
            out.push(Group {
                key,
                repo: r.repo.clone(),
                rows: Vec::new(),
                pushes: 0,
                force_pushes: 0,
                merges: 0,
                merged: None,
                newest_ms: r.event.occurred_at_ms,
                actors: Vec::new(),
                title: None,
                size: None,
                heads: None,
            });
            out.len() - 1
        });
        let g = &mut out[g];
        g.rows.push(i);
        g.newest_ms = g.newest_ms.max(r.event.occurred_at_ms);
        if is_merge(r) {
            g.merges += 1;
            if g.merged.is_none_or(|(at, _)| r.event.occurred_at_ms > at) {
                g.merged = Some((r.event.occurred_at_ms, r.event.kind == "merge_queue_merge"));
            }
            // The newest merge's title wins over a push's.
            if r.pr_title.is_some() && g.merges == 1 {
                g.title.clone_from(&r.pr_title);
            }
        } else {
            match r.event.kind.as_str() {
                "push" => g.pushes += 1,
                "force_push" => {
                    g.pushes += 1;
                    g.force_pushes += 1;
                }
                _ => {}
            }
        }
        let (login, kind) = (&r.event.actor_login, r.event.actor_kind);
        match g.actors.iter_mut().find(|(a, _)| a == login) {
            // An event stored before gic read kinds does not know it.
            Some((_, k)) if *k == gic_proto::AuthorKind::Unknown => *k = kind,
            Some(_) => {}
            None => g.actors.push((login.clone(), kind)),
        }
        if g.title.is_none() {
            g.title.clone_from(&r.pr_title);
        }
        if g.size.is_none() {
            g.size = r.pr.and(r.pr_size).map(|s| (s, r.pr_size_later));
        }
    }
    if out.iter().any(|g| g.pr().is_some()) {
        // Each PR's pushes to its branch among all rows, newest first.
        let mut branch: HashMap<Key, Vec<usize>> = HashMap::new();
        for (i, r) in rows.iter().enumerate() {
            if r.pr_branch && matches!(r.event.kind.as_str(), "push" | "force_push") {
                branch.entry(Key::of(r)).or_default().push(i);
            }
        }
        for g in &mut out {
            g.heads = branch.get(&g.key).and_then(|pushes| heads(rows, pushes));
        }
    }
    // The feed is newest first by host time; a late row can still be
    // older than a group's first one.
    out.sort_by_key(|g| std::cmp::Reverse(g.newest_ms));
    out
}

/// The heads a PR's branch moved between: the head before the oldest
/// push (its first head when it made the branch), and the head after the
/// newest. `pushes`: the PR's pushes to its branch, newest first.
fn heads(rows: &[FeedRow], pushes: &[usize]) -> Option<Heads> {
    let newest = &rows[*pushes.first()?].event;
    let oldest = &rows[*pushes.last()?].event;
    let last = head(newest.after_oid.as_deref())?;
    // A push that made the branch has no head before it: the compare
    // starts at the head it made, so it holds the pushes after it only.
    let (first, spanned) = match head(oldest.before_oid.as_deref()) {
        Some(before) => (before, pushes),
        None => (
            head(oldest.after_oid.as_deref())?,
            &pushes[..pushes.len() - 1],
        ),
    };
    let force_pushes = spanned
        .iter()
        .filter(|&&i| rows[i].event.kind == "force_push")
        .count() as u64;
    (first != last).then(|| Heads {
        first: first.to_owned(),
        last: last.to_owned(),
        pushes: spanned.len() as u64,
        force_pushes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventRecord;

    /// A row; a push with a PR is to the PR's own branch unless it is to
    /// trunk.
    fn row(i: u64, kind: &str, git_ref: &str, pr: Option<u64>, who: &str) -> FeedRow {
        FeedRow {
            event: EventRecord {
                key: format!("activity:{i}"),
                repo_db_id: 1,
                kind: kind.into(),
                git_ref: git_ref.into(),
                before_oid: Some(format!("{:040x}", i)),
                after_oid: Some(format!("{:040x}", i + 1)),
                actor_login: Some(who.into()),
                actor_db_id: Some(1),
                actor_kind: gic_proto::AuthorKind::Unknown,
                occurred_at: String::new(),
                occurred_at_ms: 1_000_000 - i as i64 * 1_000,
            },
            repo: "cli/cli".into(),
            seq: i as i64,
            new: false,
            pr,
            commits: None,
            pr_size: None,
            pr_size_later: false,
            pr_title: None,
            pr_branch: pr.is_some()
                && matches!(kind, "push" | "force_push")
                && git_ref != "refs/heads/trunk",
            on_default: false,
            pr_merged: false,
        }
    }

    fn heads(first: u64, last: u64, pushes: u64, force_pushes: u64) -> Option<Heads> {
        Some(Heads {
            first: format!("{first:040x}"),
            last: format!("{last:040x}"),
            pushes,
            force_pushes,
        })
    }

    /// NEX-376: each actor once, with its kind; an event stored before
    /// gic read kinds does not hide the kind another event of the same
    /// actor gives, and an actor no event types stays not known.
    #[test]
    fn a_group_keeps_each_actors_kind() {
        use gic_proto::AuthorKind::{Bot, Unknown, User};
        let mut rows = vec![
            row(1, "push", "refs/heads/fix", Some(7), "renovate[bot]"),
            row(2, "push", "refs/heads/fix", Some(7), "renovate[bot]"),
            row(3, "push", "refs/heads/fix", Some(7), "lena-s"),
            row(4, "push", "refs/heads/fix", Some(7), "old"),
        ];
        rows[1].event.actor_kind = Bot;
        rows[2].event.actor_kind = User;
        let groups = group(&rows, 0..rows.len());
        assert_eq!(
            groups[0].actors,
            [
                (Some("renovate[bot]".to_owned()), Bot),
                (Some("lena-s".to_owned()), User),
                (Some("old".to_owned()), Unknown),
            ]
        );
    }

    /// A PR's pushes, force pushes and merge are one group, newest first;
    /// a branch whose PR is not known is its own; the heads run from
    /// before the oldest push on the PR's branch to after the newest, and
    /// leave the merge on trunk out.
    #[test]
    fn events_group_by_pr_then_by_ref() {
        let mut rows = vec![
            row(1, "pr_merge", "refs/heads/trunk", Some(7), "lena-s"),
            row(2, "push", "refs/heads/fix", Some(7), "sam-k"),
            row(3, "push", "refs/heads/other", None, "jdoe"),
            row(4, "force_push", "refs/heads/fix", Some(7), "sam-k"),
            row(5, "push", "refs/heads/fix", Some(7), "sam-k"),
        ];
        rows[3].pr_title = Some("Fix the lock".into());
        rows[2].pr_size = Some(crate::cache::Size {
            additions: 1,
            deletions: 2,
            changed_files: 1,
        });
        let groups = group(&rows, 0..rows.len());
        assert_eq!(groups.len(), 2);
        assert_eq!(count(&rows, 0..rows.len()), 2);
        let pr = &groups[0];
        assert_eq!(pr.pr(), Some(7));
        assert_eq!(pr.rows, [0, 1, 3, 4]);
        assert_eq!((pr.pushes, pr.force_pushes, pr.merges), (3, 1, 1));
        assert_eq!(pr.merged, Some((999_000, false)));
        assert_eq!(pr.newest_ms, 999_000);
        let logins: Vec<_> = pr.actors.iter().map(|(a, _)| a.as_deref()).collect();
        assert_eq!(logins, [Some("lena-s"), Some("sam-k")]);
        assert_eq!(pr.title.as_deref(), Some("Fix the lock"));
        assert_eq!(pr.size, None, "a size only from a row with its PR");
        assert_eq!(pr.heads, heads(5, 3, 3, 1));
        let other = &groups[1];
        assert_eq!(
            other.key,
            Key::Ref {
                repo_db_id: 1,
                git_ref: "refs/heads/other".into()
            }
        );
        assert_eq!((other.pr(), other.repo()), (None, "cli/cli"));
    }

    /// Review of #477: `/` hides rows, not pushes from the compare. With
    /// only sam-k's pushes passing, the heads still run from before
    /// lena's older push to after her newer one, and say how many pushes
    /// they hold; the row counts what passes.
    #[test]
    fn heads_cover_every_push_to_the_branch() {
        let rows = vec![
            row(1, "push", "refs/heads/fix", Some(7), "lena-s"),
            row(2, "push", "refs/heads/fix", Some(7), "sam-k"),
            row(3, "force_push", "refs/heads/fix", Some(7), "sam-k"),
            row(4, "push", "refs/heads/fix", Some(7), "lena-s"),
        ];
        let sam = group(&rows, [1, 2]);
        assert_eq!((sam[0].pushes, sam[0].force_pushes), (2, 1));
        assert_eq!(sam[0].heads, heads(4, 2, 4, 1));
        // One passing push still compares the branch's whole window.
        assert_eq!(group(&rows, [0])[0].heads, heads(4, 2, 4, 1));
    }

    /// Review of #477: a push to the default branch that the landed sync
    /// linked to the PR is its merge, not a push, and no head.
    #[test]
    fn a_landing_push_is_a_merge() {
        let mut rows = vec![
            row(1, "push", "refs/heads/trunk", Some(7), "lena-s"),
            row(2, "push", "refs/heads/fix", Some(7), "sam-k"),
            row(5, "push", "refs/heads/fix", Some(7), "sam-k"),
        ];
        rows[0].commits = Some(2);
        rows[0].pr_title = Some("Fix the lock".into());
        rows[1].pr_title = Some("Fix the lock (old title)".into());
        let g = &group(&rows, 0..3)[0];
        assert_eq!((g.pushes, g.merges), (2, 1));
        assert_eq!(g.merged, Some((999_000, false)));
        assert_eq!(g.heads, heads(5, 3, 2, 0));
        assert_eq!(g.title.as_deref(), Some("Fix the lock"), "the merge's");
    }

    /// Review of #477: a fast-forward of the default branch to a merged
    /// PR's head, linked by that head before the landed sync mapped it,
    /// is the PR's merge: the landed sync names the default branch. A
    /// push of its commit to another branch is not.
    #[test]
    fn a_push_to_the_default_branch_is_a_merge() {
        let mut rows = vec![
            row(1, "push", "refs/heads/trunk", Some(7), "lena-s"),
            row(2, "push", "refs/heads/other", Some(7), "jdoe"),
            row(3, "push", "refs/heads/fix", Some(7), "sam-k"),
        ];
        rows[0].on_default = true;
        rows[0].pr_merged = true;
        rows[1].pr_merged = true;
        rows[1].pr_branch = false;
        let g = &group(&rows, 0..3)[0];
        assert_eq!((g.merges, g.pushes, g.force_pushes), (1, 2, 0));
        assert!(is_merge(&rows[0]));
        assert!(!is_merge(&rows[1]) && !is_merge(&rows[2]));
    }

    /// Second review of #477: most force pushes to the default branch are
    /// rollbacks. The landed sync links one by its tip to the merged PR
    /// that holds it, but it is no merge of that PR, also once mapped.
    #[test]
    fn a_force_push_to_the_default_branch_is_no_merge() {
        let mut rows = vec![
            row(1, "force_push", "refs/heads/trunk", Some(5), "lena-s"),
            row(2, "pr_merge", "refs/heads/trunk", Some(5), "sam-k"),
        ];
        rows[0].on_default = true;
        rows[0].pr_merged = true;
        let g = &group(&rows, 0..2)[0];
        assert!(!is_merge(&rows[0]));
        assert_eq!((g.merges, g.pushes, g.force_pushes), (1, 1, 1));
        assert_eq!(g.merged, Some((998_000, false)), "the real merge's time");
    }

    /// Second review of #477: a push of an open PR's commit straight to
    /// the default branch links the PR by its commit, but the PR is not
    /// merged: no merge until the PR is stored as merged or the landed
    /// sync maps the push.
    #[test]
    fn a_push_of_an_open_prs_commit_to_main_is_no_merge() {
        let mut rows = vec![row(1, "push", "refs/heads/trunk", Some(7), "lena-s")];
        rows[0].on_default = true;
        let g = &group(&rows, [0])[0];
        assert_eq!((g.merges, g.pushes, g.merged), (0, 1, None));
        rows[0].pr_merged = true;
        assert_eq!(group(&rows, [0])[0].merges, 1, "stored as merged");
        rows[0].pr_merged = false;
        rows[0].commits = Some(1);
        assert_eq!(group(&rows, [0])[0].merges, 1, "mapped by the landed sync");
    }

    /// Review of #477: a ref whose PR is not known (trunk) holds other
    /// people's merges: it counts them all, not only the first.
    #[test]
    fn a_ref_counts_every_merge() {
        let rows = vec![
            row(1, "pr_merge", "refs/heads/trunk", None, "lena-s"),
            row(2, "merge_queue_merge", "refs/heads/trunk", None, "sam-k"),
            row(3, "pr_merge", "refs/heads/trunk", None, "jdoe"),
            row(4, "push", "refs/heads/trunk", None, "jdoe"),
        ];
        let g = &group(&rows, 0..4)[0];
        assert_eq!((g.merges, g.pushes), (3, 1));
        assert_eq!(g.merged, Some((999_000, false)), "the newest");
        assert_eq!(g.heads, None, "no PR: nothing to compare");
    }

    /// Groups and their count key on the repo's ID, not its name: a
    /// renamed repo is one group.
    #[test]
    fn groups_key_on_the_repo_id() {
        let mut rows = vec![
            row(1, "push", "refs/heads/fix", Some(7), "sam-k"),
            row(2, "push", "refs/heads/fix", Some(7), "sam-k"),
        ];
        rows[1].repo = "cli/old-name".into();
        assert_eq!(group(&rows, 0..2).len(), 1);
        assert_eq!(count(&rows, 0..2), 1);
        rows[1].event.repo_db_id = 2;
        assert_eq!(group(&rows, 0..2).len(), 2);
        assert_eq!(count(&rows, 0..2), 2);
    }

    /// The `f` picker over groups counts each group once per value, and
    /// that count is the groups the term then keeps: each value's count
    /// equals the groups of the events the term passes.
    #[test]
    fn group_facets_count_what_the_term_keeps() {
        use crate::filter::{Facets, InGroup, Query};
        let rows = vec![
            row(1, "push", "refs/heads/fix", Some(7), "sam-k"),
            row(2, "push", "refs/heads/fix", Some(7), "sam-k"),
            row(3, "force_push", "refs/heads/fix", Some(7), "lena-s"),
            row(4, "push", "refs/heads/b", Some(8), "sam-k"),
            row(5, "pr_merge", "refs/heads/trunk", Some(9), "lena-s"),
            row(6, "push", "refs/heads/c", None, "jdoe"),
        ];
        let groups = group(&rows, 0..rows.len());
        let views: Vec<InGroup<'_>> = groups
            .iter()
            .map(|g| InGroup {
                group: g,
                rows: &rows,
            })
            .collect();
        let facets = Facets::for_rows(views.iter(), 0);
        let count = |field: &str, value: &str| {
            facets
                .fields()
                .find(|(f, _)| *f == field)
                .and_then(|(_, values)| values.iter().find(|(v, _)| v == value))
                .map_or(0, |(_, n)| *n)
        };
        // Every value a term can name, also those no group has.
        let terms = [
            ("kind", "push"),
            ("kind", "force-push"),
            ("kind", "merge"),
            ("kind", "new-branch"),
            ("actor", "sam-k"),
            ("actor", "lena-s"),
            ("actor", "jdoe"),
            ("pr", "7"),
            ("pr", "9"),
            ("ref", "fix"),
            ("repo", "cli/cli"),
        ];
        for (field, value) in terms {
            let q = Query::<FeedRow>::parse(&format!("{field}:{value}")).unwrap();
            let kept = group(&rows, (0..rows.len()).filter(|&i| q.matches(&rows[i], 0)));
            assert_eq!(count(field, value), kept.len(), "{field}:{value}");
        }
        // NEX-455: a group stays without a value when another event of it
        // passes: PR 7 keeps its pushes by sam-k without lena-s.
        for (field, values) in facets.side(true) {
            for (value, stay) in values {
                let q = Query::<FeedRow>::parse(&format!("-{field}:{value}")).unwrap();
                let kept = group(&rows, (0..rows.len()).filter(|&i| q.matches(&rows[i], 0)));
                assert_eq!(*stay, kept.len(), "-{field}:{value}");
            }
        }
        assert_eq!(count("actor", "sam-k"), 2);
        assert_eq!(count("kind", "force-push"), 1);
        assert_eq!(facets.stay("actor", "lena-s"), Some(3));
        // Each of these has a push by sam-k: hiding them still narrows.
        let both = views.iter().filter(|v| matches!(v.group.pr(), Some(7 | 8)));
        let both = Facets::for_rows(both, 0).narrowing("");
        assert_eq!(both.stay("actor", "sam-k"), Some(1));
    }

    /// A push that made the branch has no head before it: the first head
    /// is the one it made. One such push alone compares nothing.
    #[test]
    fn a_new_branch_starts_at_its_first_head() {
        let mut rows = vec![
            row(1, "push", "refs/heads/fix", Some(7), "sam-k"),
            row(2, "push", "refs/heads/fix", Some(7), "sam-k"),
        ];
        rows[1].event.before_oid = Some("0".repeat(40));
        let g = &group(&rows, 0..2)[0];
        // The compare spans the newer push only (review of #477).
        assert_eq!(g.heads, heads(3, 2, 1, 0));
        let only = vec![rows[1].clone()];
        assert_eq!(group(&only, [0])[0].heads, None);
    }
}
