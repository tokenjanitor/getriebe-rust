//! An example process run on the engine over the embedded store, with fake handlers, a test clock and messages from
//! outside: the helpers of the tests that run the example files under `examples/` (`intro.rs`, `timeout_cancel.rs`,
//! `multi_approval.rs`).
//! A test binary that includes this module also includes `common`.

// Every test binary includes this module and uses a different part of it.
#![allow(dead_code)]

use crate::common::Scratch;
use getriebe_compiler::{Source, compile};
use getriebe_shell::TestClock;
use getriebe_shell::effects::{Call, Notice as EffectNotice};
use getriebe_shell::engine::{Config, Delivery, Embedding, Engine, Start};
use getriebe_shell::handler::{Behaviour, Fake, Handlers};
use getriebe_shell::machine::{self, Notice};
use getriebe_store::deploy::InboxKind;
use getriebe_store::driver;
use getriebe_store::{
    Bundle, Data, EntryKind, EntryState, Instance, InstanceId, OutboxEntry, OutboxId, Profile,
    Reader, Record, SqliteStore, Value,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// How long a test waits for the engine before it fails instead of hanging.
pub const PATIENCE: Duration = Duration::from_secs(20);

pub fn data(values: &[(&str, Value)]) -> Data {
    values
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

/// The bundle of the example files `files`, compiled as one deployment.
pub fn bundle(files: &[(&str, &str)]) -> Bundle {
    let sources: Vec<Source> = files
        .iter()
        .map(|&(file, text)| Source { file, text })
        .collect();
    compile(&sources).unwrap_or_else(|d| {
        panic!(
            "{}",
            d.iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        )
    })
}

/// A fake handler that reports `result` at once.
pub fn answers(result: Data) -> Fake {
    Fake::new(move |_| Behaviour::Result(result.clone()))
}

/// A fake handler that fails every attempt.
pub fn failing() -> Fake {
    Fake::new(|_| Behaviour::Fail("the fake fails".to_string()))
}

/// The value of input `name` of `call`.
pub fn input(call: &Call, name: &str) -> Option<Value> {
    call.inputs.get(name).cloned().flatten()
}

pub fn accepted(delivery: Delivery) {
    assert!(matches!(delivery, Delivery::Accepted(_)), "{delivery:?}");
}

/// What the effect worker last told of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attempt {
    /// An attempt is with its handler, or its failure has been told and the next attempt or the failure token follows.
    Busy,
    /// The result or the failure token is written, or the report of the last attempt handed out was dropped, as when it
    /// comes after a reset closed the entry (FIRE-012). A report whose write is under way when the reset commits is
    /// told by no notice, so a test lets a held handler report only after the cancel.
    Done,
}

/// An engine with a test clock over a fresh SQLite store, on which one example bundle is deployed.
pub struct Example {
    pub engine: Engine<SqliteStore>,
    notices: Receiver<Notice>,
    /// Every notice so far, for the messages of failed assertions.
    pub told: Vec<Notice>,
    /// Per entry, what the effect worker last told of it and the last attempt it handed out.
    effects: BTreeMap<OutboxId, (Attempt, getriebe_store::Attempt)>,
    pub reader: Reader,
    pub clock: TestClock,
    _scratch: Scratch,
}

/// The configuration of the engine of an example: two firing workers and no periodic scan, so that only the hints of
/// creations, tokens and messages wake instances.
fn config() -> Config {
    Config {
        machine: machine::Config {
            workers: 2,
            ..machine::Config::default()
        },
        scan_interval: None,
        ..Config::default()
    }
}

/// Starts an engine on `store` with `handlers` and `clock`; its notices go to the returned receiver.
fn engine(
    store: SqliteStore,
    clock: &TestClock,
    handlers: Handlers,
) -> (Engine<SqliteStore>, Receiver<Notice>) {
    let reader = store.reader().unwrap();
    let (tx, rx) = mpsc::channel();
    let engine = Engine::start(
        store,
        reader,
        Arc::new(clock.clone()),
        config(),
        Embedding {
            handlers,
            observer: Box::new(move |n| {
                let _ = tx.send(n);
            }),
        },
    )
    .unwrap();
    (engine, rx)
}

impl Example {
    /// Deploys the example files `files` on a new engine with `handlers`. The clock starts at 0.
    pub fn start(name: &str, files: &[(&str, &str)], handlers: Handlers) -> Example {
        let scratch = Scratch::new(name);
        let clock = TestClock::new(0);
        let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let own = store.reader().unwrap();
        let (engine, notices) = engine(store, &clock, handlers);
        engine
            .deploy_with(bundle(files), &getriebe_shell::check::SkipCheck)
            .map(|checked| checked.deployment)
            .unwrap();
        Example {
            engine,
            notices,
            told: Vec::new(),
            effects: BTreeMap::new(),
            reader: own,
            clock,
            _scratch: scratch,
        }
    }

    /// Stops the engine, lets `down` write to the store while no engine runs, moves the clock to `now` and starts a
    /// new engine with `handlers` on the same store, as after a restart. The notices told so far are kept.
    pub fn restart(
        self,
        now: u64,
        handlers: Handlers,
        down: impl FnOnce(&mut SqliteStore),
    ) -> Example {
        let ended = self.engine.stop();
        assert!(ended.error.is_none(), "{:?}", ended.error);
        let mut store = ended.store;
        down(&mut store);
        self.clock.set(now);
        let (engine, notices) = engine(store, &self.clock, handlers);
        Example {
            engine,
            notices,
            effects: BTreeMap::new(),
            ..self
        }
    }

    /// Starts the latest version of process `name` with the start data `start`.
    pub fn create(&mut self, name: &str, start: &[(&str, Value)]) -> InstanceId {
        self.engine
            .create(Start::Latest(name.to_string()), data(start))
            .unwrap()
    }

    /// Takes `notice`; returns whether it changes what the effect worker last told of an entry.
    fn take(&mut self, notice: Notice) -> bool {
        let mut changed = false;
        if let Notice::Effect(n) = &notice {
            let last = |entry| self.effects.get(&entry).map_or(0, |&(_, a)| a);
            let told = match *n {
                EffectNotice::HandedOut { entry, attempt } => Some((entry, Attempt::Busy, attempt)),
                EffectNotice::HandlerFailed { entry, .. } => {
                    Some((entry, Attempt::Busy, last(entry)))
                }
                EffectNotice::Accepted { entry, .. } | EffectNotice::Failed { entry, .. } => {
                    Some((entry, Attempt::Done, last(entry)))
                }
                // A dropped report of an earlier attempt leaves the current one with its handler.
                EffectNotice::Dropped { entry, attempt } if attempt == last(entry) => {
                    Some((entry, Attempt::Done, attempt))
                }
                _ => None,
            };
            if let Some((entry, state, attempt)) = told {
                self.effects.insert(entry, (state, attempt));
                changed = true;
            }
        }
        self.told.push(notice);
        changed
    }

    /// Takes the notices that have arrived; returns whether one of them changed what the effect worker last told.
    fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(n) = self.notices.try_recv() {
            changed |= self.take(n);
        }
        changed
    }

    /// Waits until the engine is idle with exactly the attempts in `held` with their handlers: one for each hanging
    /// fake there, once it has the number of calls given with it, the last of them held back. A `HandedOut` notice
    /// comes before the handler is called, so the calls are awaited first. `Engine::wait_idle` does not wait for
    /// handlers, so this also waits for the effect worker to tell that every other attempt has ended with its result,
    /// its failure token or a dropped report. The notices of the steps before the engine became idle have arrived when
    /// `wait_idle` returns; if none of them changed an effect and only the held attempts are with their handlers,
    /// nothing is under way.
    pub fn settle(&mut self, held: &[(&Fake, usize)]) {
        self.settle_holding(held, held.len());
    }

    /// Like [`Example::settle`], but with `busy` attempts held with their handlers in all: a hanging fake may hold
    /// several, one per entry, such as the copies of a multi-instance task.
    pub fn settle_holding(&mut self, held: &[(&Fake, usize)], busy: usize) {
        for (fake, calls) in held {
            let got = fake.wait_calls(*calls, PATIENCE).len();
            assert_eq!(
                got, *calls,
                "calls of a held fake; notices: {:#?}",
                self.told
            );
        }
        let held = busy;
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.engine.wait_idle().unwrap();
            let changed = self.drain();
            let busy = self
                .effects
                .values()
                .filter(|(a, _)| *a == Attempt::Busy)
                .count();
            if busy == held {
                if !changed {
                    return;
                }
                continue;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.notices.recv_timeout(left) {
                Ok(n) => {
                    self.take(n);
                }
                Err(RecvTimeoutError::Timeout) => panic!(
                    "{busy} attempts with their handlers instead of {held}; notices: {:#?}",
                    self.told
                ),
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("the engine stopped: {:#?}", self.told)
                }
            }
        }
    }

    pub fn load(&mut self, id: InstanceId) -> Instance {
        self.reader.load(id).unwrap()
    }

    /// The names of the transitions that instance `id` has fired, in order.
    pub fn fired(&mut self, id: InstanceId) -> Vec<String> {
        let process = self.load(id).process;
        let deployed = self.reader.process(process).unwrap();
        self.reader
            .journal(id)
            .unwrap()
            .into_iter()
            .filter_map(|r| match r {
                Record::Fire { transition, .. } => {
                    Some(deployed.process.transitions[transition].name.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub fn outbox(&mut self, id: InstanceId) -> Vec<OutboxEntry> {
        self.reader.outbox(id).unwrap()
    }

    /// The deadlines of the open timers of instance `id`, earliest first.
    pub fn open_timers(&mut self, id: InstanceId) -> Vec<u64> {
        let mut deadlines: Vec<u64> = self
            .outbox(id)
            .into_iter()
            .filter(|e| e.state == EntryState::Open)
            .filter_map(|e| match e.kind {
                EntryKind::Timer { deadline, .. } => Some(deadline),
                EntryKind::Effect(_) => None,
            })
            .collect();
        deadlines.sort();
        deadlines
    }

    /// The deadline of the one open timer of instance `id`.
    pub fn open_timer(&mut self, id: InstanceId) -> u64 {
        let deadlines = self.open_timers(id);
        assert_eq!(deadlines.len(), 1, "{:?}", self.outbox(id));
        deadlines[0]
    }

    /// The tokens of instance `id` outside its message places, and the names of the messages in them.
    pub fn left(&mut self, id: InstanceId) -> (usize, Vec<String>) {
        let instance = self.load(id);
        let deployed = self.reader.process(instance.process).unwrap();
        let mut tokens = 0;
        let mut messages = Vec::new();
        for token in instance.marking.token_slice() {
            match deployed.process.inbox.get(&token.place) {
                Some(InboxKind::Message { name, .. }) => messages.push(name.clone()),
                _ => tokens += 1,
            }
        }
        (tokens, messages)
    }

    /// The names of the places of the tokens of instance `id`, in the order of the tokens.
    pub fn places(&mut self, id: InstanceId) -> Vec<String> {
        let instance = self.load(id);
        let deployed = self.reader.process(instance.process).unwrap();
        instance
            .marking
            .token_slice()
            .iter()
            .map(|t| deployed.process.places[t.place].name.clone())
            .collect()
    }

    /// Asserts that instance `id` has ended: it is complete, no token is left outside its message places, and every
    /// outbox entry is closed (EXEC-007). Returns the names of the messages left in their places.
    pub fn assert_ended(&mut self, id: InstanceId) -> Vec<String> {
        let instance = self.load(id);
        assert!(instance.completed, "{instance:?}\n{:#?}", self.told);
        let (tokens, messages) = self.left(id);
        assert_eq!(tokens, 0, "{instance:?}");
        let open: Vec<OutboxEntry> = self
            .outbox(id)
            .into_iter()
            .filter(|e| e.state == EntryState::Open)
            .collect();
        assert!(open.is_empty(), "{open:?}");
        assert!(
            self.told
                .iter()
                .any(|n| matches!(n, Notice::Completed(c) if *c == id)),
            "{:#?}",
            self.told
        );
        messages
    }

    /// Stops the engine and checks the journal of every instance in `ids` against the stored description.
    pub fn finish(self, ids: &[InstanceId]) {
        assert!(!self.engine.failed());
        let ended = self.engine.stop();
        assert!(ended.error.is_none(), "{:?}", ended.error);
        let mut store = ended.store;
        for &id in ids {
            driver::check(&mut store, id).unwrap();
        }
    }
}
