//! Tests of an engine that serves several process versions: deployments, starts by name and by version, the scans
//! over all versions, a restart, the check of the leases against the margin, and the query of the stuck instances.

mod common;

use common::*;
use getriebe_core::net::{Net, Request};
use getriebe_shell::TestClock;
use getriebe_shell::effects::Notice as EffectNotice;
use getriebe_shell::engine::{
    Config, DeployError, Embedding, Engine, Start, StartError, check_leases, lease_margin,
};
use getriebe_shell::handler::{Behaviour, Fake, Handlers};
use getriebe_shell::machine::{self, Notice};
use getriebe_shell::read::Stuck;
use getriebe_store::driver::{self, Description, TransitionSpec};
use getriebe_store::{
    Bundle, Data, DataError, DataSchema, Domain, EffectSpec, InstanceId, Process, ProcessId,
    Profile, Reader, Record, SqliteStore, Store, Type, Value, Write,
};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// A configuration with `workers` firing workers and the periodic scan every `scan`, if any.
fn config(workers: usize, scan: Option<Duration>) -> Config {
    Config {
        machine: machine::Config {
            workers,
            ..machine::Config::default()
        },
        scan_interval: scan,
        ..Config::default()
    }
}

/// Starts an engine on the database at `db` with `handlers` and `clock`, whose notices arrive on the returned
/// receiver.
fn start(
    db: &Path,
    config: Config,
    handlers: Handlers,
    clock: &TestClock,
) -> (Engine<SqliteStore>, Receiver<Notice>, Reader) {
    let store = SqliteStore::open(db, Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let own = reader.another().unwrap();
    let (tx, rx) = mpsc::channel();
    let engine = Engine::start(
        store,
        reader,
        Arc::new(clock.clone()),
        config,
        Embedding {
            handlers,
            observer: Box::new(move |n| {
                let _ = tx.send(n);
            }),
        },
    )
    .unwrap();
    (engine, rx, own)
}

/// The bundle of one process `name` made from `net` with `counts` and `description`.
fn bundle(name: &str, net: &Net, counts: &[usize], description: Description) -> Bundle {
    Bundle::of(vec![Process::from_net(name, net, counts, description)])
}

/// A net that takes the tokens of its one place, one per firing, and completes when none is left.
fn sink() -> Net {
    Net::new(1, vec![], vec![transition(1, &[(0, 1)], &[], vec![])]).unwrap()
}

/// Two steps: transition 0 moves the token of place 0 to place 1, transition 1 takes it; then the instance completes.
fn steps() -> Net {
    Net::new(
        2,
        vec![],
        vec![
            transition(2, &[(0, 1)], &[(1, 1)], vec![]),
            transition(2, &[(1, 1)], &[], vec![]),
        ],
    )
    .unwrap()
}

/// The transitions that the journal of instance `id` has fired, in order.
fn fired(reader: &mut Reader, id: InstanceId) -> Vec<usize> {
    reader
        .journal(id)
        .unwrap()
        .into_iter()
        .filter_map(|r| match r {
            Record::Fire { transition, .. } => Some(transition),
            _ => None,
        })
        .collect()
}

/// The ids of the instances that the notices tell complete.
fn completed(notices: &Receiver<Notice>) -> Vec<InstanceId> {
    notices
        .try_iter()
        .filter_map(|n| match n {
            Notice::Completed(id) => Some(id),
            _ => None,
        })
        .collect()
}

// TRANS-002, STORE-013, CONC-009, FIRE-006: one engine serves two versions of a process with instances running on
// both. Version 1 is a single timer, version 2, deployed while an instance of version 1 waits, a chain of two timers:
// a start by name takes the latest version at the time of the start, a start by version the version it names, and
// every instance stays on its version. A restart while instances of both versions wait takes up the timers of both
// from the scan at start, and the scan finds an instance of version 2 ready that no hint announced; then every
// instance runs to its end on the net of its own version, and its journal checks against the stored description of
// that version.
#[test]
fn two_versions_run_side_by_side_across_a_deployment_and_a_restart() {
    let scratch = Scratch::new("two_versions_side_by_side");
    let clock = TestClock::new(0);
    let (engine, notices, mut reader) =
        start(&scratch.db(), config(2, None), Handlers::new(), &clock);
    let first = engine
        .deploy_with(
            bundle("order", &timed(100), &[1, 0], Description::default()),
            &getriebe_shell::check::SkipCheck,
        )
        .map(|checked| checked.deployment)
        .unwrap();
    let v1 = first.processes[0].id;
    assert_eq!(first.processes[0].version, 1);
    let a = engine
        .create(Start::Latest("order".to_string()), Data::new())
        .unwrap();
    engine.wait_idle().unwrap();

    // Deployed while `a` waits for its timer.
    let second = engine
        .deploy_with(
            bundle("order", &chain(2, 50), &[1, 0, 0], Description::default()),
            &getriebe_shell::check::SkipCheck,
        )
        .map(|checked| checked.deployment)
        .unwrap();
    let v2 = second.processes[0].id;
    assert_eq!(
        (
            second.processes[0].name.as_str(),
            second.processes[0].version
        ),
        ("order", 2)
    );
    let b = engine
        .create(Start::Latest("order".to_string()), Data::new())
        .unwrap();
    let c = engine.create(Start::Version(v1), Data::new()).unwrap();
    engine.wait_idle().unwrap();
    let version_of = |reader: &mut Reader, id| reader.load(id).unwrap().process;
    assert_eq!(
        [a, b, c].map(|id| version_of(&mut reader, id)),
        [v1, v2, v1]
    );

    // The first timer of `b` (deadline 50) fires; `a` and `c` wait for theirs (deadline 100), `b` for its second one.
    clock.set(60);
    engine.wait_idle().unwrap();
    assert_eq!(fired(&mut reader, a), vec![0]);
    assert_eq!(fired(&mut reader, b), vec![0, 1]);
    assert_eq!(fired(&mut reader, c), vec![0]);
    assert!(completed(&notices).is_empty());
    // An instance of version 2 created past the engine gets no hint: only the scan at the restart finds it ready.
    let d = match engine
        .store()
        .call(Write::Create {
            process: v2,
            start: 0,
            data: Data::new(),
        })
        .unwrap()
    {
        getriebe_store::Reply::Created(id) => id,
        other => panic!("{other:?}"),
    };
    engine.wait_idle().unwrap();
    assert_eq!(fired(&mut reader, d), Vec::<usize>::new());
    let ended = engine.stop();
    assert!(ended.error.is_none());
    drop(ended);

    // The restart finds the open timers of both versions and the ready instance of version 2.
    let (engine, notices, mut reader) =
        start(&scratch.db(), config(2, None), Handlers::new(), &clock);
    clock.set(200);
    engine.wait_idle().unwrap();
    let mut done = completed(&notices);
    done.sort();
    assert_eq!(done, vec![a, b, c, d]);
    assert_eq!(fired(&mut reader, a), vec![0, 1]);
    assert_eq!(fired(&mut reader, b), vec![0, 1, 2]);
    assert_eq!(fired(&mut reader, c), vec![0, 1]);
    assert_eq!(fired(&mut reader, d), vec![0, 1, 2]);
    let mut store = engine.stop().store;
    for id in [a, b, c, d] {
        let instance = driver::check(&mut store, id).unwrap();
        assert!(instance.completed);
    }
    assert_eq!(
        [a, b, c, d].map(|id| store.load(id).unwrap().process),
        [v1, v2, v1, v2]
    );
}

// CONC-009, ADR 0004: the periodic scan covers the instances of every version. Instances of two versions with
// different nets, created past the engine through its store handle, get no hint; the periodic scan finds them, and
// each runs to its end on its own net.
#[test]
fn the_periodic_scan_covers_every_version() {
    let scratch = Scratch::new("periodic_scan_every_version");
    let clock = TestClock::new(0);
    let (engine, notices, mut reader) = start(
        &scratch.db(),
        config(2, Some(Duration::from_millis(20))),
        Handlers::new(),
        &clock,
    );
    let v1 = engine
        .deploy_with(
            bundle("count", &sink(), &[3], Description::default()),
            &getriebe_shell::check::SkipCheck,
        )
        .map(|checked| checked.deployment)
        .unwrap()
        .processes[0]
        .id;
    let v2 = engine
        .deploy_with(
            bundle("count", &steps(), &[1, 0], Description::default()),
            &getriebe_shell::check::SkipCheck,
        )
        .map(|checked| checked.deployment)
        .unwrap()
        .processes[0]
        .id;
    let raw = |process: ProcessId| match engine
        .store()
        .call(Write::Create {
            process,
            start: 0,
            data: Data::new(),
        })
        .unwrap()
    {
        getriebe_store::Reply::Created(id) => id,
        other => panic!("{other:?}"),
    };
    let (a, b) = (raw(v1), raw(v2));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !(reader.load(a).unwrap().completed && reader.load(b).unwrap().completed) {
        assert!(Instant::now() < deadline, "the scan did not find both");
        std::thread::sleep(Duration::from_millis(5));
    }
    engine.wait_idle().unwrap();
    assert_eq!(fired(&mut reader, a), vec![0, 0, 0]);
    assert_eq!(fired(&mut reader, b), vec![0, 1]);
    let mut done = completed(&notices);
    done.sort();
    assert_eq!(done, vec![a, b]);
    let mut store = engine.stop().store;
    driver::check(&mut store, a).unwrap();
    driver::check(&mut store, b).unwrap();
}

/// The description of a process with the start data `amount` (an int from 0 to 9) and `note` (text).
fn with_data() -> Description {
    let mut schema = DataSchema::new([
        ("amount".to_string(), Type::Int),
        ("note".to_string(), Type::Text),
    ]);
    schema.variables.get_mut("amount").unwrap().domain = Domain::Range { lo: 0, hi: 9 };
    Description {
        schema,
        transitions: vec![TransitionSpec::default()],
    }
}

// TRANS-002, DATA-007: a start names a process by name or a version by id, with start data checked like a write. An
// unknown name or version and data that fail the check are rejected, and nothing is created; accepted start data are
// the instance data from the start.
#[test]
fn a_start_takes_a_name_or_a_version_and_checked_start_data() {
    let scratch = Scratch::new("start_by_name_or_version");
    let clock = TestClock::new(5);
    let (engine, _notices, mut reader) =
        start(&scratch.db(), config(1, None), Handlers::new(), &clock);
    let v1 = engine
        .deploy_with(
            bundle("pay", &sink(), &[1], with_data()),
            &getriebe_shell::check::SkipCheck,
        )
        .map(|checked| checked.deployment)
        .unwrap()
        .processes[0]
        .id;
    let data = |pairs: &[(&str, Value)]| -> Data {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    };
    let name = || Start::Latest("pay".to_string());
    assert!(matches!(
        engine.create(Start::Latest("other".to_string()), Data::new()),
        Err(StartError::UnknownProcess(n)) if n == "other"
    ));
    assert!(matches!(
        engine.create(Start::Version(v1 + 1), Data::new()),
        Err(StartError::UnknownVersion(p)) if p == v1 + 1
    ));
    for (values, error) in [
        (
            data(&[("missing", Value::Int(1))]),
            DataError::Undeclared("missing".to_string()),
        ),
        (
            data(&[("amount", Value::Text("1".to_string()))]),
            DataError::WrongType("amount".to_string()),
        ),
        (
            data(&[("amount", Value::Int(10))]),
            DataError::OutOfDomain("amount".to_string()),
        ),
    ] {
        match engine.create(name(), values) {
            Err(StartError::Data(e)) => assert_eq!(e, error),
            other => panic!("{other:?}"),
        }
    }
    assert!(reader.instances().unwrap().is_empty());

    let start = data(&[
        ("amount", Value::Int(7)),
        ("note", Value::Text("n".to_string())),
    ]);
    let id = engine.create(name(), start.clone()).unwrap();
    engine.wait_idle().unwrap();
    let instance = reader.load(id).unwrap();
    assert_eq!(
        (instance.process, instance.start.clone(), instance.data),
        (v1, start.clone(), start)
    );
    assert!(instance.completed);
    assert_eq!(instance.marking.start_time(), 5);
    engine.stop();
}

/// A description with one effect spec per entry of `leases` on as many transitions, each with that lease.
fn leases(leases: &[u64]) -> (Net, Description) {
    let places = 1 + 2 * leases.len();
    let transitions = (0..leases.len())
        .map(|k| {
            transition(
                places,
                &[(0, 1)],
                &[],
                vec![Request::Effect {
                    result: 1 + 2 * k,
                    failure: 2 + 2 * k,
                }],
            )
        })
        .collect();
    let net = Net::new(places, (1..places).collect(), transitions).unwrap();
    let description = Description {
        schema: Default::default(),
        transitions: leases
            .iter()
            .map(|&lease| TransitionSpec {
                effects: vec![EffectSpec {
                    handler: "work".to_string(),
                    attempt_limit: 2,
                    lease_duration: lease,
                    inputs: Default::default(),
                    results: Default::default(),
                }],
                ..TransitionSpec::default()
            })
            .collect(),
    };
    (net, description)
}

fn process(name: &str, lease_list: &[u64]) -> Process {
    let (net, description) = leases(lease_list);
    let counts = vec![0; net.places()];
    Process::from_net(name, &net, &counts, description)
}

// LANG-009, CONC-010: the margin of a lease is its share of the lease, rounded up to a whole millisecond, at most the
// lease; a lease must be longer than its margin.
#[test]
fn the_margin_of_a_lease() {
    for (lease, margin, expected) in [
        (1_000, 50, 500),
        (3, 50, 2),
        (2, 50, 1),
        (1, 50, 1),
        (0, 50, 0),
        (7, 0, 0),
        (7, 100, 7),
        (7, 250, 7),
        (u64::MAX, 100, u64::MAX),
    ] {
        assert_eq!(lease_margin(lease, margin), expected, "{lease} at {margin}");
    }
    let bundle = |l| Bundle::of(vec![process("p", &[l])]);
    assert!(check_leases(&bundle(2), 50).is_ok());
    assert!(check_leases(&bundle(1), 50).is_err());
    assert!(check_leases(&bundle(1), 0).is_ok());
    assert!(check_leases(&bundle(0), 0).is_err());
    assert!(check_leases(&bundle(60_000), 100).is_err());
}

// LANG-009, STORE-013: the engine rejects a whole bundle in which one lease is not longer than its margin, before the
// store sees it, and the store rejects a bundle that fails its check; neither stores anything. A bundle whose leases
// are all longer than their margins is deployed.
#[test]
fn a_bundle_with_a_lease_within_the_margin_is_rejected_whole() {
    let scratch = Scratch::new("lease_within_margin");
    let clock = TestClock::new(0);
    let (engine, _notices, mut reader) =
        start(&scratch.db(), config(1, None), Handlers::new(), &clock);
    let bad = Bundle::of(vec![
        process("fine", &[60_000]),
        process("late", &[1_000, 1]),
    ]);
    match engine
        .deploy_with(bad, &getriebe_shell::check::SkipCheck)
        .map(|checked| checked.deployment)
    {
        Err(DeployError::Lease {
            process,
            transition,
            lease,
            margin,
        }) => assert_eq!(
            (process.as_str(), transition, lease, margin),
            ("late", 1, 1, 1)
        ),
        other => panic!("{other:?}"),
    }
    let zero = Bundle::of(vec![process("zero", &[0])]);
    assert!(matches!(
        engine
            .deploy_with(zero, &getriebe_shell::check::SkipCheck)
            .map(|checked| checked.deployment),
        Err(DeployError::Lease {
            lease: 0,
            margin: 0,
            ..
        })
    ));
    assert!(matches!(
        engine
            .deploy_with(Bundle::default(), &getriebe_shell::check::SkipCheck)
            .map(|checked| checked.deployment),
        Err(DeployError::Bundle(_))
    ));
    assert!(reader.processes().unwrap().is_empty());

    let good = Bundle::of(vec![
        process("fine", &[60_000]),
        process("late", &[1_000, 2]),
    ]);
    let deployed = engine
        .deploy_with(good, &getriebe_shell::check::SkipCheck)
        .map(|checked| checked.deployment)
        .unwrap();
    let names: Vec<(&str, u64)> = deployed
        .processes
        .iter()
        .map(|v| (v.name.as_str(), v.version))
        .collect();
    assert_eq!(names, vec![("fine", 1), ("late", 1)]);
    assert_eq!(reader.processes().unwrap(), deployed.processes);
    engine.stop();

    // The margin is that of the engine's configuration.
    let clock = TestClock::new(0);
    let mut strict = config(1, None);
    strict.machine.effects.margin = 100;
    let (engine, _notices, _reader) = start(&scratch.db(), strict, Handlers::new(), &clock);
    assert!(matches!(
        engine
            .deploy_with(
                Bundle::of(vec![process("fine", &[60_000])]),
                &getriebe_shell::check::SkipCheck
            )
            .map(|checked| checked.deployment),
        Err(DeployError::Lease { margin: 60_000, .. })
    ));
    engine.stop();
}

/// Places of [`failing`].
const F_START: usize = 0;
const F_RESULT: usize = 1;
const F_FAILURE: usize = 2;

/// A task without a catcher (TRANS-010): transition 0 takes the start token and requests an effect, transition 1 takes
/// its result. No transition takes the failure token.
fn failing() -> Net {
    Net::new(
        3,
        vec![F_RESULT, F_FAILURE],
        vec![
            transition(
                3,
                &[(F_START, 1)],
                &[],
                vec![Request::Effect {
                    result: F_RESULT,
                    failure: F_FAILURE,
                }],
            ),
            transition(3, &[(F_RESULT, 1)], &[], vec![]),
        ],
    )
    .unwrap()
}

/// The gate of [`held`].
const F_GATE: usize = 3;

/// A task with a catcher that cannot fire yet: as [`failing`], with a transition that takes the failure token together
/// with a token of the gate place, which stays empty.
fn held() -> Net {
    let t = |pre: &[(usize, usize)], requests| transition(4, pre, &[], requests);
    Net::new(
        4,
        vec![F_RESULT, F_FAILURE],
        vec![
            t(
                &[(F_START, 1)],
                vec![Request::Effect {
                    result: F_RESULT,
                    failure: F_FAILURE,
                }],
            ),
            t(&[(F_RESULT, 1)], vec![]),
            t(&[(F_FAILURE, 1), (F_GATE, 1)], vec![]),
        ],
    )
    .unwrap()
}

/// The process `name` of [`failing`] whose failure place belongs to the task `task`, with one attempt.
fn failing_process(name: &str, task: &str) -> Process {
    let mut process = Process::from_net(name, &failing(), &[1, 0, 0], waiting_description());
    process.places[F_FAILURE].node = task.to_string();
    process
}

// TRANS-010: a failure token that no catcher takes leaves its instance stuck, and the engine lists it with the task
// and the effect id, over all versions and after a restart. A failure token whose place has a catcher is not listed,
// though the catcher cannot fire yet and the instance stays incomplete with the token.
#[test]
fn the_engine_lists_the_instances_stuck_on_a_failed_effect() {
    let scratch = Scratch::new("stuck_instances");
    let clock = TestClock::new(0);
    let fake = Fake::new(|_| Behaviour::Fail("refused".into()));
    let handlers = || Handlers::new().with("work", fake.clone());
    let (engine, notices, mut reader) = start(&scratch.db(), config(2, None), handlers(), &clock);
    let v1 = engine
        .deploy_with(
            Bundle::of(vec![failing_process("check", "check")]),
            &getriebe_shell::check::SkipCheck,
        )
        .map(|checked| checked.deployment)
        .unwrap()
        .processes[0]
        .id;
    let v2 = engine
        .deploy_with(
            Bundle::of(vec![failing_process("check", "verify")]),
            &getriebe_shell::check::SkipCheck,
        )
        .map(|checked| checked.deployment)
        .unwrap()
        .processes[0]
        .id;
    let caught = engine
        .deploy_with(
            bundle("caught", &held(), &[1, 0, 0, 0], waiting_description()),
            &getriebe_shell::check::SkipCheck,
        )
        .map(|checked| checked.deployment)
        .unwrap()
        .processes[0]
        .id;
    let a = engine.create(Start::Version(v1), Data::new()).unwrap();
    let b = engine
        .create(Start::Latest("check".to_string()), Data::new())
        .unwrap();
    let c = engine.create(Start::Version(caught), Data::new()).unwrap();
    // An attempt with its handler counts as outside work, so `wait_idle` may return before its report: wait for the
    // failure tokens. The hint of a failure token reaches the machine before its notice.
    let mut failed = 0;
    let deadline = Instant::now() + Duration::from_secs(10);
    while failed < 3 {
        let left = deadline.saturating_duration_since(Instant::now());
        let notice = notices.recv_timeout(left).expect("the failures");
        if matches!(notice, Notice::Effect(EffectNotice::Failed { .. })) {
            failed += 1;
        }
    }
    engine.wait_idle().unwrap();
    let expected = vec![
        Stuck {
            instance: a,
            process: v1,
            task: "check".to_string(),
            place: F_FAILURE,
            effect: waiting_entry(a),
        },
        Stuck {
            instance: b,
            process: v2,
            task: "verify".to_string(),
            place: F_FAILURE,
            effect: waiting_entry(b),
        },
    ];
    assert_eq!(engine.stuck().unwrap(), expected);
    assert!(!reader.load(a).unwrap().completed);
    let held = reader.load(c).unwrap();
    assert!(!held.completed);
    let in_failure = held
        .marking
        .token_slice()
        .iter()
        .filter(|t| t.place == F_FAILURE);
    assert_eq!(in_failure.count(), 1);
    engine.stop();

    let (engine, _notices, _reader) = start(&scratch.db(), config(2, None), handlers(), &clock);
    engine.wait_idle().unwrap();
    assert_eq!(engine.stuck().unwrap(), expected);
    engine.stop();
}
