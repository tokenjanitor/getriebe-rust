//! The state machine of the shell (ADR 0007): the scheduler with its ready hints and turns, the firing protocol and
//! the outbox. It has no input and output of its own: [`Machine::handle`] takes an [`Event`] and returns the
//! [`Command`]s that a driver carries out, and the driver reports their outcomes as events again. It reads no clock,
//! opens no file and starts no thread.
//!
//! **Firing protocol.** A firing worker reads an instance and prepares its firing (`Command::Read`, answered by
//! `Event::Prepared`); the store thread commits it with the version check (`Command::Fire`, answered by
//! `Event::Fired` after the commit). The machine works on an instance with at most one worker at a time, so the
//! firings of an instance form a sequence (CONC-001); the version check stays the safety net. A firing that fails the
//! version check is retried on the new version, never dropped (CONC-002). A firing that the store refuses for another
//! reason (its writes fail the check of the instance data, for example) is reported and not tried again until the
//! instance changes or the engine restarts; the other enabled transitions are tried meanwhile (DATA-003). The same
//! holds for a transition whose guard or data function the worker could not evaluate (DATA-005): the read names it,
//! and the machine reports it.
//!
//! **Ready hints** (CONC-009). The hint of an instance says that it may have an enabled transition. It is set by every
//! change that can enable one (`Event::Created` for a creation, `Event::Closed` for an inbox token, which in the store
//! closes its outbox entry in the same transaction, `Event::Messaged` for a message from outside), by the scan at start
//! and by the periodic scan (ADR 0004), and it is cleared when a worker is about to read the instance, before the read,
//! never after it. A change committed after the clearing sets the hint again, so a worker that finds nothing to fire
//! cannot lose it: the instance is read once more. A hint set while a worker holds the instance waits until the worker
//! lets go.
//!
//! **Scheduling.** Instances with a hint wait in a queue, first come first served. A worker keeps an instance for a
//! turn of at most `turn` firings, then the instance goes to the back of the queue if it may have more to fire
//! (CONC-005). The choice within an instance is that of [`crate::choice`] (CONC-003, CONC-004). Everything depends
//! only on the order of the events, so the machine is deterministic.
//!
//! **Withdraw** (FIRE-012). A firing that resets inbox places closes the open outbox entries that answer into them in
//! its own transaction; its commit names them (`Commit::withdrawn`), and the machine drops them from the effect worker
//! and the timer service, so neither hands out an attempt or asks for a timer token for them any more. A token or a
//! lease that was under way for such an entry is refused by the store as closed, and the refusal is not told.
//!
//! **Completion** (FIRE-008). The store completes an instance in the transaction of the firing that leaves it without a
//! token outside its message places, an open outbox entry and an enabled transition, or of its creation (STORE-011).
//! The machine tells the completion once: when the reply of that firing comes (`Commit::completed`), or, for an
//! instance that its creation completed, when the first worker after `Event::Created` reads it complete at version 1. A
//! worker sent by any other hint finds a complete instance with nothing to do. The machine then forgets the instance;
//! the scans give it no hint. The notice is volatile; the completion is not.
//!
//! **Stop** (STORE-005). When the store thread stops after a commit or sync error (`Event::StoreStopped`), the
//! machine stops: it issues no command any more and ignores every later event; only a restart, with its scan,
//! continues.

use crate::choice::Refused;
use crate::effects::{self, Effects};
use crate::outbox::{self, Outbox};
use crate::timers;
use getriebe_store::expr::EvalError;
use getriebe_store::{Commit, FireArgs, InstanceId, OutboxEntry, OutboxId, StoreError, Version};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The configuration of the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// How many instances are worked on at the same time, each by one firing worker; 0 counts as 1.
    pub workers: usize,
    /// The most consecutive firings of one instance in a turn (CONC-005); 0 counts as 1.
    pub turn: usize,
    /// The configuration of the effect worker.
    pub effects: effects::Config,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            workers: 4,
            turn: 16,
            effects: effects::Config::default(),
        }
    }
}

/// What the machine knows of the transition that fired last in an instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Last {
    /// Not known since the start: the worker takes it from the journal.
    Unknown,
    /// The transition of the last firing, or `None` if the instance has not fired yet.
    Known(Option<usize>),
}

/// The plan of a worker for the instance it read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Fire this.
    Fire(FireArgs),
    /// Nothing to fire.
    Idle,
    /// The instance is complete (FIRE-008).
    Complete,
}

/// What a worker found when it read an instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    /// The version it read.
    pub version: Version,
    /// The transition that fired last.
    pub last: Option<usize>,
    pub plan: Plan,
    /// The transitions whose guard or data function could not be evaluated at `version` (DATA-003, DATA-005).
    pub failed: Vec<(usize, EvalError)>,
}

/// The result of a scan: the instances that have an enabled transition, and the open outbox entries (only in the
/// scan at start).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub ready: Vec<InstanceId>,
    pub entries: Vec<OutboxEntry>,
}

/// What the machine tells the embedding.
#[derive(Debug)]
pub enum Notice {
    /// A firing of `transition` committed and produced `version`.
    Fired {
        id: InstanceId,
        version: Version,
        transition: usize,
    },
    /// The store refused the firing of `transition` at `version` with `error`; it is not tried again until the
    /// instance changes or the engine restarts (DATA-003).
    Refused {
        id: InstanceId,
        version: Version,
        transition: usize,
        error: StoreError,
    },
    /// The guard or the data function of `transition` could not be evaluated at `version`, with `error`; it is not
    /// evaluated again until the instance changes or the engine restarts (DATA-003, DATA-005).
    EvalFailed {
        id: InstanceId,
        version: Version,
        transition: usize,
        error: EvalError,
    },
    /// A read failed: of instance `id`, or of a scan if `id` is `None`. The instance is not read again until it gets
    /// a hint.
    ReadFailed {
        id: Option<InstanceId>,
        error: StoreError,
    },
    /// The store refused a timer token for outbox entry `entry`, with `error`; the entry is not tried again until the
    /// engine restarts. Not told for an entry that a withdraw has closed meanwhile (FIRE-012). The effect worker tells
    /// its refusals as `Notice::Effect`.
    AnswerRefused { entry: OutboxId, error: StoreError },
    /// The instance is complete (FIRE-008): a firing or its creation has completed it in the store.
    Completed(InstanceId),
    /// The store thread has stopped, and so has the machine (STORE-005).
    Stopped,
    /// What the effect worker tells.
    Effect(effects::Notice),
}

/// An event for the machine.
#[derive(Debug)]
pub enum Event {
    /// The instance was created; it gets its hint, and the first read tells its completion if its creation completed
    /// it (FIRE-008). CONC-009
    Created(InstanceId),
    /// A hint that the instance may have an enabled transition, from outside the machine. The engine sends none of
    /// its own; tests use it for a spurious hint. CONC-009
    Changed(InstanceId),
    /// An outbox entry was closed by a token that answers it (STORE-010). The instance gets its hint: the token may
    /// enable a transition, and the open entry may have kept it from completing. The entry leaves the effect worker
    /// or the timer service. CONC-009
    Closed(OutboxId),
    /// A message from outside was accepted for the instance (STORE-012). The instance gets its hint: the message token
    /// may enable a transition. CONC-009
    Messaged(InstanceId),
    /// The store refused a timer token for outbox entry `entry`, with `error` (the effect worker takes the replies to
    /// its own tokens through `effects::Event::Answered`). The entry leaves the part that holds it and is not tried
    /// again until the engine restarts; the instance gets no hint, since nothing changed. If the timer service no
    /// longer holds the entry, because a firing that withdrew it has committed meanwhile (FIRE-012), the refusal is
    /// expected and not told.
    AnswerRefused {
        entry: OutboxId,
        error: StoreError,
    },
    /// The answer to `Command::Read`.
    Prepared {
        id: InstanceId,
        result: Result<Prepared, StoreError>,
    },
    /// The reply of the store thread to `Command::Fire`, after the commit.
    Fired {
        id: InstanceId,
        result: Result<Commit, StoreError>,
    },
    /// The answer to `Command::Scan`.
    Scanned(Result<Scan, StoreError>),
    /// Time for the periodic scan (ADR 0004).
    Tick,
    /// The store thread has stopped after a commit or sync error and replies to nothing any more. STORE-005
    StoreStopped,
    /// Finish what is under way and start nothing new.
    Shutdown,
    Effects(effects::Event),
    Timers(timers::Event),
}

/// A command for the driver.
#[derive(Debug)]
pub enum Command {
    /// A firing worker reads instance `id` and prepares its next firing, skipping `refused`; answered by
    /// `Event::Prepared`.
    Read {
        id: InstanceId,
        last: Last,
        refused: Option<Refused>,
    },
    /// The store thread commits the firing; answered by `Event::Fired`.
    Fire { id: InstanceId, fire: FireArgs },
    /// A firing worker scans the instances; answered by `Event::Scanned`.
    Scan,
    /// A command of the effect worker or the timer service.
    Outbox(outbox::Command),
    /// Tell the embedding.
    Notify(Notice),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Running,
    Draining,
    Stopped,
}

/// The turn of a worker on an instance.
#[derive(Clone, Copy, Debug)]
struct Turn {
    /// Firings committed in this turn.
    fired: usize,
    /// The version and the transition of the firing sent to the store thread, while it is under way.
    firing: Option<(Version, usize)>,
}

/// The state machine of the shell.
#[derive(Debug)]
pub struct Machine {
    config: Config,
    state: State,
    /// The instances with a hint and no worker, in the order they get one.
    queue: VecDeque<InstanceId>,
    /// The instances with a hint; those without a worker are in `queue`.
    hinted: BTreeSet<InstanceId>,
    /// The instances that a worker holds.
    busy: BTreeMap<InstanceId, Turn>,
    /// The transition that fired last, per instance, once known.
    last: BTreeMap<InstanceId, Option<usize>>,
    refused: BTreeMap<InstanceId, Refused>,
    /// The instances created since the start and not read yet: a read that finds one complete at version 1 tells its
    /// completion, since its creation completed it.
    created: BTreeSet<InstanceId>,
    /// Whether a scan is under way.
    scanning: bool,
    outbox: Outbox,
}

impl Machine {
    /// A machine that starts from the scan at start: every instance with an enabled transition gets its hint, and
    /// every open outbox entry goes to the effect worker or the timer service (CONC-009, FIRE-006). Returns the
    /// commands to carry out first.
    pub fn start(config: Config, scan: Scan) -> (Machine, Vec<Command>) {
        let mut machine = Machine {
            config: Config {
                workers: config.workers.max(1),
                turn: config.turn.max(1),
                effects: config.effects,
            },
            state: State::Running,
            queue: VecDeque::new(),
            hinted: BTreeSet::new(),
            busy: BTreeMap::new(),
            last: BTreeMap::new(),
            refused: BTreeMap::new(),
            created: BTreeSet::new(),
            scanning: false,
            outbox: Outbox {
                effects: Effects::new(config.effects),
                timers: Default::default(),
            },
        };
        let mut out = Vec::new();
        machine.scanned(scan, &mut out);
        machine.dispatch(&mut out);
        (machine, out)
    }

    /// Takes `event` and returns the commands it leads to.
    pub fn handle(&mut self, event: Event) -> Vec<Command> {
        let mut out = Vec::new();
        if self.state == State::Stopped {
            return out;
        }
        match event {
            Event::Created(id) => {
                self.created.insert(id);
                self.wake(id);
            }
            Event::Changed(id) | Event::Messaged(id) => self.wake(id),
            Event::Closed(entry) => {
                self.wake(entry.instance);
                self.outbox.close(entry);
            }
            Event::AnswerRefused { entry, error } => {
                if self.outbox.timers.holds(entry) {
                    out.push(Command::Notify(Notice::AnswerRefused { entry, error }));
                }
                self.outbox.close(entry);
            }
            Event::Prepared { id, result } => self.prepared(id, result, &mut out),
            Event::Fired { id, result } => self.fired(id, result, &mut out),
            Event::Scanned(result) => {
                self.scanning = false;
                match result {
                    Ok(scan) => self.scanned(scan, &mut out),
                    Err(error) => out.push(Command::Notify(Notice::ReadFailed { id: None, error })),
                }
            }
            Event::Tick => {
                if self.state == State::Running && !self.scanning {
                    self.scanning = true;
                    out.push(Command::Scan);
                }
            }
            Event::StoreStopped => {
                self.state = State::Stopped;
                self.queue.clear();
                out.push(Command::Notify(Notice::Stopped));
                return out;
            }
            Event::Shutdown => {
                self.state = State::Draining;
                self.queue.clear();
                self.outbox.effects.drain();
            }
            Event::Effects(e) => out.extend(
                self.outbox
                    .effects
                    .handle(e)
                    .into_iter()
                    .map(|c| Command::Outbox(outbox::Command::Effects(c))),
            ),
            // No new token while draining: a shutdown finishes what is under way and starts nothing.
            Event::Timers(timers::Event::Now(_)) if self.state != State::Running => {}
            Event::Timers(e) => out.extend(
                self.outbox
                    .timers
                    .handle(e)
                    .into_iter()
                    .map(|c| Command::Outbox(outbox::Command::Timers(c))),
            ),
        }
        self.dispatch(&mut out);
        out
    }

    /// Whether nothing is to do or under way: no instance with a hint, no worker on an instance, no scan, and nothing
    /// that the effect worker or the timer service waits for. Open outbox entries may wait for the outside.
    pub fn is_idle(&self) -> bool {
        self.hinted.is_empty() && self.is_quiet()
    }

    /// Whether the machine has stopped after a store error.
    pub fn is_stopped(&self) -> bool {
        self.state == State::Stopped
    }

    /// Whether the machine has finished: stopped, or shut down with nothing under way any more.
    pub fn is_finished(&self) -> bool {
        match self.state {
            State::Running => false,
            State::Draining => self.is_quiet(),
            State::Stopped => true,
        }
    }

    /// The effect worker and the timer service.
    pub fn outbox(&self) -> &Outbox {
        &self.outbox
    }

    /// Whether instance `id` has a ready hint.
    pub fn has_hint(&self, id: InstanceId) -> bool {
        self.hinted.contains(&id)
    }

    fn is_quiet(&self) -> bool {
        self.busy.is_empty() && !self.scanning && self.outbox.is_quiet()
    }

    /// Sets the hint of `id`. CONC-009
    fn wake(&mut self, id: InstanceId) {
        if self.hinted.insert(id) && !self.busy.contains_key(&id) && self.state == State::Running {
            self.queue.push_back(id);
        }
    }

    fn scanned(&mut self, scan: Scan, out: &mut Vec<Command>) {
        for id in scan.ready {
            self.wake(id);
        }
        out.extend(
            self.outbox
                .admit(scan.entries)
                .into_iter()
                .map(Command::Outbox),
        );
    }

    /// Gives free workers the instances at the front of the queue.
    fn dispatch(&mut self, out: &mut Vec<Command>) {
        while self.state == State::Running && self.busy.len() < self.config.workers {
            let Some(id) = self.queue.pop_front() else {
                break;
            };
            self.busy.insert(
                id,
                Turn {
                    fired: 0,
                    firing: None,
                },
            );
            self.read(id, out);
        }
    }

    /// Clears the hint of `id`, then asks for the read: never the other way round. CONC-009
    fn read(&mut self, id: InstanceId, out: &mut Vec<Command>) {
        self.hinted.remove(&id);
        out.push(Command::Read {
            id,
            last: self
                .last
                .get(&id)
                .map_or(Last::Unknown, |&t| Last::Known(t)),
            refused: self.refused.get(&id).cloned(),
        });
    }

    /// Ends the turn on `id`; the instance goes to the back of the queue if it has a hint, or gets one with `again`.
    fn end_turn(&mut self, id: InstanceId, again: bool) {
        self.busy.remove(&id);
        if again {
            self.hinted.insert(id);
        }
        if self.hinted.contains(&id) && self.state == State::Running {
            self.queue.push_back(id);
        }
    }

    fn prepared(
        &mut self,
        id: InstanceId,
        result: Result<Prepared, StoreError>,
        out: &mut Vec<Command>,
    ) {
        if self.busy.get(&id).is_none_or(|t| t.firing.is_some()) {
            return;
        }
        let prepared = match result {
            Ok(p) => p,
            Err(error) => {
                out.push(Command::Notify(Notice::ReadFailed {
                    id: Some(id),
                    error,
                }));
                self.end_turn(id, false);
                return;
            }
        };
        let created = self.created.remove(&id);
        if matches!(prepared.plan, Plan::Complete) {
            // FIRE-008: nothing is left to do; the completion was told by its firing, unless the creation completed it.
            self.last.remove(&id);
            self.refused.remove(&id);
            // A creation completes at version 1; a worker sent by a scan may have fired the instance to its completion
            // before `Event::Created` arrived, and that firing has told it.
            if created && prepared.version == 1 {
                out.push(Command::Notify(Notice::Completed(id)));
            }
            self.end_turn(id, false);
            return;
        }
        self.last.insert(id, prepared.last);
        if self
            .refused
            .get(&id)
            .is_some_and(|r| r.version != prepared.version)
        {
            self.refused.remove(&id);
        }
        // DATA-003, DATA-005: what could not be evaluated is reported once and skipped at this version.
        for (transition, error) in prepared.failed {
            self.refuse(id, prepared.version, transition);
            out.push(Command::Notify(Notice::EvalFailed {
                id,
                version: prepared.version,
                transition,
                error,
            }));
        }
        match prepared.plan {
            Plan::Fire(fire) if self.state == State::Running => {
                if let Some(turn) = self.busy.get_mut(&id) {
                    turn.firing = Some((fire.version, fire.transition));
                }
                out.push(Command::Fire { id, fire });
            }
            Plan::Fire(_) | Plan::Idle | Plan::Complete => self.end_turn(id, false),
        }
    }

    fn fired(
        &mut self,
        id: InstanceId,
        result: Result<Commit, StoreError>,
        out: &mut Vec<Command>,
    ) {
        let Some(turn) = self.busy.get_mut(&id) else {
            return;
        };
        let Some((version, transition)) = turn.firing.take() else {
            return;
        };
        match result {
            Ok(commit) => {
                // FIRE-012: the entries the firing withdrew are closed; nothing is carried out for them any more.
                for entry in &commit.withdrawn {
                    self.outbox.close(*entry);
                }
                let Some(turn) = self.busy.get_mut(&id) else {
                    return;
                };
                turn.fired += 1;
                let more = turn.fired < self.config.turn;
                out.push(Command::Notify(Notice::Fired {
                    id,
                    version: commit.version,
                    transition,
                }));
                if commit.completed {
                    // FIRE-008: the firing completed the instance; nothing is left to fire.
                    self.last.remove(&id);
                    self.refused.remove(&id);
                    out.push(Command::Notify(Notice::Completed(id)));
                    self.end_turn(id, false);
                    return;
                }
                self.last.insert(id, Some(transition));
                self.refused.remove(&id);
                out.extend(
                    self.outbox
                        .admit(commit.entries)
                        .into_iter()
                        .map(Command::Outbox),
                );
                if more && self.state == State::Running {
                    self.read(id, out);
                } else {
                    // CONC-005: the turn is used up; the instance may have more to fire.
                    self.end_turn(id, true);
                }
            }
            // The thread replies to nothing after a commit error; a reply like this one means the same.
            Err(StoreError::Stopped | StoreError::CommitFailed(_)) => {
                self.state = State::Stopped;
                self.queue.clear();
                out.push(Command::Notify(Notice::Stopped));
            }
            // CONC-002: the instance changed since the read; read it again and fire on the new version.
            Err(StoreError::Stale { .. }) => self.end_turn(id, true),
            Err(error) => {
                self.refuse(id, version, transition);
                out.push(Command::Notify(Notice::Refused {
                    id,
                    version,
                    transition,
                    error,
                }));
                // The other enabled transitions may fire meanwhile.
                self.end_turn(id, true);
            }
        }
    }

    /// Records that `transition` of `id` is refused at `version`; a refusal at another version is forgotten.
    fn refuse(&mut self, id: InstanceId, version: Version, transition: usize) {
        let refused = self.refused.entry(id).or_default();
        if refused.version != version {
            *refused = Refused {
                version,
                transitions: BTreeSet::new(),
            };
        }
        refused.transitions.insert(transition);
    }
}
