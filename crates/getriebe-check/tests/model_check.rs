//! The model check on hand-built nets: the verdicts of the three properties, the counterexamples, the budget, the
//! determinism of the report. The compiler is not involved; every process is built from places and transitions.

mod common;

use common::Model;
use getriebe_check::{
    Assumption, CheckError, Configuration, Finding, Hint, Names, Policy, Process, Profile,
    Property, Reason, Report, StepKind, Verdict, check,
};
use getriebe_store::expr::{self, Assignment};
use getriebe_store::{Type, Value, Variable};

fn run(process: &Process) -> Report {
    check(process, &Configuration::default()).expect("the process can be checked")
}

fn verdicts(report: &Report) -> [Verdict; 3] {
    [
        report.verdict(Property::Complete),
        report.verdict(Property::Safe),
        report.verdict(Property::Live),
    ]
}

fn stuck(report: &Report) -> (&getriebe_check::Counterexample, usize, Option<usize>) {
    match report.property(Property::Complete).findings.as_slice() {
        [
            Finding::Stuck {
                counterexample,
                stuck_states,
                first_stuck,
            },
        ] => (counterexample, *stuck_states, *first_stuck),
        other => panic!("expected one stuck finding, got {other:?}"),
    }
}

fn dead(report: &Report) -> Vec<usize> {
    report
        .property(Property::Live)
        .findings
        .iter()
        .map(|f| match f {
            Finding::Dead { transition } => *transition,
            other => panic!("expected a dead transition, got {other:?}"),
        })
        .collect()
}

/// A sequence of two transitions.
fn sequence() -> Process {
    let mut m = Model::new();
    let start = m.place("start", 1);
    let mid = m.place("mid", 0);
    m.transition("first", &[start], &[mid]);
    m.transition("second", &[mid], &[]);
    m.build()
}

// SOUND-005, SOUND-006, SOUND-007, SOUND-008: a sequence is sound; the whole graph is explored.
#[test]
fn a_sequence_is_sound() {
    let report = run(&sequence());
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    let e = &report.exploration;
    assert_eq!((e.states, e.edges), (3, 2));
    assert!(e.exhaustive && !e.budget_reached);
    assert!(report.hints.is_empty());
    for p in &report.properties {
        assert!(p.findings.is_empty());
    }
}

// SOUND-005, SOUND-006, SOUND-007: an and-split with an and-join is sound; its states are the interleavings.
#[test]
fn an_and_split_with_a_join_is_sound() {
    let mut m = Model::new();
    let s = m.place("start", 1);
    let (a, b) = (m.place("a", 0), m.place("b", 0));
    let (a2, b2) = (m.place("a2", 0), m.place("b2", 0));
    let c = m.place("c", 0);
    m.transition("split", &[s], &[a, b]);
    m.transition("work_a", &[a], &[a2]);
    m.transition("work_b", &[b], &[b2]);
    m.transition("join", &[a2, b2], &[c]);
    m.transition("end", &[c], &[]);
    let report = run(&m.build());
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    // start; each branch is before or after its work, so four states between the split and the join; c; done.
    assert_eq!(report.exploration.states, 1 + 4 + 1 + 1);
}

// SOUND-005, SOUND-008: a loop whose exit and repeat are chosen by a condition the model does not know (a variable
// that is not a control variable) is sound: completion is reachable from every state (fair choice).
#[test]
fn an_xor_loop_over_unknown_data_is_sound() {
    let mut m = Model::new();
    let p = m.place("p", 1);
    m.variable("total", Variable::new(Type::Int));
    let again = m.transition("again", &[p], &[p]);
    m.guard(again, expr::gt(expr::var("total"), expr::int(0)));
    let exit = m.transition("exit", &[p], &[]);
    m.guard(exit, expr::not(expr::gt(expr::var("total"), expr::int(0))));
    let report = run(&m.build());
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    // The repeat leads back to the state it started from: one edge for the loop (SOUND-002).
    assert_eq!(
        (report.exploration.states, report.exploration.edges),
        (2, 2)
    );
}

/// A task, then an xor-split, then an and-join: the xor-and error. With `control`, the task writes the control
/// variable `large` and the branches are guarded by it; without, the branches are guarded by a variable that is not
/// kept, so both are open. Returns the process and the transitions `[check, finish, route_a, route_b, join, end]`.
fn xor_and_error(control: bool) -> (Process, [usize; 6]) {
    let mut m = Model::new();
    let large = if control {
        expr::var("large")
    } else {
        expr::gt(expr::var("total"), expr::int(0))
    };
    if control {
        m.variable("large", Variable::new(Type::Bool).control());
    }
    m.variable("total", Variable::new(Type::Int));
    let s = m.place("start", 1);
    let busy = m.place("busy", 0);
    let (result, failure) = (m.inbox("result"), m.inbox("failure"));
    let route = m.place("route", 0);
    let (a, b, c) = (
        m.place("approve", 0),
        m.place("pack", 0),
        m.place("shipped", 0),
    );
    let check = m.transition("check", &[s], &[busy]);
    m.effect(
        check,
        result,
        failure,
        if control { &["large"] } else { &[] },
    );
    let finish = m.transition("check_done", &[busy, result], &[route]);
    let route_a = m.transition("route_a", &[route], &[a]);
    m.guard(route_a, large.clone());
    let route_b = m.transition("route_b", &[route], &[b]);
    m.guard(route_b, expr::not(large));
    let join = m.transition("join", &[a, b], &[c]);
    let end = m.transition("end", &[c], &[]);
    (m.build(), [check, finish, route_a, route_b, join, end])
}

// SOUND-005, SOUND-007, SOUND-011, SOUND-004: an xor-split whose branches end in an and-join hangs. Every state is
// stuck, the first one included; the counterexample is the shortest run to the state where the instance hangs, with
// the open branch in it, and the end state shows the join waiting for the other branch.
#[test]
fn an_xor_split_into_an_and_join_is_stuck() {
    let (process, [check_t, finish, route_a, _route_b, join, end]) = xor_and_error(false);
    let report = run(&process);
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::Violated]
    );
    let (run, stuck_states, first_stuck) = stuck(&report);
    assert_eq!((stuck_states, first_stuck), (6, Some(0)));
    let steps: Vec<(StepKind, usize)> = run.steps.iter().map(|s| (s.kind, s.transition)).collect();
    assert_eq!(
        steps,
        [
            (StepKind::Fire, check_t),
            (StepKind::Answer, check_t),
            (StepKind::Fire, finish),
            (StepKind::Fire, route_a),
        ]
    );
    // The branch is a choice of the model: the guard reads data that the check does not keep.
    assert!(run.steps[3].open_guard);
    assert!(run.steps[..3].iter().all(|s| !s.open_guard));
    assert!(run.start.is_empty());
    // The token waits on `approve` (place 5); the join misses `pack` (place 6).
    assert_eq!(run.end.tokens, [(5, 1)]);
    assert!(run.end.open.is_empty());
    assert_eq!(run.end.waiting.len(), 1);
    assert_eq!(run.end.waiting[0].transition, join);
    assert_eq!(run.end.waiting[0].missing, [6]);
    // The join and the end never fire.
    assert_eq!(dead(&report), [join, end]);
    // No transition takes the failure token of the task: a hint, no finding (SOUND-003).
    assert_eq!(
        report.hints,
        [Hint::Failure {
            transition: check_t,
            request: 0
        }]
    );
    // start; busy; answered; route; approve or pack.
    let e = &report.exploration;
    assert_eq!((e.states, e.edges), (6, 5));
}

// SOUND-004, SOUND-005, SOUND-011, FIRE-011: the task may leave its result variable `large` unset (a result may leave
// some of its variables unset), and a guard on an unset control variable enables nothing: the instance hangs after
// the task, before it has chosen a branch. The run shows the result that does not write the variable.
//
// This is a finding about the assumption of the model, that the handler returns the variable, and stays a hint of
// the explorer (see "One consequence deserves a note" in the specification): the description has no way to say that
// a result variable is always written, and the check does not ask for one. A model that must not hang here has to
// give `large` a value at the start, or branch on a variable that is not a control variable.
#[test]
fn a_result_may_leave_a_control_variable_unset() {
    let (process, [check_t, finish, ..]) = xor_and_error(true);
    let report = run(&process);
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::Violated]
    );
    let (run, _, first_stuck) = stuck(&report);
    assert_eq!(first_stuck, Some(0));
    let steps: Vec<(StepKind, usize)> = run.steps.iter().map(|s| (s.kind, s.transition)).collect();
    assert_eq!(
        steps,
        [
            (StepKind::Fire, check_t),
            (StepKind::Answer, check_t),
            (StepKind::Fire, finish),
        ]
    );
    assert_eq!(run.steps[1].choices, [("large".to_string(), None)]);
    assert!(run.start.is_empty());
    assert_eq!(run.end.control, [("large".to_string(), None)]);
    // Both branches are possible when the task writes the variable, and the join is never reached.
    assert_eq!(dead(&report), [4, 5]);
}

// SOUND-001, SOUND-012: equal inputs give equal reports, with the same shortest run.
#[test]
fn the_report_is_deterministic() {
    for control in [false, true] {
        let first = run(&xor_and_error(control).0);
        for _ in 0..3 {
            assert_eq!(run(&xor_and_error(control).0), first);
        }
    }
}

// SOUND-012: the report lists the assumptions, the maturity and the cost class of every property, and has a text form.
#[test]
fn the_report_names_assumptions_properties_and_text() {
    let (process, _) = xor_and_error(false);
    let report = run(&process);
    assert_eq!(report.assumptions, Assumption::ALL);
    for p in &report.properties {
        assert_eq!(p.maturity, getriebe_check::Maturity::Stable);
        assert_eq!(p.cost, getriebe_check::Cost::Cheap);
        assert_eq!(p.policy, Policy::Warn);
    }
    let text = report.text(&Names::of(&process));
    for needle in [
        "P-COMPLETE: violated",
        "E-SOUND-STUCK",
        "W-SOUND-DEAD",
        "join never fires",
        "join waits for pack",
        "(guard open)",
        "I-SOUND-FAILURE",
        "assumptions:",
    ] {
        assert!(text.contains(needle), "{needle:?} missing in\n{text}");
    }
}

// SOUND-004: a guard on a control variable that the model writes is exact, so a branch that cannot be taken is dead; a
// guard on another variable is unknown and both branches are possible.
#[test]
fn control_data_are_exact_and_other_data_are_free() {
    let build = |control: bool| {
        let mut m = Model::new();
        let level = if control {
            Variable::range(0, 2).control()
        } else {
            Variable::range(0, 2)
        };
        m.variable("level", level);
        let s = m.place("start", 1);
        let (mid, a, b) = (m.place("mid", 0), m.place("a", 0), m.place("b", 0));
        let init = m.transition("init", &[s], &[mid]);
        m.data(init, vec![Assignment::set("level", expr::int(1))]);
        let ra = m.transition("route_a", &[mid], &[a]);
        m.guard(ra, expr::eq(expr::var("level"), expr::int(1)));
        let rb = m.transition("route_b", &[mid], &[b]);
        m.guard(rb, expr::ne(expr::var("level"), expr::int(1)));
        m.transition("end_a", &[a], &[]);
        m.transition("end_b", &[b], &[]);
        m.build()
    };
    let exact = run(&build(true));
    assert_eq!(
        verdicts(&exact),
        [Verdict::Holds, Verdict::Holds, Verdict::Violated]
    );
    assert_eq!(dead(&exact), [2, 4]);
    let free = run(&build(false));
    assert_eq!(verdicts(&free), [Verdict::Holds; 3]);
}

// SOUND-004: a control variable written from values that are not kept takes every value of its domain, or is unset
// (a copy of an unset variable unsets its target); a guard on it is then decided by that value, and a guard that mixes
// it with data that are not kept is open.
#[test]
fn a_control_variable_written_from_unknown_data_takes_every_value() {
    let mut m = Model::new();
    m.variable("kind", Variable::values(["a", "b", "c"]).control());
    m.variable("note", Variable::new(Type::Text));
    m.variable("total", Variable::new(Type::Int));
    let s = m.place("start", 1);
    let (mid, x, y) = (m.place("mid", 0), m.place("x", 0), m.place("y", 0));
    let init = m.transition("init", &[s], &[mid]);
    // `kind` is copied from a variable that is not kept: any of the three values, or unset.
    m.data(init, vec![Assignment::copy("kind", "note")]);
    let rx = m.transition("route_x", &[mid], &[x]);
    m.guard(
        rx,
        expr::and(
            expr::eq(expr::var("kind"), expr::text("a")),
            expr::gt(expr::var("total"), expr::int(0)),
        ),
    );
    let ry = m.transition("route_y", &[mid], &[y]);
    m.guard(ry, expr::ne(expr::var("kind"), expr::text("a")));
    m.transition("end_x", &[x], &[]);
    m.transition("end_y", &[y], &[]);
    let report = run(&m.build());
    // The instance hangs in front of the routes where `kind` is unset.
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::Holds]
    );
    let (run, _, _) = stuck(&report);
    assert_eq!(run.steps.len(), 1);
    assert_eq!(run.steps[0].choices, [("kind".to_string(), None)]);
    // Four initial states (`kind` unset, or one of three values); after `init` one state per value and unset (the
    // initial value is overwritten); `a` goes to x (the guard on `total` is open), `b` and `c` to y; each ends.
    let e = &report.exploration;
    assert!(e.exhaustive);
    assert_eq!(e.states, 4 + 4 + 3 + 3);
}

// SOUND-004: at the creation of an instance, a control variable is unset or holds any value of its domain, and each
// combination is an initial state; the run records the start data.
#[test]
fn every_combination_of_start_values_is_an_initial_state() {
    let mut m = Model::new();
    m.variable("large", Variable::new(Type::Bool).control());
    m.variable("level", Variable::range(0, 1).control());
    let s = m.place("start", 1);
    let (a, b) = (m.place("a", 0), m.place("b", 0));
    // Fires only for `large = true` and `level = 1`.
    let t = m.transition("go", &[s], &[a]);
    m.guard(
        t,
        expr::and(
            expr::var("large"),
            expr::eq(expr::var("level"), expr::int(1)),
        ),
    );
    m.transition("done", &[a], &[b]);
    m.transition("end", &[b], &[]);
    let report = run(&m.build());
    // (unset, false, true) x (unset, 0, 1) initial states, plus the way on from the only one that fires.
    assert_eq!(report.exploration.states, 9 + 3);
    assert_eq!(report.verdict(Property::Live), Verdict::Holds);
    // The nearest hang is an initial state, where no guard can be evaluated or holds; its run is the creation alone,
    // with the start data of the first of them: no variable set.
    let (run, _, _) = stuck(&report);
    assert!(run.steps.is_empty() && run.start.is_empty());
}

// SOUND-004, SOUND-012: a control variable that the configuration assumes set by the start data is never unset in an
// initial state, and the report lists the assumption; the others keep their unset start.
#[test]
fn a_variable_the_start_sets_is_never_unset_at_the_start() {
    let mut m = Model::new();
    m.variable("large", Variable::new(Type::Bool).control());
    m.variable("level", Variable::range(0, 1).control());
    let s = m.place("start", 1);
    let t = m.transition("go", &[s], &[]);
    m.guard(t, expr::var("large"));
    let process = m.build();
    let report =
        check(&process, &Configuration::default().with_start_set("large")).expect("checked");
    // (false, true) x (unset, 0, 1), plus the completed state after `go` for each value of `level`.
    assert_eq!(report.exploration.states, 6 + 3);
    assert_eq!(
        report.assumptions,
        [Assumption::ALL.as_slice(), &[Assumption::StartSets]].concat()
    );
    assert!(
        report
            .text(&Names::of(&process))
            .contains("the start data of every instance set: large")
    );
    // Only `large = false` hangs now, and the run names those start data.
    let (run, stuck_states, _) = stuck(&report);
    assert_eq!(stuck_states, 3);
    assert_eq!(run.start, [("large".to_string(), Value::Bool(false))]);
}

// DATA-005, SOUND-004: a guard that reads an unset control variable enables nothing, as in the stepper: the instance
// hangs at once where the variable is unset at the start, or where the guard is false; where the start data set it to
// true, it fires.
#[test]
fn a_guard_on_an_unset_control_variable_is_not_enabled() {
    let mut m = Model::new();
    m.variable("large", Variable::new(Type::Bool).control());
    let s = m.place("start", 1);
    let t = m.transition("go", &[s], &[]);
    m.guard(t, expr::var("large"));
    let report = run(&m.build());
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::Holds]
    );
    let (run, stuck_states, first_stuck) = stuck(&report);
    // Unset and false hang; true completes.
    assert!(run.steps.is_empty());
    assert_eq!((stuck_states, first_stuck), (2, Some(0)));
    assert_eq!(run.end.tokens, [(0, 1)]);
    assert_eq!(run.end.control, [("large".to_string(), None)]);
}

// SOUND-005: a loop that cannot be left is stuck; there is no state without a move, so the counterexample is the
// shortest run to a stuck state, here the initial one.
#[test]
fn a_loop_without_exit_is_stuck() {
    let mut m = Model::new();
    let p = m.place("p", 1);
    m.transition("spin", &[p], &[p]);
    let report = run(&m.build());
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::Holds]
    );
    let (run, stuck_states, first_stuck) = stuck(&report);
    assert!(run.steps.is_empty());
    assert_eq!((stuck_states, first_stuck), (1, Some(0)));
    assert_eq!(run.end.tokens, [(0, 1)]);
    assert_eq!(report.exploration.states, 1);
}

// SOUND-005: the part of a model that cannot complete is stuck, however long the way to it; the counterexample is the
// shortest run to a state where the instance hangs, and the first stuck state is the point of no return.
#[test]
fn the_counterexample_is_the_shortest_run_to_a_hang() {
    let mut m = Model::new();
    m.variable("total", Variable::new(Type::Int));
    let s = m.place("start", 1);
    let (ok, bad, dead_end) = (m.place("ok", 0), m.place("bad", 0), m.place("sink", 0));
    let go = m.transition("go", &[s], &[ok]);
    m.guard(go, expr::gt(expr::var("total"), expr::int(0)));
    let oops = m.transition("oops", &[s], &[bad]);
    m.guard(oops, expr::not(expr::gt(expr::var("total"), expr::int(0))));
    m.transition("finish", &[ok], &[]);
    // From `bad`, two more steps lead to a place nobody reads.
    let mid = m.place("mid", 0);
    m.transition("slide", &[bad], &[mid]);
    m.transition("drop", &[mid], &[dead_end]);
    let report = run(&m.build());
    assert_eq!(verdicts(&report)[0], Verdict::Violated);
    let (run, stuck_states, first_stuck) = stuck(&report);
    let names: Vec<usize> = run.steps.iter().map(|s| s.transition).collect();
    assert_eq!(names, [1, 3, 4]);
    // The branch is open: the guard reads data that the check does not keep.
    assert!(run.steps[0].open_guard);
    assert_eq!(run.end.tokens, [(dead_end, 1)]);
    // `bad`, `mid` and `sink` are stuck; the way into the trap starts with `oops`.
    assert_eq!((stuck_states, first_stuck), (3, Some(1)));
}

// SOUND-006, SOUND-011: and-split, then two edges that merge into one place without synchronising (and-xor error): a
// place holds two tokens. The finding stands; the other properties are not decided (SOUND-008).
#[test]
fn an_and_split_into_an_xor_merge_is_unsafe() {
    let mut m = Model::new();
    let s = m.place("start", 1);
    let (a, b, merge) = (m.place("a", 0), m.place("b", 0), m.place("merge", 0));
    let split = m.transition("split", &[s], &[a, b]);
    let ma = m.transition("merge_a", &[a], &[merge]);
    let mb = m.transition("merge_b", &[b], &[merge]);
    m.transition("end", &[merge], &[]);
    let report = run(&m.build());
    assert_eq!(
        verdicts(&report),
        [Verdict::Unknown, Verdict::Violated, Verdict::Unknown]
    );
    let finding = &report.property(Property::Safe).findings[0];
    let Finding::Unsafe {
        place,
        tokens,
        counterexample,
    } = finding
    else {
        panic!("expected an unsafe finding, got {finding:?}");
    };
    assert_eq!((*place, *tokens), (merge, 2));
    let steps: Vec<usize> = counterexample.steps.iter().map(|s| s.transition).collect();
    assert_eq!(steps, [split, ma, mb]);
    assert_eq!(counterexample.end.tokens, [(merge, 2)]);
    assert_eq!(report.exploration.unsafe_states, 1);
    assert!(!report.exploration.exhaustive);
    assert!(!report.exploration.budget_reached);
    for p in [Property::Complete, Property::Live] {
        assert_eq!(
            report.property(p).findings,
            [Finding::Unknown {
                reason: Reason::Unsafe,
                states: report.exploration.states
            }]
        );
    }
}

// SOUND-006: a place with two tokens in the initial marking, and a transition that produces two at once.
#[test]
fn two_tokens_in_a_place_are_a_finding() {
    let mut m = Model::new();
    let p = m.place("p", 2);
    m.transition("eat", &[p], &[]);
    let report = run(&m.build());
    let Finding::Unsafe {
        place,
        tokens,
        counterexample,
    } = &report.property(Property::Safe).findings[0]
    else {
        panic!("expected an unsafe finding");
    };
    assert_eq!((*place, *tokens), (0, 2));
    assert!(counterexample.steps.is_empty());
    // The first state is the only one: it is not explored further.
    assert_eq!(report.exploration.states, 1);

    let mut m = Model::new();
    let s = m.place("start", 1);
    let q = m.place("q", 0);
    let t = m.transition("double", &[s], &[q, q]);
    m.transition("eat", &[q], &[]);
    let report = run(&m.build());
    let Finding::Unsafe {
        tokens,
        counterexample,
        ..
    } = &report.property(Property::Safe).findings[0]
    else {
        panic!("expected an unsafe finding");
    };
    assert_eq!(*tokens, 2);
    assert_eq!(counterexample.steps.len(), 1);
    assert_eq!(counterexample.steps[0].transition, t);
}

/// An and-split into `k` branches whose ends put their tokens into one counter, and a join that takes `k` tokens from
/// it with one weighted edge, as the counter of a partial join does (TRANS-031); the counter has capacity `capacity`.
/// With `twice`, the first branch can deliver a second token. Returns the process and the counter.
fn counter(k: usize, capacity: usize, twice: bool) -> (Process, usize) {
    let mut m = Model::new();
    let s = m.place("start", 1);
    let branches: Vec<usize> = (0..k).map(|i| m.place(&format!("b{i}"), 0)).collect();
    let real = m.place("real", 0);
    let end = m.place("end", 0);
    m.capacity(real, capacity);
    m.transition("split", &[s], &branches);
    for (i, &b) in branches.iter().enumerate() {
        m.transition(&format!("arrive{i}"), &[b], &[real]);
    }
    if twice {
        m.transition("arrive_twice", &[branches[0]], &[real, real]);
    }
    m.transition("join", &vec![real; k], &[end]);
    m.transition("finish", &[end], &[]);
    (m.build(), real)
}

// SOUND-006, EXEC-010: a counter with capacity K holds up to K tokens and is safe; the same net with the default
// capacity 1 is reported, at the second token in the counter.
#[test]
fn a_counter_with_capacity_k_is_safe() {
    for k in [2, 3, 5] {
        let (process, real) = counter(k, k, false);
        let report = run(&process);
        assert_eq!(
            verdicts(&report),
            [Verdict::Holds, Verdict::Holds, Verdict::Holds],
            "k = {k}"
        );
        assert_eq!(report.exploration.unsafe_states, 0);
        assert!(report.exploration.exhaustive);

        let mut process = process;
        process.capacities[real] = 1;
        let report = run(&process);
        let Finding::Unsafe { place, tokens, .. } = &report.property(Property::Safe).findings[0]
        else {
            panic!("expected an unsafe finding");
        };
        assert_eq!((*place, *tokens), (real, 2), "k = {k}");
    }
}

// SOUND-006, EXEC-010: a counter over its capacity stays `E-SOUND-UNSAFE`: a branch that delivers twice puts one token
// more into the counter than its K branches can bring.
#[test]
fn a_place_over_its_capacity_is_reported() {
    let (process, real) = counter(2, 2, true);
    let report = run(&process);
    assert_eq!(report.property(Property::Safe).verdict, Verdict::Violated);
    let finding = &report.property(Property::Safe).findings[0];
    assert_eq!(finding.code(), "E-SOUND-UNSAFE");
    let Finding::Unsafe {
        place,
        tokens,
        counterexample,
    } = finding
    else {
        panic!("expected an unsafe finding, got {finding:?}");
    };
    assert_eq!((*place, *tokens), (real, 3));
    assert_eq!(counterexample.end.tokens, [(real, 3)]);
    // The capacity is that of the description: a counter of capacity 3 takes the double delivery.
    let mut process = process;
    process.capacities[real] = 3;
    assert_eq!(
        run(&process).property(Property::Safe).verdict,
        Verdict::Holds
    );
}

// The explorer takes only a capacity of at least 1 for every place (EXEC-010).
#[test]
fn capacities_that_do_not_fit_the_net_are_refused() {
    let (mut process, real) = counter(2, 2, false);
    process.capacities[real] = 0;
    assert!(matches!(
        check(&process, &Configuration::default()),
        Err(CheckError::Description(_))
    ));
    process.capacities.pop();
    assert!(matches!(
        check(&process, &Configuration::default()),
        Err(CheckError::Description(_))
    ));
}

/// A net that, after an open choice, either hangs at once or fans out into `n` parallel branches that all complete.
fn fan_out(n: usize) -> Process {
    let mut m = Model::new();
    m.variable("total", Variable::new(Type::Int));
    let s = m.place("start", 1);
    let (sink, fan) = (m.place("sink", 0), m.place("fan", 0));
    let hang = m.transition("hang", &[s], &[sink]);
    m.guard(hang, expr::gt(expr::var("total"), expr::int(0)));
    let go = m.transition("go", &[s], &[fan]);
    m.guard(go, expr::not(expr::gt(expr::var("total"), expr::int(0))));
    let branches: Vec<usize> = (0..n).map(|i| m.place(&format!("a{i}"), 0)).collect();
    m.transition("split", &[fan], &branches);
    for (i, a) in branches.iter().enumerate() {
        m.transition(&format!("work{i}"), &[*a], &[]);
    }
    m.build()
}

// SOUND-008: when the budget is reached, a verdict is unknown, never holds; a finding that does not need the rest of
// the graph stands (a state without a move that is not complete).
#[test]
fn the_budget_makes_verdicts_unknown_and_keeps_certain_findings() {
    let process = fan_out(10);
    let report = check(&process, &Configuration::default().with_budget(20)).unwrap();
    let e = &report.exploration;
    assert_eq!(e.states, 20);
    assert!(e.budget_reached && !e.exhaustive);
    // The hang is found at depth 1, before the budget runs out.
    assert_eq!(report.verdict(Property::Complete), Verdict::Violated);
    let (run, stuck_states, first_stuck) = stuck(&report);
    assert_eq!(run.steps.len(), 1);
    assert_eq!(run.steps[0].transition, 0);
    // Only the states without a move are certain; the shortest run to any stuck state is not known.
    assert_eq!((stuck_states, first_stuck), (1, None));
    for p in [Property::Safe, Property::Live] {
        assert_eq!(report.verdict(p), Verdict::Unknown);
        assert_eq!(
            report.property(p).findings,
            [Finding::Unknown {
                reason: Reason::Budget,
                states: 20
            }]
        );
    }
    // Without the hang, nothing is found and nothing holds.
    let mut sound = fan_out(10);
    sound.description.transitions[0].guard = Some(expr::boolean(false));
    let report = check(&sound, &Configuration::default().with_budget(20)).unwrap();
    assert_eq!(verdicts(&report), [Verdict::Unknown; 3]);
    // The profile decides the budget unless it is overridden.
    assert_eq!(Configuration::new(Profile::Standard).budget(), 200_000);
    assert_eq!(Configuration::default().with_budget(7).budget(), 7);
}

// SOUND-008, SOUND-009: a net of twelve parallel branches has a few thousand states, well inside the budget of the
// default profile; the check decides.
#[test]
fn parallel_branches_fit_the_default_budget() {
    let mut sound = fan_out(12);
    sound.description.transitions[0].guard = Some(expr::boolean(false));
    let report = run(&sound);
    // start; fan; 2^12 marks of the branches (the last one is complete).
    assert_eq!(report.exploration.states, 2 + (1 << 12));
    assert_eq!(report.verdict(Property::Complete), Verdict::Holds);
    assert_eq!(report.verdict(Property::Safe), Verdict::Holds);
    // `hang` is dead now (its guard is false).
    assert_eq!(report.verdict(Property::Live), Verdict::Violated);
    assert_eq!(dead(&report), [0]);
}

// SOUND-008: a budget that equals the number of states is enough: the search ends before it needs a state more.
#[test]
fn a_budget_that_just_suffices_decides() {
    let process = sequence();
    let exact = check(&process, &Configuration::default().with_budget(3)).unwrap();
    assert_eq!(verdicts(&exact), [Verdict::Holds; 3]);
    let short = check(&process, &Configuration::default().with_budget(2)).unwrap();
    assert_eq!(verdicts(&short), [Verdict::Unknown; 3]);
    assert_eq!(short.exploration.states, 2);
}

// SOUND-003: an effect is answered or, where a transition catches its failure, fails, and a timer expires, in any
// order.
#[test]
fn the_environment_answers_effects_and_expires_timers_in_any_order() {
    let build = |catch_timer: bool| {
        let mut m = Model::new();
        let ready = m.place("ready", 1);
        let (busy, done) = (m.place("busy", 0), m.place("done", 0));
        let (result, failure, timer) = (m.inbox("result"), m.inbox("failure"), m.inbox("timer"));
        let begin = m.transition("begin", &[ready], &[busy]);
        m.effect(begin, result, failure, &[]);
        m.timer(begin, timer, 50);
        m.transition("finish", &[busy, result], &[done]);
        m.transition("fail", &[busy, failure], &[done]);
        if catch_timer {
            m.transition("late", &[timer], &[]);
        }
        m.transition("end", &[done], &[]);
        m.build()
    };
    let report = run(&build(true));
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    // The failure is caught here, so it is a move and `fail` fires; no hint.
    assert!(report.hints.is_empty());
    // The timer and the answer commute: ready; busy with the effect open, answered or failed and the timer open,
    // expired or taken (3 x 3); done with the timer in one of its three states; ended, likewise.
    assert_eq!(report.exploration.states, 1 + 9 + 3 + 3);

    // The expiry of a timer that nobody takes leaves a token behind: the instance hangs.
    let report = run(&build(false));
    assert_eq!(report.verdict(Property::Complete), Verdict::Violated);
    let (run, _, _) = stuck(&report);
    assert!(run.steps.iter().any(|s| s.kind == StepKind::Expire));
    assert!(
        run.steps
            .iter()
            .any(|s| matches!(s.kind, StepKind::Answer | StepKind::Fail))
    );
}

// SOUND-003, TRANS-010: the failure of a task whose failure no transition consumes is not a move, and a hint says so;
// where a transition consumes it, the failure path is explored and a failure that leads nowhere is a finding.
#[test]
fn a_failure_is_a_move_only_where_a_catcher_exists() {
    let build = |catcher: bool| {
        let mut m = Model::new();
        let ready = m.place("ready", 1);
        let (busy, done, trap) = (m.place("busy", 0), m.place("done", 0), m.place("trap", 0));
        let (result, failure) = (m.inbox("result"), m.inbox("failure"));
        let begin = m.transition("begin", &[ready], &[busy]);
        m.effect(begin, result, failure, &[]);
        m.transition("finish", &[busy, result], &[done]);
        if catcher {
            // The catcher leaves the token in a place nobody takes from: the instance hangs after a failure.
            m.transition("catch", &[busy, failure], &[trap]);
        }
        m.transition("end", &[done], &[]);
        m.build()
    };
    let uncaught = run(&build(false));
    assert_eq!(verdicts(&uncaught), [Verdict::Holds; 3]);
    assert_eq!(
        uncaught.hints,
        [Hint::Failure {
            transition: 0,
            request: 0
        }]
    );
    let caught = run(&build(true));
    assert_eq!(
        verdicts(&caught),
        [Verdict::Violated, Verdict::Holds, Verdict::Holds]
    );
    assert!(caught.hints.is_empty());
    let (run, _, _) = stuck(&caught);
    let kinds: Vec<StepKind> = run.steps.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [StepKind::Fire, StepKind::Fail, StepKind::Fire]);
    assert_eq!(run.end.tokens, [(3, 1)]);
}

// SOUND-003: open timers expire in any order, with no durations: both orders of two timers are explored.
#[test]
fn open_timers_expire_in_any_order() {
    let mut m = Model::new();
    let ready = m.place("ready", 1);
    let (t1, t2) = (m.inbox("timer1"), m.inbox("timer2"));
    let begin = m.transition("begin", &[ready], &[]);
    m.timer(begin, t1, 10);
    m.timer(begin, t2, 20);
    m.transition("late1", &[t1], &[]);
    m.transition("late2", &[t2], &[]);
    let report = run(&m.build());
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    // ready; then each timer is open, expired or taken (3 x 3). The longer timer may expire first.
    assert_eq!(report.exploration.states, 1 + 9);
}

// SOUND-006, SOUND-008: a state over the bound does not hide a flaw that is certain by itself: a state without a move
// that is not complete makes `P-COMPLETE` violated although the graph is not whole; `P-LIVE` stays unknown.
#[test]
fn an_unsafe_state_and_a_hang_are_both_findings() {
    let mut m = Model::new();
    m.variable("total", Variable::new(Type::Int));
    let s = m.place("start", 1);
    let (sink, q) = (m.place("sink", 0), m.place("q", 0));
    let hang = m.transition("hang", &[s], &[sink]);
    m.guard(hang, expr::gt(expr::var("total"), expr::int(0)));
    let double = m.transition("double", &[s], &[q, q]);
    m.guard(
        double,
        expr::not(expr::gt(expr::var("total"), expr::int(0))),
    );
    m.transition("eat", &[q], &[]);
    let report = run(&m.build());
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Violated, Verdict::Unknown]
    );
    let (run, stuck_states, first_stuck) = stuck(&report);
    assert_eq!(run.steps.len(), 1);
    assert_eq!((stuck_states, first_stuck), (1, None));
}

// SOUND-004, SOUND-011: the counterexample records the start data of the initial state it runs from: here the hang
// exists only where the start data set `x` to true.
#[test]
fn a_counterexample_records_its_start_data() {
    let mut m = Model::new();
    m.variable("x", Variable::new(Type::Bool).control());
    let s = m.place("start", 1);
    let sink = m.place("sink", 0);
    let t = m.transition("trap", &[s], &[sink]);
    m.guard(t, expr::var("x"));
    m.transition("way_out", &[s], &[]);
    let report = run(&m.build());
    assert_eq!(report.verdict(Property::Complete), Verdict::Violated);
    let (run, _, _) = stuck(&report);
    assert_eq!(run.start, [("x".to_string(), Value::Bool(true))]);
    assert_eq!(run.steps.len(), 1);
    assert_eq!(run.steps[0].transition, t);
    assert!(
        report
            .text(&Default::default())
            .contains("start with x=Bool(true)")
    );
}

// SOUND-004, EXEC-003: a write of a known value outside the domain of its variable fails the check of the schema, so
// the firing is not enabled, as in the stepper.
#[test]
fn a_known_write_outside_the_domain_is_not_enabled() {
    let mut m = Model::new();
    m.variable("level", Variable::range(0, 2).control());
    let s = m.place("start", 1);
    let t = m.transition("raise", &[s], &[]);
    m.data(t, vec![Assignment::set("level", expr::int(5))]);
    let report = run(&m.build());
    assert_eq!(report.verdict(Property::Complete), Verdict::Violated);
    assert_eq!(dead(&report), [0]);
}

// SOUND-008: a budget of zero creates no state, and a budget below the number of initial states cuts them off; both
// leave every verdict unknown.
#[test]
fn a_small_budget_decides_nothing() {
    let none = check(&sequence(), &Configuration::default().with_budget(0)).unwrap();
    assert_eq!(none.exploration.states, 0);
    assert!(none.exploration.budget_reached && !none.exploration.exhaustive);
    assert_eq!(verdicts(&none), [Verdict::Unknown; 3]);

    let mut m = Model::new();
    m.variable("a", Variable::range(0, 4).control());
    m.place("start", 1);
    let many = check(&m.build(), &Configuration::default().with_budget(3)).unwrap();
    // Six initial states (unset or 0 to 4); three are created. Each has no move and a token: a hang, which is certain.
    assert_eq!(many.exploration.states, 3);
    assert_eq!(
        verdicts(&many),
        [Verdict::Violated, Verdict::Unknown, Verdict::Unknown]
    );

    let one = check(&sequence(), &Configuration::default().with_budget(1)).unwrap();
    assert_eq!(one.exploration.states, 1);
    assert_eq!(verdicts(&one), [Verdict::Unknown; 3]);
    assert_eq!(Configuration::new(Profile::Quick).budget(), 20_000);
    assert_eq!(Configuration::new(Profile::Thorough).budget(), 2_000_000);
}

// SOUND-010: a property under the policy `Skip` has the verdict `NotChecked`; the others are decided as before. If
// every property is skipped, nothing is explored.
#[test]
fn a_skipped_property_is_not_checked() {
    let (process, _) = xor_and_error(false);
    let config = Configuration::default().with_policy(Property::Live, Policy::Skip);
    let report = check(&process, &config).unwrap();
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::NotChecked]
    );
    assert!(report.property(Property::Live).findings.is_empty());
    assert_eq!(report.property(Property::Live).policy, Policy::Skip);

    let mut all = Configuration::default();
    for p in Property::ALL {
        all = all.with_policy(p, Policy::Skip);
    }
    assert!(all.all_skipped());
    let report = check(&process, &all).unwrap();
    assert_eq!(verdicts(&report), [Verdict::NotChecked; 3]);
    assert_eq!(report.exploration.states, 0);
}

// SOUND-001: input that is not a process the check can take is an error, not a finding: two requests that answer into
// one inbox place are not told apart by the abstract state.
#[test]
fn input_the_check_cannot_take_is_an_error() {
    let mut m = Model::new();
    let s = m.place("start", 2);
    let (r, f) = (m.inbox("result"), m.inbox("failure"));
    let a = m.transition("a", &[s], &[]);
    m.effect(a, r, f, &[]);
    let b = m.transition("b", &[s], &[]);
    m.effect(b, r, f, &[]);
    assert!(matches!(
        check(&m.build(), &Configuration::default()),
        Err(CheckError::Unsupported(_))
    ));

    // A control variable needs a finite domain (DATA-001).
    let mut m = Model::new();
    m.variable("n", Variable::new(Type::Int).control());
    m.place("start", 1);
    assert!(matches!(
        check(&m.build(), &Configuration::default()),
        Err(CheckError::Description(_))
    ));

    // The initial marking must have one count per place.
    let mut p = sequence();
    p.counts.pop();
    assert!(matches!(
        check(&p, &Configuration::default()),
        Err(CheckError::Initial(_))
    ));
}

/// An event-based gateway: after `enter`, the first of the messages `a` and `b` that arrives decides the branch, and
/// taking one resets the other's place (NET-010). Returns the process and the transitions
/// `[enter, catch_a, catch_b, end_a, end_b]`.
fn gateway() -> (Process, [usize; 5]) {
    let mut m = Model::new();
    let start = m.place("start", 1);
    let (wait, a, b) = (m.place("wait", 0), m.place("a", 0), m.place("b", 0));
    let msg_a = m.message_place("msg_a", "a", &[]);
    let msg_b = m.message_place("msg_b", "b", &[]);
    let enter = m.transition("enter", &[start], &[wait]);
    let catch_a = m.transition("catch_a", &[wait, msg_a], &[a]);
    m.withdraw(catch_a, msg_b);
    let catch_b = m.transition("catch_b", &[wait, msg_b], &[b]);
    m.withdraw(catch_b, msg_a);
    let end_a = m.transition("end_a", &[a], &[]);
    let end_b = m.transition("end_b", &[b], &[]);
    (m.build(), [enter, catch_a, catch_b, end_a, end_b])
}

// SOUND-003, SOUND-004, EXEC-006, EXEC-007, NET-010: an event-based gateway with two message exits is sound. A message
// may arrive at any time while the instance is not complete, also before the gateway is reached, and a message that is
// left in its place when the instance completes stays (EXEC-007).
#[test]
fn an_event_based_gateway_is_sound() {
    let (process, [enter, catch_a, catch_b, end_a, end_b]) = gateway();
    let report = run(&process);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    // Five stages (start, wait, a, b, and complete) times the four sets of waiting messages: every message can wait in
    // every stage, and the complete states differ in what is left in the message places.
    assert_eq!(report.exploration.states, 20);
    assert!(report.exploration.exhaustive);
    // Every transition fires; messages are no transitions.
    assert!(dead(&report).is_empty());
    let _ = (enter, catch_a, catch_b, end_a, end_b);
}

// SOUND-005, SOUND-011, EXEC-006: a catch whose message leads into a place nobody takes from is stuck from the moment
// the instance waits for the message: the shortest run to where it hangs ends before the message, and the end state
// shows the catch waiting for the message place. The run through the message is stuck too, and reaches the sink.
#[test]
fn a_catch_that_leads_nowhere_is_stuck() {
    let mut m = Model::new();
    let start = m.place("start", 1);
    let (wait, sink) = (m.place("wait", 0), m.place("sink", 0));
    let msg = m.message_place("msg", "go", &[]);
    m.transition("enter", &[start], &[wait]);
    let catch = m.transition("catch", &[wait, msg], &[sink]);
    let report = run(&m.build());
    assert_eq!(report.verdict(Property::Complete), Verdict::Violated);
    let (run, stuck_states, first_stuck) = stuck(&report);
    let kinds: Vec<StepKind> = run.steps.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [StepKind::Fire]);
    assert_eq!(run.end.tokens, [(wait, 1)]);
    assert_eq!(run.end.waiting.len(), 1);
    assert_eq!(run.end.waiting[0].transition, catch);
    assert_eq!(run.end.waiting[0].missing, [msg]);
    // Every state is stuck: start, wait and sink, each with and without the message waiting.
    assert_eq!((stuck_states, first_stuck), (6, Some(0)));
}

/// An event-based gateway between a message and a timer: the timer is requested when the gateway is entered, taking
/// the message withdraws the timer's place (closing its entry), and the timeout withdraws the message's place.
fn gateway_with_timer() -> Process {
    let mut m = Model::new();
    let start = m.place("start", 1);
    let (wait, a, b) = (m.place("wait", 0), m.place("a", 0), m.place("b", 0));
    let msg = m.message_place("msg", "a", &[]);
    let timer = m.inbox("timer");
    let enter = m.transition("enter", &[start], &[wait]);
    m.timer(enter, timer, 1_000);
    let catch = m.transition("catch", &[wait, msg], &[a]);
    m.withdraw(catch, timer);
    let timeout = m.transition("timeout", &[wait, timer], &[b]);
    m.withdraw(timeout, msg);
    m.transition("end_a", &[a], &[]);
    m.transition("end_b", &[b], &[]);
    m.build()
}

// SOUND-003, FIRE-012, NET-010: taking one exit of a gateway closes the entry of the timer the other exit waits for,
// so that no expiry is explored after it; the model is sound, and every exit fires.
#[test]
fn a_gateway_between_a_message_and_a_timer_closes_the_timer() {
    let report = run(&gateway_with_timer());
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    // Nothing is left behind: a state with an open timer entry has no timer token in its place, and a timeout leaves
    // no entry open. A leftover would make `P-COMPLETE` fail, since a timer token nobody takes hangs the instance.
    assert!(dead(&report).is_empty());
    // start and wait (the timer open, or its token waiting; the message waiting or not) are 2 + 2 x 2 states; each
    // exit with and without the message waiting is 2 + 2; the complete states are 2 more (the message left or not).
    // A withdrawn entry that stayed open in the key would show as more states.
    assert_eq!(report.exploration.states, 2 + 4 + 2 + 2 + 2);
}

// SOUND-003, FIRE-012, NET-010: a firing that resets the result and failure places of an open effect closes its entry,
// so that it cannot be answered afterwards; the answer that came first stays a token that the reset removes.
#[test]
fn a_reset_closes_an_open_effect() {
    let mut m = Model::new();
    let start = m.place("start", 1);
    let (busy, done, cancelled) = (
        m.place("busy", 0),
        m.place("done", 0),
        m.place("cancelled", 0),
    );
    let (result, failure) = (m.inbox("result"), m.inbox("failure"));
    let cancel_msg = m.message_place("cancel_msg", "cancel", &[]);
    let begin = m.transition("begin", &[start], &[busy]);
    m.effect(begin, result, failure, &[]);
    m.transition("finish", &[busy, result], &[done]);
    let cancel = m.transition("cancel", &[busy, cancel_msg], &[cancelled]);
    m.withdraw(cancel, result);
    m.withdraw(cancel, failure);
    m.transition("end", &[done], &[]);
    m.transition("end_cancelled", &[cancelled], &[]);
    let report = run(&m.build());
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    // start, busy with the effect open, busy with its result, done, cancelled and complete, each with the cancel
    // message waiting or not. The reset closes the entry and removes the result token.
    assert_eq!(report.exploration.states, 12);
}

// SOUND-001: two message places with one name are an input error, since the stepper picks the place by name.
#[test]
fn two_message_places_of_one_name_are_an_input_error() {
    let mut m = Model::new();
    let start = m.place("start", 1);
    let (a, b) = (
        m.message_place("a", "go", &[]),
        m.message_place("b", "go", &[]),
    );
    m.transition("t", &[start, a], &[]);
    m.transition("u", &[start, b], &[]);
    assert!(matches!(
        check(&m.build(), &Configuration::default()),
        Err(CheckError::Description(_))
    ));
}

// SOUND-001, SOUND-012, SOUND-008: the report of a model with messages, failures and a reset is deterministic, and a
// budget that cuts it off decides nothing.
#[test]
fn a_report_with_messages_is_deterministic_and_the_budget_applies() {
    let first = run(&gateway().0);
    for _ in 0..3 {
        assert_eq!(run(&gateway().0), first);
    }
    let cut = check(&gateway().0, &Configuration::default().with_budget(6)).unwrap();
    assert_eq!(cut.exploration.states, 6);
    assert_eq!(verdicts(&cut), [Verdict::Unknown; 3]);
}

// SOUND-007: an exit of a gateway that waits for a result nobody requests is dead, and the gateway is still sound.
#[test]
fn a_gateway_with_a_dead_exit_is_reported() {
    let mut m = Model::new();
    let start = m.place("start", 1);
    let (wait, a, c, ghost) = (
        m.place("wait", 0),
        m.place("a", 0),
        m.place("c", 0),
        m.place("ghost", 0),
    );
    let msg = m.message_place("msg", "a", &[]);
    let (result, failure) = (m.inbox("result"), m.inbox("failure"));
    m.transition("enter", &[start], &[wait]);
    let catch = m.transition("catch", &[wait, msg], &[a]);
    m.withdraw(catch, result);
    // The effect that would answer into `result` is requested by a transition that never fires: nothing is in `ghost`.
    let never = m.transition("never", &[ghost], &[]);
    m.effect(never, result, failure, &[]);
    let exit_c = m.transition("exit_c", &[wait, result], &[c]);
    m.withdraw(exit_c, msg);
    m.transition("end_a", &[a], &[]);
    m.transition("end_c", &[c], &[]);
    let process = m.build();
    let report = run(&process);
    assert_eq!(
        verdicts(&report),
        [Verdict::Holds, Verdict::Holds, Verdict::Violated]
    );
    assert_eq!(dead(&report), [never, exit_c, 5]);
    let diagnostics = report.diagnostics(&process);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "W-SOUND-DEAD" && d.origin.node == "exit_c" && d.trace.is_empty())
    );
    assert!(
        diagnostics
            .iter()
            .filter(|d| d.code == "W-SOUND-DEAD")
            .all(|d| d.trace.is_empty())
    );
}

// SOUND-004, DATA-007: a message that may write a control variable chooses its value, or writes none; a guard on the
// variable after the catch is decided by it.
#[test]
fn a_message_chooses_the_control_variables_it_writes() {
    let mut m = Model::new();
    m.variable("answer", Variable::values(["yes", "no"]).control());
    let start = m.place("start", 1);
    let (wait, yes, no) = (m.place("wait", 0), m.place("yes", 0), m.place("no", 0));
    let msg = m.message_place("msg", "reply", &["answer"]);
    m.transition("enter", &[start], &[wait]);
    let got = m.transition("got", &[wait, msg], &[yes, no]);
    let _ = got;
    let take_yes = m.transition("take_yes", &[yes], &[]);
    m.guard(take_yes, expr::eq(expr::var("answer"), expr::text("yes")));
    let take_no = m.transition("take_no", &[no], &[]);
    m.guard(take_no, expr::eq(expr::var("answer"), expr::text("no")));
    let process = m.build();
    let report = run(&process);
    // After the message, `answer` can be unset (the message wrote none and the start data set none), and then neither
    // branch can be taken; the check finds that run. Both branches are possible with the values the message writes.
    assert_eq!(report.verdict(Property::Complete), Verdict::Violated);
    assert_eq!(report.verdict(Property::Live), Verdict::Holds);
    let (run, _, _) = stuck(&report);
    assert!(run.steps.iter().any(|s| s.kind == StepKind::Message));
    let text = report.text(&Names::of(&process));
    assert!(text.contains("message for \"reply\""), "{text}");
}
