//! Tests of the engine: the state machine driven by threads, with the store thread of the embedded store and firing
//! workers on reading connections.

mod common;

use common::*;
use statur_core::example;
use statur_core::net::{Binding, Net, Token};
use statur_shell::TestClock;
use statur_shell::engine::{Config, Engine};
use statur_shell::machine::{self, Last, Notice, Plan};
use statur_shell::read;
use statur_store::driver::{self, Description};
use statur_store::fault::{Durability, Kind};
use statur_store::{
    Answer, Fault, Faulty, GroupStore, InstanceId, ModelStore, Profile, Reader, Record, Reply,
    SqliteStore, Store, StoreError, Write,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

fn plain() -> Description {
    Description::default()
}

/// A configuration without the periodic scan, so that a test sees only what the hints cause.
fn config(workers: usize, turn: usize) -> Config {
    Config {
        machine: machine::Config { workers, turn },
        scan_interval: None,
        ..Config::default()
    }
}

/// Starts an engine with a test clock at 0, whose notices arrive on the returned receiver.
fn start<S: GroupStore + Send + 'static>(
    store: S,
    reader: Reader,
    net: Net,
    description: Description,
    config: Config,
) -> (Engine<S>, Receiver<Notice>) {
    let (tx, rx) = mpsc::channel();
    let engine = Engine::start(
        store,
        reader,
        Arc::new(net),
        Arc::new(description),
        Arc::new(TestClock::new(0)),
        config,
        move |n| {
            let _ = tx.send(n);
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
    let net = example::net();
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
    let instance = driver::check(&mut store, &net, &plain(), id).unwrap();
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
            store.create(&net, c, 0).unwrap();
        }
        // Earlier work: instance i fired i - 1 times, with the shell's choice.
        for id in 1..=counts.len() as u64 {
            for _ in 1..id {
                let p =
                    read::prepare(&mut reader, &net, &plain(), id, Last::Unknown, None).unwrap();
                let Plan::Fire(fire) = p.plan else {
                    panic!("{p:?}")
                };
                store.fire(&net, &Default::default(), id, &fire).unwrap();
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
        driver::check(&mut store, &fork(), &plain(), id).unwrap();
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
        driver::check(&mut store, &fork(), &plain(), id).unwrap();
    }
}

// CONC-009, FIRE-008: an accepted answer wakes its instance, which then fires and completes; an instance without
// tokens is not complete while its effect entry is open.
#[test]
fn an_answer_wakes_and_completes_its_instance() {
    let scratch = Scratch::new("answer_wakes");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let (engine, notices) = start(
        store,
        reader,
        waiting(),
        waiting_description(),
        config(2, 8),
    );
    let id = engine.create(&waiting_counts()).unwrap();
    engine.wait_idle().unwrap();
    let entry = waiting_entry(id);
    let seen: Vec<Notice> = notices.try_iter().collect();
    assert_eq!(firings(&seen)[&id], vec![(0, 1), (1, 2)]);
    assert!(!seen.iter().any(|n| matches!(n, Notice::Completed(_))));

    let leased = engine.store().call(Write::Lease {
        entry,
        attempt: 0,
        now: 0,
    });
    assert!(matches!(leased, Ok(Reply::Leased(_))));
    engine.wait_idle().unwrap();
    assert_eq!(notices.try_iter().count(), 0, "a lease changes no marking");
    let result = Answer::Result {
        attempt: 1,
        time: 0,
        values: Default::default(),
    };
    engine.answer(entry, result.clone()).unwrap();
    engine.wait_idle().unwrap();
    let seen: Vec<Notice> = notices.try_iter().collect();
    assert_eq!(firings(&seen)[&id], vec![(2, 4)]);
    assert!(matches!(seen.last(), Some(Notice::Completed(c)) if *c == id));
    // A duplicate is refused and changes nothing.
    assert!(matches!(
        engine.answer(entry, result),
        Err(StoreError::EntryClosed(_))
    ));
    engine.wait_idle().unwrap();
    assert_eq!(notices.try_iter().count(), 0);
    let mut store = engine.stop().store;
    driver::check(&mut store, &waiting(), &waiting_description(), id).unwrap();
}

// ADR 0004, CONC-009: the periodic scan finds an instance whose change woke nothing.
#[test]
fn the_periodic_scan_finds_a_lost_hint() {
    let scratch = Scratch::new("periodic_scan");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let mut config = config(1, 8);
    config.scan_interval = Some(Duration::from_millis(5));
    let (engine, notices) = start(store, reader, countdown(), plain(), config);
    let created = engine.store().call(Write::Create {
        net: Arc::new(countdown()),
        counts: vec![1, 0],
        start: 0,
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
            store.create(&fork(), c, 0).unwrap();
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
            driver::check(&mut store, &fork(), &plain(), id).unwrap();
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
            let id = store.create(&net, &example::initial_counts(), 0).unwrap();
            for _ in 0..steps {
                driver::fire_next(&mut store, &net, &plain(), id).unwrap();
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
        let instance = driver::check(&mut store, &net, &plain(), id).unwrap();
        assert_eq!(instance.version, 3);
        assert_eq!(store.journal(id).unwrap(), first);
    }
}

// STORE-005: a commit error on a write that the machine did not send (a lease through the store handle, while nothing
// fires) stops the engine too.
#[test]
fn a_store_error_on_a_foreign_write_stops_the_engine() {
    let scratch = Scratch::new("foreign_write_stops");
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let net = waiting();
    let id = store.create(&net, &waiting_counts(), 0).unwrap();
    let mut faulty = Faulty::new(store);
    // The two firings of the instance commit, the lease fails.
    faulty.fail_after(
        2,
        Fault {
            kind: Kind::Commit,
            durability: Durability::Lost,
        },
    );
    let (engine, notices) = start(
        faulty,
        reader,
        waiting(),
        waiting_description(),
        config(2, 8),
    );
    engine.wait_idle().unwrap();
    let leased = engine.store().call(Write::Lease {
        entry: waiting_entry(id),
        attempt: 0,
        now: 0,
    });
    assert!(matches!(leased, Err(StoreError::Stopped)), "{leased:?}");
    assert!(matches!(engine.wait_idle(), Err(StoreError::Stopped)));
    let seen: Vec<Notice> = notices.try_iter().collect();
    assert!(matches!(seen.last(), Some(Notice::Stopped)), "{seen:?}");
    assert!(matches!(
        engine.stop().error,
        Some(StoreError::CommitFailed(_))
    ));
}
