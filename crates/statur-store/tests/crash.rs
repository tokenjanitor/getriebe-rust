//! Crash tests: a child process runs instances of the example net in the durable store and logs every acknowledged
//! commit to a synced file; the parent kills it with SIGKILL at random points and checks the recovered store against
//! the model store.
//!
//! The child is this test binary, started again with the ignored test `crash_child` as filter and the scratch
//! directory in `STATUR_CRASH_DIR`. Run without that variable, `crash_child` does nothing.

#![cfg(unix)]

mod common;

use common::{Rng, Scratch};
use statur_core::example;
use statur_store::driver;
use statur_store::{InstanceId, ModelStore, Profile, SqliteStore, Store, Version};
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

/// Appends one line to the log and syncs it, so that the line survives the kill that may follow.
fn ack(log: &mut File, line: &str) {
    log.write_all(format!("{line}\n").as_bytes()).unwrap();
    log.sync_data().unwrap();
}

/// The child: recovery (check every instance, finish the unfinished ones), then new instances one after another.
/// Every commit is logged after `Store` acknowledged it.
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
    let net = example::net();
    let mut store =
        SqliteStore::open(&Path::new(&dir).join("statur.db"), Profile::Durable).unwrap();
    ack(&mut log, "recovering");
    driver::recover(&mut store, &net, |id, c| {
        ack(&mut log, &format!("fired {id} {}", c.version))
    })
    .unwrap();
    ack(&mut log, "recovered");
    for _ in 0..INSTANCES {
        let id = store.create(&net, &example::initial_counts(), 0).unwrap();
        ack(&mut log, &format!("fired {id} 0"));
        driver::run(&mut store, &net, id, |c| {
            ack(&mut log, &format!("fired {id} {}", c.version))
        })
        .unwrap();
    }
}

/// What the logs of the children acknowledged: per instance the highest acknowledged version.
#[derive(Default)]
struct Acked {
    versions: BTreeMap<InstanceId, Version>,
}

/// What one child logged.
struct Log {
    /// The child opened the store and started recovery.
    recovering: bool,
    /// The child finished recovery.
    recovered: bool,
    /// Commits the child acknowledged during recovery.
    recovery_commits: usize,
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
        let (mut recovering, mut recovered, mut recovery_commits) = (false, false, 0);
        for line in complete.lines() {
            let words: Vec<&str> = line.split(' ').collect();
            match words.as_slice() {
                ["recovering"] => recovering = true,
                ["recovered"] => recovered = true,
                ["fired", id, version] => {
                    if recovering && !recovered {
                        recovery_commits += 1;
                    }
                    let id: InstanceId = id.parse().unwrap();
                    let version: Version = version.parse().unwrap();
                    let v = self.versions.entry(id).or_insert(version);
                    assert!(
                        version >= *v,
                        "log {}: version {version} of {id} after {v}",
                        path.display()
                    );
                    *v = version;
                }
                _ => panic!("log {}: unexpected line {line:?}", path.display()),
            }
        }
        Log {
            recovering,
            recovered,
            recovery_commits,
        }
    }
}

/// Whether the log at `path` holds the complete line `line`.
fn logged(path: &Path, line: &str) -> bool {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let complete = format!("{line}\n");
    text.split_inclusive('\n').any(|raw| raw == complete)
}

struct Run {
    scratch: Scratch,
    acked: Acked,
    children: usize,
    /// Checks that found a commit the killed child had not acknowledged: the kill landed inside a commit or between
    /// a commit and its acknowledgement.
    in_flight: usize,
    rng: Rng,
}

impl Run {
    fn new(test: &str) -> Run {
        Run {
            scratch: Scratch::new(test),
            acked: Acked::default(),
            children: 0,
            in_flight: 0,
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
    /// - No acknowledged commit is lost: every logged instance exists with at least its logged version (FIRE-005).
    /// - At most one commit per killed child is not acknowledged: the one that was in flight.
    /// - Every instance equals the model store's instance after the same number of firings, its journal is the
    ///   model's journal, and its replay yields its marking (FIRE-004). So no partial firing is visible (FIRE-005).
    ///
    /// Then the stored versions count as acknowledged: the next child continues from them.
    fn check(&mut self, crashes: u64) {
        let net = example::net();
        let mut store = SqliteStore::open(&self.scratch.db(), Profile::Durable).unwrap();
        let ids = store.instances().unwrap();
        for id in self.acked.versions.keys() {
            assert!(ids.contains(id), "acknowledged instance {id} is lost");
        }
        let mut unacked = 0;
        for &id in &ids {
            let instance = driver::check(&mut store, &net, id).unwrap();
            match self.acked.versions.get(&id) {
                Some(&acked) => {
                    assert!(
                        instance.version >= acked,
                        "instance {id}: version {} but {acked} was acknowledged",
                        instance.version
                    );
                    unacked += instance.version - acked;
                }
                None => unacked += instance.version + 1,
            }
            let (expected, journal) = model_after(instance.version);
            assert_eq!(instance.counts, expected.counts, "instance {id}");
            assert_eq!(instance.marking, expected.marking, "instance {id}");
            assert_eq!(store.journal(id).unwrap(), journal, "instance {id}");
            self.acked.versions.insert(id, instance.version);
        }
        assert!(
            unacked <= crashes,
            "{unacked} unacknowledged commits after {crashes} kills"
        );
        if unacked > 0 {
            self.in_flight += 1;
        }
    }
}

/// The model store's instance of the example net after `version` firings of the driver, and its journal.
fn model_after(version: Version) -> (statur_store::Instance, Vec<statur_core::net::JournalEntry>) {
    let net = example::net();
    let mut model = ModelStore::new();
    let id = model.create(&net, &example::initial_counts(), 0).unwrap();
    for _ in 0..version {
        driver::fire_next(&mut model, &net, id)
            .unwrap()
            .expect("the model run ends earlier");
    }
    (model.load(&net, id).unwrap(), model.journal(id).unwrap())
}

/// What the second kills of the double crashes hit.
struct Recoveries {
    /// Second kills after recovery started and before it finished.
    during: usize,
    /// Of those, kills after recovery had committed at least one firing.
    after_a_recovery_commit: usize,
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
        after_a_recovery_commit: 0,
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
            if log.recovery_commits > 0 {
                recoveries.after_a_recovery_commit += 1;
            }
        }
        run.check(2);
    }
    // A last child recovers without a kill and keeps going.
    let child = run.spawn();
    assert!(run.kill_after_line(child, "recovered", 5).recovered);
    run.check(1);
    let instances = run.acked.versions.len();
    eprintln!(
        "{test}: {instances} instances, {} of {} checks found an unacknowledged commit, {} of {double} second kills \
         during recovery, {} of them after a recovery commit",
        run.in_flight,
        single + double + 1,
        recoveries.during,
        recoveries.after_a_recovery_commit,
    );
    recoveries
}

// FIRE-005, FIRE-004, STORE-001, STORE-002: after a SIGKILL at a random point, and after a second SIGKILL during the
// recovery that follows, the recovered store equals the model up to the last commit. A short run inside the gates.
#[test]
fn recovered_state_equals_the_model_after_kills() {
    crash("recovered_state_equals_the_model_after_kills", 3, 2);
}

// FIRE-005, FIRE-004, STORE-001, STORE-002: the same with many kills, outside the gates. Some second kills land
// while recovery is firing.
#[test]
#[ignore = "slow: many kills"]
fn recovered_state_equals_the_model_after_many_kills() {
    let recoveries = crash("recovered_state_equals_the_model_after_many_kills", 100, 50);
    assert!(
        recoveries.after_a_recovery_commit > 0,
        "no second kill landed while recovery was firing"
    );
}
