//! The timer service: the part of the shell that waits for the deadlines of the open timer entries of the outbox,
//! given the time of the injected clock, and writes their timer tokens (TIME-001, TIME-002).
//!
//! So far it only keeps the open timer entries that the outbox hands it: those found by the outbox scan at start and
//! those created by firings. The clock, the deadlines and the timer tokens follow; they extend [`Command`],
//! [`Event`] and [`Timers`] without changing the rest of the machine. A timer token it writes goes through the store
//! thread like any other write; after the commit the machine must get `Event::Closed` for the entry, which wakes the
//! instance and drops the entry here.

use statur_core::net::Timestamp;
use statur_store::OutboxId;
use std::collections::BTreeMap;

/// What the timer service asks the driver to do. None yet.
#[derive(Debug)]
pub enum Command {}

/// What the driver tells the timer service. None yet.
#[derive(Debug)]
pub enum Event {}

/// An open timer entry: its inbox place and its deadline (NET-008).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timer {
    pub place: usize,
    pub deadline: Timestamp,
}

/// The state of the timer service.
#[derive(Debug, Default)]
pub struct Timers {
    open: BTreeMap<OutboxId, Timer>,
}

impl Timers {
    /// Takes the open timer entry `id`. An entry admitted twice (from a scan and from its firing) is kept once.
    pub fn admit(&mut self, id: OutboxId, timer: Timer) -> Vec<Command> {
        self.open.insert(id, timer);
        Vec::new()
    }

    /// Drops entry `id`, which a token has closed.
    pub fn close(&mut self, id: OutboxId) {
        self.open.remove(&id);
    }

    pub fn handle(&mut self, event: Event) -> Vec<Command> {
        match event {}
    }

    /// The open timer entries it holds, in id order.
    pub fn open(&self) -> impl Iterator<Item = (&OutboxId, &Timer)> {
        self.open.iter()
    }

    /// Whether it waits for nothing that the driver must deliver: no write and no wake-up.
    pub fn is_quiet(&self) -> bool {
        true
    }
}
