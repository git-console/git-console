//! One request in flight per lane, with a gap between starts in each lane
//! (NEX-154, NEX-169). A request the user waits for (`Lane::User`) never
//! waits for a background request: at most one of each is in flight, two
//! in all. GitHub asks for serial requests and caps concurrent ones at
//! 100; a background search page takes up to 6 s, and the user waited
//! that long behind one (founder decision, NEX-169). Background requests
//! go in arrival order. In the user lane the newest ask goes first
//! (`provider::turn`, NEX-169): a diff opened while the PR's detail is
//! still being read does not wait for the detail's next reads. Within one
//! ask, arrival order holds. In the background lane, the next page of
//! the walk on screen goes first (`provider::as_walk`, NEX-220): a queued
//! prefetch ran between two pages and held the next rows for a second.
//!
//! The order is decided only when the lane is free and its gap has
//! passed.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use gic_core::provider::Lane;
use tokio::sync::Notify;
use tokio::time::Instant;

pub(crate) struct Gate {
    user: Line,
    background: Line,
}

/// One lane: one request in flight; the others wait, the highest turn
/// first and then in arrival order. In the background lane the walk on
/// screen has turn 1, every other request 0.
struct Line {
    gap: Duration,
    state: Mutex<State>,
    /// Woken when the lane frees or a waiter leaves.
    changed: Notify,
}

#[derive(Default)]
struct State {
    busy: bool,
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

/// The right to send one request. Its lane frees when it drops.
pub(crate) struct Permit<'a> {
    line: &'a Line,
    /// How long the request waited for its turn.
    pub waited: Duration,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.line.lock().busy = false;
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
        self.line.lock().waiting.retain(|(_, t)| *t != self.ticket);
        self.line.changed.notify_waiters();
    }
}

enum Turn {
    Go,
    /// First in line; the gap ends then.
    At(Instant),
    /// Another request of this lane is in flight or goes first.
    Wait,
}

impl Gate {
    pub(crate) fn new(gap: Duration) -> Self {
        Self {
            user: Line::new(gap),
            background: Line::new(gap),
        }
    }

    /// Wait for this request's turn in its lane.
    pub(crate) async fn enter(&self, lane: Lane) -> Permit<'_> {
        match lane {
            Lane::User => self.user.enter(gic_core::provider::turn()).await,
            // The walk on screen, then arrival order.
            Lane::Background => {
                let turn = u64::from(gic_core::provider::walking());
                self.background.enter(turn).await
            }
        }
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

    /// The state stays consistent at every step, so a poisoned lock is
    /// still good.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn enter(&self, turn: u64) -> Permit<'_> {
        let asked = Instant::now();
        let place = {
            let mut st = self.lock();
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
                let mut st = self.lock();
                let now = Instant::now();
                match st.last_start.map(|t| t + self.gap) {
                    _ if st.busy || st.first() != Some(place.ticket) => Turn::Wait,
                    Some(at) if at > now => Turn::At(at),
                    _ => {
                        st.busy = true;
                        st.last_start = Some(now);
                        Turn::Go
                    }
                }
            };
            match turn {
                Turn::Go => {
                    // Leaves the queue; the permit now holds the lane.
                    drop(place);
                    return Permit {
                        line: self,
                        waited: asked.elapsed(),
                    };
                }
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
