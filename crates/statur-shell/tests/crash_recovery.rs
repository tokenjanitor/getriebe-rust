//! Main example 1, crash and recovery: the acceptance test of milestone 2 (`docs/roadmap.md`). Wherever the process
//! crashes, the result is the same as without the crash, and no effect is lost.
//!
//! **The order.** One order runs through the engine, on the SQLite store, with the net of [`order_net`] and the
//! description of [`order_description`]; `examples/main/crash-recovery.statur` is the same process in the text
//! notation. Placing the order requests the payment (an effect) and starts the payment deadline (a timer). Once the
//! payment has come back and the deadline has passed, the order is shipped (a second effect). The order writes its
//! item and its total, the payment its reference, and the shipment its parcel number.
//!
//! **The world.** The effects go to fake handlers ([`Fake`]) that stand for a receiver outside the process: the
//! payment provider and the carrier. The fakes run in the child, but the receiver's state lives in a synced file of its
//! own, which outlives the kill as an outside system would: every call it gets, and every effect id it has carried
//! out. It carries out each effect id once and answers repeated calls of an id with the same values: it deduplicates
//! by effect id. The test clock of the engine is the time of the world; the child keeps it in a synced file, so that
//! it does not go back across a crash. Time moves only when nothing else can happen: past the expiry of a lease
//! written before a crash, so that the next attempt is handed out, and to the deadline once the payment has been
//! taken; never while a commit or a hand-over is between its two crash points.
//!
//! **The crash points.** A crash point is a place in the run where the durable state can stand when the process
//! dies: before and after every commit of the store (the deployment of the order process, a creation, a firing, a
//! lease, an answering token), and, at every hand-over to the outside, before the receiver has recorded the call and
//! after it has recorded it, before the reply leaves. A child process (this test binary, started again with the ignored child test as filter) counts the
//! crash points it passes and logs each one to a synced file. Told to halt at point `n`, it stops there, and the parent
//! kills it with SIGKILL (`Child::kill` on Unix). Every other thread that would change the durable state waits for the
//! halted one: the store and the receiver at their next crash point, the time of the world until no commit or
//! hand-over is under way. So the durable state at the kill is the one at the crash point.
//!
//! **The runs.** A run without a crash is the reference and names the crash points. Then, for every crash point,
//! a run is killed there and a new child recovers and finishes the order; for a double crash, the recovering child is
//! killed too, at every crash point of its own run, and a third child finishes. After each run the store holds the
//! same instance as the reference (marking, instance data, version, completion), the same journal and the same outbox
//! entries, except for the times and attempts that a crash shifts; every effect has reached the receiver, under its
//! effect id, and the receiver has carried out each effect exactly once. The enumeration is complete because every
//! commit passes through the store of the child ([`Gate`]), the deployment too, and every hand-over through the
//! receiver (only the schema is created before, when the first child opens the store, before any process exists); it
//! is stable because every killed run passes the same crash points as the run it repeats up to the kill.
//!
//! The attempt limit of the effects is 3: a crash after the lease of an attempt costs that attempt, and a run crashes
//! at most twice. A third crash in the same effect would fail it, which is the defined outcome of an effect whose
//! attempts all expire (CONC-008), not a lost effect.

#![cfg(unix)]

mod common;

use common::Scratch;
use statur_core::net::{Net, Request, Timestamp, Transition};
use statur_shell::effects::Call;
use statur_shell::engine::{Config, Embedding, Engine, Start};
use statur_shell::handler::{Behaviour, Fake, Handlers};
use statur_shell::machine::Notice;
use statur_shell::{Clock, TestClock};
use statur_store::driver::{self, Description, TransitionSpec};
use statur_store::expr::{self, Assignment};
use statur_store::{
    Accepted, Answer, Attempt, Commit, Data, DataSchema, EffectSpec, EntryKind, EntryState,
    FireArgs, GroupStore, Instance, InstanceId, Message, OutboxEntry, OutboxId, Profile, Record,
    Reply, SqliteStore, Store, StoreError, Type, Value, Write,
};
use statur_store::{
    Bundle, Deployed, Deployment, DeploymentId, Process, ProcessId, ProcessVersion, Source,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---- The order ----

/// Places of the order net.
const PLACED: usize = 0;
const AWAITING: usize = 1;
const WAITING: usize = 2;
const PAID_IN: usize = 3;
const DECLINED_IN: usize = 4;
const DUE: usize = 5;
const PAID: usize = 6;
const SHIPPING: usize = 7;
const SHIPPED_IN: usize = 8;
const LOST_IN: usize = 9;
const PLACES: usize = 10;

/// Transitions of the order net, by index.
const NAMES: [&str; 4] = ["place", "confirm", "ship", "deliver"];

/// The payment deadline: seven days, in milliseconds.
const DEADLINE: u64 = 7 * 24 * 60 * 60 * 1000;

/// The lease of an attempt: one minute.
const LEASE: u64 = 60 * 1000;

/// The attempt limit of both effects: more than the crashes of a run.
const ATTEMPTS: Attempt = 3;

/// The time of the world when the first child starts.
const START: Timestamp = 1_000_000;

/// The order: the only instance of a run.
const ORDER: InstanceId = 1;

/// The initial marking: one token in `PLACED`.
fn counts() -> Vec<usize> {
    let mut c = vec![0; PLACES];
    c[PLACED] = 1;
    c
}

/// The order net, a hand translation of `examples/main/crash-recovery.statur` until the notation compiles. It folds
/// the transitions of the translation that follow one another without a choice into one: the split and the starts of
/// the payment and the deadline into `place`, the join, the end of the deadline and the start of the shipment into
/// `ship`.
///
/// - `place`: `PLACED` → `AWAITING`, `WAITING`; requests the payment (result `PAID_IN`, failure `DECLINED_IN`) and
///   the deadline (`DUE`).
/// - `confirm`: `AWAITING` + `PAID_IN` → `PAID`.
/// - `ship`: `PAID` + `WAITING` + `DUE` → `SHIPPING`; requests the shipment (result `SHIPPED_IN`, failure `LOST_IN`).
/// - `deliver`: `SHIPPING` + `SHIPPED_IN` → nothing.
///
/// As in the translation, no transition takes a failure token: a failed effect leaves the order stuck until boundary
/// events can catch it (M5). Nor can the deadline withdraw a payment under way: its token waits in `DUE` until the
/// payment has come back.
fn order_net() -> Net {
    let t = |pre: &[usize], post: &[usize], requests: Vec<Request>| {
        let row = |places: &[usize]| {
            let mut v = vec![0; PLACES];
            for &p in places {
                v[p] = 1;
            }
            v
        };
        Transition {
            pre: row(pre),
            post: row(post),
            requests,
            withdraw: vec![],
        }
    };
    Net::new(
        PLACES,
        vec![PAID_IN, DECLINED_IN, DUE, SHIPPED_IN, LOST_IN],
        vec![
            t(
                &[PLACED],
                &[AWAITING, WAITING],
                vec![
                    Request::Effect {
                        result: PAID_IN,
                        failure: DECLINED_IN,
                    },
                    Request::Timer {
                        place: DUE,
                        duration: DEADLINE,
                    },
                ],
            ),
            t(&[AWAITING, PAID_IN], &[PAID], vec![]),
            t(
                &[PAID, WAITING, DUE],
                &[SHIPPING],
                vec![Request::Effect {
                    result: SHIPPED_IN,
                    failure: LOST_IN,
                }],
            ),
            t(&[SHIPPING, SHIPPED_IN], &[], vec![]),
        ],
    )
    .unwrap()
}

fn data(pairs: &[(&str, Value)]) -> Data {
    pairs
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

/// The handler names of the two effects.
const PAYMENT: &str = "payment";
const SHIPMENT: &str = "shipment";

fn effect(handler: &str, inputs: &[&str], results: &[&str]) -> EffectSpec {
    EffectSpec {
        handler: handler.to_string(),
        attempt_limit: ATTEMPTS,
        lease_duration: LEASE,
        inputs: names(inputs),
        results: names(results),
    }
}

/// The shell's description of the order net: the instance data and, per transition, its effects and its writes.
/// `place` writes the item and the total (the start data of the notation, which the engine cannot take yet); the
/// payment receives both and writes its reference; the shipment receives the item and the reference and writes the
/// parcel number.
fn order_description() -> Description {
    let none = TransitionSpec::default;
    Description {
        schema: DataSchema::new([
            ("item".to_string(), Type::Text),
            ("total".to_string(), Type::Int),
            ("payment".to_string(), Type::Text),
            ("parcel".to_string(), Type::Text),
        ]),
        transitions: vec![
            TransitionSpec {
                effects: vec![effect(PAYMENT, &["item", "total"], &["payment"])],
                data: vec![
                    Assignment::set("item", expr::text("book")),
                    Assignment::set("total", expr::int(4200)),
                ],
                ..none()
            },
            none(),
            TransitionSpec {
                effects: vec![effect(SHIPMENT, &["item", "payment"], &["parcel"])],
                ..none()
            },
            none(),
        ],
    }
}

// ---- The child ----

/// The directory of the durable state of a run: the database, the receiver's file and the time of the world.
const DIR: &str = "STATUR_CRASH_RECOVERY_DIR";
/// The log of the child: its crash points and its progress.
const LOG: &str = "STATUR_CRASH_RECOVERY_LOG";
/// The crash point at which the child halts, counted from 1; unset to run to the end.
const HALT: &str = "STATUR_CRASH_RECOVERY_HALT";
/// The profile of the store: `durable` or `dev`.
const PROFILE: &str = "STATUR_CRASH_RECOVERY_PROFILE";

/// How long a child may take to finish the order, and the parent to wait for a line of a child.
const PATIENCE: Duration = Duration::from_secs(60);

/// What a child shares between its threads: its log, the count of crash points it has passed, the one to halt at, and
/// how many commits and hand-overs are between their two crash points.
struct World {
    dir: PathBuf,
    log: Mutex<File>,
    passed: AtomicUsize,
    halt: Option<usize>,
    busy: AtomicUsize,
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

    /// Moves the time of the world, and `clock` with it, forward to `to`, unless a commit or a hand-over is under way;
    /// then the caller tries again later. The move holds the log, so it never happens while a thread is halted: a
    /// commit's changes are visible before its second crash point, and the time must not move at a kill there. The
    /// time is synced, and replaced in one rename, before the clock moves, so the next child starts no earlier.
    fn advance(&self, clock: &TestClock, to: Timestamp) {
        let mut log = self.log.lock().unwrap();
        if clock.now() >= to || self.busy.load(Ordering::SeqCst) > 0 {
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
}

impl Receiver {
    /// Takes `call` for `handler`, with a crash point before it records the call and one after.
    fn receive(&self, handler: &str, call: &Call) -> Data {
        self.world.busy(|| self.record(handler, call))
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
        answer(handler, id, call)
    }
}

/// The values the receiver answers for effect `id` of `handler`, from the effect id and the inputs alone, so that
/// every call of an id gets the same answer. The inputs must be the ones the order wrote (FIRE-010).
fn answer(handler: &str, id: OutboxId, call: &Call) -> Data {
    let text = |s: &str| Some(Value::Text(s.to_string()));
    assert_eq!(call.inputs["item"], text("book"), "the inputs of {id}");
    match handler {
        PAYMENT => {
            assert_eq!(call.inputs["total"], Some(Value::Int(4200)));
            data(&[("payment", Value::Text(format!("payment {id}")))])
        }
        _ => {
            let Some(Value::Text(payment)) = &call.inputs["payment"] else {
                panic!("the shipment of {id} has no payment: {:?}", call.inputs);
            };
            data(&[("parcel", Value::Text(format!("parcel {id} for {payment}")))])
        }
    }
}

/// A store that passes a crash point before and after every commit it passes on.
struct Gate {
    inner: SqliteStore,
    world: Arc<World>,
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
}

/// What a write does, for the label of its crash points.
fn label(write: &Write) -> String {
    match write {
        Write::Deploy { .. } => "deploy".to_string(),
        Write::Create { .. } => "create".to_string(),
        Write::Fire { fire, .. } => format!("fire {}", NAMES[fire.transition]),
        Write::Lease { entry, attempt, .. } => format!("lease {entry} attempt {}", attempt + 1),
        Write::Answer { entry, answer, .. } => answer_label(*entry, answer),
        Write::Message { id, message } => format!("message {} to {id}", message.name),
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

    fn sources(&mut self, id: DeploymentId) -> Result<Vec<Source>, StoreError> {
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
        let label = format!("fire {}", NAMES[fire.transition]);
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
        self.pass(label, |s| s.answer(entry, answer))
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

impl GroupStore for Gate {
    fn write_group(
        &mut self,
        writes: &[Write],
    ) -> Result<Vec<Result<Reply, StoreError>>, StoreError> {
        let label = writes.iter().map(label).collect::<Vec<_>>().join(" + ");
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

/// The child: starts the engine on the store of the run, places the order if the store has none, moves the time of
/// the world when nothing else can happen, and waits until the order is complete.
#[test]
#[ignore = "child process of the crash-recovery tests"]
fn crash_recovery_child() {
    let (Ok(dir), Ok(log)) = (std::env::var(DIR), std::env::var(LOG)) else {
        return;
    };
    // A failed check on any thread, a handler's among them, ends the child at once instead of after its patience. The
    // message goes straight to stderr, past the capture of the test harness.
    std::panic::set_hook(Box::new(|info| {
        let _ = writeln!(std::io::stderr(), "crash-recovery child: {info}");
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
    });
    world.line("start");
    let net = Arc::new(order_net());
    let store = SqliteStore::open(
        &world.dir.join("statur.db"),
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
    for handler in [PAYMENT, SHIPMENT] {
        let receiver = Receiver {
            world: Arc::clone(&world),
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
    let config = Config {
        scan_interval: None,
        ..Config::default()
    };
    let mut gate = Gate {
        inner: store,
        world: Arc::clone(&world),
    };
    // The first child deploys the order process; a kill during that commit leaves none, and the next child deploys
    // it again (STORE-013).
    let process = match reader.processes().unwrap().first() {
        Some(v) => v.id,
        None => {
            let order = Process::from_net("order", &net, &counts(), order_description());
            gate.deploy(&Bundle::of(vec![order])).unwrap().processes[0].id
        }
    };
    let engine = Engine::start(
        gate,
        reader.another().unwrap(),
        Arc::new(clock.clone()),
        config,
        Embedding { handlers, observer },
    )
    .unwrap();
    if reader.instances().unwrap().is_empty() {
        assert_eq!(
            engine.create(Start::Version(process), Data::new()).unwrap(),
            ORDER
        );
    }
    let give_up = Instant::now() + PATIENCE;
    loop {
        let trouble = trouble.lock().unwrap().clone();
        assert!(trouble.is_empty(), "the engine reported {trouble:?}");
        let order = reader.load(ORDER).unwrap();
        if order.completed {
            break;
        }
        let outbox = reader.outbox(ORDER).unwrap();
        for entry in outbox.iter().filter(|e| e.state == EntryState::Open) {
            match &entry.kind {
                EntryKind::Effect(effect) if stale.contains(&(entry.id, effect.attempt)) => {
                    world.advance(&clock, effect.expiry.unwrap() + 1);
                }
                // The payment has been taken: the next thing to happen is the deadline.
                EntryKind::Timer { deadline, .. }
                    if order.marking.token_slice().iter().any(|t| t.place == PAID) =>
                {
                    world.advance(&clock, *deadline);
                }
                _ => {}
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

/// Runs a child on the state in `dir`, halting at crash point `halt`, and kills it there. A child that has no crash
/// point `halt` (or none to halt at) must finish the order.
fn run_child(dir: &Path, log: &Path, halt: Option<usize>, profile: &str) -> Run {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "crash_recovery_child",
            "--exact",
            "--ignored",
            "--test-threads=1",
            "--quiet",
        ])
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
struct End {
    /// The order: its marking, data, version and completion.
    order: Instance,
    /// Its journal, with the time of every effect token set to 0.
    journal: Vec<Record>,
    /// Its outbox, with the attempt and lease expiry of every effect set to 0 and none.
    outbox: Vec<OutboxEntry>,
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
fn end(dir: &Path, profile: Profile) -> End {
    let mut store = SqliteStore::open(&dir.join("statur.db"), profile).unwrap();
    assert_eq!(store.instances().unwrap(), vec![ORDER]);
    driver::check(&mut store, ORDER).unwrap();
    let order = store.load(ORDER).unwrap();
    assert!(order.completed, "{order:?}");
    let effect_places = [PAID_IN, DECLINED_IN, SHIPPED_IN, LOST_IN];
    let journal = store
        .journal(ORDER)
        .unwrap()
        .into_iter()
        .map(|r| match r {
            Record::Inbox {
                place,
                answers,
                values,
                ..
            } if effect_places.contains(&place) => Record::Inbox {
                place,
                time: 0,
                answers,
                values,
            },
            r => r,
        })
        .collect();
    let seen = seen(dir);
    let mut effects = BTreeSet::new();
    let outbox = store
        .outbox(ORDER)
        .unwrap()
        .into_iter()
        .map(|mut e| {
            assert_ne!(e.state, EntryState::Open, "{e:?}");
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
    End {
        order,
        journal,
        outbox,
    }
}

/// The runs of one test: a reference without a crash, then runs with crashes, each in a fresh copy of the state.
struct Runs {
    scratch: Scratch,
    profile: &'static str,
    /// The crash points of the reference run.
    points: Vec<String>,
    reference: End,
    runs: usize,
    children: usize,
}

impl Runs {
    fn new(test: &str, name: &'static str) -> Runs {
        let scratch = Scratch::new(test);
        let dir = scratch.path().join("reference");
        std::fs::create_dir_all(&dir).unwrap();
        let log = scratch.path().join("reference.log");
        let run = run_child(&dir, &log, None, name);
        let reference = end(&dir, profile(name));
        // The order went the way of a payment and a shipment.
        assert!(reference.order.data.contains_key("payment"));
        assert!(reference.order.data.contains_key("parcel"));
        Runs {
            scratch,
            profile: name,
            points: run.points,
            reference,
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
        run_child(dir, log, halt, self.profile)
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
        let end = end(dir, profile(self.profile));
        assert_eq!(
            end, self.reference,
            "the end after {what} differs from the reference"
        );
        run.points
    }

    /// A crash at reference crash point `i`, then recovery. Returns the crash points of the recovery and the state at
    /// the crash, for double crashes.
    fn single(&mut self, i: usize) -> (Vec<String>, PathBuf) {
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
    fn double(&mut self, i: usize, snapshot: &Path, recovery: &[String], j: usize) {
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
    fn find(&self, prefix: &str) -> usize {
        1 + self
            .points
            .iter()
            .position(|l| l.starts_with(prefix))
            .unwrap_or_else(|| panic!("no crash point {prefix:?} in {:?}", self.points))
    }
}

fn copy_dir(from: &Path, to: &Path) {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

// FIRE-005, FIRE-006, FIRE-007, FIRE-010, FIRE-008, CONC-008: the main example of crash and recovery, a short
// selection inside the gates, on the dev profile (which survives the kill of a process, like the durable one). A crash
// after a lease, in each half of a hand-over, after the firing that the deadline waits for, before the timer token and
// after the completing firing, and one double crash: after the payment was carried out, then in the hand-over of the
// next attempt. Each ends as the reference does.
#[test]
fn an_order_ends_as_without_a_crash() {
    let mut runs = Runs::new("an_order_ends_as_without_a_crash", "dev");
    for prefix in [
        "after commit lease",
        "handover payment",
        "after commit fire confirm",
        "before commit timer",
        "after commit fire deliver",
    ] {
        let i = runs.find(prefix);
        runs.single(i);
    }
    let i = runs.find("executed payment");
    let (recovery, snapshot) = runs.single(i);
    let j = 1 + recovery
        .iter()
        .position(|l| l.starts_with("handover payment"))
        .unwrap();
    runs.double(i, &snapshot, &recovery, j);
}

// FIRE-005, FIRE-006, FIRE-007, FIRE-010, FIRE-008, CONC-008: the main example of crash and recovery, with
// every crash point of the reference run, and for each of them every crash point of the recovery that follows, on
// the durable profile. Each run ends as the reference does: the same order with its data, the same journal and
// outbox but for times and attempts, every effect carried out once by the receiver. Outside the gates.
#[test]
#[ignore = "slow: every crash point and every pair of them"]
fn an_order_ends_as_without_a_crash_wherever_it_crashes() {
    let mut runs = Runs::new(
        "an_order_ends_as_without_a_crash_wherever_it_crashes",
        "durable",
    );
    let started = Instant::now();
    let mut pairs = 0;
    for i in 1..=runs.points.len() {
        let (recovery, snapshot) = runs.single(i);
        for j in 1..=recovery.len() {
            runs.double(i, &snapshot, &recovery, j);
            pairs += 1;
        }
    }
    eprintln!(
        "{} crash points, {pairs} double crashes, {} runs with {} children in {:.1?}: {:#?}",
        runs.points.len(),
        runs.runs,
        runs.children,
        started.elapsed(),
        runs.points,
    );
}
