//! Line to PR (NEX-234 part 2): each part in its turn, kept, held by a
//! stored rate limit, and never lost to a failed read. The blame's ranges
//! and the PR of its commit are a real answer's (cli/cli `utils/utils.go`,
//! read 2026-11-25).

use super::*;
use crate::landed::{Placement, Release, RevertLink};
use crate::xray::line::{
    Ask, BlameCommit, BlameRange, Blamed, CommitPr, CommitPrs, Keep, Linked, Origin, Part, Stands,
    StandsOf, step,
};

const HEAD: &str = "2222222222222222222222222222222222222222";
const TIP: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BASE: &str = "42d52b4c1a70bd2f8ec34cb1533df2487a2165d9";
const COMMIT: &str = "b8ecbe748fac1d3fc475a8d26eb80d60145c5433";
const MERGED_AT: i64 = 1_650_481_583_000;

fn ask(line: u32) -> Ask {
    Ask {
        id: pr_id(1),
        head: HEAD.into(),
        base: TIP.into(),
        path: "src/lib.rs".into(),
        line,
    }
}

fn range(from: u32, to: u32, oid: &str) -> BlameRange {
    BlameRange {
        from,
        to,
        commit: BlameCommit {
            oid: oid.into(),
            headline: "go fmt".into(),
            author: Some("reybard".into()),
            committed_at_ms: 1_000,
        },
    }
}

/// `utils/utils.go`'s ranges around its lines 7 to 29.
fn ranges() -> Vec<BlameRange> {
    vec![
        range(7, 8, "e7102f9d84dae8135aca13edffe4c7d0049bdde4"),
        range(9, 9, COMMIT),
        range(10, 29, "56fda0f8c6880364539e76d500d95da83da81014"),
    ]
}

fn held_by(number: u64, merged: bool, merge_oid: Option<&str>) -> CommitPr {
    CommitPr {
        number,
        title: Some(format!("PR {number}")),
        author: Some("a".into()),
        author_kind: gic_proto::AuthorKind::User,
        merged,
        merged_at_ms: merged.then_some(MERGED_AT),
        merge_oid: merge_oid.map(str::to_owned),
    }
}

fn only(prs: Vec<CommitPr>) -> Result<CommitPrs> {
    Ok(CommitPrs { prs, more: false })
}

fn thread(path: &str, body: &str, resolved: bool) -> crate::cache::ThreadRecord {
    crate::cache::ThreadRecord {
        node_id: format!("T_{path}_{}", body.len()),
        path: path.into(),
        line: Some(9),
        original_line: Some(9),
        start_line: None,
        diff_side: Some("RIGHT".into()),
        is_resolved: resolved,
        is_outdated: false,
        comments: vec![crate::cache::CommentRecord {
            db_id: body.len() as u64 + 1,
            author_login: Some("lena".into()),
            author_kind: gic_proto::AuthorKind::User,
            body: body.into(),
            created_at_ms: 5,
            published_at_ms: None,
            diff_hunk: "@@ -1 +1 @@".into(),
            author_association: None,
            state: None,
            minimized: None,
            minimized_reason: None,
        }],
        comments_total: 1,
        viewer_can_resolve: None,
        viewer_can_unresolve: None,
    }
}

/// PR `number` as the host reads it after it merged.
fn merged_detail(number: u64) -> PrDetailRecord {
    let mut d = detail_of(number, "SUCCESS");
    d.pr.state = PrState::Merged;
    d.life = Some(crate::life::Life {
        merged_at_ms: Some(MERGED_AT),
        ..Default::default()
    });
    d.threads = vec![
        thread("src/lib.rs", "Resolved already", true),
        thread(
            "src/lib.rs",
            "```html\n<!-- in code\n```\n> quoted\n\n<!-- a\nnot shown\n-->\n\n\u{202e}Why not\u{1b}[31m use `<!--` it?<!-- b -->\nmore",
            false,
        ),
        thread("src/other.rs", "Elsewhere", false),
    ];
    for t in &mut d.threads {
        t.node_id = format!("{}_{number}", t.node_id);
    }
    d.threads_total = 3;
    d
}

/// A cache with PR 1, and the fake host.
async fn world(name: &str) -> (Cache, Arc<State>, Dir) {
    let dir = Dir::new(name);
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    (cache, Arc::new(State::default()), dir)
}

/// Every answer of the whole path, once.
fn answers(state: &State) {
    state.bases.lock().unwrap().push_back(Ok(BASE.into()));
    state.blames.lock().unwrap().push_back(Ok(ranges()));
    let pr = held_by(5076, true, Some("7678274"));
    state.holders.lock().unwrap().push_back(only(vec![pr]));
    let detail = merged_detail(5076);
    state.by_number.lock().unwrap().push_back(Ok(detail));
}

/// Read every part; how many steps that took.
async fn read(cache: &Cache, state: &Arc<State>, keep: &Keep, ask: Ask) -> (Origin, usize) {
    let provider = Fake(state.clone());
    let (mut o, mut steps) = (Origin::new(ask), 0);
    while o.reading() {
        o = step(Some(&provider), cache, keep, o, clock).await.0;
        steps += 1;
        assert!(steps < 10, "the steps end");
    }
    (o, steps)
}

fn asked(state: &State) -> Vec<&'static str> {
    let lanes = state.lanes.lock().unwrap();
    lanes.iter().map(|(method, _)| *method).collect()
}

/// The whole path: the merge base of the diff, the blame there, the
/// commit's PR, and its threads on the file with their words cleaned. A
/// second line of the file asks nothing for its blame, and the same line
/// asks nothing at all.
#[tokio::test(start_paused = true)]
async fn a_line_leads_to_its_pr_and_its_threads() {
    fresh_clock();
    let (cache, state, _dir) = world("line-path").await;
    answers(&state);
    let keep = Keep::default();
    let (o, steps) = read(&cache, &state, &keep, ask(9)).await;
    assert_eq!(steps, 4);
    assert_eq!(
        asked(&state),
        ["merge_base", "blame", "prs_of_commit", "pr_by_number"]
    );
    let bases = state.base_calls.lock().unwrap().clone();
    assert_eq!(bases, [(TIP.to_owned(), HEAD.to_owned())]);
    let blames = state.blame_calls.lock().unwrap().clone();
    assert_eq!(
        blames,
        [(format!("org/app@{BASE}"), "src/lib.rs".to_owned())]
    );
    assert_eq!(*state.holder_calls.lock().unwrap(), [COMMIT]);
    assert_eq!(o.base.known().map(String::as_str), Some(BASE));
    assert_eq!(o.commit().map(|c| c.oid.as_str()), Some(COMMIT));
    assert_eq!(o.pr().map(|p| p.number), Some(5076));
    assert_eq!(o.stands, None, "no landing is stored: not known");
    let t = o.threads.known().unwrap();
    assert_eq!((t.on_path.len(), t.read, t.total), (2, 3, 3));
    // The open one first; not the fence, the HTML comment or the quote.
    assert!(!t.on_path[0].resolved && t.on_path[1].resolved);
    assert_eq!(
        t.on_path[0].text.as_deref(),
        Some("Why not [31m use <!-- it?")
    );

    // Another line of the file: only its own commit is asked.
    let other = held_by(5306, true, Some("56fda0f8c6880364539e76d500d95da83da81014"));
    state.holders.lock().unwrap().push_back(only(vec![other]));
    let detail = merged_detail(5306);
    state.by_number.lock().unwrap().push_back(Ok(detail));
    let (o, _) = read(&cache, &state, &keep, ask(12)).await;
    assert_eq!(o.pr().map(|p| p.number), Some(5306));
    assert_eq!(asked(&state)[4..], ["prs_of_commit", "pr_by_number"]);

    // Line 12's commit is its PR's merge commit: kept. The other was
    // inside its PR, and another PR that holds it can still merge.
    let (again, _) = read(&cache, &state, &keep, ask(12)).await;
    assert_eq!(asked(&state).len(), 6, "kept or stored");
    assert_eq!(again.pr().map(|p| p.number), Some(5306));
    assert_eq!(again.threads.known().unwrap().on_path.len(), 2);
    let pr = held_by(5076, true, Some("7678274"));
    state.holders.lock().unwrap().push_back(only(vec![pr]));
    let (again, _) = read(&cache, &state, &keep, ask(9)).await;
    assert_eq!(asked(&state)[6..], ["prs_of_commit"]);
    assert_eq!(again.pr().map(|p| p.number), Some(5076));
}

/// The kept answers are one account's: another cache asks for its own.
#[tokio::test(start_paused = true)]
async fn kept_answers_stay_with_their_account() {
    fresh_clock();
    let (cache, state, _dir) = world("line-account").await;
    answers(&state);
    let keep = Keep::default();
    read(&cache, &state, &keep, ask(9)).await;
    let other_dir = Dir::new("line-account-other");
    let other = Cache::open(&other_dir.0, &owner_of(2, "you")).unwrap();
    seed(&other, vec![pr(1)], 10 * MIN).await;
    let before = asked(&state).len();
    answers(&state);
    read(&other, &state, &keep, ask(9)).await;
    assert_eq!(
        asked(&state)[before..],
        ["merge_base", "blame", "prs_of_commit", "pr_by_number"]
    );
}

/// What a blame says when it names no commit: each is its own state, and
/// nothing is asked after it.
#[tokio::test(start_paused = true)]
async fn a_line_with_no_blame_is_not_known() {
    fresh_clock();
    for (ranges, said) in [
        (vec![], Blamed::NoBlame),
        (vec![range(1, 8, COMMIT)], Blamed::NotCovered),
    ] {
        let (cache, state, _dir) = world("line-none").await;
        state.bases.lock().unwrap().push_back(Ok(BASE.into()));
        state.blames.lock().unwrap().push_back(Ok(ranges));
        let (o, _) = read(&cache, &state, &Keep::default(), ask(9)).await;
        assert_eq!(o.blamed.known(), Some(&said));
        assert_eq!((o.commit(), o.pr()), (None, None));
        assert_eq!(asked(&state), ["merge_base", "blame"]);
    }
}

/// Which PR a line came with: the one whose merge commit the commit is,
/// else the only merged one. Several, or a list the host cut, are not
/// guessed, and no thread is read.
#[tokio::test(start_paused = true)]
async fn the_pr_of_a_line_is_never_guessed() {
    fresh_clock();
    let open = held_by(1, false, None);
    let (a, b) = (held_by(2, true, Some("a")), held_by(3, true, Some("b")));
    let mine = held_by(4, true, Some(COMMIT));
    let cases: Vec<(Vec<CommitPr>, bool, Option<u64>, usize)> = vec![
        (vec![], false, None, 0),
        (vec![open.clone()], false, None, 0),
        (vec![open.clone(), a.clone()], false, Some(2), 1),
        (vec![a.clone()], true, None, 1),
        (vec![a.clone(), open.clone(), b.clone()], false, None, 2),
        (vec![open, a, b, mine], true, Some(4), 3),
    ];
    for (prs, more, of, merged) in cases {
        let (cache, state, _dir) = world("line-which").await;
        answers(&state);
        *state.holders.lock().unwrap() = [Ok(CommitPrs {
            prs: prs.clone(),
            more,
        })]
        .into();
        if let Some(n) = of {
            *state.by_number.lock().unwrap() = [Ok(merged_detail(n))].into();
        }
        let (o, _) = read(&cache, &state, &Keep::default(), ask(9)).await;
        assert_eq!(o.pr().map(|p| p.number), of, "{prs:?}");
        assert_eq!(o.merged().len(), merged, "{prs:?}");
        assert_eq!(o.threads.known().is_some(), of.is_some());
        let reads = state.by_number_calls.lock().unwrap().len();
        assert_eq!(reads, usize::from(of.is_some()), "{prs:?}");
    }
}

/// Only the PR whose merge commit it is cannot change: no merged PR, and a
/// merged PR that holds the commit, are asked again.
#[tokio::test(start_paused = true)]
async fn only_a_merge_commits_pr_is_kept() {
    fresh_clock();
    let (cache, state, _dir) = world("line-none-kept").await;
    answers(&state);
    let inside = held_by(5076, true, Some("7678274"));
    let merge = held_by(5076, true, Some(COMMIT));
    let answers = [
        only(vec![held_by(8, false, None)]),
        only(vec![]),
        only(vec![inside]),
        only(vec![merge]),
    ];
    *state.holders.lock().unwrap() = answers.into();
    let keep = Keep::default();
    for calls in [1, 2, 3, 4, 4] {
        read(&cache, &state, &keep, ask(9)).await;
        assert_eq!(state.holder_calls.lock().unwrap().len(), calls);
    }
}

/// The errors a host read can end in.
fn errors() -> Vec<Error> {
    let host = |message: &str| Error::Host {
        host: "github.com".into(),
        message: message.into(),
    };
    vec![
        host("HTTP 403: forbidden"),
        host("HTTP 502: bad gateway"),
        host("unexpected answer: EOF"),
        Error::NotFound {
            what: "gone".into(),
        },
        Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 60,
        },
        Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        },
    ]
}

/// Each read that fails says why and ends the path there. What was read
/// before stays, the cache holds the same rows, and the next press reads
/// on from what is kept.
#[tokio::test(start_paused = true)]
async fn a_failed_read_loses_nothing() {
    fresh_clock();
    for at in ["merge_base", "blame", "prs_of_commit", "pr_by_number"] {
        for e in errors() {
            let what = format!("{at}: {e}");
            let (cache, state, _dir) = world("line-failed").await;
            // A stored detail from before the PR merged: to be read again,
            // and kept when that fails.
            let mut open = detail_of(5076, "SUCCESS");
            open.threads = vec![thread("src/lib.rs", "Kept", false)];
            open.threads_total = 1;
            cache.record_pr_detail(MERGED_AT - 1, open).await.unwrap();
            let id = pr_id(5076);
            let stored = || async { cache.get_pr(id.clone()).await.unwrap().unwrap() };
            let before = stored().await;
            answers(&state);
            // Its merge commit: the commit's PR is kept.
            let merge = || only(vec![held_by(5076, true, Some(COMMIT))]);
            *state.holders.lock().unwrap() = [merge()].into();
            match at {
                "merge_base" => *state.bases.lock().unwrap() = [Err(e)].into(),
                "blame" => *state.blames.lock().unwrap() = [Err(e)].into(),
                "prs_of_commit" => *state.holders.lock().unwrap() = [Err(e)].into(),
                _ => *state.by_number.lock().unwrap() = [Err(e)].into(),
            }
            let keep = Keep::default();
            let (o, _) = read(&cache, &state, &keep, ask(9)).await;
            let failed = [
                matches!(o.base, Part::Failed(_)),
                matches!(o.blamed, Part::Failed(_)),
                matches!(o.prs, Part::Failed(_)),
                matches!(o.threads, Part::Failed(_)),
            ];
            let nth = asked(&state).len() - 1;
            assert_eq!(asked(&state)[nth], at, "{what}");
            assert_eq!(failed.iter().position(|f| *f), Some(nth), "{what}");
            assert_eq!(failed.iter().filter(|f| **f).count(), 1, "{what}");
            let known = [
                o.base.known().is_some(),
                o.blamed.known().is_some(),
                o.prs.known().is_some(),
            ];
            assert!(known.iter().take(nth).all(|k| *k), "{what}: {o:?}");
            let after = stored().await;
            assert_eq!(
                (&after.detail, &after.summary),
                (&before.detail, &before.summary)
            );
            // The next press reads the failed part, and no part before it
            // that is kept.
            let n = asked(&state).len();
            *state.bases.lock().unwrap() = [Ok(BASE.into())].into();
            *state.blames.lock().unwrap() = [Ok(ranges())].into();
            *state.holders.lock().unwrap() = [merge()].into();
            *state.by_number.lock().unwrap() = [Ok(merged_detail(5076))].into();
            let (o, _) = read(&cache, &state, &keep, ask(9)).await;
            assert_eq!(asked(&state)[n], at, "{what}");
            assert!(o.threads.known().is_some(), "{what}");
        }
    }
}

/// A PR read after it merged is not read again; one read before can lack
/// its last threads, and is.
#[tokio::test(start_paused = true)]
async fn a_detail_from_before_the_merge_is_read_again() {
    fresh_clock();
    for (read_at, calls) in [(MERGED_AT + 1, 0), (MERGED_AT - 1, 1)] {
        let (cache, state, _dir) = world("line-detail").await;
        answers(&state);
        cache
            .record_pr_detail(read_at, merged_detail(5076))
            .await
            .unwrap();
        let (o, _) = read(&cache, &state, &Keep::default(), ask(9)).await;
        assert_eq!(state.by_number_calls.lock().unwrap().len(), calls);
        let Part::Known(_, at) = o.threads else {
            panic!("{:?}", o.threads)
        };
        assert_eq!(at == read_at, calls == 0, "the read's own time");
    }
}

/// A landing's stored link is one choice of several (a PR merged into
/// another branch is in none): the host is asked. When that read fails,
/// the link stays apart from the answer, as what the landing says; the
/// release is the landing's either way.
#[tokio::test(start_paused = true)]
async fn a_stored_landing_is_no_answer() {
    use crate::landed::PrLink;
    fresh_clock();
    for (link, number) in [(PrLink::Pr(5076), Some(5076)), (PrLink::None, None)] {
        let (cache, state, _dir) = world("line-landed").await;
        let now = clock();
        land(&cache, COMMIT, link, now).await;
        let linked = match number {
            Some(number) => Linked::Pr {
                number,
                title: Some("Stored title".into()),
            },
            None => Linked::None,
        };
        // The host lists a PR the landing does not link.
        answers(&state);
        let develop = held_by(77, true, Some("d"));
        let both = only(vec![develop.clone(), held_by(5076, true, Some("m"))]);
        *state.holders.lock().unwrap() = [both, Err(errors().remove(1))].into();
        let keep = Keep::default();
        let (o, _) = read(&cache, &state, &keep, ask(9)).await;
        assert_eq!(state.holder_calls.lock().unwrap().len(), 1, "asked");
        assert_eq!((o.merged().len(), o.pr()), (2, None), "not the stored one");
        assert_eq!(o.stands, unknown(StandsOf::Commit));
        // Failed: no PR is the answer, and the link is there to say.
        let (o, _) = read(&cache, &state, &keep, ask(9)).await;
        assert!(matches!(o.prs, Part::Failed(_)));
        assert_eq!(o.pr(), None);
        assert_eq!(o.linked, Some((linked, now)));
        assert_eq!(o.stands, unknown(StandsOf::Commit));
    }
}

/// A commit with no landing of its own takes its PR's, by the PR's merge
/// commit, and it is said of the PR: a squash's commit holds other commits.
#[tokio::test(start_paused = true)]
async fn a_commit_inside_a_pr_stands_as_its_pr() {
    fresh_clock();
    let (cache, state, _dir) = world("line-merge-commit").await;
    let merge = "7678274".repeat(5) + "abcde";
    let now = clock();
    land(&cache, &merge, crate::landed::PrLink::Pr(5076), now).await;
    answers(&state);
    let pr = held_by(5076, true, Some(&merge));
    *state.holders.lock().unwrap() = [only(vec![pr])].into();
    let (o, _) = read(&cache, &state, &Keep::default(), ask(9)).await;
    assert_eq!(o.pr().map(|p| p.number), Some(5076));
    assert_eq!(o.linked, None, "the commit has no landing");
    assert_eq!(o.stands, unknown(StandsOf::Pr(5076)));
}

/// A landing whose releases were never read.
fn unknown(of: StandsOf) -> Option<(StandsOf, Stands)> {
    let stands = Stands {
        placement: Placement::Release(Release::Unknown),
        reverted_by: RevertLink::None,
        releases_at_ms: None,
    };
    Some((of, stands))
}

/// A push of `oid` to main, landed with `link`.
async fn land(cache: &Cache, oid: &str, link: crate::landed::PrLink, now: i64) {
    use crate::events::RepoEvents;
    use crate::landed::{EventState, Frontier, LandedCommit, PrFacts, PrLink, RepoLanded};
    let mut event = landed_event(now - 1_000);
    event.after_oid = Some(oid.into());
    let events = RepoEvents {
        repo_db_id: 7,
        events: vec![event.clone()],
        etag: None,
        complete_since_ms: None,
        not_modified: false,
        older_cursor: None,
    };
    cache.record_repo_events(events, now).await.unwrap();
    let landed = RepoLanded {
        links: Vec::new(),
        missed: Default::default(),
        repo_db_id: 7,
        branch: Some("main".into()),
        commits: vec![LandedCommit {
            oid: oid.into(),
            event_key: event.key.clone(),
            position: 0,
            headline: "go fmt".into(),
            author_login: None,
            pr: link,
            pr_facts: matches!(link, PrLink::Pr(_)).then(|| PrFacts {
                title: "Stored title".into(),
                author_login: Some("sam".into()),
                author_kind: gic_proto::AuthorKind::User,
                author_association: None,
                person_reviewed: None,
            }),
            reverts: crate::landed::RevertRead::None,
        }],
        events: vec![(event.key.clone(), EventState::Done)],
        runs: vec![],
        push: None,
        queue: None,
        runs_full: false,
        chain: None,
        reverts: Default::default(),
        releases: None,
        frontier: Frontier::Keep,
        chain_below: None,
        sizes: Vec::new(),
        closes: Default::default(),
        run_facts: Default::default(),
        rollups: Default::default(),
        tip: Default::default(),
    };
    cache.record_landed(landed, now, now).await.unwrap();
}

/// A push to main at `at`.
fn landed_event(at: i64) -> crate::events::EventRecord {
    crate::events::EventRecord {
        key: "activity:1".into(),
        repo_db_id: 7,
        kind: "push".into(),
        git_ref: "refs/heads/main".into(),
        before_oid: Some("a".repeat(40)),
        after_oid: None,
        actor_login: None,
        actor_db_id: None,
        actor_kind: gic_proto::AuthorKind::Unknown,
        occurred_at: "2026-09-26T10:00:00Z".into(),
        occurred_at_ms: at,
    }
}

/// The session reads a line's parts in the user lane, sends the card each
/// as it comes, and a limit another process stored holds every one: the
/// card says why, and the host is asked for nothing.
#[tokio::test(start_paused = true)]
async fn the_session_sends_each_part_and_holds_them() {
    use crate::provider::Lane;
    fresh_clock();
    let (mut run, state, dir) = open_session("line-session").await;
    answers(&state);
    let origin = |u: &Update| match u {
        Update::LineOrigin(o) => Some(o.clone()),
        _ => None,
    };
    let from = state.lanes.lock().unwrap().len();
    run.send(Command::LineOrigin(Box::new(ask(9)))).await;
    let mut seen = 0;
    let last = loop {
        let u = run.until(|u| origin(u).is_some()).await;
        let o = origin(&u).unwrap();
        seen += 1;
        if !o.reading() {
            break o;
        }
    };
    assert_eq!(seen, 4, "one update for each part");
    assert!(last.threads.known().is_some());
    let lanes = state.lanes.lock().unwrap()[from..].to_vec();
    assert!(lanes.iter().all(|(_, l)| *l == Lane::User), "{lanes:?}");

    held_elsewhere(&dir, 600_000).await;
    let from = state.lanes.lock().unwrap().len();
    // Kept: the base and the blame. Not kept: another commit's PR.
    run.send(Command::LineOrigin(Box::new(ask(12)))).await;
    let held = run
        .until(|u| origin(u).is_some_and(|o| matches!(o.prs, Part::Failed(_))))
        .await;
    let o = origin(&held).unwrap();
    let Part::Failed(why) = &o.prs else { panic!() };
    assert!(says_held(why), "{why}");
    assert!(o.commit().is_some(), "what is kept shows");
    // Another file: its blame is held; another diff: its merge base.
    let mut file = ask(9);
    file.path = "src/b.rs".into();
    let mut diff = ask(9);
    diff.head = "3".repeat(40);
    for a in [file, diff] {
        run.send(Command::LineOrigin(Box::new(a.clone()))).await;
        let u = run
            .until(|u| origin(u).is_some_and(|o| o.ask == a && !o.reading()))
            .await;
        let o = origin(&u).unwrap();
        let why = match (&o.base, &o.blamed) {
            (Part::Failed(why), _) | (_, Part::Failed(why)) => why,
            _ => panic!("{o:?}"),
        };
        assert!(says_held(why), "{why}");
    }
    tokio::time::sleep(10 * SEC).await;
    let lanes = state.lanes.lock().unwrap();
    assert_eq!(lanes.len(), from, "nothing is sent: {:?}", &lanes[from..]);
}

/// A PR whose threads were never read has no count: not "0 of 0".
#[tokio::test(start_paused = true)]
async fn threads_not_read_are_an_error() {
    fresh_clock();
    let (cache, _state, _dir) = world("line-no-detail").await;
    let view = cache.get_pr(pr_id(1)).await.unwrap().unwrap();
    assert!(view.detail.is_none());
    assert!(crate::xray::line::threads_on(&view, "src/lib.rs").is_err());
}

/// The card closed, or the diff left: the read stops between two requests
/// and nothing more is asked. A card of another PR is not stopped.
#[tokio::test(start_paused = true)]
async fn a_closed_card_reads_no_further() {
    fresh_clock();
    let leaves = [
        (Command::LineLeft(pr_id(1)), 1),
        (Command::DiffLeft(pr_id(1)), 1),
        (Command::LineLeft(pr_id(2)), 4),
    ];
    for (i, (leave, requests)) in leaves.into_iter().enumerate() {
        let (run, state, _dir) = open_session(&format!("line-left-{i}")).await;
        answers(&state);
        tokio::time::sleep(SEC).await;
        let from = state.lanes.lock().unwrap().len();
        // Each request takes a second: the leave comes during the first.
        *state.serial.lock().unwrap() = Some(SEC);
        run.send(Command::LineOrigin(Box::new(ask(9)))).await;
        tokio::time::sleep(SEC / 2).await;
        run.send(leave).await;
        tokio::time::sleep(8 * SEC).await;
        let lanes = state.lanes.lock().unwrap()[from..].to_vec();
        let mine = ["merge_base", "blame", "prs_of_commit", "pr_by_number"];
        let sent = lanes.iter().filter(|(m, _)| mine.contains(m)).count();
        assert_eq!(sent, requests, "{lanes:?}");
    }
}

/// What the host did not find says both reasons; a PR the cache lost says
/// that, not a fact of the host.
#[tokio::test(start_paused = true)]
async fn not_found_claims_no_more_than_the_host_said() {
    fresh_clock();
    let (cache, state, _dir) = world("line-words").await;
    let gone = || Error::NotFound { what: "x".into() };
    let why = |p: &Part<String>| match p {
        Part::Failed(why) => why.clone(),
        _ => panic!("{p:?}"),
    };
    *state.bases.lock().unwrap() = [Err(gone()), Ok(BASE.into())].into();
    let keep = Keep::default();
    let (o, _) = read(&cache, &state, &keep, ask(9)).await;
    assert_eq!(
        why(&o.base),
        "GitHub has no commit of this diff's base or head in this repo, \
         or the token cannot see it"
    );
    let mut lost = ask(9);
    lost.id.number = 99;
    let (o, _) = read(&cache, &state, &keep, lost).await;
    let Part::Failed(why) = &o.blamed else {
        panic!("{o:?}")
    };
    assert!(why.contains("the PR is not in the cache"), "{why}");
}
