//! Crash tests: a child process carries instances of the effects net (an effect, a timer and instance data), with a
//! last transition that leaves no token, to their completion in the durable store, with the deterministic policy of
//! `common::step`, and logs every acknowledged write to a synced file; the parent kills it with SIGKILL at random
//! points and checks the recovered store against the model store.
//!
//! Every write of the policy is one step: the creation of an instance, a firing, a lease or an answer. The steps of an
//! instance are determined by its id, so the model store repeats them and yields the state after any number of steps.
//!
//! The child is this test binary, started again with an ignored child test as filter and the scratch directory in
//! `GETRIEBE_CRASH_DIR`; run without that variable, a child test does nothing. `crash_child` writes through the store
//! directly, one instance at a time. `crash_child_thread` writes through the store thread with group commit, from
//! several worker threads at once, each with instances of its own, so that the kills also hit full groups. That child
//! logs `group` before a full group runs and `committed` after its commit returned, so the parent can count the kills
//! that land while one is in flight.
//!
//! `crash_child_gateway` writes directly too, on the event-based gateway of `common::gateway` with the policy
//! `gateway_step`: messages from outside, before and after the gateway, and firings that withdraw the requests of
//! the other events.
//!
//! `crash_child_scope` writes directly too, on the scope of `common::scope` with the policy `scope_step`: cancels of
//! the scope with effects under lease, after a result and before the second task, and normal ends; it logs
//! `cancelling` before every firing of the cancel, and the parent kills some children right after that line, so that
//! the kill lands at the commit of a cancel.
//!
//! `crash_child_deploy` stores deployments of large bundles one after another; the parent checks that every
//! deployment is there completely or not at all (STORE-013).

#![cfg(unix)]

mod common;

use common::{
    Client, Gate, Phase, Rng, Scratch, effects_description, ending_effects_net, gateway, scope,
    step,
};
use getriebe_core::net::{Net, Request, Transition};
use getriebe_store::Aliases;
use getriebe_store::driver::{self, Description, TransitionSpec};
use getriebe_store::expr::{self, Assignment};
use getriebe_store::{
    Answer, Bundle, Config, Data, DataSchema, EffectSpec, EntryKind, EntryState, InboxKind,
    Instance, InstanceId, ModelStore, OutboxEntry, Process, ProcessId, Profile, Record, Source,
    SqliteStore, Store, StoreError, StoreThread, Type,
};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DIR: &str = "GETRIEBE_CRASH_DIR";
const LOG: &str = "GETRIEBE_CRASH_LOG";

/// A child stops after this many instances; the parent kills it long before.
const INSTANCES: usize = 100_000;

/// The initial counts of every instance: one token in `START`.
const COUNTS: [usize; 9] = [1, 0, 0, 0, 0, 0, 0, 0, 0];

/// The start time of instance `id`, so that instances differ in their timestamps.
fn start_of(id: InstanceId) -> u64 {
    10 * id
}

/// The worker threads of `crash_child_thread`, and the most writes in a group of its store thread. With as many
/// workers as fit in a group, groups are never full: the thread starts a commit as soon as one write waits.
const WORKERS: usize = 8;
const GROUP: usize = 4;

/// Appends one line to the log and syncs it, so that the line survives the kill that may follow.
fn ack(log: &Mutex<File>, line: &str) {
    let mut log = log.lock().unwrap();
    log.write_all(format!("{line}\n").as_bytes()).unwrap();
    log.sync_data().unwrap();
}

/// The net and the policy of a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Policy {
    /// The effects net with `common::step`.
    Effects,
    /// The event-based gateway with `gateway_step`.
    Gateway,
    /// The scope with `scope_step`.
    Scope,
}

impl Policy {
    /// The policy of the child test `child`.
    fn of(child: &str) -> Policy {
        match child {
            "crash_child_gateway" => Policy::Gateway,
            "crash_child_scope" => Policy::Scope,
            _ => Policy::Effects,
        }
    }

    /// The process version of the net, deployed by the first child; a kill during that deployment leaves none, and the
    /// next child deploys it again (STORE-013).
    fn process<S: Store + ?Sized>(self, store: &mut S) -> ProcessId {
        if let Some(v) = store.processes().unwrap().first() {
            return v.id;
        }
        match self {
            Policy::Effects => common::deploy(
                store,
                &ending_effects_net(),
                &COUNTS,
                &effects_description(),
            ),
            Policy::Gateway => gateway::deploy(store),
            Policy::Scope => scope::deploy(store),
        }
    }

    /// One step of the policy on instance `id`; false when nothing is left to do.
    fn step<S: Store + ?Sized>(self, store: &mut S, id: InstanceId) -> Result<bool, StoreError> {
        match self {
            Policy::Effects => step(store, id),
            Policy::Gateway => gateway_step(store, id),
            Policy::Scope => scope_step(store, id),
        }
    }

    /// Whether the next step of the policy on instance `id` fires the cancel of the scope: on the scope it does
    /// whenever the cancel is enabled.
    fn cancels_next<S: Store + ?Sized>(self, store: &mut S, id: InstanceId) -> bool {
        self == Policy::Scope && {
            let instance = store.load(id).unwrap();
            !instance.completed && instance.marking.is_enabled(&scope::net(), scope::CANCEL)
        }
    }
}

/// Asserts that a write was refused with an error whose variant is `why`.
fn refused_as<T: std::fmt::Debug>(r: Result<T, StoreError>, why: &str) {
    match r {
        Err(e) if common::kind(&e).split(['(', ' ', '{']).next() == Some(why) => {}
        other => panic!("expected {why}, got {other:?}"),
    }
}

/// One step of a deterministic policy that carries instance `id` of the gateway to its end. Instances take four cases
/// in turn by their id: the message comes before `open` (0), after `late` has taken the timer (1), not at all, so that
/// the effect answers (2), or while the gateway waits (3). A step is the message, else a firing if anything is enabled,
/// else the next write of an open entry: the timer token, or the lease and the result of the effect, the effect first
/// in case 2. Every step is one committed write; on the way, the policy tries writes the store must refuse: the
/// message again (`Duplicate`), a second one while it waits (`MessageWaiting`), the timer token or a lease of an entry
/// that a firing has withdrawn (`EntryClosed`), and a message to the complete instance (`Completed`, or `Duplicate`
/// for the one it accepted). Returns false when nothing is left to do.
fn gateway_step<S: Store + ?Sized>(store: &mut S, id: InstanceId) -> Result<bool, StoreError> {
    let instance = store.load(id)?;
    let start = instance.marking.start_time();
    let message = gateway::paid(&format!("m{id}"), start + 5, id as i64);
    let held = |p: usize| instance.marking.token_slice().iter().any(|k| k.place == p);
    let sent = store
        .journal(id)?
        .iter()
        .any(|r| matches!(r, Record::Message { .. }));
    if instance.completed {
        let late = gateway::paid(&format!("late{id}"), start + 9, 0);
        refused_as(store.message(id, &late), "Completed");
        if sent {
            refused_as(store.message(id, &message), "Duplicate");
        }
        return Ok(false);
    }
    let due = match id % 4 {
        0 => held(gateway::START),
        1 => held(gateway::DONE),
        3 => held(gateway::GATE),
        _ => false,
    };
    if !sent && due {
        store.message(id, &message)?;
        refused_as(store.message(id, &message), "Duplicate");
        let other = gateway::paid(&format!("n{id}"), start + 6, 0);
        refused_as(store.message(id, &other), "MessageWaiting");
        return Ok(true);
    }
    if let Some(commit) = driver::fire_next(store, id)? {
        // FIRE-012, STORE-010, STORE-009: what the firing withdrew takes no token and no lease any more.
        for e in store.outbox(id)? {
            if !commit.withdrawn.contains(&e.id) {
                continue;
            }
            match e.kind {
                EntryKind::Timer { .. } => {
                    refused_as(store.answer(e.id, Answer::Timer), "EntryClosed")
                }
                EntryKind::Effect(effect) => {
                    refused_as(store.lease(e.id, effect.attempt, start), "EntryClosed")
                }
            }
        }
        return Ok(true);
    }
    let mut open: Vec<OutboxEntry> = store
        .outbox(id)?
        .into_iter()
        .filter(|e| e.state == EntryState::Open)
        .collect();
    if id % 4 == 2 {
        open.reverse();
    }
    let Some(entry) = open.first() else {
        return Ok(false);
    };
    match &entry.kind {
        EntryKind::Timer { .. } => {
            store.answer(entry.id, Answer::Timer)?;
        }
        EntryKind::Effect(e) if e.attempt == 0 => {
            store.lease(entry.id, 0, start)?;
        }
        EntryKind::Effect(_) => {
            let result = Answer::Result {
                attempt: 1,
                time: start + 2,
                values: Data::new(),
            };
            store.answer(entry.id, result)?;
        }
    }
    Ok(true)
}

/// One step of a deterministic policy that carries instance `id` of the scope to its end. Instances take four cases
/// in turn by their id: the boundary timer cancels the scope while both effects run, A at its last attempt (0), after
/// the result of A and with B under lease (1), or before B has started (3); or both tasks end and the scope ends
/// normally (2). A step is the first of: `end`; `enter`; `start_b` (but in case 3); the next write of an open effect,
/// the lowest entry first (its lease, or in case 0 the second lease of A; its result only in case 2, and in case 1 for
/// A); the end of a task that has its result (case 2); `leave`; the timer token; the cancel. After the
/// cancel and after `leave`, the policy tries the writes the store must refuse on the entries the firing closed: a
/// lease and a result of each effect, the timer token (`EntryClosed`). Returns false when nothing is left to do.
fn scope_step<S: Store + ?Sized>(store: &mut S, id: InstanceId) -> Result<bool, StoreError> {
    let case = id % 4;
    let instance = store.load(id)?;
    if instance.completed {
        return Ok(false);
    }
    let start = instance.marking.start_time();
    let net = scope::net();
    let enabled = |t: usize| instance.marking.is_enabled(&net, t);
    let fire = |store: &mut S, t: usize| -> Result<bool, StoreError> {
        let commit = scope::fire(store, id, t)?;
        // FIRE-012, STORE-010, STORE-009: what the firing withdrew takes no token and no lease any more.
        for e in store.outbox(id)? {
            if !commit.withdrawn.contains(&e.id) {
                continue;
            }
            match e.kind {
                EntryKind::Timer { .. } => {
                    refused_as(store.answer(e.id, Answer::Timer), "EntryClosed")
                }
                EntryKind::Effect(effect) => {
                    refused_as(store.lease(e.id, effect.attempt, start), "EntryClosed");
                    let late = scope::result(e.id, effect.attempt.max(1), start + 7);
                    refused_as(store.answer(e.id, late), "EntryClosed");
                }
            }
        }
        Ok(true)
    };
    if enabled(scope::END) {
        return fire(store, scope::END);
    }
    if enabled(scope::ENTER) {
        return fire(store, scope::ENTER);
    }
    if case != 3 && enabled(scope::START_B) {
        return fire(store, scope::START_B);
    }
    for e in store.outbox(id)? {
        let EntryKind::Effect(effect) = &e.kind else {
            continue;
        };
        if e.state != EntryState::Open {
            continue;
        }
        let a = e.id.position == 1;
        let leases = if case == 0 && a { scope::ATTEMPTS } else { 1 };
        if effect.attempt < leases {
            store.lease(e.id, effect.attempt, start + u64::from(effect.attempt))?;
            return Ok(true);
        }
        if case == 2 || (case == 1 && a) {
            store.answer(e.id, scope::result(e.id, effect.attempt, start + 3))?;
            return Ok(true);
        }
    }
    if case == 2 {
        for t in [scope::A_OK, scope::B_OK, scope::LEAVE] {
            if enabled(t) {
                return fire(store, t);
            }
        }
    }
    if let Some(timer) = store
        .outbox(id)?
        .into_iter()
        .find(|e| e.state == EntryState::Open && matches!(e.kind, EntryKind::Timer { .. }))
    {
        store.answer(timer.id, Answer::Timer)?;
        return Ok(true);
    }
    if enabled(scope::CANCEL) {
        return fire(store, scope::CANCEL);
    }
    Ok(false)
}

/// Carries instance `id` to its end with `policy`, logging every step, and on the scope `cancelling` before the
/// cancel.
fn drive<S: Store>(policy: Policy, store: &mut S, id: InstanceId, log: &Mutex<File>) {
    loop {
        if policy.cancels_next(store, id) {
            ack(log, &format!("cancelling {id}"));
        }
        if !policy.step(store, id).unwrap() {
            break;
        }
        ack(log, &format!("step {id}"));
    }
}

/// The scratch directory and the log of a child, if this process is one.
fn child() -> Option<(PathBuf, Mutex<File>)> {
    let (Ok(dir), Ok(log)) = (std::env::var(DIR), std::env::var(LOG)) else {
        return None;
    };
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .unwrap();
    Some((Path::new(&dir).join("getriebe.db"), Mutex::new(log)))
}

/// Creates instance `next` and logs its first step; fails if the store issues another id.
fn create_next<S: Store>(store: &mut S, process: ProcessId, next: InstanceId, log: &Mutex<File>) {
    let id = store.create(process, start_of(next), &Data::new()).unwrap();
    assert_eq!(id, next);
    ack(log, &format!("step {id}"));
}

/// The child: recovery (check every instance, then carry every instance to its end), then new instances one after
/// another. Every step is logged after `Store` acknowledged it.
#[test]
#[ignore = "child process of the crash tests"]
fn crash_child() {
    direct_child(Policy::Effects);
}

/// The child on the gateway, as `crash_child`.
#[test]
#[ignore = "child process of the crash tests"]
fn crash_child_gateway() {
    direct_child(Policy::Gateway);
}

/// The child on the scope, as `crash_child`.
#[test]
#[ignore = "child process of the crash tests"]
fn crash_child_scope() {
    direct_child(Policy::Scope);
}

/// A child that writes through the store directly, with `policy`.
fn direct_child(policy: Policy) {
    let Some((db, log)) = child() else {
        return;
    };
    let mut store = SqliteStore::open(&db, Profile::Durable).unwrap();
    let process = recover(policy, &mut store, &log);
    for _ in 0..INSTANCES {
        let next = store.instances().unwrap().last().map_or(1, |l| l + 1);
        create_next(&mut store, process, next, &log);
        drive(policy, &mut store, next, &log);
    }
}

/// The child with the store thread: recovery through one client, then `WORKERS` threads, each with a client of its
/// own, that create instances one after another (the creation under a lock, so that ids follow the start times) and
/// carry them to their end. Every step is logged after the store thread replied to it; a full group (`GROUP` writes)
/// is logged before it runs and after its commit returned.
#[test]
#[ignore = "child process of the crash tests"]
fn crash_child_thread() {
    let Some((db, log)) = child() else {
        return;
    };
    let log = Arc::new(log);
    let store = SqliteStore::open(&db, Profile::Durable).unwrap();
    let reader = store.reader().unwrap();
    let full = Arc::clone(&log);
    let store = Gate::new(store, move |phase, writes| {
        if writes == GROUP {
            ack(
                &full,
                if phase == Phase::Before {
                    "group"
                } else {
                    "committed"
                },
            );
        }
    });
    let config = Config {
        max_group: GROUP,
        ..Config::default()
    };
    let thread = StoreThread::spawn(store, config).unwrap();
    let mut client = Client::new(thread.handle(), reader.another().unwrap());
    let process = recover(Policy::Effects, &mut client, &log);
    let next = Mutex::new(client.instances().unwrap().last().map_or(1, |l| l + 1));
    std::thread::scope(|s| {
        for _ in 0..WORKERS {
            let mut client = Client::new(thread.handle(), reader.another().unwrap());
            let (next, log) = (&next, &log);
            s.spawn(move || {
                for _ in 0..INSTANCES / WORKERS {
                    let id = {
                        let mut next = next.lock().unwrap();
                        create_next(&mut client, process, *next, log);
                        *next += 1;
                        *next - 1
                    };
                    drive(Policy::Effects, &mut client, id, log);
                }
            });
        }
    });
}

/// Recovery: check every instance, then carry every instance to its end, logging every step. Returns the process
/// version of the net of `policy`, which it deploys if no child has done so.
fn recover<S: Store>(policy: Policy, store: &mut S, log: &Mutex<File>) -> ProcessId {
    ack(log, "recovering");
    let process = policy.process(store);
    let ids = store.instances().unwrap();
    for &id in &ids {
        driver::check(store, id).unwrap();
    }
    // FIRE-006: the outbox scan names the instances with open entries; the others may still have enabled
    // transitions, so every instance is driven, those of the scan first.
    let mut order: Vec<InstanceId> = store
        .open_entries()
        .unwrap()
        .iter()
        .map(|e| e.id.instance)
        .collect();
    order.dedup();
    order.extend(
        ids.iter()
            .filter(|id| !order.contains(id))
            .collect::<Vec<_>>(),
    );
    for id in order {
        drive(policy, store, id, log);
    }
    ack(log, "recovered");
    process
}

/// How many milliseconds after a `cancelling` line a kill aimed at a cancel lands at most. The durable commit of the
/// cancel syncs, so a few milliseconds reach past it.
const CANCEL_WINDOW: u64 = 12;

/// What the logs of the children acknowledged: per instance the number of acknowledged steps.
#[derive(Default)]
struct Acked {
    steps: BTreeMap<InstanceId, usize>,
}

/// What one child logged.
struct Log {
    /// The child opened the store and started recovery.
    recovering: bool,
    /// The child finished recovery.
    recovered: bool,
    /// Steps the child acknowledged during recovery.
    recovery_steps: usize,
    /// A full group had started and its commit had not returned: the kill landed in it.
    in_full_group: bool,
    /// The instance of the last `cancelling` line: the child was about to fire its cancel, or had fired it.
    cancelling: Option<InstanceId>,
}

impl Log {
    /// The kill landed after recovery had started and before it finished.
    fn killed_during_recovery(&self) -> bool {
        self.recovering && !self.recovered
    }
}

/// How long the parent waits for a line of the child's log before it gives up.
const PATIENCE: Duration = Duration::from_secs(60);

impl Acked {
    /// Reads the log of one child. A last line without a newline was cut by the kill and was not acknowledged.
    fn read(&mut self, path: &Path) -> Log {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let complete = match text.rfind('\n') {
            Some(end) => &text[..end],
            None => "",
        };
        let (mut recovering, mut recovered, mut recovery_steps) = (false, false, 0);
        let mut in_full_group = false;
        let mut cancelling = None;
        for line in complete.lines() {
            let words: Vec<&str> = line.split(' ').collect();
            match words.as_slice() {
                ["recovering"] => recovering = true,
                ["recovered"] => recovered = true,
                ["group"] => in_full_group = true,
                ["committed"] => in_full_group = false,
                ["cancelling", id] => cancelling = Some(id.parse().unwrap()),
                ["step", id] => {
                    if recovering && !recovered {
                        recovery_steps += 1;
                    }
                    *self.steps.entry(id.parse().unwrap()).or_insert(0) += 1;
                }
                _ => panic!("log {}: unexpected line {line:?}", path.display()),
            }
        }
        Log {
            recovering,
            recovered,
            recovery_steps,
            in_full_group,
            cancelling,
        }
    }
}

/// Whether the log at `path` holds the complete line `line`, or with `prefix` a complete line that starts with it.
fn logged(path: &Path, line: &str, prefix: bool) -> bool {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let complete = format!("{line}\n");
    text.split_inclusive('\n')
        .any(|raw| raw == complete || (prefix && raw.starts_with(line) && raw.ends_with('\n')))
}

/// What the store holds of one instance: the instance with its data, its journal and its outbox entries.
type State = (Instance, Vec<Record>, Vec<OutboxEntry>);

fn state<S: Store + ?Sized>(store: &mut S, id: InstanceId) -> State {
    (
        store.load(id).unwrap(),
        store.journal(id).unwrap(),
        store.outbox(id).unwrap(),
    )
}

/// The states of instance `id` in the model store with `policy`: after 1 step (the creation), 2 steps, and so on to
/// its end.
fn model_states(policy: Policy, id: InstanceId) -> Vec<State> {
    let mut model = ModelStore::new();
    let process = policy.process(&mut model);
    for _ in 1..id {
        model.create(process, 0, &Data::new()).unwrap();
    }
    assert_eq!(
        model.create(process, start_of(id), &Data::new()).unwrap(),
        id
    );
    let mut states = vec![state(&mut model, id)];
    while policy.step(&mut model, id).unwrap() {
        states.push(state(&mut model, id));
    }
    states
}

struct Run {
    /// The child test: `crash_child`, `crash_child_gateway`, `crash_child_scope` or `crash_child_thread`.
    child: &'static str,
    /// How many writes a child has in flight at most: one per worker.
    in_flight_per_child: usize,
    scratch: Scratch,
    acked: Acked,
    children: usize,
    /// Checks that found a step the killed child had not acknowledged: the kill landed inside a commit or between a
    /// commit and its acknowledgement.
    in_flight: usize,
    /// The most unacknowledged steps one check found.
    most_in_flight: usize,
    /// Kills that landed while a full group was in flight.
    in_full_group: usize,
    /// Kills right after a `cancelling` line, by what the recovered instance holds: no cancel, the cancel that the
    /// child had not acknowledged (the kill landed between its commit and the line of the step), the acknowledged
    /// cancel.
    at_cancel: [usize; 3],
    /// The model states per instance, computed once.
    models: BTreeMap<InstanceId, Vec<State>>,
    rng: Rng,
}

impl Run {
    fn new(test: &str, child: &'static str, in_flight_per_child: usize) -> Run {
        Run {
            child,
            in_flight_per_child,
            scratch: Scratch::new(test),
            acked: Acked::default(),
            children: 0,
            in_flight: 0,
            most_in_flight: 0,
            in_full_group: 0,
            at_cancel: [0; 3],
            models: BTreeMap::new(),
            rng: Rng::from_env(test),
        }
    }

    fn log_path(&self) -> PathBuf {
        self.scratch
            .path()
            .join(format!("child-{}.log", self.children))
    }

    fn spawn(&mut self) -> Child {
        self.children += 1;
        Command::new(std::env::current_exe().unwrap())
            .args([
                self.child,
                "--exact",
                "--ignored",
                "--test-threads=1",
                "--quiet",
            ])
            .env(DIR, self.scratch.path())
            .env(LOG, self.log_path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap()
    }

    /// Waits until the child has logged `line`, then lets it run for `ms` more milliseconds, kills it with SIGKILL
    /// (`Child::kill` on Unix) and reads its log.
    fn kill_after_line(&mut self, child: Child, line: &str, ms: u64) -> Log {
        self.kill_after_logged(child, line, false, ms)
    }

    /// As `kill_after_line`, after the first line that starts with `prefix`.
    fn kill_after_prefix(&mut self, child: Child, prefix: &str, ms: u64) -> Log {
        self.kill_after_logged(child, prefix, true, ms)
    }

    fn kill_after_logged(&mut self, mut child: Child, line: &str, prefix: bool, ms: u64) -> Log {
        let path = self.log_path();
        let start = Instant::now();
        while !logged(&path, line, prefix) {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("the child ended before logging {line:?}: {status}");
            }
            assert!(start.elapsed() < PATIENCE, "the child did not log {line:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
        self.kill_after(child, ms)
    }

    /// Lets the child run for `ms` milliseconds, kills it with SIGKILL (`Child::kill` on Unix) and reads its log.
    fn kill_after(&mut self, mut child: Child, ms: u64) -> Log {
        std::thread::sleep(Duration::from_millis(ms));
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the child ended before the kill: {status}");
        }
        child.kill().unwrap();
        child.wait().unwrap();
        let path = self.log_path();
        let log = self.acked.read(&path);
        self.in_full_group += usize::from(log.in_full_group);
        log
    }

    /// Opens the store after `crashes` kills since the last check and compares it with the model.
    ///
    /// - No acknowledged step is lost: every logged instance exists and has at least its logged steps (FIRE-005).
    /// - At most one step per instance and killed child is not acknowledged, and at most one per worker of the
    ///   killed children: the ones that were in flight.
    /// - Every instance equals the model store's instance after the same number of steps: marking, instance data,
    ///   journal with the written values and outbox entries with their inputs; its journal replays to its marking and
    ///   its data and fits its outbox (FIRE-004, DATA-004, FIRE-007, FIRE-010). So no partial
    ///   write is visible (FIRE-005, STORE-001), and no committed outbox entry, lease or answer is lost (FIRE-006).
    /// - The outbox scan finds exactly the open entries of all instances (FIRE-006).
    /// - An instance is complete exactly when it has taken all its steps: the kill never leaves an instance that has
    ///   fired its last transition but is not complete (FIRE-008, STORE-011).
    ///
    /// Then the stored steps count as acknowledged: the next child continues from them.
    fn check(&mut self, crashes: usize) {
        let mut store = SqliteStore::open(&self.scratch.db(), Profile::Durable).unwrap();
        let ids = store.instances().unwrap();
        for id in self.acked.steps.keys() {
            assert!(ids.contains(id), "acknowledged instance {id} is lost");
        }
        let mut unacked = 0;
        let mut open = Vec::new();
        for &id in &ids {
            driver::check(&mut store, id).unwrap();
            let stored = state(&mut store, id);
            open.extend(
                stored
                    .2
                    .iter()
                    .filter(|e| e.state == EntryState::Open)
                    .cloned(),
            );
            let acked = self.acked.steps.get(&id).copied().unwrap_or(0);
            let policy = Policy::of(self.child);
            let models = self
                .models
                .entry(id)
                .or_insert_with(|| model_states(policy, id));
            let steps = (acked.max(1)..=acked + crashes)
                .find(|&k| models.get(k - 1) == Some(&stored))
                .unwrap_or_else(|| {
                    panic!(
                        "instance {id} with {acked} acknowledged steps matches no model state within {crashes} \
                         more steps: {stored:?}"
                    )
                });
            // FIRE-008: the last step is the firing that completes the instance, in its own transaction.
            assert_eq!(
                stored.0.completed,
                steps == models.len(),
                "instance {id} after {steps} of {} steps",
                models.len()
            );
            unacked += steps - acked;
            self.acked.steps.insert(id, steps);
        }
        assert_eq!(store.open_entries().unwrap(), open, "the outbox scan");
        assert!(
            unacked <= crashes * self.in_flight_per_child,
            "{unacked} unacknowledged steps after {crashes} kills"
        );
        if unacked > 0 {
            self.in_flight += 1;
        }
        self.most_in_flight = self.most_in_flight.max(unacked);
    }

    /// Counts a kill right after instance `id` announced its cancel, with `acked` steps acknowledged before the
    /// check, by what the recovered instance (checked just before) holds: no cancel, the cancel without its
    /// acknowledgement, or the acknowledged cancel. Every case matched a state of the model: the cancel is there with
    /// everything it removed and closed, or not at all.
    fn count_cancel(&mut self, id: InstanceId, acked: usize) {
        let models = &self.models[&id];
        // The number of steps up to and including the cancel: the first model state whose journal holds it.
        let cancel = 1 + models
            .iter()
            .position(|(_, journal, _)| {
                journal.iter().any(|r| {
                    matches!(r, Record::Fire { transition, .. } if *transition == scope::CANCEL)
                })
            })
            .expect("the policy cancels the scope");
        let steps = self.acked.steps[&id];
        let case = if steps < cancel {
            0
        } else if acked < cancel {
            1
        } else {
            2
        };
        self.at_cancel[case] += 1;
    }
}

/// What the second kills of the double crashes hit.
struct Recoveries {
    /// Second kills after recovery started and before it finished.
    during: usize,
    /// Of those, kills after recovery had committed at least one step.
    after_a_recovery_step: usize,
    /// Kills, first or second, that landed while a full group of the store thread was in flight.
    in_full_group: usize,
}

/// `single` kills of a running child, each followed by a check, then `double` double crashes: a kill of a running
/// child, then a kill of the next child shortly after it started recovery, then a check. With `must_cover`, some
/// second kill must have landed after a recovery step and, with `thread`, some kill while a full group was in flight;
/// checked here, while the generator is alive and names its seed if the check fails.
fn crash(test: &str, child: &'static str, single: usize, double: usize, must_cover: bool) {
    let thread = child == "crash_child_thread";
    // The workers of the store thread start one after another, since creations wait for each other; full groups
    // form only after that, so the kills of a running child come later; the store holds more instances then, and
    // recovery takes longer before its first step, so the second kills come later too.
    let (mut run, window, second) = if thread {
        (Run::new(test, "crash_child_thread", WORKERS), 300, 300)
    } else {
        (Run::new(test, child, 1), 60, 20)
    };
    // On the scope, two of three single kills land within `CANCEL_WINDOW` milliseconds after a child has announced a
    // cancel: shortly before its commit, inside it, or shortly after it.
    let at_cancel = child == "crash_child_scope";
    for i in 0..single {
        let child = run.spawn();
        if at_cancel && i % 3 != 2 {
            let ms = run.rng.below(CANCEL_WINDOW);
            let log = run.kill_after_prefix(child, "cancelling ", ms);
            let id = log.cancelling.unwrap();
            let acked = run.acked.steps.get(&id).copied().unwrap_or(0);
            run.check(1);
            run.count_cancel(id, acked);
        } else {
            let ms = run.rng.below(window);
            run.kill_after_line(child, "recovered", ms);
            run.check(1);
        }
    }
    let mut recoveries = Recoveries {
        during: 0,
        after_a_recovery_step: 0,
        in_full_group: 0,
    };
    for _ in 0..double {
        let child = run.spawn();
        let ms = run.rng.below(window);
        run.kill_after_line(child, "recovered", ms);
        let child = run.spawn();
        let ms = run.rng.below(second);
        let log = run.kill_after_line(child, "recovering", ms);
        if log.killed_during_recovery() {
            recoveries.during += 1;
            if log.recovery_steps > 0 {
                recoveries.after_a_recovery_step += 1;
            }
        }
        run.check(2);
    }
    // A last child recovers without a kill and keeps going.
    let child = run.spawn();
    assert!(run.kill_after_line(child, "recovered", 5).recovered);
    run.check(1);
    let instances = run.acked.steps.len();
    let finished = run
        .models
        .iter()
        .filter(|(id, states)| run.acked.steps[id] == states.len())
        .count();
    eprintln!(
        "{test}: {instances} instances, {finished} of them finished, {} of {} checks found an unacknowledged \
         step (at most {}), {} of {double} second kills during recovery, {} of them after a recovery step, {} \
         kills in a full group; kills at a cancel: {} found it left out, {} committed but not acknowledged, {} \
         acknowledged",
        run.in_flight,
        single + double + 1,
        run.most_in_flight,
        recoveries.during,
        recoveries.after_a_recovery_step,
        run.in_full_group,
        run.at_cancel[0],
        run.at_cancel[1],
        run.at_cancel[2],
    );
    recoveries.in_full_group = run.in_full_group;
    assert!(finished > 0, "no instance was completed");
    if must_cover {
        assert!(
            recoveries.after_a_recovery_step > 0,
            "no second kill landed while recovery was writing"
        );
        assert!(
            !thread || recoveries.in_full_group > 0,
            "no kill landed while a full group was in flight"
        );
        assert!(
            !at_cancel || run.at_cancel.iter().all(|&n| n > 0),
            "the kills at a cancel did not find every side of its commit: {:?}",
            run.at_cancel
        );
    }
}

// FIRE-001, FIRE-005, FIRE-004, FIRE-002, FIRE-006, FIRE-007, FIRE-008, FIRE-010, FIRE-011, STORE-001, STORE-002,
// STORE-009, STORE-010, STORE-011, DATA-003, DATA-004: after a SIGKILL at a random point, and after a second SIGKILL
// during the recovery that follows, the recovered store equals the model up to the last committed step: firings with
// their instance data and outbox entries, leases, results with their values, failures, timer tokens and completions.
// A short run inside the gates.
#[test]
fn recovered_state_equals_the_model_after_kills() {
    crash(
        "recovered_state_equals_the_model_after_kills",
        "crash_child",
        3,
        2,
        false,
    );
}

// FIRE-005, FIRE-001, STORE-004, STORE-001, STORE-002: the same with the store thread, group commit and several
// workers: after a SIGKILL, also one that lands while a full group is in flight, no step that had a reply is lost,
// and no write of a group that did not commit is visible. The short run does not require a kill in a full group; the
// long one does.
#[test]
fn recovered_state_equals_the_model_after_kills_of_the_store_thread() {
    crash(
        "recovered_state_equals_the_model_after_kills_of_the_store_thread",
        "crash_child_thread",
        3,
        2,
        false,
    );
}

// STORE-012, FIRE-002, FIRE-012, NET-010, STORE-010, FIRE-008, FIRE-005, STORE-001, STORE-002: the same on the
// event-based gateway: after a SIGKILL at a random point, and after a second SIGKILL during the recovery that follows,
// the recovered store equals the model up to the last committed step: accepted messages with their tokens, values and
// ids (a message whose acceptance committed is refused as a duplicate after the restart), firings that closed the
// entries they withdrew in their own transaction, and completions with a message left.
#[test]
fn recovered_state_equals_the_model_after_kills_on_the_gateway() {
    crash(
        "recovered_state_equals_the_model_after_kills_on_the_gateway",
        "crash_child_gateway",
        3,
        2,
        false,
    );
}

// NET-010, FIRE-002, FIRE-012, STORE-009, STORE-010, EXEC-004, FIRE-004, FIRE-005, FIRE-008, STORE-001, STORE-002: the
// same on the scope, with most single kills right after a child has announced the cancel of a scope: the recovered
// store equals the model up to the last committed step, so the cancel is there completely (the tokens of the scope
// removed, its ordinary places included, the entries of the effects under lease closed `withdrawn`, its journal
// record, which the replay repeats) or not at all, and the late leases and results to the closed entries are refused
// after the restart too.
#[test]
fn recovered_state_equals_the_model_after_kills_at_a_cancel() {
    crash(
        "recovered_state_equals_the_model_after_kills_at_a_cancel",
        "crash_child_scope",
        3,
        1,
        false,
    );
}

// The same at a cancel with many kills, outside the gates; the kills at a cancel find it left out, committed without
// its acknowledgement, and acknowledged.
#[test]
#[ignore = "slow: many kills"]
fn recovered_state_equals_the_model_after_many_kills_at_a_cancel() {
    crash(
        "recovered_state_equals_the_model_after_many_kills_at_a_cancel",
        "crash_child_scope",
        100,
        50,
        true,
    );
}

// The same on the gateway with many kills, outside the gates.
#[test]
#[ignore = "slow: many kills"]
fn recovered_state_equals_the_model_after_many_kills_on_the_gateway() {
    crash(
        "recovered_state_equals_the_model_after_many_kills_on_the_gateway",
        "crash_child_gateway",
        100,
        50,
        true,
    );
}

// The same with many kills, outside the gates. Some second kills land while recovery is writing.
#[test]
#[ignore = "slow: many kills"]
fn recovered_state_equals_the_model_after_many_kills() {
    crash(
        "recovered_state_equals_the_model_after_many_kills",
        "crash_child",
        100,
        50,
        true,
    );
}

// The same with the store thread, outside the gates.
#[test]
#[ignore = "slow: many kills"]
fn recovered_state_equals_the_model_after_many_kills_of_the_store_thread() {
    crash(
        "recovered_state_equals_the_model_after_many_kills_of_the_store_thread",
        "crash_child_thread",
        100,
        50,
        true,
    );
}

// ---- Deployments ----

/// The process names of every bundle of `crash_child_deploy`.
const NAMES: [&str; 3] = ["alpha", "beta", "gamma"];

/// Bundle number `k` of `crash_child_deploy`: three processes whose nets, descriptions and sources depend on `k`, with
/// a large source, so that a deployment writes many pages and a kill can land inside it.
fn bundle(k: u64) -> Bundle {
    let processes = NAMES
        .iter()
        .enumerate()
        .map(|(i, name)| {
            // A chain of `n` places; the last transition requests an effect and a timer and moves on with them.
            let n = 20 + ((k as usize + i) % 7);
            let places = n + 4;
            let (result, failure, timer, message) = (n, n + 1, n + 2, n + 3);
            let arc = |pairs: &[usize]| {
                let mut v = vec![0; places];
                for &p in pairs {
                    v[p] += 1;
                }
                v
            };
            let mut transitions: Vec<Transition> = (0..n - 1)
                .map(|p| Transition {
                    pre: arc(&[p]),
                    post: arc(&[p + 1]),
                    requests: vec![],
                    withdraw: vec![],
                })
                .collect();
            transitions.push(Transition {
                pre: arc(&[n - 1]),
                post: arc(&[0]),
                requests: vec![
                    Request::Effect { result, failure },
                    Request::Timer {
                        place: timer,
                        duration: 1000 * k,
                    },
                ],
                withdraw: vec![message],
            });
            let net = Net::new(places, vec![result, failure, timer, message], transitions).unwrap();
            let schema = DataSchema::new([
                (
                    "count".to_string(),
                    getriebe_store::Variable::range(0, k as i64 + 10).control(),
                ),
                (
                    "state".to_string(),
                    getriebe_store::Variable::values(["a", "b", name]),
                ),
                ("note".to_string(), Type::Text.into()),
                ("blob".to_string(), Type::Bytes.into()),
            ]);
            let mut specs: Vec<TransitionSpec> = (0..n)
                .map(|t| TransitionSpec {
                    guard: (t % 3 == 0).then(|| expr::lt(expr::var("count"), expr::int(t as i64))),
                    data: vec![
                        Assignment::set("note", expr::text(&format!("{name} {k} {t} \"quoted\""))),
                        Assignment::copy("state", "state"),
                    ],
                    ..Default::default()
                })
                .collect();
            specs[n - 1].effects = vec![EffectSpec {
                handler: format!("{name}-{k}"),
                attempt_limit: 1 + (k % 4) as u32,
                lease_duration: 500 + k,
                // DATA-009: aliases other than the names, so that the round trip covers them.
                inputs: aliases(&[("count", "n"), ("note", "note")]),
                results: aliases(&[("blob", "b"), ("state", "state")]),
            }];
            specs[n - 1].data.push(Assignment::unset("blob"));
            let description = Description {
                schema,
                transitions: specs,
            };
            let mut counts = vec![0; places];
            counts[0] = 1;
            let mut process = Process::from_net(name, &net, &counts, description);
            process.inbox.insert(
                message,
                InboxKind::Message {
                    name: "reminder".to_string(),
                    writes: common::names(&["note"]),
                },
            );
            process.source = "main.getriebe".to_string();
            // EXEC-010: capacities above 1 on the ordinary places, which the round trip must keep.
            for (p, c) in process.capacities.iter_mut().enumerate() {
                if p != message && p % 3 == 1 {
                    *c = 2 + (k as usize + p) % 15;
                }
            }
            for (j, o) in process
                .places
                .iter_mut()
                .chain(&mut process.transitions)
                .enumerate()
            {
                o.name = format!("{name}.{}", o.name);
                o.file = if j % 2 == 0 {
                    "main.getriebe"
                } else {
                    "lib.getriebe"
                }
                .to_string();
                o.line = 1 + j as u32;
            }
            process
        })
        .collect();
    Bundle {
        sources: vec![
            Source {
                path: "main.getriebe".to_string(),
                text: format!("process main {k}\n").repeat(4000),
            },
            Source {
                path: "lib.getriebe".to_string(),
                text: format!("process lib {k}\n"),
            },
        ],
        processes,
    }
}

/// The child: deploys bundle 1, 2, ... one after another, after the deployments it finds, and logs `deploying k`
/// before and `deployed k` after deployment `k` was acknowledged.
#[test]
#[ignore = "child process of the crash tests"]
fn crash_child_deploy() {
    let Some((db, log)) = child() else {
        return;
    };
    let mut store = SqliteStore::open(&db, Profile::Durable).unwrap();
    let mut k = store.processes().unwrap().len() as u64 / NAMES.len() as u64;
    for _ in 0..INSTANCES {
        k += 1;
        ack(&log, &format!("deploying {k}"));
        let deployment = store.deploy(&bundle(k)).unwrap();
        assert_eq!(deployment.id, k);
        ack(&log, &format!("deployed {k}"));
    }
}

/// The last deployment the log at `path` acknowledged, and whether the kill landed inside a deployment.
fn read_deploy_log(path: &Path) -> (u64, bool) {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let complete = match text.rfind('\n') {
        Some(end) => &text[..end],
        None => "",
    };
    let (mut acked, mut inside) = (0, false);
    for line in complete.lines() {
        match line.split(' ').collect::<Vec<_>>().as_slice() {
            ["deploying", _] => inside = true,
            ["deployed", k] => {
                acked = k.parse().unwrap();
                inside = false;
            }
            _ => panic!("log {}: unexpected line {line:?}", path.display()),
        }
    }
    (acked, inside)
}

/// `kills` kills of `crash_child_deploy` at random points; after each, the store holds every acknowledged deployment
/// and at most the one in flight besides, each completely: all its process versions, with the processes and sources
/// of its bundle, as they were deployed. With `must_cover`, some kill must have landed inside a deployment.
fn crash_deploy(test: &str, kills: usize, must_cover: bool) {
    let mut run = Run::new(test, "crash_child_deploy", 1);
    let (mut acked, mut inside_kills) = (0, 0);
    for _ in 0..kills {
        let mut child = run.spawn();
        let path = run.log_path();
        let start = Instant::now();
        // At least one deployment of its own first, so that every child adds one, then a random point inside or after
        // the next.
        let wait = acked + 2 + run.rng.below(2);
        while !logged(&path, &format!("deploying {wait}"), false) {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("the child ended before deploying: {status}");
            }
            assert!(start.elapsed() < PATIENCE, "the child did not deploy");
            std::thread::sleep(Duration::from_millis(1));
        }
        let ms = run.rng.below(40);
        std::thread::sleep(Duration::from_millis(ms));
        child.kill().unwrap();
        child.wait().unwrap();
        let (logged_k, inside) = read_deploy_log(&path);
        inside_kills += usize::from(inside);
        let mut store = SqliteStore::open(&run.scratch.db(), Profile::Durable).unwrap();
        let versions = store.processes().unwrap();
        let stored = versions.len() as u64 / NAMES.len() as u64;
        assert_eq!(
            versions.len() as u64,
            stored * NAMES.len() as u64,
            "a partial deployment"
        );
        assert!(
            logged_k.max(acked) <= stored && stored <= logged_k.max(acked) + 1,
            "{stored} deployments stored, {logged_k} acknowledged"
        );
        for (i, v) in versions.iter().enumerate() {
            let k = i as u64 / NAMES.len() as u64 + 1;
            let n = i % NAMES.len();
            assert_eq!(
                (v.id, v.name.as_str(), v.version, v.deployment),
                (i as u64 + 1, NAMES[n], k, k)
            );
            let expected = bundle(k);
            assert_eq!(store.process(v.id).unwrap().process, expected.processes[n]);
            if n == 0 {
                let mut sources = expected.sources.clone();
                sources.sort_by(|a, b| a.path.cmp(&b.path));
                assert_eq!(store.sources(k).unwrap(), sources);
            }
        }
        acked = stored;
    }
    eprintln!(
        "{test}: {acked} deployments after {kills} kills, {inside_kills} kills inside a deployment"
    );
    assert!(
        acked >= kills as u64,
        "the children stored only {acked} deployments"
    );
    if must_cover {
        assert!(inside_kills > 0, "no kill landed inside a deployment");
    }
}

// STORE-013, TRANS-002, STORE-001, STORE-002: after a SIGKILL at a random point of a series of deployments, every
// acknowledged deployment is there, and a deployment in flight is there completely or not at all: all process versions
// of its bundle with their nets, descriptions (with capacities and aliases, EXEC-010, DATA-009), names and sources, or
// none of them. A short run inside the gates.
#[test]
fn a_deployment_is_stored_completely_or_not_at_all_after_kills() {
    crash_deploy(
        "a_deployment_is_stored_completely_or_not_at_all_after_kills",
        4,
        false,
    );
}

// The same with many kills, outside the gates; some land inside a deployment.
#[test]
#[ignore = "slow: many kills"]
fn a_deployment_is_stored_completely_or_not_at_all_after_many_kills() {
    crash_deploy(
        "a_deployment_is_stored_completely_or_not_at_all_after_many_kills",
        60,
        true,
    );
}

/// Variables with their aliases (DATA-009).
fn aliases(pairs: &[(&str, &str)]) -> Aliases {
    pairs
        .iter()
        .map(|(v, a)| (v.to_string(), a.to_string()))
        .collect()
}
