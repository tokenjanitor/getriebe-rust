//! The timer service: the part of the shell that waits for the deadlines of the open timer entries of the outbox and
//! writes their timer tokens (TIME-001, TIME-002).
//!
//! It holds the open timer entries that the outbox hands it: those found by the outbox scan at start, so that every
//! open timer is taken up again after a restart, and those created by firings. It reads no clock. It asks the driver
//! to tell it the time once the clock of the engine reaches the earliest deadline it waits for
//! ([`Command::WakeAt`]), and when the driver does ([`Event::Now`]), it asks for the token of every entry whose
//! deadline has been reached ([`Command::Answer`]), never of one whose deadline lies after the time it was told.
//!
//! The deadline is the one stored in the entry, computed by the net core from the timestamps of the firing that
//! requested the timer (NET-008); the token carries it as its timestamp, so a chain of timers does not drift by the
//! time the engine was down (TIME-002). The store writes the token and closes the entry in one transaction, only if
//! the entry is still open (STORE-010). The service asks for the token of an entry once; after the commit the machine
//! gets `Event::Closed` for the entry, which wakes the instance and drops the entry here, and after a refusal
//! `Event::AnswerRefused`, which drops it too. A token whose commit is lost in a crash is asked for again after the
//! restart, because the scan finds the entry still open. Only the timer service writes timer tokens: `Engine::answer`
//! refuses them, since the store knows no clock and would accept one before its deadline.
//!
//! A firing that withdraws a timer closes its entry (FIRE-012); its commit names the entry, and the machine drops it
//! here (`Timers::close`), so the service passes over it: it asks for no token, and if it had asked already, the store
//! refuses the token as closed (STORE-010). Either way, whichever commits first wins: the token, after which the
//! firing that would have withdrawn it fails the version check and is computed again on the token, or the withdraw.

use getriebe_core::net::Timestamp;
use getriebe_store::OutboxId;
use std::collections::{BTreeMap, BTreeSet};

/// What the timer service asks the driver to do.
#[derive(Debug)]
pub enum Command {
    /// Write the timer token of entry `id` (`Answer::Timer`), which closes the entry. After the commit the machine
    /// must get `Event::Closed(id)`; after a refusal, `Event::AnswerRefused`.
    Answer(OutboxId),
    /// Tell the timer service the time ([`Event::Now`]) once the clock reaches `at`. Of several requests not yet
    /// served, the earliest counts. The driver may also tell it earlier or later; it never asks for a token early.
    WakeAt(Timestamp),
}

/// What the driver tells the timer service.
#[derive(Debug)]
pub enum Event {
    /// The time of the clock of the engine (TIME-001).
    Now(Timestamp),
}

/// An open timer entry: its inbox place and its deadline (NET-008).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timer {
    pub place: usize,
    pub deadline: Timestamp,
}

/// The state of the timer service.
#[derive(Debug, Default)]
pub struct Timers {
    /// The open timer entries whose token it has not asked for yet.
    waiting: BTreeMap<OutboxId, Timer>,
    /// The entries whose token it has asked for, until the machine learns the outcome.
    answering: BTreeSet<OutboxId>,
}

impl Timers {
    /// Takes the open timer entry `id`. An entry admitted twice (from a scan and from its firing) is kept once, and an
    /// entry whose token it has asked for already is not taken again (TIME-002).
    pub fn admit(&mut self, id: OutboxId, timer: Timer) -> Vec<Command> {
        if self.answering.contains(&id) {
            return Vec::new();
        }
        self.waiting.insert(id, timer);
        vec![Command::WakeAt(timer.deadline)]
    }

    /// Drops entry `id`, which a token or a withdraw has closed, or whose token the store refused.
    pub fn close(&mut self, id: OutboxId) {
        self.waiting.remove(&id);
        self.answering.remove(&id);
    }

    pub fn handle(&mut self, event: Event) -> Vec<Command> {
        let Event::Now(now) = event;
        // TIME-002: not before the deadline, and once.
        let due: Vec<OutboxId> = self
            .waiting
            .iter()
            .filter(|(_, t)| t.deadline <= now)
            .map(|(&id, _)| id)
            .collect();
        let mut out = Vec::new();
        for id in due {
            self.waiting.remove(&id);
            self.answering.insert(id);
            out.push(Command::Answer(id));
        }
        if let Some(next) = self.next_deadline() {
            out.push(Command::WakeAt(next));
        }
        out
    }

    /// Whether it holds entry `id`: waits for its deadline or has asked for its token.
    pub fn holds(&self, id: OutboxId) -> bool {
        self.waiting.contains_key(&id) || self.answering.contains(&id)
    }

    /// The earliest deadline it waits for.
    pub fn next_deadline(&self) -> Option<Timestamp> {
        self.waiting.values().map(|t| t.deadline).min()
    }

    /// The open timer entries whose deadline it waits for, in id order.
    pub fn waiting(&self) -> impl Iterator<Item = (&OutboxId, &Timer)> {
        self.waiting.iter()
    }

    /// The entries whose token it has asked for and whose outcome the machine has not learnt yet.
    pub fn answering(&self) -> impl Iterator<Item = &OutboxId> {
        self.answering.iter()
    }

    /// Whether it waits for nothing that the driver must deliver: no token is under way. A deadline in the future
    /// waits for the clock, which is outside.
    pub fn is_quiet(&self) -> bool {
        self.answering.is_empty()
    }
}
