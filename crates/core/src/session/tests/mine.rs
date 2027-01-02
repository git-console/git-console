//! `gic watch mine` (#670): the loop on the shared schedule, with the
//! paused clock: what it asks in an hour, how it shares with the TUI and
//! with another loop, and how it ends.

use std::future::pending;

use gic_proto::ReviewDecision;
use serde_json::Value;

use super::*;
use crate::events::ActivityPage;
use crate::session::mine::{self, Ended, Plan};

type Records = Arc<Mutex<Vec<Value>>>;

fn plan(timeout: Duration) -> Plan {
    Plan {
        after: None,
        interval_secs: mine::ACTIVE_SECS,
        timeout_ms: timeout.as_millis() as u64,
        spent_ms: 0,
    }
}

/// PR `number` of mine, with a known head, green CI and `review`.
fn my_pr(number: u64, review: ReviewDecision) -> PrRecord {
    let mut p = waiting_pr(number);
    p.author_login = Some("me".into());
    p.details.as_mut().unwrap().review_decision = Some(review);
    p
}

/// A host where `prs` are mine, each with a detail, and no repo has news.
fn host(prs: Vec<PrRecord>) -> Arc<State> {
    let state = Arc::new(State::default());
    // Newest update first, as the loop asks for them.
    let details = prs.iter().rev().map(|p| Ok(detail(p.clone())));
    (state.details.lock().unwrap()).extend(details);
    *state.fallback.lock().unwrap() = Some(prs);
    *state.waiting_of.lock().unwrap() = Some(Default::default());
    let quiet = || Ok(ActivityPage::NotModified);
    (state.activity.lock().unwrap()).extend(std::iter::repeat_with(quiet).take(5000));
    let tip = crate::landed::DefaultTip {
        repo: None,
        branch: "main".into(),
        committed_at_ms: clock() - ms_of(24 * 60 * MIN),
    };
    (state.default_tips.lock().unwrap()).extend((0..50).map(|_| Ok(Some(tip.clone()))));
    state
}

/// Run the loop with `connect` until it ends; its records so far are in
/// `out` also while it runs.
async fn run(
    (state, cache, dir): (&Arc<State>, &Cache, &Dir),
    more: Vec<Make>,
    plan: Plan,
    stop: impl Future<Output = Ended>,
    out: &Records,
) -> Result<Ended> {
    let (connect, _) = connects(more);
    let connected = Connected {
        provider: Fake(state.clone()),
        cache: cache.clone(),
        label: "me@github.com".into(),
    };
    let setup = mine::Setup {
        state_dir: dir.0.clone(),
        ..Default::default()
    };
    let out = out.clone();
    let emit = async move |r: Value| {
        out.lock().unwrap().push(r);
        true
    };
    mine::run(connected, connect, setup, plan, clock, stop, emit).await
}

/// A detail of `pr` as the host gives it.
fn detail(pr: PrRecord) -> PrDetailRecord {
    let mut d = detail_of(pr.number, "SUCCESS");
    d.pr = pr;
    d
}

/// `clock()` is 30 minutes after a good sync of my PRs, and another gic's
/// sync of them failed with `error` 10 s ago; no try for `wait` more.
async fn failed_elsewhere(cache: &Cache, error: &Error, wait: Duration) {
    let mine = crate::next::Source::Mine.section();
    let prs = vec![my_pr(1, ReviewDecision::ReviewRequired)];
    seed_in(cache, &mine, prs, 30 * MIN).await;
    let (at, next) = (clock() - 10_000, clock() + ms_of(wait));
    let stored = cache.record_section_failure(mine.key, at, error, Some(next));
    stored.await.unwrap();
}

fn of(out: &Records, kind: &str) -> Vec<Value> {
    let out = out.lock().unwrap();
    out.iter().filter(|r| r["type"] == kind).cloned().collect()
}

/// The `state` records' states, in order.
fn states(out: &Records) -> Vec<String> {
    (of(out, "state").iter())
        .map(|r| r["state"].as_str().unwrap().to_owned())
        .collect()
}

/// The `change` records' kinds, in order.
fn changes(out: &Records) -> Vec<String> {
    (of(out, "change").iter())
        .map(|r| r["kind"].as_str().unwrap().to_owned())
        .collect()
}

fn searches(state: &State) -> Vec<i64> {
    state.calls.lock().unwrap().clone()
}

fn world_reads(state: &State) -> usize {
    state.activity_calls.lock().unwrap().len()
}

/// The API budget of ADR 0015 (amended 2026-12-10), counted: 20 open PRs
/// of mine in 5 repos, with nothing new. An hour at 60 s asks 60 searches
/// and each repo's activity 60 times (a 304 costs no point); the next,
/// quiet, hour 12. Each PR's detail is asked for once, not each round.
#[tokio::test(start_paused = true)]
async fn an_hour_of_twenty_changes_stays_in_its_budget() {
    fresh_clock();
    let dir = Dir::new("mine-budget");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let prs: Vec<PrRecord> = (1..=20)
        .map(|n| {
            let mut p = my_pr(n, ReviewDecision::ReviewRequired);
            let repo = 1 + n % 5;
            p.repo.db_id = repo;
            p.repo.node_id = format!("R_{repo}");
            p.repo.full_name = format!("org/app{repo}");
            p
        })
        .collect();
    let state = host(prs.clone());
    let links: Vec<_> = prs
        .iter()
        .map(|p| crate::provider::IssueLinks {
            node_id: p.node_id.clone(),
            links: Default::default(),
        })
        .collect();
    (state.links.lock().unwrap()).extend((0..50).map(|_| Ok(links.clone())));
    let (out, start) = (Records::default(), clock());
    // What each kind of request was asked, so far.
    let asked = || {
        [
            ("searches", searches(&state).len()),
            ("activity (REST, 304)", world_reads(&state)),
            ("branch tips", state.default_tip_calls.lock().unwrap().len()),
            ("details", state.detail_batches.lock().unwrap().len()),
            ("issue links", state.links_calls.lock().unwrap().len()),
            (
                "waiting workflows",
                state.waiting_calls.lock().unwrap().len(),
            ),
            ("file lists", state.file_calls.lock().unwrap().len()),
            ("rollups", state.rollups_calls.lock().unwrap().len()),
            ("states", state.state_calls.lock().unwrap().len()),
        ]
    };
    let hour = 60 * MIN;
    let watched = run(
        (&state, &cache, &dir),
        vec![],
        plan(2 * hour),
        pending(),
        &out,
    );
    let mut watched = std::pin::pin!(watched);
    let first = tokio::select! {
        ended = &mut watched => panic!("ended early: {ended:?}"),
        () = tokio::time::sleep(hour - SEC) => asked(),
    };
    let ended = watched.await;
    assert_eq!(ended.unwrap(), Ended::Timeout);
    let both = asked();
    println!("the first hour: {first:?}\nboth hours: {both:?}");
    assert_eq!(first[0].1, 60, "one search a minute: {first:?}");
    assert_eq!(first[1].1, 60 * 5, "each repo once a minute: {first:?}");
    assert_eq!(first[2].1, 5, "each repo's tip once a day: {first:?}");
    // 20 PRs, 3 a batch, once each.
    assert_eq!(first[3].1, 7, "{first:?}");
    let quiet = both[0].1 - first[0].1;
    assert!((11..=13).contains(&quiet), "a quiet hour: {quiet} searches");
    assert_eq!(both[3].1, 7, "no detail again without an update: {both:?}");
    // GraphQL requests: every kind but the REST activity.
    let graphql: usize = first.iter().map(|(_, n)| n).sum::<usize>() - first[1].1;
    let budget = mine::Budget::of(mine::ACTIVE_SECS, Some(20));
    assert!(
        (graphql + 3 * first[3].1) as u64 <= budget.points,
        "{graphql} GraphQL requests, 4 points a batch of details: {first:?}"
    );
    // No two reads of one slot within the floor.
    let calls = searches(&state);
    let least = calls.windows(2).map(|w| w[1] - w[0]).min().unwrap();
    assert!(least >= 60_000, "{least} ms between two searches");
    assert!(calls[0] - start < 1000, "the first read waits for nothing");
    assert_eq!(states(&out), ["github"]);
    let end = of(&out, "end").pop().unwrap();
    assert_eq!(end["outcome"], "timeout");
    assert_eq!(end["syncs"], both[0].1 + both[1].1 / 5);
}

/// An event is printed once. A later run goes on after the cursor of the
/// `end` record: no event twice, and none lost that came in between.
#[tokio::test(start_paused = true)]
async fn an_event_is_printed_once_and_the_cursor_goes_on() {
    fresh_clock();
    let dir = Dir::new("mine-once");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let asks_changes = vec![my_pr(1, ReviewDecision::ChangesRequested)];
    let out = Records::default();
    let change = async {
        tokio::time::sleep(5 * MIN).await;
        *state.fallback.lock().unwrap() = Some(asks_changes);
        pending::<Ended>().await
    };
    let at = (&state, &cache, &dir);
    let ended = run(at, vec![], plan(20 * MIN), change, &out).await;
    assert_eq!(ended.unwrap(), Ended::Timeout);
    assert_eq!(changes(&out), ["changes_requested"]);
    let change = of(&out, "change").pop().unwrap();
    assert_eq!(change["next"], "gic pr status pr:gh:7:1");
    assert_eq!(change["trust"]["integrity"], "untrusted");
    let meta = of(&out, "meta").pop().unwrap();
    assert_eq!(meta["budget"]["syncs_per_hour"], 60);
    assert!(
        meta["following"].is_null(),
        "my PRs were never read: {meta}"
    );
    let end = of(&out, "end").pop().unwrap();
    assert_eq!(end["count"], 1);

    let from = |text: &Value| Plan {
        after: Some(crate::agent::Cursor::parse(text.as_str().unwrap()).unwrap()),
        ..plan(5 * MIN)
    };
    // Between the two runs, another gic finds an approval.
    *state.fallback.lock().unwrap() = Some(vec![my_pr(1, ReviewDecision::Approved)]);
    tokio::time::sleep(2 * MIN).await;
    let later = Records::default();
    run(at, vec![], from(&end["next"]), pending(), &later)
        .await
        .unwrap();
    assert_eq!(changes(&later), ["approved"]);
    let meta_2 = of(&later, "meta").pop().unwrap();
    assert_eq!(meta_2["cursor"], end["next"]);
    assert_eq!(meta_2["following"]["mine"], 1);
    // From the first start: both, in order.
    let all = Records::default();
    run(at, vec![], from(&meta["cursor"]), pending(), &all)
        .await
        .unwrap();
    assert_eq!(changes(&all), ["changes_requested", "approved"]);

    // Another log's cursor ends the command before it prints a line.
    let gone = Records::default();
    let other = Value::from(format!("v1.{}.1", "0".repeat(32)));
    let e = run(at, vec![], from(&other), pending(), &gone)
        .await
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::CursorGone);
    assert!(gone.lock().unwrap().is_empty());
}

/// Two loops do one sync's work between them, and each prints the event
/// once. The one that read first goes on; the other says that it reads
/// the cache, once.
#[tokio::test(start_paused = true)]
async fn two_loops_do_one_syncs_work() {
    fresh_clock();
    let dir = Dir::new("mine-two");
    let caches = [(); 2].map(|()| Cache::open(&dir.0, &owner()).unwrap());
    let hosts = [(); 2].map(|()| host(vec![my_pr(1, ReviewDecision::ReviewRequired)]));
    let outs = [Records::default(), Records::default()];
    let news = async {
        tokio::time::sleep(5 * MIN + 30 * SEC).await;
        for h in &hosts {
            let prs = vec![my_pr(1, ReviewDecision::Approved)];
            *h.fallback.lock().unwrap() = Some(prs);
        }
        pending::<Ended>().await
    };
    let a = run(
        (&hosts[0], &caches[0], &dir),
        vec![],
        plan(20 * MIN),
        news,
        &outs[0],
    );
    let b = async {
        tokio::time::sleep(5 * SEC).await;
        run(
            (&hosts[1], &caches[1], &dir),
            vec![],
            plan(20 * MIN),
            pending(),
            &outs[1],
        )
        .await
    };
    let (a, b) = tokio::join!(a, b);
    assert_eq!((a.unwrap(), b.unwrap()), (Ended::Timeout, Ended::Timeout));
    let (a, b) = (searches(&hosts[0]), searches(&hosts[1]));
    assert!((19..=21).contains(&a.len()), "{} searches", a.len());
    // The second may read once more: it ends 5 s after the first.
    assert!(b.len() <= 1, "{b:?}: the first loop did the work");
    assert!(world_reads(&hosts[1]) <= 1);
    for out in &outs {
        assert_eq!(changes(out), ["approved"]);
    }
    assert_eq!(states(&outs[0]), ["github"]);
    assert_eq!(states(&outs[1])[0], "cache");
}

/// An open TUI does the work: it reads my PRs and my world more often
/// than the loop's floor, so the loop asks the host nothing and prints
/// what the TUI's passes found.
#[tokio::test(start_paused = true)]
async fn an_open_tui_does_the_work() {
    fresh_clock();
    SECTIONS.with(|s| *s.borrow_mut() = vec![crate::next::Source::Mine.section()]);
    let dir = Dir::new("mine-tui");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(dir.0.clone()));
    let [cache, cache_tui] = [(); 2].map(|()| Cache::open(&dir.0, &owner()).unwrap());
    let tui = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let (connect, _) = connects(vec![ok(&tui, &cache_tui, "me@github.com")]);
    let mut session = Run::start(None, connect);
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let out = Records::default();
    let news = async {
        tokio::time::sleep(5 * MIN).await;
        *tui.fallback.lock().unwrap() = Some(vec![my_pr(1, ReviewDecision::Approved)]);
        pending::<Ended>().await
    };
    let watched = async {
        // The TUI's world sync starts 20 s after its connect.
        tokio::time::sleep(MIN).await;
        run((&state, &cache, &dir), vec![], plan(15 * MIN), news, &out).await
    };
    let mut watched = std::pin::pin!(watched);
    let ended = loop {
        tokio::select! {
            ended = &mut watched => break ended,
            update = session.updates.recv() => assert!(update.is_some(), "the TUI ended"),
        }
    };
    assert_eq!(ended.unwrap(), Ended::Timeout);
    assert!(searches(&tui).len() >= 20, "{}", searches(&tui).len());
    assert_eq!(searches(&state).len(), 0, "the TUI read my PRs");
    assert_eq!(world_reads(&state), 0, "the TUI read my world");
    assert_eq!(states(&out), ["cache"]);
    assert_eq!(changes(&out), ["approved"]);
    assert_eq!(of(&out, "end")[0]["syncs"], 0);
}

/// A rate limit and a lost network print one `state` each, not one per
/// round; the loop asks nothing while the limit holds, and goes on.
#[tokio::test(start_paused = true)]
async fn a_limit_and_a_lost_network_are_said_once() {
    fresh_clock();
    let dir = Dir::new("mine-trouble");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let down = || {
        Err(Error::Network {
            host: "github.com".into(),
            message: "connection reset".into(),
        })
    };
    (state.answers.lock().unwrap()).extend([
        found(vec![my_pr(1, ReviewDecision::ReviewRequired)]),
        rate_limited(600),
        found(vec![my_pr(1, ReviewDecision::ReviewRequired)]),
        down(),
        down(),
        found(vec![my_pr(1, ReviewDecision::Approved)]),
    ]);
    let out = Records::default();
    let at = (&state, &cache, &dir);
    run(at, vec![], plan(90 * MIN), pending(), &out)
        .await
        .unwrap();
    assert_eq!(
        states(&out),
        ["github", "rate_limited", "github", "offline", "github"]
    );
    let limited = &of(&out, "state")[1];
    let calls = searches(&state);
    let until = limited["until_ms"].as_i64().unwrap();
    assert!((until - calls[1] - 600_000).abs() < 2000, "{limited}");
    assert!(calls[2] >= calls[1] + 600_000, "a read during the limit");
    assert_eq!(changes(&out), ["approved"], "no event lost, none twice");
}

/// The laptop sleeps for two hours: one read of each slot at wake, no
/// burst. Asleep past `--timeout`, the loop ends with no read.
#[tokio::test(start_paused = true)]
async fn a_wake_is_one_round() {
    fresh_clock();
    let dir = Dir::new("mine-sleep");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    // The wall clock jumps; tokio's does not move while asleep.
    let asleep = |hours: i64| {
        START.with(|s| {
            let (at, base) = s.get().unwrap();
            s.set(Some((at, base + hours * 3_600_000)));
        });
    };
    let seen = Mutex::new((0, 0, 0));
    let nights = async {
        tokio::time::sleep(5 * MIN + 10 * SEC).await;
        let before = searches(&state).len();
        asleep(2);
        tokio::time::sleep(50 * SEC).await;
        let woke = searches(&state).len();
        tokio::time::sleep(10 * MIN).await;
        let last = searches(&state).len();
        *seen.lock().unwrap() = (before, woke, last);
        asleep(9);
        pending::<Ended>().await
    };
    let out = Records::default();
    let at = (&state, &cache, &dir);
    let ended = run(at, vec![], plan(8 * 60 * MIN), nights, &out).await;
    assert_eq!(ended.unwrap(), Ended::Timeout);
    let (before, woke, last) = *seen.lock().unwrap();
    assert_eq!(woke - before, 1, "one read at wake");
    assert_eq!(searches(&state).len(), last, "no read after the end time");
}

/// A signal in the middle of a read: the read is dropped, its claim goes
/// back, so the next gic reads at once, and `end` has the cursor.
#[tokio::test(start_paused = true)]
async fn a_signal_gives_the_claim_back() {
    fresh_clock();
    let dir = Dir::new("mine-signal");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let (_hold, gate) = oneshot::channel();
    *state.gate.lock().unwrap() = Some(gate);
    let key = crate::next::Source::Mine.section().key;
    let held = Mutex::new(None);
    let ctrl_c = async {
        tokio::time::sleep(5 * SEC).await;
        let slot = cache.schedule_state(key.clone()).await.unwrap();
        *held.lock().unwrap() = slot.next_due_at_ms;
        Ended::Signal(2)
    };
    let out = Records::default();
    let at = (&state, &cache, &dir);
    let ended = run(at, vec![], plan(60 * MIN), ctrl_c, &out).await.unwrap();
    assert_eq!((ended, ended.exit_status()), (Ended::Signal(2), 130));
    assert!(held.lock().unwrap().is_some(), "it read under a claim");
    let slot = cache.schedule_state(key).await.unwrap();
    assert_eq!(slot.next_due_at_ms, None, "the claim went back");
    let end = of(&out, "end").pop().unwrap();
    assert_eq!(end["outcome"], "interrupted");
    assert_eq!(end["next"], of(&out, "meta")[0]["cursor"]);
}

/// #1006: a reader that stops reading holds the record, not the end. The
/// signal and the end time cut the wait, and what was not printed comes
/// after the cursor.
#[tokio::test(start_paused = true)]
async fn a_reader_that_stops_reading_does_not_hold_the_end() {
    fresh_clock();
    for (name, signal, ended) in [
        ("mine-stuck-signal", 5 * MIN, Ended::Signal(2)),
        ("mine-stuck-timeout", 60 * MIN, Ended::Timeout),
    ] {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
        let stop = async {
            tokio::time::sleep(MIN).await;
            *state.fallback.lock().unwrap() =
                Some(vec![my_pr(1, ReviewDecision::ChangesRequested)]);
            tokio::time::sleep(signal).await;
            Ended::Signal(2)
        };
        let (connect, _) = connects(vec![]);
        let connected = Connected {
            provider: Fake(state.clone()),
            cache: cache.clone(),
            label: "me@github.com".into(),
        };
        let setup = mine::Setup {
            state_dir: dir.0.clone(),
            ..Default::default()
        };
        let out = Records::default();
        // It reads `meta` and the first `state`, then no more.
        let emit = async |r: Value| {
            let more = r["type"] != "change" && of(&out, "stuck").is_empty();
            out.lock().unwrap().push(if more {
                r
            } else {
                serde_json::json!({ "type": "stuck", "of": r })
            });
            more || pending().await
        };
        let began = tokio::time::Instant::now();
        let plan = plan(20 * MIN);
        let got = mine::run(connected, connect, setup, plan, clock, stop, emit).await;
        assert_eq!(got.unwrap(), ended, "{name}");
        let most = if ended == Ended::Timeout {
            20 * MIN
        } else {
            6 * MIN
        };
        assert!(began.elapsed() <= most + 5 * SEC, "{:?}", began.elapsed());
        let stuck = of(&out, "stuck");
        assert_eq!(stuck[0]["of"]["type"], "change", "{stuck:?}");
        let end = &stuck.last().unwrap()["of"];
        assert_eq!((stuck.len(), &end["type"]), (2, &"end".into()));
        assert_eq!(end["count"], 0, "a record that waits is not printed");
        // The next run prints it.
        let later = Records::default();
        let at = (&state, &cache, &dir);
        let after = Plan {
            after: Some(crate::agent::Cursor::parse(end["next"].as_str().unwrap()).unwrap()),
            ..self::plan(MIN)
        };
        run(at, vec![], after, pending(), &later).await.unwrap();
        assert_eq!(changes(&later), ["changes_requested"], "{name}");
    }
}

/// The Follow soak, 2026-12-11: the first read of 21 repos took 26
/// minutes, and the loop said nothing until it ended. It goes on beside
/// the read: it says its state, reads my PRs and prints their news. A
/// signal in the middle of both reads gives both claims back.
#[tokio::test(start_paused = true)]
async fn a_long_read_of_my_world_holds_no_news() {
    fresh_clock();
    let dir = Dir::new("mine-long-world");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    *state.activity_delay.lock().unwrap() = 30 * MIN;
    let out = Records::default();
    let before = Mutex::new((Vec::new(), Vec::new(), 0));
    let (_hold, gate) = oneshot::channel();
    let key = crate::next::Source::Mine.section().key;
    let held = Mutex::new(None);
    let ctrl_c = async {
        tokio::time::sleep(2 * MIN).await;
        let said = states(&out);
        *state.fallback.lock().unwrap() = Some(vec![my_pr(1, ReviewDecision::ChangesRequested)]);
        tokio::time::sleep(3 * MIN).await;
        *before.lock().unwrap() = (said, changes(&out), world_reads(&state));
        // The next search hangs.
        *state.gate.lock().unwrap() = Some(gate);
        tokio::time::sleep(2 * MIN).await;
        let slot = cache.schedule_state(key.clone()).await.unwrap();
        *held.lock().unwrap() = slot.next_due_at_ms;
        Ended::Signal(2)
    };
    let at = (&state, &cache, &dir);
    let ended = run(at, vec![], plan(60 * MIN), ctrl_c, &out).await.unwrap();
    assert_eq!(ended, Ended::Signal(2));
    let (said, news, reads) = before.lock().unwrap().clone();
    assert_eq!(said, ["github"], "it says where the news comes from");
    assert_eq!(news, ["changes_requested"]);
    assert_eq!(reads, 1, "the one read of my world still runs");
    assert!(searches(&state).len() >= 4, "my PRs go on being read");
    assert!(held.lock().unwrap().is_some(), "a search ran too");
    // Both claims went back: the next gic reads at once.
    let slot = cache.schedule_state(key).await.unwrap();
    assert_eq!(slot.next_due_at_ms, None, "the claim of my PRs went back");
    let next = cache.claim_events(clock(), clock() + 60_000, false).await;
    assert!(next.unwrap(), "the claim of my world went back");
}

/// A follow file that cannot be read is never "none chosen": the loop
/// says so once and runs no pass, since a pass would find every chosen
/// change gone. Once it can be read, the news comes.
#[tokio::test(start_paused = true)]
async fn an_unreadable_follow_file_holds_the_news() {
    fresh_clock();
    let dir = Dir::new("mine-follow-file");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let at = (&state, &cache, &dir);
    let first = Records::default();
    run(at, vec![], plan(MIN), pending(), &first).await.unwrap();
    let file = crate::follows::file(&dir.0, cache.account());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{ not json").unwrap();
    *state.fallback.lock().unwrap() = Some(vec![my_pr(1, ReviewDecision::Approved)]);
    let out = Records::default();
    let repaired = async {
        tokio::time::sleep(10 * MIN).await;
        assert_eq!(changes(&out), [""; 0], "no pass without the choices");
        std::fs::write(&file, r#"{"version":1,"follows":{}}"#).unwrap();
        pending::<Ended>().await
    };
    run(at, vec![], plan(20 * MIN), repaired, &out)
        .await
        .unwrap();
    let meta = of(&out, "meta").pop().unwrap();
    assert!(meta["following"].is_null(), "not known: {meta}");
    let said = meta["follows_error"].as_str().unwrap();
    assert!(!said.contains(dir.0.to_str().unwrap()), "no path: {said}");
    assert_eq!(states(&out), ["follow_file", "github"]);
    assert_eq!(changes(&out), ["approved"]);
}

/// #665: a refused token is read again once, and the loop goes on. One
/// that is refused again ends it with that error, after an `end` record
/// with the cursor.
#[tokio::test(start_paused = true)]
async fn a_refused_token_is_read_again_once() {
    let refused = || {
        Err(Error::Auth {
            message: "github.com rejected the token".into(),
            remediation: "Run `gh auth login` again.".into(),
        })
    };
    for again in [false, true] {
        fresh_clock();
        let dir = Dir::new(&format!("mine-token-{again}"));
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
        (state.answers.lock().unwrap()).push_back(refused());
        let renewed = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
        if again {
            (renewed.answers.lock().unwrap()).push_back(refused());
        }
        let makes = vec![ok(&renewed, &cache, "me@github.com")];
        let out = Records::default();
        let at = (&state, &cache, &dir);
        let ended = run(at, makes, plan(5 * MIN), pending(), &out).await;
        let end = of(&out, "end").pop().unwrap();
        assert!(end["next"].is_string(), "{end}");
        assert_eq!(searches(&state).len(), 1);
        if again {
            assert_eq!(ended.unwrap_err().code(), ErrorCode::Auth);
            assert_eq!(end["outcome"], "error");
            assert_eq!(searches(&renewed).len(), 1);
        } else {
            assert_eq!(ended.unwrap(), Ended::Timeout);
            assert!(searches(&renewed).len() >= 4);
            assert_eq!(states(&out), ["github"]);
        }
    }
}

/// A token refused to the search beside a long read of my world: no
/// search again with it, no `host_error`, and once that read ends the
/// token is read again and my PRs at once.
#[tokio::test(start_paused = true)]
async fn a_token_refused_beside_a_long_read_is_read_again_after_it() {
    fresh_clock();
    let dir = Dir::new("mine-token-beside");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    *state.activity_delay.lock().unwrap() = 10 * MIN;
    let renewed = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let out = Records::default();
    let before = Mutex::new((0, 0));
    let refuse = async {
        tokio::time::sleep(90 * SEC).await;
        (state.answers.lock().unwrap()).push_back(Err(Error::Auth {
            message: "github.com rejected the token".into(),
            remediation: "Run `gh auth login` again.".into(),
        }));
        tokio::time::sleep(5 * MIN).await;
        *before.lock().unwrap() = (searches(&state).len(), searches(&renewed).len());
        tokio::time::sleep(4 * MIN).await;
        pending::<Ended>().await
    };
    let makes = vec![ok(&renewed, &cache, "me@github.com")];
    let at = (&state, &cache, &dir);
    let ended = run(at, makes, plan(15 * MIN), refuse, &out).await;
    assert_eq!(ended.unwrap(), Ended::Timeout);
    let (with_old, with_new) = *before.lock().unwrap();
    assert!(with_old >= 2, "the search ran beside the read");
    assert_eq!(with_new, 0, "the read of my world still ran");
    assert_eq!(searches(&state).len(), with_old, "no search after it");
    assert!(searches(&renewed).len() >= 4);
    assert_eq!(states(&out), ["github"]);
}

/// `--interval` and more open PRs only make the search slower, and the
/// points stay under the cap at any number of PRs.
#[test]
fn the_budget_follows_the_interval_and_the_size() {
    let of = |secs, prs| {
        let b = mine::Budget::of(secs, prs);
        (
            b.mine_interval_secs,
            b.syncs,
            b.quiet_syncs,
            b.details,
            b.points,
        )
    };
    assert_eq!(of(60, None), (60, 60, 12, 260, 580));
    assert_eq!(of(60, Some(20)), (60, 60, 12, 260, 1000));
    assert_eq!(of(600, Some(20)), (600, 6, 6, 98, 190));
    assert_eq!(of(60, Some(100)), (140, 25, 12, 155, 975));
    assert_eq!(of(60, Some(500)), (292, 12, 12, 116, 976));
    for prs in 0..1500 {
        let b = mine::Budget::of(mine::ACTIVE_SECS, Some(prs));
        assert!(b.points <= mine::POINTS_CAP, "{prs} PRs: {b:?}");
        assert!(b.syncs >= 9, "{prs} PRs still come: {b:?}");
    }
}

/// Review of #1003, 4: a search reads 25 PRs a page, so 100 and 520 open
/// PRs cost 4 and 21 points a search. The loop then searches less often,
/// and an hour's requests stay under the cap, also with issue links due at
/// each read (the fake gives none).
#[tokio::test(start_paused = true)]
async fn many_open_prs_stay_under_the_cap() {
    for (n, pages) in [(100_u64, 4_u32), (520, 21)] {
        fresh_clock();
        let dir = Dir::new(&format!("mine-many-{n}"));
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let prs = (1..=n).map(|i| my_pr(i, ReviewDecision::ReviewRequired));
        let state = host(prs.collect());
        state.walk_pages.store(pages, Ordering::SeqCst);
        let out = Records::default();
        let at = (&state, &cache, &dir);
        run(at, vec![], plan(60 * MIN), pending(), &out)
            .await
            .unwrap();
        let read = state.lanes_of("search_prs").len();
        let searched = searches(&state).len();
        assert_eq!(read, searched * pages as usize);
        let details = state.detail_batches.lock().unwrap().len();
        let points = read
            + 4 * details
            + state.waiting_calls.lock().unwrap().len()
            + state.links_calls.lock().unwrap().len()
            + state.file_calls.lock().unwrap().len()
            + state.state_calls.lock().unwrap().len();
        let budget = mine::Budget::of(mine::ACTIVE_SECS, Some(n));
        println!("{n} PRs: {searched} searches, {points} points, {budget:?}");
        assert!(
            points as u64 <= mine::POINTS_CAP,
            "{n} PRs: {points} points"
        );
        // The first search does not know the number yet.
        assert!(searched as u64 <= budget.syncs + 2, "{n} PRs: {searched}");
        assert!(searched as u64 >= budget.syncs, "{n} PRs: {searched}");
        // `meta` of the next run knows it, and what the limit holds out.
        let out = Records::default();
        run(at, vec![], plan(SEC), pending(), &out).await.unwrap();
        let meta = of(&out, "meta").pop().unwrap();
        assert_eq!(meta["budget"]["open_prs"], n, "{meta}");
        assert_eq!(meta["budget"]["points_per_hour_cap"], 1000);
        let secs = &meta["budget"]["mine_interval_secs"];
        assert_eq!(*secs, budget.mine_interval_secs);
        let held_out = n.saturating_sub(crate::followed::LIMIT as u64);
        assert_eq!(meta["following"]["held_out"], held_out, "{meta}");
    }
}

/// Review of #1003, 1: an error of the cache ends the loop with the cursor
/// in `end`: a run without it would lose what was not printed.
#[tokio::test(start_paused = true)]
async fn an_error_of_the_cache_keeps_the_cursor() {
    fresh_clock();
    let dir = Dir::new("mine-cache-error");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let broken = async {
        tokio::time::sleep(5 * MIN).await;
        let rename = "ALTER TABLE change_events RENAME TO away";
        let done = cache.call(move |conn| {
            (conn.execute_batch(rename)).map_err(|e| Error::cache("break the log", e))
        });
        done.await.unwrap();
        pending::<Ended>().await
    };
    let out = Records::default();
    let at = (&state, &cache, &dir);
    let e = run(at, vec![], plan(20 * MIN), broken, &out)
        .await
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cache);
    let end = of(&out, "end").pop().unwrap();
    assert_eq!(end["outcome"], "error");
    let next = end["next"].as_str().expect("the cursor stays");
    let meta = of(&out, "meta").pop().unwrap();
    let log = |v: &str| v.rsplit_once('.').unwrap().0.to_owned();
    assert_eq!(log(next), log(meta["cursor"].as_str().unwrap()));
}

/// Review of #1003, 2: a batch of details that fails is no answer. It is
/// asked for again, after longer waits, `state` says that it keeps
/// failing, and the detail comes in the end.
#[tokio::test(start_paused = true)]
async fn a_failed_detail_is_asked_for_again() {
    fresh_clock();
    let dir = Dir::new("mine-detail-fails");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let mine = my_pr(1, ReviewDecision::ReviewRequired);
    let state = host(vec![mine.clone()]);
    let down = || {
        Err(Error::Host {
            host: "github.com".into(),
            message: "HTTP 502: bad gateway".into(),
        })
    };
    *state.details.lock().unwrap() = [down(), down(), Ok(detail(mine))].into();
    let out = Records::default();
    let at = (&state, &cache, &dir);
    run(at, vec![], plan(30 * MIN), pending(), &out)
        .await
        .unwrap();
    let calls = state.detail_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 3, "until GitHub answered, then no more");
    assert!(calls[1] - calls[0] >= 60_000, "{calls:?}");
    assert!(calls[2] - calls[1] >= 5 * 60_000, "{calls:?}");
    assert_eq!(states(&out), ["github", "details_failing", "github"]);
    assert_eq!(of(&out, "state")[1]["details_failing"], 1);
    let behind = cache.follow_details_behind(Default::default(), clock());
    assert!(behind.await.unwrap().is_empty(), "the detail is stored");
}

/// Review of #1003, 3: another gic's search failed, and that gic has quit.
/// The loop waits out the shared backoff; meanwhile it says `offline` with
/// the age of the last good read, not that all is well.
#[tokio::test(start_paused = true)]
async fn a_failure_of_another_gic_is_said() {
    fresh_clock();
    let dir = Dir::new("mine-elsewhere");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let error = Error::Network {
        host: "github.com".into(),
        message: "connection reset".into(),
    };
    let good = clock() - ms_of(30 * MIN);
    failed_elsewhere(&cache, &error, 10 * MIN).await;
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let out = Records::default();
    let start = clock();
    let at = (&state, &cache, &dir);
    run(at, vec![], plan(15 * MIN), pending(), &out)
        .await
        .unwrap();
    assert_eq!(states(&out), ["offline", "github"]);
    assert_eq!(of(&out, "state")[0]["mine_read_ms"], good);
    let first = searches(&state)[0] - start;
    assert!(
        first >= ms_of(10 * MIN),
        "{first}: before the backoff ended"
    );
}

/// The same for my world: another gic tried its repo and failed. An
/// attempt is no good read.
#[tokio::test(start_paused = true)]
async fn a_repo_that_failed_for_another_gic_is_said() {
    fresh_clock();
    let dir = Dir::new("mine-repo-elsewhere");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let mine = crate::next::Source::Mine.section();
    let prs = vec![my_pr(1, ReviewDecision::ReviewRequired)];
    seed_in(&cache, &mine, prs.clone(), 5 * SEC).await;
    let tried = cache.record_events_failure(7, clock() - 5000, "no answer".into());
    tried.await.unwrap();
    let state = host(prs);
    let out = Records::default();
    let at = (&state, &cache, &dir);
    run(at, vec![], plan(MIN), pending(), &out).await.unwrap();
    assert_eq!(searches(&state).len() + world_reads(&state), 0);
    assert_eq!(states(&out), ["repos_failing"]);
    let said = of(&out, "state").pop().unwrap();
    assert_eq!(said["repos_failing"], 1);
    assert!(said["world_read_ms"].is_null(), "never read well: {said}");
}

/// Review of #1003, 8: a change muted while a sync runs. The pass after
/// the sync goes by the file as it is then.
#[tokio::test(start_paused = true)]
async fn a_choice_made_during_a_sync_counts_for_its_pass() {
    fresh_clock();
    let dir = Dir::new("mine-choice");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let at = (&state, &cache, &dir);
    let first = Records::default();
    run(at, vec![], plan(MIN), pending(), &first).await.unwrap();
    *state.fallback.lock().unwrap() = Some(vec![my_pr(1, ReviewDecision::Approved)]);
    tokio::time::sleep(2 * MIN).await;
    let (open, gate) = oneshot::channel();
    *state.gate.lock().unwrap() = Some(gate);
    let file = crate::follows::file(&dir.0, cache.account());
    let muted = async {
        tokio::time::sleep(5 * SEC).await;
        let choice = crate::follows::Choice {
            how: crate::follows::How::Mute,
            at_ms: clock(),
        };
        let key = crate::follows::Key::Pr(pr_id(1));
        crate::follows::choose(&file, &key, Some(choice)).unwrap();
        open.send(()).unwrap();
        pending::<Ended>().await
    };
    let out = Records::default();
    run(at, vec![], plan(MIN), muted, &out).await.unwrap();
    assert_eq!(searches(&state).len(), 2, "one sync in this run");
    assert_eq!(changes(&out), [""; 0], "the PR was muted before the pass");
}

/// Review of #1003, 7: the clock goes back an hour, and the loop reads on.
#[tokio::test(start_paused = true)]
async fn a_clock_step_back_stops_no_read() {
    fresh_clock();
    let dir = Dir::new("mine-clock");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    let seen = Mutex::new((0, 0));
    let back = async {
        tokio::time::sleep(5 * MIN + 10 * SEC).await;
        let before = searches(&state).len();
        START.with(|s| {
            let (at, base) = s.get().unwrap();
            s.set(Some((at, base - 3_600_000)));
        });
        tokio::time::sleep(5 * MIN).await;
        *seen.lock().unwrap() = (before, searches(&state).len());
        Ended::Signal(2)
    };
    let at = (&state, &cache, &dir);
    let out = Records::default();
    run(at, vec![], plan(60 * MIN), back, &out).await.unwrap();
    let (before, after) = *seen.lock().unwrap();
    assert!(after >= before + 3, "{before}, then {after} searches");
}

/// Review of #1003, 11: a second rate limit is said with its own end.
#[tokio::test(start_paused = true)]
async fn a_second_limit_is_said_with_its_end() {
    fresh_clock();
    let dir = Dir::new("mine-two-limits");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = host(vec![my_pr(1, ReviewDecision::ReviewRequired)]);
    (state.answers.lock().unwrap()).extend([rate_limited(600), rate_limited(600)]);
    let out = Records::default();
    let at = (&state, &cache, &dir);
    run(at, vec![], plan(30 * MIN), pending(), &out)
        .await
        .unwrap();
    assert_eq!(states(&out), ["rate_limited", "rate_limited", "github"]);
    let until = |i: usize| of(&out, "state")[i]["until_ms"].as_i64().unwrap();
    assert!(until(1) >= until(0) + 600_000);
}
