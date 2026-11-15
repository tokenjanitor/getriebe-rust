//! Tests of the engine: the state machine driven by threads, with the store thread of the embedded store and firing
//! workers on reading connections.

mod common;

use common::*;
use statur_core::example;
use statur_core::net::{Binding, Net, Token};
use statur_shell::TestClock;
use statur_shell::effects::Notice as EffectNotice;
use statur_shell::engine::{Config, Embedding, Engine};
use statur_shell::handler::{Behaviour, Fake, Handlers};
use statur_shell::machine::{self, Last, Notice, Plan};
use statur_shell::read;
use statur_store::driver::{self, Description};
use statur_store::fault::{Durability, Kind};
use statur_store::{
    Answer, Data, Fault, Faulty, GroupStore, InstanceId, ModelStore, Profile, Reader, Record,
    Reply, SqliteStore, Store, StoreError, Value, Write,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

fn plain() -> Description {
    Description::default()
}

/// A configuration without the periodic scan, so that a test sees only what the hints cause.
fn config(workers: usize, turn: usize) -> Config {
    Config {
        machine: machine::Config {
            workers,
            turn,
            ..machine::Config::default()
        },
        scan_interval: None,
        ..Config::default()
    }
}

/// Starts an engine without handlers, whose clock stands at 0 and whose notices arrive on the returned receiver.
fn start<S: GroupStore + Send + 'static>(
    store: S,
    reader: Reader,
    net: Net,
    description: Description,
    config: Config,
) -> (Running<S>, Receiver<Notice>) {
    start_with(
        store,
        reader,
        net,
        description,
        config,
        Handlers::new(),
        &TestClock::new(0),
    )
}

/// Starts an engine with `handlers` and `clock`, whose notices arrive on the returned receiver.
fn start_with<S: GroupStore + Send + 'static>(
    store: S,
    reader: Reader,
    net: Net,
    description: Description,
    config: Config,
    handlers: Handlers,
    clock: &TestClock,
) -> (Running<S>, Receiver<Notice>) {
    let (tx, rx) = mpsc::channel();
    let engine = Running::start(
        store,
        reader,
        net,
        description,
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
    (engine, rx)
}

/// The firings among `notices`, per instance: (transition, version), in order.
fn firings(notices: &[Notice]) -> BTreeMap<InstanceId, Vec<(usize, u64)>> {
    let mut out: BTreeMap<InstanceId, Vec<(usize, u64)>> = BTreeMap::new();
    for n in notices {
        if let Notice::Fired {
            id,
            version,
            transition,
        } = n
        {
            out.entry(*id).or_default().push((*transition, *version));
        }
    }
    out
}

/// The journals of the instances `1..=n` after an uninterrupted run of each with the state machine over the model
/// store: the reference for runs with threads, restarts and errors.
fn reference(net: Net, description: Description, counts: &[Vec<usize>]) -> Vec<Vec<Record>> {
    let mut h = Harness::start(
        ModelStore::new(),
        net,
        description,
        machine::Config::default(),
    );
    for c in counts {
        h.create(c);
    }
    h.run(100_000);
    assert!(h.machine.is_idle());
    (1..=counts.len() as u64)
        .map(|id| h.store.journal(id).unwrap())
        .collect()
}

fn fire_record(transition: usize, consumed: Vec<Vec<u64>>) -> Record {
    Record::Fire {
        transition,
        binding: Binding { consumed },
        writes: Default::default(),
    }
}

// CONC-001, FIRE-004, FIRE-005: the example net runs through the shell in the durable store. The firings form one
// sequence, and after closing and reopening the store the instance has its end marking, its journal replays to it,
// and both equal the run of the state machine over the model store.
#[test]
fn example_net_runs_durably_through_the_shell() {
    let scratch = Scratch::new("example_net_runs_durably");
    let id = {
        let store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
        let reader = store.reader().unwrap();
        let (engine, notices) = start(store, reader, example::net(), plain(), config(4, 16));
        let id = engine.create(&example::initial_counts()).unwrap();
        engine.wait_idle().unwrap();
        let ended = engine.stop();
        assert!(ended.error.is_none());
        let notices: Vec<Notice> = notices.try_iter().collect();
        assert_eq!(firings(&notices)[&id], vec![(0, 1), (1, 2), (4, 3)]);
        id
    };

    let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
    let instance = driver::check(&mut store, id).unwrap();
    assert_eq!(instance.version, 3);
    assert_eq!(
        instance.marking.token_slice(),
        &[Token {
            id: 4,
            place: example::DONE,
            time: 0
        }]
    );
    let place = |p: usize, ids: Vec<u64>| {
        let mut v = vec![vec![]; example::PLACES];
        v[p] = ids;
        v
    };
    let mut join = place(2, vec![2]);
    join[3] = vec![3];
    assert_eq!(
        store.journal(id).unwrap(),
        vec![
            fire_record(0, place(0, vec![0])),
            fire_record(1, place(1, vec![1])),
            fire_record(4, join),
        ]
    );
    let reference = reference(
        example::net(),
        plain(),
        &[example::initial_counts().to_vec()],
    );
    assert_eq!(store.journal(id).unwrap(), reference[0]);
}

// CONC-001, CONC-004, CONC-009: instances that fired partly before a restart are found by the scan at start and run
// to their end, with the same choices as an uninterrupted run: the choice continues after the transition that fired
// last.
#[test]
fn a_restart_finishes_every_instance_with_the_same_choices() {
    let scratch = Scratch::new("restart_finishes");
    let counts: Vec<Vec<usize>> = (1..=6).map(|k| vec![k, 0, 0]).collect();
    let expected = reference(fork(), plain(), &counts);
    {
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let mut reader = store.reader().unwrap();
        let net = fork();
        for c in &counts {
            create(&mut store, &net, c, &plain(), 0);
        }
        // Earlier work: instance i fired i - 1 times, with the shell's choice.
        for id in 1..=counts.len() as u64 {
            for _ in 1..id {
                let p =
                    read::prepare(&mut reader, &net, &plain(), id, Last::Unknown, None).unwrap();
                let Plan::Fire(fire) = p.plan else {
                    panic!("{p:?}")
                };
                store.fire(id, &fire).unwrap();
            }
        }
    }
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let (engine, notices) = start(store, reader, fork(), plain(), config(3, 2));
    engine.wait_idle().unwrap();
    let mut store = engine.stop().store;
    let notices: Vec<Notice> = notices.try_iter().collect();
    let fired = firings(&notices);
    for (i, journal) in expected.iter().enumerate() {
        let id = i as u64 + 1;
        assert_eq!(&store.journal(id).unwrap(), journal, "instance {id}");
        driver::check(&mut store, id).unwrap();
        let after: Vec<u64> = fired
            .get(&id)
            .map_or(vec![], |f| f.iter().map(|&(_, v)| v).collect());
        // Instance `id` has `id` tokens and fired `id - 1` of them before the restart.
        assert_eq!(after, vec![id], "instance {id}");
    }
}

// CONC-001, CONC-004, CONC-005: many instances on several workers. The firings of each instance form one sequence of
// versions, and each journal equals that of an uninterrupted run on its own: the choice depends only on the instance.
#[test]
fn many_instances_run_side_by_side() {
    let scratch = Scratch::new("side_by_side");
    let counts: Vec<Vec<usize>> = (0..40).map(|k| vec![k % 7 + 1, 0, 0]).collect();
    let expected = reference(fork(), plain(), &counts);
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let (engine, notices) = start(store, reader, fork(), plain(), config(4, 3));
    let ids: Vec<InstanceId> = counts.iter().map(|c| engine.create(c).unwrap()).collect();
    engine.wait_idle().unwrap();
    let ended = engine.stop();
    assert!(ended.error.is_none());
    let mut store = ended.store;
    let fired = firings(&notices.try_iter().collect::<Vec<_>>());
    for (i, &id) in ids.iter().enumerate() {
        let n = counts[i][0] as u64;
        let versions: Vec<u64> = fired[&id].iter().map(|&(_, v)| v).collect();
        assert_eq!(versions, (1..=n).collect::<Vec<_>>(), "instance {id}");
        assert_eq!(store.journal(id).unwrap(), expected[i], "instance {id}");
        driver::check(&mut store, id).unwrap();
    }
}

// CONC-009, FIRE-008: an accepted answer wakes its instance, which then fires and completes; an instance without
// tokens is not complete while its effect entry is open. The answer here comes from the embedding, not from the
// effect worker, whose handler hangs; the worker lets go of the closed entry and drops the late report.
#[test]
fn an_answer_wakes_and_completes_its_instance() {
    let scratch = Scratch::new("answer_wakes");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let fake = Fake::hanging();
    let (engine, notices) = start_with(
        store,
        reader,
        waiting(),
        waiting_description(),
        config(2, 8),
        Handlers::new().with("work", fake.clone()),
        &TestClock::new(0),
    );
    let id = engine.create(&waiting_counts()).unwrap();
    let entry = waiting_entry(id);
    let calls = fake.wait_calls(1, WAIT);
    assert_eq!(calls.len(), 1);
    engine.wait_idle().unwrap();
    let mut seen: Vec<Notice> = notices.try_iter().collect();
    assert_eq!(firings(&seen)[&id], vec![(0, 1), (1, 2)]);
    assert!(!seen.iter().any(|n| matches!(n, Notice::Completed(_))));

    let result = Answer::Result {
        attempt: 1,
        time: 0,
        values: Default::default(),
    };
    engine.answer(entry, result.clone()).unwrap();
    wait_for(
        &notices,
        &mut seen,
        |n| matches!(n, Notice::Completed(c) if *c == id),
    );
    assert_eq!(firings(&seen)[&id], vec![(0, 1), (1, 2), (2, 4)]);
    // A duplicate is refused and changes nothing.
    assert!(matches!(
        engine.answer(entry, result),
        Err(StoreError::EntryClosed(_))
    ));
    // So is the late report of the hanging handler.
    calls[0].1.result(Default::default());
    wait_for(
        &notices,
        &mut seen,
        |n| matches!(n, Notice::Effect(EffectNotice::Dropped { entry: e, attempt: 1 }) if *e == entry),
    );
    engine.wait_idle().unwrap();
    assert_eq!(notices.try_iter().count(), 0);
    let mut store = engine.stop().store;
    driver::check(&mut store, id).unwrap();
}

// FIRE-008, STORE-011: through the engine and the embedded store, the last firing completes its instance and a
// creation without tokens completes its own, each told once; after a restart both stay complete, nothing fires, and a
// firing written past the engine is refused.
#[test]
fn a_completion_survives_a_restart() {
    let scratch = Scratch::new("completion_restart");
    let (a, b) = {
        let store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
        let reader = store.reader().unwrap();
        let (engine, notices) = start(store, reader, drain(), plain(), config(2, 8));
        let a = engine.create(&[2]).unwrap();
        let b = engine.create(&[0]).unwrap();
        let mut seen = Vec::new();
        wait_until(&notices, &mut seen, |seen| completed(seen).len() == 2);
        engine.wait_idle().unwrap();
        seen.extend(notices.try_iter());
        let mut done = completed(&seen);
        done.sort();
        assert_eq!(done, vec![a, b]);
        assert_eq!(firings(&seen)[&a], vec![(0, 1), (0, 2)]);
        assert!(!firings(&seen).contains_key(&b));
        engine.stop();
        (a, b)
    };
    let store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
    let reader = store.reader().unwrap();
    let (engine, notices) = start(store, reader, drain(), plain(), config(2, 8));
    engine.wait_idle().unwrap();
    let refused = engine.store().call(Write::Fire {
        id: a,
        fire: statur_store::FireArgs {
            version: 3,
            transition: 0,
            binding: Binding {
                consumed: vec![vec![]],
            },
            effects: vec![],
            writes: Default::default(),
        },
    });
    assert!(matches!(refused, Err(StoreError::Completed(id)) if id == a));
    engine.wait_idle().unwrap();
    assert_eq!(
        notices.try_iter().count(),
        0,
        "nothing to tell after the restart"
    );
    let mut store = engine.stop().store;
    for (id, version) in [(a, 3), (b, 1)] {
        let instance = driver::check(&mut store, id).unwrap();
        assert!(instance.completed);
        assert_eq!(instance.version, version);
    }
}

/// One place whose transition consumes a token and produces nothing: an instance completes when its tokens are gone.
fn drain() -> Net {
    Net::new(1, vec![], vec![transition(1, &[(0, 1)], &[], vec![])]).unwrap()
}

// ADR 0004, CONC-009: the periodic scan finds an instance whose change woke nothing.
#[test]
fn the_periodic_scan_finds_a_lost_hint() {
    let scratch = Scratch::new("periodic_scan");
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let process = deploy(&mut store, &countdown(), &[1, 0], &plain());
    let mut config = config(1, 8);
    config.scan_interval = Some(Duration::from_millis(5));
    let (engine, notices) = start(store, reader, countdown(), plain(), config);
    let created = engine.store().call(Write::Create {
        process,
        start: 0,
        data: Default::default(),
    });
    let Ok(Reply::Created(id)) = created else {
        panic!("{created:?}")
    };
    let notice = notices.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        matches!(notice, Notice::Fired { id: i, version: 1, transition: 0 } if i == id),
        "{notice:?}"
    );
    engine.wait_idle().unwrap();
    engine.stop();
}

// STORE-005: a commit error stops the engine: no notice after the stop, no further reply, and every call fails with
// `Stopped`. After a restart every instance runs to the end of an uninterrupted run, whether the failed commit was
// durable or lost.
#[test]
fn a_store_error_stops_the_engine() {
    for durability in [Durability::Durable, Durability::Lost] {
        let scratch = Scratch::new("store_error_stops");
        let counts: Vec<Vec<usize>> = (0..10).map(|_| vec![5, 0, 0]).collect();
        let expected = reference(fork(), plain(), &counts);
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let reader = store.reader().unwrap();
        for c in &counts {
            create(&mut store, &fork(), c, &plain(), 0);
        }
        let mut faulty = Faulty::new(store);
        faulty.fail_after(
            6,
            Fault {
                kind: Kind::Commit,
                durability,
            },
        );
        let (engine, notices) = start(faulty, reader, fork(), plain(), config(4, 2));
        assert!(matches!(engine.wait_idle(), Err(StoreError::Stopped)));
        assert!(engine.failed());
        assert!(matches!(
            engine.create(&[1, 0, 0]),
            Err(StoreError::Stopped)
        ));
        assert!(matches!(engine.wait_idle(), Err(StoreError::Stopped)));
        let ended = engine.stop();
        assert!(matches!(ended.error, Some(StoreError::CommitFailed(_))));
        let seen: Vec<Notice> = notices.try_iter().collect();
        let stops = seen.iter().filter(|n| matches!(n, Notice::Stopped)).count();
        assert_eq!(stops, 1, "{durability:?}: {seen:?}");
        assert!(matches!(seen.last(), Some(Notice::Stopped)), "{seen:?}");
        let before = firings(&seen).values().map(Vec::len).sum::<usize>();
        assert!(
            before < 50,
            "{durability:?}: the engine went on after the error"
        );
        drop(ended.store.into_inner());

        let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let reader = store.reader().unwrap();
        let (engine, _notices) = start(store, reader, fork(), plain(), config(4, 2));
        engine.wait_idle().unwrap();
        let mut store = engine.stop().store;
        for (i, journal) in expected.iter().enumerate() {
            let id = i as u64 + 1;
            assert_eq!(
                &store.journal(id).unwrap(),
                journal,
                "{durability:?}, instance {id}"
            );
            driver::check(&mut store, id).unwrap();
        }
    }
}

// CONC-001: instances of the example net at every stage of their run before a restart (fired with the lowest-first
// step of the store's tests) are run to their end after it, all with the same journal.
#[test]
fn recovery_finishes_unfinished_instances() {
    let scratch = Scratch::new("recovery_finishes");
    let net = example::net();
    {
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        for steps in 0..4 {
            let id = create(&mut store, &net, &example::initial_counts(), &plain(), 0);
            for _ in 0..steps {
                driver::fire_next(&mut store, id).unwrap();
            }
        }
    }
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let (engine, notices) = start(store, reader, example::net(), plain(), config(2, 8));
    engine.wait_idle().unwrap();
    let mut store = engine.stop().store;
    let fired = firings(&notices.try_iter().collect::<Vec<_>>());
    assert_eq!(fired.values().map(Vec::len).sum::<usize>(), 3 + 2 + 1);
    let first = store.journal(1).unwrap();
    for id in 1..=4 {
        let instance = driver::check(&mut store, id).unwrap();
        assert_eq!(instance.version, 3);
        assert_eq!(store.journal(id).unwrap(), first);
    }
}

// STORE-005: a commit error on a write that the machine did not send (a creation through the store handle, while
// nothing fires) stops the engine too.
#[test]
fn a_store_error_on_a_foreign_write_stops_the_engine() {
    let scratch = Scratch::new("foreign_write_stops");
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let process = deploy(&mut store, &countdown(), &[1, 0], &plain());
    let mut faulty = Faulty::new(store);
    faulty.fail_after(
        0,
        Fault {
            kind: Kind::Commit,
            durability: Durability::Lost,
        },
    );
    let (engine, notices) = start(faulty, reader, countdown(), plain(), config(2, 8));
    engine.wait_idle().unwrap();
    let created = engine.store().call(Write::Create {
        process,
        start: 0,
        data: Default::default(),
    });
    assert!(matches!(created, Err(StoreError::Stopped)), "{created:?}");
    assert!(matches!(engine.wait_idle(), Err(StoreError::Stopped)));
    let seen: Vec<Notice> = notices.try_iter().collect();
    assert!(matches!(seen.last(), Some(Notice::Stopped)), "{seen:?}");
    assert!(matches!(
        engine.stop().error,
        Some(StoreError::CommitFailed(_))
    ));
}

// STORE-005, FIRE-003: a commit error on the lease of an effect stops the engine, and the attempt is not handed out.
#[test]
fn a_store_error_on_a_lease_stops_the_engine() {
    let scratch = Scratch::new("lease_error_stops");
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    create(
        &mut store,
        &waiting(),
        &waiting_counts(),
        &effect_description(2, 1000),
        0,
    );
    let mut faulty = Faulty::new(store);
    // The firing of the request commits, the lease fails.
    faulty.fail_after(
        1,
        Fault {
            kind: Kind::Commit,
            durability: Durability::Durable,
        },
    );
    let fake = Fake::hanging();
    let (engine, notices) = start_with(
        faulty,
        reader,
        waiting(),
        effect_description(2, 1000),
        config(1, 8),
        Handlers::new().with("work", fake.clone()),
        &TestClock::new(0),
    );
    assert!(matches!(engine.wait_idle(), Err(StoreError::Stopped)));
    let seen: Vec<Notice> = notices.try_iter().collect();
    assert!(matches!(seen.last(), Some(Notice::Stopped)), "{seen:?}");
    assert!(
        !seen
            .iter()
            .any(|n| matches!(n, Notice::Effect(EffectNotice::HandedOut { .. }))),
        "{seen:?}"
    );
    assert!(fake.calls().is_empty());
    let ended = engine.stop();
    assert!(matches!(ended.error, Some(StoreError::CommitFailed(_))));
}

/// How long a test waits for something that the engine's threads do.
const WAIT: Duration = Duration::from_secs(10);

/// Takes notices into `seen` until one satisfies `done`, or fails after [`WAIT`].
fn wait_for(rx: &Receiver<Notice>, seen: &mut Vec<Notice>, done: impl Fn(&Notice) -> bool) {
    wait_until(rx, seen, |seen| seen.iter().any(&done));
}

/// Takes notices into `seen` until they satisfy `done`, or fails after [`WAIT`].
fn wait_until(rx: &Receiver<Notice>, seen: &mut Vec<Notice>, done: impl Fn(&[Notice]) -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done(seen) {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(n) => seen.push(n),
            Err(_) => panic!("timed out; seen {seen:?}"),
        }
    }
}

fn completed(seen: &[Notice]) -> Vec<InstanceId> {
    seen.iter()
        .filter_map(|n| match n {
            Notice::Completed(id) => Some(*id),
            _ => None,
        })
        .collect()
}

// FIRE-003, FIRE-007, FIRE-010, FIRE-011, CONC-010, TIME-003: effects run through their handler on the handler pool,
// each with its effect id and inputs, and their results return into the instance data with the time of the clock;
// every instance then completes.
#[test]
fn effects_run_through_their_handlers() {
    let scratch = Scratch::new("effects_run");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let fake = Fake::new(|call| {
        assert_eq!(
            call.inputs,
            [("order".to_string(), Some(Value::Text("o-1".into())))].into()
        );
        Behaviour::Result(receipt(&call.entry.to_string()))
    });
    let clock = TestClock::new(0);
    clock.set(500);
    let (engine, notices) = start_with(
        store,
        reader,
        waiting(),
        effect_description(3, 1000),
        config(4, 8),
        Handlers::new().with("work", fake.clone()),
        &clock,
    );
    let ids: Vec<InstanceId> = (0..8)
        .map(|_| engine.create(&waiting_counts()).unwrap())
        .collect();
    let mut seen = Vec::new();
    wait_until(&notices, &mut seen, |seen| {
        completed(seen).len() == ids.len()
    });
    engine.wait_idle().unwrap();
    let mut store = engine.stop().store;
    for &id in &ids {
        let entry = waiting_entry(id);
        let instance = driver::check(&mut store, id).unwrap();
        assert_eq!(
            instance.data.get("receipt"),
            Some(&Value::Text(entry.to_string()))
        );
        let journal = store.journal(id).unwrap();
        // The result may arrive before or after transition 1 fires.
        assert!(
            journal.iter().any(|r| matches!(
                r,
                Record::Inbox { place: W_RESULT, time: 500, answers, .. } if *answers == entry
            )),
            "{journal:?}"
        );
    }
    let calls = fake.calls();
    assert_eq!(calls.len(), ids.len(), "one attempt each");
    assert!(
        calls
            .iter()
            .all(|(c, _)| c.attempt == 1 && c.expiry == 1500)
    );
}

// CONC-008, FIRE-007, TIME-001 (zombie worker): a hanging attempt is re-issued once the injected clock passes its
// lease, with the same effect id and inputs; the late report of the hanging attempt is dropped, the next one accepted.
#[test]
fn a_hanging_attempt_is_reissued_after_its_lease() {
    let scratch = Scratch::new("hanging_reissued");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let fake = Fake::hanging();
    let clock = TestClock::new(0);
    let (engine, notices) = start_with(
        store,
        reader,
        waiting(),
        effect_description(3, 1000),
        config(1, 8),
        Handlers::new().with("work", fake.clone()),
        &clock,
    );
    let id = engine.create(&waiting_counts()).unwrap();
    let entry = waiting_entry(id);
    let first = fake.wait_calls(1, WAIT)[0].clone();
    assert_eq!(
        (first.0.entry, first.0.attempt, first.0.expiry),
        (entry, 1, 1000)
    );
    clock.set(1000);
    engine.wait_idle().unwrap();
    assert_eq!(fake.calls().len(), 1, "the lease runs until 1000");
    clock.set(1001);
    let calls = fake.wait_calls(2, WAIT);
    assert_eq!(calls.len(), 2);
    let second = calls[1].clone();
    assert_eq!(
        (second.0.entry, second.0.attempt, &second.0.inputs),
        (entry, 2, &first.0.inputs)
    );
    first.1.result(receipt("zombie"));
    let mut seen = Vec::new();
    wait_for(&notices, &mut seen, |n| {
        matches!(n, Notice::Effect(EffectNotice::Dropped { attempt: 1, .. }))
    });
    second.1.result(receipt("r-2"));
    wait_for(
        &notices,
        &mut seen,
        |n| matches!(n, Notice::Completed(c) if *c == id),
    );
    let mut store = engine.stop().store;
    let instance = driver::check(&mut store, id).unwrap();
    assert_eq!(
        instance.data.get("receipt"),
        Some(&Value::Text("r-2".into()))
    );
}

// FIRE-006, CONC-009 (crash after the lease): after a restart the engine watches the leased entries it finds. It does
// not hand the leased attempt out again; once the lease has expired, the next attempt goes out and its result
// returns.
#[test]
fn a_restart_watches_the_leased_entries() {
    let scratch = Scratch::new("restart_watches");
    let clock = TestClock::new(0);
    let ids: Vec<InstanceId> = {
        let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let reader = store.reader().unwrap();
        let fake = Fake::hanging();
        let (engine, _notices) = start_with(
            store,
            reader,
            waiting(),
            effect_description(3, 1000),
            config(2, 8),
            Handlers::new().with("work", fake.clone()),
            &clock,
        );
        let ids = (0..3)
            .map(|_| engine.create(&waiting_counts()).unwrap())
            .collect();
        assert_eq!(fake.wait_calls(3, WAIT).len(), 3);
        engine.wait_idle().unwrap();
        engine.stop();
        ids
    };
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let fake = Fake::new(|call| Behaviour::Result(receipt(&format!("attempt {}", call.attempt))));
    let (engine, notices) = start_with(
        store,
        reader,
        waiting(),
        effect_description(3, 1000),
        config(2, 8),
        Handlers::new().with("work", fake.clone()),
        &clock,
    );
    engine.wait_idle().unwrap();
    assert!(
        fake.calls().is_empty(),
        "the leased attempts are not handed out again"
    );
    clock.set(1001);
    let mut seen = Vec::new();
    wait_until(&notices, &mut seen, |seen| {
        completed(seen).len() == ids.len()
    });
    let mut store = engine.stop().store;
    for &id in &ids {
        let instance = driver::check(&mut store, id).unwrap();
        assert_eq!(
            instance.data.get("receipt"),
            Some(&Value::Text("attempt 2".into()))
        );
    }
}

// CONC-008, FIRE-011, TIME-003 (retries exhausted): a handler that fails every attempt ends each early; after the last
// one the failure token enters the failure place with the time of the clock, and the instance takes its failure path.
#[test]
fn a_failing_handler_ends_in_the_failure_token() {
    let scratch = Scratch::new("failure_token");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let fake = Fake::new(|_| Behaviour::Fail("refused".into()));
    let clock = TestClock::new(0);
    clock.set(7);
    let (engine, notices) = start_with(
        store,
        reader,
        waiting(),
        effect_description(2, 1000),
        config(1, 8),
        Handlers::new().with("work", fake.clone()),
        &clock,
    );
    let id = engine.create(&waiting_counts()).unwrap();
    let entry = waiting_entry(id);
    let mut seen = Vec::new();
    wait_for(
        &notices,
        &mut seen,
        |n| matches!(n, Notice::Completed(c) if *c == id),
    );
    assert!(seen.iter().any(|n| matches!(
        n,
        Notice::Effect(EffectNotice::Failed { entry: e, attempt: 2 }) if *e == entry
    )));
    let attempts: Vec<u32> = fake.calls().iter().map(|(c, _)| c.attempt).collect();
    assert_eq!(attempts, vec![1, 2]);
    let mut store = engine.stop().store;
    driver::check(&mut store, id).unwrap();
    let journal = store.journal(id).unwrap();
    assert!(
        journal.iter().any(|r| matches!(
            r,
            Record::Inbox {
                place: W_FAILURE,
                time: 7,
                ..
            }
        )),
        "{journal:?}"
    );
    assert_eq!(firings(&seen)[&id].last(), Some(&(3, 4)));
}

// An effect whose handler is not registered fails its attempts at once and ends in the failure token.
#[test]
fn an_effect_without_a_handler_fails() {
    let scratch = Scratch::new("no_handler");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let (engine, notices) = start(
        store,
        reader,
        waiting(),
        effect_description(2, 1000),
        config(1, 8),
    );
    let id = engine.create(&waiting_counts()).unwrap();
    let mut seen = Vec::new();
    wait_for(
        &notices,
        &mut seen,
        |n| matches!(n, Notice::Completed(c) if *c == id),
    );
    let failed = seen
        .iter()
        .filter(|n| matches!(n, Notice::Effect(EffectNotice::HandlerFailed { .. })))
        .count();
    assert_eq!(failed, 2);
    engine.stop();
}

/// A handler that blocks its thread until the test lets it go, then reports a result.
struct Blocking {
    release: Arc<std::sync::Mutex<Receiver<()>>>,
    calls: std::sync::mpsc::Sender<(String, u32)>,
}

impl statur_shell::handler::Handler for Blocking {
    fn call(&self, call: statur_shell::effects::Call, reply: statur_shell::handler::Reply) {
        let _ = self.calls.send((call.entry.to_string(), call.attempt));
        let _ = self.release.lock().unwrap().recv();
        reply.result(receipt(&call.entry.to_string()));
    }
}

// CONC-010: with one handler thread, held by a handler that blocks, the next effect gets no lease, so its lease cannot
// run out while it waits for the thread; once the thread is free, it is leased and called at once. No effect fails.
#[test]
fn a_busy_handler_pool_delays_the_leases() {
    let scratch = Scratch::new("busy_pool");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let (release, released) = mpsc::channel();
    let (called, calls) = mpsc::channel();
    let handler = Blocking {
        release: Arc::new(std::sync::Mutex::new(released)),
        calls: called,
    };
    let clock = TestClock::new(0);
    let mut config = config(2, 8);
    config.machine.effects.handlers = 1;
    let (engine, notices) = start_with(
        store,
        reader,
        waiting(),
        effect_description(3, 1000),
        config,
        Handlers::new().with("work", handler),
        &clock,
    );
    let a = engine.create(&waiting_counts()).unwrap();
    let b = engine.create(&waiting_counts()).unwrap();
    // Either instance may fire first; its effect takes the thread.
    let first = calls.recv_timeout(WAIT).unwrap();
    let (x, y) = if first.0 == waiting_entry(a).to_string() {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(first, (waiting_entry(x).to_string(), 1));
    engine.wait_idle().unwrap();
    // Long past every lease that could have been written meanwhile.
    clock.set(5000);
    engine.wait_idle().unwrap();
    assert!(
        calls.try_recv().is_err(),
        "no call while the thread is busy"
    );
    release.send(()).unwrap();
    let second = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(second, (waiting_entry(y).to_string(), 1));
    release.send(()).unwrap();
    // The first lease has expired, so its result is dropped and its second attempt goes out.
    let third = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(third, (waiting_entry(x).to_string(), 2));
    release.send(()).unwrap();
    let mut seen = Vec::new();
    wait_until(&notices, &mut seen, |seen| completed(seen).len() == 2);
    assert!(
        !seen.iter().any(|n| matches!(
            n,
            Notice::Effect(EffectNotice::Failed { .. } | EffectNotice::HeldBack { .. })
        )),
        "{seen:?}"
    );
    let mut store = engine.stop().store;
    for id in [a, b] {
        driver::check(&mut store, id).unwrap();
    }
}

/// A clock that moves on by `step` ms every time it is read.
struct Racing {
    time: std::sync::atomic::AtomicU64,
    step: u64,
}

impl statur_shell::Clock for Racing {
    fn now(&self) -> u64 {
        self.time
            .fetch_add(self.step, std::sync::atomic::Ordering::SeqCst)
    }
}

// CONC-010, TIME-001, FIRE-006: the margin is checked with the time read on the machine thread when the reply to the
// lease arrives, not the time of the lease. A clock that moves on by more than half a lease between two reads holds
// every attempt back but the last, which goes to its handler regardless; the handler keeps its reply, and after the
// last attempt the failure token enters.
#[test]
fn a_late_lease_reply_holds_back_every_attempt_but_the_last() {
    let scratch = Scratch::new("late_lease_reply");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let fake = Fake::new(|_| Behaviour::Hang);
    let (tx, notices) = mpsc::channel();
    let engine = Running::start(
        store,
        reader,
        waiting(),
        effect_description(2, 1000),
        Arc::new(Racing {
            time: Default::default(),
            step: 600,
        }),
        config(1, 8),
        Embedding {
            handlers: Handlers::new().with("work", fake.clone()),
            observer: Box::new(move |n| {
                let _ = tx.send(n);
            }),
        },
    )
    .unwrap();
    let id = engine.create(&waiting_counts()).unwrap();
    let mut seen = Vec::new();
    wait_for(
        &notices,
        &mut seen,
        |n| matches!(n, Notice::Completed(c) if *c == id),
    );
    let held = seen
        .iter()
        .filter(|n| matches!(n, Notice::Effect(EffectNotice::HeldBack { .. })))
        .count();
    assert_eq!(held, 1, "{seen:?}");
    assert!(
        seen.iter().any(|n| matches!(
            n,
            Notice::Effect(EffectNotice::HandedOut { attempt: 2, .. })
        )),
        "{seen:?}"
    );
    // The handler call runs on the pool and may be recorded after the completion.
    let calls: Vec<u32> = fake
        .wait_calls(1, WAIT)
        .iter()
        .map(|(c, _)| c.attempt)
        .collect();
    assert_eq!(calls, vec![2], "{seen:?}");
    assert!(
        seen.iter()
            .any(|n| matches!(n, Notice::Effect(EffectNotice::Failed { attempt: 2, .. }))),
        "{seen:?}"
    );
    engine.stop();
}

// STORE-013: the engine serves the net and the description of one process version. It refuses to create an instance
// of a version with another net or description, and to start on a store that holds an instance of such a version.
#[test]
fn the_engine_serves_only_versions_of_its_net_and_description() {
    let scratch = Scratch::new("serves_its_versions");
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let own = deploy(&mut store, &countdown(), &[1, 0], &plain());
    let same = deploy(&mut store, &countdown(), &[3, 0], &plain());
    let other_net = deploy(&mut store, &fork(), &[1, 0, 0], &plain());
    let other_description = deploy(
        &mut store,
        &waiting(),
        &waiting_counts(),
        &effect_description(2, 1000),
    );
    let (engine, _notices) = start(store, reader, countdown(), plain(), config(1, 8));
    assert_eq!(engine.engine.create(own, Data::new()).unwrap(), 1);
    assert_eq!(engine.engine.create(same, Data::new()).unwrap(), 2);
    for p in [other_net, other_description] {
        assert!(matches!(
            engine.engine.create(p, Data::new()),
            Err(StoreError::WrongNet)
        ));
    }
    assert!(matches!(
        engine.engine.create(99, Data::new()),
        Err(StoreError::NoProcess(99))
    ));
    engine.wait_idle().unwrap();
    let mut store = engine.stop().store;
    // An instance of another version keeps an engine for the countdown from starting.
    store.create(other_net, 0, &Data::new()).unwrap();
    let reader = store.reader().unwrap();
    let started = Engine::start(
        store,
        reader,
        own,
        Arc::new(TestClock::new(0)),
        config(1, 8),
        Embedding {
            handlers: Handlers::new(),
            observer: Box::new(|_| {}),
        },
    );
    assert!(matches!(started, Err(StoreError::WrongNet)));
}
