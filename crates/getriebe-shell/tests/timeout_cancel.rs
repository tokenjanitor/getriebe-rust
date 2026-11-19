//! Main example 2, timeout and cancel: the acceptance test of milestone 5 (`docs/roadmap.md`), on the engine. The file
//! `examples/main/timeout-cancel.getriebe` is compiled and deployed on the engine over the embedded store, with fake
//! handlers, a test clock and payments from outside. The claim: when the deadline expires before the payment arrives,
//! the payment part of the order is cancelled as a whole (the payment request, the reminder timer and the wait for the
//! payment, whichever is open), no token and no open entry is left, and the order ends as cancelled; a payment that
//! arrives after the cancel is taken by nothing and rejected once the order is complete. When the payment arrives
//! first, the deadline timer is taken back. Either outcome of the race is allowed; as a rule the earlier event wins.
//! Every run ends with `driver::check`, which replays the journal through the reference stepper and checks every firing
//! against the stored description. The crash points around the cancel are in `timeout_cancel_crash.rs`, the model check
//! in `crates/getriebe-check/tests/cancel.rs`.

mod common;
mod example;

use example::{Example, accepted, answers, input};
use getriebe_shell::Clock;
use getriebe_shell::effects::Notice as EffectNotice;
use getriebe_shell::engine::{Delivery, Rejection};
use getriebe_shell::handler::{Behaviour, Fake, Handlers};
use getriebe_shell::machine::Notice;
use getriebe_store::{
    Answer, Data, EntryKind, EntryState, InstanceId, Message, OutboxEntry, Outcome, Store,
    StoreError, Value,
};

const SOURCE: &str = include_str!("../../../examples/main/timeout-cancel.getriebe");
const PROCESS: &str = "order_payment_deadline";

/// An hour in milliseconds.
const HOUR: u64 = 60 * 60 * 1000;
/// A day in milliseconds.
const DAY: u64 = 24 * 60 * 60 * 1000;
/// The deadline of the payment, 14 days after the order is placed at time 0.
const DEADLINE: u64 = 14 * DAY;
/// The time between two reminders.
const REMINDER: u64 = 3 * DAY;
/// The total of the order, the input of the payment request.
const TOTAL: i64 = 4200;

/// The fake handlers of the three effects of the order.
struct Fakes {
    payment: Fake,
    reminder: Fake,
    cancellation: Fake,
}

impl Fakes {
    /// Handlers that answer at once.
    fn quick() -> Fakes {
        Fakes {
            payment: answers(Data::new()),
            reminder: answers(Data::new()),
            cancellation: answers(Data::new()),
        }
    }

    fn handlers(&self) -> Handlers {
        Handlers::new()
            .with("payment", self.payment.clone())
            .with("reminder", self.reminder.clone())
            .with("cancellation", self.cancellation.clone())
    }
}

/// A fake handler that answers its first `n - 1` calls at once and holds back every later one.
fn holding(n: usize) -> Fake {
    let mut calls = 0;
    Fake::new(move |_| {
        calls += 1;
        if calls >= n {
            Behaviour::Hang
        } else {
            Behaviour::Result(Data::new())
        }
    })
}

/// Deploys the order process with `fakes` and places one order at time 0; returns once the order waits for the
/// payment or for a held attempt.
fn place(name: &str, fakes: &Fakes) -> (Example, InstanceId) {
    let mut ex = Example::start(
        name,
        &[("main/timeout-cancel.getriebe", SOURCE)],
        fakes.handlers(),
    );
    let id = ex.create(PROCESS, &[("total", Value::Int(TOTAL))]);
    (ex, id)
}

fn pay(ex: &Example, id: InstanceId, message: &str) -> Delivery {
    ex.engine
        .message(id, "payment", message, Data::new())
        .unwrap()
}

/// The entries of instance `id` whose timer is due at `deadline`.
fn timers_at(ex: &mut Example, id: InstanceId, deadline: u64) -> Vec<OutboxEntry> {
    ex.outbox(id)
        .into_iter()
        .filter(|e| matches!(e.kind, EntryKind::Timer { deadline: d, .. } if d == deadline))
        .collect()
}

/// The state of the one timer entry of instance `id` that is due at `deadline`.
fn timer_at(ex: &mut Example, id: InstanceId, deadline: u64) -> EntryState {
    let entries = timers_at(ex, id, deadline);
    assert_eq!(entries.len(), 1, "{:?}", ex.outbox(id));
    entries[0].state
}

/// The states of the effect entries of instance `id` with handler `handler`, in order.
fn effects_of(ex: &mut Example, id: InstanceId, handler: &str) -> Vec<EntryState> {
    ex.outbox(id)
        .into_iter()
        .filter(|e| matches!(&e.kind, EntryKind::Effect(f) if f.handler == handler))
        .map(|e| e.state)
        .collect()
}

/// Lets the reminder timers that are due before `until` expire, one after the other, and returns how many did.
fn remind_until(ex: &mut Example, id: InstanceId, until: u64) -> usize {
    let mut reminders = 0;
    loop {
        let next = ex.open_timers(id)[0];
        if next >= until {
            return reminders;
        }
        ex.clock.set(next);
        ex.settle(&[]);
        reminders += 1;
    }
}

/// The last `n` transitions that instance `id` fired.
fn last_fired(ex: &mut Example, id: InstanceId, n: usize) -> Vec<String> {
    let fired = ex.fired(id);
    fired[fired.len().saturating_sub(n)..].to_vec()
}

const CANCELLED: [&str; 4] = ["expired", "abandon.start", "abandon.done", "dropped"];
const PAID: [&str; 3] = ["paid", "pe", "shipped"];

// TRANS-018, TRANS-005, NET-010, FIRE-012, EXEC-004, EXEC-007, STORE-012: the deadline expires while the order waits
// for the payment. Until then a reminder goes out every three days (four of them); at 14 days one firing cancels the
// sub-process: it takes the token at the event-based gateway and closes the open reminder timer as `withdrawn`. The
// order goes on with the cancellation and ends as cancelled, with no token and no open entry left. A payment after
// that is rejected because the order is complete.
#[test]
fn the_deadline_cancels_the_payment_while_the_order_waits() {
    let fakes = Fakes::quick();
    let (mut ex, id) = place("the_deadline_cancels_the_wait", &fakes);
    ex.settle(&[]);
    let calls = fakes.payment.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(input(&calls[0].0, "total"), Some(Value::Int(TOTAL)));
    assert_eq!(ex.open_timers(id), [REMINDER, DEADLINE]);
    assert_eq!(remind_until(&mut ex, id, DEADLINE), 4);
    assert_eq!(fakes.reminder.calls().len(), 4);
    // the order waits at the gateway, the next reminder would come a day after the deadline
    assert_eq!(ex.places(id), ["pay.active", "wait.waiting"]);
    assert_eq!(ex.open_timers(id), [DEADLINE, 5 * REMINDER]);
    ex.clock.set(DEADLINE);
    ex.settle(&[]);
    assert!(ex.assert_ended(id).is_empty());
    assert_eq!(last_fired(&mut ex, id, 4), CANCELLED);
    assert_eq!(
        timer_at(&mut ex, id, DEADLINE),
        EntryState::Closed(Outcome::Fired)
    );
    assert_eq!(
        timer_at(&mut ex, id, 5 * REMINDER),
        EntryState::Closed(Outcome::Withdrawn)
    );
    assert_eq!(fakes.cancellation.calls().len(), 1);
    assert_eq!(fakes.reminder.calls().len(), 4);
    assert_eq!(
        pay(&ex, id, "pay-1"),
        Delivery::Rejected(Rejection::Complete)
    );
    ex.finish(&[id]);
}

/// Places an order whose effect `handler` is held on its `n`-th call, lets `reminders` reminder timers expire, by
/// which that call is with its handler, then lets the lease of the held attempt expire a moment before the deadline,
/// so that its second attempt is handed out too, and lets the deadline expire. The cancel closes the entry; both
/// attempts then report and are dropped, no attempt follows after the lease of the second has expired, an answer that
/// reaches the store is rejected, and the order ends as cancelled.
fn cancel_with_open_effect(name: &str, handler: &str, n: usize, reminders: usize) {
    let held = holding(n);
    let mut fakes = Fakes::quick();
    match handler {
        "payment" => fakes.payment = held.clone(),
        "reminder" => fakes.reminder = held.clone(),
        other => unreachable!("{other}"),
    }
    let (mut ex, id) = place(name, &fakes);
    for k in 0..=reminders {
        if k > 0 {
            let next = ex.open_timers(id)[0];
            ex.clock.set(next);
        }
        if k == reminders {
            ex.settle(&[(&held, n)]);
        } else {
            ex.settle(&[]);
        }
    }
    // the lease of the held attempt (one minute) expires before the deadline: the next attempt is handed out
    assert_eq!(ex.open_timers(id), [DEADLINE]);
    ex.clock.set(DEADLINE - 1);
    ex.settle(&[(&held, n + 1)]);
    assert_eq!(
        effects_of(&mut ex, id, handler).last(),
        Some(&EntryState::Open)
    );
    ex.clock.set(DEADLINE);
    ex.settle(&[(&held, n + 1)]);
    assert_eq!(
        effects_of(&mut ex, id, handler).last(),
        Some(&EntryState::Closed(Outcome::Withdrawn))
    );
    // both attempts report after the cancel; the effect worker no longer holds the entry and drops the reports
    let mut calls = held.calls();
    let (_, second) = calls.remove(n);
    let (_, first) = calls.remove(n - 1);
    first.result(Data::new());
    second.result(Data::new());
    ex.settle(&[]);
    // no attempt follows once the lease of the second has expired (CONC-010)
    ex.clock.set(DEADLINE + 10 * 60 * 1000);
    ex.settle(&[]);
    assert_eq!(held.calls().len(), n + 1);
    assert!(ex.assert_ended(id).is_empty());
    assert_eq!(last_fired(&mut ex, id, 4), CANCELLED);
    let done = format!(
        "{}.done",
        if handler == "payment" {
            "charge"
        } else {
            "remind"
        }
    );
    let fired = ex.fired(id);
    assert_eq!(
        fired.iter().filter(|t| **t == done).count(),
        n - 1,
        "{fired:?}"
    );
    let entry = ex
        .outbox(id)
        .into_iter()
        .rfind(|e| matches!(&e.kind, EntryKind::Effect(f) if f.handler == handler))
        .unwrap()
        .id;
    let dropped: Vec<getriebe_store::Attempt> = ex
        .told
        .iter()
        .filter_map(|n| match n {
            Notice::Effect(EffectNotice::Dropped { entry: e, attempt }) if *e == entry => {
                Some(*attempt)
            }
            _ => None,
        })
        .collect();
    assert_eq!(dropped, [1, 2]);
    // an answer that reaches the store is rejected, since the entry is closed (STORE-010)
    let late = Answer::Result {
        attempt: 2,
        time: ex.clock.now(),
        values: Data::new(),
    };
    let answered = ex.engine.answer(entry, late);
    assert!(
        matches!(answered, Err(StoreError::EntryClosed(e)) if e == entry),
        "a late answer to {entry:?}: {answered:?}"
    );
    assert_eq!(fakes.cancellation.calls().len(), 1);
    ex.finish(&[id]);
}

// TRANS-018, NET-010, FIRE-012, STORE-010, CONC-010, CONC-011: the deadline expires while the payment request is with
// its handler. The cancel closes the request as `withdrawn`; the two attempts that were handed out (the second after
// the lease of the first expired) report afterwards, and the effect worker drops their reports; an answer that reaches
// the store is rejected, no attempt follows, and the order ends as cancelled with no payment result in it. The engine
// does not recall an attempt that is under way (FIRE-012).
#[test]
fn the_deadline_withdraws_an_open_payment_request() {
    cancel_with_open_effect("the_deadline_withdraws_the_request", "payment", 1, 0);
}

// TRANS-018, NET-010, FIRE-012, STORE-010, CONC-010: the deadline expires while the fourth reminder is with its
// handler; the cancel closes the reminder as `withdrawn`, its late reports are dropped, and an answer that reaches the
// store is rejected.
#[test]
fn the_deadline_withdraws_a_reminder_under_way() {
    cancel_with_open_effect("the_deadline_withdraws_the_reminder", "reminder", 4, 4);
}

// TRANS-018, TRANS-014, FIRE-012, EXEC-007, STORE-012: a payment before the deadline ends the order as paid. The
// catch of the payment takes back the reminder timer, and the end of the sub-process takes back the deadline: both
// entries are closed as `withdrawn`, and when the clock passes the deadline later, nothing happens. A payment after a
// reminder and one a moment before the deadline end alike. A payment after the end is rejected as complete, and the
// same payment sent again is told as accepted before.
#[test]
fn a_payment_before_the_deadline_takes_the_deadline_back() {
    for at in [REMINDER + DAY, DEADLINE - 1] {
        let fakes = Fakes::quick();
        let (mut ex, id) = place("a_payment_before_the_deadline", &fakes);
        ex.settle(&[]);
        let reminders = remind_until(&mut ex, id, at);
        let next = ex
            .open_timers(id)
            .into_iter()
            .find(|&t| t != DEADLINE)
            .unwrap();
        ex.clock.set(at);
        accepted(pay(&ex, id, "pay-1"));
        ex.settle(&[]);
        assert!(ex.assert_ended(id).is_empty(), "payment at {at}");
        assert_eq!(last_fired(&mut ex, id, 3), PAID);
        assert_eq!(
            timer_at(&mut ex, id, DEADLINE),
            EntryState::Closed(Outcome::Withdrawn)
        );
        assert_eq!(
            timer_at(&mut ex, id, next),
            EntryState::Closed(Outcome::Withdrawn)
        );
        ex.clock.set(DEADLINE + DAY);
        ex.settle(&[]);
        assert_eq!(fakes.reminder.calls().len(), reminders);
        assert!(fakes.cancellation.calls().is_empty());
        assert_eq!(
            pay(&ex, id, "pay-2"),
            Delivery::Rejected(Rejection::Complete)
        );
        assert_eq!(pay(&ex, id, "pay-1"), Delivery::AlreadyAccepted);
        ex.finish(&[id]);
    }
}

// TRANS-023, EXEC-007, FIRE-008, STORE-012, TIME-003: a payment after the deadline is too late. While the cancellation
// is under way, the order has not ended: the payment is accepted into its place, which the cancel does not touch, but
// no catch takes it any more. It stays there, which does not keep the order from completing; it is the only token left.
// Once the order is complete, a payment is rejected.
#[test]
fn a_payment_after_the_deadline_is_too_late() {
    let mut fakes = Fakes::quick();
    let cancellation = Fake::hanging();
    fakes.cancellation = cancellation.clone();
    let (mut ex, id) = place("a_payment_after_the_deadline", &fakes);
    ex.settle(&[]);
    remind_until(&mut ex, id, DEADLINE);
    ex.clock.set(DEADLINE);
    ex.settle(&[(&cancellation, 1)]);
    ex.clock.set(DEADLINE + 1);
    accepted(pay(&ex, id, "pay-1"));
    ex.settle(&[(&cancellation, 1)]);
    assert_eq!(ex.left(id), (1, vec!["payment".to_string()]));
    // the token of the message carries the time of the clock read for its transaction (TIME-003)
    let times: Vec<u64> = ex
        .load(id)
        .marking
        .token_slice()
        .iter()
        .map(|t| t.time)
        .collect();
    let places = ex.places(id);
    let payment: Vec<(&str, u64)> = places
        .iter()
        .map(String::as_str)
        .zip(times)
        .filter(|(p, _)| p.starts_with("message"))
        .collect();
    assert_eq!(payment, [("message \"payment\"", DEADLINE + 1)]);
    let (_, reply) = cancellation.calls().remove(0);
    reply.result(Data::new());
    ex.settle(&[]);
    assert_eq!(ex.assert_ended(id), ["payment"]);
    assert_eq!(last_fired(&mut ex, id, 4), CANCELLED);
    assert!(!ex.fired(id).iter().any(|t| t == "paid"));
    assert_eq!(ex.load(id).marking.token_slice().len(), 1);
    assert_eq!(
        pay(&ex, id, "pay-2"),
        Delivery::Rejected(Rejection::Complete)
    );
    ex.finish(&[id]);
}

// CONC-011, CONC-003, TRANS-018, FIRE-012: the race of the payment against the deadline. The clock reaches the deadline
// and the payment arrives at the same instant or a millisecond later, without waiting in between; either may win, and
// the order ends as paid or as cancelled. As a rule the payment at the same instant wins (the firing times are equal,
// and the end of the sub-process comes before the cancel in the order of the net), and the payment a millisecond later
// is taken at the gateway and then cancelled with the sub-process, since the deadline is earlier. Either way no token
// outside the message place and no open entry is left, and the loser's requests are taken back: the deadline timer if
// the payment won (its entry, or its token if it has fired already), the reminder timer if the deadline did. A payment
// that comes after the cancel stays in its place, or is rejected if the order is complete by then.
#[test]
fn either_outcome_of_the_race_ends_the_order() {
    for late in [0, 1, 0, 1] {
        let fakes = Fakes::quick();
        let (mut ex, id) = place("the_race_of_payment_and_deadline", &fakes);
        ex.settle(&[]);
        remind_until(&mut ex, id, DEADLINE);
        ex.clock.set(DEADLINE + late);
        let delivery = pay(&ex, id, "pay-1");
        ex.settle(&[]);
        let left = ex.assert_ended(id);
        let fired = ex.fired(id);
        let paid = fired.iter().any(|t| t == "paid");
        match fired.last().map(String::as_str) {
            Some("shipped") => {
                assert!(paid);
                accepted(delivery);
                assert!(left.is_empty());
                assert!(fakes.cancellation.calls().is_empty());
                // the end of the sub-process takes the deadline back: its entry, or the token if it has fired
                let deadline = timer_at(&mut ex, id, DEADLINE);
                assert!(
                    matches!(
                        deadline,
                        EntryState::Closed(Outcome::Withdrawn | Outcome::Fired)
                    ),
                    "{deadline:?}"
                );
            }
            Some("dropped") => {
                assert_eq!(fakes.cancellation.calls().len(), 1);
                assert_eq!(
                    timer_at(&mut ex, id, 5 * REMINDER),
                    EntryState::Closed(Outcome::Withdrawn)
                );
                match delivery {
                    Delivery::Accepted(_) if paid => assert!(left.is_empty()),
                    Delivery::Accepted(_) => assert_eq!(left, ["payment"]),
                    other => assert_eq!(other, Delivery::Rejected(Rejection::Complete)),
                }
            }
            other => panic!("a payment {late} ms after the deadline ended at {other:?}: {fired:?}"),
        }
        ex.finish(&[id]);
    }
}

/// Places an order, lets it wait after the fourth reminder, and stops the engine. While no engine runs, the payment
/// arrives with the time `paid` and the deadline expires (its timer token carries the deadline, TIME-002), both
/// committed to the store, as after a crash before the engine took either. Then a new engine starts at `now`, finds
/// both tokens, and must decide the race. Returns the last transition the order fired.
fn race_while_down(name: &str, paid: u64, now: u64) -> String {
    let fakes = Fakes::quick();
    let (mut ex, id) = place(name, &fakes);
    ex.settle(&[]);
    remind_until(&mut ex, id, DEADLINE);
    let deadline = timers_at(&mut ex, id, DEADLINE)[0].id;
    let mut ex = ex.restart(now, fakes.handlers(), |store| {
        let payment = Message {
            name: "payment".to_string(),
            id: "pay-1".to_string(),
            time: paid,
            values: Data::new(),
        };
        store.message(id, &payment).unwrap();
        store.answer(deadline, Answer::Timer).unwrap();
    });
    ex.settle(&[]);
    assert!(ex.assert_ended(id).is_empty());
    let last = ex.fired(id).last().unwrap().clone();
    ex.finish(&[id]);
    last
}

// CONC-004, CONC-011, NET-008, TIME-002: as a rule the earlier event wins. When the engine finds the payment
// and the deadline both waiting, as after a time in which no engine ran, the default scheduler decides by their times:
// a payment from before the deadline ends the order as paid, one from after it as cancelled. The catch of the payment
// and the cancel do not compete for a token (the cancel resets the gateway), but the end of the sub-process and the
// cancel compete for its active token, and the firing time of the end is that of the payment.
#[test]
fn the_earlier_event_wins_when_both_wait() {
    // the engine starts before the next reminder would be due, a day after the deadline
    let before = race_while_down("the_earlier_payment_wins", DEADLINE - DAY, DEADLINE + HOUR);
    assert_eq!(before, "shipped");
    let after = race_while_down(
        "the_earlier_deadline_wins",
        DEADLINE + HOUR,
        DEADLINE + 2 * HOUR,
    );
    assert_eq!(after, "dropped");
}
