//! Section sync against a model (NEX-92 part 5, ADR 0023). Random host
//! changes, fetch outcomes and clock steps run against the real
//! `sync_section` and a small model of what the cache must hold. After
//! each step the cache must agree with the model and stay sound.
//!
//! The model is the rule set, written plainly:
//! - A failed fetch changes no member and no row, and says it failed.
//! - A complete fetch makes the members exactly what the host listed.
//! - An incomplete fetch adds what it saw. It drops the unseen members
//!   that the host says are no longer open, if the state read works. The
//!   host gives no state for a hidden PR: it stays.
//! - A fetch that read every page and missed only hidden PRs drops every
//!   unseen member that is not hidden, if the state read works (NEX-140).
//! - A fetch that started before the last good one, by less than a clock
//!   step, changes no member (a late answer).
//! - A row's update time never goes back.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;

use super::*;
use crate::provider::Hidden;
use crate::time::CLOCK_STEP_MS;

/// PRs 1 to `PRS` exist on the host at some point.
const PRS: u64 = 6;
const MINUTE: i64 = 60_000;

thread_local! {
    static NOW: Cell<i64> = const { Cell::new(0) };
}

fn model_clock() -> i64 {
    NOW.with(Cell::get)
}

#[derive(Clone, Copy, Debug)]
enum Failure {
    RateLimited,
    Denied,
    Offline,
    Broken,
}

#[derive(Clone, Copy, Debug)]
enum Outcome {
    Complete,
    /// Only the open PRs whose bit is set in `seen` come back.
    Incomplete {
        seen: u8,
    },
    /// Like `Incomplete`, and the host says rows were hidden: the open
    /// PRs not seen. With `read_all`, those are the only ones missing.
    Hidden {
        seen: u8,
        read_all: bool,
    },
    Fails(Failure),
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Open(u64),
    Close(u64),
    /// The PR changes on the host: a newer update time.
    Touch(u64),
    Sync {
        outcome: Outcome,
        states_fail: bool,
    },
    /// A complete fetch that started `minutes` ago, before the last host
    /// changes (`ago` of them), and answers late with what it read then.
    LateSync {
        ago: usize,
        minutes: i64,
    },
    Wait {
        minutes: i64,
    },
    /// The machine's clock goes back.
    Back {
        minutes: i64,
    },
}

fn outcome() -> impl Strategy<Value = Outcome> {
    prop_oneof![
        3 => Just(Outcome::Complete),
        2 => any::<u8>().prop_map(|seen| Outcome::Incomplete { seen }),
        2 => (any::<u8>(), any::<bool>())
            .prop_map(|(seen, read_all)| Outcome::Hidden { seen, read_all }),
        2 => prop_oneof![
            Just(Failure::RateLimited),
            Just(Failure::Denied),
            Just(Failure::Offline),
            Just(Failure::Broken),
        ]
        .prop_map(Outcome::Fails),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        2 => (1..=PRS).prop_map(Step::Open),
        1 => (1..=PRS).prop_map(Step::Close),
        1 => (1..=PRS).prop_map(Step::Touch),
        5 => (outcome(), any::<bool>())
            .prop_map(|(outcome, states_fail)| Step::Sync { outcome, states_fail }),
        // Under the clock-step margin: a slow fetch, not a clock step.
        1 => (1usize..=3, 1i64..=14).prop_map(|(ago, minutes)| Step::LateSync { ago, minutes }),
        2 => (1i64..=90).prop_map(|minutes| Step::Wait { minutes }),
        // Under and over the clock-step margin (15 minutes).
        1 => prop_oneof![Just(5i64), Just(20), Just(60)]
            .prop_map(|minutes| Step::Back { minutes }),
    ]
}

/// Which unseen members a successful fetch drops, if the state read works.
#[derive(Debug)]
enum Drops {
    None,
    /// Those the host says are no longer open.
    Closed,
    /// Every one but these hidden PRs (NEX-140).
    AllBut(BTreeSet<u64>),
}

/// What the host holds, and what the cache must hold.
#[derive(Debug, Default)]
struct Model {
    now: i64,
    /// The latest `now` so far: stored times must not pass it.
    max_now: i64,
    /// Host: open or not, and the update time, per PR that exists.
    open: BTreeMap<u64, bool>,
    updated: BTreeMap<u64, i64>,
    /// The host before each change, oldest first.
    history: Vec<(BTreeMap<u64, bool>, BTreeMap<u64, i64>)>,
    /// Cache: members with when a sync last saw them.
    members: BTreeMap<u64, i64>,
    /// Cache: each stored row's update time.
    stored: BTreeMap<u64, i64>,
    last_synced: Option<i64>,
    last_attempt: Option<i64>,
    /// The newest sync failed.
    failed: bool,
}

impl Model {
    /// Remember the host before a change, for late answers.
    fn changing(&mut self) {
        self.history.push((self.open.clone(), self.updated.clone()));
    }

    /// A fetch that started at `started`, before the newest one by less
    /// than a clock step, is older news: it changes no sync state.
    fn late(started: i64, newest: Option<i64>) -> bool {
        newest.is_some_and(|last| started < last && last - started <= CLOCK_STEP_MS)
    }

    /// A failed fetch that started at `started` says so, unless it is
    /// older news than the last sync or the last attempt.
    fn failed_at(&mut self, started: i64) {
        if !Self::late(started, self.last_synced) && !Self::late(started, self.last_attempt) {
            self.failed = true;
            self.last_attempt = Some(self.last_attempt.map_or(started, |a| a.max(started)));
        }
    }

    /// Apply a successful fetch that started at `started` and listed these
    /// PRs with their update times.
    fn fetched(
        &mut self,
        started: i64,
        listed: &[(u64, i64)],
        complete: bool,
        drops: &Drops,
        states_fail: bool,
    ) {
        for (n, updated) in listed {
            let stored = self.stored.entry(*n).or_insert(i64::MIN);
            *stored = (*stored).max(*updated);
        }
        if Self::late(started, self.last_synced) {
            return;
        }
        for (n, _) in listed {
            let seen = self.members.entry(*n).or_insert(started);
            *seen = (*seen).max(started);
        }
        if complete {
            self.members
                .retain(|n, _| listed.iter().any(|(m, _)| m == n));
        }
        self.last_synced = Some(started);
        // Its error stays when a newer attempt failed.
        if Self::late(started, self.last_attempt) {
            self.last_attempt = self.last_attempt.max(Some(started));
        } else {
            self.last_attempt = Some(started);
            self.failed = false;
        }
        if states_fail {
            return;
        }
        match drops {
            Drops::None => {}
            Drops::Closed => {
                let open = &self.open;
                self.members
                    .retain(|n, seen| *seen >= started || open.get(n) == Some(&true));
            }
            Drops::AllBut(hidden) => self
                .members
                .retain(|n, seen| *seen >= started || hidden.contains(n)),
        }
    }
}

/// The open PRs of a host state, with their update times; with `seen`,
/// only those whose bit is set.
fn listed(
    open: &BTreeMap<u64, bool>,
    updated: &BTreeMap<u64, i64>,
    seen: Option<u8>,
) -> Vec<(u64, i64)> {
    open.iter()
        .filter(|(n, open)| **open && seen.is_none_or(|s| s & (1 << (**n - 1)) != 0))
        .map(|(n, _)| (*n, updated[n]))
        .collect()
}

fn records(listed: &[(u64, i64)]) -> Vec<PrRecord> {
    listed
        .iter()
        .map(|(n, updated)| PrRecord {
            updated_at_ms: *updated,
            ..pr(*n)
        })
        .collect()
}

fn failure(f: Failure) -> Error {
    let host = "github.com".to_owned();
    match f {
        Failure::RateLimited => Error::RateLimited {
            host,
            retry_after_secs: 60,
        },
        Failure::Denied => Error::Auth {
            message: "the token was refused".into(),
            remediation: "Run `gh auth login`.".into(),
        },
        Failure::Offline => Error::Network {
            host,
            message: "timed out".into(),
        },
        Failure::Broken => Error::Host {
            host,
            message: "unexpected answer".into(),
        },
    }
}

/// Run `steps` and check the cache after each one.
fn run(steps: &[Step], case: u64) -> std::result::Result<(), TestCaseError> {
    // The shared helpers (`owner`, `seed`) read the tests' own clock.
    fresh_clock();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = Dir::new(&format!("model-{case}"));
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let queue = Section::review_queue();
    let keys = vec![queue.key.clone()];
    let mut model = Model {
        now: 1_800_000_000_000,
        max_now: 1_800_000_000_000,
        ..Model::default()
    };
    let mut touched = 1_000;
    for (i, step) in steps.iter().enumerate() {
        match *step {
            Step::Open(n) => {
                model.changing();
                model.open.insert(n, true);
                touched += 1;
                model.updated.entry(n).or_insert(touched);
            }
            Step::Close(n) => {
                model.changing();
                if let Some(open) = model.open.get_mut(&n) {
                    *open = false;
                }
            }
            Step::Touch(n) => {
                model.changing();
                if model.updated.contains_key(&n) {
                    touched += 1;
                    model.updated.insert(n, touched);
                }
            }
            Step::Wait { minutes } => model.now += minutes * MINUTE,
            Step::Back { minutes } => model.now -= minutes * MINUTE,
            Step::LateSync { ago, minutes } => {
                let (open, updated) = model
                    .history
                    .len()
                    .checked_sub(ago)
                    .map_or((BTreeMap::new(), BTreeMap::new()), |at| {
                        model.history[at].clone()
                    });
                let then = listed(&open, &updated, None);
                let started = model.now - minutes * MINUTE;
                let state = Arc::new(State::default());
                state
                    .answers
                    .lock()
                    .unwrap()
                    .push_back(found(records(&then)));
                NOW.with(|c| c.set(started));
                let _ = rt.block_on(sync_section(
                    &Fake(state),
                    &cache,
                    &queue,
                    &keys,
                    model_clock,
                    0,
                ));
                model.fetched(started, &then, true, &Drops::None, false);
            }
            Step::Sync {
                outcome,
                states_fail,
            } => {
                let started = model.now;
                let all = listed(&model.open, &model.updated, None);
                let (got, complete) = match outcome {
                    Outcome::Fails(_) | Outcome::Complete => (all.clone(), true),
                    Outcome::Incomplete { seen } | Outcome::Hidden { seen, .. } => {
                        (listed(&model.open, &model.updated, Some(seen)), false)
                    }
                };
                // The open PRs the host hides: it gives no state for them.
                let hidden: BTreeSet<u64> = match outcome {
                    Outcome::Hidden { .. } => all
                        .iter()
                        .map(|(n, _)| *n)
                        .filter(|n| !got.iter().any(|(m, _)| m == n))
                        .collect(),
                    _ => BTreeSet::new(),
                };
                let drops = match outcome {
                    Outcome::Fails(_) | Outcome::Complete => Drops::None,
                    Outcome::Hidden { read_all: true, .. } => Drops::AllBut(hidden.clone()),
                    Outcome::Incomplete { .. } | Outcome::Hidden { .. } => Drops::Closed,
                };
                let answer = match outcome {
                    Outcome::Fails(f) => Err(failure(f)),
                    _ => Ok(SearchResult {
                        total: all.len() as u64,
                        complete,
                        prs: records(&got),
                        hidden: matches!(outcome, Outcome::Hidden { .. }).then(|| Hidden {
                            count: 1,
                            why: "an organization hides rows".into(),
                            hint: "Sign in with SSO.".into(),
                        }),
                        read_all: complete
                            || matches!(outcome, Outcome::Hidden { read_all: true, .. }),
                    }),
                };
                let state = Arc::new(State::default());
                state.answers.lock().unwrap().push_back(answer);
                // The host's state of every PR it has.
                let states = if states_fail {
                    Err(failure(Failure::Offline))
                } else {
                    Ok(model
                        .open
                        .iter()
                        .filter(|(n, _)| !hidden.contains(n))
                        .map(|(n, open)| {
                            let s = if *open {
                                PrState::Open
                            } else {
                                PrState::Closed
                            };
                            (format!("PR_{n}"), Some(s))
                        })
                        .collect())
                };
                state.states.lock().unwrap().push_back(states);
                NOW.with(|c| c.set(started));
                let _ = rt.block_on(sync_section(
                    &Fake(state),
                    &cache,
                    &queue,
                    &keys,
                    model_clock,
                    0,
                ));
                match outcome {
                    Outcome::Fails(_) => model.failed_at(started),
                    _ => model.fetched(started, &got, complete, &drops, states_fail),
                }
            }
        }
        model.max_now = model.max_now.max(model.now);
        check(&rt, &cache, &dir, &queue, &model, i, step)?;
    }
    Ok(())
}

fn check(
    rt: &tokio::runtime::Runtime,
    cache: &Cache,
    dir: &Dir,
    queue: &Section,
    model: &Model,
    i: usize,
    step: &Step,
) -> std::result::Result<(), TestCaseError> {
    let view = rt.block_on(cache.section(queue.key.clone(), 100)).unwrap();
    let members: BTreeSet<u64> = view.prs.iter().map(|p| p.id.number).collect();
    let want: BTreeSet<u64> = model.members.keys().copied().collect();
    prop_assert_eq!(&members, &want, "members after step {} ({:?})", i, step);
    for p in &view.prs {
        prop_assert_eq!(
            p.updated_at_ms,
            model.stored[&p.id.number],
            "update time of #{} after step {} ({:?})",
            p.id.number,
            i,
            step
        );
    }
    if let Step::Sync { .. } | Step::LateSync { .. } = step {
        let error = view.sync.as_ref().and_then(|s| s.last_error.as_ref());
        prop_assert_eq!(
            error.is_some(),
            model.failed,
            "the error after step {} ({:?}): {:?}",
            i,
            step,
            error
        );
    }
    let path = Cache::file_path(&dir.0, &owner().account);
    let info = crate::cache::inspect::inspect(&path, false, model.max_now).unwrap();
    let integrity = info.integrity;
    prop_assert!(integrity.problems.is_empty(), "{:?}", integrity.problems);
    prop_assert!(
        integrity.broken_refs.is_empty(),
        "{:?}",
        integrity.broken_refs
    );
    prop_assert!(
        integrity.future_times.is_empty(),
        "{:?}",
        integrity.future_times
    );
    Ok(())
}

static CASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

proptest! {
    // Each case opens a cache: 256 cases of up to 24 steps take about 6 s
    // locally, 48 s on CI. 48 cases missed a planted bug (an older answer
    // overwriting newer fields) in some runs; 3,000 found it within 31.
    // PR runs take 64 cases; the daily run on main takes all 256 (#939).
    // A failure prints its smallest steps: run them as a plain test.
    #![proptest_config(ProptestConfig {
        cases: crate::test_scale::cases(256),
        ..ProptestConfig::default()
    })]
    #[test]
    fn section_sync_keeps_the_cache_true(steps in prop::collection::vec(step(), 1..24)) {
        let case = CASE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        run(&steps, case)?;
    }
}
