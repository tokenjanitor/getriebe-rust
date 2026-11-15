//! Helpers shared by the integration tests: a seeded random generator, scratch directories, the comparison of store
//! results, a store wrapper that runs a hook around every commit, a client of the store thread, and a net with an
//! effect, a timer and instance data together with a deterministic policy that carries them out.

// Every test binary includes this module and uses a different part of it.
#![allow(dead_code)]

use statur_core::net::{Net, Request, Timestamp, Transition};
use statur_store::driver::{self, Description, TransitionSpec};
use statur_store::expr::{self, Assignment};
use statur_store::{
    Accepted, Answer, Attempt, Bundle, Commit, Data, DataSchema, Deployed, Deployment,
    DeploymentId, EffectSpec, EntryKind, EntryState, FireArgs, GroupStore, Instance, InstanceId,
    Message, OutboxEntry, OutboxId, Process, ProcessId, ProcessVersion, Reader, Record, Reply,
    Source, Store, StoreError, StoreHandle, Type, Value, Write,
};
use statur_store::{Aliases, own_names};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

/// A small seeded generator (SplitMix64). `STATUR_SEED=<seed>` repeats a run; a generator from [`Rng::from_env`]
/// prints its seed when it is dropped during a panic, so that the seed of a failed run stands next to the failure.
pub struct Rng {
    state: u64,
    /// The test and the seed it started from, for the message on a panic; `None` for a seed fixed in the code.
    origin: Option<(String, u64)>,
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng {
            state: seed,
            origin: None,
        }
    }

    /// A generator seeded from `STATUR_SEED`, or from the clock. Prints the seed at the start (a run that hangs never
    /// panics) and again if the test panics while the generator is alive: keep it alive until the last assertion. A
    /// panic that is caught later, or one that a `#[should_panic]` test expects, prints the line too.
    pub fn from_env(test: &str) -> Rng {
        let seed = match std::env::var("STATUR_SEED") {
            Ok(s) => s.parse().expect("STATUR_SEED must be a number"),
            Err(_) => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos() as u64,
        };
        eprintln!("{test}: STATUR_SEED={seed}");
        Rng {
            state: seed,
            origin: Some((test.to_string(), seed)),
        }
    }

    /// The line printed when a test with this generator panics, if it came from the environment.
    fn failure_line(&self) -> Option<String> {
        let binary = env!("CARGO_CRATE_NAME");
        self.origin.as_ref().map(|(test, seed)| {
            format!(
                "{test} failed with STATUR_SEED={seed}; repeat it with \
                 STATUR_SEED={seed} cargo test -p statur-store --test {binary} -- --exact {test}"
            )
        })
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in `0..n`; `n` must be positive.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    /// An index in `0..n`; `n` must be positive.
    pub fn index(&mut self, n: usize) -> usize {
        self.below(n as u64) as usize
    }

    /// True with probability `percent` / 100.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.index(i + 1));
        }
    }
}

impl Drop for Rng {
    fn drop(&mut self) {
        if std::thread::panicking()
            && let Some(line) = self.failure_line()
        {
            eprintln!("{line}");
        }
    }
}

/// A fresh, empty directory under the build's scratch directory, removed again when the guard is dropped.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("statur-store")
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

/// The logical kind of a store error, comparable across stores. Backend errors (SQLite, I/O) have no counterpart in
/// the model store and fail the test.
pub fn kind(e: &StoreError) -> String {
    match e {
        StoreError::Sqlite(_)
        | StoreError::Io(_)
        | StoreError::CommitFailed(_)
        | StoreError::Stopped => {
            panic!("backend error: {e}")
        }
        other => format!("{other:?}"),
    }
}

// ---- A store with a hook around every commit ----

/// Where a commit stands when the hook of a gate runs: before the gate passes it on, or after the inner store has
/// returned from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Before,
    After,
}

/// The hook of a gate: it receives the phase and the number of writes of the commit (1 for a single write).
pub type Hook = Box<dyn FnMut(Phase, usize) + Send>;

/// A store that runs a hook before and after every commit it passes on to `inner`: a write or a group of writes.
/// Reads pass without the hook.
pub struct Gate<S> {
    pub inner: S,
    hook: Hook,
}

impl<S> Gate<S> {
    pub fn new(inner: S, hook: impl FnMut(Phase, usize) + Send + 'static) -> Gate<S> {
        Gate {
            inner,
            hook: Box::new(hook),
        }
    }

    fn pass<T>(&mut self, writes: usize, call: impl FnOnce(&mut S) -> T) -> T {
        (self.hook)(Phase::Before, writes);
        let result = call(&mut self.inner);
        (self.hook)(Phase::After, writes);
        result
    }
}

impl<S: Store> Store for Gate<S> {
    fn deploy(&mut self, bundle: &Bundle) -> Result<Deployment, StoreError> {
        self.pass(1, |s| s.deploy(bundle))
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
        self.pass(1, |s| s.create(process, start, data))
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
        self.pass(1, |s| s.fire(id, fire))
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        self.pass(1, |s| s.lease(entry, attempt, now))
    }

    fn answer(&mut self, entry: OutboxId, answer: Answer) -> Result<Accepted, StoreError> {
        self.pass(1, |s| s.answer(entry, answer))
    }

    fn message(&mut self, id: InstanceId, message: &Message) -> Result<Accepted, StoreError> {
        self.pass(1, |s| s.message(id, message))
    }

    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        self.inner.outbox(id)
    }

    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        self.inner.open_entries()
    }
}

impl<S: GroupStore> GroupStore for Gate<S> {
    fn write_group(
        &mut self,
        writes: &[Write],
    ) -> Result<Vec<Result<Reply, StoreError>>, StoreError> {
        self.pass(writes.len(), |s| s.write_group(writes))
    }
}

/// A hook that holds the first commit before it is passed on, so that writes can pile up in the queue of a store
/// thread: it sends on the first channel when it holds, and waits until the second channel receives. Later commits
/// pass.
pub fn hold_first() -> (
    impl FnMut(Phase, usize) + Send + 'static,
    Receiver<()>,
    Sender<()>,
) {
    let (held, on_hold) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let mut first = true;
    let hook = move |phase, _| {
        if phase == Phase::Before && first {
            first = false;
            held.send(()).unwrap();
            released.recv().unwrap();
        }
    };
    (hook, on_hold, release)
}

/// The reply of a store thread as the text of its value, comparable with the result of the same call of the store
/// interface, as `format!("{v:?}")` gives it.
pub fn reply_text(r: Result<Reply, StoreError>) -> Result<String, StoreError> {
    r.map(|reply| match reply {
        Reply::Deployed(deployment) => format!("{deployment:?}"),
        Reply::Created(id) => format!("{id:?}"),
        Reply::Fired(commit) => format!("{commit:?}"),
        Reply::Leased(entry) => format!("{entry:?}"),
        Reply::Accepted(accepted) => format!("{accepted:?}"),
    })
}

// ---- A client of the store thread ----

/// The store interface on a store thread and a reader: writes go through the thread and wait for their reply, reads
/// go through the reader and see every write that has replied. Once the thread has stopped after a commit error, every
/// call fails with `Stopped`, as with the store itself.
pub struct Client {
    handle: StoreHandle,
    reader: Reader,
}

impl Client {
    pub fn new(handle: StoreHandle, reader: Reader) -> Client {
        Client { handle, reader }
    }

    fn running(&self) -> Result<(), StoreError> {
        if self.handle.failed() {
            Err(StoreError::Stopped)
        } else {
            Ok(())
        }
    }

    fn call(&self, write: Write) -> Result<Reply, StoreError> {
        self.running()?;
        self.handle.call(write)
    }
}

/// The reply of a write was not of its kind; the store thread never does this.
fn mismatch(reply: Reply) -> ! {
    unreachable!("the store thread replied with {reply:?} to a write of another kind")
}

impl Store for Client {
    fn deploy(&mut self, bundle: &Bundle) -> Result<Deployment, StoreError> {
        match self.call(Write::Deploy {
            bundle: Arc::new(bundle.clone()),
        })? {
            Reply::Deployed(d) => Ok(d),
            other => mismatch(other),
        }
    }

    fn processes(&mut self) -> Result<Vec<ProcessVersion>, StoreError> {
        self.running()?;
        self.reader.processes()
    }

    fn process(&mut self, id: ProcessId) -> Result<Arc<Deployed>, StoreError> {
        self.running()?;
        self.reader.process(id)
    }

    fn sources(&mut self, id: DeploymentId) -> Result<Vec<Source>, StoreError> {
        self.running()?;
        self.reader.sources(id)
    }

    fn create(
        &mut self,
        process: ProcessId,
        start: Timestamp,
        data: &Data,
    ) -> Result<InstanceId, StoreError> {
        match self.call(Write::Create {
            process,
            start,
            data: data.clone(),
        })? {
            Reply::Created(id) => Ok(id),
            other => mismatch(other),
        }
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        self.running()?;
        self.reader.instances()
    }

    fn load(&mut self, id: InstanceId) -> Result<Instance, StoreError> {
        self.running()?;
        self.reader.load(id)
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        self.running()?;
        self.reader.journal(id)
    }

    fn fire(&mut self, id: InstanceId, fire: &FireArgs) -> Result<Commit, StoreError> {
        match self.call(Write::Fire {
            id,
            fire: fire.clone(),
        })? {
            Reply::Fired(commit) => Ok(commit),
            other => mismatch(other),
        }
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        match self.call(Write::Lease {
            entry,
            attempt,
            now,
        })? {
            Reply::Leased(entry) => Ok(entry),
            other => mismatch(other),
        }
    }

    fn answer(&mut self, entry: OutboxId, answer: Answer) -> Result<Accepted, StoreError> {
        match self.call(Write::Answer { entry, answer })? {
            Reply::Accepted(accepted) => Ok(accepted),
            other => mismatch(other),
        }
    }

    fn message(&mut self, id: InstanceId, message: &Message) -> Result<Accepted, StoreError> {
        let message = message.clone();
        match self.call(Write::Message { id, message })? {
            Reply::Accepted(accepted) => Ok(accepted),
            other => mismatch(other),
        }
    }

    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        self.running()?;
        self.reader.outbox(id)
    }

    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        self.running()?;
        self.reader.open_entries()
    }
}

// ---- Deployments ----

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
) -> Result<InstanceId, StoreError> {
    let process = deploy(store, net, counts, description);
    store.create(process, start, &Data::new())
}

// ---- A net with an effect and a timer ----

/// Places of the effects net.
pub const START: usize = 0;
pub const WAIT_EFFECT: usize = 1;
pub const WAIT_TIMER: usize = 2;
pub const RESULT: usize = 3;
pub const FAILURE: usize = 4;
pub const TIMER: usize = 5;
pub const EFFECT_DONE: usize = 6;
pub const TIMER_DONE: usize = 7;
pub const DONE: usize = 8;

/// The duration of the timer request, in milliseconds.
pub const TIMER_DURATION: u64 = 10;

/// The attempt limit of the effect.
pub const ATTEMPT_LIMIT: u32 = 2;

/// A net with an effect and a timer. `request` consumes the start token and requests an effect (result place
/// `RESULT`, failure place `FAILURE`) and a timer (place `TIMER`); `ok` or `failed` take the answer of the effect,
/// `timeout` the timer token, and `finish` joins both branches into `DONE`.
pub fn effects_net() -> Net {
    effects_net_with(false)
}

/// The effects net with one more transition, `end`, that consumes the token in `DONE` and produces nothing, so that
/// its last firing completes the instance (FIRE-008).
pub fn ending_effects_net() -> Net {
    effects_net_with(true)
}

fn effects_net_with(end: bool) -> Net {
    let row = |pairs: &[(usize, usize)]| {
        let mut v = vec![0; 9];
        for &(p, w) in pairs {
            v[p] = w;
        }
        v
    };
    let t = |pre: &[(usize, usize)], post: &[(usize, usize)], requests: Vec<Request>| Transition {
        pre: row(pre),
        post: row(post),
        requests,
        withdraw: vec![],
    };
    Net::new(
        9,
        vec![RESULT, FAILURE, TIMER],
        vec![
            t(
                &[(START, 1)],
                &[(WAIT_EFFECT, 1), (WAIT_TIMER, 1)],
                vec![
                    Request::Effect {
                        result: RESULT,
                        failure: FAILURE,
                    },
                    Request::Timer {
                        place: TIMER,
                        duration: TIMER_DURATION,
                    },
                ],
            ),
            t(
                &[(WAIT_EFFECT, 1), (RESULT, 1)],
                &[(EFFECT_DONE, 1)],
                vec![],
            ),
            t(
                &[(WAIT_EFFECT, 1), (FAILURE, 1)],
                &[(EFFECT_DONE, 1)],
                vec![],
            ),
            t(&[(WAIT_TIMER, 1), (TIMER, 1)], &[(TIMER_DONE, 1)], vec![]),
            t(&[(EFFECT_DONE, 1), (TIMER_DONE, 1)], &[(DONE, 1)], vec![]),
        ]
        .into_iter()
        .chain(end.then(|| t(&[(DONE, 1)], &[], vec![])))
        .collect(),
    )
    .unwrap()
}

/// The set of the names `names`.
pub fn names(names: &[&str]) -> std::collections::BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

/// Instance data from `(name, value)` pairs.
pub fn data(pairs: &[(&str, Value)]) -> Data {
    pairs
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

/// The schema of the effects net: a counter, the text of the request, the reply and a flag of the result, a note that
/// only the end of the effect writes, and the echo of the reply.
pub fn effects_schema() -> DataSchema {
    DataSchema::new([
        ("count".to_string(), Type::Int),
        ("request".to_string(), Type::Text),
        ("reply".to_string(), Type::Bytes),
        ("ok".to_string(), Type::Bool),
        ("note".to_string(), Type::Text),
        ("echo".to_string(), Type::Bytes),
    ])
}

/// The description of the effects net. `request` sets the counter to 1 and writes the text of its request, and its
/// effect receives `count`, `request` and `note` (unset at that time) and may write `reply` and `ok`; `ok` copies the
/// reply to `echo` and writes a note, `failed` clears the flag, and `finish` sets the counter to 2.
pub fn effects_description() -> Description {
    let none = TransitionSpec::default;
    Description {
        schema: effects_schema(),
        transitions: vec![
            TransitionSpec {
                effects: vec![EffectSpec {
                    handler: "work".to_string(),
                    attempt_limit: ATTEMPT_LIMIT,
                    lease_duration: 1000,
                    inputs: own_names(["count", "note", "request"]),
                    results: own_names(["ok", "reply"]),
                }],
                data: vec![
                    Assignment::set("count", expr::int(1)),
                    Assignment::set("request", expr::text("request 1")),
                ],
                ..none()
            },
            TransitionSpec {
                data: vec![
                    Assignment::copy("echo", "reply"),
                    Assignment::set("note", expr::text("replied")),
                ],
                ..none()
            },
            TransitionSpec {
                data: vec![Assignment::set("ok", expr::boolean(false))],
                ..none()
            },
            none(),
            TransitionSpec {
                data: vec![Assignment::set("count", expr::int(2))],
                ..none()
            },
        ],
    }
}

/// The values of the result of the effect of instance `id`: a reply that depends on the instance, and the flag.
pub fn result_values(id: InstanceId) -> Data {
    data(&[
        ("ok", Value::Bool(true)),
        (
            "reply",
            Value::Bytes(
                id.to_le_bytes()
                    .iter()
                    .copied()
                    .take(1 + (id % 8) as usize)
                    .collect(),
            ),
        ),
    ])
}

/// How the policy answers the effect of instance `id`: after how many attempts, and with a result or a failure.
/// Instances take the three cases in turn: one attempt and a result, two attempts and a failure, two attempts and a
/// result.
pub fn plan(id: InstanceId) -> (u32, bool) {
    match id % 3 {
        0 => (1, true),
        1 => (2, false),
        _ => (2, true),
    }
}

/// One step of a deterministic policy that carries instance `id` of the effects net to its end: fire if anything is
/// enabled; else lease the next attempt of the open effect or answer it as `plan` says; else answer the open timer.
/// Every step is one committed write; refused writes on the way are asserted, not counted. Returns false when
/// nothing is left to do.
///
/// The policy also tries the writes the store must refuse: an answer before the first lease, a lease of a stale
/// attempt, the answer of a stale attempt, a failure before the last attempt, a result with values its request does
/// not declare or of the wrong type, and a duplicate answer.
pub fn step<S: Store + ?Sized>(store: &mut S, id: InstanceId) -> Result<bool, StoreError> {
    if driver::fire_next(store, id)?.is_some() {
        return Ok(true);
    }
    let Some(entry) = store
        .outbox(id)?
        .into_iter()
        .find(|e| e.state == EntryState::Open)
    else {
        return Ok(false);
    };
    let start = store.load(id)?.marking.start_time();
    match entry.kind {
        EntryKind::Timer { .. } => {
            store.answer(entry.id, Answer::Timer)?;
        }
        EntryKind::Effect(effect) => {
            let (attempts, succeeds) = plan(id);
            let a = effect.attempt;
            let result = |attempt, time| Answer::Result {
                attempt,
                time,
                values: result_values(id),
            };
            if a == 0 {
                refused(store.answer(entry.id, result(0, start)));
            } else {
                refused(store.lease(entry.id, a - 1, start));
                refused(store.answer(entry.id, result(a - 1, start)));
                // Values that fail the check are dropped like a stale result.
                for values in [
                    data(&[("count", Value::Int(7))]),
                    data(&[("ok", Value::Int(1))]),
                ] {
                    refused(store.answer(
                        entry.id,
                        Answer::Result {
                            attempt: a,
                            time: start,
                            values,
                        },
                    ));
                }
            }
            if a < attempts {
                if a > 0 {
                    // The attempt is current but not the last one.
                    refused(store.answer(
                        entry.id,
                        Answer::Failure {
                            attempt: a,
                            time: start,
                        },
                    ));
                }
                store.lease(entry.id, a, start + 1000 * u64::from(a))?;
                return Ok(true);
            }
            let time = start + 100 * u64::from(a) + 1;
            let answer = if succeeds {
                result(a, time)
            } else {
                refused(store.answer(
                    entry.id,
                    Answer::Failure {
                        attempt: a - 1,
                        time,
                    },
                ));
                Answer::Failure { attempt: a, time }
            };
            store.answer(entry.id, answer.clone())?;
            refused(store.answer(entry.id, answer));
        }
    }
    Ok(true)
}

/// Asserts that a write was refused by a rule of the store, not by a backend error.
fn refused<T: std::fmt::Debug>(r: Result<T, StoreError>) {
    match r {
        Err(
            StoreError::StaleAttempt { .. }
            | StoreError::NoAttempt(_)
            | StoreError::EntryClosed(_)
            | StoreError::AttemptLimit(_)
            | StoreError::Data(_),
        ) => {}
        other => panic!("expected a refused write, got {other:?}"),
    }
}

/// The writes that set the values of `data`.
pub fn sets(data: &Data) -> statur_store::Writes {
    data.iter()
        .map(|(n, v)| (n.clone(), Some(v.clone())))
        .collect()
}

// ---- A net with an event-based gateway ----

/// An event-based gateway with a message, a timer and an effect (EXEC-006, FIRE-012): `open` (0) takes the start token,
/// puts a token on the gateway and requests a timer and an effect. Each event takes the gateway token into `done` and
/// takes back the requests of the others: `pay` (1) consumes a message `paid` and resets the timer, result and failure
/// places; `late` (2) consumes the timer token and resets the result and failure places, but not the message place, so
/// that a message may arrive after it and stay; `replied` (3) and `failed` (4) consume the result or the failure and
/// reset the timer place. `end` (5) takes the done token. A message `paid` writes `amount`.
pub mod gateway {
    use super::*;
    use statur_store::InboxKind;

    pub const START: usize = 0;
    pub const GATE: usize = 1;
    pub const TIMER: usize = 2;
    pub const PAID: usize = 3;
    pub const RESULT: usize = 4;
    pub const FAILURE: usize = 5;
    pub const DONE: usize = 6;

    pub const OPEN: usize = 0;
    pub const PAY: usize = 1;
    pub const LATE: usize = 2;
    pub const REPLIED: usize = 3;
    pub const FAILED: usize = 4;
    pub const END: usize = 5;

    /// The duration of the timer of `open`.
    pub const DURATION: u64 = 50;

    /// The message name of the message place.
    pub const NAME: &str = "paid";

    pub fn net() -> Net {
        let row = |places: &[usize]| {
            let mut w = vec![0; 7];
            for &p in places {
                w[p] += 1;
            }
            w
        };
        let t = |pre: &[usize], post: &[usize], requests: Vec<Request>, withdraw: Vec<usize>| {
            Transition {
                pre: row(pre),
                post: row(post),
                requests,
                withdraw,
            }
        };
        Net::new(
            7,
            vec![TIMER, PAID, RESULT, FAILURE],
            vec![
                t(
                    &[START],
                    &[GATE],
                    vec![
                        Request::Timer {
                            place: TIMER,
                            duration: DURATION,
                        },
                        Request::Effect {
                            result: RESULT,
                            failure: FAILURE,
                        },
                    ],
                    vec![],
                ),
                t(&[GATE, PAID], &[DONE], vec![], vec![TIMER, RESULT, FAILURE]),
                t(&[GATE, TIMER], &[DONE], vec![], vec![RESULT, FAILURE]),
                t(&[GATE, RESULT], &[DONE], vec![], vec![TIMER]),
                t(&[GATE, FAILURE], &[DONE], vec![], vec![TIMER]),
                t(&[DONE], &[], vec![], vec![]),
            ],
        )
        .unwrap()
    }

    /// The description: the effect `charge` with one attempt and the variable `amount`, which a message writes.
    pub fn description() -> Description {
        let mut transitions = vec![TransitionSpec::default(); 6];
        transitions[OPEN].effects = vec![EffectSpec {
            handler: "charge".to_string(),
            attempt_limit: 1,
            lease_duration: 1000,
            inputs: own_names(["amount"]),
            results: Aliases::new(),
        }];
        Description {
            schema: DataSchema::new([
                ("amount".to_string(), Type::Int),
                ("note".to_string(), Type::Text),
            ]),
            transitions,
        }
    }

    /// The process of the gateway with `counts`, its message place of the name `paid`.
    pub fn process(counts: &[usize]) -> Process {
        let mut process = Process::from_net("gateway", &net(), counts, description());
        process.inbox.insert(
            PAID,
            InboxKind::Message {
                name: NAME.to_string(),
                writes: names(&["amount"]),
            },
        );
        process
    }

    /// Deploys the gateway with one start token.
    pub fn deploy<S: Store + ?Sized>(store: &mut S) -> ProcessId {
        let bundle = Bundle::of(vec![process(&[1, 0, 0, 0, 0, 0, 0])]);
        store.deploy(&bundle).unwrap().processes[0].id
    }

    /// The message `paid` with id `id` at `time`, writing `amount`.
    pub fn paid(id: &str, time: Timestamp, amount: i64) -> Message {
        Message {
            name: NAME.to_string(),
            id: id.to_string(),
            time,
            values: data(&[("amount", Value::Int(amount))]),
        }
    }
}

// ---- A net with a scope that a boundary timer cancels ----

/// A scope with two tasks and a timer on its boundary, as the translation of a sub-process with an interrupting
/// boundary timer lays it out (TRANS-005, TRANS-018): `enter` (0) takes the start token, marks the scope active, starts
/// task A (its busy token and its effect) and readies task B, and requests the timer; `start_b` (1) starts task B with
/// its effect. Each task ends on its result (`a_ok` 2, `b_ok` 4) or its failure (`a_failed` 3, `b_failed` 5) in its
/// done place. `leave` (6) ends the scope normally: it takes the active token and both done tokens and withdraws the
/// timer. `cancel` (7) is the boundary event: it takes the active token and the timer token and resets every place of
/// the scope, ordinary ones (ready, busy, done) and the result and failure places of both tasks, so that it closes the
/// entries of the effects that are still open (NET-010, FIRE-012). Both go on to `exit`, which `end` (8) takes.
pub mod scope {
    use super::*;

    pub const START: usize = 0;
    pub const ACTIVE: usize = 1;
    pub const READY_B: usize = 2;
    pub const BUSY_A: usize = 3;
    pub const BUSY_B: usize = 4;
    pub const DONE_A: usize = 5;
    pub const DONE_B: usize = 6;
    pub const RESULT_A: usize = 7;
    pub const FAILURE_A: usize = 8;
    pub const RESULT_B: usize = 9;
    pub const FAILURE_B: usize = 10;
    pub const TIMER: usize = 11;
    pub const EXIT: usize = 12;
    pub const PLACES: usize = 13;

    pub const ENTER: usize = 0;
    pub const START_B: usize = 1;
    pub const A_OK: usize = 2;
    pub const A_FAILED: usize = 3;
    pub const B_OK: usize = 4;
    pub const B_FAILED: usize = 5;
    pub const LEAVE: usize = 6;
    pub const CANCEL: usize = 7;
    pub const END: usize = 8;

    /// The places of the scope: what `cancel` resets.
    pub const SCOPE: [usize; 9] = [
        READY_B, BUSY_A, BUSY_B, DONE_A, DONE_B, RESULT_A, FAILURE_A, RESULT_B, FAILURE_B,
    ];

    /// The duration of the boundary timer.
    pub const DURATION: u64 = 100;

    /// The attempt limit of both effects.
    pub const ATTEMPTS: Attempt = 2;

    /// The initial counts: one start token.
    pub fn counts() -> Vec<usize> {
        let mut counts = vec![0; PLACES];
        counts[START] = 1;
        counts
    }

    pub fn net() -> Net {
        let row = |places: &[usize]| {
            let mut w = vec![0; PLACES];
            for &p in places {
                w[p] += 1;
            }
            w
        };
        let t = |pre: &[usize], post: &[usize], requests: Vec<Request>, withdraw: Vec<usize>| {
            Transition {
                pre: row(pre),
                post: row(post),
                requests,
                withdraw,
            }
        };
        let effect = |result, failure| Request::Effect { result, failure };
        Net::new(
            PLACES,
            vec![RESULT_A, FAILURE_A, RESULT_B, FAILURE_B, TIMER],
            vec![
                t(
                    &[START],
                    &[ACTIVE, BUSY_A, READY_B],
                    vec![
                        Request::Timer {
                            place: TIMER,
                            duration: DURATION,
                        },
                        effect(RESULT_A, FAILURE_A),
                    ],
                    vec![],
                ),
                t(
                    &[READY_B],
                    &[BUSY_B],
                    vec![effect(RESULT_B, FAILURE_B)],
                    vec![],
                ),
                t(&[BUSY_A, RESULT_A], &[DONE_A], vec![], vec![]),
                t(&[BUSY_A, FAILURE_A], &[DONE_A], vec![], vec![]),
                t(&[BUSY_B, RESULT_B], &[DONE_B], vec![], vec![]),
                t(&[BUSY_B, FAILURE_B], &[DONE_B], vec![], vec![]),
                t(&[ACTIVE, DONE_A, DONE_B], &[EXIT], vec![], vec![TIMER]),
                t(&[ACTIVE, TIMER], &[EXIT], vec![], SCOPE.to_vec()),
                t(&[EXIT], &[], vec![], vec![]),
            ],
        )
        .unwrap()
    }

    /// The description: `enter` writes the note `entered`, and the effect `a` receives it and may write `reply`; the
    /// effect `b` receives nothing and writes nothing. Each end of a task writes its outcome, `leave` writes `left`,
    /// and `cancel` sets `cancelled`; nothing undoes what the scope wrote before.
    pub fn description() -> Description {
        let mut transitions = vec![TransitionSpec::default(); 9];
        let effect = |handler: &str, inputs: &[&str], results: &[&str]| EffectSpec {
            handler: handler.to_string(),
            attempt_limit: ATTEMPTS,
            lease_duration: 1000,
            inputs: own_names(inputs.iter()),
            results: own_names(results.iter()),
        };
        transitions[ENTER].effects = vec![effect("a", &["note"], &["reply"])];
        transitions[ENTER].data = vec![Assignment::set("note", expr::text("entered"))];
        transitions[START_B].effects = vec![effect("b", &[], &[])];
        for (t, outcome) in [
            (A_OK, "a ok"),
            (A_FAILED, "a failed"),
            (B_OK, "b ok"),
            (B_FAILED, "b failed"),
            (LEAVE, "left"),
        ] {
            transitions[t].data = vec![Assignment::set("outcome", expr::text(outcome))];
        }
        transitions[CANCEL].data = vec![Assignment::set("cancelled", expr::boolean(true))];
        Description {
            schema: DataSchema::new([
                ("note".to_string(), Type::Text),
                ("reply".to_string(), Type::Text),
                ("outcome".to_string(), Type::Text),
                ("cancelled".to_string(), Type::Bool),
            ]),
            transitions,
        }
    }

    /// The process `scope` with one start token.
    pub fn process() -> Process {
        Process::from_net("scope", &net(), &counts(), description())
    }

    /// Deploys the scope.
    pub fn deploy<S: Store + ?Sized>(store: &mut S) -> ProcessId {
        store
            .deploy(&Bundle::of(vec![process()]))
            .unwrap()
            .processes[0]
            .id
    }

    /// The entries that `enter` creates at version 1: the timer and the effect of task A.
    pub fn entered(id: InstanceId) -> (OutboxId, OutboxId) {
        let entry = |index| OutboxId {
            instance: id,
            position: 1,
            index,
        };
        (entry(0), entry(1))
    }

    /// The arguments of a firing of `t` on `instance` with its lowest binding, the writes of the description on its
    /// data and the effect specs of the description; `None` if `t` is not enabled.
    pub fn args(instance: &Instance, t: usize) -> Option<FireArgs> {
        let binding = instance.marking.lowest_binding(&net(), t)?;
        let description = description();
        Some(FireArgs {
            version: instance.version,
            transition: t,
            binding,
            effects: description.effects(t).to_vec(),
            writes: description.writes(t, &instance.data).unwrap(),
        })
    }

    /// Fires `t` on instance `id`, as `args` says, at its current version.
    pub fn fire<S: Store + ?Sized>(
        store: &mut S,
        id: InstanceId,
        t: usize,
    ) -> Result<Commit, StoreError> {
        let instance = store.load(id)?;
        let args = args(&instance, t).ok_or(StoreError::NotEnabled)?;
        store.fire(id, &args)
    }

    /// The result of an effect at `attempt` and `time`; for task A it writes `reply`.
    pub fn result(entry: OutboxId, attempt: Attempt, time: Timestamp) -> Answer {
        let a = entry.position == 1;
        Answer::Result {
            attempt,
            time,
            values: if a {
                data(&[("reply", Value::Text(format!("reply {}", entry.instance)))])
            } else {
                Data::new()
            },
        }
    }
}
