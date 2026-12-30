//! The turn of each request: which one goes next, and how many are in
//! flight (NEX-154, NEX-169, #1009).
//!
//! There are two lanes. A request the user waits for (`Lane::User`) never
//! waits for a background request. The user lane is serial, and its
//! newest ask goes first (`provider::turn`, NEX-169): a diff opened while
//! the PR's detail is still being read does not wait for the detail's
//! next reads. Within one ask, arrival order holds.
//!
//! Background requests go in arrival order. The next page of the walk on
//! screen goes first (`provider::as_walk`, NEX-220). Up to `wide` of them
//! are in flight while the last minute was light (`Spent`, #1009), else
//! one. So the first read of an empty cache and the read after a sleep
//! are fast, and long work stays serial, as GitHub asks. A rate limit
//! makes the lane serial for `CALM` (`narrow`).
//!
//! The order is decided only when a lane has a free place and its gap
//! has passed.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use gic_core::provider::Lane;
use tokio::sync::Notify;
use tokio::time::Instant;

/// GitHub allows 60 s of GraphQL CPU time in a minute, and 90 s for all
/// requests. It says to estimate it by the time the answers take. More
/// than one background request goes only while the last minute has used
/// less than this: a third of the first, and half of the second.
const LIGHT_GRAPHQL: Duration = Duration::from_secs(20);
const LIGHT_ALL: Duration = Duration::from_secs(45);
const MINUTE: Duration = Duration::from_secs(60);
/// How long the background lane stays serial after a rate limit.
const CALM: Duration = Duration::from_secs(10 * 60);

/// What a request asks. GitHub counts the two apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Graphql,
    Rest,
}

pub(crate) struct Gate {
    user: Line,
    background: Line,
    /// The most background requests in flight.
    wide: usize,
    spent: Mutex<Spent>,
}

/// The time the requests of the last minute took, in both lanes.
#[derive(Default)]
struct Spent {
    /// Each request's kind, its start, and its end once it has one.
    requests: VecDeque<(u64, Kind, Instant, Option<Instant>)>,
    next: u64,
    calm_until: Option<Instant>,
}

impl Spent {
    /// Whether the last minute left room for more than one background
    /// request at a time.
    fn light(&mut self, now: Instant) -> bool {
        self.forget(now);
        if self.calm_until.is_some_and(|t| t > now) {
            return false;
        }
        let took = |kind: Option<Kind>| -> Duration {
            self.requests
                .iter()
                .filter(|(_, k, ..)| kind.is_none_or(|kind| kind == *k))
                .map(|(_, _, start, end)| end.unwrap_or(now).saturating_duration_since(*start))
                .sum()
        };
        took(Some(Kind::Graphql)) < LIGHT_GRAPHQL && took(None) < LIGHT_ALL
    }

    /// Drop what ended more than a minute ago.
    fn forget(&mut self, now: Instant) {
        self.requests
            .retain(|(.., end)| end.is_none_or(|end| end + MINUTE > now));
    }
}

/// One lane: `width` requests in flight at most; the others wait, the
/// highest turn first and then in arrival order. In the background lane
/// the walk on screen has turn 1, every other request 0.
struct Line {
    gap: Duration,
    state: Mutex<State>,
    /// Woken when a place in the lane frees or a waiter leaves.
    changed: Notify,
}

#[derive(Default)]
struct State {
    in_flight: usize,
    last_start: Option<Instant>,
    next_ticket: u64,
    /// Waiting requests: their ask's turn, and their ticket.
    waiting: VecDeque<(u64, u64)>,
}

impl State {
    /// The waiter whose turn is next: the highest turn (the newest ask,
    /// or the walk), then the first to come.
    fn first(&self) -> Option<u64> {
        self.waiting
            .iter()
            .max_by_key(|(turn, ticket)| (*turn, std::cmp::Reverse(*ticket)))
            .map(|(_, ticket)| *ticket)
    }
}

/// The right to send one request. Its place frees when it drops.
pub(crate) struct Permit<'a> {
    gate: &'a Gate,
    line: &'a Line,
    /// Its entry in `Spent`.
    request: u64,
    /// How long the request waited for its turn.
    pub waited: Duration,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let now = Instant::now();
        let mut spent = lock(&self.gate.spent);
        if let Some(r) = spent
            .requests
            .iter_mut()
            .find(|(id, ..)| *id == self.request)
        {
            r.3 = Some(now);
        }
        drop(spent);
        lock(&self.line.state).in_flight -= 1;
        self.line.changed.notify_waiters();
    }
}

/// A place in the queue. A request dropped while it waits (a newer
/// request replaced it) leaves the queue, so the next one is not stuck.
struct Place<'a> {
    line: &'a Line,
    ticket: u64,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        lock(&self.line.state)
            .waiting
            .retain(|(_, t)| *t != self.ticket);
        self.line.changed.notify_waiters();
    }
}

enum Turn {
    Go,
    /// First in line; the gap ends then.
    At(Instant),
    /// The lane is full, or another request goes first.
    Wait,
}

/// Each state here is consistent at every step, so a poisoned lock is
/// still good.
fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Gate {
    /// `wide`: the most background requests in flight, at least one.
    pub(crate) fn new(gap: Duration, wide: usize) -> Self {
        Self {
            user: Line::new(gap),
            background: Line::new(gap),
            wide: wide.max(1),
            spent: Mutex::default(),
        }
    }

    /// Wait for this request's turn in its lane.
    pub(crate) async fn enter(&self, lane: Lane, kind: Kind) -> Permit<'_> {
        let asked = Instant::now();
        let line = match lane {
            Lane::User => {
                let line = &self.user;
                line.enter(gic_core::provider::turn(), |_| 1).await;
                line
            }
            // The walk on screen, then arrival order.
            Lane::Background => {
                let line = &self.background;
                let turn = u64::from(gic_core::provider::walking());
                line.enter(turn, |now| self.width(now)).await;
                line
            }
        };
        let now = Instant::now();
        let mut spent = lock(&self.spent);
        let request = spent.next;
        spent.next += 1;
        spent.requests.push_back((request, kind, now, None));
        drop(spent);
        Permit {
            gate: self,
            line,
            request,
            waited: now - asked,
        }
    }

    /// How many background requests may be in flight now.
    fn width(&self, now: Instant) -> usize {
        if self.wide > 1 && lock(&self.spent).light(now) {
            self.wide
        } else {
            1
        }
    }

    /// GitHub refused a request for its rate: one background request at
    /// a time for `CALM`.
    pub(crate) fn narrow(&self) {
        lock(&self.spent).calm_until = Some(Instant::now() + CALM);
    }
}

impl Line {
    fn new(gap: Duration) -> Self {
        Self {
            gap,
            state: Mutex::new(State::default()),
            changed: Notify::new(),
        }
    }

    /// Take a place in the lane. `width`: how many it has now. At least
    /// one, so a waiter always has an end of a request to wake it.
    async fn enter(&self, turn: u64, width: impl Fn(Instant) -> usize) {
        let place = {
            let mut st = lock(&self.state);
            let ticket = st.next_ticket;
            st.next_ticket += 1;
            st.waiting.push_back((turn, ticket));
            Place { line: self, ticket }
        };
        loop {
            // Registered before the state is read: a change after the read
            // still wakes this waiter.
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let turn = {
                let now = Instant::now();
                let width = width(now);
                let mut st = lock(&self.state);
                match st.last_start.map(|t| t + self.gap) {
                    _ if st.in_flight >= width || st.first() != Some(place.ticket) => Turn::Wait,
                    Some(at) if at > now => Turn::At(at),
                    _ => {
                        st.in_flight += 1;
                        st.last_start = Some(now);
                        Turn::Go
                    }
                }
            };
            match turn {
                // Leaves the queue and wakes the next one, which can have
                // a place too.
                Turn::Go => return drop(place),
                Turn::At(at) => {
                    tokio::select! {
                        () = &mut changed => {}
                        () = tokio::time::sleep_until(at) => {}
                    }
                }
                Turn::Wait => changed.await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a second background request goes at once, next to one that
    /// is in flight.
    async fn goes_beside(gate: &Gate) -> bool {
        let _one = gate.enter(Lane::Background, Kind::Rest).await;
        tokio::time::timeout(
            Duration::from_millis(1),
            gate.enter(Lane::Background, Kind::Rest),
        )
        .await
        .is_ok()
    }

    async fn spend(gate: &Gate, lane: Lane, kind: Kind, secs: u64) {
        let _permit = gate.enter(lane, kind).await;
        tokio::time::sleep(Duration::from_secs(secs)).await;
    }

    /// #1009: 20 s of GraphQL answers in a minute make the lane serial,
    /// in either lane; 45 s of any requests do too. A minute later it is
    /// wide again.
    #[tokio::test(start_paused = true)]
    async fn a_busy_minute_makes_the_background_lane_serial() {
        for (lane, kind, light, more) in [
            (Lane::Background, Kind::Graphql, 19, 2),
            (Lane::User, Kind::Graphql, 19, 2),
            (Lane::Background, Kind::Rest, 44, 2),
        ] {
            let gate = Gate::new(Duration::ZERO, 3);
            spend(&gate, lane, kind, light).await;
            assert!(goes_beside(&gate).await, "{lane:?} {kind:?}: light");
            spend(&gate, lane, kind, more).await;
            assert!(!goes_beside(&gate).await, "{lane:?} {kind:?}: busy");
            tokio::time::sleep(MINUTE).await;
            assert!(goes_beside(&gate).await, "{lane:?} {kind:?}: a minute on");
        }
    }

    /// A request still in flight counts for the time it took so far.
    #[tokio::test(start_paused = true)]
    async fn a_slow_answer_counts_before_it_ends() {
        let gate = Gate::new(Duration::ZERO, 3);
        let _slow = gate.enter(Lane::Background, Kind::Graphql).await;
        tokio::time::sleep(Duration::from_secs(21)).await;
        let second = tokio::time::timeout(
            Duration::from_millis(1),
            gate.enter(Lane::Background, Kind::Rest),
        );
        assert!(second.await.is_err());
    }

    /// A rate limit makes the lane serial for `CALM`, then it is wide.
    #[tokio::test(start_paused = true)]
    async fn the_lane_is_wide_again_after_the_calm() {
        let gate = Gate::new(Duration::ZERO, 3);
        gate.narrow();
        tokio::time::sleep(CALM - Duration::from_secs(1)).await;
        assert!(!goes_beside(&gate).await);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(goes_beside(&gate).await);
    }
}
