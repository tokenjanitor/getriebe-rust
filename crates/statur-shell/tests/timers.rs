//! Tests of the timer service and the injected clock: in the state machine, driven step by step over the model store,
//! and in the engine, with a test clock over the embedded store.

mod common;

use common::*;
use statur_core::net::{Net, Timestamp};
use statur_shell::choice::Refused;
use statur_shell::engine::{Config, Embedding, Engine};
use statur_shell::handler::Handlers;
use statur_shell::machine::{self, Command, Event, Last, Machine, Notice, Prepared, Scan};
use statur_shell::{Clock, TestClock, read, timers};
use statur_store::driver::{self, Description};
use statur_store::fault::{Durability, Kind};
use statur_store::{
    Fault, Faulty, GroupStore, InstanceId, ModelStore, Profile, Reader, SqliteStore, Store,
    StoreError,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};

fn plain() -> Description {
    Description::default()
}

fn harness(net: Net) -> Harness {
    Harness::start(ModelStore::new(), net, plain(), machine::Config::default())
}

/// Runs the harness until nothing is pending, telling the timer service the time `now` whenever it waits for a
/// deadline that `now` has reached.
fn settle(h: &mut Harness, now: Timestamp) {
    for _ in 0..10_000 {
        if !h.step() && !h.clock(now) {
            return;
        }
    }
    panic!("the harness does not settle");
}

// TIME-002, FIRE-008: the timer token is not written before the deadline stored in the entry. The service asks to be
// told the time at the deadline, asks for nothing before it, also when it is told an earlier time, and the token
// carries the deadline as its timestamp. The open timer keeps the instance from completing until then.
#[test]
fn no_timer_token_before_the_deadline() {
    let mut h = harness(timed(100));
    let id = h.create_at(&[1, 0], 1_000);
    h.run(100);
    let entry = entry_at(id, 1);
    assert_eq!(h.wake_at, Some(1_100));
    assert!(
        h.machine.is_idle(),
        "a deadline in the future waits outside"
    );
    assert!(
        h.completed().is_empty(),
        "an open timer keeps it from completing"
    );

    assert!(!h.clock(1_099));
    h.event(Event::Timers(timers::Event::Now(1_099)));
    assert!(h.pending_answers().is_empty());
    assert_eq!(h.machine.outbox().timers.next_deadline(), Some(1_100));

    assert!(h.clock(1_100));
    assert_eq!(h.pending_answers(), vec![entry]);
    assert!(!h.machine.is_idle(), "a token under way is not idle");
    h.run(100);
    assert_eq!(
        inbox_records(&mut h.store, id),
        vec![(T_FIRED, 1_100, entry)]
    );
    assert_eq!(h.fired(), vec![(id, 0, 1), (id, 1, 3)]);
    assert_eq!(h.completed(), vec![id]);
    assert!(h.machine.is_idle());
    assert_eq!(h.machine.outbox().timers.waiting().count(), 0);
}

// TIME-002: the token of an entry is asked for once, however often the time is told and however often the entry
// is admitted again while its token is under way; after the entry is closed nothing more is asked.
#[test]
fn a_timer_token_is_written_once() {
    let mut h = harness(timed(100));
    let id = h.create(&[1, 0]);
    h.run(100);
    let entry = entry_at(id, 1);
    h.event(Event::Timers(timers::Event::Now(100)));
    h.event(Event::Timers(timers::Event::Now(500)));
    let open = h.store.open_entries().unwrap();
    h.event(Event::Scanned(Ok(Scan {
        ready: vec![],
        entries: open,
    })));
    h.event(Event::Timers(timers::Event::Now(900)));
    assert_eq!(h.pending_answers(), vec![entry]);
    h.run(100);
    h.event(Event::Timers(timers::Event::Now(1_000)));
    assert!(h.pending_answers().is_empty());
    assert_eq!(inbox_records(&mut h.store, id), vec![(T_FIRED, 100, entry)]);
    assert_eq!(h.completed(), vec![id]);
}

// TIME-002, STORE-010: a timer token that the store finds answered already (here by a write outside the shell) is
// refused and reported; the entry leaves the timer service, no second token is written, and the instance gets no
// hint, since nothing changed.
#[test]
fn an_entry_closed_already_is_not_answered_again() {
    let mut h = harness(timed(100));
    let id = h.create(&[1, 0]);
    h.run(100);
    let entry = entry_at(id, 1);
    let net = Arc::clone(&h.net);
    h.store
        .answer(
            &net,
            &Default::default(),
            entry,
            statur_store::Answer::Timer,
        )
        .unwrap();
    assert!(h.clock(100));
    h.run(100);
    assert_eq!(inbox_records(&mut h.store, id), vec![(T_FIRED, 100, entry)]);
    assert!(matches!(
        h.notices.last(),
        Some(Notice::AnswerRefused { entry: e, error: StoreError::EntryClosed(_) }) if *e == entry
    ));
    assert!(!h.machine.has_hint(id));
    assert!(h.completed().is_empty());
    assert!(h.machine.is_idle());
    assert_eq!(h.machine.outbox().timers.answering().count(), 0);
}

// TIME-002, FIRE-006, CONC-009: after a crash every open timer is taken up again by the scan at start, and its token
// carries the stored deadline, not the time of the restart. A token that committed before the crash is not written
// again.
#[test]
fn open_timers_are_taken_up_after_a_crash() {
    let net = || timed(100);
    // Crash before the deadline: the harness is dropped, the store survives.
    let mut h = harness(net());
    let a = h.create(&[1, 0]);
    let b = h.create(&[1, 0]);
    h.run(100);
    assert_eq!(h.wake_at, Some(100));
    // The token of `b` commits, and the crash comes before the machine learns it.
    assert!(h.clock(100));
    assert_eq!(h.pending_answers(), vec![entry_at(a, 1), entry_at(b, 1)]);
    let mut store = h.store;
    let n = net();
    store
        .answer(
            &n,
            &Default::default(),
            entry_at(b, 1),
            statur_store::Answer::Timer,
        )
        .unwrap();

    let mut h = Harness::start(store, net(), plain(), machine::Config::default());
    let waiting: Vec<_> = h
        .machine
        .outbox()
        .timers
        .waiting()
        .map(|(e, _)| *e)
        .collect();
    assert_eq!(waiting, vec![entry_at(a, 1)]);
    assert_eq!(h.wake_at, Some(100));
    settle(&mut h, 5_000);
    assert_eq!(
        inbox_records(&mut h.store, a),
        vec![(T_FIRED, 100, entry_at(a, 1))]
    );
    assert_eq!(
        inbox_records(&mut h.store, b),
        vec![(T_FIRED, 100, entry_at(b, 1))]
    );
    let mut done = h.completed();
    done.sort();
    assert_eq!(done, vec![a, b]);
    assert!(h.machine.is_idle());
}

// TIME-002, NET-008: the token of each timer of a chain carries its deadline, so the next deadline is counted from
// it. A clock far ahead (the engine was down) fires every link at once, at the times of an uninterrupted run.
#[test]
fn a_chain_of_timers_does_not_drift() {
    let mut h = harness(chain(3, 100));
    let id = h.create_at(&[1, 0, 0, 0], 50);
    settle(&mut h, 10_000);
    assert_eq!(
        inbox_records(&mut h.store, id),
        vec![
            (1, 150, entry_at(id, 1)),
            (2, 250, entry_at(id, 3)),
            (3, 350, entry_at(id, 5)),
        ]
    );
    assert_eq!(h.completed(), vec![id]);
}

// A shutdown starts no new token; a token under way is finished first.
#[test]
fn a_shutdown_writes_no_new_timer_token() {
    let mut h = harness(timed(100));
    let a = h.create_at(&[1, 0], 0);
    let b = h.create_at(&[1, 0], 200);
    h.run(100);
    assert!(h.clock(100));
    assert_eq!(h.pending_answers(), vec![entry_at(a, 1)]);
    h.event(Event::Shutdown);
    assert!(!h.machine.is_finished(), "the token of `a` is under way");
    h.event(Event::Timers(timers::Event::Now(500)));
    assert_eq!(h.pending_answers(), vec![entry_at(a, 1)]);
    h.run(100);
    assert!(h.machine.is_finished());
    assert_eq!(inbox_records(&mut h.store, a).len(), 1);
    assert!(inbox_records(&mut h.store, b).is_empty());
}

// A refused timer token is reported, and the entry is dropped until the engine restarts.
#[test]
fn a_refused_timer_token_is_reported() {
    let mut h = harness(timed(100));
    let id = h.create(&[1, 0]);
    h.run(100);
    let entry = entry_at(id, 1);
    assert!(h.clock(100));
    h.pending.clear();
    h.event(Event::AnswerRefused {
        entry,
        error: StoreError::IdsExhausted,
    });
    assert!(matches!(
        h.notices.last(),
        Some(Notice::AnswerRefused { entry: e, error: StoreError::IdsExhausted }) if *e == entry
    ));
    assert!(h.machine.is_idle());
    assert_eq!(h.machine.outbox().timers.waiting().count(), 0);
    h.event(Event::Timers(timers::Event::Now(1_000)));
    assert!(h.pending_answers().is_empty());
}

/// The type of [`read::prepare`] on a reading connection.
type Prepare = fn(
    &mut Reader,
    &Net,
    &Description,
    InstanceId,
    Last,
    Option<&Refused>,
) -> Result<Prepared, StoreError>;

// TIME-001: the state machine and the functions of the firing workers take no clock parameter: a clock added to any
// of these signatures fails to compile here. (It does not stop code from reading the system time on its own; that is
// left to review.) The net core cannot name the trait at all, because it does not depend on the shell.
#[test]
fn the_firing_path_takes_no_clock() {
    let _start: fn(machine::Config, Scan) -> (Machine, Vec<Command>) = Machine::start;
    let _handle: fn(&mut Machine, Event) -> Vec<Command> = Machine::handle;
    let _prepare: Prepare = read::prepare::<Reader>;
    let _scan: fn(&mut Reader, &Net, &Description, bool) -> Result<Scan, StoreError> =
        read::scan::<Reader>;
}

/// A clock that counts how often it is read.
struct Counting {
    clock: TestClock,
    reads: AtomicUsize,
}

impl Clock for Counting {
    fn now(&self) -> Timestamp {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.clock.now()
    }
}

fn config(workers: usize) -> Config {
    Config {
        machine: machine::Config {
            workers,
            turn: 4,
            ..machine::Config::default()
        },
        scan_interval: None,
        ..Config::default()
    }
}

fn start<S: GroupStore + Send + 'static>(
    store: S,
    reader: Reader,
    net: Net,
    clock: Arc<dyn Clock>,
    config: Config,
) -> (Engine<S>, Receiver<Notice>) {
    let (tx, rx) = mpsc::channel();
    let engine = Engine::start(
        store,
        reader,
        Arc::new(net),
        Arc::new(plain()),
        clock,
        config,
        Embedding {
            handlers: Handlers::new(),
            observer: Box::new(move |n| {
                let _ = tx.send(n);
            }),
        },
    )
    .unwrap();
    (engine, rx)
}

fn completed(notices: &Receiver<Notice>) -> Vec<InstanceId> {
    notices
        .try_iter()
        .filter_map(|n| match n {
            Notice::Completed(id) => Some(id),
            _ => None,
        })
        .collect()
}

// TIME-001, TIME-003: the engine reads the clock once for each instance it creates, and not at all while instances
// fire without a timer.
#[test]
fn firings_do_not_read_the_clock() {
    let scratch = Scratch::new("firings_do_not_read_the_clock");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let clock = Arc::new(Counting {
        clock: TestClock::new(7),
        reads: AtomicUsize::new(0),
    });
    let (engine, notices) = start(store, reader, fork(), clock.clone(), config(4));
    let ids: Vec<InstanceId> = (0..20)
        .map(|k| engine.create(&[k % 5 + 1, 0, 0]).unwrap())
        .collect();
    engine.wait_idle().unwrap();
    assert_eq!(clock.reads.load(Ordering::SeqCst), ids.len());
    let mut store = engine.stop().store;
    assert!(
        notices
            .try_iter()
            .any(|n| matches!(n, Notice::Fired { .. }))
    );
    for id in ids {
        let instance = driver::check(&mut store, &fork(), &plain(), id).unwrap();
        assert!(
            instance.marking.token_slice().iter().all(|t| t.time == 7),
            "TIME-003"
        );
    }
}

// TIME-001, TIME-002, CONC-009: in the engine, the timer token is written when the test clock reaches the deadline,
// not before, and wakes the instance, which then fires and completes.
#[test]
fn the_engine_writes_a_timer_token_at_its_deadline() {
    let scratch = Scratch::new("engine_timer_at_deadline");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let clock = TestClock::new(1_000);
    let (engine, notices) = start(
        store,
        reader,
        timed(250),
        Arc::new(clock.clone()),
        config(2),
    );
    let id = engine.create(&[1, 0]).unwrap();
    engine.wait_idle().unwrap();
    assert!(completed(&notices).is_empty());
    clock.set(1_249);
    engine.wait_idle().unwrap();
    assert_eq!(notices.try_iter().count(), 0, "nothing before the deadline");
    // Only the timer service writes timer tokens: the store knows no clock and would take one now.
    assert!(matches!(
        engine.answer(entry_at(id, 1), statur_store::Answer::Timer),
        Err(StoreError::WrongKind(_))
    ));
    engine.wait_idle().unwrap();
    assert_eq!(notices.try_iter().count(), 0);
    clock.set(1_250);
    engine.wait_idle().unwrap();
    assert_eq!(completed(&notices), vec![id]);
    let mut store = engine.stop().store;
    assert_eq!(
        inbox_records(&mut store, id),
        vec![(T_FIRED, 1_250, entry_at(id, 1))]
    );
    driver::check(&mut store, &timed(250), &plain(), id).unwrap();
}

// TIME-002, NET-008, FIRE-006: a chain of timers in the durable store, with the engine stopped after the first link
// and started again much later. The scan at start takes the open timer up, and every link carries the deadline of an
// uninterrupted run.
#[test]
fn a_chain_of_timers_survives_a_restart_without_drift() {
    let scratch = Scratch::new("chain_survives_restart");
    let clock = TestClock::new(0);
    let id = {
        let store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
        let reader = store.reader().unwrap();
        let (engine, _n) = start(
            store,
            reader,
            chain(3, 100),
            Arc::new(clock.clone()),
            config(2),
        );
        let id = engine.create(&[1, 0, 0, 0]).unwrap();
        clock.set(150);
        engine.wait_idle().unwrap();
        assert!(engine.stop().error.is_none());
        id
    };
    clock.set(100_000);
    let store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
    let reader = store.reader().unwrap();
    let (engine, notices) = start(
        store,
        reader,
        chain(3, 100),
        Arc::new(clock.clone()),
        config(2),
    );
    engine.wait_idle().unwrap();
    assert_eq!(completed(&notices), vec![id]);
    let mut store = engine.stop().store;
    assert_eq!(
        inbox_records(&mut store, id),
        vec![
            (1, 100, entry_at(id, 1)),
            (2, 200, entry_at(id, 3)),
            (3, 300, entry_at(id, 5)),
        ]
    );
    driver::check(&mut store, &chain(3, 100), &plain(), id).unwrap();
}

// TIME-002, STORE-005, FIRE-006: a commit error on the timer token stops the engine. After the restart the token is
// written once: again if the failed commit was lost, not again if it was durable.
#[test]
fn a_store_error_on_a_timer_token_is_recovered_once() {
    for durability in [Durability::Durable, Durability::Lost] {
        let scratch = Scratch::new("timer_store_error");
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let reader = store.reader().unwrap();
        let id = store.create(&timed(100), &[1, 0], 0).unwrap();
        let mut faulty = Faulty::new(store);
        // The firing that requests the timer commits, the timer token fails.
        faulty.fail_after(
            1,
            Fault {
                kind: Kind::Commit,
                durability,
            },
        );
        let clock = TestClock::new(100);
        let (engine, notices) = start(
            faulty,
            reader,
            timed(100),
            Arc::new(clock.clone()),
            config(2),
        );
        assert!(
            matches!(engine.wait_idle(), Err(StoreError::Stopped)),
            "{durability:?}"
        );
        let ended = engine.stop();
        assert!(matches!(ended.error, Some(StoreError::CommitFailed(_))));
        assert!(notices.try_iter().any(|n| matches!(n, Notice::Stopped)));
        drop(ended.store.into_inner());

        let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let reader = store.reader().unwrap();
        clock.set(5_000);
        let (engine, notices) = start(
            store,
            reader,
            timed(100),
            Arc::new(clock.clone()),
            config(2),
        );
        engine.wait_idle().unwrap();
        assert_eq!(completed(&notices), vec![id], "{durability:?}");
        let mut store = engine.stop().store;
        assert_eq!(
            inbox_records(&mut store, id),
            vec![(T_FIRED, 100, entry_at(id, 1))],
            "{durability:?}"
        );
        driver::check(&mut store, &timed(100), &plain(), id).unwrap();
    }
}
