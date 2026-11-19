//! Main example 2, timeout and cancel, killed around the cancel: wherever the process crashes, the order ends as
//! without the crash, cancelled at its deadline with no token and no open entry left, and no effect is lost or carried
//! out twice.
//!
//! **The order.** The process is the file `examples/main/timeout-cancel.getriebe`, compiled by the test and deployed
//! through the engine, on the SQLite store. One order runs, with its total as start data, and no payment arrives: the
//! payment request goes out, a reminder goes out every three days (four of them), and at 14 days the deadline cancels
//! the sub-process in one firing, which takes the token at the event-based gateway and closes the open reminder timer
//! as `withdrawn`; then the cancellation goes out and the order ends as cancelled. The time of the world moves to the
//! next timer whenever the order waits at the gateway, where nothing but a timer can happen. A crash after the lease of
//! an effect lets the time move past that lease before the next attempt, so its answer comes later, and so do the
//! reminder timers that follow it (a reminder is due three days after the wait begins); their deadlines are left out of
//! the comparison with the reference, like the times of the effect tokens; each is checked to be at most twice a
//! lease and a millisecond later, one for each crash of a run. The deadline of the order does not move.
//!
//! The world, the crash points and the runs are those of the crash harness (`crash/mod.rs`): the receiver of the
//! effects outlives every kill, a child process is killed at a crash point and a new one recovers, and every run must
//! end as the reference does. The gates run a short selection around the cancel; the long run kills the order at every
//! crash point, and a second time at every crash point of the recovery when the first crash is at the deadline or
//! later. Pairs before the deadline repeat what main example 1 covers (leases, hand-overs and answers of effects, timer
//! tokens) on the way to the cancel, and all of them would take about an hour. The run has no payment, so the cancel
//! takes back a timer; a cancel that closes an effect entry is tested on the engine (`timeout_cancel.rs`), not here:
//! the harness requires every effect to reach the receiver.

#![cfg(unix)]

mod common;
mod crash;

use crash::{Runs, Scenario, data, find, place};
use getriebe_core::net::Timestamp;
use getriebe_shell::effects::Call;
use getriebe_store::deploy::Process;
use getriebe_store::{
    Attempt, Data, EntryKind, EntryState, Instance, OutboxEntry, OutboxId, Outcome, Record, Value,
};
use std::time::Instant;

/// The total of the order, the input of the payment request.
const TOTAL: i64 = 4200;

/// The lease of the effects, one minute as the file declares (checked in [`reference`]). A crash after a lease delays
/// the answer until the time has moved past its expiry (one millisecond after it); a run crashes at most twice.
const LEASE: Timestamp = 60 * 1000;

/// The crash points of a run without a crash: before and after each of the 48 commits (the deployment, the creation,
/// the 29 firings of the translated net, six leases, six results and five timer tokens) and of the 6 hand-overs (the
/// payment request, four reminders and the cancellation).
const CRASH_POINTS: usize = 108;

const ORDER: Scenario = Scenario {
    file: "main/timeout-cancel.getriebe",
    source: include_str!("../../../examples/main/timeout-cancel.getriebe"),
    process: "order_payment_deadline",
    start,
    handlers: &["payment", "reminder", "cancellation"],
    answer,
    next,
    shifted: &["nudge.timer"],
    max_shift: 2 * (LEASE + 1),
    parallel: false,
    child: "timeout_cancel_child",
};

fn start() -> Data {
    data(&[("total", Value::Int(TOTAL))])
}

/// The receiver answers every effect with no values; the payment request must carry the total (FIRE-010).
fn answer(handler: &str, id: OutboxId, call: &Call) -> Data {
    if handler == "payment" {
        assert_eq!(
            call.inputs["total"],
            Some(Value::Int(TOTAL)),
            "the inputs of {id}"
        );
    }
    Data::new()
}

/// The order waits at the event-based gateway: the next thing to happen is the earliest of its timers, a reminder or
/// the deadline.
fn next(process: &Process, order: &Instance, open: &[OutboxEntry]) -> Option<Timestamp> {
    let waiting = place(process, "wait.waiting");
    if !order
        .marking
        .token_slice()
        .iter()
        .any(|t| t.place == waiting)
    {
        return None;
    }
    open.iter()
        .filter_map(|e| match e.kind {
            EntryKind::Timer { deadline, .. } => Some(deadline),
            EntryKind::Effect(_) => None,
        })
        .min()
}

/// The attempt limit that the file declares for the effects: more than the crashes of a run, each of which can cost
/// an attempt.
const ATTEMPTS: Attempt = 3;

/// The reference run of `test` on the profile `profile`: the order sent four reminders and ended as cancelled, past
/// the crash points the documentation counts, and the cancel took back the reminder timer. The effects have the
/// attempt limit on which the test relies.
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
        assert_eq!(spec.lease_duration, LEASE, "the lease of {}", spec.handler);
    }
    let runs = Runs::new(test, &ORDER, profile);
    assert_eq!(runs.points.len(), CRASH_POINTS, "{:#?}", runs.points);
    let process = ORDER.compiled();
    let fired: Vec<&str> = runs
        .reference
        .journal
        .iter()
        .filter_map(|r| match r {
            Record::Fire { transition, .. } => Some(process.transitions[*transition].name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        fired.iter().filter(|t| **t == "remind.done").count(),
        4,
        "{fired:?}"
    );
    assert_eq!(
        fired[fired.len() - 4..],
        ["expired", "abandon.start", "abandon.done", "dropped"]
    );
    let withdrawn: Vec<&OutboxEntry> = runs
        .reference
        .outbox
        .iter()
        .filter(|e| e.state == EntryState::Closed(Outcome::Withdrawn))
        .collect();
    assert_eq!(withdrawn.len(), 1, "{withdrawn:?}");
    assert!(matches!(withdrawn[0].kind, EntryKind::Timer { .. }));
    runs
}

/// The first crash point at the deadline: before the commit of its timer token, which comes right before the cancel.
fn deadline(runs: &Runs) -> usize {
    let cancel = runs.find("before commit fire expired");
    assert!(runs.points[cancel - 3].starts_with("before commit timer "));
    cancel - 2
}

/// The child process of the crash tests.
#[test]
#[ignore = "child process of the timeout-and-cancel crash tests"]
fn timeout_cancel_child() {
    crash::child(&ORDER);
}

// FIRE-005, FIRE-006, FIRE-007, FIRE-012, TRANS-018, EXEC-004: main example 2 killed around the cancel, a short
// selection inside the gates, on the dev profile: right after the cancel, with the reminder timer closed and the
// cancellation not yet requested, and a second crash in the hand-over of the cancellation during the recovery. Each
// ends as the reference does. A run passes 108 crash points, each synced, so the selection is kept short; the long run
// covers the crash before the cancel, with the timer token of the deadline written.
#[test]
fn a_cancelled_order_ends_as_without_a_crash() {
    let mut runs = reference("a_cancelled_order_ends_as_without_a_crash", "dev");
    let i = runs.find("after commit fire expired");
    let (recovery, snapshot) = runs.single(i);
    let j = find(&recovery, "handover cancellation");
    runs.double(i, &snapshot, &recovery, j);
}

// FIRE-005, FIRE-006, FIRE-007, FIRE-012, TRANS-018, EXEC-004: main example 2 with every crash point of the reference
// run, and, for every crash point from the deadline on, every crash point of the recovery that follows, on the durable
// profile. Each run ends as the reference does: the same cancelled order, the same journal and outbox but for times and
// attempts, every effect carried out once by the receiver. Outside the gates.
#[test]
#[ignore = "slow: every crash point, and every pair around the cancel"]
fn a_cancelled_order_ends_as_without_a_crash_wherever_it_crashes() {
    let mut runs = reference(
        "a_cancelled_order_ends_as_without_a_crash_wherever_it_crashes",
        "durable",
    );
    let started = Instant::now();
    let from = deadline(&runs);
    let mut pairs = 0;
    for i in 1..=runs.points.len() {
        let (recovery, snapshot) = runs.single(i);
        if i < from {
            continue;
        }
        for j in 1..=recovery.len() {
            runs.double(i, &snapshot, &recovery, j);
            pairs += 1;
        }
    }
    eprintln!(
        "{} crash points, {pairs} double crashes from crash point {from} on, {} runs with {} children in {:.1?}: {:#?}",
        runs.points.len(),
        runs.runs,
        runs.children,
        started.elapsed(),
        runs.points,
    );
}
