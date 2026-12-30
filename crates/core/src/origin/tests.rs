use super::*;
use crate::ci::{DAY_MS, Retention};
use crate::xray::versions::{Boundaries, Commits, Facts, How, Version};

fn oid(c: char) -> String {
    c.to_string().repeat(40)
}

fn run(id: u64, workflow: Option<&str>, name: &str, conclusion: Option<&str>) -> RollupContext {
    RollupContext::Run {
        app_id: None,
        id,
        name: name.into(),
        conclusion: conclusion.map(Into::into),
        app: Some(
            if workflow.is_some() {
                "GitHub Actions"
            } else {
                "CodSpeed"
            }
            .into(),
        ),
        workflow: workflow.map(Into::into),
        event: workflow.map(|_| "push".into()),
    }
}

fn job(workflow: Option<&str>, name: &str) -> Key {
    Key::Run {
        workflow: workflow.map(Into::into),
        app: None,
        name: name.into(),
    }
}

fn tip(contexts: Vec<RollupContext>) -> BranchTip {
    BranchTip {
        oid: oid('b'),
        committed_at_ms: Some(NOW - 3_600_000),
        parents: vec![oid('1'), oid('2'), oid('3'), oid('4')],
        contexts,
        complete: true,
    }
}

const NOW: i64 = 1_790_000_000_000;
const WF: Option<&str> = Some("Unit and Integration Tests");

/// The job's newest run on the tip decides; the event is not in the key
/// (the PR ran `pull_request`, the base `push`), and a run of another
/// workflow with the same job name is another job.
#[test]
fn the_tip_states_come_from_the_newest_run_of_the_same_job() {
    let keep = Retention::default();
    let t = tip(vec![
        run(1, WF, "build (macos-latest)", Some("FAILURE")),
        run(2, WF, "build (macos-latest)", Some("SUCCESS")),
        run(3, WF, "build (windows-latest)", Some("TIMED_OUT")),
        run(4, Some("Lint"), "build (ubuntu-latest)", Some("SUCCESS")),
        run(5, WF, "build (ubuntu-latest)", None),
        run(6, WF, "lint", Some("CANCELLED")),
        run(7, WF, "docs", Some("SKIPPED")),
        run(8, None, "walltime", Some("NEUTRAL")),
        RollupContext::Status {
            context: "buildkite/bun".into(),
            state: "ERROR".into(),
        },
        RollupContext::Status {
            context: "netlify".into(),
            state: "PENDING".into(),
        },
    ]);
    let state = |k: Key| base_state(&t, &k, keep, NOW);
    assert_eq!(state(job(WF, "build (macos-latest)")), BaseState::Green);
    assert_eq!(state(job(WF, "build (windows-latest)")), BaseState::Red);
    assert_eq!(state(job(WF, "build (ubuntu-latest)")), BaseState::Running);
    assert_eq!(state(job(WF, "lint")), BaseState::Unknown, "cancelled");
    assert_eq!(state(job(WF, "docs")), BaseState::Unknown, "skipped");
    assert_eq!(state(job(None, "walltime")), BaseState::Green);
    assert_eq!(state(Key::Status("buildkite/bun".into())), BaseState::Red);
    assert_eq!(state(Key::Status("netlify".into())), BaseState::Running);
    // Another app's check of the same name is not the Actions job. Its
    // workflow still runs here, so it may still come: not `not_run`.
    assert_eq!(state(job(WF, "walltime")), BaseState::Unknown);
    let done = tip(vec![
        run(2, WF, "build (macos-latest)", Some("SUCCESS")),
        run(8, None, "walltime", Some("NEUTRAL")),
    ]);
    let done_state = |k: Key| base_state(&done, &k, keep, NOW);
    assert_eq!(done_state(job(WF, "walltime")), BaseState::NotRun);
    assert_eq!(
        done_state(job(Some("CI"), "build (macos-latest)")),
        BaseState::NotRun
    );
}

/// NEX-386 review: Actions makes a job's check run only when the job
/// starts. microsoft/vscode's "Code OSS" run held 26 jobs while it ran
/// and 28 when it ended (`PR Gate` and `Cancel Run` came last). A job
/// missing while its workflow runs on the tip is `unknown`, never
/// `not_run`; a job of a workflow the tip holds no run of waits for
/// anything that runs.
#[test]
fn a_job_missing_from_a_tip_that_still_runs_is_unknown() {
    let keep = Retention::default();
    let oss = Some("Code OSS");
    let gate = job(oss, "PR Gate");
    let running = tip(vec![
        run(1, oss, "Compile & Hygiene", Some("SUCCESS")),
        run(2, oss, "Linux / Electron", None),
        run(3, Some("Lint"), "eslint", Some("SUCCESS")),
    ]);
    assert_eq!(base_state(&running, &gate, keep, NOW), BaseState::Unknown);
    // Its workflow ended; another one still runs: the job will not come.
    let ended = tip(vec![
        run(1, oss, "Compile & Hygiene", Some("SUCCESS")),
        run(2, oss, "Linux / Electron", Some("SUCCESS")),
        run(3, Some("Lint"), "eslint", None),
    ]);
    assert_eq!(base_state(&ended, &gate, keep, NOW), BaseState::NotRun);
    // No run of its workflow yet: it may still start while anything runs.
    let other = job(Some("Monaco Editor checks"), "build");
    assert_eq!(base_state(&ended, &other, keep, NOW), BaseState::Unknown);
    let status = Key::Status("license/cla".into());
    assert_eq!(base_state(&ended, &status, keep, NOW), BaseState::Unknown);
    let all_done = tip(vec![run(1, oss, "Compile & Hygiene", Some("SUCCESS"))]);
    assert_eq!(base_state(&all_done, &other, keep, NOW), BaseState::NotRun);
    assert_eq!(base_state(&all_done, &status, keep, NOW), BaseState::NotRun);
}

/// `not_run` needs the whole list of the tip's contexts, and history that
/// cannot have expired (rule 25): an empty rollup on an old tip may be
/// deleted history.
#[test]
fn no_such_job_is_not_run_only_when_the_tip_was_read_whole_and_is_young() {
    let k = job(WF, "build (macos-latest)");
    let mut cut = tip(vec![run(1, WF, "lint", Some("SUCCESS"))]);
    cut.complete = false;
    assert_eq!(
        base_state(&cut, &k, Retention::default(), NOW),
        BaseState::Unknown
    );
    let empty = tip(Vec::new());
    assert_eq!(
        base_state(&empty, &k, Retention::default(), NOW),
        BaseState::NotRun
    );
    let old = NOW + 2 * DAY_MS;
    assert_eq!(
        base_state(&empty, &k, Retention::default(), old),
        BaseState::Unknown
    );
    let kept = Retention { days: Some(90) };
    assert_eq!(base_state(&empty, &k, kept, old), BaseState::NotRun);
    let mut no_time = empty.clone();
    no_time.committed_at_ms = None;
    assert_eq!(base_state(&no_time, &k, kept, NOW), BaseState::Unknown);
    // A tip with other contexts kept its history.
    let other = tip(vec![run(1, WF, "lint", Some("SUCCESS"))]);
    assert_eq!(
        base_state(&other, &k, Retention::default(), old),
        BaseState::NotRun
    );
}

/// A job still running on the tip: the newest red or green run in the 4
/// commits below it, skipping commits where it runs or was cancelled.
#[test]
fn a_running_tip_names_the_newest_finished_run_below_it() {
    let k = job(WF, "build (macos-latest)");
    let t = tip(Vec::new());
    let read: CommitContexts = vec![
        (oid('1'), vec![run(11, WF, "build (macos-latest)", None)]),
        (
            oid('2'),
            vec![run(12, WF, "build (macos-latest)", Some("CANCELLED"))],
        ),
        (
            oid('3'),
            vec![run(13, WF, "build (macos-latest)", Some("FAILURE"))],
        ),
        (
            oid('4'),
            vec![run(14, WF, "build (macos-latest)", Some("SUCCESS"))],
        ),
    ];
    assert_eq!(
        finished(&t.parents, &read, &k),
        Ok(Some(Finished {
            state: BaseState::Red,
            oid: oid('3'),
            behind: 3,
        }))
    );
    // A commit the answer left out (its second contexts page failed) may
    // hold a newer finished run: the walk stops there and says which.
    let left_out: CommitContexts = [&read[..1], &read[3..]].concat();
    assert_eq!(finished(&t.parents, &left_out, &k), Err(2));
    assert_eq!(finished(&t.parents, &read[..2], &k), Err(3));
    let none_finished: CommitContexts = read[..2]
        .iter()
        .cloned()
        .chain([(oid('3'), Vec::new()), (oid('4'), Vec::new())])
        .collect();
    assert_eq!(finished(&t.parents, &none_finished, &k), Ok(None));
}

fn version(n: Option<u32>, head: Option<char>) -> Version {
    Version {
        number: n,
        after: None,
        how: How::Push,
        head: head.map(oid),
        headline: None,
        pushed_at_ms: n.map(i64::from),
        ended_at_ms: None,
        pusher: None,
        commits: if head.is_some() {
            Commits::NotListed
        } else {
            Commits::Collected
        },
        ci: None,
        reviews: Vec::new(),
        reviews_complete: true,
        new: None,
        mine: false,
    }
}

fn versions(vs: Vec<Version>) -> Versions {
    Versions {
        versions: vs,
        boundaries: Boundaries::Known,
        force_pushes: 0,
        unplaced_reviews: Vec::new(),
        facts: Facts {
            base_oid: oid('0'),
            base_ref: None,
            opened_at_ms: 0,
            events: Vec::new(),
            events_listed: 0,
            events_total: 0,
            reviews: Vec::new(),
            reviews_listed: 0,
            reviews_total: 0,
        },
    }
}

fn stored(head: char, run_id: u64, conclusion: &str) -> StoredRun {
    StoredRun {
        head: oid(head),
        run_id,
        name: "build (macos-latest)".into(),
        workflow: WF.map(Into::into),
        app_id: None,
        conclusion: conclusion.into(),
    }
}

fn numbers(ps: &[Push]) -> Vec<Option<u32>> {
    ps.iter().map(|p| p.version).collect()
}

/// The walk from the head down: a red push moves `first_red` down and
/// clears the pushes seen above it; pushes with no result (cancelled,
/// a collected head, a head GitHub knows no run of the job on) join the
/// range; the newest green push ends it. Stored runs come before
/// contexts read now, and a head's newest stored run decides.
#[test]
fn the_range_runs_from_the_last_green_push_to_the_first_red_one() {
    let k = job(WF, "build (macos-latest)");
    let vs = versions(vec![
        version(Some(1), Some('1')),
        version(Some(2), Some('2')),
        version(Some(3), None),
        version(Some(4), Some('4')),
        version(Some(5), Some('5')),
        version(Some(6), Some('6')),
        version(Some(7), Some('7')),
    ]);
    let mut heads = Heads::new(
        &[
            stored('2', 20, "FAILURE"),
            stored('2', 21, "SUCCESS"),
            stored('5', 50, "CANCELLED"),
            stored('6', 60, "FAILURE"),
        ],
        &HashSet::new(),
    );
    assert_eq!(
        heads_to_read(&vs, std::slice::from_ref(&k), &heads),
        [oid('4')]
    );
    heads.add_read(
        &[oid('4')],
        vec![(oid('4'), vec![run(1, WF, "lint", Some("FAILURE"))])],
    );
    let r = range(&vs, false, &heads, &k, None);
    assert_eq!(r.last_green.as_ref().map(|p| p.version), Some(Some(2)));
    assert_eq!(r.first_red.as_ref().map(|p| p.version), Some(Some(6)));
    assert_eq!(numbers(&r.between), [Some(3), Some(4), Some(5)]);
    assert_eq!(r.between[0].head, None, "collected");
    assert!(r.complete);
    assert_eq!(r.error, None);
}

/// Never green: the walk reaches the PR's first version. Only the head:
/// it is the first red push.
#[test]
fn a_range_with_no_green_push_ends_at_the_first_version() {
    let k = job(WF, "build (macos-latest)");
    let vs = versions(vec![
        version(Some(1), Some('1')),
        version(Some(2), Some('2')),
        version(Some(3), Some('3')),
    ]);
    let heads = Heads::new(
        &[stored('1', 1, "SKIPPED"), stored('2', 2, "FAILURE")],
        &HashSet::new(),
    );
    let r = range(&vs, false, &heads, &k, None);
    assert_eq!(r.last_green, None);
    assert_eq!(r.first_red.as_ref().and_then(|p| p.version), Some(2));
    assert_eq!(numbers(&r.between), [Some(1)]);
    assert!(r.complete);
    // A push with no result above an older red one is not in the range:
    // the job was red before it.
    let above = versions(vec![
        version(Some(1), Some('1')),
        version(Some(2), Some('2')),
        version(Some(3), Some('3')),
        version(Some(4), Some('4')),
    ]);
    let heads = Heads::new(
        &[
            stored('1', 1, "SUCCESS"),
            stored('2', 2, "FAILURE"),
            stored('3', 3, "CANCELLED"),
        ],
        &HashSet::new(),
    );
    let r = range(&above, false, &heads, &k, None);
    assert_eq!(r.last_green.as_ref().and_then(|p| p.version), Some(1));
    assert_eq!(r.first_red.as_ref().and_then(|p| p.version), Some(2));
    assert!(r.between.is_empty(), "{:?}", r.between);
    let one = versions(vec![version(Some(1), Some('1'))]);
    let r = range(&one, false, &Heads::default(), &k, None);
    assert_eq!(r.first_red.as_ref().and_then(|p| p.version), Some(1));
    assert!(r.complete && r.between.is_empty() && r.last_green.is_none());
}

/// What makes a range not complete: a head past the read bound, a head
/// the answer left out, a group whose pushes are not known, or a cut
/// list. The heads read stop at 10, newest first, and at each job's
/// newest stored green push.
#[test]
fn a_range_says_when_it_is_not_complete() {
    let k = job(WF, "build (macos-latest)");
    let many = versions(
        (1..=13)
            .map(|n| version(Some(n), Some(char::from(b'a' + n as u8))))
            .collect(),
    );
    let heads = Heads::new(&[], &HashSet::new());
    let ask = heads_to_read(&many, std::slice::from_ref(&k), &heads);
    assert_eq!(ask.len(), MAX_HEADS);
    assert_eq!(ask[0], oid('m'), "v12, below the head");
    let r = range(&many, false, &heads, &k, None);
    assert!(!r.complete);
    assert_eq!(r.first_red.as_ref().and_then(|p| p.version), Some(13));
    assert!(r.between.is_empty(), "nothing was read");

    let vs = versions(vec![
        version(Some(1), Some('1')),
        version(Some(2), Some('2')),
        version(Some(3), Some('3')),
    ]);
    let green = Heads::new(&[stored('1', 1, "SUCCESS")], &HashSet::new());
    assert_eq!(
        heads_to_read(&vs, std::slice::from_ref(&k), &green),
        [oid('2')],
        "not below a stored green push"
    );
    let mut left_out = Heads::new(&[stored('1', 1, "SUCCESS")], &HashSet::new());
    left_out.add_read(&[oid('2')], Vec::new());
    let r = range(&vs, false, &left_out, &k, None);
    assert_eq!(numbers(&r.between), [Some(2)]);
    assert!(!r.complete, "the answer left v2 out");

    let mut group = vs.clone();
    group.versions[1].number = None;
    let both = Heads::new(
        &[stored('1', 1, "SUCCESS"), stored('2', 2, "FAILURE")],
        &HashSet::new(),
    );
    assert!(!range(&group, false, &both, &k, None).complete);
    assert!(range(&vs, false, &both, &k, None).complete);
    assert!(!range(&vs, true, &both, &k, None).complete, "a cut list");
}

/// A status has no stored run (`check_history` keeps check runs): its
/// heads are read.
#[test]
fn a_status_is_read_from_the_heads_contexts() {
    let k = Key::Status("pull-kubernetes-integration".into());
    let vs = versions(vec![
        version(Some(1), Some('1')),
        version(Some(2), Some('2')),
    ]);
    let mut heads = Heads::new(&[stored('1', 1, "SUCCESS")], &HashSet::new());
    assert_eq!(
        heads_to_read(&vs, std::slice::from_ref(&k), &heads),
        [oid('1')]
    );
    heads.add_read(
        &[oid('1')],
        vec![(
            oid('1'),
            vec![RollupContext::Status {
                context: "pull-kubernetes-integration".into(),
                state: "SUCCESS".into(),
            }],
        )],
    );
    let r = range(&vs, false, &heads, &k, None);
    assert_eq!(r.last_green.and_then(|p| p.version), Some(1));
    assert!(r.complete);
}

/// NEX-386 review: a branch of the base repo whose workflow runs on
/// `push` and on `pull_request`. On v2 the push run passed and the
/// `pull_request` run (the merge with the base) failed. The job failed
/// on `pull_request`, so v2 is red, not the last green push.
/// `check_history` keeps no event: a job the head ran for both events
/// is read from the heads' contexts, and runs of the failed event come
/// first there.
#[test]
fn a_green_push_run_does_not_hide_a_red_pull_request_run() {
    let k = job(Some("CI"), "test");
    let ran = |id: u64, event: &str, conclusion: &str| RollupContext::Run {
        app_id: None,
        id,
        name: "test".into(),
        conclusion: Some(conclusion.into()),
        app: Some("GitHub Actions".into()),
        workflow: Some("CI".into()),
        event: Some(event.into()),
    };
    let check = |key: &str, event: &str| CheckRecord {
        app_id: None,
        is_required: None,
        key: key.into(),
        kind: CheckKind::Run,
        name: "test".into(),
        workflow: Some("CI".into()),
        event: Some(event.into()),
        status: Some("COMPLETED".into()),
        conclusion: Some("FAILURE".into()),
        started_at_ms: None,
        completed_at_ms: None,
        url: None,
        attempt: None,
        description: None,
    };
    let mixed = mixed_events(&[check("run:30", "pull_request"), check("run:31", "push")]);
    assert!(mixed.contains(&k));
    assert!(mixed_events(&[check("run:30", "pull_request")]).is_empty());
    let vs = versions(vec![
        version(Some(1), Some('1')),
        version(Some(2), Some('2')),
        version(Some(3), Some('3')),
    ]);
    let stored_runs = [
        stored_as('1', 10, "test", "SUCCESS"),
        stored_as('2', 20, "test", "FAILURE"),
        stored_as('2', 21, "test", "SUCCESS"),
    ];
    let mut heads = Heads::new(&stored_runs, &mixed);
    let ask = heads_to_read(&vs, std::slice::from_ref(&k), &heads);
    assert_eq!(ask, [oid('2'), oid('1')]);
    heads.add_read(
        &ask,
        vec![
            (
                oid('2'),
                vec![
                    ran(20, "pull_request", "FAILURE"),
                    ran(21, "push", "SUCCESS"),
                ],
            ),
            (
                oid('1'),
                vec![
                    ran(10, "pull_request", "SUCCESS"),
                    ran(11, "push", "SUCCESS"),
                ],
            ),
        ],
    );
    let r = range(&vs, false, &heads, &k, Some("pull_request"));
    assert_eq!(r.first_red.as_ref().and_then(|p| p.version), Some(2));
    assert_eq!(r.last_green.as_ref().and_then(|p| p.version), Some(1));
    assert!(r.complete);
}

fn stored_as(head: char, run_id: u64, name: &str, conclusion: &str) -> StoredRun {
    StoredRun {
        head: oid(head),
        run_id,
        name: name.into(),
        workflow: Some("CI".into()),
        app_id: None,
        conclusion: conclusion.into(),
    }
}

/// Two apps' checks (IDs as on GitHub: CodSpeed and Socket Security).
const CODSPEED: u64 = 257_293;
const SOCKET: u64 = 156_372;

/// A check run of another app, `app`, named `build`.
fn of_app(id: u64, app: Option<u64>, conclusion: &str) -> RollupContext {
    RollupContext::Run {
        id,
        name: "build".into(),
        conclusion: Some(conclusion.into()),
        app: None,
        app_id: app,
        workflow: None,
        event: None,
    }
}

fn app_job(app: Option<u64>) -> Key {
    Key::Run {
        workflow: None,
        app,
        name: "build".into(),
    }
}

/// NEX-396: two apps report a check named `build`. Each is its own job
/// on the base tip and below it: the other app's newer run does not
/// decide. A third app's `build` is not run there. A key with no app (a
/// check stored before gic read apps) matches by name, as before.
#[test]
fn two_apps_checks_of_one_name_are_two_jobs_on_the_base() {
    let keep = Retention::default();
    let t = tip(vec![
        of_app(1, Some(CODSPEED), "SUCCESS"),
        of_app(2, Some(SOCKET), "FAILURE"),
    ]);
    let state = |k: Key| base_state(&t, &k, keep, NOW);
    assert_eq!(state(app_job(Some(CODSPEED))), BaseState::Green);
    assert_eq!(state(app_job(Some(SOCKET))), BaseState::Red);
    assert_eq!(state(app_job(Some(1_210_556))), BaseState::NotRun);
    assert_eq!(state(app_job(None)), BaseState::Red, "the newest by name");
    // A context with no app matches each app's key by name.
    let unknown = tip(vec![of_app(1, None, "FAILURE")]);
    assert_eq!(
        base_state(&unknown, &app_job(Some(CODSPEED)), keep, NOW),
        BaseState::Red
    );
    // Below the tip: the newest run of the same app.
    let below = vec![(
        oid('1'),
        vec![
            of_app(3, Some(CODSPEED), "FAILURE"),
            of_app(4, Some(SOCKET), "SUCCESS"),
        ],
    )];
    let parents = [oid('1')];
    let found = finished(&parents, &below, &app_job(Some(CODSPEED)));
    assert_eq!(found.unwrap().map(|f| f.state), Some(BaseState::Red));
}

/// NEX-396: the PR's stored runs and the heads read now keep two apps'
/// checks of one name apart. v1 stored CodSpeed's `build` green and
/// Socket's red (newer); v2's head, read now, has CodSpeed's cancelled
/// and Socket's green (newer). CodSpeed's job was last green at v1.
/// A run stored before gic read apps matches by name.
#[test]
fn two_apps_checks_of_one_name_have_their_own_push_range() {
    let stored_app = |head: char, run_id: u64, app: Option<u64>, conclusion: &str| StoredRun {
        head: oid(head),
        run_id,
        name: "build".into(),
        workflow: None,
        app_id: app,
        conclusion: conclusion.into(),
    };
    let vs = versions(vec![
        version(Some(1), Some('1')),
        version(Some(2), Some('2')),
        version(Some(3), Some('3')),
    ]);
    let k = app_job(Some(CODSPEED));
    let mut heads = Heads::new(
        &[
            stored_app('1', 10, Some(CODSPEED), "SUCCESS"),
            stored_app('1', 11, Some(SOCKET), "FAILURE"),
        ],
        &HashSet::new(),
    );
    assert_eq!(
        heads_to_read(&vs, std::slice::from_ref(&k), &heads),
        [oid('2')]
    );
    heads.add_read(
        &[oid('2')],
        vec![(
            oid('2'),
            vec![
                of_app(20, Some(CODSPEED), "CANCELLED"),
                of_app(21, Some(SOCKET), "SUCCESS"),
            ],
        )],
    );
    let r = range(&vs, false, &heads, &k, None);
    assert_eq!(r.last_green.as_ref().and_then(|p| p.version), Some(1));
    assert_eq!(numbers(&r.between), [Some(2)]);
    assert!(r.complete);
    let socket = range(&vs, false, &heads, &app_job(Some(SOCKET)), None);
    assert_eq!(socket.last_green.as_ref().and_then(|p| p.version), Some(2));

    // Stored before the schema step: no app, so the newest by name.
    let old = Heads::new(
        &[
            stored_app('1', 10, None, "SUCCESS"),
            stored_app('1', 11, None, "FAILURE"),
            stored_app('2', 20, None, "SUCCESS"),
        ],
        &HashSet::new(),
    );
    let r = range(&vs, false, &old, &k, None);
    assert_eq!(r.last_green.as_ref().and_then(|p| p.version), Some(2));
    let r = range(&vs, false, &old, &app_job(None), None);
    assert_eq!(r.last_green.as_ref().and_then(|p| p.version), Some(2));
}

/// Review of #629: a private app's check has no app ID (GraphQL gives
/// none), but it is not the failed job's app. The PR's failed `build`
/// is CodSpeed's; the base tip has CodSpeed's red `build` (run 100) and
/// a private app's green `build` (run 200, newer). CodSpeed's own run
/// decides: red. With no run of CodSpeed there, the name decides. On the
/// PR's older pushes the stored runs follow the same rule.
#[test]
fn the_same_apps_run_comes_before_a_run_with_no_app() {
    let keep = Retention::default();
    let t = tip(vec![
        of_app(100, Some(CODSPEED), "FAILURE"),
        of_app(200, None, "SUCCESS"),
    ]);
    assert_eq!(
        base_state(&t, &app_job(Some(CODSPEED)), keep, NOW),
        BaseState::Red
    );
    assert_eq!(
        base_state(&t, &app_job(Some(SOCKET)), keep, NOW),
        BaseState::Green,
        "no run of Socket: by name"
    );
    assert_eq!(base_state(&t, &app_job(None), keep, NOW), BaseState::Green);

    let stored = |run_id: u64, app: Option<u64>, conclusion: &str| StoredRun {
        head: oid('1'),
        run_id,
        name: "build".into(),
        workflow: None,
        app_id: app,
        conclusion: conclusion.into(),
    };
    let vs = versions(vec![
        version(Some(1), Some('1')),
        version(Some(2), Some('2')),
    ]);
    let heads = Heads::new(
        &[
            stored(100, Some(CODSPEED), "FAILURE"),
            stored(200, None, "SUCCESS"),
        ],
        &HashSet::new(),
    );
    let r = range(&vs, false, &heads, &app_job(Some(CODSPEED)), None);
    assert_eq!(r.first_red.as_ref().and_then(|p| p.version), Some(1));
    assert_eq!(r.last_green, None);
    let r = range(&vs, false, &heads, &app_job(None), None);
    assert_eq!(r.last_green.as_ref().and_then(|p| p.version), Some(1));
}
