//! Messages from outside and withdraw in the shell (STORE-012, EXEC-006, FIRE-012, CONC-009, TIME-001): on the
//! event-based gateway of `common::gateway`, in the state machine driven step by step over the model store, where a
//! test orders the race between a timer token and the firing that withdraws it, and in the engine over the embedded
//! store with a test clock.

mod common;

use common::*;
use getriebe_shell::effects;
use getriebe_shell::engine::{Config, Delivery, Embedding, Engine, Rejection, Start};
use getriebe_shell::handler::Handlers;
use getriebe_shell::machine::{self, Command, Event, Notice};
use getriebe_shell::{TestClock, outbox, timers};
use getriebe_store::driver;
use getriebe_store::{
    Bundle, Data, DataError, EntryState, InstanceId, ModelStore, OutboxId, Outcome, ProcessId,
    Profile, Record, SqliteStore, Store, StoreError, Value,
};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

/// The harness on the gateway, with its message place.
fn harness() -> Harness {
    let mut h = Harness::start(
        ModelStore::new(),
        gateway(),
        gateway_description(),
        machine::Config::default(),
    );
    h.inbox = gateway_inbox();
    h
}

/// The timer entry that `open` requests.
fn timer_of(id: InstanceId) -> OutboxId {
    entry_at(id, 1)
}

/// Whether `command` asks for a timer token.
fn is_timer_token(command: &Command) -> bool {
    matches!(
        command,
        Command::Outbox(outbox::Command::Timers(timers::Command::Answer(_)))
    )
}

/// Carries out every pending command but the timer tokens, also those that follow from them, until none is left.
fn run_all_but_timer_tokens(h: &mut Harness) {
    while let Some(index) = h.pending.iter().position(|c| !is_timer_token(c)) {
        h.step_at(index);
    }
}

/// An instance of the gateway after `open`, at the deadline of its timer: the timer service has asked for the token,
/// and the command waits.
fn at_the_deadline(h: &mut Harness) -> InstanceId {
    let id = h.create(&[1, 0, 0, 0, 0]);
    h.run(100);
    assert_eq!(h.fired(), vec![(id, G_OPEN, 1)]);
    h.set_time(G_DURATION);
    assert_eq!(h.pending_answers(), vec![timer_of(id)]);
    id
}

/// The transitions that fired in instance `id`, in order.
fn transitions(h: &Harness, id: InstanceId) -> Vec<usize> {
    h.fired()
        .into_iter()
        .filter(|(i, _, _)| *i == id)
        .map(|(_, t, _)| t)
        .collect()
}

/// The timer tokens in the journal of `id`.
fn timer_records(store: &mut ModelStore, id: InstanceId) -> usize {
    store
        .journal(id)
        .unwrap()
        .iter()
        .filter(|r| matches!(r, Record::Inbox { .. }))
        .count()
}

// FIRE-012, STORE-010, TIME-001, TIME-002, CONC-009: the race between a timer token and the firing that withdraws its
// timer, with the withdraw first. The timer service has asked for the token at the deadline, but before it commits, a
// message wakes the instance, and `pay` commits and closes the timer entry. The machine drops the entry from the timer
// service, the token is refused as closed, and the refusal is not told; the instance completes without a timer token.
#[test]
fn a_withdraw_that_commits_first_closes_the_timer_before_its_token() {
    let mut h = harness();
    let id = at_the_deadline(&mut h);
    h.message(id, paid("m1", G_DURATION, 3)).unwrap();
    run_all_but_timer_tokens(&mut h);
    assert_eq!(transitions(&h, id), vec![G_OPEN, G_PAY, G_END]);
    assert_eq!(h.completed(), vec![id]);
    // The timer service passes over the withdrawn entry: it waits for nothing and holds no token under way.
    assert_eq!(h.machine.outbox().timers.waiting().count(), 0);
    assert_eq!(h.machine.outbox().timers.answering().count(), 0);
    let outbox = h.store.outbox(id).unwrap();
    assert_eq!(
        outbox[0].state,
        EntryState::Closed(Outcome::Withdrawn),
        "{outbox:?}"
    );
    // The token the service asked for before the withdraw is refused, and the refusal is not told.
    assert!(h.step());
    assert!(!h.step());
    assert!(
        !h.notices
            .iter()
            .any(|n| matches!(n, Notice::AnswerRefused { .. })),
        "{:?}",
        h.notices
    );
    assert_eq!(timer_records(&mut h.store, id), 0);
    driver::check(&mut h.store, id).unwrap();
}

// FIRE-012, NET-010, STORE-010, CONC-011, CONC-009: the same race with the timer token first. The token commits and
// closes its entry as `fired`; then both `pay` (with the message) and `late` (with the token) are enabled, and the
// cyclic choice after `open` takes `pay`. Its reset removes the timer token that came first and closes nothing, since
// the entry is closed already; the instance completes without a token left.
#[test]
fn a_timer_token_that_commits_first_closes_its_entry_before_the_withdraw() {
    let mut h = harness();
    let id = at_the_deadline(&mut h);
    h.message(id, paid("m1", G_DURATION, 3)).unwrap();
    let index = h.pending.iter().position(is_timer_token).unwrap();
    h.step_at(index);
    h.run(100);
    let fired = transitions(&h, id);
    assert_eq!(fired, vec![G_OPEN, G_PAY, G_END]);
    assert_eq!(h.completed(), vec![id]);
    assert_eq!(timer_records(&mut h.store, id), 1);
    let outbox = h.store.outbox(id).unwrap();
    assert_eq!(outbox[0].state, EntryState::Closed(Outcome::Fired));
    assert!(h.store.load(id).unwrap().marking.token_slice().is_empty());
    driver::check(&mut h.store, id).unwrap();
}

// STORE-003, CONC-002, FIRE-012: a firing of `pay` prepared before the timer token commits fails the version check
// after it, is not reported as refused, and is computed again on the new version.
#[test]
fn a_withdraw_prepared_before_the_timer_token_is_computed_again() {
    let mut h = harness();
    let id = at_the_deadline(&mut h);
    h.message(id, paid("m1", G_DURATION, 3)).unwrap();
    // The read of the instance; it prepares the firing of `pay`.
    let read = h.pending.iter().position(|c| !is_timer_token(c)).unwrap();
    h.step_at(read);
    assert!(
        h.pending
            .iter()
            .any(|c| matches!(c, Command::Fire { fire, .. } if fire.transition == G_PAY))
    );
    // The timer token commits first.
    let token = h.pending.iter().position(is_timer_token).unwrap();
    h.step_at(token);
    h.run(100);
    assert!(
        !h.notices
            .iter()
            .any(|n| matches!(n, Notice::Refused { .. })),
        "{:?}",
        h.notices
    );
    assert_eq!(transitions(&h, id).len(), 3);
    assert_eq!(h.completed(), vec![id]);
    driver::check(&mut h.store, id).unwrap();
}

// EXEC-006, STORE-012: while a message waits, the next one of its name is refused, and so is a duplicate; once `pay`
// has consumed it and the instance has completed, every new message is refused.
#[test]
fn a_waiting_message_keeps_the_next_one_out_until_it_is_consumed() {
    let mut h = harness();
    let id = h.create(&[1, 0, 0, 0, 0]);
    h.run(100);
    h.message(id, paid("m1", 1, 1)).unwrap();
    assert!(matches!(
        h.message(id, paid("m2", 1, 2)),
        Err(StoreError::MessageWaiting(_))
    ));
    assert!(matches!(
        h.message(id, paid("m1", 1, 1)),
        Err(StoreError::Duplicate(_))
    ));
    h.run(100);
    assert_eq!(h.completed(), vec![id]);
    assert!(matches!(
        h.message(id, paid("m2", 2, 2)),
        Err(StoreError::Completed(_))
    ));
    driver::check(&mut h.store, id).unwrap();
}

/// Deploys the gateway with `counts` into `store`.
fn deploy_gateway<S: Store + ?Sized>(store: &mut S, counts: &[usize]) -> ProcessId {
    let bundle = Bundle::of(vec![gateway_process(counts)]);
    store.deploy(&bundle).unwrap().processes[0].id
}

/// An engine on the gateway over a SQLite store, with a test clock and no periodic scan, so that only the hints of
/// messages, tokens and creations wake instances. Returns the engine, its notices and the process versions with two
/// start tokens (two gateway tokens and two timers) and with a token left in the timer place and no gateway.
fn engine(
    scratch: &Scratch,
    clock: &TestClock,
) -> (Engine<SqliteStore>, Receiver<Notice>, ProcessId, ProcessId) {
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let two = deploy_gateway(&mut store, &[2, 0, 0, 0, 0]);
    let stuck = deploy_gateway(&mut store, &[0, 0, 1, 0, 0]);
    let reader = store.reader().unwrap();
    let (tx, rx) = mpsc::channel();
    let config = Config {
        scan_interval: None,
        ..Config::default()
    };
    let embedding = Embedding {
        handlers: Handlers::new(),
        observer: Box::new(move |n| {
            let _ = tx.send(n);
        }),
    };
    let engine = Engine::start(store, reader, Arc::new(clock.clone()), config, embedding).unwrap();
    (engine, rx, two, stuck)
}

// STORE-012, EXEC-006, DATA-007, CONC-009, FIRE-012, TIME-001, TIME-003: `Engine::message` answers accepted,
// already accepted, or rejected with the reason. An accepted message wakes its instance, which fires `pay` without any
// other hint (there is no periodic scan); `pay` withdraws the timer place and so closes both timers of the instance,
// and the timer service passes over them when the clock reaches their deadline: no timer token, no refusal told. A
// message sent again after it got through is already accepted, also once it has been consumed and after the
// completion, which rejects every new message. The token carries the time of the clock.
#[test]
fn the_engine_tells_what_became_of_a_message() {
    let scratch = Scratch::new("the_engine_tells_what_became_of_a_message");
    let clock = TestClock::new(1_000);
    let (engine, notices, two, stuck) = engine(&scratch, &clock);
    let id = engine.create(Start::Version(two), Data::new()).unwrap();
    engine.wait_idle().unwrap();
    clock.set(1_010);
    let amount = |v| {
        [("amount".to_string(), Value::Int(v))]
            .into_iter()
            .collect()
    };
    let Ok(Delivery::Accepted(accepted)) = engine.message(id, G_NAME, "m1", amount(3)) else {
        panic!("not accepted");
    };
    assert_eq!((accepted.token.place, accepted.token.time), (G_PAID, 1_010));
    engine.wait_idle().unwrap();
    let message = |name: &str, m: &str, values: Data| engine.message(id, name, m, values).unwrap();
    assert_eq!(message(G_NAME, "m1", amount(3)), Delivery::AlreadyAccepted);
    assert_eq!(
        message("other", "m2", amount(3)),
        Delivery::Rejected(Rejection::NoMessagePlace)
    );
    let wrong = [("amount".to_string(), Value::Bool(true))]
        .into_iter()
        .collect();
    assert_eq!(
        message(G_NAME, "m2", wrong),
        Delivery::Rejected(Rejection::Data(DataError::WrongType("amount".to_string())))
    );
    assert_eq!(
        engine.message(id + 7, G_NAME, "m2", amount(1)).unwrap(),
        Delivery::Rejected(Rejection::UnknownInstance)
    );
    // The second gateway token takes the next message; then the instance completes.
    assert!(matches!(
        message(G_NAME, "m2", amount(4)),
        Delivery::Accepted(_)
    ));
    engine.wait_idle().unwrap();
    assert_eq!(
        message(G_NAME, "m3", amount(5)),
        Delivery::Rejected(Rejection::Complete)
    );
    assert_eq!(message(G_NAME, "m1", amount(3)), Delivery::AlreadyAccepted);

    // A message waits where no gateway takes it, and keeps the next one out.
    let other = engine.create(Start::Version(stuck), Data::new()).unwrap();
    engine.wait_idle().unwrap();
    assert!(matches!(
        engine.message(other, G_NAME, "m1", amount(1)).unwrap(),
        Delivery::Accepted(_)
    ));
    assert_eq!(
        engine.message(other, G_NAME, "m2", amount(1)).unwrap(),
        Delivery::Rejected(Rejection::Waiting)
    );

    // The deadline of the withdrawn timers passes.
    clock.set(1_000 + 10 * G_DURATION);
    engine.wait_idle().unwrap();
    let mut store = engine.stop().store;
    let notices: Vec<Notice> = notices.try_iter().collect();
    assert!(
        notices
            .iter()
            .any(|n| matches!(n, Notice::Completed(i) if *i == id)),
        "{notices:?}"
    );
    assert!(
        !notices
            .iter()
            .any(|n| matches!(n, Notice::AnswerRefused { .. })),
        "{notices:?}"
    );
    let outbox = store.outbox(id).unwrap();
    assert_eq!(outbox.len(), 2);
    assert!(
        outbox
            .iter()
            .all(|e| e.state == EntryState::Closed(Outcome::Withdrawn)),
        "{outbox:?}"
    );
    assert!(
        !store
            .journal(id)
            .unwrap()
            .iter()
            .any(|r| matches!(r, Record::Inbox { .. }))
    );
    driver::check(&mut store, id).unwrap();
    driver::check(&mut store, other).unwrap();
}

/// Places and transitions of [`interrupted`].
const I_START: usize = 0;
const I_BUSY: usize = 1;
const I_RESULT: usize = 2;
const I_FAILURE: usize = 3;
const I_STOP: usize = 4;
const I_DONE: usize = 5;
const I_INTERRUPT: usize = 1;

/// A task that a message interrupts: `begin` (0) takes the start token and requests an effect; `interrupt` (1) takes
/// the busy token and a message `stop` and withdraws the effect's result and failure places; `replied` (2) and
/// `failed` (3) take the busy token with the result or the failure; `end` (4) takes the done token.
fn interrupted() -> (getriebe_core::net::Net, getriebe_store::driver::Description) {
    use getriebe_core::net::{Net, Request, Transition};
    let t = |pre: &[(usize, usize)], post: &[(usize, usize)], requests, withdraw| Transition {
        withdraw,
        ..transition(6, pre, post, requests)
    };
    let net = Net::new(
        6,
        vec![I_RESULT, I_FAILURE, I_STOP],
        vec![
            t(
                &[(I_START, 1)],
                &[(I_BUSY, 1)],
                vec![Request::Effect {
                    result: I_RESULT,
                    failure: I_FAILURE,
                }],
                vec![],
            ),
            t(
                &[(I_BUSY, 1), (I_STOP, 1)],
                &[(I_DONE, 1)],
                vec![],
                vec![I_RESULT, I_FAILURE],
            ),
            t(
                &[(I_BUSY, 1), (I_RESULT, 1)],
                &[(I_DONE, 1)],
                vec![],
                vec![],
            ),
            t(
                &[(I_BUSY, 1), (I_FAILURE, 1)],
                &[(I_DONE, 1)],
                vec![],
                vec![],
            ),
            t(&[(I_DONE, 1)], &[], vec![], vec![]),
        ],
    )
    .unwrap();
    (net, effect_description(2, 1_000))
}

/// The harness on [`interrupted`], with `stop` as its message place.
fn interrupted_harness() -> Harness {
    let (net, description) = interrupted();
    let mut h = Harness::start(
        ModelStore::new(),
        net,
        description,
        machine::Config::default(),
    );
    h.inbox = std::collections::BTreeMap::from([(
        I_STOP,
        getriebe_store::InboxKind::Message {
            name: "stop".to_string(),
            writes: Default::default(),
        },
    )]);
    h
}

/// The message `stop`.
fn stop() -> getriebe_store::Message {
    getriebe_store::Message {
        name: "stop".to_string(),
        id: "s".to_string(),
        time: 0,
        values: Data::new(),
    }
}

// CONC-010, FIRE-012, STORE-009: a firing that withdraws an effect closes its entry, and the effect worker lets go of
// it. A lease that was under way is refused as closed and no attempt is handed out; the refusal is not told.
#[test]
fn a_withdrawn_effect_gets_no_attempt_after_the_closing() {
    let mut h = interrupted_harness();
    let id = h.create(&[1, 0, 0, 0, 0, 0]);
    while h.step() {}
    // The lease of the first attempt waits; the message interrupts the task first.
    assert_eq!(h.effects.len(), 1);
    h.message(id, stop()).unwrap();
    while h.step() {}
    assert!(transitions(&h, id).contains(&I_INTERRUPT));
    assert_eq!(h.machine.outbox().effects.open().count(), 0);
    h.run(100);
    assert!(h.calls.is_empty(), "{:?}", h.calls);
    assert!(
        !h.effect_notices()
            .iter()
            .any(|n| matches!(n, getriebe_shell::effects::Notice::Refused { .. })),
        "{:?}",
        h.notices
    );
    assert_eq!(h.completed(), vec![id]);
    let outbox = h.store.outbox(id).unwrap();
    assert_eq!(outbox[0].state, EntryState::Closed(Outcome::Withdrawn));
    driver::check(&mut h.store, id).unwrap();
}

// CONC-010, FIRE-012, STORE-010: an attempt handed out before the withdraw is not recalled; its report comes after the
// closing and is dropped, and the store keeps no result.
#[test]
fn the_report_of_an_attempt_handed_out_before_the_withdraw_is_dropped() {
    let mut h = interrupted_harness();
    let id = h.create(&[1, 0, 0, 0, 0, 0]);
    h.run(100);
    assert_eq!(h.calls.len(), 1);
    let (entry, attempt) = (h.calls[0].entry, h.calls[0].attempt);
    h.message(id, stop()).unwrap();
    h.run(100);
    assert_eq!(h.completed(), vec![id]);
    h.report(
        entry,
        attempt,
        getriebe_shell::effects::Report::Result(Data::new()),
    );
    h.run(100);
    assert!(
        h.effect_notices().iter().any(|n| matches!(
            n,
            getriebe_shell::effects::Notice::Dropped { entry: e, .. } if *e == entry
        )),
        "{:?}",
        h.notices
    );
    assert_eq!(h.calls.len(), 1, "no further attempt");
    assert!(
        !h.store
            .journal(id)
            .unwrap()
            .iter()
            .any(|r| matches!(r, Record::Inbox { .. }))
    );
    driver::check(&mut h.store, id).unwrap();
}

/// The lease of the first attempt of the effect that `interrupted` requests, which waits as a write of the effect
/// worker, committed in the store without the reply reaching the machine: the machine takes the reply later. Returns
/// the entry, the attempt and the reply.
fn lease_without_reply(h: &mut Harness) -> effects::Event {
    let Some(effects::Command::Lease { entry, attempt }) = h.effects.pop_front() else {
        panic!("no lease waits");
    };
    let result = h.store.lease(entry, attempt, h.now);
    effects::Event::Leased {
        entry,
        result,
        now: h.now,
    }
}

/// The instance of `interrupted` with its effect requested and the lease of its first attempt waiting.
fn requested(h: &mut Harness) -> InstanceId {
    let id = h.create(&[1, 0, 0, 0, 0, 0]);
    while h.step() {}
    assert_eq!(h.effects.len(), 1);
    id
}

/// The cancel (`interrupt` after the message `stop`) up to its commit: the store has committed it, and the reply to
/// the machine is the event returned.
fn cancel_without_reply(h: &mut Harness, id: InstanceId) -> Event {
    h.message(id, stop()).unwrap();
    loop {
        let index = h
            .pending
            .iter()
            .position(|c| matches!(c, Command::Fire { .. }))
            .or_else(|| {
                h.pending
                    .iter()
                    .position(|c| matches!(c, Command::Read { .. }))
            })
            .expect("the cancel is under way");
        if matches!(h.pending[index], Command::Fire { .. }) {
            let command = h.pending.remove(index).unwrap();
            return h.outcome(&command);
        }
        h.step_at(index);
    }
}

// CONC-010, FIRE-012, STORE-009: the lease of the attempt commits, and the cancel commits and is seen by the machine
// before it takes the reply to the lease: the attempt is handed out to nobody, and the reply is no refusal. Between the
// closing and the reply there is no hand-out.
#[test]
fn no_attempt_is_handed_out_after_the_machine_has_seen_the_cancel() {
    let mut h = interrupted_harness();
    let id = requested(&mut h);
    let leased = lease_without_reply(&mut h);
    let fired = cancel_without_reply(&mut h, id);
    h.event(fired);
    assert_eq!(h.machine.outbox().effects.open().count(), 0);
    h.event(Event::Effects(leased));
    h.run(100);
    assert!(h.calls.is_empty(), "{:?}", h.calls);
    assert!(
        !h.effect_notices().iter().any(|n| matches!(
            n,
            effects::Notice::HandedOut { .. } | effects::Notice::Refused { .. }
        )),
        "{:?}",
        h.notices
    );
    assert_eq!(h.completed(), vec![id]);
    let outbox = h.store.outbox(id).unwrap();
    assert_eq!(outbox[0].state, EntryState::Closed(Outcome::Withdrawn));
    assert!(
        matches!(&outbox[0].kind, getriebe_store::EntryKind::Effect(e) if e.attempt == 1),
        "the one lease before the cancel: {outbox:?}"
    );
    driver::check(&mut h.store, id).unwrap();
}

// CONC-010, FIRE-012, STORE-010: the lease commits, the machine takes its reply and hands the attempt out, and only
// then does it learn that the cancel has committed in between: the handler gets one call for a closed entry, which the
// shell cannot recall. Its result is rejected by the store, the rejection is not told, and no further attempt follows,
// not even when the lease runs out.
#[test]
fn the_stale_hand_out_between_lease_and_cancel_is_rejected() {
    let mut h = interrupted_harness();
    let id = requested(&mut h);
    let leased = lease_without_reply(&mut h);
    let fired = cancel_without_reply(&mut h, id);
    // The machine takes the reply to the lease first.
    h.event(Event::Effects(leased));
    assert_eq!(h.calls.len(), 1, "the attempt goes to the handler once");
    let (entry, attempt) = (h.calls[0].entry, h.calls[0].attempt);
    // The handler answers at once; the write is refused, since the entry is closed.
    h.report(entry, attempt, effects::Report::Result(Data::new()));
    assert!(h.step_effect());
    h.event(fired);
    h.run(100);
    assert_eq!(h.completed(), vec![id]);
    assert!(
        !h.effect_notices().iter().any(|n| matches!(
            n,
            effects::Notice::Accepted { .. } | effects::Notice::Refused { .. }
        )),
        "{:?}",
        h.notices
    );
    assert!(
        !h.store
            .journal(id)
            .unwrap()
            .iter()
            .any(|r| matches!(r, Record::Inbox { .. }))
    );
    // The lease runs out; nothing follows.
    h.set_time(10_000);
    h.run(100);
    assert_eq!(h.calls.len(), 1);
    assert!(
        !h.effect_notices()
            .iter()
            .any(|n| matches!(n, effects::Notice::Expired { .. })),
        "{:?}",
        h.notices
    );
    let outbox = h.store.outbox(id).unwrap();
    assert_eq!(outbox[0].state, EntryState::Closed(Outcome::Withdrawn));
    driver::check(&mut h.store, id).unwrap();
}

// CONC-010, FIRE-012: after the cancel the expiry of the lease of an attempt that was handed out earlier starts no
// next attempt and writes no failure token.
#[test]
fn no_attempt_follows_the_lease_of_a_cancelled_entry() {
    let mut h = interrupted_harness();
    let id = h.create(&[1, 0, 0, 0, 0, 0]);
    h.run(100);
    assert_eq!(h.calls.len(), 1);
    h.message(id, stop()).unwrap();
    h.run(100);
    assert_eq!(h.completed(), vec![id]);
    h.set_time(10_000);
    h.run(100);
    assert_eq!(h.calls.len(), 1, "no second attempt");
    assert!(h.effects.is_empty());
    let journal = h.store.journal(id).unwrap();
    assert!(!journal.iter().any(|r| matches!(r, Record::Inbox { .. })));
    driver::check(&mut h.store, id).unwrap();
}

// FIRE-005, FIRE-006, FIRE-012, CONC-010: a crash after the cancel has committed and before the machine hears of it.
// The closing is durable: the restart finds no open entry, so it watches no lease and hands out nothing; the report of
// the handler that was running is dropped.
#[test]
fn a_crash_after_the_cancel_commits_leaves_nothing_to_carry_out() {
    let mut h = interrupted_harness();
    let id = h.create(&[1, 0, 0, 0, 0, 0]);
    h.run(100);
    let (entry, attempt) = (h.calls[0].entry, h.calls[0].attempt);
    let _lost = cancel_without_reply(&mut h, id);
    h.restart();
    assert_eq!(h.machine.outbox().effects.open().count(), 0);
    h.run(100);
    assert_eq!(h.calls.len(), 1, "no attempt after the restart");
    assert_eq!(h.completed(), vec![id]);
    h.report(entry, attempt, effects::Report::Result(Data::new()));
    h.set_time(10_000);
    h.run(100);
    assert!(
        h.effect_notices().iter().any(|n| matches!(
            n,
            effects::Notice::Dropped { entry: e, .. } if *e == entry
        )),
        "{:?}",
        h.notices
    );
    assert_eq!(h.calls.len(), 1);
    let outbox = h.store.outbox(id).unwrap();
    assert_eq!(outbox[0].state, EntryState::Closed(Outcome::Withdrawn));
    driver::check(&mut h.store, id).unwrap();
}

// FIRE-005, FIRE-006, FIRE-012, CONC-009, CONC-010: a crash after the lease and before the cancel commits. The
// restart finds the entry open with its attempt, watches the lease and hands nothing out again; the message is still
// in the inbox, so the cancel fires after the restart, and the lease that runs out afterwards changes nothing. This
// holds whether the attempt had reached its handler before the crash or not.
#[test]
fn a_crash_before_the_cancel_commits_lets_it_fire_after_the_restart() {
    for handed_out in [true, false] {
        let mut h = interrupted_harness();
        let id = requested(&mut h);
        let leased = lease_without_reply(&mut h);
        if handed_out {
            h.event(Event::Effects(leased));
            assert_eq!(h.calls.len(), 1);
        }
        // The message commits; the cancel does not.
        h.store.message(id, &stop()).unwrap();
        h.restart();
        assert_eq!(h.machine.outbox().effects.open().count(), 1);
        h.run(100);
        assert_eq!(h.completed(), vec![id]);
        assert_eq!(h.machine.outbox().effects.open().count(), 0);
        assert_eq!(
            h.calls.len(),
            usize::from(handed_out),
            "nothing is handed out again"
        );
        h.set_time(10_000);
        h.run(100);
        assert_eq!(h.calls.len(), usize::from(handed_out));
        assert!(
            !h.effect_notices()
                .iter()
                .any(|n| matches!(n, effects::Notice::Expired { .. })),
            "{:?}",
            h.notices
        );
        let outbox = h.store.outbox(id).unwrap();
        assert_eq!(outbox[0].state, EntryState::Closed(Outcome::Withdrawn));
        driver::check(&mut h.store, id).unwrap();
    }
}

/// The process `interrupted` with its message place, with `counts`.
fn interrupted_process(counts: &[usize]) -> getriebe_store::Process {
    let (net, description) = interrupted();
    let mut process = getriebe_store::Process::from_net("interrupted", &net, counts, description);
    process.inbox.insert(
        I_STOP,
        getriebe_store::InboxKind::Message {
            name: "stop".to_string(),
            writes: Default::default(),
        },
    );
    process
}

// CONC-010, FIRE-012, STORE-010, TIME-001: in the engine, on its threads, with a test clock and a handler that keeps
// its reply. The instance requests its effect, the handler gets the call, then a message cancels the task. The
// instance completes at once, the entry is withdrawn, and the handler's result, reported afterwards, is dropped by the
// effect worker, which no longer holds the entry, and changes nothing; the lease runs out with the clock and no second
// attempt is made.
#[test]
fn a_result_after_the_cancel_changes_nothing_in_the_engine() {
    use getriebe_shell::handler::Fake;
    let scratch = Scratch::new("a_result_after_the_cancel_changes_nothing");
    let clock = TestClock::new(1_000);
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let process = store
        .deploy(&Bundle::of(vec![interrupted_process(&[1, 0, 0, 0, 0, 0])]))
        .unwrap()
        .processes[0]
        .id;
    let reader = store.reader().unwrap();
    let (tx, rx) = mpsc::channel();
    let fake = Fake::hanging();
    let embedding = Embedding {
        handlers: Handlers::new().with("work", fake.clone()),
        observer: Box::new(move |n| {
            let _ = tx.send(n);
        }),
    };
    let config = Config {
        scan_interval: None,
        ..Config::default()
    };
    let engine = Engine::start(store, reader, Arc::new(clock.clone()), config, embedding).unwrap();
    let id = engine.create(Start::Version(process), Data::new()).unwrap();
    let calls = fake.wait_calls(1, std::time::Duration::from_secs(10));
    assert_eq!(calls.len(), 1);
    clock.set(1_100);
    let Ok(Delivery::Accepted(_)) = engine.message(id, "stop", "s1", Data::new()) else {
        panic!("not accepted");
    };
    engine.wait_idle().unwrap();
    // The handler answers late. `wait_idle` does not wait for handlers: wait for the notice that the report is dropped.
    calls[0].1.result(Data::new());
    let mut notices: Vec<Notice> = Vec::new();
    while !notices.iter().any(|n| {
        matches!(n, Notice::Effect(effects::Notice::Dropped { entry, .. }) if *entry == calls[0].0.entry)
    }) {
        notices.push(rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the report is dropped"));
    }
    clock.set(1_000 + 10_000);
    engine.wait_idle().unwrap();
    assert_eq!(fake.calls().len(), 1, "no second attempt");
    let mut store = engine.stop().store;
    notices.extend(rx.try_iter());
    assert!(
        notices
            .iter()
            .any(|n| matches!(n, Notice::Completed(i) if *i == id)),
        "{notices:?}"
    );
    let outbox = store.outbox(id).unwrap();
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].state, EntryState::Closed(Outcome::Withdrawn));
    assert!(!store.journal(id).unwrap().iter().any(|r| matches!(
        r,
        Record::Inbox {
            place: I_RESULT,
            ..
        }
    )));
    driver::check(&mut store, id).unwrap();
}
