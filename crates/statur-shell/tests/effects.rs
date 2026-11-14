//! Tests of the effect worker: the state machine driven step by step over the model store, with the harness's clock,
//! along the scenarios of the protocol model (`models/quint/scenarios.qnt`): the happy path, a crash between the commit
//! and the hand-out, a crash between the lease and the hand-out, a zombie handler, a duplicate report and exhausted
//! attempts. A test that follows a scenario or catches a mutation of the model (`models/quint/mutations.txt`) names it.

mod common;

use common::*;
use statur_shell::effects::{self, Call, Effects, Notice, Report};
use statur_shell::machine::{self, Event};
use statur_store::driver;
use statur_store::{
    Effect, EntryKind, EntryState, ModelStore, OutboxEntry, OutboxId, Outcome, Record, Store,
    StoreError, Value,
};

fn config() -> machine::Config {
    machine::Config {
        workers: 1,
        turn: 8,
        ..machine::Config::default()
    }
}

/// A harness over the waiting net with an effect of `limit` attempts and leases of `lease` ms, and one instance that
/// has fired the request: its effect entry is open and the lease of its first attempt waits to be written.
fn requested(limit: u32, lease: u64) -> (Harness, OutboxId) {
    let mut h = Harness::start(
        ModelStore::new(),
        waiting(),
        effect_description(limit, lease),
        config(),
    );
    let id = h.create(&waiting_counts());
    while h.step() {}
    let entry = waiting_entry(id);
    assert!(
        matches!(
            h.effects.front(),
            Some(effects::Command::Lease { entry: e, attempt: 0 }) if *e == entry
        ),
        "{:?}",
        h.effects
    );
    (h, entry)
}

/// The stored entry `entry`.
fn stored(h: &mut Harness, entry: OutboxId) -> OutboxEntry {
    h.store
        .outbox(entry.instance)
        .unwrap()
        .into_iter()
        .find(|e| e.id == entry)
        .unwrap()
}

fn effect_of(e: &OutboxEntry) -> &Effect {
    match &e.kind {
        EntryKind::Effect(effect) => effect,
        other => panic!("{other:?}"),
    }
}

/// The attempts handed out for `entry`, in order.
fn attempts(h: &Harness, entry: OutboxId) -> Vec<u32> {
    h.calls
        .iter()
        .filter(|c| c.entry == entry)
        .map(|c| c.attempt)
        .collect()
}

fn order() -> effects::Inputs {
    [("order".to_string(), Some(Value::Text("o-1".to_string())))].into()
}

/// The inbox records of the journal of `id`: (place, entry).
fn inbox_records(h: &mut Harness, id: u64) -> Vec<(usize, OutboxId)> {
    h.store
        .journal(id)
        .unwrap()
        .into_iter()
        .filter_map(|r| match r {
            Record::Inbox { place, answers, .. } => Some((place, answers)),
            _ => None,
        })
        .collect()
}

fn dropped(h: &Harness) -> usize {
    h.effect_notices()
        .iter()
        .filter(|n| matches!(n, Notice::Dropped { .. }))
        .count()
}

// FIRE-003, CONC-010, FIRE-010, FIRE-011, CONC-009, FIRE-008, TIME-001 (happy path; dispatch_before_commit,
// dispatch_before_lease): the effect worker sees the entry only after the commit of its firing, hands the attempt out
// only after its lease has committed, with the effect id and the copy of the inputs, and writes the reported result
// into the result place and the instance data; the instance then consumes the result and completes. The machine gets
// the time only through events (the reply to the lease carries it), and the expiry follows from the time of the lease.
#[test]
fn an_attempt_is_handed_out_after_its_lease_and_its_result_returns() {
    let mut h = Harness::start(
        ModelStore::new(),
        waiting(),
        effect_description(3, 100),
        config(),
    );
    let id = h.create(&waiting_counts());
    let entry = waiting_entry(id);
    h.step(); // read: fire the request
    assert!(matches!(
        h.pending.front(),
        Some(machine::Command::Fire { .. })
    ));
    assert!(
        h.effects.is_empty() && h.calls.is_empty(),
        "before the commit"
    );
    h.step(); // commit
    assert_eq!(effect_of(&stored(&mut h, entry)).attempt, 0);
    assert!(h.calls.is_empty(), "no hand-out before the lease");
    while h.step() {}
    assert!(h.calls.is_empty(), "no hand-out before the lease");

    h.now = 10;
    assert!(h.step_effect()); // the lease commits
    let lease = effect_of(&stored(&mut h, entry)).clone();
    assert_eq!((lease.attempt, lease.expiry), (1, Some(110)));
    assert_eq!(
        h.calls,
        vec![Call {
            entry,
            attempt: 1,
            handler: "work".to_string(),
            inputs: order(),
            expiry: 110,
        }]
    );
    assert!(h.machine.is_idle(), "a watched lease keeps nothing busy");

    h.now = 20;
    h.report(entry, 1, Report::Result(receipt("r-1")));
    h.run(100);
    assert!(h.machine.is_idle());
    assert_eq!(
        stored(&mut h, entry).state,
        EntryState::Closed(Outcome::Result)
    );
    assert_eq!(inbox_records(&mut h, id), vec![(W_RESULT, entry)]);
    let instance = driver::check(&mut h.store, &h.net, &h.description, id).unwrap();
    assert_eq!(
        instance.data.get("receipt"),
        Some(&Value::Text("r-1".into()))
    );
    assert_eq!(h.completed(), vec![id]);
    assert!(h.machine.outbox().effects.open().next().is_none());
    assert!(h.effect_notices().iter().any(|n| matches!(
        n,
        Notice::Accepted { entry: e, attempt: 1 } if *e == entry
    )));
}

// FIRE-006, CONC-009 (crash between commit and dispatch): a crash after the commit of the firing and before the lease
// loses nothing: the scan at start finds the open entry without an attempt, and the effect worker leases it and hands
// it out.
#[test]
fn a_crash_between_the_commit_and_the_lease_loses_no_effect() {
    let (mut h, entry) = requested(3, 100);
    h.restart();
    assert!(h.calls.is_empty());
    h.run(100);
    assert_eq!(attempts(&h, entry), vec![1]);
    assert_eq!(h.calls[0].inputs, order());
    h.report(entry, 1, Report::Result(receipt("r-1")));
    h.run(100);
    assert_eq!(h.completed(), vec![entry.instance]);
}

// FIRE-006, CONC-008, CONC-009 (crash after the lease, before the dispatch; restart_skips_leased): a crash after the
// lease has committed and before the attempt reached its handler: the scan at start finds the leased entry, which the
// effect worker watches without handing the attempt out again (it may have reached a handler). When the lease
// expires, the next attempt goes out with the same effect id and the same inputs.
#[test]
fn a_crash_between_the_lease_and_the_hand_out_reissues_after_the_expiry() {
    let (mut h, entry) = requested(3, 100);
    // The lease commits; the crash comes before its reply reaches the machine.
    let Some(effects::Command::Lease { attempt: 0, .. }) = h.effects.pop_front() else {
        panic!()
    };
    h.store.lease(entry, 0, h.now).unwrap();
    h.restart();
    h.run(100);
    assert!(
        h.calls.is_empty(),
        "the leased attempt is not handed out again"
    );
    assert!(h.effects.is_empty());
    assert_eq!(
        h.machine.outbox().effects.wake_at(),
        Some(101),
        "the lease is watched"
    );
    h.set_time(100);
    assert!(h.effects.is_empty(), "the lease has not expired yet");
    h.set_time(101);
    h.run(100);
    assert_eq!(attempts(&h, entry), vec![2]);
    assert_eq!(h.calls[0].inputs, order());
    assert_eq!(h.calls[0].expiry, 201);
    h.report(entry, 2, Report::Result(receipt("r-2")));
    h.run(100);
    assert_eq!(h.completed(), vec![entry.instance]);
}

// FIRE-007, CONC-008, FIRE-010 (zombie worker; accept_stale_result, new_id_on_retry): an attempt that hangs past its
// lease is re-issued with the same effect id and the same inputs; when the hanging handler reports at last, its report
// is dropped, and the store is not even asked. The result of the current attempt is accepted.
#[test]
fn a_zombie_handler_cannot_answer_for_a_later_attempt() {
    let (mut h, entry) = requested(3, 100);
    h.run(100);
    let first = h.calls[0].clone();
    h.set_time(101);
    h.run(100);
    assert_eq!(attempts(&h, entry), vec![1, 2]);
    let second = h.calls[1].clone();
    assert_eq!(
        (second.entry, &second.inputs, &second.handler),
        (first.entry, &first.inputs, &first.handler)
    );
    assert!(h.effect_notices().iter().any(|n| matches!(
        n,
        Notice::Expired { entry: e, attempt: 1 } if *e == entry
    )));

    h.report(entry, 1, Report::Result(receipt("zombie")));
    assert!(h.effects.is_empty(), "the stale report goes nowhere");
    assert_eq!(dropped(&h), 1);
    assert_eq!(stored(&mut h, entry).state, EntryState::Open);
    h.report(entry, 1, Report::Error("zombie".into()));
    assert!(h.effects.is_empty(), "nor does a stale error");

    h.report(entry, 2, Report::Result(receipt("r-2")));
    h.run(100);
    let instance = driver::check(&mut h.store, &h.net, &h.description, entry.instance).unwrap();
    assert_eq!(
        instance.data.get("receipt"),
        Some(&Value::Text("r-2".into()))
    );
    assert_eq!(
        inbox_records(&mut h, entry.instance),
        vec![(W_RESULT, entry)]
    );
    assert_eq!(h.completed(), vec![entry.instance]);
}

// FIRE-007 (duplicate report; accept_duplicate_result): a handler that reports twice gets one result token: the
// second report, while the first is being written and after it was accepted, is dropped.
#[test]
fn a_second_report_is_dropped() {
    let (mut h, entry) = requested(3, 100);
    h.run(100);
    h.report(entry, 1, Report::Result(receipt("r-1")));
    h.report(entry, 1, Report::Result(receipt("again")));
    assert_eq!(h.effects.len(), 1, "one result is written");
    assert_eq!(dropped(&h), 1);
    h.run(100);
    h.report(entry, 1, Report::Result(receipt("late")));
    assert!(h.effects.is_empty());
    assert_eq!(dropped(&h), 2);
    let instance = driver::check(&mut h.store, &h.net, &h.description, entry.instance).unwrap();
    assert_eq!(
        instance.data.get("receipt"),
        Some(&Value::Text("r-1".into()))
    );
    assert_eq!(
        inbox_records(&mut h, entry.instance),
        vec![(W_RESULT, entry)]
    );
}

// CONC-008, FIRE-011, FIRE-007 (retries exhausted; unbounded_retry): every attempt hangs; after the lease of the last
// attempt has expired, the failure token enters the failure place, and no further attempt is leased. The instance
// consumes the failure and completes.
#[test]
fn after_the_last_attempt_the_failure_token_enters() {
    let (mut h, entry) = requested(2, 100);
    h.run(100);
    h.set_time(101);
    h.run(100);
    assert_eq!(attempts(&h, entry), vec![1, 2]);
    h.set_time(201);
    assert!(h.effects.is_empty(), "the second lease runs until 201");
    h.set_time(202);
    assert!(
        matches!(
            h.effects.front(),
            Some(effects::Command::Fail { attempt: 2, .. })
        ),
        "{:?}",
        h.effects
    );
    h.run(100);
    assert_eq!(attempts(&h, entry), vec![1, 2], "no third attempt");
    assert_eq!(
        stored(&mut h, entry).state,
        EntryState::Closed(Outcome::Failed)
    );
    assert_eq!(
        inbox_records(&mut h, entry.instance),
        vec![(W_FAILURE, entry)]
    );
    driver::check(&mut h.store, &h.net, &h.description, entry.instance).unwrap();
    let last = h.fired().last().map(|&(_, t, _)| t);
    assert_eq!(last, Some(3), "the failure is consumed");
    assert_eq!(h.completed(), vec![entry.instance]);
    assert!(h.effect_notices().iter().any(|n| matches!(
        n,
        Notice::Failed { entry: e, attempt: 2 } if *e == entry
    )));
    // A late report of the last attempt changes nothing.
    h.report(entry, 2, Report::Result(receipt("late")));
    assert!(h.effects.is_empty());
}

// CONC-008: a handler that reports an error ends its attempt at once, as if its lease had expired: the next attempt
// is leased without waiting, and after the last one the failure token is written.
#[test]
fn a_handler_error_ends_its_attempt_early() {
    let (mut h, entry) = requested(2, 100);
    h.run(100);
    h.report(entry, 1, Report::Error("refused".into()));
    h.run(100);
    assert_eq!(attempts(&h, entry), vec![1, 2]);
    assert_eq!(h.now, 0, "without waiting for the expiry");
    h.report(entry, 2, Report::Error("refused".into()));
    h.run(100);
    assert_eq!(
        stored(&mut h, entry).state,
        EntryState::Closed(Outcome::Failed)
    );
    assert_eq!(h.completed(), vec![entry.instance]);
    let failed = h
        .effect_notices()
        .iter()
        .filter(|n| matches!(n, Notice::HandlerFailed { .. }))
        .count();
    assert_eq!(failed, 2);
}

// CONC-010: an attempt that is not the last is handed out only while at least the margin of its lease is left; a reply
// to a lease that comes too late lets the lease expire unused, and the next attempt goes out.
#[test]
fn an_attempt_is_not_handed_out_late_in_its_lease() {
    for (at, handed) in [(50, true), (51, false)] {
        let (mut h, entry) = requested(2, 100);
        let Some(effects::Command::Lease { attempt: 0, .. }) = h.effects.pop_front() else {
            panic!()
        };
        // The lease commits at 0 and expires at 100; its reply reaches the machine at `at`.
        let result = h.store.lease(entry, 0, 0);
        h.now = at;
        h.event(Event::Effects(effects::Event::Leased {
            entry,
            result,
            now: at,
        }));
        assert_eq!(!h.calls.is_empty(), handed, "reply at {at}");
        if handed {
            continue;
        }
        assert!(h.effect_notices().iter().any(|n| matches!(
            n,
            Notice::HeldBack { entry: e, attempt: 1 } if *e == entry
        )));
        h.set_time(101);
        h.run(100);
        assert_eq!(attempts(&h, entry), vec![2]);
        assert_eq!(h.calls[0].expiry, 201);
    }
}

/// Writes the lease that waits at the front of `h.effects` at `written`, and lets its reply reach the machine at `at`.
fn lease_replied_at(h: &mut Harness, entry: OutboxId, written: u64, at: u64) {
    let Some(effects::Command::Lease { entry: e, attempt }) = h.effects.pop_front() else {
        panic!("{:?}", h.effects)
    };
    assert_eq!(e, entry);
    let result = h.store.lease(entry, attempt, written);
    h.now = at;
    h.event(Event::Effects(effects::Event::Leased {
        entry,
        result,
        now: at,
    }));
}

// FIRE-006, CONC-010 (hold_back_last): a machine thread that lags behind by more than the margin at every attempt
// holds back every attempt but the last. The last attempt is handed out however little of its lease is left, even
// none, so the effect is executed at least once before the failure token enters.
#[test]
fn the_last_attempt_is_handed_out_however_late() {
    for late in [152, 250] {
        let (mut h, entry) = requested(2, 100);
        lease_replied_at(&mut h, entry, 0, 51);
        assert!(h.calls.is_empty(), "the first attempt is held back");
        h.set_time(101);
        // The second lease commits at 101 and expires at 201; its reply reaches the machine at `late`.
        lease_replied_at(&mut h, entry, 101, late);
        assert_eq!(attempts(&h, entry), vec![2], "reply at {late}");
        assert_eq!(h.calls[0].expiry, 201);
        let held: Vec<u32> = h
            .effect_notices()
            .iter()
            .filter_map(|n| match n {
                Notice::HeldBack { attempt, .. } => Some(*attempt),
                _ => None,
            })
            .collect();
        assert_eq!(held, vec![1], "reply at {late}");
        h.set_time(late.max(202));
        h.run(100);
        assert_eq!(
            stored(&mut h, entry).state,
            EntryState::Closed(Outcome::Failed)
        );
        assert_eq!(attempts(&h, entry), vec![2], "no third attempt");
        assert_eq!(h.completed(), vec![entry.instance]);
    }
}

// FIRE-011, DATA-002: a result whose values fail the check is dropped like that of a stale attempt: nothing changes,
// the lease runs on and expires, and the next attempt goes out.
#[test]
fn a_refused_result_is_dropped_and_the_lease_runs_on() {
    let (mut h, entry) = requested(2, 100);
    h.run(100);
    let wrong = statur_store::Data::from([("receipt".to_string(), Value::Int(7))]);
    h.report(entry, 1, Report::Result(wrong));
    h.run(100);
    assert!(h.effect_notices().iter().any(|n| matches!(
        n,
        Notice::Refused {
            error: StoreError::Data(_),
            ..
        }
    )));
    assert_eq!(stored(&mut h, entry).state, EntryState::Open);
    assert_eq!(h.machine.outbox().effects.wake_at(), Some(101));
    h.set_time(101);
    h.run(100);
    assert_eq!(attempts(&h, entry), vec![1, 2]);
    h.report(entry, 2, Report::Result(receipt("r-2")));
    h.run(100);
    assert_eq!(h.completed(), vec![entry.instance]);
}

// FIRE-006, CONC-009: an entry that reaches the effect worker twice (from the scan at start and from the commit of its
// firing) is leased once; an entry with an attempt is watched, not leased.
#[test]
fn an_entry_admitted_twice_is_leased_once() {
    let id = waiting_entry(1);
    let effect = Effect {
        handler: "work".to_string(),
        result_place: W_RESULT,
        failure_place: W_FAILURE,
        attempt_limit: 2,
        lease_duration: 100,
        attempt: 0,
        expiry: None,
        inputs: order(),
        results: ["receipt".to_string()].into(),
    };
    let mut effects = Effects::new(effects::Config::default());
    let first = effects.admit(id, effect.clone());
    assert!(matches!(
        first.as_slice(),
        [effects::Command::Lease { attempt: 0, .. }]
    ));
    assert!(effects.admit(id, effect.clone()).is_empty());
    assert!(!effects.is_quiet(), "the lease is under way");

    let leased = Effect {
        attempt: 1,
        expiry: Some(40),
        ..effect
    };
    let other = OutboxId { index: 1, ..id };
    assert!(effects.admit(other, leased).is_empty());
    assert_eq!(effects.wake_at(), Some(41));
}

// After a shutdown the effect worker starts nothing: a lease that commits is not handed out, reports are dropped and
// expired leases are not renewed. The machine finishes once its writes are done.
#[test]
fn a_shutdown_starts_no_effect_work() {
    let (mut h, entry) = requested(2, 100);
    h.event(Event::Shutdown);
    assert!(!h.machine.is_finished(), "the lease is under way");
    h.run(100);
    assert!(h.calls.is_empty());
    assert!(h.machine.is_finished());
    h.report(entry, 1, Report::Result(receipt("r-1")));
    h.set_time(1000);
    assert!(h.effects.is_empty());
    assert_eq!(stored(&mut h, entry).state, EntryState::Open);
}

// CONC-010: a lease is written only while a handler slot is free, so an attempt never waits for a
// thread with its lease running. While the one slot is held by a handler call that has not returned, the other entry
// waits without a lease, and an expired attempt waits for its next lease; both take their turn in order once the
// call returns.
#[test]
fn a_lease_waits_for_a_free_handler() {
    let mut h = Harness::start(
        ModelStore::new(),
        waiting(),
        effect_description(3, 100),
        machine::Config {
            effects: effects::Config {
                handlers: 1,
                ..effects::Config::default()
            },
            ..config()
        },
    );
    h.hold = true;
    let a = waiting_entry(h.create(&waiting_counts()));
    let b = waiting_entry(h.create(&waiting_counts()));
    h.run(100);
    assert_eq!(attempts(&h, a), vec![1]);
    assert!(attempts(&h, b).is_empty());
    assert_eq!(effect_of(&stored(&mut h, b)).attempt, 0, "no lease for b");
    // a's lease expires while its handler call has not returned: its next attempt waits behind b.
    h.set_time(101);
    h.run(100);
    assert_eq!(effect_of(&stored(&mut h, a)).attempt, 1);
    assert!(h.machine.is_idle());
    h.returned(a, 1);
    h.run(100);
    assert_eq!(attempts(&h, b), vec![1]);
    assert_eq!(h.calls.last().map(|c| c.expiry), Some(201));
    assert_eq!(attempts(&h, a), vec![1], "a waits for the slot");
    h.returned(b, 1);
    h.run(100);
    assert_eq!(attempts(&h, a), vec![1, 2]);
    h.report(a, 2, Report::Result(receipt("a")));
    h.report(b, 1, Report::Result(receipt("b")));
    h.run(100);
    assert_eq!(h.completed().len(), 2);
}
