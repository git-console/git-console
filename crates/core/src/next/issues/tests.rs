//! YOUR ISSUES (NEX-426): each rule over stored facts, each case that is
//! not known, the order and the snooze.

use super::*;
use crate::cache::{RepoRecord, StoredIssue, StoredIssueDetail, SyncStatus};
use crate::issues::{FixPr, Fixes, IssueComment, IssueLinkRepo, IssueRecord, Ship, Timeline};
use crate::next::{NextQueue, NextRow, Reason, Source, Unknown};
use ngt_proto::{AuthorKind, CiState, Host, IssueId, IssueState, PrState, ReviewDecision};

const ME: &str = "torben";

fn issue(number: u64, updated: i64) -> StoredIssue {
    let repo = RepoRecord {
        db_id: 7,
        node_id: "R_7".into(),
        full_name: "o/r".into(),
        is_private: false,
    };
    StoredIssue {
        id: IssueId {
            host: Host::github_com(),
            repo_db_id: 7,
            number,
        },
        record: IssueRecord {
            repo,
            number,
            node_id: format!("I_{number}"),
            title: format!("issue {number}"),
            body: Some("Steps to reproduce.".into()),
            state: IssueState::Open,
            state_reason: None,
            state_reason_known: true,
            issue_type: Some(None),
            status: None,
            fields: None,
            author_login: Some("reporter".into()),
            author_kind: AuthorKind::User,
            author_association: "NONE".into(),
            labels: vec![],
            labels_total: 0,
            assignees: vec![],
            assignees_total: 0,
            comments_total: Some(0),
            thumbs_up: Some(0),
            sub_issues: None,
            dependencies: None,
            parent: Some(None),
            duplicate_of: Some(None),
            created_at_ms: 10,
            updated_at_ms: updated,
            host_updated_at: "2026-11-18T00:00:00Z".into(),
            closed_at_ms: None,
            fixes: Some(Fixes {
                total: 0,
                prs: vec![],
            }),
            closer: None,
        },
        fetched_at_ms: updated,
        fixes_at_ms: Some(updated),
        moved_to: None,
        ship: Ship::NoFix,
        ship_at: None,
        state_read: None,
    }
}

fn comment(n: u64, who: &str, at: i64, body: &str) -> IssueComment {
    IssueComment {
        node_id: format!("C_{n}"),
        author_login: Some(who.into()),
        author_kind: AuthorKind::User,
        author_association: "MEMBER".into(),
        body: body.into(),
        created_at_ms: at,
        updated_at_ms: at,
        is_minimized: false,
        minimized_reason: None,
    }
}

/// A detail read that saw the issue's update `seen`.
fn detail(comments: Vec<IssueComment>, older: bool, seen: Option<i64>) -> StoredIssueDetail {
    StoredIssueDetail {
        fetched_at_ms: 1,
        issue_updated_ms: seen,
        comments_total: comments.len() as u64 + u64::from(older) * 50,
        comments,
        older,
        timeline: Timeline::default(),
    }
}

fn fix(number: u64, by: &str) -> FixPr {
    FixPr {
        node_id: format!("PR_{number}"),
        repo: IssueLinkRepo {
            db_id: 1,
            full_name: "o/r".into(),
        },
        number,
        title: None,
        state: PrState::Open,
        is_draft: false,
        created_at_ms: 5,
        merged_at_ms: None,
        merge_oid: None,
        review_decision: Some(ReviewDecision::ReviewRequired),
        review_known: true,
        ci_state: Some(CiState::Success),
        ci_known: true,
        row: None,
        head_oid: None,
        author_login: Some(by.into()),
        author_kind: AuthorKind::User,
    }
}

fn with_fixes(mut i: StoredIssue, total: u64, prs: Vec<FixPr>) -> StoredIssue {
    i.record.fixes = Some(Fixes { total, prs });
    i
}

/// A `:next` PR row of PR `number` (repo 1, as `next::tests::pr`) with
/// these reasons.
fn pr_row(number: u64, reasons: Vec<Reason>) -> NextRow {
    NextRow {
        pr: crate::next::tests::pr(number, "h", None),
        reasons,
        facts_at_ms: None,
        not_seen_since_ms: None,
        gates: vec![],
        looked: None,
        stale: false,
        reply_mark: None,
        ask_mark: None,
        unsent_mark: None,
        off_mark: None,
        move_since_ms: None,
        standing: None,
        approvals: Default::default(),
    }
}

fn lane(
    assigned: Vec<StoredIssue>,
    mentioned: Vec<(StoredIssue, Option<StoredIssueDetail>)>,
    rows: &[NextRow],
    mine: &[u64],
) -> (Vec<IssueRow>, IssueUnknown) {
    lane_synced(assigned, mentioned, rows, mine, None)
}

/// `lane` after a Mentioned search that ended so.
fn lane_synced(
    assigned: Vec<StoredIssue>,
    mentioned: Vec<(StoredIssue, Option<StoredIssueDetail>)>,
    rows: &[NextRow],
    mine: &[u64],
    sync: Option<SyncStatus>,
) -> (Vec<IssueRow>, IssueUnknown) {
    let mut inputs = IssueInputs {
        assigned,
        syncs: vec![(IssueSource::Mentioned, sync)],
        ..Default::default()
    };
    for (i, d) in mentioned {
        if let Some(d) = d {
            inputs.details.insert(i.id.clone(), d);
        }
        inputs.mentioned.push(i);
    }
    let mine: BTreeSet<(u64, u64)> = mine.iter().map(|n| (1, *n)).collect();
    derive(&inputs, rows, &mine, Some(ME))
}

fn needs(rows: &[IssueRow], number: u64) -> Vec<(FixNeed, u64)> {
    rows.iter()
        .find(|r| r.issue.record.number == number)
        .map(|r| r.fixes.iter().map(|f| (f.need, f.number)).collect())
        .unwrap_or_default()
}

/// Someone asked me: a word after my last word that names me. The wait
/// counts from the first such word; who asked, oldest first, once each.
#[test]
fn a_mention_after_my_last_reply_asks_me() {
    let i = issue(1, 100);
    let words = vec![
        comment(1, "lena", 20, "@torben what do you think?"),
        comment(2, ME, 30, "I will look."),
        comment(3, "max", 40, "@torben any news?"),
        comment(4, "lena", 50, "and @TORBEN, also this"),
        comment(5, "max", 60, "@torben ping"),
    ];
    let AskState::Asked(a) = asked(&i, Some(&detail(words, false, Some(100))), ME) else {
        panic!("asked");
    };
    assert_eq!((a.first_ms, a.newest_ms), (40, 60));
    let by: Vec<&str> = a.by.iter().filter_map(|(l, _)| l.as_deref()).collect();
    assert_eq!(by, ["max", "lena"]);
}

/// My reply after the mention answers it; my own mention of myself,
/// a hidden comment, and a word that names someone else ask nothing.
#[test]
fn my_reply_hidden_words_and_my_own_mentions_ask_nothing() {
    let i = issue(1, 100);
    let answered = vec![
        comment(1, "lena", 20, "@torben?"),
        comment(2, ME, 30, "Done."),
    ];
    assert_eq!(
        asked(&i, Some(&detail(answered, false, Some(100))), ME),
        AskState::No
    );
    let mut hidden = comment(2, "spam", 30, "@torben buy now");
    hidden.is_minimized = true;
    let noise = vec![
        comment(1, ME, 20, "note to self @torben"),
        hidden,
        comment(3, "lena", 40, "@max please"),
    ];
    assert_eq!(
        asked(&i, Some(&detail(noise, false, Some(100))), ME),
        AskState::No
    );
}

/// NEX-458: the row of each closing PR that needs me says an issue's work
/// when it gives the same reason. Not when someone asked me, when that is
/// not known, when a PR has no row, or when its row is there for another
/// reason.
#[test]
fn a_prs_own_row_says_its_issues_work() {
    let failed = |n| {
        let mut f = fix(n, ME);
        f.ci_state = Some(CiState::Failure);
        f
    };
    let closed_by = |n, prs: Vec<FixPr>| with_fixes(issue(n, 100), prs.len() as u64, prs);
    let words = detail(vec![comment(1, "lena", 50, "@torben?")], false, Some(100));
    let (asks, unread) = (
        closed_by(2, vec![failed(11)]),
        closed_by(3, vec![failed(11)]),
    );
    let (issues, _) = lane_synced(
        vec![
            closed_by(1, vec![failed(11)]),
            asks.clone(),
            unread.clone(),
            // PR 12 is mine, and the queue has no row of it.
            closed_by(4, vec![failed(11), failed(12)]),
            // PR 13 is in the queue for a review, not for its CI.
            closed_by(5, vec![failed(13)]),
        ],
        vec![(asks, Some(words)), (unread, None)],
        &[
            pr_row(11, vec![Reason::CiFailedOnMine]),
            pr_row(13, vec![Reason::ReReview]),
        ],
        &[11],
        mentions_read(true, 100),
    );
    let mut covered: Vec<(u64, bool)> = (issues.iter())
        .map(|r| (r.issue.record.number, r.covered))
        .collect();
    covered.sort();
    assert_eq!(
        covered,
        [(1, true), (2, false), (3, false), (4, false), (5, false)]
    );
    // An issue that the Mentioned search did not give: no one asked me
    // only when that search read every match, after its last update.
    for (sync, said) in [
        (mentions_read(true, 100), true),
        (None, false),
        (mentions_read(false, 100), false),
        (mentions_read(true, 99), false),
    ] {
        let (issues, _) = lane_synced(
            vec![closed_by(1, vec![failed(11)])],
            vec![],
            &[pr_row(11, vec![Reason::CiFailedOnMine])],
            &[11],
            sync.clone(),
        );
        assert_eq!(issues[0].covered, said, "{sync:?}");
    }
}

/// NEX-441: an issue waits since the PR that fixes it began to wait on me,
/// as that PR's own row says, or since the first word that asked me; the
/// oldest. One of them not known makes it not known.
#[test]
fn an_issue_waits_as_its_fix_does() {
    let mut red = pr_row(11, vec![Reason::CiFailedOnMine]);
    red.move_since_ms = Some(60);
    let blind = pr_row(12, vec![Reason::CiFailedOnMine]);
    let failed = |n| {
        let mut f = fix(n, ME);
        f.ci_state = Some(CiState::Failure);
        f
    };
    let words = |at| detail(vec![comment(1, "lena", at, "@torben?")], false, Some(100));
    let wait = |fixes: Vec<FixPr>, asked: Option<i64>| {
        let i = with_fixes(issue(1, 100), fixes.len() as u64, fixes);
        let mentioned = asked.map(|at| (i.clone(), Some(words(at))));
        let rows = [red.clone(), blind.clone()];
        let (rows, _) = lane(vec![i], mentioned.into_iter().collect(), &rows, &[11, 12]);
        assert_eq!(rows.len(), 1);
        rows[0].waits_since_ms()
    };
    assert_eq!(wait(vec![failed(11)], None), Some(60));
    assert_eq!(wait(vec![failed(11)], Some(40)), Some(40));
    assert_eq!(wait(vec![failed(11)], Some(80)), Some(60));
    assert_eq!(wait(vec![failed(11), failed(12)], None), None);
    assert_eq!(
        wait(vec![failed(12)], Some(40)),
        None,
        "the fix may be older"
    );
    assert_eq!(wait(vec![failed(13)], None), None, "no row of it");
    // The words of the preview and the CLI read the same.
    let row = |fixes: Vec<FixPr>| {
        let i = with_fixes(issue(1, 100), fixes.len() as u64, fixes);
        let rows = [red.clone(), blind.clone()];
        lane(vec![i], vec![], &rows, &[11, 12]).0.remove(0)
    };
    let now = 60 + 2 * 24 * 3_600_000;
    assert_eq!(row(vec![failed(11)]).wait_words(now), "waits since 2d ago");
    assert_eq!(row(vec![failed(12)]).wait_words(now), "wait not known");
}

/// The description counts as the reporter's word at the opening: it asks
/// me when someone else wrote it, and it is my word when I reported.
#[test]
fn the_description_is_the_reporters_first_word() {
    let mut i = issue(1, 100);
    i.record.body = Some("@torben the build fails".into());
    let AskState::Asked(a) = asked(&i, Some(&detail(vec![], false, Some(100))), ME) else {
        panic!("asked by the description");
    };
    assert_eq!((a.first_ms, a.by[0].0.as_deref()), (10, Some("reporter")));
    i.record.author_login = Some(ME.into());
    assert_eq!(
        asked(&i, Some(&detail(vec![], false, Some(100))), ME),
        AskState::No,
        "my own description"
    );
    // A bot's mention asks me too, and says it is a bot's.
    let mut bot = comment(1, "github-actions", 20, "@torben the run failed");
    bot.author_kind = AuthorKind::Bot;
    let AskState::Asked(a) = asked(&i, Some(&detail(vec![bot], false, Some(100))), ME) else {
        panic!("asked by a bot");
    };
    assert_eq!(
        a.by,
        vec![(Some("github-actions".to_owned()), AuthorKind::Bot)]
    );
}

/// Not known: no detail; a detail older than the issue's update (a newer
/// comment may ask me); a detail stored before step 80; older comments
/// not read with neither my word nor a mention among those read. Known:
/// my word among those read, or a mention among them.
#[test]
fn comments_not_read_are_not_known() {
    let i = issue(1, 100);
    assert_eq!(asked(&i, None, ME), AskState::NotKnown, "no detail");
    let quiet = || vec![comment(1, "lena", 20, "Thanks.")];
    assert_eq!(
        asked(&i, Some(&detail(quiet(), false, Some(99))), ME),
        AskState::NotKnown,
        "read before the last update"
    );
    assert_eq!(
        asked(&i, Some(&detail(quiet(), false, None)), ME),
        AskState::NotKnown,
        "stored before step 80"
    );
    assert_eq!(
        asked(&i, Some(&detail(quiet(), true, Some(100))), ME),
        AskState::NotKnown,
        "older comments not read"
    );
    let mine = vec![comment(1, ME, 20, "On it."), comment(2, "lena", 30, "ok")];
    assert_eq!(
        asked(&i, Some(&detail(mine, true, Some(100))), ME),
        AskState::No,
        "my word is among those read"
    );
    let ask = vec![comment(1, "lena", 20, "@torben?")];
    assert!(matches!(
        asked(&i, Some(&detail(ask, true, Some(100))), ME),
        AskState::Asked(_)
    ));
    // A description the read did not give is not known.
    let mut no_body = issue(2, 100);
    no_body.record.body = None;
    assert_eq!(
        asked(&no_body, Some(&detail(vec![], false, Some(100))), ME),
        AskState::NotKnown
    );
}

/// The fix rules: my open PR whose CI failed or with changes asked, and
/// a PR that asks my review. A PR in my PRs' search speaks through its
/// own row; another's failing PR, a merged and a closed PR need nothing.
#[test]
fn an_assigned_issues_fix_needs_me_by_its_prs_state() {
    let mut failing = fix(11, ME);
    failing.ci_state = Some(CiState::Failure);
    let mut changes = fix(12, ME);
    changes.review_decision = Some(ReviewDecision::ChangesRequested);
    let mut theirs = fix(13, "max");
    theirs.ci_state = Some(CiState::Failure);
    let mut merged = fix(14, ME);
    merged.state = PrState::Merged;
    merged.ci_state = Some(CiState::Failure);
    let asks = fix(15, "max");
    // In my PRs' search: its row decides, not the tab read's CI.
    let mut row_says_green = fix(16, ME);
    row_says_green.ci_state = Some(CiState::Failure);
    let in_search_red = fix(17, ME);
    let assigned = vec![
        with_fixes(issue(1, 100), 1, vec![failing]),
        with_fixes(issue(2, 100), 1, vec![changes]),
        with_fixes(issue(3, 100), 2, vec![theirs, merged]),
        with_fixes(issue(4, 100), 1, vec![asks]),
        with_fixes(issue(5, 100), 2, vec![row_says_green, in_search_red]),
    ];
    let rows = vec![
        pr_row(15, vec![Reason::ReviewRequested]),
        pr_row(17, vec![Reason::CiFailedOnMine]),
    ];
    let (out, unknown) = lane(assigned, vec![], &rows, &[16, 17]);
    assert_eq!(needs(&out, 1), [(FixNeed::CiFailed, 11)]);
    assert_eq!(needs(&out, 2), [(FixNeed::ChangesRequested, 12)]);
    assert!(needs(&out, 3).is_empty(), "nothing of mine to do");
    assert_eq!(needs(&out, 4), [(FixNeed::ReviewAsked, 15)]);
    assert_eq!(needs(&out, 5), [(FixNeed::CiFailed, 17)]);
    assert_eq!(out.len(), 4);
    assert_eq!(unknown, IssueUnknown::default());
}

/// Not known: closing PRs not read; more linked than read with none read
/// needing me; my PR's CI or review not known at the read and not in my
/// PRs' search. A closed or moved issue is in no lane.
#[test]
fn a_fix_not_read_is_not_known() {
    let mut not_read = issue(1, 100);
    not_read.record.fixes = None;
    let more = with_fixes(issue(2, 100), 3, vec![fix(21, "max")]);
    let mut ci_unknown = fix(22, ME);
    (ci_unknown.ci_known, ci_unknown.ci_state) = (false, None);
    let mut review_unknown = fix(23, ME);
    (review_unknown.review_known, review_unknown.review_decision) = (false, None);
    let mut closed = with_fixes(issue(5, 100), 1, vec![]);
    closed.record.fixes = None;
    closed.record.state = IssueState::Closed;
    closed.record.closed_at_ms = Some(50);
    let mut moved = issue(6, 100);
    moved.record.fixes = None;
    moved.moved_to = Some(IssueId {
        host: Host::github_com(),
        repo_db_id: 8,
        number: 1,
    });
    let assigned = vec![
        not_read,
        more,
        with_fixes(issue(3, 100), 1, vec![ci_unknown]),
        with_fixes(issue(4, 100), 1, vec![review_unknown]),
        closed,
        moved,
    ];
    let (out, unknown) = lane(assigned, vec![], &[], &[]);
    assert!(out.is_empty());
    assert_eq!((unknown.fix, unknown.asks, unknown.issues), (4, 0, 4));
    // More linked than read, but a PR read needs me: it shows, and the
    // rest is no unknown.
    let mut failing = fix(24, ME);
    failing.ci_state = Some(CiState::Error);
    let (out, unknown) = lane(
        vec![with_fixes(issue(7, 100), 3, vec![failing])],
        vec![],
        &[],
        &[],
    );
    assert_eq!(needs(&out, 7), [(FixNeed::CiFailed, 24)]);
    assert_eq!(unknown.fix, 0);
}

/// One row per issue with both rules; the unknowns count each issue
/// once; the order: as WAIT reads, then by update.
#[test]
fn rows_merge_count_once_and_keep_their_order() {
    let mut failing = fix(31, ME);
    failing.ci_state = Some(CiState::Failure);
    let both = with_fixes(issue(1, 300), 1, vec![failing.clone()]);
    let mut since = pr_row(31, vec![Reason::CiFailedOnMine]);
    since.move_since_ms = Some(260);
    let mut fix_only = with_fixes(issue(2, 200), 1, vec![failing.clone()]);
    fix_only.record.fixes.as_mut().unwrap().prs[0].number = 32;
    let late_ask = issue(3, 400);
    let early_ask = issue(4, 500);
    let ask = |at: i64| {
        detail(
            vec![comment(at as u64, "lena", at, "@torben?")],
            false,
            None,
        )
    };
    let current = |mut d: StoredIssueDetail, seen: i64| {
        d.issue_updated_ms = Some(seen);
        d
    };
    let mut unknown_both = issue(5, 600);
    unknown_both.record.fixes = None;
    let (out, unknown) = lane(
        vec![both.clone(), fix_only, unknown_both.clone()],
        vec![
            (both, Some(current(ask(250), 300))),
            (late_ask, Some(current(ask(350), 400))),
            (early_ask, Some(current(ask(150), 500))),
            (unknown_both, None),
        ],
        &[since],
        &[31],
    );
    let order: Vec<u64> = out.iter().map(|r| r.issue.record.number).collect();
    assert_eq!(order, [4, 1, 3, 2]);
    let row = out.iter().find(|r| r.issue.record.number == 1).unwrap();
    assert_eq!(row.codes(), ["fix_ci_failed", "asked"]);
    assert_eq!((unknown.fix, unknown.asks, unknown.issues), (1, 1, 1));
}

/// The snooze (`docs/specs/issues.md`): it holds while the fix rules
/// stay among those snoozed and no newer word asks me. A new failing PR
/// or a newer ask wakes it; a rule that went away, or asks that are not
/// known now, do not.
#[test]
fn an_issue_snooze_wakes_on_a_new_rule_or_a_newer_ask() {
    let row = |fixes: Vec<(FixNeed, u64)>, asked: Option<i64>| IssueRow {
        issue: issue(1, 100),
        fixes: fixes
            .into_iter()
            .map(|(need, number)| FixReason {
                need,
                repo_db_id: 1,
                repo: "o/r".into(),
                number,
                since_ms: None,
            })
            .collect(),
        asked: asked.map(|at| Asked {
            first_ms: at,
            newest_ms: at,
            by: vec![(Some("lena".into()), AuthorKind::User)],
        }),
        standing: None,
        covered: false,
    };
    let snoozed = row(vec![(FixNeed::CiFailed, 11)], Some(50));
    let mut snoozes = crate::next::snooze::Snoozes::new();
    snoozes.insert(snoozed.issue.id.to_string(), snoozed.fingerprint());
    assert_eq!(snoozed.fingerprint(), "fix=fix_ci_failed:1:11|asked=50");
    assert!(holds(&snoozes, &snoozed));
    assert!(
        holds(&snoozes, &row(vec![], Some(50))),
        "the fix went green"
    );
    assert!(
        holds(&snoozes, &row(vec![(FixNeed::CiFailed, 11)], None)),
        "asks not known now"
    );
    assert!(
        !holds(&snoozes, &row(vec![(FixNeed::CiFailed, 11)], Some(60))),
        "a newer ask"
    );
    assert!(
        !holds(
            &snoozes,
            &row(
                vec![(FixNeed::CiFailed, 11), (FixNeed::ReviewAsked, 12)],
                Some(50)
            )
        ),
        "a new rule"
    );
    let fix_only = row(vec![(FixNeed::CiFailed, 11)], None);
    snoozes.insert(fix_only.issue.id.to_string(), fix_only.fingerprint());
    assert!(holds(&snoozes, &fix_only));
    assert!(
        !holds(&snoozes, &row(vec![(FixNeed::CiFailed, 11)], Some(10))),
        "a first ask"
    );
    // A PR's fingerprint under an issue's key holds nothing.
    snoozes.insert(fix_only.issue.id.to_string(), "aaa|success|APPROVED".into());
    assert!(!holds(&snoozes, &fix_only));
}

/// A Mentioned search that ended at `at`.
fn mentions_read(complete: bool, at: i64) -> Option<SyncStatus> {
    let mut read = sync(complete)?;
    read.last_synced_at_ms = Some(at);
    Some(read)
}

fn sync(complete: bool) -> Option<SyncStatus> {
    Some(SyncStatus {
        last_attempt_at_ms: 1,
        last_synced_at_ms: Some(1),
        last_synced_end_ms: None,
        complete: Some(complete),
        read_all: Some(complete),
        total: None,
        last_error: None,
        next_allowed_at_ms: None,
        hidden: None,
        waiting_error: None,
        asks_error: None,
        since_error: None,
        links_error: None,
    })
}

/// `split` keeps issue snoozes apart from PR snoozes: a whole PR sync
/// never drops an issue's snooze, and an issue that left the lane drops
/// its snooze only after both issue searches synced whole.
#[test]
fn split_wakes_an_issue_only_by_the_issue_searches() {
    let gone = issue(9, 100);
    let mut snoozes = crate::next::snooze::Snoozes::new();
    snoozes.insert(gone.id.to_string(), "fix=fix_ci_failed:1:11".into());
    let queue = |issues_complete: bool| NextQueue {
        rows: vec![],
        unknown: Unknown::default(),
        sources: Source::ALL.iter().map(|s| (*s, sync(true))).collect(),
        issues: vec![],
        issue_unknown: IssueUnknown::default(),
        issue_sources: IssueSource::ALL
            .iter()
            .map(|s| (*s, sync(issues_complete)))
            .collect(),
        ..NextQueue::default()
    };
    let (_, woken) = crate::next::split(queue(false), &snoozes);
    assert!(woken.is_empty(), "the issue searches did not finish");
    let (_, woken) = crate::next::split(queue(true), &snoozes);
    assert_eq!(woken, [gone.id.to_string()]);
    // A snoozed row that still holds goes to the snoozed tab.
    let mut q = queue(true);
    let row = IssueRow {
        issue: gone.clone(),
        fixes: vec![FixReason {
            need: FixNeed::CiFailed,
            repo_db_id: 1,
            repo: "o/r".into(),
            number: 11,
            since_ms: None,
        }],
        asked: None,
        standing: None,
        covered: false,
    };
    q.issues = vec![row];
    let (shown, woken) = crate::next::split(q, &snoozes);
    assert!(woken.is_empty());
    assert!(shown.queue.issues.is_empty());
    assert_eq!(shown.snoozed_issues.len(), 1);
}

/// A sync reads the detail of mentioned issues that are live and whose
/// stored comments are not the newest, at most `ISSUE_DETAILS`, newest
/// update first.
#[test]
fn a_sync_reads_only_details_that_are_not_current() {
    let mut inputs = IssueInputs::default();
    for n in 1..=14 {
        inputs.mentioned.push(issue(n, 1_000 - n as i64));
    }
    let current = inputs.mentioned[0].clone();
    inputs
        .details
        .insert(current.id.clone(), detail(vec![], false, Some(999)));
    let stale = inputs.mentioned[1].clone();
    inputs
        .details
        .insert(stale.id.clone(), detail(vec![], false, Some(1)));
    inputs.mentioned[2].record.state = IssueState::Closed;
    inputs.mentioned[2].record.closed_at_ms = Some(5);
    let read: Vec<u64> = inputs
        .details_to_read()
        .iter()
        .map(|i| i.record.number)
        .collect();
    assert_eq!(read, [2, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
}

/// Review of NEX-426: an issue still in its search that the lane cannot
/// judge now (its comments changed since their read, its fix not read)
/// keeps its snooze through a whole issue sync; only an issue that left
/// the searches, or has no rule, wakes.
#[test]
fn a_whole_sync_keeps_the_snooze_of_an_issue_the_lane_cannot_judge() {
    let stale = issue(1, 200);
    let mut fix_unread = issue(2, 100);
    fix_unread.record.fixes = None;
    let answered = issue(3, 100);
    let inputs = IssueInputs {
        assigned: vec![fix_unread.clone()],
        mentioned: vec![stale.clone(), answered.clone()],
        syncs: IssueSource::ALL.iter().map(|s| (*s, sync(true))).collect(),
        details: [
            // Read before the last update: not known.
            (stale.id.clone(), detail(vec![], false, Some(100))),
            // Read whole, nobody asked: no rule.
            (answered.id.clone(), detail(vec![], false, Some(100))),
        ]
        .into(),
        standings: Default::default(),
    };
    let (rows, unknown) = derive(&inputs, &[], &BTreeSet::new(), Some(ME));
    assert!(rows.is_empty());
    assert_eq!(
        unknown.ids,
        [stale.id.to_string(), fix_unread.id.to_string()].into()
    );
    let mut snoozes = crate::next::snooze::Snoozes::new();
    for i in [&stale, &fix_unread, &answered] {
        snoozes.insert(i.id.to_string(), "fix=|asked=50".into());
    }
    let queue = NextQueue {
        sources: Source::ALL.iter().map(|s| (*s, sync(true))).collect(),
        issues: rows,
        issue_unknown: unknown,
        issue_sources: inputs.syncs.clone(),
        ..NextQueue::default()
    };
    let (_, woken) = crate::next::split(queue, &snoozes);
    assert_eq!(
        woken,
        [answered.id.to_string()],
        "only the one with no rule"
    );
}

/// Review of NEX-426: a word whose author GitHub did not give is `None`,
/// never the user `ghost`: it is not merged with a real `ghost`, nor with
/// another word with no author.
#[test]
fn a_word_with_no_author_is_not_ghost() {
    let i = issue(1, 100);
    let mut none = comment(1, "x", 20, "@torben?");
    none.author_login = None;
    none.author_kind = AuthorKind::Unknown;
    let mut none_again = comment(2, "x", 30, "@torben again?");
    none_again.author_login = None;
    none_again.author_kind = AuthorKind::Unknown;
    let ghost = comment(3, "ghost", 40, "@torben from ghost");
    let AskState::Asked(a) = asked(
        &i,
        Some(&detail(vec![none, none_again, ghost], false, Some(100))),
        ME,
    ) else {
        panic!("asked");
    };
    assert_eq!(
        a.by,
        vec![
            (None, AuthorKind::Unknown),
            (None, AuthorKind::Unknown),
            (Some("ghost".to_owned()), AuthorKind::User),
        ]
    );
}
