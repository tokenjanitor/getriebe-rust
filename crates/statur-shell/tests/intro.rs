//! The introductory examples under `examples/intro/`, compiled from their files and run on the engine over the
//! embedded store, with fake handlers, a test clock and messages from outside. Each example claims that it ends in
//! every case and leaves no token behind (a message that arrives too late may stay in its place, EXEC-007), except that
//! a task whose effect fails after its last attempt leaves the instance visibly stuck (TRANS-010). Every run ends with
//! `driver::check`, which replays the journal through the reference stepper and checks every firing against the stored
//! description.

mod common;

use common::Scratch;
use statur_compiler::{Source, compile};
use statur_shell::TestClock;
use statur_shell::effects::{Call, Notice as EffectNotice};
use statur_shell::engine::{Config, Delivery, Embedding, Engine, Rejection, Start};
use statur_shell::handler::{Behaviour, Fake, Handlers};
use statur_shell::machine::{self, Notice};
use statur_store::deploy::InboxKind;
use statur_store::driver;
use statur_store::{
    Bundle, Data, EntryKind, EntryState, Instance, InstanceId, OutboxEntry, OutboxId, Outcome,
    Profile, Reader, Record, SqliteStore, Value,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const APPROVAL: &str = include_str!("../../../examples/intro/approval.statur");
const PARALLEL: &str = include_str!("../../../examples/intro/parallel.statur");
const INVOICING: &str = include_str!("../../../examples/intro/invoicing.statur");
const WAITING: &str = include_str!("../../../examples/intro/waiting.statur");

/// Seven days in milliseconds, the deadline of `waiting`.
const WEEK: u64 = 7 * 24 * 60 * 60 * 1000;

/// How long a test waits for the engine before it fails instead of hanging.
const PATIENCE: Duration = Duration::from_secs(20);

fn data(values: &[(&str, Value)]) -> Data {
    values
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

/// The bundle of the example files `files`, compiled as one deployment.
fn bundle(files: &[(&str, &str)]) -> Bundle {
    let sources: Vec<Source> = files
        .iter()
        .map(|&(file, text)| Source { file, text })
        .collect();
    compile(&sources).unwrap_or_else(|d| {
        panic!(
            "{}",
            d.iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        )
    })
}

/// A fake handler that reports `result` at once.
fn answers(result: Data) -> Fake {
    Fake::new(move |_| Behaviour::Result(result.clone()))
}

/// A fake handler that fails every attempt.
fn failing() -> Fake {
    Fake::new(|_| Behaviour::Fail("the fake fails".to_string()))
}

/// The value of input `name` of `call`.
fn input(call: &Call, name: &str) -> Option<Value> {
    call.inputs.get(name).cloned().flatten()
}

/// What the effect worker last told of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attempt {
    /// An attempt is with its handler, or its failure has been told and the next attempt or the failure token follows.
    Busy,
    /// The result or the failure token is written.
    Done,
}

/// An engine with a test clock over a fresh SQLite store, on which one example bundle is deployed.
struct Example {
    engine: Engine<SqliteStore>,
    notices: Receiver<Notice>,
    /// Every notice so far, for the messages of failed assertions.
    told: Vec<Notice>,
    effects: BTreeMap<OutboxId, Attempt>,
    reader: Reader,
    clock: TestClock,
    _scratch: Scratch,
}

impl Example {
    /// Deploys the example files `files` on a new engine with `handlers`. The clock starts at 0, and there is no
    /// periodic scan: only the hints of creations, tokens and messages wake instances.
    fn start(name: &str, files: &[(&str, &str)], handlers: Handlers) -> Example {
        let scratch = Scratch::new(name);
        let clock = TestClock::new(0);
        let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let reader = store.reader().unwrap();
        let own = reader.another().unwrap();
        let (tx, rx) = mpsc::channel();
        let config = Config {
            machine: machine::Config {
                workers: 2,
                ..machine::Config::default()
            },
            scan_interval: None,
            ..Config::default()
        };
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
        engine.deploy(bundle(files)).unwrap();
        Example {
            engine,
            notices: rx,
            told: Vec::new(),
            effects: BTreeMap::new(),
            reader: own,
            clock,
            _scratch: scratch,
        }
    }

    /// Starts the latest version of process `name` with the start data `start`.
    fn create(&mut self, name: &str, start: &[(&str, Value)]) -> InstanceId {
        self.engine
            .create(Start::Latest(name.to_string()), data(start))
            .unwrap()
    }

    /// Takes `notice`; returns whether it changes what the effect worker last told of an entry.
    fn take(&mut self, notice: Notice) -> bool {
        let mut changed = false;
        if let Notice::Effect(n) = &notice {
            let told = match *n {
                EffectNotice::HandedOut { entry, .. }
                | EffectNotice::HandlerFailed { entry, .. } => Some((entry, Attempt::Busy)),
                EffectNotice::Accepted { entry, .. } | EffectNotice::Failed { entry, .. } => {
                    Some((entry, Attempt::Done))
                }
                _ => None,
            };
            if let Some((entry, attempt)) = told {
                self.effects.insert(entry, attempt);
                changed = true;
            }
        }
        self.told.push(notice);
        changed
    }

    /// Takes the notices that have arrived; returns whether one of them changed what the effect worker last told.
    fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(n) = self.notices.try_recv() {
            changed |= self.take(n);
        }
        changed
    }

    /// Waits until the engine is idle with exactly the attempts in `held` with their handlers: one for each hanging
    /// fake there, once it has the number of calls given with it, the last of them held back. A `HandedOut` notice
    /// comes before the handler is called, so the calls are awaited first. `Engine::wait_idle` does not wait for
    /// handlers, so this also waits for the effect worker to tell that every other attempt has ended with its result or
    /// its failure token. The notices of the steps before the engine became idle have arrived when `wait_idle`
    /// returns; if none of them changed an effect and only the held attempts are with their handlers, nothing is
    /// under way.
    fn settle(&mut self, held: &[(&Fake, usize)]) {
        for (fake, calls) in held {
            let got = fake.wait_calls(*calls, PATIENCE).len();
            assert_eq!(
                got, *calls,
                "calls of a held fake; notices: {:#?}",
                self.told
            );
        }
        let held = held.len();
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.engine.wait_idle().unwrap();
            let changed = self.drain();
            let busy = self
                .effects
                .values()
                .filter(|a| **a == Attempt::Busy)
                .count();
            if busy == held {
                if !changed {
                    return;
                }
                continue;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.notices.recv_timeout(left) {
                Ok(n) => {
                    self.take(n);
                }
                Err(RecvTimeoutError::Timeout) => panic!(
                    "{busy} attempts with their handlers instead of {held}; notices: {:#?}",
                    self.told
                ),
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("the engine stopped: {:#?}", self.told)
                }
            }
        }
    }

    fn load(&mut self, id: InstanceId) -> Instance {
        self.reader.load(id).unwrap()
    }

    /// The names of the transitions that instance `id` has fired, in order.
    fn fired(&mut self, id: InstanceId) -> Vec<String> {
        let process = self.load(id).process;
        let deployed = self.reader.process(process).unwrap();
        self.reader
            .journal(id)
            .unwrap()
            .into_iter()
            .filter_map(|r| match r {
                Record::Fire { transition, .. } => {
                    Some(deployed.process.transitions[transition].name.clone())
                }
                _ => None,
            })
            .collect()
    }

    fn outbox(&mut self, id: InstanceId) -> Vec<OutboxEntry> {
        self.reader.outbox(id).unwrap()
    }

    /// The deadline of the one open timer of instance `id`.
    fn open_timer(&mut self, id: InstanceId) -> u64 {
        let deadlines: Vec<u64> = self
            .outbox(id)
            .into_iter()
            .filter(|e| e.state == EntryState::Open)
            .filter_map(|e| match e.kind {
                EntryKind::Timer { deadline, .. } => Some(deadline),
                EntryKind::Effect(_) => None,
            })
            .collect();
        assert_eq!(deadlines.len(), 1, "{:?}", self.outbox(id));
        deadlines[0]
    }

    /// The tokens of instance `id` outside its message places, and the names of the messages in them.
    fn left(&mut self, id: InstanceId) -> (usize, Vec<String>) {
        let instance = self.load(id);
        let deployed = self.reader.process(instance.process).unwrap();
        let mut tokens = 0;
        let mut messages = Vec::new();
        for token in instance.marking.token_slice() {
            match deployed.process.inbox.get(&token.place) {
                Some(InboxKind::Message { name, .. }) => messages.push(name.clone()),
                _ => tokens += 1,
            }
        }
        (tokens, messages)
    }

    /// The names of the places of the tokens of instance `id`, in the order of the tokens.
    fn places(&mut self, id: InstanceId) -> Vec<String> {
        let instance = self.load(id);
        let deployed = self.reader.process(instance.process).unwrap();
        instance
            .marking
            .token_slice()
            .iter()
            .map(|t| deployed.process.places[t.place].name.clone())
            .collect()
    }

    /// Asserts that instance `id` has ended: it is complete, no token is left outside its message places, and every
    /// outbox entry is closed (EXEC-007). Returns the names of the messages left in their places.
    fn assert_ended(&mut self, id: InstanceId) -> Vec<String> {
        let instance = self.load(id);
        assert!(instance.completed, "{instance:?}\n{:#?}", self.told);
        let (tokens, messages) = self.left(id);
        assert_eq!(tokens, 0, "{instance:?}");
        let open: Vec<OutboxEntry> = self
            .outbox(id)
            .into_iter()
            .filter(|e| e.state == EntryState::Open)
            .collect();
        assert!(open.is_empty(), "{open:?}");
        assert!(
            self.told
                .iter()
                .any(|n| matches!(n, Notice::Completed(c) if *c == id)),
            "{:#?}",
            self.told
        );
        messages
    }

    /// Stops the engine and checks the journal of every instance in `ids` against the stored description.
    fn finish(self, ids: &[InstanceId]) {
        assert!(!self.engine.failed());
        let ended = self.engine.stop();
        assert!(ended.error.is_none(), "{:?}", ended.error);
        let mut store = ended.store;
        for &id in ids {
            driver::check(&mut store, id).unwrap();
        }
    }
}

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
            &[("approval.statur", APPROVAL)],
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
    let mut ex = Example::start("approval_stuck", &[("approval.statur", APPROVAL)], handlers);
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
            ("parallel.statur", PARALLEL),
            ("invoicing.statur", INVOICING),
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
        &[("waiting.statur", WAITING)],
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

fn accepted(delivery: Delivery) {
    assert!(matches!(delivery, Delivery::Accepted(_)), "{delivery:?}");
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
