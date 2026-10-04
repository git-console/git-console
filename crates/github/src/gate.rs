//! One request at a time, with a gap between starts, and the user first
//! (NEX-154). GitHub asks for serial requests, so only one is in flight.
//! A request the user waits for (`Lane::User`) goes before every waiting
//! background request; within a lane, requests go in arrival order.
//!
//! The order is decided only when the gate is free and the gap has passed,
//! so a user request that comes during the gap still goes first.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use ngt_core::provider::Lane;
use tokio::sync::Notify;
use tokio::time::Instant;

pub(crate) struct Gate {
    gap: Duration,
    state: Mutex<State>,
    /// Woken when the gate frees or a waiter leaves.
    changed: Notify,
}

#[derive(Default)]
struct State {
    busy: bool,
    last_start: Option<Instant>,
    next_ticket: u64,
    user: VecDeque<u64>,
    background: VecDeque<u64>,
}

impl State {
    /// The waiter whose turn is next.
    fn first(&self) -> Option<u64> {
        self.user.front().or(self.background.front()).copied()
    }

    fn remove(&mut self, ticket: u64) {
        self.user.retain(|t| *t != ticket);
        self.background.retain(|t| *t != ticket);
    }
}

/// The right to send one request. The gate frees when it drops.
pub(crate) struct Permit<'a> {
    gate: &'a Gate,
    /// How long the request waited for its turn.
    pub waited: Duration,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.gate.lock().busy = false;
        self.gate.changed.notify_waiters();
    }
}

/// A place in the queue. A request dropped while it waits (a newer
/// request replaced it) leaves the queue, so the next one is not stuck.
struct Place<'a> {
    gate: &'a Gate,
    ticket: u64,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.gate.lock().remove(self.ticket);
        self.gate.changed.notify_waiters();
    }
}

enum Turn {
    Go,
    /// First in line; the gap ends then.
    At(Instant),
    /// Another request is in flight or goes first.
    Wait,
}

impl Gate {
    pub(crate) fn new(gap: Duration) -> Self {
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

    /// Wait for this request's turn.
    pub(crate) async fn enter(&self, lane: Lane) -> Permit<'_> {
        let asked = Instant::now();
        let place = {
            let mut st = self.lock();
            let ticket = st.next_ticket;
            st.next_ticket += 1;
            match lane {
                Lane::User => st.user.push_back(ticket),
                Lane::Background => st.background.push_back(ticket),
            }
            Place { gate: self, ticket }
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
                    // Leaves the queue; the permit now holds the gate.
                    drop(place);
                    return Permit {
                        gate: self,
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
