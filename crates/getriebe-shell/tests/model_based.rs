//! Model-based tests: runs of the protocol model (`models/quint`) replayed against the state machine of the shell over
//! the model store and over the SQLite store, which a crash closes and reopens (`models/quint/README.md`, section
//! "Model-based testing of the shell"). The driver is in `model_based/driver.rs`.
//!
//! The traces in `tests/traces` are a fixed set, written by `models/quint/traces.sh`: the scenarios of
//! `scenarios.qnt` that the shell can run, runs of the simulator on `shell`, `cancel`, `cancelmsg` and `scope` of `checks.qnt`, and
//! counterexamples of their supported invariant mutants. Every scenario and every simulated run must replay without a
//! difference; every counterexample must diverge, since the shell does not have the defect of its mutant. With
//! `GETRIEBE_TRACES=<dir>` the tests read the traces from `<dir>` instead (the same layout), for fresh traces.
//!
//! FIRE-002, FIRE-003, FIRE-006, FIRE-007, FIRE-008, FIRE-012, NET-010, STORE-004, STORE-005, STORE-010, STORE-012,
//! TRANS-005, TRANS-023, CONC-011,
//! CONC-001, CONC-002, CONC-003, CONC-008, CONC-009, CONC-010, EXEC-006, EXEC-007, TIME-001

mod common;
#[path = "model_based/driver.rs"]
mod driver;
#[path = "model_based/itf.rs"]
mod itf;

use common::Scratch;
use driver::{Divergence, Driver, Stats};
use getriebe_store::{ModelStore, Profile, SqliteStore};
use std::path::{Path, PathBuf};

fn traces_dir() -> PathBuf {
    std::env::var_os("GETRIEBE_TRACES").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/traces"),
        PathBuf::from,
    )
}

/// The traces of `kind` (`scenarios`, `simulation` or `mutants`), by file name.
fn traces(kind: &str) -> Vec<(String, itf::Trace)> {
    let dir = traces_dir().join(kind);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".itf.json"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no traces in {}", dir.display());
    files
        .into_iter()
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap();
            let trace = itf::parse_trace(&text).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            (p.file_name().unwrap().to_string_lossy().into_owned(), trace)
        })
        .collect()
}

/// Replays `trace` over the model store.
fn on_model_store(trace: &itf::Trace) -> Result<Stats, Divergence> {
    Driver::new(ModelStore::new(), |s| s).replay(trace)
}

/// Replays `trace` over a SQLite store that every crash closes and opens again.
fn on_sqlite(trace: &itf::Trace) -> Result<Stats, Divergence> {
    let scratch = Scratch::new("model-based");
    let path = scratch.db();
    let store = SqliteStore::open(&path, Profile::Durable).unwrap();
    let reopen = move |s: SqliteStore| {
        drop(s);
        SqliteStore::open(&path, Profile::Durable).unwrap()
    };
    let result = Driver::new(store, reopen).replay(trace);
    drop(scratch);
    result
}

/// Every trace of `kind` replays without a difference on both stores; returns what they did.
fn all_replay(kind: &str) -> Stats {
    let mut stats = Stats::default();
    for (name, trace) in traces(kind) {
        eprintln!("replaying {kind}/{name}");
        for (store, run) in [
            ("model store", on_model_store as fn(&itf::Trace) -> _),
            ("SQLite", on_sqlite),
        ] {
            match run(&trace) {
                Ok(s) if store == "model store" => stats.add(&s),
                Ok(_) => {}
                Err(d) => panic!("{kind}/{name} on the {store}: {d}"),
            }
        }
    }
    stats
}

#[test]
fn the_scenarios_run_against_the_shell() {
    all_replay("scenarios");
}

#[test]
fn simulated_runs_run_against_the_shell() {
    all_replay("simulation");
}

/// A counterexample of a mutant is a run of the defective protocol: the shell, which does not have the defect, must
/// part from it at a step it takes differently, not because the run is outside what the shell can do or the driver
/// cannot tell a step. Where it parts is printed: the check is weaker than the replays above, since a run may part
/// from the shell for another reason before the defect shows.
#[test]
fn the_shell_parts_from_every_counterexample_of_a_mutant() {
    for (name, trace) in traces("mutants") {
        eprintln!("replaying mutants/{name}");
        match on_model_store(&trace) {
            Err(d @ Divergence::Mismatch { .. }) => eprintln!("mutants/{name}: {d}"),
            Err(d) => panic!("mutants/{name}: {d}"),
            Ok(_) => panic!("mutants/{name}: the shell follows the run of the mutant"),
        }
    }
}

/// The fixed traces take every kind of step at least once, so that each mapping of the driver is exercised: among
/// them a committed withdraw of each place, await and catch (`fired-<kind>`), and a message from outside with each
/// answer of the store (`receiveMessage-<answer>`).
#[test]
fn the_traces_cover_every_kind_of_step() {
    let mut stats = Stats::default();
    for kind in ["scenarios", "simulation"] {
        for (name, trace) in traces(kind) {
            let s = on_model_store(&trace).unwrap_or_else(|d| panic!("{kind}/{name}: {d}"));
            stats.add(&s);
        }
    }
    for kind in [
        "begin",
        "clearHint",
        "recheck",
        "commit",
        "commit-conflict",
        "commit-durable-error",
        "commit-lost-error",
        "reply",
        "issue",
        "dispatch",
        "holdBack",
        "expire-retry",
        "expire-fail",
        "report",
        "timerFire",
        "tick",
        "crash",
        "fired-withdraw-results",
        "fired-withdraw-timers",
        "fired-cancel",
        "fired-await",
        "fired-catch",
        "receiveMessage-accepted",
        "receiveMessage-already",
        "receiveMessage-busy",
        "receiveMessage-complete",
    ] {
        assert!(
            stats.steps.get(kind).is_some_and(|&n| n > 0),
            "no step of kind {kind}: {:?}",
            stats.steps
        );
    }
}
