//! The model check on cancel, failures and errors: models in the notation, translated by the compiler and checked. A
//! cancel is a firing with a reset (EXEC-004), so the explorer takes it from the reference stepper like any firing; a
//! failure is a move of the environment where a catcher exists (SOUND-003). The cases are part of the catalogue of
//! known flaws: each names the finding the check must report, and the sound models next to them show that the cancel,
//! the catcher and terminate leave nothing behind.

mod common;

use common::Model;
use getriebe_check::{
    Configuration, Counterexample, Finding, Hint, Names, Process, Property, Report, StepKind,
    Verdict, check,
};
use getriebe_compiler::{Code, Source, compile};
use std::path::Path;

/// The one process of `text`, compiled.
fn compiled(text: &str) -> Process {
    let source = Source {
        file: "p.getriebe",
        text,
    };
    let mut bundle = compile(&[source]).unwrap_or_else(|d| {
        panic!(
            "{}",
            d.iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    assert_eq!(bundle.processes.len(), 1);
    bundle.processes.remove(0)
}

fn run(process: &Process) -> Report {
    let report = check(process, &Configuration::default()).expect("the process can be checked");
    assert!(report.exploration.exhaustive, "the search did not end");
    report
}

fn verdicts(report: &Report) -> [Verdict; 3] {
    [
        report.verdict(Property::Complete),
        report.verdict(Property::Safe),
        report.verdict(Property::Live),
    ]
}

/// The names of the transitions that no move fires (`W-SOUND-DEAD`).
fn dead(process: &Process, report: &Report) -> Vec<String> {
    let names = Names::of(process);
    report
        .property(Property::Live)
        .findings
        .iter()
        .map(|f| match f {
            Finding::Dead { transition } => names.transition(*transition),
            other => panic!("expected a dead transition, got {other:?}"),
        })
        .collect()
}

/// The counterexample of the one `E-SOUND-STUCK` finding.
fn stuck(report: &Report) -> &Counterexample {
    match report.property(Property::Complete).findings.as_slice() {
        [Finding::Stuck { counterexample, .. }] => counterexample,
        other => panic!("expected one stuck finding, got {other:?}"),
    }
}

/// The steps of a run as `kind transition`, with the names of the process.
fn steps(process: &Process, run: &Counterexample) -> Vec<String> {
    let names = Names::of(process);
    run.steps
        .iter()
        .map(|s| {
            let kind = match s.kind {
                StepKind::Fire => "fire",
                StepKind::Answer => "answer",
                StepKind::Fail => "fail",
                StepKind::Expire => "expire",
                StepKind::Message => "message",
            };
            format!("{kind} {}", names.transition(s.transition))
        })
        .collect()
}

/// The names of the transitions whose requests have an `I-SOUND-FAILURE` hint.
fn uncaught(process: &Process, report: &Report) -> Vec<String> {
    let names = Names::of(process);
    report
        .hints
        .iter()
        .map(|h| match h {
            Hint::Failure { transition, .. } => names.transition(*transition),
        })
        .collect()
}

/// Sub-process `pay` with two tasks in parallel and an interrupting deadline `late`.
const DEADLINE: &str = "process p
start s
subprocess pay
  start ps
  and f
  service a
  service b
  and j
  end pe
  ps -> f
  f -> a -> j
  f -> b -> j
  j -> pe
boundary late timer \"PT1H\" on pay
service remind
end paid
end expired
s -> pay -> paid
late -> remind -> expired
";

// SOUND-003, CONC-011, TRANS-018: the deadline races with the answers of both tasks of the scope;
// every order is explored, each way out of the scope fires, and none leaves a token or an open entry behind. The
// cancel is a firing of the stepper: the check adds no step for it.
#[test]
fn a_deadline_on_a_sub_process_is_sound_in_every_order() {
    let process = compiled(DEADLINE);
    let report = run(&process);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    // The cancel and the normal end both fire, and so does the end of a task whose answer came before the deadline.
    assert_eq!(dead(&process, &report), Vec::<String>::new());
    // No task has a catcher: each failure is a hint, not a move.
    assert_eq!(
        uncaught(&process, &report),
        ["a.start", "b.start", "remind.start"]
    );
}

// SOUND-005, SOUND-007, TRANS-018. Catalogue: a boundary event whose way out leads nowhere. The deadline and the normal
// end of the sub-process are alternatives, and an `and` join waits for both: every run hangs at the join. The shortest
// run to the hang is the cancel at once, and the join never fires.
#[test]
fn a_boundary_event_joined_with_its_host_is_stuck() {
    let process = compiled(
        "process p
start s
subprocess pay
  start ps
  service a
  end pe
  ps -> a -> pe
boundary late timer \"PT1H\" on pay
and j
end e
s -> pay -> j
late -> j
j -> e
",
    );
    let report = run(&process);
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::Violated]
    );
    assert_eq!(dead(&process, &report), ["j", "e"]);
    let run = stuck(&report);
    assert_eq!(
        steps(&process, run),
        ["fire pay.entry", "expire pay.entry", "fire late"]
    );
}

// SOUND-005, TRANS-017. Catalogue: the same flaw behind a deadline at a task: every run hangs at the join, and the
// shortest is the normal end of the task.
#[test]
fn a_deadline_at_a_task_joined_with_its_task_is_stuck() {
    let process = compiled(
        "process p
start s
service a
boundary late timer \"PT1H\" on a
and j
end e
s -> a -> j
late -> j
j -> e
",
    );
    let report = run(&process);
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::Violated]
    );
    assert_eq!(dead(&process, &report), ["j", "e"]);
    assert_eq!(
        steps(&process, stuck(&report)),
        ["fire a.start", "answer a.start", "fire a.done"]
    );
}

// SOUND-003, TRANS-021: a task with a catcher may fail. The failure path is explored like any other: the
// catcher fires only after a failure, and the task has no `I-SOUND-FAILURE` hint; the task without a catcher has one.
#[test]
fn a_failure_is_explored_where_a_catcher_exists() {
    let process = compiled(
        "process p
start s
service a
boundary oops error on a
service b
service fix
end e
end handled
s -> a -> b -> e
oops -> fix -> handled
",
    );
    let report = run(&process);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    assert_eq!(dead(&process, &report), Vec::<String>::new());
    assert_eq!(uncaught(&process, &report), ["b.start", "fix.start"]);
}

// SOUND-003, SOUND-005. Catalogue: a failure that leads nowhere. The way out of the catcher runs into a loop without an
// exit: the runs through the failure, and only those, never complete. Without the failure as a move of the environment
// the check would find no stuck state, only the catcher and the loop dead.
#[test]
fn a_failure_path_that_leads_nowhere_is_stuck() {
    let process = compiled(
        "process p
start s
service a
boundary oops error on a
xor again
service fix
end e
s -> a -> e
oops -> again -> fix -> again
",
    );
    let report = run(&process);
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::Holds]
    );
    let run = stuck(&report);
    let steps = steps(&process, run);
    assert!(steps.contains(&"fail a.start".to_string()), "{steps:?}");
}

/// A failure inside two sub-processes, caught by a catch-all at the outer one (TRANS-021).
const NESTED_FAILURE: &str = "process p
start s
subprocess outer
  start os
  subprocess inner
    start is
    service a
    end ie
    is -> a -> ie
  service more
  end oe
  os -> inner -> more -> oe
boundary any error on outer
boundary late timer \"PT1H\" on outer
end done
end failed
end expired
s -> outer -> done
any -> failed
late -> expired
";

// SOUND-003, TRANS-021, CONC-011: a failure two levels down is caught by the catch-all of the enclosing sub-process,
// two levels up, and cancels it; it races with the deadline of the same scope. Every order is sound, both ways out
// fire, and the tasks inside have no hint, since their failures are caught.
#[test]
fn a_failure_caught_further_out_cancels_the_scope() {
    let process = compiled(NESTED_FAILURE);
    let report = run(&process);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    assert_eq!(dead(&process, &report), Vec::<String>::new());
    assert!(report.hints.is_empty(), "{:?}", uncaught(&process, &report));
}

// SOUND-003, TRANS-017, TRANS-021, CONC-011: a failure races with a deadline at the same task. Either may come first:
// a failure after the deadline is not explored (the deadline closes the entry), a deadline after the failure is
// withdrawn by the catcher, and where the timer expires after the failure and the deadline fires first, it resets the
// failure token; none leaves a token behind.
#[test]
fn a_failure_and_a_deadline_at_one_task_race_soundly() {
    let process = compiled(
        "process p
start s
service a
boundary oops error on a
boundary late timer \"PT1H\" on a
end e
end failed
end expired
s -> a -> e
oops -> failed
late -> expired
",
    );
    let report = run(&process);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    assert_eq!(dead(&process, &report), Vec::<String>::new());
    assert!(report.hints.is_empty(), "{:?}", uncaught(&process, &report));
}

// TRANS-006, SOUND-003, TRANS-010. Catalogue: an error without a catcher never reaches the check. A thrown error must
// have a catcher in its process; the compiler rejects the model with `E-ERROR-NOCATCH`. A failure without a catcher is
// no error of the model: it is a hint. (Likewise, a non-interrupting branch joined with its host is rejected with
// `E-NONINT-BRANCH`.)
#[test]
fn an_error_without_a_catcher_is_a_compile_error() {
    let text = "process p
data ok: bool
start s
subprocess b
  start bs
  service check [out=ok]
  xor x
  end fine
  end bad error \"rejected\"
  bs -> check -> x
  x -[ok]-> fine
  x ==> bad
end e
s -> b -> e
";
    let diagnostics = compile(&[Source {
        file: "p.getriebe",
        text,
    }])
    .expect_err("an error without a catcher is rejected");
    let found: Vec<(Code, u32)> = diagnostics.iter().map(|d| (d.code, d.line)).collect();
    assert_eq!(found, [(Code::ErrorNocatch, 9)]);
}

// TRANS-020, FIRE-012. Catalogue: terminate with an open handler. The handler is that of an effect (event
// sub-processes are not translated); the engine cannot recall it. At the top level, terminate resets every place while
// the effect of the other branch is open; the reset closes its entry, so no answer is explored after it, and the
// instance completes. That is no finding: the handler may still carry the effect out, which the specification allows
// (FIRE-012). The answer before terminate is explored too. Terminate next to a branch that still runs exists only at
// the top level: in a block, the branches are joined before every end node.
#[test]
fn terminate_with_an_open_effect_is_sound() {
    let process = compiled(
        "process p
start s
and f
service slow
service fast
catch go message \"go\"
end a
end b
end stop terminate
s -> f
f -> slow -> a
f -> go -> b
f -> fast -> stop
",
    );
    let report = run(&process);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    assert_eq!(dead(&process, &report), Vec::<String>::new());
}

// TRANS-020, TRANS-019: terminate at the top level while the branch of a non-interrupting deadline still runs: the
// reset takes that branch too, and every order is sound.
#[test]
fn terminate_with_a_non_interrupting_branch_running_is_sound() {
    let process = compiled(
        "process p
start s
service a
boundary nudge timer \"PT1H\" on a [nonint]
service remind
end stop terminate
end reminded
s -> a -> stop
nudge -> remind -> reminded
",
    );
    let report = run(&process);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    assert_eq!(dead(&process, &report), Vec::<String>::new());
}

// TRANS-020: terminate in a sub-process ends its scope and goes on behind it; with a deadline at the sub-process, the
// terminate end, the normal end and the cancel are all sound, in every order.
#[test]
fn terminate_in_a_sub_process_with_a_deadline_is_sound() {
    let process = compiled(
        "process p
data ok: bool
start s
subprocess b
  start bs
  service check [out=ok]
  xor x
  end fine
  end quit terminate
  bs -> check -> x
  x -[ok]-> fine
  x ==> quit
boundary late timer \"PT1H\" on b
service after
end e
end expired
s -> b -> after -> e
late -> expired
",
    );
    let report = run(&process);
    // `ok` is a result that may be left unset, which is not a control variable here: both ways are open.
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    assert_eq!(dead(&process, &report), Vec::<String>::new());
}

// SOUND-005, SOUND-006: there is no property for what is left in a scope. A cancel whose reset forgets a place of its
// scope leaves a token there that blocks completion (`E-SOUND-STUCK`); where the forgotten token meets a second one,
// the place holds too many (`E-SOUND-UNSAFE`). Hand-built, since the translation computes the place set and its own
// tests check it. The failure place of a task without a catcher is the exception: its failure is not a move, so a token
// forgotten there shows only in those tests.
#[test]
fn a_place_forgotten_by_a_cancel_is_a_finding() {
    let build = |again: bool| {
        let mut m = Model::new();
        let start = m.place("start", 1);
        let (active, inside, rest) = (
            m.place("active", 0),
            m.place("inside", 0),
            m.place("rest", 0),
        );
        let (left, cancelled) = (m.place("left", 0), m.place("cancelled", 0));
        let deadline = m.inbox("deadline");
        let enter = m.transition("enter", &[start], &[active, inside]);
        m.timer(enter, deadline, 60);
        m.transition("step", &[inside], &[rest]);
        let leave = m.transition("leave", &[active, rest], &[left]);
        m.withdraw(leave, deadline);
        // The cancel resets `inside` and forgets `rest`.
        let cancel = m.transition("cancel", &[active, deadline], &[cancelled]);
        m.withdraw(cancel, inside);
        m.transition("end", &[left], &[]);
        if again {
            // The way out of the cancel runs the scope again, so the forgotten token meets the next one.
            m.transition("retry", &[cancelled], &[active, rest]);
        } else {
            m.transition("end_cancelled", &[cancelled], &[]);
        }
        m.build()
    };
    let forgotten = run(&build(false));
    assert_eq!(
        verdicts(&forgotten),
        [Verdict::Violated, Verdict::Holds, Verdict::Holds]
    );
    // The run: enter, step (a token in `rest`), the deadline and the cancel; `rest` keeps its token.
    let rest = 3;
    assert_eq!(stuck(&forgotten).end.tokens, [(rest, 1)]);
    let doubled = check(&build(true), &Configuration::default()).unwrap();
    match doubled.property(Property::Safe).findings.as_slice() {
        [Finding::Unsafe { place, tokens, .. }] => assert_eq!((*place, *tokens), (rest, 2)),
        other => panic!("expected one unsafe finding, got {other:?}"),
    }
}

// SOUND-005, SOUND-003: main example 2 (timeout and cancel) is sound: every run completes, whether the payment comes or
// the deadline cancels the sub-process with its request, its reminder timer and its wait for the payment.
#[test]
fn main_example_2_is_sound() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/main/timeout-cancel.getriebe");
    let text = std::fs::read_to_string(path).unwrap();
    let process = compiled(&text);
    let report = run(&process);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    assert_eq!(dead(&process, &report), Vec::<String>::new());
    // None of its tasks has a catcher; the check assumes that their effects give a result.
    assert_eq!(
        uncaught(&process, &report),
        ["charge.start", "remind.start", "abandon.start"]
    );
}
