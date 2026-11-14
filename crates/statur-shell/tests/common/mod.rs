//! Helpers shared by the tests of the shell: nets, scratch directories, and a harness that drives the state machine
//! step by step over the model store, so that a test controls every interleaving.

// Every test binary includes this module and uses a different part of it.
#![allow(dead_code)]

use statur_core::net::{Net, Request, Timestamp, Transition};
use statur_shell::machine::{self, Command, Event, Machine, Notice, Scan};
use statur_shell::{outbox, read, timers};
use statur_store::driver::Description;
use statur_store::{Answer, ModelStore, OutboxId, Store, StoreError};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A fresh, empty directory under the build's scratch directory, removed again when the guard is dropped.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("statur-shell")
            .join(format!("{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    pub fn db(&self) -> PathBuf {
        self.0.join("statur.db")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// A transition of a net with `places` places, from `(place, weight)` pairs.
pub fn transition(
    places: usize,
    pre: &[(usize, usize)],
    post: &[(usize, usize)],
    requests: Vec<Request>,
) -> Transition {
    let row = |pairs: &[(usize, usize)]| {
        let mut v = vec![0; places];
        for &(p, w) in pairs {
            v[p] = w;
        }
        v
    };
    Transition {
        pre: row(pre),
        post: row(post),
        requests,
    }
}

/// A countdown: transition 0 moves a token from place 0 to place 1. An instance with `n` tokens in place 0 fires `n`
/// times and ends with `n` tokens in place 1.
pub fn countdown() -> Net {
    Net::new(2, vec![], vec![transition(2, &[(0, 1)], &[(1, 1)], vec![])]).unwrap()
}

/// A loop beside a single step: transition 0 takes the token of place 0 and puts it back, forever; transition 1
/// moves the token of place 1 to place 2, once. The lowest enabled transition is always 0.
pub fn loop_and_step() -> Net {
    Net::new(
        3,
        vec![],
        vec![
            transition(3, &[(0, 1)], &[(0, 1)], vec![]),
            transition(3, &[(1, 1)], &[(2, 1)], vec![]),
        ],
    )
    .unwrap()
}

/// Places of [`waiting`].
pub const W_START: usize = 0;
pub const W_STEP: usize = 1;
pub const W_RESULT: usize = 2;
pub const W_FAILURE: usize = 3;

/// A net that waits for an effect and leaves no token: transition 0 consumes the start token, requests an effect and
/// produces a token in `W_STEP`; transition 1 consumes it; transition 2 consumes the result, transition 3 the
/// failure. After transitions 0 and 1 no token is left, but the effect entry is open.
pub fn waiting() -> Net {
    let t = |pre: &[(usize, usize)], post: &[(usize, usize)], requests| {
        transition(4, pre, post, requests)
    };
    Net::new(
        4,
        vec![W_RESULT, W_FAILURE],
        vec![
            t(
                &[(W_START, 1)],
                &[(W_STEP, 1)],
                vec![Request::Effect {
                    result: W_RESULT,
                    failure: W_FAILURE,
                }],
            ),
            t(&[(W_STEP, 1)], &[], vec![]),
            t(&[(W_RESULT, 1)], &[], vec![]),
            t(&[(W_FAILURE, 1)], &[], vec![]),
        ],
    )
    .unwrap()
}

/// The description of [`waiting`]: its effect, with one attempt and a lease of a second.
pub fn waiting_description() -> Description {
    use statur_store::EffectSpec;
    use statur_store::driver::TransitionSpec;
    Description {
        schema: Default::default(),
        transitions: vec![TransitionSpec {
            effects: vec![EffectSpec {
                handler: "work".to_string(),
                attempt_limit: 1,
                lease_duration: 1000,
                inputs: Default::default(),
                results: Default::default(),
            }],
            data: None,
        }],
    }
}

/// The initial counts of [`waiting`]: the start token.
pub fn waiting_counts() -> Vec<usize> {
    vec![1, 0, 0, 0]
}

/// The effect entry of the first firing of instance `id` of [`waiting`].
pub fn waiting_entry(id: u64) -> statur_store::OutboxId {
    statur_store::OutboxId {
        instance: id,
        position: 1,
        index: 0,
    }
}

/// Leases the first attempt of `entry` and writes its result, without waking the instance.
pub fn answer_in<S: Store>(store: &mut S, net: &Net, entry: statur_store::OutboxId) {
    store.lease(entry, 0, 0).unwrap();
    store
        .answer(
            net,
            &Default::default(),
            entry,
            statur_store::Answer::Result {
                attempt: 1,
                time: 0,
                values: Default::default(),
            },
        )
        .unwrap();
}

/// Places of [`timed`].
pub const T_START: usize = 0;
pub const T_FIRED: usize = 1;

/// A net with one timer: transition 0 consumes the start token and requests a timer of `duration` into the inbox
/// place `T_FIRED`; transition 1 consumes the timer token. No token is left, so the instance completes.
pub fn timed(duration: u64) -> Net {
    Net::new(
        2,
        vec![T_FIRED],
        vec![
            transition(
                2,
                &[(T_START, 1)],
                &[],
                vec![Request::Timer {
                    place: T_FIRED,
                    duration,
                }],
            ),
            transition(2, &[(T_FIRED, 1)], &[], vec![]),
        ],
    )
    .unwrap()
}

/// A chain of `links` timers of `duration` each: transition 0 consumes the start token in place 0 and requests a timer
/// into place 1; transition k (1 <= k < links) consumes the token of timer k in place k and requests timer k + 1 into
/// place k + 1; transition `links` consumes the last timer token. No token is left, so the instance completes.
pub fn chain(links: usize, duration: u64) -> Net {
    let places = links + 1;
    let timer = |place| vec![Request::Timer { place, duration }];
    let mut transitions = vec![transition(places, &[(0, 1)], &[], timer(1))];
    for k in 1..links {
        transitions.push(transition(places, &[(k, 1)], &[], timer(k + 1)));
    }
    transitions.push(transition(places, &[(links, 1)], &[], vec![]));
    Net::new(places, (1..=links).collect(), transitions).unwrap()
}

/// The entry of the request of the firing at journal position `position` of instance `id`.
pub fn entry_at(id: u64, position: u64) -> OutboxId {
    OutboxId {
        instance: id,
        position,
        index: 0,
    }
}

/// The inbox records of instance `id`: (place, time, entry), in journal order.
pub fn inbox_records<S: Store>(store: &mut S, id: u64) -> Vec<(usize, Timestamp, OutboxId)> {
    store
        .journal(id)
        .unwrap()
        .into_iter()
        .filter_map(|r| match r {
            statur_store::Record::Inbox {
                place,
                time,
                answers,
                ..
            } => Some((place, time, answers)),
            statur_store::Record::Fire { .. } => None,
        })
        .collect()
}

/// Two transitions that take from the same place: with `n` tokens in place 0, transition 0 moves one to place 1 and
/// transition 1 one to place 2. The lowest enabled transition is always 0; the fair choice alternates.
pub fn fork() -> Net {
    Net::new(
        3,
        vec![],
        vec![
            transition(3, &[(0, 1)], &[(1, 1)], vec![]),
            transition(3, &[(0, 1)], &[(2, 1)], vec![]),
        ],
    )
    .unwrap()
}

/// The state machine over a model store, driven one command at a time. Notices are collected; every other command
/// waits in `pending` until a test carries it out.
pub struct Harness {
    pub store: ModelStore,
    pub net: Arc<Net>,
    pub description: Arc<Description>,
    pub machine: Machine,
    pub pending: VecDeque<Command>,
    pub notices: Vec<Notice>,
    /// When the timer service wants to be told the time, as the engine keeps it.
    pub wake_at: Option<Timestamp>,
}

impl Harness {
    /// Starts the machine on `store` after the scan at start.
    pub fn start(
        mut store: ModelStore,
        net: Net,
        description: Description,
        config: machine::Config,
    ) -> Harness {
        let scan = read::scan(&mut store, &net, true).unwrap();
        Harness::start_with(store, net, description, config, scan)
    }

    /// Starts the machine on `store` with the given scan.
    pub fn start_with(
        store: ModelStore,
        net: Net,
        description: Description,
        config: machine::Config,
        scan: Scan,
    ) -> Harness {
        let (machine, commands) = Machine::start(config, scan);
        let mut h = Harness {
            store,
            net: Arc::new(net),
            description: Arc::new(description),
            machine,
            pending: VecDeque::new(),
            notices: Vec::new(),
            wake_at: None,
        };
        h.take(commands);
        h
    }

    /// Hands `event` to the machine.
    pub fn event(&mut self, event: Event) {
        let commands = self.machine.handle(event);
        self.take(commands);
    }

    fn take(&mut self, commands: Vec<Command>) {
        for c in commands {
            match c {
                Command::Notify(n) => self.notices.push(n),
                Command::Outbox(outbox::Command::Timers(timers::Command::WakeAt(at))) => {
                    self.wake_at = Some(self.wake_at.map_or(at, |w| w.min(at)));
                }
                other => self.pending.push_back(other),
            }
        }
    }

    /// Creates an instance in the store and wakes it, as the engine does.
    pub fn create(&mut self, counts: &[usize]) -> u64 {
        self.create_at(counts, 0)
    }

    /// Creates an instance that starts at `start` and wakes it.
    pub fn create_at(&mut self, counts: &[usize], start: Timestamp) -> u64 {
        let id = self.store.create(&self.net, counts, start).unwrap();
        self.event(Event::Changed(id));
        id
    }

    /// Tells the timer service the time `now` if it waits for a deadline that `now` has reached, as the engine does.
    /// Returns whether it was told.
    pub fn clock(&mut self, now: Timestamp) -> bool {
        match self.wake_at {
            Some(at) if at <= now => {
                self.wake_at = None;
                self.event(Event::Timers(timers::Event::Now(now)));
                true
            }
            _ => false,
        }
    }

    /// The timer tokens asked for and not carried out yet, in order.
    pub fn pending_answers(&self) -> Vec<OutboxId> {
        self.pending
            .iter()
            .filter_map(|c| match c {
                Command::Outbox(outbox::Command::Timers(timers::Command::Answer(e))) => Some(*e),
                _ => None,
            })
            .collect()
    }

    /// The outcome of carrying out `command` against the store, as the event that reports it.
    pub fn outcome(&mut self, command: &Command) -> Event {
        match command {
            Command::Read { id, last, refused } => Event::Prepared {
                id: *id,
                result: read::prepare(
                    &mut self.store,
                    &self.net,
                    &self.description,
                    *id,
                    *last,
                    refused.as_ref(),
                ),
            },
            Command::Fire { id, fire } => Event::Fired {
                id: *id,
                result: self
                    .store
                    .fire(&self.net, &self.description.schema, *id, fire),
            },
            Command::Scan => Event::Scanned(read::scan(&mut self.store, &self.net, false)),
            // As the engine does: an accepted token or an entry closed already closes it in the machine.
            Command::Outbox(outbox::Command::Timers(timers::Command::Answer(entry))) => {
                match self
                    .store
                    .answer(&self.net, &self.description.schema, *entry, Answer::Timer)
                {
                    Ok(_) | Err(StoreError::EntryClosed(_)) => Event::Closed(*entry),
                    Err(error) => Event::Timers(timers::Event::Refused {
                        entry: *entry,
                        error,
                    }),
                }
            }
            Command::Outbox(_) | Command::Notify(_) => unreachable!("not carried out here"),
        }
    }

    /// Carries out the first pending command and reports its outcome. False if nothing is pending.
    pub fn step(&mut self) -> bool {
        let Some(command) = self.pending.pop_front() else {
            return false;
        };
        let event = self.outcome(&command);
        self.event(event);
        true
    }

    /// Steps until nothing is pending, at most `limit` times. Returns the number of steps.
    pub fn run(&mut self, limit: usize) -> usize {
        let mut n = 0;
        while n < limit && self.step() {
            n += 1;
        }
        n
    }

    /// The firings in the order of their notices: (instance, transition, version).
    pub fn fired(&self) -> Vec<(u64, usize, u64)> {
        self.notices
            .iter()
            .filter_map(|n| match n {
                Notice::Fired {
                    id,
                    version,
                    transition,
                } => Some((*id, *transition, *version)),
                _ => None,
            })
            .collect()
    }

    /// The instances reported complete, in order.
    pub fn completed(&self) -> Vec<u64> {
        self.notices
            .iter()
            .filter_map(|n| match n {
                Notice::Completed(id) => Some(*id),
                _ => None,
            })
            .collect()
    }
}

/// Whether `e` reports a stale version.
pub fn is_stale(e: &Result<statur_store::Commit, StoreError>) -> bool {
    matches!(e, Err(StoreError::Stale { .. }))
}
