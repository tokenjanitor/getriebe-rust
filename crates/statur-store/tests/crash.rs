//! Crash tests: a child process carries instances of the effects net (an effect, a timer and instance data) to their
//! end in the durable store, with the deterministic policy of `common::step`, and logs every acknowledged write to a
//! synced file; the parent kills it with SIGKILL at random points and checks the recovered store against the model
//! store.
//!
//! Every write of the policy is one step: the creation of an instance, a firing, a lease or an answer. The steps of an
//! instance are determined by its id, so the model store repeats them and yields the state after any number of steps.
//!
//! The child is this test binary, started again with the ignored test `crash_child` as filter and the scratch
//! directory in `STATUR_CRASH_DIR`. Run without that variable, `crash_child` does nothing.

#![cfg(unix)]

mod common;

use common::{Rng, Scratch, effects_description, effects_net, step};
use statur_core::net::Net;
use statur_store::driver;
use statur_store::{
    EntryState, Instance, InstanceId, ModelStore, OutboxEntry, Profile, Record, SqliteStore, Store,
};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const DIR: &str = "STATUR_CRASH_DIR";
const LOG: &str = "STATUR_CRASH_LOG";

/// A child stops after this many instances; the parent kills it long before.
const INSTANCES: usize = 100_000;

/// The initial counts of every instance: one token in `START`.
const COUNTS: [usize; 9] = [1, 0, 0, 0, 0, 0, 0, 0, 0];

/// The start time of instance `id`, so that instances differ in their timestamps.
fn start_of(id: InstanceId) -> u64 {
    10 * id
}

/// Appends one line to the log and syncs it, so that the line survives the kill that may follow.
fn ack(log: &mut File, line: &str) {
    log.write_all(format!("{line}\n").as_bytes()).unwrap();
    log.sync_data().unwrap();
}

/// Carries instance `id` to its end, logging every step.
fn drive(store: &mut SqliteStore, net: &Net, id: InstanceId, log: &mut File) {
    while step(store, net, id).unwrap() {
        ack(log, &format!("step {id}"));
    }
}

/// The child: recovery (check every instance, then carry every instance to its end), then new instances one after
/// another. Every step is logged after `Store` acknowledged it.
#[test]
#[ignore = "child process of the crash tests"]
fn crash_child() {
    let (Ok(dir), Ok(log)) = (std::env::var(DIR), std::env::var(LOG)) else {
        return;
    };
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .unwrap();
    let net = effects_net();
    let mut store =
        SqliteStore::open(&Path::new(&dir).join("statur.db"), Profile::Durable).unwrap();
    ack(&mut log, "recovering");
    let ids = store.instances().unwrap();
    for &id in &ids {
        driver::check(&mut store, &net, &effects_description(), id).unwrap();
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
        drive(&mut store, &net, id, &mut log);
    }
    ack(&mut log, "recovered");
    for _ in 0..INSTANCES {
        let next = store.instances().unwrap().last().map_or(1, |l| l + 1);
        let id = store.create(&net, &COUNTS, start_of(next)).unwrap();
        assert_eq!(id, next);
        ack(&mut log, &format!("step {id}"));
        drive(&mut store, &net, id, &mut log);
    }
}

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
        for line in complete.lines() {
            let words: Vec<&str> = line.split(' ').collect();
            match words.as_slice() {
                ["recovering"] => recovering = true,
                ["recovered"] => recovered = true,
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
        }
    }
}

/// Whether the log at `path` holds the complete line `line`.
fn logged(path: &Path, line: &str) -> bool {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let complete = format!("{line}\n");
    text.split_inclusive('\n').any(|raw| raw == complete)
}

/// What the store holds of one instance: the instance with its data, its journal and its outbox entries.
type State = (Instance, Vec<Record>, Vec<OutboxEntry>);

fn state<S: Store + ?Sized>(store: &mut S, net: &Net, id: InstanceId) -> State {
    (
        store.load(net, id).unwrap(),
        store.journal(id).unwrap(),
        store.outbox(id).unwrap(),
    )
}

/// The states of instance `id` in the model store: after 1 step (the creation), 2 steps, and so on to its end.
fn model_states(id: InstanceId) -> Vec<State> {
    let net = effects_net();
    let mut model = ModelStore::new();
    for _ in 1..id {
        model.create(&net, &COUNTS, 0).unwrap();
    }
    assert_eq!(model.create(&net, &COUNTS, start_of(id)).unwrap(), id);
    let mut states = vec![state(&mut model, &net, id)];
    while step(&mut model, &net, id).unwrap() {
        states.push(state(&mut model, &net, id));
    }
    states
}

struct Run {
    scratch: Scratch,
    acked: Acked,
    children: usize,
    /// Checks that found a step the killed child had not acknowledged: the kill landed inside a commit or between a
    /// commit and its acknowledgement.
    in_flight: usize,
    /// The model states per instance, computed once.
    models: BTreeMap<InstanceId, Vec<State>>,
    rng: Rng,
}

impl Run {
    fn new(test: &str) -> Run {
        Run {
            scratch: Scratch::new(test),
            acked: Acked::default(),
            children: 0,
            in_flight: 0,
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
                "crash_child",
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
    fn kill_after_line(&mut self, mut child: Child, line: &str, ms: u64) -> Log {
        let path = self.log_path();
        let start = Instant::now();
        while !logged(&path, line) {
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
        self.acked.read(&path)
    }

    /// Opens the store after `crashes` kills since the last check and compares it with the model.
    ///
    /// - No acknowledged step is lost: every logged instance exists and has at least its logged steps (FIRE-005).
    /// - At most one step per killed child is not acknowledged: the one that was in flight.
    /// - Every instance equals the model store's instance after the same number of steps: marking, instance data,
    ///   journal with the written values and outbox entries with their inputs; its journal replays to its marking and
    ///   its data and fits its outbox (FIRE-004, DATA-004, FIRE-007, FIRE-010). So no partial
    ///   write is visible (FIRE-005, STORE-001), and no committed outbox entry, lease or answer is lost (FIRE-006).
    /// - The outbox scan finds exactly the open entries of all instances (FIRE-006).
    ///
    /// Then the stored steps count as acknowledged: the next child continues from them.
    fn check(&mut self, crashes: usize) {
        let net = effects_net();
        let mut store = SqliteStore::open(&self.scratch.db(), Profile::Durable).unwrap();
        let ids = store.instances().unwrap();
        for id in self.acked.steps.keys() {
            assert!(ids.contains(id), "acknowledged instance {id} is lost");
        }
        let mut unacked = 0;
        let mut open = Vec::new();
        for &id in &ids {
            driver::check(&mut store, &net, &effects_description(), id).unwrap();
            let stored = state(&mut store, &net, id);
            open.extend(
                stored
                    .2
                    .iter()
                    .filter(|e| e.state == EntryState::Open)
                    .cloned(),
            );
            let acked = self.acked.steps.get(&id).copied().unwrap_or(0);
            let models = self.models.entry(id).or_insert_with(|| model_states(id));
            let steps = (acked.max(1)..=acked + crashes)
                .find(|&k| models.get(k - 1) == Some(&stored))
                .unwrap_or_else(|| {
                    panic!(
                        "instance {id} with {acked} acknowledged steps matches no model state within {crashes} \
                         more steps: {stored:?}"
                    )
                });
            unacked += steps - acked;
            self.acked.steps.insert(id, steps);
        }
        assert_eq!(store.open_entries().unwrap(), open, "the outbox scan");
        assert!(
            unacked <= crashes,
            "{unacked} unacknowledged steps after {crashes} kills"
        );
        if unacked > 0 {
            self.in_flight += 1;
        }
    }
}

/// What the second kills of the double crashes hit.
struct Recoveries {
    /// Second kills after recovery started and before it finished.
    during: usize,
    /// Of those, kills after recovery had committed at least one step.
    after_a_recovery_step: usize,
}

/// `single` kills of a running child, each followed by a check, then `double` double crashes: a kill of a running
/// child, then a kill of the next child shortly after it started recovery, then a check.
fn crash(test: &str, single: usize, double: usize) -> Recoveries {
    let mut run = Run::new(test);
    for _ in 0..single {
        let child = run.spawn();
        let ms = run.rng.below(60);
        run.kill_after_line(child, "recovered", ms);
        run.check(1);
    }
    let mut recoveries = Recoveries {
        during: 0,
        after_a_recovery_step: 0,
    };
    for _ in 0..double {
        let child = run.spawn();
        let ms = run.rng.below(60);
        run.kill_after_line(child, "recovered", ms);
        let child = run.spawn();
        let ms = run.rng.below(20);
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
         step, {} of {double} second kills during recovery, {} of them after a recovery step",
        run.in_flight,
        single + double + 1,
        recoveries.during,
        recoveries.after_a_recovery_step,
    );
    recoveries
}

// FIRE-001, FIRE-005, FIRE-004, FIRE-002, FIRE-006, FIRE-007, FIRE-010, FIRE-011, STORE-001, STORE-002, STORE-009,
// STORE-010, DATA-003, DATA-004: after a SIGKILL at a random point, and after a second SIGKILL during the recovery
// that follows, the recovered store equals the model up to the last committed step: firings with their instance data
// and outbox entries, leases, results with their values, failures and timer tokens. A short run inside the gates.
#[test]
fn recovered_state_equals_the_model_after_kills() {
    crash("recovered_state_equals_the_model_after_kills", 3, 2);
}

// The same with many kills, outside the gates. Some second kills land while recovery is writing.
#[test]
#[ignore = "slow: many kills"]
fn recovered_state_equals_the_model_after_many_kills() {
    let recoveries = crash("recovered_state_equals_the_model_after_many_kills", 100, 50);
    assert!(
        recoveries.after_a_recovery_step > 0,
        "no second kill landed while recovery was writing"
    );
}
