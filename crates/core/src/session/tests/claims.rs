//! NEX-188: a claim on the shared schedule is a write, and a write can
//! wait behind a long one. Each test holds one such write on the cache's
//! writer, as a long write before it would, and asks the session for
//! something meanwhile: the loop must answer before the write is done.

use super::*;
use crate::events::ActivityPage;

/// A synced session with PR 1, its cache, and quiet answers for its repo.
async fn session(name: &str) -> (Run, Arc<State>, Cache, Dir) {
    let dir = Dir::new(name);
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    let state = quiet();
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    (run, state, cache, dir)
}

/// Every section holds PR 1, and no repo has news.
fn quiet() -> Arc<State> {
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let same = || Ok(ActivityPage::NotModified);
    (state.activity.lock().unwrap()).extend(std::iter::repeat_with(same).take(100));
    state
}

/// The gate of a held write; it opens when this goes.
struct Held {
    asked: Option<oneshot::Receiver<()>>,
    _release: std::sync::mpsc::Sender<()>,
}

/// Hold the next write by `method`, and every write after it.
fn hold(cache: &Cache, method: &'static str) -> Held {
    let (tell, asked) = oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    cache.hold_write(method, tell, wait);
    Held {
        asked: Some(asked),
        _release: release,
    }
}

impl Held {
    /// Wait until the session asked for the write, then open a PR: the
    /// session must show it while the write waits.
    async fn answers(&mut self, run: &mut Run) {
        run.provider_started(self.asked.take().unwrap()).await;
        run.drain();
        run.send(Command::Open(pr_id(1))).await;
        run.until(|u| matches!(u, Update::Pr(_))).await;
    }
}

fn searches(state: &State) -> usize {
    state.calls.lock().unwrap().len()
}

fn world_reads(state: &State) -> usize {
    state.activity_calls.lock().unwrap().len()
}

async fn slot_end(cache: &Cache) -> Option<i64> {
    let key = Section::review_queue().key;
    cache.schedule_state(key).await.unwrap().next_due_at_ms
}

/// `r` while the claim of an `r` waits: no sync starts before the claim
/// is won, and the one that then starts answers both.
#[tokio::test(start_paused = true)]
async fn a_sections_claim_never_holds_a_command() {
    fresh_clock();
    let (mut run, state, cache, _dir) = session("claim-waits").await;
    let before = searches(&state);
    let mut held = hold(&cache, "claim_sync");
    run.send(Command::Refresh).await;
    held.answers(&mut run).await;
    run.send(Command::Refresh).await;
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Pr(_))).await;
    assert_eq!(searches(&state), before, "no sync without its claim");
    drop(held);
    run.sync_done().await;
    tokio::time::sleep(10 * SEC).await;
    run.drain();
    assert_eq!(searches(&state), before + 1, "one sync answers both");
}

/// An automatic claim waits and is lost to another process. The `r`
/// pressed meanwhile is not lost with it: it takes the slot.
#[tokio::test(start_paused = true)]
async fn r_is_kept_when_the_claim_before_it_is_lost() {
    fresh_clock();
    let (mut run, state, cache, dir) = session("claim-lost").await;
    let before = searches(&state);
    let other = Cache::open(&dir.0, &owner()).unwrap();
    let mut held = hold(&cache, "claim_sync");
    held.answers(&mut run).await;
    let key = Section::review_queue().key;
    let far = clock() + ms_of(10 * MIN);
    assert!(other.claim_sync(key, clock(), far, true).await.unwrap());
    run.send(Command::Refresh).await;
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Pr(_))).await;
    let pressed = clock();
    drop(held);
    run.sync_done().await;
    assert_eq!(searches(&state), before + 1);
    assert!(clock() - pressed < 1_000, "the slot is taken at once");
}

/// The token is refused while the claim waits: the sync asks nothing with
/// it, the slot is given back, and the `r` is answered after the one
/// reconnect.
#[tokio::test(start_paused = true)]
async fn a_claim_won_with_a_refused_token_asks_nothing() {
    fresh_clock();
    let dir = Dir::new("claim-refused");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    let (old, new) = (quiet(), quiet());
    let (connect, count) = connects(vec![
        ok(&old, &cache, "me@github.com"),
        ok(&new, &cache, "me@github.com"),
    ]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    let before = searches(&old);
    old.details.lock().unwrap().push_back(Err(Error::Auth {
        message: "the token was refused".into(),
        remediation: "Run `gh auth login`.".into(),
    }));
    (new.details.lock().unwrap()).push_back(Ok(detail_of(1, "SUCCESS")));
    let mut held = hold(&cache, "claim_sync");
    run.send(Command::Refresh).await;
    held.answers(&mut run).await;
    // The open PR's read meets the old token while the claim waits.
    saved(|| !old.detail_calls.lock().unwrap().is_empty()).await;
    drop(held);
    run.sync_done().await;
    assert_eq!(searches(&old), before, "nothing is asked with it");
    assert_eq!(searches(&new), 1);
    assert_eq!(count.load(Ordering::SeqCst), 2, "one reconnect");
}

/// A section shown while the round's first claim waits shows at once, and
/// the round goes on.
#[tokio::test(start_paused = true)]
async fn a_round_goes_on_when_another_section_is_shown() {
    fresh_clock();
    let (queue, mine) = two_sections();
    let (mut run, state, cache, _dir) = session("claim-round").await;
    let before = state.queries.lock().unwrap().len();
    let mut held = hold(&cache, "claim_sync");
    run.send(Command::SyncSections).await;
    held.answers(&mut run).await;
    run.send(Command::Show(1)).await;
    run.until(|u| matches!(u, Update::Section(v) if v.key == mine.key))
        .await;
    drop(held);
    // Less than the time to the next sync by itself.
    tokio::time::sleep(10 * SEC).await;
    run.drain();
    assert_eq!(
        state.queries.lock().unwrap()[before..],
        [queue.search_query(), mine.search_query()]
    );
}

/// `R` twice while the first claim waits: each section syncs once.
#[tokio::test(start_paused = true)]
async fn a_round_asked_twice_syncs_each_section_once() {
    fresh_clock();
    let (queue, mine) = two_sections();
    let (mut run, state, cache, _dir) = session("claim-round-twice").await;
    let before = state.queries.lock().unwrap().len();
    let mut held = hold(&cache, "claim_sync");
    run.send(Command::SyncSections).await;
    held.answers(&mut run).await;
    run.send(Command::SyncSections).await;
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Pr(_))).await;
    drop(held);
    run.sync_done().await;
    run.sync_done().await;
    tokio::time::sleep(10 * SEC).await;
    assert_eq!(
        state.queries.lock().unwrap()[before..],
        [queue.search_query(), mine.search_query()]
    );
}

/// A claim renewed while its sync runs, then set back at its end
/// (NEX-149): neither write holds a command, and the claim ends as it
/// did at first.
#[tokio::test(start_paused = true)]
async fn renewing_a_sections_claim_never_holds_a_command() {
    fresh_clock();
    let (mut run, state, cache, _dir) = session("claim-renewed").await;
    let (gate, wait) = oneshot::channel();
    *state.gate.lock().unwrap() = Some(wait);
    run.send(Command::Refresh).await;
    run.until(|u| matches!(u, Update::Syncing(true))).await;
    let first = slot_end(&cache).await.unwrap();
    let mut held = hold(&cache, "move_sync_claim");
    held.answers(&mut run).await;
    drop(held);
    let mut held = hold(&cache, "move_sync_claim");
    gate.send(()).unwrap();
    held.answers(&mut run).await;
    drop(held);
    run.sync_done().await;
    assert_eq!(slot_end(&cache).await, Some(first), "set back");
}

/// Quitting while the claim's write waits gives the slot back once the
/// write is done: the next start syncs at once (NEX-96).
#[tokio::test(start_paused = true)]
async fn quitting_gives_back_a_claim_that_waits() {
    fresh_clock();
    for (name, method) in [
        ("claim-quit", "claim_sync"),
        ("claim-quit-world", "claim_events"),
    ] {
        let (mut run, _state, cache, _dir) = session(name).await;
        let mut held = hold(&cache, method);
        held.answers(&mut run).await;
        let quit = tokio::spawn(run.quit());
        // The session takes the quit while the write waits.
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        assert!(!quit.is_finished(), "it waits to give the claim back");
        drop(held);
        quit.await.unwrap();
        if method == "claim_sync" {
            assert_eq!(slot_end(&cache).await, None);
        } else {
            // Only a free slot lets an automatic claim in.
            let soon = clock() + 1;
            assert!(cache.claim_events(clock(), soon, false).await.unwrap());
        }
    }
}

/// Quitting in the middle of a renewal: the slot holds the renewed end
/// by then, and it is given back too.
#[tokio::test(start_paused = true)]
async fn quitting_gives_back_a_claim_that_is_renewed() {
    fresh_clock();
    let (mut run, state, cache, _dir) = session("claim-quit-renewed").await;
    let (_gate, wait) = oneshot::channel();
    *state.gate.lock().unwrap() = Some(wait);
    run.send(Command::Refresh).await;
    run.until(|u| matches!(u, Update::Syncing(true))).await;
    let mut held = hold(&cache, "move_sync_claim");
    held.answers(&mut run).await;
    let quit = tokio::spawn(run.quit());
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    drop(held);
    quit.await.unwrap();
    assert_eq!(slot_end(&cache).await, None);
}

/// The world sync's claim waits: the feeds do not say that they read, and
/// an `r` in a feed pressed meanwhile is answered by that sync.
#[tokio::test(start_paused = true)]
async fn the_world_syncs_claim_never_holds_a_command() {
    fresh_clock();
    let (mut run, state, cache, _dir) = session("claim-world").await;
    run.world_synced().await;
    let before = world_reads(&state);
    let mut held = hold(&cache, "claim_events");
    let from = run.seen.len();
    held.answers(&mut run).await;
    run.send(Command::SyncEvents).await;
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Pr(_))).await;
    assert!(
        !run.seen[from..]
            .iter()
            .any(|u| matches!(u, Update::Reading(r) if r.feeds)),
        "nothing is read yet"
    );
    assert_eq!(world_reads(&state), before);
    drop(held);
    run.world_synced().await;
    tokio::time::sleep(10 * SEC).await;
    run.drain();
    assert_eq!(world_reads(&state), before + 1, "one sync answers both");
}

/// The world sync's claim renewed while it runs.
#[tokio::test(start_paused = true)]
async fn renewing_the_world_syncs_claim_never_holds_a_command() {
    fresh_clock();
    let (mut run, state, cache, _dir) = session("claim-world-renewed").await;
    run.world_synced().await;
    *state.activity_delay.lock().unwrap() = 40 * SEC;
    run.until(|u| matches!(u, Update::Reading(r) if r.feeds))
        .await;
    let mut held = hold(&cache, "move_events_claim");
    held.answers(&mut run).await;
    drop(held);
    run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
        .await;
}

/// A repo joins my world through a section: the last world claim moves,
/// so the next one is not refused. The move holds no command, and the
/// claim after it is asked after it.
#[tokio::test(start_paused = true)]
async fn moving_the_world_claim_forward_never_holds_a_command() {
    fresh_clock();
    let (mut run, state, cache, _dir) = session("claim-world-moved").await;
    run.world_synced().await;
    let mut other = pr(2);
    other.repo.db_id = 8;
    other.repo.node_id = "R_8".into();
    other.repo.full_name = "org/repo8".into();
    *state.fallback.lock().unwrap() = Some(vec![pr(1), other]);
    let mut held = hold(&cache, "move_events_claim");
    run.send(Command::Refresh).await;
    held.answers(&mut run).await;
    let joined = clock();
    drop(held);
    run.world_synced().await;
    assert!(clock() - joined < 1_000, "the new repo is read at once");
    let read = state.activity_calls.lock().unwrap().clone();
    assert!(read.iter().any(|c| c.0 == 8), "{read:?}");
}

/// The user is back: the world claim made for an away user moves, and
/// the return itself shows the section at once.
#[tokio::test(start_paused = true)]
async fn coming_back_never_waits_for_the_world_claim() {
    fresh_clock();
    let (mut run, _state, cache, _dir) = session("claim-world-back").await;
    run.send(Command::Focus(false)).await;
    run.world_synced().await;
    run.world_synced().await;
    tokio::time::sleep(MIN).await;
    let mut held = hold(&cache, "move_events_claim");
    run.send(Command::Focus(true)).await;
    held.answers(&mut run).await;
    let back = clock();
    drop(held);
    run.world_synced().await;
    assert!(clock() - back < 1_000, "the feeds are read at once");
}

/// The user is back while a world sync asked for an away user waits for
/// its claim, or runs: the next one comes at the focused pace, not 15
/// minutes later.
#[tokio::test(start_paused = true)]
async fn coming_back_during_an_away_sync_keeps_the_focused_pace() {
    fresh_clock();
    for (name, waits) in [("claim-back-runs", false), ("claim-back-waits", true)] {
        let (mut run, state, cache, _dir) = session(name).await;
        run.world_synced().await;
        run.send(Command::Focus(false)).await;
        *state.activity_delay.lock().unwrap() = 5 * SEC;
        if waits {
            let mut held = hold(&cache, "claim_events");
            run.provider_started(held.asked.take().unwrap()).await;
            run.send(Command::Focus(true)).await;
            run.send(Command::Open(pr_id(1))).await;
            run.until(|u| matches!(u, Update::Pr(_))).await;
            drop(held);
        }
        run.until(|u| matches!(u, Update::Reading(r) if r.feeds))
            .await;
        let started = clock();
        run.send(Command::Focus(true)).await;
        run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
        run.world_synced().await;
        assert!(
            clock() - started < 30_000,
            "{name}: the next sync ended {} ms after this one started",
            clock() - started
        );
        run.quit().await;
    }
}

/// The account changes while the old one's world claim waits: its slot
/// is given back, and the new account's world sync runs.
#[tokio::test(start_paused = true)]
async fn an_old_accounts_world_claim_is_given_back() {
    fresh_clock();
    let dir = Dir::new("claim-account");
    let alice = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
    let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
    seed(&alice, vec![pr(1)], 10 * MIN).await;
    let (old, new) = (quiet(), quiet());
    let (connect, _) = connects(vec![
        ok(&old, &alice, "alice@github.com"),
        ok(&new, &bob, "bob@github.com"),
    ]);
    let mut run = Run::start(Some((alice.clone(), "alice@github.com".into())), connect);
    run.sync_done().await;
    run.world_synced().await;
    let before = world_reads(&old);
    let mut held = hold(&alice, "claim_events");
    run.provider_started(held.asked.take().unwrap()).await;
    // gh's token is bob's now: alice's is refused, and the session
    // connects again.
    old.details.lock().unwrap().push_back(Err(Error::Auth {
        message: "the token was refused".into(),
        remediation: "Run `gh auth login`.".into(),
    }));
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Account { label, .. } if label == "bob@github.com"))
        .await;
    drop(held);
    run.world_synced().await;
    assert_eq!(world_reads(&old), before, "nothing is read for alice");
    assert!(world_reads(&new) > 0);
    let soon = clock() + 1;
    assert!(alice.claim_events(clock(), soon, false).await.unwrap());
}

/// The host refuses the open PR's next detail read for 10 minutes.
fn limit_the_detail(state: &State) {
    (state.details.lock().unwrap()).push_back(Err(Error::RateLimited {
        host: "github.com".into(),
        retry_after_secs: 600,
    }));
}

/// A detail read met a rate limit, and its store waits for the writer.
/// The view hears it at once, and this process asks the host nothing more
/// meanwhile: no diff, no other PR and no `:next`. Other processes wait
/// once it is stored.
#[tokio::test(start_paused = true)]
async fn a_rate_limit_holds_this_process_before_it_is_stored() {
    fresh_clock();
    let (mut run, state, cache, _dir) = session("claim-limit").await;
    run.world_synced().await;
    limit_the_detail(&state);
    let mut held = hold(&cache, "hold_sections");
    run.send(Command::Open(pr_id(1))).await;
    run.provider_started(held.asked.take().unwrap()).await;
    run.until(|u| matches!(u, Update::DetailFailed { .. }))
        .await;
    let searches_before = state.queries.lock().unwrap().len();
    run.send(Command::OpenDiff(pr_id(1))).await;
    run.until(|u| matches!(u, Update::DiffFailed { .. })).await;
    run.send(Command::Next { sync: true }).await;
    run.until(|u| matches!(u, Update::Next { syncing: true, .. }))
        .await;
    run.until(|u| matches!(u, Update::Next { syncing: false, .. }))
        .await;
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Pr(_))).await;
    run.send(Command::CiBoard).await;
    run.until(|u| matches!(u, Update::CiBoard(_))).await;
    assert_eq!(state.diff_calls.load(Ordering::SeqCst), 0, "no diff");
    assert_eq!(state.detail_calls.lock().unwrap().len(), 1, "no detail");
    assert_eq!(state.queries.lock().unwrap().len(), searches_before);
    drop(held);
    tokio::time::sleep(SEC).await;
    let key = Section::review_queue().key;
    let wait = cache.schedule_state(key).await.unwrap();
    assert!(wait.next_allowed_at_ms.is_some_and(|t| t > clock()));
}

/// A rate limit met while a claim waits: the claim is won, given back,
/// and nothing is asked.
#[tokio::test(start_paused = true)]
async fn a_claim_won_behind_a_rate_limit_asks_nothing() {
    fresh_clock();
    for (name, method) in [
        ("claim-limited", "claim_sync"),
        ("claim-limited-world", "claim_events"),
    ] {
        let (mut run, state, cache, _dir) = session(name).await;
        run.world_synced().await;
        let before = (searches(&state), world_reads(&state));
        limit_the_detail(&state);
        let mut held = hold(&cache, method);
        if method == "claim_sync" {
            run.send(Command::Refresh).await;
        }
        held.answers(&mut run).await;
        run.until(|u| matches!(u, Update::DetailFailed { .. }))
            .await;
        drop(held);
        if method == "claim_sync" {
            tokio::time::sleep(SEC).await;
            assert_eq!(slot_end(&cache).await, None, "given back");
        } else {
            // The feeds hear why. The slot is free now, not when the
            // claim runs out 15 s later.
            run.until(|u| matches!(u, Update::EventsChanged)).await;
            let soon = clock() + 1;
            assert!(cache.claim_events(clock(), soon, false).await.unwrap());
        }
        tokio::time::sleep(MIN).await;
        assert_eq!((searches(&state), world_reads(&state)), before, "{name}");
        run.quit().await;
    }
}

/// The claim's write fails: no sync starts, the session goes on, and it
/// syncs once the cache takes writes again. A longer wait set while the
/// claim waited stays.
#[tokio::test(start_paused = true)]
async fn a_claim_that_fails_never_shortens_a_wait() {
    fresh_clock();
    for (name, limited) in [("claim-fails", false), ("claim-fails-limited", true)] {
        let (mut run, state, cache, _dir) = session(name).await;
        run.world_synced().await;
        let before = searches(&state);
        let sql = |sql: &'static str| {
            cache.call(move |conn| {
                conn.execute_batch(sql)
                    .map_err(|e| Error::cache("a test's trigger", e))
            })
        };
        // No write of the schedule works, the rate limit's neither.
        sql("CREATE TRIGGER no_claims BEFORE INSERT ON sync_state
             BEGIN SELECT RAISE(ABORT, 'no'); END")
        .await
        .unwrap();
        if limited {
            limit_the_detail(&state);
        }
        let mut held = hold(&cache, "claim_sync");
        run.send(Command::Refresh).await;
        held.answers(&mut run).await;
        run.until(|u| matches!(u, Update::DetailFailed { .. }))
            .await;
        drop(held);
        tokio::time::sleep(SEC).await;
        assert_eq!(searches(&state), before, "no sync without its claim");
        sql("DROP TRIGGER no_claims").await.unwrap();
        tokio::time::sleep(MIN).await;
        let synced = searches(&state) > before;
        assert_eq!(synced, !limited, "{name}");
        run.quit().await;
    }
}
