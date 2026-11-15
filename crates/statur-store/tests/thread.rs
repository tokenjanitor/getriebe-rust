//! The store thread: replies only after the commit, nothing more after a commit error, a bounded queue, the shutdown,
//! and several threads that run instances through it at once.
//!
//! A gate around the store holds the first commit until the test has filled the queue, so that the groups that follow
//! are full and their size is known.

mod common;

use common::{Client, Gate, Phase, Scratch, effects_net, hold_first, step};
use rusqlite::ffi;
use statur_core::example;
use statur_core::net::Net;
use statur_store::fault::{self, Durability};
use statur_store::{
    Closed, Config, Fault, Faulty, InstanceId, ModelStore, Profile, Reply, SqliteStore, Store,
    StoreError, StoreThread, Write,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a test waits for a reply before it fails.
const PATIENCE: Duration = Duration::from_secs(30);

/// The creation of an instance of the example net.
fn create(net: &Arc<Net>) -> Write {
    Write::Create {
        net: Arc::clone(net),
        counts: example::initial_counts(),
        start: 0,
    }
}

/// The configuration of the tests: room for every write, groups of at most 8.
fn config(group_commit: bool) -> Config {
    Config {
        queue: 64,
        group_commit,
        max_group: 8,
    }
}

/// What happened, in order: a commit with its number of writes returned, or the reply to write `k` arrived.
#[derive(Debug, PartialEq, Eq)]
enum Event {
    Committed(usize),
    Replied(usize),
}

// STORE-004: with and without group commit, a reply leaves only after the transaction that contains its write has
// committed. When a commit has returned, a reader sees its writes, but no reply to them has left yet; every reply then
// arrives in the order of the writes. A held first commit fills the queue, so the groups after it are full.
#[test]
fn replies_leave_only_after_the_commit() {
    for group_commit in [true, false] {
        let scratch = Scratch::new("replies_leave_only_after_the_commit");
        let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let mut reader = store.reader().unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let (mut hold, held, release) = hold_first();
        let log = Arc::clone(&events);
        let mut committed = 0;
        let hook = move |phase, writes| {
            hold(phase, writes);
            if phase == Phase::After {
                committed += writes;
                let mut events = log.lock().unwrap();
                let replied = events
                    .iter()
                    .filter(|e| matches!(e, Event::Replied(_)))
                    .count();
                // Every write so far is a creation that is accepted.
                assert_eq!(reader.instances().unwrap().len(), committed);
                assert_eq!(
                    replied,
                    committed - writes,
                    "a reply left before its commit"
                );
                events.push(Event::Committed(writes));
            }
        };
        let thread = StoreThread::spawn(Gate::new(store, hook), config(group_commit)).unwrap();
        let handle = thread.handle();
        let net = Arc::new(example::net());
        let (replies, arrived) = mpsc::channel();
        for k in 0..21 {
            let (log, replies) = (Arc::clone(&events), replies.clone());
            handle
                .send(create(&net), move |r| {
                    log.lock().unwrap().push(Event::Replied(k));
                    replies.send((k, r)).unwrap();
                })
                .unwrap();
            if k == 0 {
                held.recv().unwrap();
            }
        }
        drop(replies);
        release.send(()).unwrap();
        for k in 0..21 {
            // A panic in the hook ends the thread; joining it shows the panic.
            let Ok((j, r)) = arrived.recv_timeout(PATIENCE) else {
                thread.join();
                panic!("no reply to write {k}");
            };
            assert_eq!(j, k);
            assert_eq!(r.unwrap(), Reply::Created(k as InstanceId + 1));
        }
        let ended = thread.join();
        assert!(ended.error.is_none());
        let (commits, largest) = if group_commit { (4, 8) } else { (21, 1) };
        assert_eq!(ended.stats.commits, commits);
        assert_eq!(ended.stats.writes, 21);
        assert_eq!(ended.stats.largest, largest);
        let events = events.lock().unwrap();
        let mut sizes = events.iter().filter_map(|e| match e {
            Event::Committed(n) => Some(*n),
            Event::Replied(_) => None,
        });
        if group_commit {
            assert!(sizes.by_ref().eq([1, 8, 8, 4]));
        } else {
            assert!(sizes.all(|n| n == 1));
        }
    }
}

// STORE-005: a commit or sync error in a full group (or, without group commit, in a single write) stops the thread:
// the writes of that commit and every write queued after it get no reply, not even an error; the queue closes, and
// the handles report the stop. After a restart the database holds the writes of the failed commit exactly if they
// were durable.
#[test]
fn a_failed_commit_replies_to_nothing_more() {
    for group_commit in [true, false] {
        for (kind, code) in [
            (fault::Kind::Commit, ffi::SQLITE_IOERR),
            (fault::Kind::Sync, ffi::SQLITE_IOERR_FSYNC),
        ] {
            for durability in [Durability::Durable, Durability::Lost] {
                let context = format!("group commit {group_commit}, {kind:?}, {durability:?}");
                let scratch = Scratch::new("a_failed_commit_replies_to_nothing_more");
                let mut store =
                    Faulty::new(SqliteStore::open(&scratch.db(), Profile::Dev).unwrap());
                // The held first commit passes; the next one fails.
                store.fail_after(1, Fault { kind, durability });
                let (hold, held, release) = hold_first();
                let thread =
                    StoreThread::spawn(Gate::new(store, hold), config(group_commit)).unwrap();
                let handle = thread.handle();
                let net = Arc::new(example::net());
                let (replies, arrived) = mpsc::channel();
                for k in 0..12 {
                    let replies = replies.clone();
                    handle
                        .send(create(&net), move |r| replies.send((k, r)).unwrap())
                        .unwrap();
                    if k == 0 {
                        held.recv().unwrap();
                    }
                }
                drop(replies);
                release.send(()).unwrap();
                let ended = thread.join();
                // Every respond function has been called or dropped.
                let replies: Vec<_> = arrived.iter().collect();
                assert_eq!(replies.len(), 1, "{context}: {replies:?}");
                assert_eq!(replies[0].0, 0);
                assert_eq!(replies[0].1.as_ref().unwrap(), &Reply::Created(1));
                match &ended.error {
                    Some(StoreError::CommitFailed(rusqlite::Error::SqliteFailure(e, _))) => {
                        assert_eq!(e.extended_code, code, "{context}")
                    }
                    other => panic!("{context}: expected a commit error, got {other:?}"),
                }
                assert_eq!(ended.stats.commits, 1, "{context}");
                assert!(handle.failed(), "{context}");
                assert_eq!(handle.send(create(&net), |_| {}), Err(Closed));
                assert!(matches!(
                    handle.call(create(&net)),
                    Err(StoreError::Stopped)
                ));
                // The restart sees the failed commit exactly if it was durable: a group of 8, or one write.
                drop(ended.store);
                let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
                let failed = if group_commit { 8 } else { 1 };
                let expected = match durability {
                    Durability::Durable => 1 + failed,
                    Durability::Lost => 1,
                };
                assert_eq!(store.instances().unwrap().len(), expected, "{context}");
            }
        }
    }
}

// The queue is bounded: while the thread holds a commit, `queue` more writes fit, and the next sender waits until
// the thread takes a write.
#[test]
fn a_full_queue_makes_the_sender_wait() {
    let scratch = Scratch::new("a_full_queue_makes_the_sender_wait");
    let (hold, held, release) = hold_first();
    let store = Gate::new(
        SqliteStore::open(&scratch.db(), Profile::Dev).unwrap(),
        hold,
    );
    let thread = StoreThread::spawn(
        store,
        Config {
            queue: 3,
            ..config(true)
        },
    )
    .unwrap();
    let handle = thread.handle();
    let net = Arc::new(example::net());
    let (replies, arrived) = mpsc::channel();
    for k in 0..4 {
        let replies = replies.clone();
        handle
            .send(create(&net), move |r| replies.send((k, r)).unwrap())
            .unwrap();
        if k == 0 {
            held.recv().unwrap();
        }
    }
    let sent = Arc::new(AtomicBool::new(false));
    let waiting = {
        let (handle, net, sent, replies) = (
            handle.clone(),
            Arc::clone(&net),
            Arc::clone(&sent),
            replies.clone(),
        );
        std::thread::spawn(move || {
            handle
                .send(create(&net), move |r| replies.send((4, r)).unwrap())
                .unwrap();
            sent.store(true, Ordering::SeqCst);
        })
    };
    // If the queue were not bounded, the send would return at once.
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !sent.load(Ordering::SeqCst),
        "a send into a full queue returned"
    );
    release.send(()).unwrap();
    waiting.join().unwrap();
    assert!(sent.load(Ordering::SeqCst));
    for k in 0..5 {
        let (j, r) = arrived.recv_timeout(PATIENCE).unwrap();
        assert_eq!((j, r.unwrap()), (k, Reply::Created(k as InstanceId + 1)));
    }
    let ended = thread.join();
    assert!(ended.error.is_none());
    assert_eq!(ended.stats.writes, 5);
}

// The shutdown runs and answers every write queued before it, then closes the queue; the store comes back and works.
#[test]
fn the_shutdown_answers_the_queued_writes() {
    let scratch = Scratch::new("the_shutdown_answers_the_queued_writes");
    let (hold, held, release) = hold_first();
    let store = Gate::new(
        SqliteStore::open(&scratch.db(), Profile::Dev).unwrap(),
        hold,
    );
    let thread = StoreThread::spawn(store, config(true)).unwrap();
    let handle = thread.handle();
    let net = Arc::new(example::net());
    let (replies, arrived) = mpsc::channel();
    for k in 0..6 {
        let replies = replies.clone();
        handle
            .send(create(&net), move |r| replies.send((k, r)).unwrap())
            .unwrap();
        if k == 0 {
            held.recv().unwrap();
        }
    }
    drop(replies);
    release.send(()).unwrap();
    let ended = thread.join();
    assert!(ended.error.is_none());
    assert_eq!(arrived.iter().count(), 6);
    assert!(!handle.failed());
    assert_eq!(handle.send(create(&net), |_| {}), Err(Closed));
    assert!(matches!(
        handle.call(create(&net)),
        Err(StoreError::Stopped)
    ));
    let mut store = ended.store.inner;
    assert_eq!(store.instances().unwrap(), (1..=6).collect::<Vec<_>>());
    store
        .create(&example::net(), &example::initial_counts(), 0)
        .unwrap();
}

/// The initial counts of an instance of the effects net: one token in `START`.
const COUNTS: [usize; 9] = [1, 0, 0, 0, 0, 0, 0, 0, 0];

/// What the model store holds of instance `id` of the effects net after the policy has carried it to its end; every
/// instance starts at 0.
fn model_end(id: InstanceId) -> String {
    let net = effects_net();
    let mut model = ModelStore::new();
    for _ in 0..id {
        model.create(&net, &COUNTS, 0).unwrap();
    }
    while step(&mut model, &net, id).unwrap() {}
    format!(
        "{:?}",
        (
            model.load(&net, id).unwrap(),
            model.journal(id).unwrap(),
            model.outbox(id).unwrap()
        )
    )
}

// CONC-001, STORE-004, FIRE-002, STORE-009, STORE-010: several threads carry instances of the effects net to their
// end through one store thread with group commit, each with a client of its own that reads through a reader; every
// write a client has a reply for is visible to its next read, and every instance ends as in the model store.
#[test]
fn several_threads_run_instances_through_one_store_thread() {
    const WORKERS: usize = 4;
    const EACH: usize = 3;
    let scratch = Scratch::new("several_threads_run_instances_through_one_store_thread");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let thread = StoreThread::spawn(
        store,
        Config {
            max_group: WORKERS,
            ..config(true)
        },
    )
    .unwrap();
    std::thread::scope(|s| {
        for _ in 0..WORKERS {
            let net = Arc::new(effects_net());
            let mut client =
                Client::new(thread.handle(), reader.another().unwrap(), Arc::clone(&net));
            s.spawn(move || {
                for _ in 0..EACH {
                    let id = client.create(&net, &COUNTS, 0).unwrap();
                    while step(&mut client, &net, id).unwrap() {}
                }
            });
        }
    });
    let ended = thread.join();
    assert!(ended.error.is_none());
    eprintln!("{:?}", ended.stats);
    let net = effects_net();
    let mut store = ended.store;
    let ids = store.instances().unwrap();
    assert_eq!(
        ids,
        (1..=(WORKERS * EACH) as InstanceId).collect::<Vec<_>>()
    );
    for id in ids {
        let stored = format!(
            "{:?}",
            (
                store.load(&net, id).unwrap(),
                store.journal(id).unwrap(),
                store.outbox(id).unwrap()
            )
        );
        assert_eq!(stored, model_end(id), "instance {id}");
    }
}

// Once the thread has stopped after a commit error, the client of the tests refuses reads as well as writes, as the
// store itself does.
#[test]
fn a_client_stops_with_its_store_thread() {
    let scratch = Scratch::new("a_client_stops_with_its_store_thread");
    let mut store = Faulty::new(SqliteStore::open(&scratch.db(), Profile::Dev).unwrap());
    let reader = store.inner().reader().unwrap();
    store.fail_after(
        1,
        Fault {
            kind: fault::Kind::Sync,
            durability: Durability::Durable,
        },
    );
    let thread = StoreThread::spawn(store, config(true)).unwrap();
    let net = Arc::new(example::net());
    let mut client = Client::new(thread.handle(), reader, Arc::clone(&net));
    assert_eq!(
        client.create(&net, &example::initial_counts(), 0).unwrap(),
        1
    );
    assert_eq!(client.instances().unwrap(), vec![1]);
    assert!(matches!(
        client.create(&net, &example::initial_counts(), 0),
        Err(StoreError::Stopped)
    ));
    assert!(matches!(client.instances(), Err(StoreError::Stopped)));
    assert!(matches!(client.load(&net, 1), Err(StoreError::Stopped)));
    assert!(thread.join().error.is_some());
}

// CONC-001, STORE-003: two firings of one instance computed on the same version, in one group: the second sees the
// first and is stale, as it would be in a transaction after it.
#[test]
fn a_firing_in_a_group_sees_the_firing_before_it() {
    let scratch = Scratch::new("a_firing_in_a_group_sees_the_firing_before_it");
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let net = Arc::new(example::net());
    store.create(&net, &example::initial_counts(), 0).unwrap();
    let marking = store.load(&net, 1).unwrap().marking;
    let (transition, binding) = statur_store::driver::choose(&net, &marking).unwrap();
    let fire = Write::Fire {
        net: Arc::clone(&net),
        schema: Arc::new(statur_store::DataSchema::default()),
        id: 1,
        fire: statur_store::FireArgs {
            version: 0,
            transition,
            binding,
            effects: vec![],
            writes: statur_store::Writes::new(),
        },
    };
    let (hold, held, release) = hold_first();
    let thread = StoreThread::spawn(Gate::new(store, hold), config(true)).unwrap();
    let handle = thread.handle();
    let (replies, arrived) = mpsc::channel();
    for k in 0..3 {
        let replies = replies.clone();
        let write = if k == 0 { create(&net) } else { fire.clone() };
        handle
            .send(write, move |r| replies.send((k, r)).unwrap())
            .unwrap();
        if k == 0 {
            held.recv().unwrap();
        }
    }
    drop(replies);
    release.send(()).unwrap();
    let ended = thread.join();
    assert_eq!(ended.stats.largest, 2, "the firings were not in one group");
    let replies: Vec<_> = arrived.iter().collect();
    assert_eq!(replies.len(), 3);
    assert!(matches!(&replies[1].1, Ok(Reply::Fired(c)) if c.version == 1));
    assert!(matches!(
        replies[2].1,
        Err(StoreError::Stale {
            expected: 0,
            actual: 1
        })
    ));
}

// A panic in the store thread ends it like a commit error: no reply, and the handles report it.
#[test]
fn a_panic_of_the_store_thread_stops_it() {
    let scratch = Scratch::new("a_panic_of_the_store_thread_stops_it");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let hook = |phase, _| {
        if phase == Phase::Before {
            panic!("injected panic");
        }
    };
    let thread = StoreThread::spawn(Gate::new(store, hook), config(true)).unwrap();
    let handle = thread.handle();
    let net = Arc::new(example::net());
    assert!(matches!(
        handle.call(create(&net)),
        Err(StoreError::Stopped)
    ));
    assert!(handle.failed());
    let joined = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| thread.join()));
    assert!(joined.is_err());
}
