//! Messages from outside and withdraw in the shell (STORE-012, EXEC-006, FIRE-012, CONC-009, TIME-001): on the
//! event-based gateway of `common::gateway`, in the state machine driven step by step over the model store, where a
//! test orders the race between a timer token and the firing that withdraws it, and in the engine over the embedded
//! store with a test clock.

mod common;

use common::*;
use statur_shell::engine::{Config, Delivery, Embedding, Engine, Rejection};
use statur_shell::handler::Handlers;
use statur_shell::machine::{self, Command, Notice};
use statur_shell::{TestClock, outbox, timers};
use statur_store::driver;
use statur_store::{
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

// FIRE-012, STORE-010, CONC-011, CONC-009: the same race with the timer token first. The token commits and closes its
// entry as `fired`; then both `pay` (with the message) and `late` (with the token) are enabled, and the scheduler fires
// one of them. Either way the instance completes and its journal replays; if `late` fired, the message stays in its
// place (FIRE-008).
#[test]
fn a_timer_token_that_commits_first_closes_its_entry_before_the_withdraw() {
    let mut h = harness();
    let id = at_the_deadline(&mut h);
    h.message(id, paid("m1", G_DURATION, 3)).unwrap();
    let index = h.pending.iter().position(is_timer_token).unwrap();
    h.step_at(index);
    h.run(100);
    let fired = transitions(&h, id);
    assert_eq!(fired.len(), 3, "{fired:?}");
    assert!(fired[1] == G_PAY || fired[1] == G_LATE, "{fired:?}");
    assert_eq!(h.completed(), vec![id]);
    assert_eq!(timer_records(&mut h.store, id), 1);
    let outbox = h.store.outbox(id).unwrap();
    assert_eq!(outbox[0].state, EntryState::Closed(Outcome::Fired));
    let left = h.store.load(id).unwrap().marking.token_slice().len();
    assert_eq!(left, usize::from(fired[1] == G_LATE));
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
// has consumed it and the instance has completed, every message is refused.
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
    let engine = Engine::start(
        store,
        reader,
        two,
        Arc::new(clock.clone()),
        config,
        embedding,
    )
    .unwrap();
    (engine, rx, two, stuck)
}

// STORE-012, EXEC-006, DATA-007, CONC-009, FIRE-012, TIME-001, TIME-003, TRANS-007: `Engine::message` answers accepted,
// already accepted, or rejected with the reason. An accepted message wakes its instance, which fires `pay` without any
// other hint (there is no periodic scan); `pay` withdraws the timer place and so closes both timers of the instance,
// and the timer service passes over them when the clock reaches their deadline: no timer token, no refusal told. A
// message sent again after it got through is already accepted, also once it has been consumed; after the completion
// every message is rejected. The token carries the time of the clock.
#[test]
fn the_engine_tells_what_became_of_a_message() {
    let scratch = Scratch::new("the_engine_tells_what_became_of_a_message");
    let clock = TestClock::new(1_000);
    let (engine, notices, two, stuck) = engine(&scratch, &clock);
    let id = engine.create(two, Data::new()).unwrap();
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
    assert_eq!(
        message(G_NAME, "m1", amount(3)),
        Delivery::Rejected(Rejection::Complete)
    );

    // A message waits where no gateway takes it, and keeps the next one out.
    let other = engine.create(stuck, Data::new()).unwrap();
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
fn interrupted() -> (statur_core::net::Net, statur_store::driver::Description) {
    use statur_core::net::{Net, Request, Transition};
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
        statur_store::InboxKind::Message {
            name: "stop".to_string(),
            writes: Default::default(),
        },
    )]);
    h
}

/// The message `stop`.
fn stop() -> statur_store::Message {
    statur_store::Message {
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
            .any(|n| matches!(n, statur_shell::effects::Notice::Refused { .. })),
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
        statur_shell::effects::Report::Result(Data::new()),
    );
    h.run(100);
    assert!(
        h.effect_notices().iter().any(|n| matches!(
            n,
            statur_shell::effects::Notice::Dropped { entry: e, .. } if *e == entry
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
