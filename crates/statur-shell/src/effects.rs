//! The effect worker: the part of the shell that carries out the open effect entries of the outbox, with leases
//! (CONC-008, CONC-010), hands their attempts to handlers and writes their results or failures (FIRE-007, FIRE-011).
//!
//! So far it only keeps the open effect entries that the outbox hands it: those found by the outbox scan at start
//! and those created by firings. Leases, handlers and answers follow; they extend [`Command`], [`Event`] and
//! [`Effects`] without changing the rest of the machine. An answer it writes goes through the store thread like any
//! other write; after the commit the machine must get `Event::Closed` for the entry, which wakes the instance and
//! drops the entry here.

use statur_store::{Effect, OutboxId};
use std::collections::BTreeMap;

/// What the effect worker asks the driver to do. None yet.
#[derive(Debug)]
pub enum Command {}

/// What the driver tells the effect worker. None yet.
#[derive(Debug)]
pub enum Event {}

/// The state of the effect worker.
#[derive(Debug, Default)]
pub struct Effects {
    open: BTreeMap<OutboxId, Effect>,
}

impl Effects {
    /// Takes the open effect entry `id`. An entry admitted twice (from a scan and from its firing) is kept once.
    pub fn admit(&mut self, id: OutboxId, effect: Effect) -> Vec<Command> {
        self.open.insert(id, effect);
        Vec::new()
    }

    /// Drops entry `id`, which a token has closed.
    pub fn close(&mut self, id: OutboxId) {
        self.open.remove(&id);
    }

    pub fn handle(&mut self, event: Event) -> Vec<Command> {
        match event {}
    }

    /// The open effect entries it holds, in id order.
    pub fn open(&self) -> impl Iterator<Item = (&OutboxId, &Effect)> {
        self.open.iter()
    }

    /// Whether it waits for nothing that the driver must deliver: no write, no handler, no wake-up.
    pub fn is_quiet(&self) -> bool {
        true
    }
}
