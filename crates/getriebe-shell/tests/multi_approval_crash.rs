//! Main example 3, multi-approval, killed around the partial join: wherever the process crashes, the order ends as
//! without the crash, released after two approvals and complete after the third, with no token and no open entry left,
//! and no review or release is lost or carried out twice.
//!
//! **The order.** The process is the file `examples/main/multi-approval.getriebe`, compiled by the test and deployed
//! through the engine, on the SQLite store. One order runs, with its total and three reviewers as start data: the
//! split starts three copies of the review and skips the copies 4 and 5, the receiver approves the reviews one after
//! the other, the join fires with the second approval and starts the release, and the third approval takes the last
//! `late` token. The order has no timer; the time moves only past the lease of an attempt written before a crash.
//!
//! The world, the crash points and the runs are those of the crash harness (`crash/mod.rs`). The harness hands out one
//! attempt at a time, first come, first served, so in the reference the receiver takes the reviews in the order of
//! their entries, the third arrives late, and the release, whose entry comes after them, goes out after the third
//! review. A crash after the lease of a review keeps that review until its lease has expired: the others go first, the
//! join fires without it, the release may go out before it, and that copy arrives late instead. The comparison with the
//! reference allows this (`Scenario::parallel`): every run must end with the same records in the journal, in some
//! order, and the same order data and outbox; the journal replays through the reference stepper as it is. The orders
//! of arrival, and a release that goes out while a review is still with its reviewer, are covered on the engine
//! (`multi_approval.rs`). The gates run a short selection around the join; the long run kills the order at every crash
//! point, and a second time at every crash point of the recovery when the first crash is at the second approval or
//! later.

#![cfg(unix)]

mod common;
mod crash;

use crash::{Runs, Scenario, data, find};
use getriebe_core::net::Timestamp;
use getriebe_shell::effects::Call;
use getriebe_store::deploy::Process;
use getriebe_store::{Data, EntryKind, Instance, OutboxEntry, OutboxId, Value};
use std::time::Instant;

/// The total of the order, an input of every review.
const TOTAL: i64 = 25_000;
/// The number of reviewers the order starts with.
const REVIEWERS: i64 = 3;

/// The crash points of a run without a crash: before and after each of the 26 commits (the deployment, the creation,
/// the 16 firings of the translated net, four leases and four results) and of the four hand-overs (three reviews and
/// the release).
const CRASH_POINTS: usize = 60;

const ORDER: Scenario = Scenario {
    file: "main/multi-approval.getriebe",
    source: include_str!("../../../examples/main/multi-approval.getriebe"),
    process: "order_multi_approval",
    start,
    handlers: &["review", "release"],
    answer,
    next,
    shifted: &[],
    max_shift: 0,
    parallel: true,
    child: "multi_approval_child",
};

fn start() -> Data {
    data(&[
        ("total", Value::Int(TOTAL)),
        ("reviewers", Value::Int(REVIEWERS)),
    ])
}

/// The receiver approves every review and answers the release with no values; a review must carry the total and the
/// index of a reviewer (FIRE-010, DATA-009).
fn answer(handler: &str, id: OutboxId, call: &Call) -> Data {
    if handler != "review" {
        return Data::new();
    }
    assert_eq!(
        call.inputs["total"],
        Some(Value::Int(TOTAL)),
        "the inputs of {id}"
    );
    assert!(
        matches!(call.inputs["index"], Some(Value::Int(k)) if (1..=REVIEWERS).contains(&k)),
        "the inputs of {id}: {:?}",
        call.inputs
    );
    data(&[("approved", Value::Bool(true))])
}

/// The order waits for no time.
fn next(_: &Process, _: &Instance, _: &[OutboxEntry]) -> Option<Timestamp> {
    None
}

/// The transitions the reference fired, by name, in order: from its crash points, since the journal of the reference
/// is sorted ([`Scenario::parallel`]).
fn fired(runs: &Runs) -> Vec<String> {
    runs.points
        .iter()
        .filter_map(|p| p.strip_prefix("after commit fire "))
        .map(str::to_string)
        .collect()
}

/// The reference run of `test` on the profile `profile`: the order passed the crash points the documentation counts,
/// three reviews reached the receiver, the join fired once, after two of them had arrived and before the third, and
/// the late arrival and the two skipped copies took the `late` tokens.
fn reference(test: &str, profile: &'static str) -> Runs {
    let runs = Runs::new(test, &ORDER, profile);
    assert_eq!(runs.points.len(), CRASH_POINTS, "{:#?}", runs.points);
    let fired = fired(&runs);
    let at = |name: &str| fired.iter().position(|t| t == name).unwrap();
    let count = |name: &str| fired.iter().filter(|t| *t == name).count();
    assert_eq!(count("quorum"), 1, "{fired:?}");
    assert_eq!(count("quorum.drop.real"), 1, "{fired:?}");
    assert_eq!(count("quorum.drop.skip"), 2, "{fired:?}");
    let dones: Vec<usize> = fired
        .iter()
        .enumerate()
        .filter(|(_, t)| t.starts_with("review.") && t.ends_with(".done"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(dones.len(), 3, "{fired:?}");
    assert!(
        dones[1] < at("quorum") && at("quorum") < dones[2],
        "{fired:?}"
    );
    assert!(at("quorum") < at("release.start"), "{fired:?}");
    assert!(dones[2] < at("quorum.drop.real"), "{fired:?}");
    assert_eq!(fired.last().map(String::as_str), Some("released"));
    let reviews = runs
        .reference
        .outbox
        .iter()
        .filter(|e| matches!(&e.kind, EntryKind::Effect(f) if f.handler == "review"))
        .count();
    assert_eq!(reviews, 3);
    for k in 1..=REVIEWERS {
        assert_eq!(
            runs.reference
                .order
                .data
                .get(&format!("review.{k}.approved")),
            Some(&Value::Bool(true))
        );
    }
    runs
}

/// The child process of the crash tests.
#[test]
#[ignore = "child process of the multi-approval crash tests"]
fn multi_approval_child() {
    crash::child(&ORDER);
}

// FIRE-005, FIRE-006, FIRE-007, TRANS-031, EXEC-007: main example 3 killed around the join, a short selection inside
// the gates, on the dev profile: right before and right after the commit of the join, and right after the late
// arrival took the last `late` token, before the completion was seen; and a second crash in the hand-over of the third
// review during the recovery from the crash after the join. Each ends as the reference does.
#[test]
fn an_approved_order_ends_as_without_a_crash() {
    let mut runs = reference("an_approved_order_ends_as_without_a_crash", "dev");
    runs.single(runs.find("before commit fire quorum"));
    let i = runs.find("after commit fire quorum");
    let (recovery, snapshot) = runs.single(i);
    let j = find(&recovery, "handover review");
    runs.double(i, &snapshot, &recovery, j);
    runs.single(runs.find("after commit fire quorum.drop.real"));
}

// FIRE-005, FIRE-006, FIRE-007, TRANS-031, EXEC-007: main example 3 with every crash point of the reference run, and,
// for every crash point from the result of the second review on, every crash point of the recovery that follows, on
// the durable profile. Each run ends as the reference does: the same order, released once and complete after the third
// review, the same journal and outbox but for times and attempts, every effect carried out once by the receiver.
// Outside the gates.
#[test]
#[ignore = "slow: every crash point, and every pair around the join"]
fn an_approved_order_ends_as_without_a_crash_wherever_it_crashes() {
    let mut runs = reference(
        "an_approved_order_ends_as_without_a_crash_wherever_it_crashes",
        "durable",
    );
    let started = Instant::now();
    let results: Vec<usize> = (1..=runs.points.len())
        .filter(|&i| runs.points[i - 1].starts_with("before commit result"))
        .collect();
    let from = results[1];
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
