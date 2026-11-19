//! The crash harness of the main examples (`crash_recovery.rs`, `timeout_cancel_crash.rs`,
//! `multi_approval_crash.rs`): one order of an example
//! process, killed at every crash point of its run and recovered, ends as without the crash. A test binary that
//! includes this module also includes `common`, and has an ignored child test that calls [`child`].
//!
//! **The world.** The effects go to fake handlers ([`Fake`]) that stand for a receiver outside the process. The fakes
//! run in the child, but the receiver's state lives in a synced file of its own, which outlives the kill as an outside
//! system would: every call it gets, and every effect id it has carried out. It carries out each effect id once and
//! answers repeated calls of an id with the same values: it deduplicates by effect id. The test clock of the engine is
//! the time of the world; the child keeps it in a synced file, so that it does not go back across a crash. Time moves
//! only when nothing else can happen, once the engine is idle: past the expiry of a lease written before a crash, so
//! that the next attempt is handed out, and to the next event of the example once it waits for one; never while a
//! commit or a hand-over is between its two crash points. The receiver takes a call only when the engine has nothing
//! else under way ([`World::settle`]), the effect worker hands out one attempt at a time, and the store thread commits
//! one write at a time, without group commit. All four keep parallel branches and the effect worker from racing each
//! other, so that a run passes its crash points in the same order every time.
//!
//! **The crash points.** A crash point is a place in the run where the durable state can stand when the process
//! dies: before and after every commit of the store (the deployment of the process, a creation, a firing, a lease, an
//! answering token), and, at every hand-over to the outside, before the receiver has recorded the call and after it
//! has recorded it, before the reply leaves. A child process (the test binary, started again with its ignored child
//! test as filter) counts the crash points it passes and logs each one to a synced file. Told to halt at point `n`, it
//! stops there, and the parent kills it with SIGKILL (`Child::kill` on Unix). Every other thread that would change the
//! durable state waits for the halted one: the store and the receiver at their next crash point, the time of the world
//! until no commit or hand-over is under way. So the durable state at the kill is the one at the crash point.
//!
//! **The runs.** A run without a crash is the reference and names the crash points. Then a run is killed at a crash
//! point and a new child recovers and finishes the order; for a double crash, the recovering child is killed too, at a
//! crash point of its own run, and a third child finishes. After each run the store holds the same instance as the
//! reference (marking, instance data, version, completion), the same journal and the same outbox entries, except for
//! the times and attempts that a crash shifts, and, where effects are open at the same time, the order in which they
//! answer ([`Scenario::parallel`]); every effect has reached the receiver, under its effect id, and the receiver has
//! carried out each effect exactly once. The enumeration is complete because every commit passes through
//! the store of the child ([`Gate`]), the deployment too, and every hand-over through the receiver (only the schema is
//! created before, when the first child opens the store, before any process exists); it is stable because every
//! killed run passes the same crash points as the run it repeats up to the kill.

// Every test binary includes this module and uses a different part of it.
#![allow(dead_code)]

use crate::common::Scratch;
use getriebe_compiler::{Source, compile};
use getriebe_core::net::{Binding, Timestamp};
use getriebe_shell::effects::{self, Call};
use getriebe_shell::engine::{Config, Embedding, Engine, Start};
use getriebe_shell::handler::{Behaviour, Fake, Handlers};
use getriebe_shell::machine::{self, Notice};
use getriebe_shell::{Clock, TestClock};
use getriebe_store::deploy::{InboxKind, Process};
use getriebe_store::driver;
use getriebe_store::thread as store_thread;
use getriebe_store::{
    Accepted, Answer, Attempt, Bundle, Commit, Data, Deployed, Deployment, DeploymentId, EntryKind,
    EntryState, FireArgs, GroupStore, Instance, InstanceId, Message, OutboxEntry, OutboxId,
    ProcessId, ProcessVersion, Profile, Reader, Record, Reply, SqliteStore, Store, StoreError,
    Write,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// What a crash test runs: one order of one example process.
pub struct Scenario {
    /// The path of the file under `examples/`, and its text.
    pub file: &'static str,
    pub source: &'static str,
    /// The name under which the process is deployed and started.
    pub process: &'static str,
    /// The start data of the order.
    pub start: fn() -> Data,
    /// The handler names of the effects, each served by the receiver.
    pub handlers: &'static [&'static str],
    /// The values the receiver answers for an effect of a handler, from the effect id and the inputs alone, so that
    /// every call of an id gets the same answer.
    pub answer: fn(&str, OutboxId, &Call) -> Data,
    /// Where the time of the world moves next, once the engine is idle: from the process, the order and its open
    /// entries; `None` while the order does not wait for time. The expiry of a lease written before a crash is moved
    /// past by the harness.
    pub next: fn(&Process, &Instance, &[OutboxEntry]) -> Option<Timestamp>,
    /// The timer places whose deadlines follow the time of an effect's answer, which a crash shifts (the next attempt
    /// comes after the lease of the killed one has expired): their deadlines and token times are left out of the
    /// comparison with the reference, like the times of the effect tokens; the deadlines are checked to be no earlier
    /// than those of the reference and at most `max_shift` later.
    pub shifted: &'static [&'static str],
    pub max_shift: Timestamp,
    /// Whether effects of the order are open at the same time, such as the copies of a multi-instance task. A crash
    /// after the lease of one of them keeps it until the lease has expired, and another answers first; the firings
    /// that follow the answers come in another order, with other token ids. The journal is then compared with the
    /// reference as a multiset of its records, with the token ids of the bindings taken out; `driver::check` still
    /// replays it as it is.
    pub parallel: bool,
    /// The name of the ignored child test of the binary, which calls [`child`].
    pub child: &'static str,
}

impl Scenario {
    /// The bundle of the process, compiled from its file.
    pub fn bundle(&self) -> Bundle {
        compile(&[Source {
            file: self.file,
            text: self.source,
        }])
        .unwrap_or_else(|d| {
            panic!(
                "{}",
                d.iter()
                    .map(|d| d.to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        })
    }

    /// The process of the bundle, the only one.
    pub fn compiled(&self) -> Process {
        let mut bundle = self.bundle();
        assert_eq!(
            bundle.processes.len(),
            1,
            "the bundle holds more or less than one process"
        );
        let process = bundle.processes.remove(0);
        assert_eq!(process.name, self.process);
        process
    }
}

/// The place of `process` named `name` by the translation (TRANS-001).
pub fn place(process: &Process, name: &str) -> usize {
    process
        .places
        .iter()
        .position(|o| o.name == name)
        .unwrap_or_else(|| panic!("the process has no place {name}"))
}

/// The places whose token times a crash may shift: the result and failure places of the effects of `process`, whose
/// tokens carry the time of their answer, and the timer places `shifted` of the scenario.
fn shifting_places(process: &Process, shifted: &[&str]) -> BTreeSet<usize> {
    process
        .inbox
        .iter()
        .filter(|(_, kind)| matches!(kind, InboxKind::Result | InboxKind::Failure))
        .map(|(&p, _)| p)
        .chain(shifted.iter().map(|name| place(process, name)))
        .collect()
}

pub fn data(pairs: &[(&str, getriebe_store::Value)]) -> Data {
    pairs
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

/// The time of the world when the first child starts.
pub const START: Timestamp = 1_000_000;

/// The order: the only instance of a run.
pub const ORDER: InstanceId = 1;

// ---- The child ----

/// The directory of the durable state of a run: the database, the receiver's file and the time of the world.
const DIR: &str = "GETRIEBE_CRASH_DIR";
/// The log of the child: its crash points and its progress.
const LOG: &str = "GETRIEBE_CRASH_LOG";
/// The crash point at which the child halts, counted from 1; unset to run to the end.
const HALT: &str = "GETRIEBE_CRASH_HALT";
/// The profile of the store: `durable` or `dev`.
const PROFILE: &str = "GETRIEBE_CRASH_PROFILE";

/// How long a child may take to finish the order, and the parent to wait for a line of a child.
const PATIENCE: Duration = Duration::from_secs(60);

/// What a child shares between its threads: its log, the count of crash points it has passed, the one to halt at, how
/// many commits and hand-overs are between their two crash points, and the hand-overs that wait for the engine to
/// settle.
pub struct World {
    dir: PathBuf,
    log: Mutex<File>,
    passed: AtomicUsize,
    halt: Option<usize>,
    busy: AtomicUsize,
    settling: Mutex<Vec<mpsc::Sender<()>>>,
    /// The effects the receiver has taken a call of whose answer has not been committed yet.
    answering: Mutex<BTreeSet<OutboxId>>,
}

impl World {
    fn receiver(&self) -> PathBuf {
        self.dir.join("receiver.log")
    }

    fn time_file(&self) -> PathBuf {
        self.dir.join("time")
    }

    /// Appends `line` to the log and syncs it.
    fn line(&self, line: &str) {
        let mut log = self.log.lock().unwrap();
        append(&mut log, line);
    }

    /// Passes a crash point: logs it, and halts there if it is the one. A halted thread keeps the log, so every other
    /// thread waits at its next crash point, and the parent kills the process.
    fn point(&self, label: &str) {
        let mut log = self.log.lock().unwrap();
        let n = self.passed.fetch_add(1, Ordering::SeqCst) + 1;
        append(&mut log, &format!("point {n} {label}"));
        if self.halt == Some(n) {
            append(&mut log, "halt");
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
    }

    /// The time of the world: where the last child left it.
    fn time(&self) -> Timestamp {
        std::fs::read_to_string(self.time_file()).map_or(START, |t| t.trim().parse().unwrap())
    }

    /// Runs `step`, a commit or a hand-over with its two crash points, as busy: the time of the world does not move
    /// meanwhile.
    fn busy<T>(&self, step: impl FnOnce() -> T) -> T {
        self.busy.fetch_add(1, Ordering::SeqCst);
        let result = step();
        self.busy.fetch_sub(1, Ordering::SeqCst);
        result
    }

    /// Waits until the main thread of the child has seen the engine idle (`Engine::wait_idle`, which counts the
    /// attempts with their handlers as outside work): the receiver takes a call only when the order has nothing else
    /// under way. Without it, a hand-over could race a firing in another branch, and the crash points would not come in
    /// the same order in every run.
    fn settle(&self) {
        let (tx, rx) = mpsc::channel();
        self.settling.lock().unwrap().push(tx);
        rx.recv().unwrap();
    }

    /// Lets the hand-overs that wait in [`World::settle`] go on once `engine` is idle.
    fn settled<S>(&self, engine: &Engine<S>) {
        let waiting = std::mem::take(&mut *self.settling.lock().unwrap());
        if !waiting.is_empty() {
            engine.wait_idle().unwrap();
            waiting.into_iter().for_each(|w| w.send(()).unwrap());
        }
    }

    /// Moves the time of the world, and `clock` with it, forward to `to`, unless a commit or a hand-over is under way,
    /// or an answer of the receiver has not been committed yet; then the caller tries again later. The engine looks
    /// idle while a handler call is out, so without the last condition the time could move between the reply and the
    /// commit of its result, and the next attempt of an effect whose lease the move lets expire would race the firing
    /// that the result enables. The move holds the log, so it never happens while a thread is halted: a
    /// commit's changes are visible before its second crash point, and the time must not move at a kill there. The
    /// time is synced, and replaced in one rename, before the clock moves, so the next child starts no earlier.
    fn advance(&self, clock: &TestClock, to: Timestamp) {
        let mut log = self.log.lock().unwrap();
        if clock.now() >= to
            || self.busy.load(Ordering::SeqCst) > 0
            || !self.answering.lock().unwrap().is_empty()
        {
            return;
        }
        let next = self.dir.join("time.next");
        let mut file = File::create(&next).unwrap();
        file.write_all(to.to_string().as_bytes()).unwrap();
        file.sync_all().unwrap();
        std::fs::rename(&next, self.time_file()).unwrap();
        File::open(&self.dir).unwrap().sync_all().unwrap();
        append(&mut log, &format!("time {to}"));
        clock.set(to);
    }
}

fn append(file: &mut File, line: &str) {
    file.write_all(format!("{line}\n").as_bytes()).unwrap();
    file.sync_data().unwrap();
}

/// The receiver outside the process, in front of which the fake handlers stand. It records every call in its file,
/// carries out each effect id once and answers a repeated id with the same values.
struct Receiver {
    world: Arc<World>,
    answer: fn(&str, OutboxId, &Call) -> Data,
}

impl Receiver {
    /// Takes `call` for `handler`, once the engine has settled, with a crash point before it records the call and one
    /// after. The time of the world does not move from the call to the commit of its answer.
    fn receive(&self, handler: &str, call: &Call) -> Data {
        self.world.busy(|| {
            self.world.settle();
            self.world.answering.lock().unwrap().insert(call.entry);
            self.record(handler, call)
        })
    }

    fn record(&self, handler: &str, call: &Call) -> Data {
        let id = call.entry;
        let attempt = call.attempt;
        self.world
            .point(&format!("handover {handler} {id} attempt {attempt}"));
        let path = self.world.receiver();
        let seen = std::fs::read_to_string(&path).unwrap_or_default();
        let done = seen
            .lines()
            .any(|l| l == format!("executed {handler} {id}"));
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        append(&mut file, &format!("call {handler} {id} {attempt}"));
        if !done {
            append(&mut file, &format!("executed {handler} {id}"));
        }
        let what = if done { "duplicate" } else { "executed" };
        self.world
            .point(&format!("{what} {handler} {id} attempt {attempt}"));
        (self.answer)(handler, id, call)
    }
}

/// A store that passes a crash point before and after every commit it passes on. It labels a firing with the name of
/// its transition in the process of the order, the only process of a run.
struct Gate {
    inner: SqliteStore,
    world: Arc<World>,
    transitions: Vec<String>,
}

impl Gate {
    fn pass<T>(&mut self, label: String, call: impl FnOnce(&mut SqliteStore) -> T) -> T {
        let (world, inner) = (&self.world, &mut self.inner);
        world.busy(|| {
            world.point(&format!("before commit {label}"));
            let result = call(inner);
            world.point(&format!("after commit {label}"));
            result
        })
    }

    fn fire_label(&self, fire: &FireArgs) -> String {
        format!("fire {}", self.transitions[fire.transition])
    }

    /// What a write does, for the label of its crash points.
    fn label(&self, write: &Write) -> String {
        match write {
            Write::Deploy { .. } => "deploy".to_string(),
            Write::Create { .. } => "create".to_string(),
            Write::Fire { fire, .. } => self.fire_label(fire),
            Write::Lease { entry, attempt, .. } => format!("lease {entry} attempt {}", attempt + 1),
            Write::Answer { entry, answer, .. } => answer_label(*entry, answer),
            Write::Message { id, message } => format!("message {} to {id}", message.name),
        }
    }
}

fn answer_label(entry: OutboxId, answer: &Answer) -> String {
    match answer {
        Answer::Result { attempt, .. } => format!("result {entry} attempt {attempt}"),
        Answer::Failure { attempt, .. } => format!("failure {entry} attempt {attempt}"),
        Answer::Timer => format!("timer {entry}"),
    }
}

impl Store for Gate {
    fn deploy(&mut self, bundle: &Bundle) -> Result<Deployment, StoreError> {
        self.pass("deploy".to_string(), |s| s.deploy(bundle))
    }

    fn processes(&mut self) -> Result<Vec<ProcessVersion>, StoreError> {
        self.inner.processes()
    }

    fn process(&mut self, id: ProcessId) -> Result<Arc<Deployed>, StoreError> {
        self.inner.process(id)
    }

    fn sources(&mut self, id: DeploymentId) -> Result<Vec<getriebe_store::Source>, StoreError> {
        self.inner.sources(id)
    }

    fn create(
        &mut self,
        process: ProcessId,
        start: Timestamp,
        data: &Data,
    ) -> Result<InstanceId, StoreError> {
        self.pass("create".to_string(), |s| s.create(process, start, data))
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        self.inner.instances()
    }

    fn load(&mut self, id: InstanceId) -> Result<Instance, StoreError> {
        self.inner.load(id)
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        self.inner.journal(id)
    }

    fn fire(&mut self, id: InstanceId, fire: &FireArgs) -> Result<Commit, StoreError> {
        let label = self.fire_label(fire);
        self.pass(label, |s| s.fire(id, fire))
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        let label = format!("lease {entry} attempt {}", attempt + 1);
        self.pass(label, |s| s.lease(entry, attempt, now))
    }

    fn answer(&mut self, entry: OutboxId, answer: Answer) -> Result<Accepted, StoreError> {
        let label = answer_label(entry, &answer);
        let world = Arc::clone(&self.world);
        self.pass(label, |s| {
            let accepted = s.answer(entry, answer);
            // Inside the commit's crash points, so that the time cannot move between the commit and the removal.
            world.answering.lock().unwrap().remove(&entry);
            accepted
        })
    }

    fn message(&mut self, id: InstanceId, message: &Message) -> Result<Accepted, StoreError> {
        let label = format!("message {} to {id}", message.name);
        self.pass(label, |s| s.message(id, message))
    }

    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        self.inner.outbox(id)
    }

    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        self.inner.open_entries()
    }
}

// `Engine::start` needs a `GroupStore`; without group commit the store thread of the child never calls `write_group`.
impl GroupStore for Gate {
    fn write_group(
        &mut self,
        writes: &[Write],
    ) -> Result<Vec<Result<Reply, StoreError>>, StoreError> {
        let label = writes
            .iter()
            .map(|w| self.label(w))
            .collect::<Vec<_>>()
            .join(" + ");
        self.pass(label, |s| s.write_group(writes))
    }
}

/// The profile of the store named `name`: `dev`, else `durable`.
fn profile(name: &str) -> Profile {
    if name == "dev" {
        Profile::Dev
    } else {
        Profile::Durable
    }
}

/// The child: starts the engine on the store of the run, places the order of `scenario` if the store has none, moves
/// the time of the world when nothing else can happen, and waits until the order is complete. Called by the ignored
/// child test of a binary; does nothing when the test runs without the parent.
pub fn child(scenario: &Scenario) {
    let (Ok(dir), Ok(log)) = (std::env::var(DIR), std::env::var(LOG)) else {
        return;
    };
    // A failed check on any thread, a handler's among them, ends the child at once instead of after its patience. The
    // message goes straight to stderr, past the capture of the test harness.
    std::panic::set_hook(Box::new(|info| {
        let _ = writeln!(std::io::stderr(), "crash child: {info}");
        std::process::exit(101);
    }));
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .unwrap();
    let world = Arc::new(World {
        dir: PathBuf::from(dir),
        log: Mutex::new(log),
        passed: AtomicUsize::new(0),
        halt: std::env::var(HALT).ok().map(|n| n.parse().unwrap()),
        busy: AtomicUsize::new(0),
        settling: Mutex::new(Vec::new()),
        answering: Mutex::new(BTreeSet::new()),
    });
    world.line("start");
    let bundle = scenario.bundle();
    let process = scenario.compiled();
    let store = SqliteStore::open(
        &world.dir.join("getriebe.db"),
        profile(&std::env::var(PROFILE).unwrap_or_default()),
    )
    .unwrap();
    let mut reader = store.reader().unwrap();
    // The leases that a killed child wrote: their attempts may have reached the receiver, so they are watched until
    // they expire (FIRE-006), and the time moves past their expiry.
    let stale: BTreeSet<(OutboxId, Attempt)> = reader
        .open_entries()
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EntryKind::Effect(effect) if effect.attempt > 0 => Some((e.id, effect.attempt)),
            _ => None,
        })
        .collect();
    let clock = TestClock::new(world.time());
    let mut handlers = Handlers::new();
    for &handler in scenario.handlers {
        let receiver = Receiver {
            world: Arc::clone(&world),
            answer: scenario.answer,
        };
        handlers.register(
            handler,
            Fake::new(move |call| Behaviour::Result(receiver.receive(handler, call))),
        );
    }
    // Nothing but the order runs, so the engine must neither refuse nor fail anything.
    let trouble = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&trouble);
    let observer = Box::new(move |notice: Notice| {
        if matches!(
            notice,
            Notice::Refused { .. }
                | Notice::ReadFailed { .. }
                | Notice::AnswerRefused { .. }
                | Notice::Stopped
        ) {
            seen.lock().unwrap().push(format!("{notice:?}"));
        }
    });
    // The store thread runs without group commit and commits one write at a time. With group commit, writes that the
    // engine queues one right after the other (the lease of an effect and a firing in another branch, after a firing
    // and at the start after a crash) may land in one transaction or in two, depending on how soon the store thread
    // takes the first; the crash points would then differ between runs. A kill with group commit leaves the state
    // before or after a group, one of the states tested here; that a group is all or nothing is the business of the
    // store's crash tests (`crates/getriebe-store/tests/crash.rs`).
    //
    // The effect worker hands out one attempt at a time. With more handler threads, the parallel attempts of several
    // effects (the copies of a multi-instance task) would all wait in `World::settle` and go on together, and the
    // receiver would record them in an order that differs between runs; with one, the next lease waits until the
    // receiver has answered the last attempt, and the entries take their turn in the order the effect worker keeps.
    let config = Config {
        machine: machine::Config {
            effects: effects::Config {
                handlers: 1,
                ..effects::Config::default()
            },
            ..machine::Config::default()
        },
        scan_interval: None,
        store: store_thread::Config {
            group_commit: false,
            ..store_thread::Config::default()
        },
    };
    let gate = Gate {
        inner: store,
        world: Arc::clone(&world),
        transitions: process.transitions.iter().map(|o| o.name.clone()).collect(),
    };
    let engine = Engine::start(
        gate,
        reader.another().unwrap(),
        Arc::new(clock.clone()),
        config,
        Embedding { handlers, observer },
    )
    .unwrap();
    // The first child deploys the compiled process through the engine; a kill during that commit leaves none, and the
    // next child deploys it again (STORE-013). The order starts by the name of the process, with its start data
    // (DATA-007).
    if reader.processes().unwrap().is_empty() {
        engine
            .deploy_with(bundle, &getriebe_shell::check::SkipCheck)
            .map(|checked| checked.deployment)
            .unwrap();
    }
    if reader.instances().unwrap().is_empty() {
        let created = engine.create(
            Start::Latest(scenario.process.to_string()),
            (scenario.start)(),
        );
        assert_eq!(created.unwrap(), ORDER);
    }
    let give_up = Instant::now() + PATIENCE;
    loop {
        let trouble = trouble.lock().unwrap().clone();
        assert!(trouble.is_empty(), "the engine reported {trouble:?}");
        world.settled(&engine);
        let instance = reader.load(ORDER).unwrap();
        if instance.completed {
            break;
        }
        // Time moves only once the engine is idle: after a crash, a firing in another branch or the next attempt of an
        // effect would otherwise race the move. Where it moves is read again once the engine is idle: the first read
        // may be from before a firing that was under way, such as the cancel at a deadline.
        let targets = |reader: &mut Reader, instance: &Instance| {
            let open: Vec<OutboxEntry> = reader
                .outbox(ORDER)
                .unwrap()
                .into_iter()
                .filter(|e| e.state == EntryState::Open)
                .collect();
            let mut targets: Vec<Timestamp> = open
                .iter()
                .filter_map(|entry| match &entry.kind {
                    EntryKind::Effect(effect) if stale.contains(&(entry.id, effect.attempt)) => {
                        Some(effect.expiry.unwrap() + 1)
                    }
                    _ => None,
                })
                .collect();
            targets.extend((scenario.next)(&process, instance, &open));
            targets.retain(|&to| clock.now() < to);
            targets
        };
        if !targets(&mut reader, &instance).is_empty() {
            engine.wait_idle().unwrap();
            let instance = reader.load(ORDER).unwrap();
            for to in targets(&mut reader, &instance) {
                world.advance(&clock, to);
            }
        }
        assert!(Instant::now() < give_up, "the order did not complete");
        std::thread::sleep(Duration::from_millis(1));
    }
    engine.wait_idle().unwrap();
    let ended = engine.stop();
    assert!(ended.error.is_none(), "{:?}", ended.error);
    world.line("done");
}

// ---- The parent ----

/// What a child logged.
struct Run {
    /// The crash points it passed, in order.
    points: Vec<String>,
    /// Whether it halted at its crash point and was killed.
    killed: bool,
}

/// Runs the child test `name` on the state in `dir`, halting at crash point `halt`, and kills it there. A child that
/// has no crash point `halt` (or none to halt at) must finish the order.
fn run_child(name: &str, dir: &Path, log: &Path, halt: Option<usize>, profile: &str) -> Run {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([name, "--exact", "--ignored", "--test-threads=1", "--quiet"])
        .env(DIR, dir)
        .env(LOG, log)
        .env(PROFILE, profile)
        .env_remove(HALT)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    if let Some(n) = halt {
        command.env(HALT, n.to_string());
    }
    let _ = std::fs::remove_file(log);
    let mut child = Reaped(command.spawn().unwrap());
    let child = &mut child.0;
    let start = Instant::now();
    let killed = loop {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        if text.lines().any(|l| l == "halt") {
            child.kill().unwrap();
            child.wait().unwrap();
            break true;
        }
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "the child failed: {status}");
            break false;
        }
        assert!(
            start.elapsed() < PATIENCE,
            "the child neither halted nor ended"
        );
        std::thread::sleep(Duration::from_millis(1));
    };
    let text = std::fs::read_to_string(log).unwrap();
    assert_eq!(
        killed,
        halt.is_some_and(|n| text.lines().any(|l| l.starts_with(&format!("point {n} ")))),
        "child with halt {halt:?}:\n{text}"
    );
    assert_eq!(killed, !text.lines().any(|l| l == "done"), "{text}");
    let mut points = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("point ") {
            let (n, label) = rest.split_once(' ').unwrap();
            assert_eq!(n.parse::<usize>().unwrap(), points.len() + 1);
            points.push(label.to_string());
        }
    }
    Run { points, killed }
}

/// A child process that is killed when the parent lets go of it, so that a failing check of the parent leaves no
/// halted child behind.
struct Reaped(std::process::Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The durable state of a run after its last child, with the times and attempts that a crash shifts taken out.
#[derive(Debug, PartialEq, Eq)]
pub struct End {
    /// The order: its marking, data, version and completion.
    pub order: Instance,
    /// Its journal, with the time of every effect token, and of every token of a shifted timer place, set to 0; for a
    /// scenario with parallel effects sorted, with the token ids of the bindings set to 0.
    pub journal: Vec<Record>,
    /// Its outbox, with the attempt and lease expiry of every effect set to 0 and none, and the deadline of every timer
    /// of a shifted place set to 0.
    pub outbox: Vec<OutboxEntry>,
}

/// What the receiver saw: per effect id, the attempts with which it was called, and how often it was carried out.
#[derive(Debug, Default)]
struct Seen {
    calls: BTreeMap<(String, OutboxId), Vec<Attempt>>,
    executed: BTreeMap<(String, OutboxId), usize>,
}

fn seen(dir: &Path) -> Seen {
    let text = std::fs::read_to_string(dir.join("receiver.log")).unwrap_or_default();
    let mut seen = Seen::default();
    for line in text.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        match words.as_slice() {
            ["call", handler, id, attempt] => seen
                .calls
                .entry((handler.to_string(), id.parse().unwrap()))
                .or_default()
                .push(attempt.parse().unwrap()),
            ["executed", handler, id] => {
                *seen
                    .executed
                    .entry((handler.to_string(), id.parse().unwrap()))
                    .or_default() += 1;
            }
            _ => panic!("unexpected line of the receiver: {line:?}"),
        }
    }
    seen
}

/// Reads the end state of the run in `dir` and checks what holds for every run: the order is complete, its journal
/// replays to its marking and data (FIRE-004, DATA-004), every outbox entry is closed, and every effect reached the
/// receiver, under its effect id, within its attempt limit, and was carried out exactly once (FIRE-006, FIRE-007).
/// Returns it with the deadlines of the timers of shifted places, in the order of the outbox. With `parallel`, the
/// journal is sorted and the token ids of its bindings are 0 (see [`Scenario::parallel`]).
fn end(
    dir: &Path,
    profile: Profile,
    shifting: &BTreeSet<usize>,
    parallel: bool,
) -> (End, Vec<Timestamp>) {
    let mut store = SqliteStore::open(&dir.join("getriebe.db"), profile).unwrap();
    assert_eq!(store.instances().unwrap(), vec![ORDER]);
    driver::check(&mut store, ORDER).unwrap();
    let order = store.load(ORDER).unwrap();
    assert!(order.completed, "{order:?}");
    let mut journal: Vec<Record> = store
        .journal(ORDER)
        .unwrap()
        .into_iter()
        .map(|r| match r {
            Record::Inbox {
                place,
                answers,
                values,
                ..
            } if shifting.contains(&place) => Record::Inbox {
                place,
                time: 0,
                answers,
                values,
            },
            Record::Fire {
                transition,
                binding,
                writes,
            } if parallel => Record::Fire {
                transition,
                binding: Binding {
                    consumed: binding
                        .consumed
                        .iter()
                        .map(|ids| vec![0; ids.len()])
                        .collect(),
                },
                writes,
            },
            r => r,
        })
        .collect();
    if parallel {
        journal.sort_by_cached_key(|r| format!("{r:?}"));
    }
    let seen = seen(dir);
    let mut effects = BTreeSet::new();
    let mut deadlines = Vec::new();
    let outbox = store
        .outbox(ORDER)
        .unwrap()
        .into_iter()
        .map(|mut e| {
            assert_ne!(e.state, EntryState::Open, "{e:?}");
            if let EntryKind::Timer { place, deadline } = &mut e.kind
                && shifting.contains(place)
            {
                deadlines.push(*deadline);
                *deadline = 0;
            }
            if let EntryKind::Effect(effect) = &mut e.kind {
                let key = (effect.handler.clone(), e.id);
                let calls = seen.calls.get(&key).cloned().unwrap_or_default();
                assert!(
                    !calls.is_empty(),
                    "effect {} never reached the receiver",
                    e.id
                );
                assert!(
                    calls.iter().all(|&a| 1 <= a && a <= effect.attempt),
                    "effect {} with attempt {} was called with {calls:?}",
                    e.id,
                    effect.attempt
                );
                assert!(effect.attempt <= effect.attempt_limit);
                assert_eq!(seen.executed.get(&key), Some(&1), "effect {}", e.id);
                effects.insert(key);
                effect.attempt = 0;
                effect.expiry = None;
            }
            e
        })
        .collect();
    let called: BTreeSet<_> = seen.calls.keys().cloned().collect();
    assert_eq!(
        called, effects,
        "the receiver was called for unknown effects"
    );
    let end = End {
        order,
        journal,
        outbox,
    };
    (end, deadlines)
}

/// The runs of one test: a reference without a crash, then runs with crashes, each in a fresh copy of the state.
pub struct Runs {
    scratch: Scratch,
    child: &'static str,
    profile: &'static str,
    /// The crash points of the reference run.
    pub points: Vec<String>,
    pub reference: End,
    /// The deadlines of the timers of shifted places in the reference, and how much later they may be after a crash.
    deadlines: Vec<Timestamp>,
    max_shift: Timestamp,
    /// The places whose token times a crash may shift.
    shifting: BTreeSet<usize>,
    /// Whether the journals are compared as multisets ([`Scenario::parallel`]).
    parallel: bool,
    pub runs: usize,
    pub children: usize,
}

impl Runs {
    /// Runs the reference of `scenario` for test `test` on the profile `name`.
    pub fn new(test: &str, scenario: &Scenario, name: &'static str) -> Runs {
        let scratch = Scratch::new(test);
        let dir = scratch.path().join("reference");
        std::fs::create_dir_all(&dir).unwrap();
        let log = scratch.path().join("reference.log");
        let shifting = shifting_places(&scenario.compiled(), scenario.shifted);
        let run = run_child(scenario.child, &dir, &log, None, name);
        let (reference, deadlines) = end(&dir, profile(name), &shifting, scenario.parallel);
        Runs {
            scratch,
            child: scenario.child,
            profile: name,
            points: run.points,
            reference,
            deadlines,
            max_shift: scenario.max_shift,
            shifting,
            parallel: scenario.parallel,
            runs: 1,
            children: 1,
        }
    }

    /// A fresh directory for the next run.
    fn fresh(&mut self) -> (PathBuf, PathBuf) {
        self.runs += 1;
        let dir = self.scratch.path().join(format!("run-{}", self.runs));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = self.scratch.path().join(format!("run-{}.log", self.runs));
        (dir, log)
    }

    fn child(&mut self, dir: &Path, log: &Path, halt: Option<usize>) -> Run {
        self.children += 1;
        run_child(self.child, dir, log, halt, self.profile)
    }

    /// The first child of a crash run: killed at reference crash point `i`, after passing the same crash points as the
    /// reference.
    fn kill_first(&mut self, dir: &Path, log: &Path, i: usize) {
        let run = self.child(dir, log, Some(i));
        assert!(run.killed, "the run has no crash point {i}");
        assert_eq!(
            run.points,
            self.points[..i],
            "the run went another way than the reference before crash point {i}"
        );
    }

    /// Lets a child recover the state in `dir` and finish the order, and compares the end with the reference.
    /// Returns the crash points of the recovering child.
    fn recover(&mut self, dir: &Path, log: &Path, what: &str) -> Vec<String> {
        let run = self.child(dir, log, None);
        assert!(!run.killed);
        let (end, deadlines) = end(dir, profile(self.profile), &self.shifting, self.parallel);
        assert_eq!(
            end, self.reference,
            "the end after {what} differs from the reference"
        );
        // The outbox entries, timers with their places among them, equal those of the reference, so both lists of
        // deadlines have the same length and order.
        assert_eq!(deadlines.len(), self.deadlines.len());
        let shifts: Vec<Option<Timestamp>> = deadlines
            .iter()
            .zip(&self.deadlines)
            .map(|(&run, &reference)| run.checked_sub(reference))
            .collect();
        assert!(
            shifts
                .iter()
                .all(|s| s.is_some_and(|s| s <= self.max_shift)),
            "the shifted deadlines after {what} moved by {shifts:?}: earlier than the reference (None) or more than {}",
            self.max_shift
        );
        run.points
    }

    /// A crash at reference crash point `i`, then recovery. Returns the crash points of the recovery and the state at
    /// the crash, for double crashes.
    pub fn single(&mut self, i: usize) -> (Vec<String>, PathBuf) {
        let (dir, log) = self.fresh();
        self.kill_first(&dir, &log, i);
        let snapshot = self.scratch.path().join(format!("crash-{i}"));
        copy_dir(&dir, &snapshot);
        let what = format!("a crash at {i} ({})", self.points[i - 1]);
        let recovery = self.recover(&dir, &log, &what);
        (recovery, snapshot)
    }

    /// A crash at reference crash point `i`, then a crash of the recovering child at its crash point `j`, then
    /// recovery. The state at the first crash is in `snapshot`, its recovery passed the crash points `recovery`.
    pub fn double(&mut self, i: usize, snapshot: &Path, recovery: &[String], j: usize) {
        let (dir, log) = self.fresh();
        copy_dir(snapshot, &dir);
        let run = self.child(&dir, &log, Some(j));
        assert!(run.killed, "the recovery after {i} has no crash point {j}");
        assert_eq!(
            run.points,
            recovery[..j],
            "the recovery after crash point {i} went another way before its crash point {j}"
        );
        let what = format!(
            "a crash at {i} ({}) and one at {j} ({}) of the recovery",
            self.points[i - 1],
            recovery[j - 1]
        );
        self.recover(&dir, &log, &what);
    }

    /// The first reference crash point whose label starts with `prefix`.
    pub fn find(&self, prefix: &str) -> usize {
        find(&self.points, prefix)
    }
}

/// The first crash point of `points` whose label starts with `prefix`, counted from 1.
pub fn find(points: &[String], prefix: &str) -> usize {
    1 + points
        .iter()
        .position(|l| l.starts_with(prefix))
        .unwrap_or_else(|| panic!("no crash point {prefix:?} in {points:?}"))
}

fn copy_dir(from: &Path, to: &Path) {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}
