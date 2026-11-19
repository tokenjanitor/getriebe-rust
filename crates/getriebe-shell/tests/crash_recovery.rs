//! Main example 1, crash and recovery: the acceptance test of milestone 2 (`docs/roadmap.md`). Wherever the process
//! crashes, the result is the same as without the crash, and no effect is lost.
//!
//! **The order.** The process is the file `examples/main/crash-recovery.getriebe`, compiled by the test and deployed
//! through the engine, on the SQLite store. One order runs: it starts by the name of the process, with its item and
//! total as start data. A parallel split requests the payment (an effect) in one branch and starts the payment
//! deadline (a timer) in the other. Once the payment has come back and the deadline has passed, the join lets the order
//! ship (a second effect). The payment writes its reference, and the shipment its parcel number. The time of the world
//! moves to the deadline once the payment has been taken.
//!
//! The world, the crash points and the runs are those of the crash harness (`crash/mod.rs`): the receiver of the
//! payment and the shipment outlives every kill, a child process is killed at a crash point and a new one recovers,
//! and every run must end as the reference does.
//!
//! The attempt limit of the effects is 3, as the file declares: a crash after the lease of an attempt costs that
//! attempt, and a run crashes at most twice. A third crash in the same effect would fail it, which is the defined
//! outcome of an effect whose attempts all expire (CONC-008), not a lost effect.

#![cfg(unix)]

mod common;
mod crash;

use crash::{Runs, Scenario, data, place};
use getriebe_core::net::Timestamp;
use getriebe_shell::effects::Call;
use getriebe_store::deploy::Process;
use getriebe_store::{Attempt, Data, EntryKind, Instance, OutboxEntry, OutboxId, Value};
use std::time::Instant;

/// The start data of the order: the item and its total.
const ITEM: &str = "book";
const TOTAL: i64 = 4200;

/// The attempt limit that the file declares for both effects: more than the crashes of a run.
const ATTEMPTS: Attempt = 3;

/// The crash points of a run without a crash: before and after each of the 16 commits (the deployment, the creation,
/// the nine firings of the translated net, two leases, two results and the timer token) and of the 2 hand-overs.
const CRASH_POINTS: usize = 36;

/// The handler names of the two effects.
const PAYMENT: &str = "payment";
const SHIPMENT: &str = "shipment";

const ORDER: Scenario = Scenario {
    file: "main/crash-recovery.getriebe",
    source: include_str!("../../../examples/main/crash-recovery.getriebe"),
    process: "order_settlement",
    start,
    handlers: &[PAYMENT, SHIPMENT],
    answer,
    next,
    shifted: &[],
    max_shift: 0,
    parallel: false,
    child: "crash_recovery_child",
};

fn start() -> Data {
    data(&[
        ("item", Value::Text(ITEM.to_string())),
        ("total", Value::Int(TOTAL)),
    ])
}

/// The values the receiver answers for effect `id` of `handler`, from the effect id and the inputs alone, so that
/// every call of an id gets the same answer. The inputs must be the ones the order wrote (FIRE-010).
fn answer(handler: &str, id: OutboxId, call: &Call) -> Data {
    let text = |s: &str| Some(Value::Text(s.to_string()));
    assert_eq!(call.inputs["item"], text(ITEM), "the inputs of {id}");
    match handler {
        PAYMENT => {
            assert_eq!(call.inputs["total"], Some(Value::Int(TOTAL)));
            data(&[("payment", Value::Text(format!("payment {id}")))])
        }
        _ => {
            let Some(Value::Text(payment)) = &call.inputs["payment"] else {
                panic!("the shipment of {id} has no payment: {:?}", call.inputs);
            };
            data(&[("parcel", Value::Text(format!("parcel {id} for {payment}")))])
        }
    }
}

/// The payment has been taken (a token on the edge from the payment to the join, which waits for the deadline): the
/// next thing to happen is the deadline.
fn next(process: &Process, order: &Instance, open: &[OutboxEntry]) -> Option<Timestamp> {
    let paid = place(process, "charge->settle");
    if !order.marking.token_slice().iter().any(|t| t.place == paid) {
        return None;
    }
    open.iter().find_map(|e| match e.kind {
        EntryKind::Timer { deadline, .. } => Some(deadline),
        EntryKind::Effect(_) => None,
    })
}

/// The reference run of `test` on the profile `profile`: the order went the way of a payment and a shipment, past the
/// crash points the documentation counts, and both effects have the attempt limit on which the test relies.
fn reference(test: &str, profile: &'static str) -> Runs {
    for spec in ORDER
        .compiled()
        .description
        .transitions
        .iter()
        .flat_map(|t| &t.effects)
    {
        assert_eq!(
            spec.attempt_limit, ATTEMPTS,
            "the attempt limit of {}",
            spec.handler
        );
    }
    let runs = Runs::new(test, &ORDER, profile);
    assert_eq!(runs.points.len(), CRASH_POINTS, "{:#?}", runs.points);
    assert!(runs.reference.order.data.contains_key("payment"));
    assert!(runs.reference.order.data.contains_key("parcel"));
    runs
}

/// The child process of the crash tests.
#[test]
#[ignore = "child process of the crash-recovery tests"]
fn crash_recovery_child() {
    crash::child(&ORDER);
}

// FIRE-005, FIRE-006, FIRE-007, FIRE-010, FIRE-008, CONC-008: the main example of crash and recovery, a short
// selection inside the gates, on the dev profile (which survives the kill of a process, like the durable one). A crash
// after a lease, in each half of a hand-over, after the firing that the deadline waits for, before the timer token and
// after the completing firing, and one double crash: after the payment was carried out, then in the hand-over of the
// next attempt. Each ends as the reference does.
#[test]
fn an_order_ends_as_without_a_crash() {
    let mut runs = reference("an_order_ends_as_without_a_crash", "dev");
    for prefix in [
        "after commit lease",
        "handover payment",
        "after commit fire charge.done",
        "before commit timer",
        "after commit fire delivered",
    ] {
        let i = runs.find(prefix);
        runs.single(i);
    }
    let i = runs.find("executed payment");
    let (recovery, snapshot) = runs.single(i);
    let j = 1 + recovery
        .iter()
        .position(|l| l.starts_with("handover payment"))
        .unwrap();
    runs.double(i, &snapshot, &recovery, j);
}

// FIRE-005, FIRE-006, FIRE-007, FIRE-010, FIRE-008, CONC-008: the main example of crash and recovery, with
// every crash point of the reference run, and for each of them every crash point of the recovery that follows, on
// the durable profile. Each run ends as the reference does: the same order with its data, the same journal and
// outbox but for times and attempts, every effect carried out once by the receiver. Outside the gates.
#[test]
#[ignore = "slow: every crash point and every pair of them"]
fn an_order_ends_as_without_a_crash_wherever_it_crashes() {
    let mut runs = reference(
        "an_order_ends_as_without_a_crash_wherever_it_crashes",
        "durable",
    );
    let started = Instant::now();
    let mut pairs = 0;
    for i in 1..=runs.points.len() {
        let (recovery, snapshot) = runs.single(i);
        for j in 1..=recovery.len() {
            runs.double(i, &snapshot, &recovery, j);
            pairs += 1;
        }
    }
    eprintln!(
        "{} crash points, {pairs} double crashes, {} runs with {} children in {:.1?}: {:#?}",
        runs.points.len(),
        runs.runs,
        runs.children,
        started.elapsed(),
        runs.points,
    );
}
