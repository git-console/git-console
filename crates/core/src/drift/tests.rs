use super::*;

const MB: &str = "29a5d066d98b58d948d285ba22390a5f849f5938";
const TIP: &str = "5f4effd579500175af844241eb179e756190f1e7";
/// When the read ran.
const AT: i64 = 10 * DAY_MS;

fn facts(base: &str, mb_at: Option<i64>) -> Facts {
    Facts {
        head_oid: "44927e567a0b359bba9467368ccb97da4a9d7ddb".into(),
        base_ref: base.into(),
        read: MergeBase {
            default_branch: "main".into(),
            tip_oid: TIP.into(),
            tip_at_ms: Some(AT - 100),
            merge_base_oid: MB.into(),
            merge_base_at_ms: mb_at,
            host_commits: 197,
        },
        fetched_at_ms: AT,
    }
}

fn pr(number: u64, merged_at_ms: i64, merge: Option<&str>, shared: &[&str], cut: bool) -> StoredPr {
    StoredPr {
        number,
        title: format!("PR {number}"),
        author: Some("a".into()),
        author_kind: gic_proto::AuthorKind::User,
        merged_at_ms,
        merge_oid: merge.map(str::to_owned),
        cut,
        shared: shared.iter().map(|s| (*s).to_owned()).collect(),
    }
}

const OWN: Own = Own {
    known: true,
    complete: true,
};

fn numbers(prs: &Prs) -> Vec<u64> {
    prs.checked.iter().map(|p| p.number).collect()
}

/// bors and merge queues make a merge commit before it lands. The merge
/// base's own PR merged at 300 though its commit is from 100: #2 landed
/// before it (at 200) and is under the merge base, not since. The tip's
/// own PR merged after the tip's commit time and counts. A merge after
/// the tip's PR is not under the tip.
#[test]
fn prs_count_from_the_merge_of_the_merge_base_to_the_merge_of_the_tip() {
    let f = facts("main", Some(100));
    let stored = vec![
        pr(1, 300, Some(MB), &[], false),
        pr(2, 200, None, &[], false),
        pr(3, 400, None, &[], false),
        pr(4, AT - 50, Some(TIP), &[], false),
        pr(5, AT - 10, None, &[], false),
    ];
    let m = moved(&f, None, Some((100, AT)), stored, OWN, None);
    assert_eq!(numbers(&m.prs), [4, 3]);
    assert_eq!((m.prs.total, m.prs.complete), (Some(2), true));
    assert_eq!((m.commits, m.first_parent), (197, false));
}

/// Without the merge base's PR in the store, its commit time bounds the
/// range; the window must reach the tip's merge, or the read time.
#[test]
fn the_window_must_cover_the_range_to_be_complete() {
    let f = facts("main", Some(100));
    let stored = vec![pr(3, 400, None, &[], false)];
    for (window, complete) in [
        (Some((100, AT)), true),
        (Some((50, AT + 5)), true),
        (Some((101, AT)), false),
        (Some((100, AT - 1)), false),
        (None, false),
    ] {
        let m = moved(&f, None, window, stored.clone(), OWN, None);
        assert_eq!(m.prs.complete, complete, "{window:?}");
        // Not complete and no chain: how many is not known.
        let total = complete.then_some(1);
        assert_eq!(m.prs.total, total, "{window:?}");
        assert_eq!(
            m.prs.not_known,
            (!complete).then_some(NotKnown::NotChecked),
            "{window:?}"
        );
        assert_eq!(m.prs.not_checked(), complete.then_some(0), "{window:?}");
    }
}

/// With the stored chain: first-parent commits, and the PRs that landed
/// them by ancestry. While the window is not read whole, the PRs the
/// store does not hold yet are "not checked yet".
#[test]
fn the_chain_counts_commits_and_prs_while_the_read_goes_on() {
    let f = facts("main", Some(100));
    let chain = ChainRange {
        commits: 6,
        prs: Some(vec![7, 8, 9]),
        without_pr: Some(1),
    };
    let stored = vec![
        pr(7, 500, None, &["a.rs"], false),
        // Not on the chain: another branch's merge at the same time.
        pr(11, 600, None, &[], false),
    ];
    let m = moved(&f, Some(chain.clone()), None, stored.clone(), OWN, None);
    assert_eq!(
        (m.commits, m.first_parent, m.without_pr),
        (6, true, Some(1))
    );
    assert_eq!(numbers(&m.prs), [7]);
    assert_eq!((m.prs.total, m.prs.complete), (Some(3), false));
    assert_eq!(m.prs.not_checked(), Some(2));
    // A commit whose PR is not known: the chain names no PRs.
    let unknown = ChainRange {
        prs: None,
        without_pr: None,
        ..chain
    };
    let m = moved(&f, Some(unknown), None, stored, OWN, None);
    assert_eq!((m.commits, m.first_parent, m.without_pr), (6, true, None));
    assert_eq!(
        (m.prs.total, m.prs.not_known),
        (None, Some(NotKnown::NotChecked))
    );
}

/// A stacked PR: its base is not the default branch, whose PRs are the
/// only ones stored. An old merge base (or none with a time): the store
/// does not reach it. Both say why, with GitHub's count of commits.
#[test]
fn prs_are_not_known_off_the_default_branch_or_past_the_window() {
    let stored = vec![pr(3, AT - 5, None, &["a.rs"], false)];
    let stacked = facts("robobun/e18f67cd/node-stream-poll-only", Some(AT - DAY_MS));
    let m = moved(&stacked, None, Some((0, AT)), stored.clone(), OWN, None);
    assert_eq!(m.prs.not_known, Some(NotKnown::NotDefaultBranch));
    assert_eq!((m.prs.total, m.prs.checked.len()), (None, 0));
    assert_eq!(m.base, "robobun/e18f67cd/node-stream-poll-only");
    assert!(!m.base_is_default);
    // No commit on it since: its PRs are known, and it is still no
    // default branch (NEX-449: the PR's line names it).
    let mut level = stacked.clone();
    level.read.host_commits = 0;
    let m = moved(&level, None, Some((0, AT)), stored.clone(), OWN, None);
    assert_eq!((m.prs.not_known, m.base_is_default), (None, false));
    for at in [Some(AT - WINDOW_MS - 1), None] {
        let old = facts("main", at);
        let m = moved(&old, None, Some((0, AT)), stored.clone(), OWN, None);
        assert_eq!(m.prs.not_known, Some(NotKnown::Old), "{at:?}");
        assert!(m.base_is_default, "{at:?}");
        assert_eq!((m.commits, m.first_parent), (197, false));
    }
    let edge = facts("main", Some(AT - WINDOW_MS));
    let m = moved(&edge, None, Some((AT - WINDOW_MS, AT)), stored, OWN, None);
    assert_eq!(m.prs.not_known, None);
}

/// A PR touches the files it shares with this PR. A cut list on either
/// side may touch them (rule 48), never "does not". Without this PR's
/// files nothing is known. Touching first, then may touch, newest first.
#[test]
fn touch_follows_the_shared_files_and_cut_lists() {
    let f = facts("main", Some(100));
    let stored = vec![
        pr(1, 200, None, &[], false),
        pr(2, 300, None, &["src/a.rs"], false),
        pr(3, 400, None, &[], true),
        pr(4, 500, None, &[], false),
        pr(5, 150, None, &["src/b.rs"], true),
    ];
    let m = moved(&f, None, Some((0, AT)), stored.clone(), OWN, None);
    assert_eq!(numbers(&m.prs), [2, 5, 3, 4, 1]);
    assert_eq!(
        m.prs.touching().map(|p| p.number).collect::<Vec<_>>(),
        [2, 5]
    );
    assert_eq!(m.prs.may_touch().map(|p| p.number).collect::<Vec<_>>(), [3]);
    assert_eq!(m.prs.checked[0].touch, Touch::Yes(vec!["src/a.rs".into()]));
    let cut = Own {
        known: true,
        complete: false,
    };
    let m = moved(&f, None, Some((0, AT)), stored.clone(), cut, None);
    assert_eq!(m.prs.may_touch().count(), 3);
    let none = Own {
        known: false,
        complete: false,
    };
    let m = moved(&f, None, Some((0, AT)), stored, none, None);
    assert!(m.prs.checked.iter().all(|p| p.touch == Touch::NotKnown));
    assert!(!m.prs.own_files);
}

/// Review of #579: no commit since the merge base is no PR since it,
/// also when the PRs were not read (the GraphQL budget was low) and no
/// chain is stored, and also for a stacked base or an old merge base.
#[test]
fn no_commit_since_the_merge_base_is_no_pr() {
    for f in [
        facts("main", Some(100)),
        facts("stacked/branch", Some(100)),
        facts("main", None),
    ] {
        let mut f = f;
        f.read.host_commits = 0;
        let m = moved(&f, None, None, Vec::new(), OWN, None);
        assert_eq!(m.commits, 0);
        assert_eq!(
            (m.prs.total, m.prs.not_known, m.prs.complete),
            (Some(0), None, true),
            "{}",
            f.base_ref
        );
        assert_eq!(m.prs.not_checked(), Some(0));
    }
}
