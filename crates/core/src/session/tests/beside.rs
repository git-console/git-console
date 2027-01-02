//! #63: a list of hundreds of PRs takes minutes to read. A section the
//! user opens meanwhile is read at once, and the long read goes on.

use super::*;

/// The first section, on screen, reads a list of 100 PRs: 5 pages with a
/// gap of 20 s. The second was read `mine_ago` before now (`None`: never).
async fn long_read(
    name: &str,
    mine_ago: Option<Duration>,
) -> (Run, Arc<State>, Cache, Dir, [Section; 2]) {
    fresh_clock();
    let (queue, mine) = two_sections();
    let dir = Dir::new(name);
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    if let Some(ago) = mine_ago {
        seed_in(&cache, &mine, vec![pr(207)], ago).await;
    }
    let state = Arc::new(State::default());
    *state.page_gap.lock().unwrap() = 20 * SEC;
    *state.fallback_of.lock().unwrap() = vec![
        ("author:@me", vec![pr(207), pr(208)]),
        ("review-requested:@me", (1..=100).map(pr).collect()),
    ];
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.until(|u| matches!(u, Update::Section(v) if v.prs.len() == 10))
        .await;
    (run, state, cache, dir, [queue, mine])
}

fn asked(state: &State) -> Vec<String> {
    state.queries.lock().unwrap().clone()
}

/// The section's stored rows, and whether its last read was whole.
async fn stored(cache: &Cache, section: &Section) -> (usize, Option<bool>) {
    let view = cache
        .section(section.key.clone(), LIST_LIMIT)
        .await
        .unwrap();
    (view.prs.len(), view.sync.and_then(|s| s.complete))
}

fn last_syncing(seen: &[Update]) -> Option<bool> {
    seen.iter().rev().find_map(|u| match u {
        Update::Syncing(on) => Some(*on),
        _ => None,
    })
}

async fn until_rows(run: &mut Run, section: &Section, rows: usize) {
    let key = section.key.clone();
    run.until(|u| matches!(u, Update::Section(v) if v.key == key && v.prs.len() == rows))
        .await;
}

/// The section opened meanwhile is read within a second, and the long
/// read still stores all its rows, as one whole read.
#[tokio::test(start_paused = true)]
async fn a_section_opened_during_a_long_read_is_read_at_once() {
    let (mut run, state, cache, _dir, [queue, mine]) = long_read("beside-opened", None).await;
    let (opened, from) = (clock(), run.seen.len());
    run.send(Command::Show(1)).await;
    until_rows(&mut run, &mine, 2).await;
    run.sync_done().await;
    assert!(clock() - opened < 1_000, "{} ms", clock() - opened);
    assert_eq!(stored(&cache, &mine).await, (2, Some(true)));
    assert_eq!(stored(&cache, &queue).await.0, 10, "the long read runs");
    // It never said that nothing reads before its rows were there.
    let false_at = run.seen[from..]
        .iter()
        .position(|u| matches!(u, Update::Syncing(false)));
    let rows_at = run.seen[from..]
        .iter()
        .position(|u| matches!(u, Update::Section(v) if v.key == mine.key && v.prs.len() == 2));
    assert!(rows_at < false_at, "{rows_at:?} {false_at:?}");

    tokio::time::sleep(90 * SEC).await;
    run.drain();
    assert_eq!(stored(&cache, &queue).await, (100, Some(true)));
    assert_eq!(last_section(&run.seen).key, mine.key);
    let of_queue = asked(&state)
        .iter()
        .filter(|q| **q == queue.search_query())
        .count();
    assert_eq!(of_queue, 1, "one read of the long list");
    run.quit().await;
}

/// The user goes back before the long read ends: it is in the slot
/// again, its next pages show, and it is not read twice.
#[tokio::test(start_paused = true)]
async fn going_back_shows_the_long_read_go_on() {
    let (mut run, state, cache, _dir, [queue, mine]) = long_read("beside-back", None).await;
    run.send(Command::Show(1)).await;
    until_rows(&mut run, &mine, 2).await;
    run.sync_done().await;
    run.send(Command::Show(0)).await;
    run.until(|u| matches!(u, Update::Syncing(true))).await;
    for rows in [35, 60, 85, 100] {
        until_rows(&mut run, &queue, rows).await;
    }
    run.sync_done().await;
    assert_eq!(stored(&cache, &queue).await, (100, Some(true)));
    assert_eq!(asked(&state).len(), 2);
    run.quit().await;
}

/// A section with fresh data is not read: the view stops to say that it
/// reads, though the long read goes on.
#[tokio::test(start_paused = true)]
async fn a_fresh_section_says_that_nothing_reads_it() {
    let (mut run, state, cache, _dir, [queue, _]) =
        long_read("beside-fresh", Some(Duration::from_secs(5))).await;
    let opened = clock();
    run.send(Command::Show(1)).await;
    run.sync_done().await;
    assert!(clock() - opened < 1_000);
    assert!(asked(&state).iter().all(|q| *q == queue.search_query()));
    assert!(stored(&cache, &queue).await.0 < 100, "it still runs");
    run.quit().await;
}

/// `r` in the section opened meanwhile does not wait either, also when
/// its data was fresh.
#[tokio::test(start_paused = true)]
async fn r_does_not_wait_for_another_sections_read() {
    let (mut run, _state, cache, _dir, [queue, mine]) =
        long_read("beside-r", Some(Duration::from_secs(5))).await;
    run.send(Command::Show(1)).await;
    run.sync_done().await;
    let pressed = clock();
    run.send(Command::Refresh).await;
    until_rows(&mut run, &mine, 2).await;
    assert!(clock() - pressed < 1_000, "{} ms", clock() - pressed);
    assert!(stored(&cache, &queue).await.0 < 100, "it still runs");
    run.quit().await;
}

/// `R` while a section is read beside: each other section syncs once more,
/// and no section is read twice at a time.
#[tokio::test(start_paused = true)]
async fn a_round_waits_for_the_read_beside() {
    let (mut run, state, cache, _dir, [queue, mine]) = long_read("beside-round", None).await;
    run.send(Command::Show(1)).await;
    until_rows(&mut run, &mine, 2).await;
    run.sync_done().await;
    tokio::time::sleep(6 * SEC).await;
    run.send(Command::SyncSections).await;
    run.until(|u| matches!(u, Update::Syncing(true))).await;
    run.sync_done().await;
    tokio::time::sleep(SEC).await;
    assert!(stored(&cache, &queue).await.0 < 100);
    assert_eq!(asked(&state).len(), 2 + 1, "the long list waits");
    until_sync_of(&cache, &queue).await;
    tokio::time::sleep(SEC).await;
    // The section on screen also syncs on its own meanwhile.
    let of_queue: Vec<bool> = asked(&state)
        .iter()
        .map(|q| *q == queue.search_query())
        .collect();
    assert_eq!(of_queue.iter().filter(|q| **q).count(), 2, "once more");
    run.quit().await;
}

/// A section opened while a round of `R` reads another one has its turn
/// of the round then: the round does not read it again.
#[tokio::test(start_paused = true)]
async fn a_round_reads_a_section_opened_meanwhile_once() {
    fresh_clock();
    let (queue, mine) = two_sections();
    let dir = Dir::new("beside-turn");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(207), pr(208)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    tokio::time::sleep(6 * SEC).await;
    // The round's read of the long list takes 20 s, less than the time to
    // the next sync of a section by itself.
    *state.page_gap.lock().unwrap() = 5 * SEC;
    let long = found((1..=100).map(pr).collect());
    state.answers.lock().unwrap().push_back(long);
    let before = asked(&state).len();
    run.send(Command::SyncSections).await;
    tokio::time::sleep(6 * SEC).await;
    run.send(Command::Show(1)).await;
    until_rows(&mut run, &mine, 2).await;
    tokio::time::sleep(19 * SEC).await;
    assert_eq!(
        asked(&state)[before..],
        [queue.search_query(), mine.search_query()]
    );
    run.quit().await;
}

/// Wait until the whole list of `section` is stored.
async fn until_sync_of(cache: &Cache, section: &Section) {
    while stored(cache, section).await.1 != Some(true) {
        tokio::time::sleep(SEC).await;
    }
}

/// The read beside ends before the one of the section on screen: the view
/// still says that it reads.
#[tokio::test(start_paused = true)]
async fn the_end_of_the_read_beside_ends_no_other() {
    let (mut run, state, cache, _dir, [queue, mine]) = long_read("beside-first", None).await;
    let (gate, wait) = oneshot::channel();
    *state.gate.lock().unwrap() = Some(wait);
    run.send(Command::Show(1)).await;
    until_sync_of(&cache, &queue).await;
    tokio::time::sleep(SEC).await;
    run.drain();
    assert_eq!(stored(&cache, &mine).await, (0, None));
    assert_eq!(last_syncing(&run.seen), Some(true));
    gate.send(()).unwrap();
    until_rows(&mut run, &mine, 2).await;
    run.sync_done().await;
    run.quit().await;
}

/// Quitting gives back both claims: the next start reads both at once.
#[tokio::test(start_paused = true)]
async fn quitting_gives_back_the_claim_of_the_read_beside() {
    let (mut run, state, cache, _dir, [queue, mine]) = long_read("beside-quit", None).await;
    let (_gate, wait) = oneshot::channel();
    *state.gate.lock().unwrap() = Some(wait);
    run.send(Command::Show(1)).await;
    until_rows(&mut run, &mine, 0).await;
    run.until(|u| matches!(u, Update::Syncing(true))).await;
    run.quit().await;
    for section in [queue, mine] {
        let held = cache.schedule_state(section.key.clone()).await.unwrap();
        assert_eq!(held.next_due_at_ms, None, "{}", section.title);
    }
}

/// The token is refused in the section on screen: the read beside stops
/// with it, and never blocks the new token.
#[tokio::test(start_paused = true)]
async fn a_new_token_ends_the_read_beside() {
    fresh_clock();
    let (queue, mine) = two_sections();
    let dir = Dir::new("beside-token");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let (old, new) = (Arc::new(State::default()), Arc::new(State::default()));
    *old.page_gap.lock().unwrap() = 20 * SEC;
    *new.fallback.lock().unwrap() = Some(vec![pr(207)]);
    old.answers
        .lock()
        .unwrap()
        .push_back(found((1..=100).map(pr).collect()));
    old.answers.lock().unwrap().push_back(Err(Error::Auth {
        message: "the token was refused".into(),
        remediation: "Run `gh auth login`.".into(),
    }));
    let (connect, count) = connects(vec![
        ok(&old, &cache, "me@github.com"),
        ok(&new, &cache, "me@github.com"),
    ]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    until_rows(&mut run, &queue, 10).await;
    run.send(Command::Show(1)).await;
    until_rows(&mut run, &mine, 1).await;
    run.sync_done().await;
    assert_eq!(count.load(Ordering::SeqCst), 2, "one reconnect");
    let rows = stored(&cache, &queue).await;
    tokio::time::sleep(90 * SEC).await;
    run.drain();
    assert_eq!(stored(&cache, &queue).await, rows, "nothing more is read");
    assert_eq!(rows.1, None, "never a whole read");
    let held = cache.schedule_state(queue.key.clone()).await.unwrap();
    assert!(held.next_due_at_ms.is_none(), "its claim is given back");
    assert_eq!(last_syncing(&run.seen), Some(false));
    run.quit().await;
}

/// More sections than places beside the slot: the next one waits for one
/// of them, and every list is read.
#[tokio::test(start_paused = true)]
async fn only_some_reads_go_on_beside() {
    fresh_clock();
    let sections: Vec<Section> = (0..6)
        .map(|i| Section::new(&format!("S{i}"), &format!("is:open label:l{i}")).unwrap())
        .collect();
    SECTIONS.with(|s| *s.borrow_mut() = sections.clone());
    let dir = Dir::new("beside-many");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.page_gap.lock().unwrap() = 20 * SEC;
    *state.fallback.lock().unwrap() = Some((1..=30).map(pr).collect());
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    until_rows(&mut run, &sections[0], 10).await;
    for (i, section) in sections.iter().enumerate().skip(1) {
        run.send(Command::Show(i)).await;
        if i <= MAX_BESIDE {
            until_rows(&mut run, section, 10).await;
        }
    }
    tokio::time::sleep(SEC).await;
    assert_eq!(asked(&state).len(), 1 + MAX_BESIDE);
    until_sync_of(&cache, &sections[5]).await;
    for (i, section) in sections.iter().enumerate() {
        // The fifth was only passed by.
        let want = if i == 4 { (0, None) } else { (30, Some(true)) };
        assert_eq!(stored(&cache, section).await, want, "{i}");
    }
    run.quit().await;
}
