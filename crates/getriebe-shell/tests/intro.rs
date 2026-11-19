//! The introductory examples under `examples/intro/`, compiled from their files and run on the engine over the
//! embedded store, with fake handlers, a test clock and messages from outside. Each example claims that it ends in
//! every case and leaves no token behind (a message that arrives too late may stay in its place, EXEC-007), except that
//! a task whose effect fails after its last attempt leaves the instance visibly stuck (TRANS-010). Every run ends with
//! `driver::check`, which replays the journal through the reference stepper and checks every firing against the stored
//! description.

mod common;
mod example;

use example::{Example, accepted, answers, data, failing, input};
use getriebe_shell::engine::{Delivery, Rejection};
use getriebe_shell::handler::{Behaviour, Fake, Handlers};
use getriebe_shell::machine::Notice;
use getriebe_store::{Data, EntryKind, EntryState, InstanceId, OutboxEntry, Outcome, Value};

const APPROVAL: &str = include_str!("../../../examples/intro/approval.getriebe");
const PARALLEL: &str = include_str!("../../../examples/intro/parallel.getriebe");
const INVOICING: &str = include_str!("../../../examples/intro/invoicing.getriebe");
const WAITING: &str = include_str!("../../../examples/intro/waiting.getriebe");

/// Seven days in milliseconds, the deadline of `waiting`.
const WEEK: u64 = 7 * 24 * 60 * 60 * 1000;

// ---------------------------------------------------------------------------------------------------------------------
// approval

/// The total below which the fake check approves an order.
const LIMIT: i64 = 1000;

/// Handlers of `approval`: `check` approves an order with a total below [`LIMIT`], `book` does what `book` says,
/// `reject` answers at once.
fn approval_handlers(book: Fake) -> (Handlers, Fake, Fake) {
    let reject = answers(Data::new());
    let check = Fake::new(|call| match input(call, "total") {
        Some(Value::Int(total)) => {
            Behaviour::Result(data(&[("approved", Value::Bool(total < LIMIT))]))
        }
        other => Behaviour::Fail(format!("no total: {other:?}")),
    });
    let handlers = Handlers::new()
        .with("check", check)
        .with("book", book.clone())
        .with("reject", reject.clone());
    (handlers, book, reject)
}

// TRANS-003, TRANS-009, FIRE-008, EXEC-007, FIRE-010, FIRE-011: an approved order is booked, any other is rejected.
// The check gets the total and answers `approved`, the exclusive gateway takes the edge of the answer, and the order
// ends at the end of its branch with no token and no open entry left.
#[test]
fn approval_books_an_approved_order_and_rejects_any_other() {
    for (total, approved) in [(250, true), (5000, false)] {
        let (handlers, book, reject) = approval_handlers(answers(Data::new()));
        let mut ex = Example::start(
            "approval_books_or_rejects",
            &[("approval.getriebe", APPROVAL)],
            handlers,
        );
        let id = ex.create("order_approval", &[("total", Value::Int(total))]);
        ex.settle(&[]);
        assert!(ex.assert_ended(id).is_empty());
        let (taken, end, other) = if approved {
            (&book, "done_ok", &reject)
        } else {
            (&reject, "done_no", &book)
        };
        let calls = taken.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(input(&calls[0].0, "total"), Some(Value::Int(total)));
        assert!(other.calls().is_empty());
        let fired = ex.fired(id);
        assert_eq!(fired.last().map(String::as_str), Some(end), "{fired:?}");
        assert_eq!(ex.load(id).data["approved"], Value::Bool(approved));
        ex.finish(&[id]);
    }
}

// TRANS-010, CONC-008, FIRE-008: a task whose effect fails after its last attempt leaves the order visibly stuck.
// Booking fails three times (the default attempt limit); its failure token stays in the failure place of `book`, which
// no transition takes from, the order does not complete, and the engine lists it as stuck on `book`. An order that
// is rejected meanwhile is not affected: it ends as rejected.
#[test]
fn approval_stays_stuck_on_a_failed_booking() {
    let (handlers, book, _) = approval_handlers(failing());
    let mut ex = Example::start(
        "approval_stuck",
        &[("approval.getriebe", APPROVAL)],
        handlers,
    );
    let id = ex.create("order_approval", &[("total", Value::Int(250))]);
    let other = ex.create("order_approval", &[("total", Value::Int(5000))]);
    ex.settle(&[]);
    assert!(ex.assert_ended(other).is_empty());
    assert_eq!(ex.fired(other).last().map(String::as_str), Some("done_no"));
    assert_eq!(book.calls().len(), 3);
    let instance = ex.load(id);
    assert!(!instance.completed);
    let stuck = ex.engine.stuck().unwrap();
    assert_eq!(stuck.len(), 1, "{stuck:?}");
    assert_eq!((stuck[0].instance, stuck[0].task.as_str()), (id, "book"));
    let failed: Vec<OutboxEntry> = ex
        .outbox(id)
        .into_iter()
        .filter(|e| e.state == EntryState::Closed(Outcome::Failed))
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].id, stuck[0].effect);
    // the busy token and the failure token of `book` stay, nothing else
    assert_eq!(ex.places(id), ["book.busy", "book.failure"]);
    assert!(
        !ex.told
            .iter()
            .any(|n| matches!(n, Notice::Completed(c) if *c == id))
    );
    ex.finish(&[id, other]);
}

// ---------------------------------------------------------------------------------------------------------------------
// parallel

/// Runs `fulfilment` with `pick` answering at once and `box` and `write` held back, and lets the held ones report in
/// `order`. Checks after each report that the join waits until both branches are done.
fn fulfilment_in_order(order: [&str; 2]) {
    let pick = answers(Data::new());
    let boxing = Fake::hanging();
    let write = Fake::hanging();
    let handlers = Handlers::new()
        .with("pick", pick.clone())
        .with("box", boxing.clone())
        .with("write", write.clone());
    let mut ex = Example::start(
        &format!("fulfilment_{}_{}", order[0], order[1]),
        &[
            ("parallel.getriebe", PARALLEL),
            ("invoicing.getriebe", INVOICING),
        ],
        handlers,
    );
    let order_bytes = b"order 17".to_vec();
    let id = ex.create(
        "fulfilment",
        &[("order", Value::Bytes(order_bytes.clone()))],
    );
    // both branches run: `box` (after `pick`) and `write` are with their handlers at the same time
    ex.settle(&[(&boxing, 1), (&write, 1)]);
    assert_eq!(
        input(&pick.calls()[0].0, "order"),
        Some(Value::Bytes(order_bytes.clone()))
    );
    let (write_call, write_reply) = write.calls().remove(0);
    let (box_call, box_reply) = boxing.calls().remove(0);
    assert_eq!(
        input(&box_call, "order"),
        Some(Value::Bytes(order_bytes.clone()))
    );
    // the call copied `order` into the called process, whose variables are named under the call node
    assert_eq!(
        input(&write_call, "invoice.order"),
        Some(Value::Bytes(order_bytes.clone()))
    );
    let invoice = b"invoice 17".to_vec();
    for (n, which) in order.iter().enumerate() {
        match *which {
            "write" => {
                write_reply.result(data(&[("invoice.invoice", Value::Bytes(invoice.clone()))]))
            }
            "box" => box_reply.result(Data::new()),
            other => unreachable!("{other}"),
        }
        match (n, *which) {
            (0, "write") => ex.settle(&[(&boxing, 1)]),
            (0, _) => ex.settle(&[(&write, 1)]),
            _ => ex.settle(&[]),
        }
        let joined = ex.fired(id).iter().any(|t| t == "join");
        assert_eq!(
            joined,
            n == 1,
            "{order:?} after {which}: {:?}",
            ex.fired(id)
        );
    }
    assert!(ex.assert_ended(id).is_empty());
    let instance = ex.load(id);
    // the invoice came back from the call
    assert_eq!(instance.data["invoice"], Value::Bytes(invoice));
    assert_eq!(instance.data["order"], Value::Bytes(order_bytes));
    ex.finish(&[id]);
}

// TRANS-011, TRANS-015, TRANS-016, FIRE-008, EXEC-007: packing and invoicing run in parallel, and the order is ready
// to ship only when both are done, whichever ends first. The call copies the order into the called process and the
// invoice back; no token and no open entry is left.
#[test]
fn fulfilment_joins_both_branches_in_either_order() {
    fulfilment_in_order(["write", "box"]);
    fulfilment_in_order(["box", "write"]);
}

// ---------------------------------------------------------------------------------------------------------------------
// waiting

/// A `remind` handler that counts the reminders up.
fn reminder() -> Fake {
    Fake::new(|call| {
        let Some(Value::Int(n)) = input(call, "reminders") else {
            return Behaviour::Fail(format!("no reminders in {:?}", call.inputs));
        };
        Behaviour::Result(data(&[("reminders", Value::Int(n + 1))]))
    })
}

fn waiting(name: &str, remind: Fake) -> Example {
    Example::start(
        name,
        &[("waiting.getriebe", WAITING)],
        Handlers::new().with("remind", remind),
    )
}

fn pay(ex: &Example, id: InstanceId, message: &str, amount: i64) -> Delivery {
    ex.engine
        .message(
            id,
            "payment",
            message,
            data(&[("amount", Value::Int(amount))]),
        )
        .unwrap()
}

/// The outcomes of the timer entries of instance `id`, in order.
fn timers(ex: &mut Example, id: InstanceId) -> Vec<EntryState> {
    ex.outbox(id)
        .into_iter()
        .filter(|e| matches!(e.kind, EntryKind::Timer { .. }))
        .map(|e| e.state)
        .collect()
}

/// Moves the clock to the deadline of the open timer of `id` and lets the engine settle.
fn deadline(ex: &mut Example, id: InstanceId) {
    let at = ex.open_timer(id);
    ex.clock.set(at);
    ex.settle(&[]);
}

// TRANS-014, FIRE-012, STORE-012, EXEC-006, EXEC-007: a payment before the first deadline ends the instance as paid.
// The catch of the payment withdraws the timer, so its entry is closed as `withdrawn`; when the clock passes the
// deadline later, nothing happens. No reminder is sent, and no token and no open entry is left.
#[test]
fn waiting_ends_as_paid_on_a_payment_before_the_deadline() {
    let remind = reminder();
    let mut ex = waiting("waiting_paid_early", remind.clone());
    let id = ex.create("payment_wait", &[("reminders", Value::Int(0))]);
    ex.settle(&[]);
    assert_eq!(ex.open_timer(id), WEEK);
    ex.clock.set(WEEK / 2);
    accepted(pay(&ex, id, "pay-1", 120));
    ex.settle(&[]);
    assert!(ex.assert_ended(id).is_empty());
    assert_eq!(
        timers(&mut ex, id),
        [EntryState::Closed(Outcome::Withdrawn)]
    );
    ex.clock.set(2 * WEEK);
    ex.settle(&[]);
    assert!(remind.calls().is_empty());
    let instance = ex.load(id);
    assert_eq!(instance.data["amount"], Value::Int(120));
    assert_eq!(instance.data["reminders"], Value::Int(0));
    assert_eq!(ex.fired(id).last().map(String::as_str), Some("ok"));
    ex.finish(&[id]);
}

// TRANS-012, TRANS-013, TRANS-014, FIRE-012, TIME-002: a payment after two reminders. Each deadline sends a reminder
// and the instance waits again, with a new timer seven days after the reminder; the payment then withdraws the third
// timer, and the instance ends as paid.
#[test]
fn waiting_ends_as_paid_on_a_payment_after_reminders() {
    let remind = reminder();
    let mut ex = waiting("waiting_paid_late", remind.clone());
    let id = ex.create("payment_wait", &[("reminders", Value::Int(0))]);
    ex.settle(&[]);
    deadline(&mut ex, id);
    deadline(&mut ex, id);
    assert_eq!(remind.calls().len(), 2);
    assert_eq!(ex.open_timer(id), 3 * WEEK);
    ex.clock.set(2 * WEEK + 1);
    accepted(pay(&ex, id, "pay-1", 120));
    ex.settle(&[]);
    assert!(ex.assert_ended(id).is_empty());
    assert_eq!(
        timers(&mut ex, id),
        [
            EntryState::Closed(Outcome::Fired),
            EntryState::Closed(Outcome::Fired),
            EntryState::Closed(Outcome::Withdrawn)
        ]
    );
    let instance = ex.load(id);
    assert_eq!(instance.data["reminders"], Value::Int(2));
    assert_eq!(instance.data["amount"], Value::Int(120));
    assert_eq!(ex.fired(id).last().map(String::as_str), Some("ok"));
    ex.finish(&[id]);
}

// TRANS-003, TRANS-012, TRANS-013, FIRE-008, EXEC-007, STORE-012: without a payment, three deadlines send three
// reminders, and the instance ends as cancelled with no token and no open entry left. A payment after the end is
// rejected because the instance is complete.
#[test]
fn waiting_ends_as_cancelled_after_three_deadlines() {
    let remind = reminder();
    let mut ex = waiting("waiting_cancelled", remind.clone());
    let id = ex.create("payment_wait", &[("reminders", Value::Int(0))]);
    ex.settle(&[]);
    for _ in 0..3 {
        deadline(&mut ex, id);
    }
    assert!(ex.assert_ended(id).is_empty());
    let reminders: Vec<Option<Value>> = remind
        .calls()
        .iter()
        .map(|(c, _)| input(c, "reminders"))
        .collect();
    assert_eq!(reminders, [0, 1, 2].map(|n| Some(Value::Int(n))));
    assert_eq!(timers(&mut ex, id), [EntryState::Closed(Outcome::Fired); 3]);
    assert_eq!(ex.load(id).data["reminders"], Value::Int(3));
    assert_eq!(ex.fired(id).last().map(String::as_str), Some("cancelled"));
    assert_eq!(
        pay(&ex, id, "pay-1", 120),
        Delivery::Rejected(Rejection::Complete)
    );
    ex.finish(&[id]);
}

// STORE-012, EXEC-006, FIRE-008: a payment after the instance has ended as paid is rejected as complete; the same
// payment sent again is told as accepted before, so a sender that retries learns that it got through.
#[test]
fn waiting_rejects_a_payment_after_the_end() {
    let mut ex = waiting("waiting_after_end", reminder());
    let id = ex.create("payment_wait", &[("reminders", Value::Int(0))]);
    ex.settle(&[]);
    accepted(pay(&ex, id, "pay-1", 120));
    ex.settle(&[]);
    assert!(ex.assert_ended(id).is_empty());
    assert_eq!(
        pay(&ex, id, "pay-2", 80),
        Delivery::Rejected(Rejection::Complete)
    );
    assert_eq!(pay(&ex, id, "pay-1", 120), Delivery::AlreadyAccepted);
    ex.settle(&[]);
    assert_eq!(ex.load(id).data["amount"], Value::Int(120));
    ex.finish(&[id]);
}

// TRANS-014, FIRE-012, EXEC-006, CONC-009: the race of the payment against the deadline, with the deadline first.
// The timer wins the gateway, and the payment arrives while the reminder is out: it waits in its place, and after the
// reminder the gateway takes it at once, so the instance ends as paid after one reminder. A payment that loses the race
// at the gateway is not lost.
#[test]
fn waiting_takes_a_payment_that_arrives_during_the_reminder() {
    let mut first = true;
    let remind = Fake::new(move |call| {
        if std::mem::take(&mut first) {
            Behaviour::Hang
        } else {
            Behaviour::Fail(format!("a second reminder: {:?}", call.inputs))
        }
    });
    let mut ex = waiting("waiting_race_deadline_first", remind.clone());
    let id = ex.create("payment_wait", &[("reminders", Value::Int(0))]);
    ex.settle(&[]);
    ex.clock.set(WEEK);
    ex.settle(&[(&remind, 1)]);
    accepted(pay(&ex, id, "pay-1", 120));
    ex.settle(&[(&remind, 1)]);
    assert_eq!(ex.left(id).1, ["payment"]);
    let (_, reply) = remind.calls().remove(0);
    reply.result(data(&[("reminders", Value::Int(1))]));
    ex.settle(&[]);
    assert!(ex.assert_ended(id).is_empty());
    assert_eq!(remind.calls().len(), 1);
    // the gateway requested a second timer after the reminder, and the catch of the payment withdrew it
    assert_eq!(
        timers(&mut ex, id),
        [
            EntryState::Closed(Outcome::Fired),
            EntryState::Closed(Outcome::Withdrawn)
        ]
    );
    let instance = ex.load(id);
    assert_eq!(instance.data["reminders"], Value::Int(1));
    assert_eq!(instance.data["amount"], Value::Int(120));
    ex.finish(&[id]);
}

// TRANS-014, FIRE-012, STORE-010, EXEC-007: the race of the payment against the deadline at the same instant.
// The clock reaches the deadline and the payment arrives without waiting in between; either event may win the gateway.
// Either way the instance ends as paid, with no reminder if the payment won and one if the deadline did, and no token
// and no open entry is left.
#[test]
fn waiting_ends_as_paid_whoever_wins_the_race() {
    for round in 0..5 {
        let remind = reminder();
        let mut ex = waiting("waiting_race_same_instant", remind.clone());
        let id = ex.create("payment_wait", &[("reminders", Value::Int(0))]);
        ex.settle(&[]);
        ex.clock.set(WEEK);
        accepted(pay(&ex, id, "pay-1", 120));
        ex.settle(&[]);
        assert!(ex.assert_ended(id).is_empty(), "round {round}");
        let instance = ex.load(id);
        let reminders = remind.calls().len();
        assert!(reminders <= 1, "round {round}");
        assert_eq!(instance.data["reminders"], Value::Int(reminders as i64));
        assert_eq!(instance.data["amount"], Value::Int(120));
        assert_eq!(ex.fired(id).last().map(String::as_str), Some("ok"));
        ex.finish(&[id]);
    }
}

// EXEC-007, FIRE-008, EXEC-006: a payment that arrives during the third reminder is too late. The instance ends as
// cancelled; the payment message is accepted, since the instance has not ended yet, and writes its values, but no catch
// takes it any more. It stays in its place, which does not keep the instance from completing, and it is the only token
// left.
#[test]
fn waiting_leaves_a_payment_during_the_last_reminder_in_its_place() {
    let mut count = 0;
    let remind = Fake::new(move |call| {
        count += 1;
        if count == 3 {
            return Behaviour::Hang;
        }
        let Some(Value::Int(n)) = input(call, "reminders") else {
            return Behaviour::Fail(format!("no reminders in {:?}", call.inputs));
        };
        Behaviour::Result(data(&[("reminders", Value::Int(n + 1))]))
    });
    let mut ex = waiting("waiting_too_late", remind.clone());
    let id = ex.create("payment_wait", &[("reminders", Value::Int(0))]);
    ex.settle(&[]);
    deadline(&mut ex, id);
    deadline(&mut ex, id);
    let at = ex.open_timer(id);
    ex.clock.set(at);
    ex.settle(&[(&remind, 3)]);
    accepted(pay(&ex, id, "pay-1", 120));
    let (_, reply) = remind.calls().remove(2);
    reply.result(data(&[("reminders", Value::Int(3))]));
    ex.settle(&[]);
    assert_eq!(ex.assert_ended(id), ["payment"]);
    let instance = ex.load(id);
    assert_eq!(ex.fired(id).last().map(String::as_str), Some("cancelled"));
    // the message wrote its values when it was accepted (EXEC-006)
    assert_eq!(instance.data["amount"], Value::Int(120));
    assert_eq!(instance.marking.token_slice().len(), 1);
    ex.finish(&[id]);
}
