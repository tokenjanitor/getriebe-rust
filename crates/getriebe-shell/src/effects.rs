//! The effect worker: the part of the shell that carries out the open effect entries of the outbox. It writes the
//! lease of each attempt, hands the attempt to its handler once the lease has committed, watches the lease, takes the
//! report of the handler and writes the result, or the failure token after the last attempt (CONC-008, CONC-010,
//! FIRE-003, FIRE-007, FIRE-011).
//!
//! Like the rest of the machine it has no input and output of its own. Its commands are writes for the store thread
//! (a lease, a result, a failure token), the hand-out of an attempt to a handler and notices; its events are the
//! replies of the store thread, the reports of handlers and the time of the injected clock. It reads no clock: the
//! driver reads it for every write (TIME-001, TIME-003), for the reply to a lease (the margin of CONC-010), and when
//! the earliest watched lease may have expired. That wake-up is a query ([`Effects::wake_at`]), not a command as the
//! timer service's: it changes with every lease and every expiry, and the driver asks for it after every input.
//!
//! **An entry's way.** An open entry reaches the worker from the outbox scan at start or from the commit of the firing
//! that created it, so never before that commit (FIRE-003); it may arrive twice and is kept once. An entry without an
//! attempt waits for the lease of its first attempt. When the lease has committed, the attempt goes to its handler with
//! the effect id, the attempt number and the copy of the inputs stored in the entry (FIRE-010), unless less than the
//! margin of the lease is left (CONC-010); then the lease expires unused. The last attempt is always handed out,
//! however little of its lease is left, so that the effect is executed at least once (FIRE-006). If none is left, the
//! next `Event::Now` ends it at once and writes the failure token; a result reported after that is dropped. Only a
//! crash, a store error or a shutdown between its lease and its hand-out keeps it from its handler. An entry that
//! already has an attempt, found by the scan at start, is watched until its lease expires (FIRE-006): the attempt may
//! have reached a handler before the restart, so it is not handed out again. When the lease expires, or the handler of
//! the current attempt reports an error, the attempt ends: below the attempt limit the next attempt waits for its
//! lease, with the same effect id and the same inputs; at the limit the failure token is written (CONC-008, FIRE-011).
//!
//! **Handler slots** (CONC-010). A lease is written only while a handler thread is free for the attempt: at most
//! `Config::handlers` attempts are leased and not yet handed out, or handed out and with a handler call that has not
//! returned (`Event::Returned`). So an attempt reaches its handler right after its lease has committed, never after
//! waiting for a thread, and a busy pool delays the leases instead of letting them run out. The entries that wait for
//! a lease take their turn first come, first served. A handler that runs long holds its slot; one that keeps its reply
//! and returns frees it.
//!
//! **Reports.** The first result of the current attempt is written as the result token; the store accepts it only
//! for the current attempt of an open entry (STORE-010). Every other report is dropped: one of an earlier attempt (a
//! zombie handler), a second one of the same attempt, one that arrives while a write for the entry is under way, and
//! one for an entry the worker no longer holds (FIRE-007). A result whose values the store refuses (DATA-002) is
//! dropped too, and the lease runs on. After an accepted result or failure token the machine must get
//! `Event::Closed` for the entry, as for every answering token: it wakes the instance.
//!
//! **Shutdown.** Once [`Effects::drain`] is called the worker starts nothing: no lease, no hand-out, no result. The
//! writes under way finish; what is left is found by the scan at the next start.

use getriebe_core::net::Timestamp;
use getriebe_store::{
    Accepted, Attempt, Data, Effect, EntryKind, OutboxEntry, OutboxId, StoreError, Value,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The configuration of the effect worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// The share of its lease, in percent, that must be left when an attempt would be handed out; with less, the
    /// attempt is not handed out and its lease expires (CONC-010). The last attempt is handed out regardless. Values
    /// above 100 count as 100, and 100 hands an attempt out only if the clock has not moved since its lease was
    /// written. The engine rejects a deployment with a lease that is not longer than this share of it, rounded up to a
    /// millisecond (LANG-009, `engine::lease_margin`); at 100 that is every lease.
    pub margin: u64,
    /// How many attempts may be with handlers at a time; the engine runs as many handler threads. 0 counts as 1.
    pub handlers: usize,
}

impl Default for Config {
    /// Half of the lease, four handlers.
    fn default() -> Config {
        Config {
            margin: 50,
            handlers: 4,
        }
    }
}

/// The inputs of an effect: per input variable, under its alias, its value, or `None` if it was unset (FIRE-010,
/// DATA-009). The handler sees the names of the model, not those of the net: in a copy of a multi-instance node,
/// `index` rather than `review.2.index`.
pub type Inputs = BTreeMap<String, Option<Value>>;

/// An attempt as it is handed to its handler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// The effect id, the same for every attempt (FIRE-007, FIRE-009).
    pub entry: OutboxId,
    pub attempt: Attempt,
    /// The name of the handler.
    pub handler: String,
    /// The copy of the inputs stored in the entry, under their aliases, the same for every attempt (FIRE-010,
    /// DATA-009).
    pub inputs: Inputs,
    /// The expiry of the lease of the attempt, in the time of the injected clock.
    pub expiry: Timestamp,
}

/// What a handler reports for an attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    /// The values the effect writes into result variables of its request, each under the alias of its variable
    /// (FIRE-011, DATA-009); the store writes them into the variables.
    Result(Data),
    /// The attempt failed; it ends early, as if its lease had expired (CONC-008).
    Error(String),
}

/// What the effect worker asks the driver to do.
#[derive(Debug)]
pub enum Command {
    /// Write the lease of the attempt after `attempt` of `entry`, at the time of the clock (STORE-009); answered by
    /// `Event::Leased`.
    Lease { entry: OutboxId, attempt: Attempt },
    /// Hand the attempt to its handler, on a free handler thread; its reports come back as `Event::Reported`, and the
    /// return of the handler call as `Event::Returned`.
    HandOut(Call),
    /// Write the result token of attempt `attempt` of `entry` with `values`, at the time of the clock (STORE-010,
    /// TIME-003); answered by `Event::Answered`, and if accepted, by `Event::Closed` to the machine.
    Result {
        entry: OutboxId,
        attempt: Attempt,
        values: Data,
    },
    /// Write the failure token of `entry` after its last attempt `attempt`, at the time of the clock (FIRE-011);
    /// answered like `Command::Result`.
    Fail { entry: OutboxId, attempt: Attempt },
    /// Tell the embedding.
    Notify(Notice),
}

/// What the driver tells the effect worker.
#[derive(Debug)]
pub enum Event {
    /// The reply of the store thread to `Command::Lease`, after the commit, and the time of the clock when the
    /// machine takes it.
    Leased {
        entry: OutboxId,
        result: Result<OutboxEntry, StoreError>,
        now: Timestamp,
    },
    /// A handler reported for attempt `attempt` of `entry`.
    Reported {
        entry: OutboxId,
        attempt: Attempt,
        report: Report,
    },
    /// The reply of the store thread to `Command::Result` or `Command::Fail`, after the commit.
    Answered {
        entry: OutboxId,
        result: Result<Accepted, StoreError>,
    },
    /// The handler call of attempt `attempt` of `entry` has returned, so its thread is free; the handler may still
    /// report later.
    Returned { entry: OutboxId, attempt: Attempt },
    /// The time of the clock, at or after [`Effects::wake_at`].
    Now(Timestamp),
}

/// What the effect worker tells the embedding.
#[derive(Debug)]
pub enum Notice {
    /// The attempt went to its handler, on a free handler thread.
    HandedOut { entry: OutboxId, attempt: Attempt },
    /// Less than the margin of the lease was left when the attempt would have been handed out; its lease expires
    /// unused (CONC-010). Never told for the last attempt, which is handed out regardless.
    HeldBack { entry: OutboxId, attempt: Attempt },
    /// The lease of the attempt expired.
    Expired { entry: OutboxId, attempt: Attempt },
    /// The handler of the current attempt reported an error; the attempt ends.
    HandlerFailed {
        entry: OutboxId,
        attempt: Attempt,
        message: String,
    },
    /// A report was dropped: of an earlier attempt, a duplicate, one that came while a write for the entry was under
    /// way or while the worker drains, or one for an entry that is closed or not held.
    Dropped { entry: OutboxId, attempt: Attempt },
    /// The result of the attempt was accepted.
    Accepted { entry: OutboxId, attempt: Attempt },
    /// The failure token was written after the last attempt.
    Failed { entry: OutboxId, attempt: Attempt },
    /// The store refused a write for the entry. A refused result is dropped and the lease runs on; after any other
    /// refusal the worker lets go of the entry, which the scan at the next start finds again if it is still open. A
    /// refusal because the entry is closed is not told: the entry was answered elsewhere (by the embedding through
    /// `Engine::answer`, whose caller sees the outcome), and the worker lets go of it silently.
    Refused { entry: OutboxId, error: StoreError },
}

/// Where an entry is on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The next attempt waits for its lease: for a free handler slot, or forever once the worker drains.
    Waiting,
    /// The lease of the next attempt is being written.
    Leasing,
    /// The current attempt has its lease; the worker watches its expiry.
    Leased,
    /// The result, or with `failure` the failure token, of attempt `attempt` is being written.
    Answering { attempt: Attempt, failure: bool },
}

#[derive(Debug)]
struct Entry {
    /// The entry as last committed.
    effect: Effect,
    phase: Phase,
}

/// The state of the effect worker.
#[derive(Debug, Default)]
pub struct Effects {
    config: Config,
    open: BTreeMap<OutboxId, Entry>,
    /// The entries in `Waiting`, in the order they take a slot; an id that left the phase is skipped.
    queue: VecDeque<OutboxId>,
    /// The attempts handed out whose handler call has not returned.
    calls: BTreeSet<(OutboxId, Attempt)>,
    draining: bool,
}

impl Effects {
    pub fn new(config: Config) -> Effects {
        Effects {
            config,
            open: BTreeMap::new(),
            queue: VecDeque::new(),
            calls: BTreeSet::new(),
            draining: false,
        }
    }

    /// Takes the open effect entry `id`. An entry without an attempt waits for the lease of its first attempt; one
    /// with an attempt is watched until its lease expires (FIRE-006). An entry admitted twice (from a scan and from
    /// its firing) is kept once.
    pub fn admit(&mut self, id: OutboxId, effect: Effect) -> Vec<Command> {
        let mut out = Vec::new();
        if self.open.contains_key(&id) {
            return out;
        }
        let phase = if effect.attempt >= 1 {
            Phase::Leased
        } else {
            self.queue.push_back(id);
            Phase::Waiting
        };
        self.open.insert(id, Entry { effect, phase });
        self.fill(&mut out);
        out
    }

    /// Drops entry `id`, which a token or a withdraw has closed (FIRE-012): no attempt of it is handed out any more,
    /// and a lease or a report under way for it is dropped.
    pub fn close(&mut self, id: OutboxId) {
        self.open.remove(&id);
    }

    /// Starts nothing from now on: the shell shuts down.
    pub fn drain(&mut self) {
        self.draining = true;
    }

    pub fn handle(&mut self, event: Event) -> Vec<Command> {
        let mut out = Vec::new();
        match event {
            Event::Leased { entry, result, now } => self.leased(entry, result, now, &mut out),
            Event::Reported {
                entry,
                attempt,
                report,
            } => self.reported(entry, attempt, report, &mut out),
            Event::Answered { entry, result } => self.answered(entry, result, &mut out),
            Event::Returned { entry, attempt } => {
                self.calls.remove(&(entry, attempt));
            }
            Event::Now(now) => self.expire(now, &mut out),
        }
        self.fill(&mut out);
        out
    }

    /// The open effect entries it holds, in id order, as last committed.
    pub fn open(&self) -> impl Iterator<Item = (&OutboxId, &Effect)> {
        self.open.iter().map(|(id, e)| (id, &e.effect))
    }

    /// The earliest time at which a watched lease has expired: the driver sends `Event::Now` once the clock has
    /// reached it. A lease has expired once the clock has passed its expiry. `None` if no lease is watched, or while
    /// the worker drains.
    pub fn wake_at(&self) -> Option<Timestamp> {
        if self.draining {
            return None;
        }
        self.open
            .values()
            .filter(|e| e.phase == Phase::Leased)
            .filter_map(|e| e.effect.expiry)
            .min()
            .map(|t| t.saturating_add(1))
    }

    /// Whether it waits for nothing that the driver must deliver: no write is under way. Watched leases and handlers
    /// do not count, since they may take long.
    pub fn is_quiet(&self) -> bool {
        self.open
            .values()
            .all(|e| matches!(e.phase, Phase::Waiting | Phase::Leased))
    }

    fn leased(
        &mut self,
        id: OutboxId,
        result: Result<OutboxEntry, StoreError>,
        now: Timestamp,
        out: &mut Vec<Command>,
    ) {
        let margin = self.config.margin.min(100);
        let draining = self.draining;
        let Some(entry) = self.open.get_mut(&id) else {
            return;
        };
        if entry.phase != Phase::Leasing {
            return;
        }
        match result {
            Ok(OutboxEntry {
                kind: EntryKind::Effect(effect),
                ..
            }) => {
                entry.effect = effect;
                entry.phase = Phase::Leased;
                let attempt = entry.effect.attempt;
                if draining {
                    return;
                }
                // FIRE-006: the last attempt goes out however late, so that the effect runs at least once.
                let last = attempt >= entry.effect.attempt_limit;
                if last || within_margin(&entry.effect, now, margin) {
                    self.calls.insert((id, attempt));
                    let entry = &self.open[&id];
                    let effect = &entry.effect;
                    out.push(Command::HandOut(Call {
                        entry: id,
                        attempt,
                        handler: effect.handler.clone(),
                        inputs: effect.inputs.clone(),
                        expiry: effect.expiry.unwrap_or(now),
                    }));
                    out.push(Command::Notify(Notice::HandedOut { entry: id, attempt }));
                } else {
                    out.push(Command::Notify(Notice::HeldBack { entry: id, attempt }));
                }
            }
            Ok(other) => {
                self.open.remove(&id);
                out.push(Command::Notify(Notice::Refused {
                    entry: id,
                    error: StoreError::Corrupt(format!("the lease of {id} replied {other:?}")),
                }));
            }
            Err(error) => {
                // A closed entry was answered elsewhere; whoever closed it wakes the instance.
                self.open.remove(&id);
                if !matches!(error, StoreError::EntryClosed(_)) {
                    out.push(Command::Notify(Notice::Refused { entry: id, error }));
                }
            }
        }
    }

    fn reported(&mut self, id: OutboxId, attempt: Attempt, report: Report, out: &mut Vec<Command>) {
        let current = self
            .open
            .get(&id)
            .is_some_and(|e| e.phase == Phase::Leased && e.effect.attempt == attempt);
        if !current || self.draining {
            out.push(Command::Notify(Notice::Dropped { entry: id, attempt }));
            return;
        }
        match report {
            Report::Result(values) => {
                if let Some(e) = self.open.get_mut(&id) {
                    e.phase = Phase::Answering {
                        attempt,
                        failure: false,
                    };
                }
                out.push(Command::Result {
                    entry: id,
                    attempt,
                    values,
                });
            }
            Report::Error(message) => {
                out.push(Command::Notify(Notice::HandlerFailed {
                    entry: id,
                    attempt,
                    message,
                }));
                self.end_attempt(id, out);
            }
        }
    }

    fn answered(
        &mut self,
        id: OutboxId,
        result: Result<Accepted, StoreError>,
        out: &mut Vec<Command>,
    ) {
        let Some(entry) = self.open.get_mut(&id) else {
            return;
        };
        let Phase::Answering { attempt, failure } = entry.phase else {
            return;
        };
        match result {
            Ok(_) => {
                self.open.remove(&id);
                out.push(Command::Notify(if failure {
                    Notice::Failed { entry: id, attempt }
                } else {
                    Notice::Accepted { entry: id, attempt }
                }));
            }
            Err(error) => {
                // FIRE-011: a refused result is dropped like that of a stale attempt; the lease runs on and expires.
                let keep = !failure
                    && !matches!(error, StoreError::EntryClosed(_) | StoreError::NoEntry(_));
                if keep {
                    entry.phase = Phase::Leased;
                } else {
                    self.open.remove(&id);
                }
                if !matches!(error, StoreError::EntryClosed(_)) {
                    out.push(Command::Notify(Notice::Refused { entry: id, error }));
                }
            }
        }
    }

    /// Ends every watched attempt whose lease has expired at `now`.
    fn expire(&mut self, now: Timestamp, out: &mut Vec<Command>) {
        if self.draining {
            return;
        }
        let expired: Vec<(OutboxId, Attempt)> = self
            .open
            .iter()
            .filter(|(_, e)| e.phase == Phase::Leased && e.effect.expiry.is_some_and(|x| x < now))
            .map(|(id, e)| (*id, e.effect.attempt))
            .collect();
        for (entry, attempt) in expired {
            out.push(Command::Notify(Notice::Expired { entry, attempt }));
            self.end_attempt(entry, out);
        }
    }

    /// Ends the current attempt of `id`: the next attempt gets its lease, or after the last one the failure token is
    /// written (CONC-008).
    fn end_attempt(&mut self, id: OutboxId, out: &mut Vec<Command>) {
        let Some(entry) = self.open.get_mut(&id) else {
            return;
        };
        let attempt = entry.effect.attempt;
        if attempt < entry.effect.attempt_limit {
            entry.phase = Phase::Waiting;
            self.queue.push_back(id);
        } else {
            entry.phase = Phase::Answering {
                attempt,
                failure: true,
            };
            out.push(Command::Fail { entry: id, attempt });
        }
    }
}

impl Effects {
    /// Writes the leases of waiting entries while a handler slot is free, first come, first served.
    fn fill(&mut self, out: &mut Vec<Command>) {
        if self.draining {
            return;
        }
        let slots = self.config.handlers.max(1);
        let mut used = self.calls.len()
            + self
                .open
                .values()
                .filter(|e| e.phase == Phase::Leasing)
                .count();
        while used < slots {
            let Some(id) = self.queue.pop_front() else {
                break;
            };
            let Some(entry) = self.open.get_mut(&id) else {
                continue;
            };
            if entry.phase != Phase::Waiting {
                continue;
            }
            entry.phase = Phase::Leasing;
            out.push(Command::Lease {
                entry: id,
                attempt: entry.effect.attempt,
            });
            used += 1;
        }
    }
}

/// Whether at least `margin` percent of the lease of `effect` is left at `now` (CONC-010).
fn within_margin(effect: &Effect, now: Timestamp, margin: u64) -> bool {
    let Some(expiry) = effect.expiry else {
        return false;
    };
    if now > expiry {
        return false;
    }
    let left = u128::from(expiry - now);
    left * 100 >= u128::from(effect.lease_duration) * u128::from(margin)
}
