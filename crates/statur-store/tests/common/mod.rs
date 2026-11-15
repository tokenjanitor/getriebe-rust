//! Helpers shared by the integration tests: a seeded random generator, scratch directories, the comparison of store
//! results, a store wrapper that runs a hook around every commit, a client of the store thread, and a net with an
//! effect, a timer and instance data together with a deterministic policy that carries them out.

// Every test binary includes this module and uses a different part of it.
#![allow(dead_code)]

use statur_core::net::{Net, Request, Timestamp, Transition};
use statur_store::driver::{self, Description, TransitionSpec};
use statur_store::{
    Accepted, Answer, Attempt, Commit, Data, DataSchema, EffectSpec, EntryKind, EntryState,
    FireArgs, GroupStore, Instance, InstanceId, OutboxEntry, OutboxId, Reader, Record, Reply,
    Store, StoreError, StoreHandle, Type, Value, Write,
};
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
    fn create(
        &mut self,
        net: &Net,
        counts: &[usize],
        start: Timestamp,
    ) -> Result<InstanceId, StoreError> {
        self.pass(1, |s| s.create(net, counts, start))
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        self.inner.instances()
    }

    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        self.inner.load(net, id)
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        self.inner.journal(id)
    }

    fn fire(
        &mut self,
        net: &Net,
        schema: &DataSchema,
        id: InstanceId,
        fire: &FireArgs,
    ) -> Result<Commit, StoreError> {
        self.pass(1, |s| s.fire(net, schema, id, fire))
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        self.pass(1, |s| s.lease(entry, attempt, now))
    }

    fn answer(
        &mut self,
        net: &Net,
        schema: &DataSchema,
        entry: OutboxId,
        answer: Answer,
    ) -> Result<Accepted, StoreError> {
        self.pass(1, |s| s.answer(net, schema, entry, answer))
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
        Reply::Created(id) => format!("{id:?}"),
        Reply::Fired(commit) => format!("{commit:?}"),
        Reply::Leased(entry) => format!("{entry:?}"),
        Reply::Accepted(accepted) => format!("{accepted:?}"),
    })
}

// ---- A client of the store thread ----

/// The store interface on a store thread and a reader, for the instances of one net: writes go through the thread and
/// wait for their reply, reads go through the reader and see every write that has replied. Once the thread has
/// stopped after a commit error, every call fails with `Stopped`, as with the store itself.
///
/// The store thread takes nets shared, and a net cannot be copied, so a client holds the one net it serves; every call
/// must pass that very net.
pub struct Client {
    handle: StoreHandle,
    reader: Reader,
    net: Arc<Net>,
}

impl Client {
    pub fn new(handle: StoreHandle, reader: Reader, net: Arc<Net>) -> Client {
        Client {
            handle,
            reader,
            net,
        }
    }

    fn shared(&self, net: &Net) -> Arc<Net> {
        assert!(
            std::ptr::eq(net, &*self.net),
            "a client serves only the net it was made with"
        );
        Arc::clone(&self.net)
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
    fn create(
        &mut self,
        net: &Net,
        counts: &[usize],
        start: Timestamp,
    ) -> Result<InstanceId, StoreError> {
        let net = self.shared(net);
        match self.call(Write::Create {
            net,
            counts: counts.to_vec(),
            start,
        })? {
            Reply::Created(id) => Ok(id),
            other => mismatch(other),
        }
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        self.running()?;
        self.reader.instances()
    }

    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        self.running()?;
        self.reader.load(net, id)
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        self.running()?;
        self.reader.journal(id)
    }

    fn fire(
        &mut self,
        net: &Net,
        schema: &DataSchema,
        id: InstanceId,
        fire: &FireArgs,
    ) -> Result<Commit, StoreError> {
        let net = self.shared(net);
        match self.call(Write::Fire {
            net,
            schema: Arc::new(schema.clone()),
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

    fn answer(
        &mut self,
        net: &Net,
        schema: &DataSchema,
        entry: OutboxId,
        answer: Answer,
    ) -> Result<Accepted, StoreError> {
        let net = self.shared(net);
        match self.call(Write::Answer {
            net,
            schema: Arc::new(schema.clone()),
            entry,
            answer,
        })? {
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

/// The integer variable `name` of `data`, 0 if unset.
fn int(data: &Data, name: &str) -> i64 {
    match data.get(name) {
        Some(Value::Int(i)) => *i,
        _ => 0,
    }
}

/// The schema of the effects net: a counter, the text of the request, the reply and a flag of the result, and a note
/// that only the end of the effect writes.
pub fn effects_schema() -> DataSchema {
    DataSchema::new([
        ("count".to_string(), Type::Int),
        ("request".to_string(), Type::Text),
        ("reply".to_string(), Type::Bytes),
        ("ok".to_string(), Type::Bool),
        ("note".to_string(), Type::Text),
    ])
}

/// The description of the effects net. `request` counts and writes the text of its request, and its effect receives
/// `count`, `request` and `note` (unset at that time) and may write `reply` and `ok`; `ok` writes a note with the
/// length of the reply, `failed` clears the flag, and `finish` counts once more.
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
                    inputs: names(&["count", "note", "request"]),
                    results: names(&["ok", "reply"]),
                }],
                data: Some(|d| {
                    let count = int(d, "count") + 1;
                    data(&[
                        ("count", Value::Int(count)),
                        ("request", Value::Text(format!("request {count}"))),
                    ])
                }),
            },
            TransitionSpec {
                data: Some(|d| {
                    let length = match d.get("reply") {
                        Some(Value::Bytes(b)) => b.len(),
                        _ => 0,
                    };
                    data(&[("note", Value::Text(format!("reply of {length} bytes")))])
                }),
                ..none()
            },
            TransitionSpec {
                data: Some(|_| data(&[("ok", Value::Bool(false))])),
                ..none()
            },
            none(),
            TransitionSpec {
                data: Some(|d| data(&[("count", Value::Int(int(d, "count") + 1))])),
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
pub fn step<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    id: InstanceId,
) -> Result<bool, StoreError> {
    let description = effects_description();
    let schema = &description.schema;
    if driver::fire_next(store, net, &description, id)?.is_some() {
        return Ok(true);
    }
    let Some(entry) = store
        .outbox(id)?
        .into_iter()
        .find(|e| e.state == EntryState::Open)
    else {
        return Ok(false);
    };
    let start = store.load(net, id)?.marking.start_time();
    match entry.kind {
        EntryKind::Timer { .. } => {
            store.answer(net, schema, entry.id, Answer::Timer)?;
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
                refused(store.answer(net, schema, entry.id, result(0, start)));
            } else {
                refused(store.lease(entry.id, a - 1, start));
                refused(store.answer(net, schema, entry.id, result(a - 1, start)));
                // Values that fail the check are dropped like a stale result.
                for values in [
                    data(&[("count", Value::Int(7))]),
                    data(&[("ok", Value::Int(1))]),
                ] {
                    refused(store.answer(
                        net,
                        schema,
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
                        net,
                        schema,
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
                    net,
                    schema,
                    entry.id,
                    Answer::Failure {
                        attempt: a - 1,
                        time,
                    },
                ));
                Answer::Failure { attempt: a, time }
            };
            store.answer(net, schema, entry.id, answer.clone())?;
            refused(store.answer(net, schema, entry.id, answer));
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
