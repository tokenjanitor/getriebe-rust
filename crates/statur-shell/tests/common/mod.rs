//! Helpers shared by the tests of the shell: nets, scratch directories, and a harness that drives the state machine
//! step by step over the model store, with a clock of its own, so that a test controls every interleaving.

// Every test binary includes this module and uses a different part of it.
#![allow(dead_code)]

use statur_core::net::{Net, Request, Timestamp, Transition};
use statur_shell::effects::{self, Call, Report};
use statur_shell::machine::{self, Command, Event, Machine, Notice, Scan};
use statur_shell::{outbox, read, timers};
use statur_store::driver::Description;
use statur_store::{
    Accepted, Answer, Bundle, Data, DataSchema, EntryKind, InboxKind, InstanceId, Message,
    ModelStore, OutboxId, Process, ProcessId, Store, StoreError, Type,
};
use std::collections::{BTreeMap, VecDeque};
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

    pub fn path(&self) -> &Path {
        &self.0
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

/// Deploys `net` with the initial counts `counts` and `description` as a new version of the process `test`; the id of
/// that version. Tests that create instances with other counts deploy a version per counts.
pub fn deploy<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    counts: &[usize],
    description: &Description,
) -> ProcessId {
    let process = Process::from_net("test", net, counts, description.clone());
    store.deploy(&Bundle::of(vec![process])).unwrap().processes[0].id
}

/// Deploys `net` with `counts` and `description` (see [`deploy`]) and creates an instance of it at `start` without
/// start data.
pub fn create<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    counts: &[usize],
    description: &Description,
    start: Timestamp,
) -> InstanceId {
    let process = deploy(store, net, counts, description);
    store.create(process, start, &Data::new()).unwrap()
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
        withdraw: vec![],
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
            ..TransitionSpec::default()
        }],
    }
}

/// The description of [`waiting`] with instance data: transition 0 writes the text `o-1` into `order`, and its
/// effect, handled by `work`, receives `order` and may write `receipt`; with `limit` attempts and leases of `lease`
/// milliseconds.
pub fn effect_description(limit: statur_store::Attempt, lease: u64) -> Description {
    use statur_store::driver::TransitionSpec;
    use statur_store::expr::{self, Assignment};
    use statur_store::{DataSchema, EffectSpec, Type};
    Description {
        schema: DataSchema::new([
            ("order".to_string(), Type::Text),
            ("receipt".to_string(), Type::Text),
        ]),
        transitions: vec![TransitionSpec {
            effects: vec![EffectSpec {
                handler: "work".to_string(),
                attempt_limit: limit,
                lease_duration: lease,
                inputs: ["order".to_string()].into(),
                results: ["receipt".to_string()].into(),
            }],
            data: vec![Assignment::set("order", expr::text("o-1"))],
            ..TransitionSpec::default()
        }],
    }
}

/// The result values of [`effect_description`]: `receipt` holds `text`.
pub fn receipt(text: &str) -> statur_store::Data {
    statur_store::Data::from([(
        "receipt".to_string(),
        statur_store::Value::Text(text.to_string()),
    )])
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

/// Writes the result of the current attempt of `entry`, after leasing the first one if it has none, without waking
/// the instance.
pub fn answer_in<S: Store>(store: &mut S, entry: statur_store::OutboxId) {
    let mut attempt = attempt_of(store, entry);
    if attempt == 0 {
        store.lease(entry, 0, 0).unwrap();
        attempt = 1;
    }
    store
        .answer(
            entry,
            statur_store::Answer::Result {
                attempt,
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
            statur_store::Record::Fire { .. }
            | statur_store::Record::Message { .. }
            | statur_store::Record::Complete => None,
        })
        .collect()
}

/// The current attempt of effect entry `entry` in `store`.
pub fn attempt_of<S: Store>(store: &mut S, entry: statur_store::OutboxId) -> statur_store::Attempt {
    let entries = store.outbox(entry.instance).unwrap();
    let found = entries.iter().find(|e| e.id == entry).expect("the entry");
    match &found.kind {
        EntryKind::Effect(effect) => effect.attempt,
        other => panic!("{other:?}"),
    }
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

/// The state machine over a model store, driven one command at a time. Notices are collected, and the attempts that
/// the effect worker hands out are kept in `calls`; the writes of the effect worker wait in `effects`, every other
/// command in `pending`, until a test carries them out. The writes of the effect worker read the clock `now`. A handler
/// call returns at once (its handler keeps the reply), unless `hold` is set; then it returns with `returned`.
pub struct Harness {
    pub store: ModelStore,
    pub net: Arc<Net>,
    pub description: Arc<Description>,
    pub config: machine::Config,
    pub machine: Machine,
    pub pending: VecDeque<Command>,
    pub effects: VecDeque<effects::Command>,
    pub calls: Vec<Call>,
    pub notices: Vec<Notice>,
    /// When the timer service wants to be told the time, as the engine keeps it.
    pub wake_at: Option<Timestamp>,
    pub now: Timestamp,
    pub hold: bool,
    /// The process version of the net and the description per initial counts, deployed on the first creation.
    pub versions: BTreeMap<Vec<usize>, ProcessId>,
    /// Kinds of inbox places that the versions take instead of those of `Process::from_net`: message places.
    pub inbox: BTreeMap<usize, InboxKind>,
}

impl Harness {
    /// Starts the machine on `store` after the scan at start.
    pub fn start(
        mut store: ModelStore,
        net: Net,
        description: Description,
        config: machine::Config,
    ) -> Harness {
        let scan = read::scan(&mut store, &net, &description, true).unwrap();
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
            config,
            machine,
            pending: VecDeque::new(),
            effects: VecDeque::new(),
            calls: Vec::new(),
            notices: Vec::new(),
            wake_at: None,
            now: 0,
            hold: false,
            versions: BTreeMap::new(),
            inbox: BTreeMap::new(),
        };
        h.take(commands);
        h
    }

    /// The process version of the harness's net and description with the initial counts `counts`.
    pub fn version(&mut self, counts: &[usize]) -> ProcessId {
        if let Some(&p) = self.versions.get(counts) {
            return p;
        }
        let mut process = Process::from_net("test", &self.net, counts, (*self.description).clone());
        process.inbox.extend(self.inbox.clone());
        let p = self
            .store
            .deploy(&Bundle::of(vec![process]))
            .unwrap()
            .processes[0]
            .id;
        self.versions.insert(counts.to_vec(), p);
        p
    }

    /// Writes `message` for instance `id` and, once it is accepted, wakes the instance, as `Engine::message` does.
    pub fn message(&mut self, id: InstanceId, message: Message) -> Result<Accepted, StoreError> {
        let accepted = self.store.message(id, &message)?;
        self.event(Event::Messaged(id));
        Ok(accepted)
    }

    /// Carries out the pending command at `index` (counted from the front) instead of the first one, and reports its
    /// outcome: a test reorders what the engine would run concurrently.
    pub fn step_at(&mut self, index: usize) {
        let command = self.pending.remove(index).expect("a pending command");
        let event = self.outcome(&command);
        self.event(event);
    }

    /// A crash and a restart: the machine and everything not carried out yet are lost, the store keeps what it has
    /// committed, and a new machine starts from the scan at start. The clock goes on.
    pub fn restart(&mut self) {
        let scan = read::scan(&mut self.store, &self.net, &self.description, true).unwrap();
        let (machine, commands) = Machine::start(self.config, scan);
        self.machine = machine;
        self.pending.clear();
        self.effects.clear();
        self.wake_at = None;
        self.take(commands);
    }

    /// Hands `event` to the machine.
    pub fn event(&mut self, event: Event) {
        let commands = self.machine.handle(event);
        self.take(commands);
    }

    fn take(&mut self, commands: Vec<Command>) {
        let mut returned = Vec::new();
        for c in commands {
            match c {
                Command::Notify(n) => self.notices.push(n),
                Command::Outbox(outbox::Command::Timers(timers::Command::WakeAt(at))) => {
                    self.wake_at = Some(self.wake_at.map_or(at, |w| w.min(at)));
                }
                Command::Outbox(outbox::Command::Effects(c)) => match c {
                    effects::Command::Notify(n) => self.notices.push(Notice::Effect(n)),
                    effects::Command::HandOut(call) => {
                        if !self.hold {
                            returned.push((call.entry, call.attempt));
                        }
                        self.calls.push(call);
                    }
                    write => self.effects.push_back(write),
                },
                other => self.pending.push_back(other),
            }
        }
        for (entry, attempt) in returned {
            self.returned(entry, attempt);
        }
    }

    /// The handler call of attempt `attempt` of `entry` returns.
    pub fn returned(&mut self, entry: OutboxId, attempt: statur_store::Attempt) {
        self.event(Event::Effects(effects::Event::Returned { entry, attempt }));
    }

    /// Carries out the first waiting write of the effect worker and reports its outcome, as the driver does: the reply
    /// to a lease with the time of the clock, and after an accepted token `Event::Closed`. False if none waits.
    pub fn step_effect(&mut self) -> bool {
        let Some(command) = self.effects.pop_front() else {
            return false;
        };
        let answer = |entry: OutboxId, answer: Answer, h: &mut Harness| {
            let result = h.store.answer(entry, answer);
            let closed = result.is_ok();
            h.event(Event::Effects(effects::Event::Answered { entry, result }));
            if closed {
                h.event(Event::Closed(entry));
            }
        };
        match command {
            effects::Command::Lease { entry, attempt } => {
                let result = self.store.lease(entry, attempt, self.now);
                let now = self.now;
                self.event(Event::Effects(effects::Event::Leased {
                    entry,
                    result,
                    now,
                }));
            }
            effects::Command::Result {
                entry,
                attempt,
                values,
            } => {
                let time = self.now;
                answer(
                    entry,
                    Answer::Result {
                        attempt,
                        time,
                        values,
                    },
                    self,
                )
            }
            effects::Command::Fail { entry, attempt } => {
                let time = self.now;
                answer(entry, Answer::Failure { attempt, time }, self)
            }
            other => unreachable!("not a write: {other:?}"),
        }
        true
    }

    /// Hands the report of a handler for attempt `attempt` of `entry` to the machine.
    pub fn report(&mut self, entry: OutboxId, attempt: statur_store::Attempt, report: Report) {
        self.event(Event::Effects(effects::Event::Reported {
            entry,
            attempt,
            report,
        }));
    }

    /// Moves the clock to `now` and tells the effect worker if a watched lease may have expired and the timer service if
    /// its deadline has come, as the driver does.
    pub fn set_time(&mut self, now: Timestamp) {
        self.now = now;
        self.clock(now);
        if self
            .machine
            .outbox()
            .effects
            .wake_at()
            .is_some_and(|at| now >= at)
        {
            self.event(Event::Effects(effects::Event::Now(now)));
        }
    }

    /// The notices of the effect worker, in order.
    pub fn effect_notices(&self) -> Vec<&effects::Notice> {
        self.notices
            .iter()
            .filter_map(|n| match n {
                Notice::Effect(e) => Some(e),
                _ => None,
            })
            .collect()
    }

    /// Creates an instance in the store and wakes it, as the engine does.
    pub fn create(&mut self, counts: &[usize]) -> u64 {
        self.create_at(counts, 0)
    }

    /// Creates an instance that starts at `start` and wakes it.
    pub fn create_at(&mut self, counts: &[usize], start: Timestamp) -> u64 {
        let id = self.create_in_store(counts, start);
        self.event(Event::Created(id));
        id
    }

    /// Creates an instance that starts at `start` in the store, without waking it: the machine has not learnt of it.
    pub fn create_in_store(&mut self, counts: &[usize], start: Timestamp) -> u64 {
        let process = self.version(counts);
        self.store.create(process, start, &Data::new()).unwrap()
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
                result: self.store.fire(*id, fire),
            },
            Command::Scan => Event::Scanned(read::scan(
                &mut self.store,
                &self.net,
                &self.description,
                false,
            )),
            // As the engine does: an accepted token closes the entry in the machine, a refused one drops it.
            Command::Outbox(outbox::Command::Timers(timers::Command::Answer(entry))) => {
                match self.store.answer(*entry, Answer::Timer) {
                    Ok(_) => Event::Closed(*entry),
                    Err(error) => Event::AnswerRefused {
                        entry: *entry,
                        error,
                    },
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

    /// Steps until nothing is pending and no write of the effect worker waits, at most `limit` times; the writes of
    /// the effect worker go after the other commands. Returns the number of steps.
    pub fn run(&mut self, limit: usize) -> usize {
        let mut n = 0;
        while n < limit && (self.step() || self.step_effect()) {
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

// ---- An engine of the tests ----

/// An engine with the net and the description it serves, for tests that create instances with any initial counts:
/// the engine serves one process version, so every creation takes a version with the same net and description and
/// the counts it names, deployed through the store thread on first use. Everything else goes to the engine.
pub struct Running<S> {
    pub engine: statur_shell::engine::Engine<S>,
    net: Arc<Net>,
    description: Description,
    versions: std::sync::Mutex<BTreeMap<Vec<usize>, ProcessId>>,
}

impl<S> std::ops::Deref for Running<S> {
    type Target = statur_shell::engine::Engine<S>;

    fn deref(&self) -> &Self::Target {
        &self.engine
    }
}

impl<S: statur_store::GroupStore + Send + 'static> Running<S> {
    /// Starts an engine on `store` for `net` and `description`. The versions of them already in the store serve the
    /// creations of their counts; if there is none, a version without tokens is deployed before the start.
    pub fn start(
        mut store: S,
        mut reader: statur_store::Reader,
        net: Net,
        description: Description,
        clock: Arc<dyn statur_shell::Clock>,
        config: statur_shell::engine::Config,
        embedding: statur_shell::engine::Embedding,
    ) -> Result<Running<S>, StoreError> {
        let template = Process::from_net("test", &net, &[], description);
        let mut versions = BTreeMap::new();
        for v in reader.processes()? {
            let d = reader.process(v.id)?;
            if d.process.net == template.net && d.process.description == template.description {
                versions.entry(d.process.counts.clone()).or_insert(v.id);
            }
        }
        let process = match versions.values().next() {
            Some(&p) => p,
            None => {
                let p = deploy(
                    &mut store,
                    &net,
                    &vec![0; net.places()],
                    &template.description,
                );
                versions.insert(vec![0; net.places()], p);
                p
            }
        };
        let net = Arc::clone(&reader.process(process)?.net);
        let engine =
            statur_shell::engine::Engine::start(store, reader, process, clock, config, embedding)?;
        Ok(Running {
            engine,
            net,
            description: template.description,
            versions: std::sync::Mutex::new(versions),
        })
    }
}

impl<S> Running<S> {
    /// Creates an instance with the initial counts `counts` and no start data, and wakes it.
    pub fn create(&self, counts: &[usize]) -> Result<InstanceId, StoreError> {
        let known = self.versions.lock().unwrap().get(counts).copied();
        let process = match known {
            Some(p) => p,
            None => {
                let process =
                    Process::from_net("test", &self.net, counts, self.description.clone());
                let bundle = Arc::new(Bundle::of(vec![process]));
                let p = match self
                    .engine
                    .store()
                    .call(statur_store::Write::Deploy { bundle })?
                {
                    statur_store::Reply::Deployed(d) => d.processes[0].id,
                    other => unreachable!("a deployment replied {other:?}"),
                };
                self.versions.lock().unwrap().insert(counts.to_vec(), p);
                p
            }
        };
        self.engine.create(process, Data::new())
    }

    /// As `Engine::stop`.
    pub fn stop(self) -> statur_store::Ended<S> {
        self.engine.stop()
    }
}

// ---- An event-based gateway ----

/// Places of [`gateway`].
pub const G_START: usize = 0;
pub const G_GATE: usize = 1;
pub const G_TIMER: usize = 2;
pub const G_PAID: usize = 3;
pub const G_DONE: usize = 4;

/// Transitions of [`gateway`].
pub const G_OPEN: usize = 0;
pub const G_PAY: usize = 1;
pub const G_LATE: usize = 2;
pub const G_END: usize = 3;

/// The duration of the timer of the gateway.
pub const G_DURATION: u64 = 50;

/// The message name of the gateway.
pub const G_NAME: &str = "paid";

/// An event-based gateway with a message and a timer (FIRE-012, EXEC-006): `open` (0) takes the start token, puts a
/// token on the gateway and requests a timer; `pay` (1) takes the gateway token and a message `paid` into `done` and
/// withdraws the timer; `late` (2) takes the gateway token and the timer token into `done`, and a message that comes
/// after it stays; `end` (3) takes the done token.
pub fn gateway() -> Net {
    let t = |pre: &[(usize, usize)], post: &[(usize, usize)], requests, withdraw| Transition {
        withdraw,
        ..transition(5, pre, post, requests)
    };
    Net::new(
        5,
        vec![G_TIMER, G_PAID],
        vec![
            t(
                &[(G_START, 1)],
                &[(G_GATE, 1)],
                vec![Request::Timer {
                    place: G_TIMER,
                    duration: G_DURATION,
                }],
                vec![],
            ),
            t(
                &[(G_GATE, 1), (G_PAID, 1)],
                &[(G_DONE, 1)],
                vec![],
                vec![G_TIMER],
            ),
            t(&[(G_GATE, 1), (G_TIMER, 1)], &[(G_DONE, 1)], vec![], vec![]),
            t(&[(G_DONE, 1)], &[], vec![], vec![]),
        ],
    )
    .unwrap()
}

/// The description of the gateway: the variable `amount`, which a message writes.
pub fn gateway_description() -> Description {
    Description {
        schema: DataSchema::new([("amount".to_string(), Type::Int)]),
        transitions: vec![Default::default(); 4],
    }
}

/// The kind of the message place of the gateway.
pub fn gateway_inbox() -> BTreeMap<usize, InboxKind> {
    BTreeMap::from([(
        G_PAID,
        InboxKind::Message {
            name: G_NAME.to_string(),
            writes: ["amount".to_string()].into(),
        },
    )])
}

/// The process of the gateway with `counts`, with its message place.
pub fn gateway_process(counts: &[usize]) -> Process {
    let mut process = Process::from_net("gateway", &gateway(), counts, gateway_description());
    process.inbox.extend(gateway_inbox());
    process
}

/// The message `paid` with the id `id` at `time`, writing `amount`.
pub fn paid(id: &str, time: Timestamp, amount: i64) -> Message {
    Message {
        name: G_NAME.to_string(),
        id: id.to_string(),
        time,
        values: [("amount".to_string(), statur_store::Value::Int(amount))].into(),
    }
}
