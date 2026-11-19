//! The model check on multi-instance nodes, partial joins and inclusive gateways: models in the notation, translated by
//! the compiler and checked. Their schemes add no step to the stepper (soundness.md, "Scope"): copies, counters and
//! skipped branches are ordinary firings, and the capacity of a counter is the bound the check holds it to. The file
//! has three parts: the constructs alone, which must be sound and have no dead transition, since the translation builds
//! none (TRANS-033); the catalogue of known flaws, each with the finding the check must report; and mutants of the
//! translated counters, which show that the check finds a scheme that is built wrong.

use getriebe_check::{
    CheckError, Configuration, Counterexample, Finding, Names, Process, Property, Report, StepKind,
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

/// The codes of the diagnostics that the compiler rejects `text` with.
fn rejected(text: &str) -> Vec<Code> {
    let source = Source {
        file: "p.getriebe",
        text,
    };
    match compile(&[source]) {
        Ok(_) => panic!("the model compiles"),
        Err(diagnostics) => diagnostics.iter().map(|d| d.code).collect(),
    }
}

/// The check under the profile `quick`, with the start data assumed to set `start`; the search must end.
fn run(process: &Process, start: &[&str]) -> Report {
    let configuration = start
        .iter()
        .fold(Configuration::default(), |c, name| c.with_start_set(name));
    let report = check(process, &configuration).expect("the process can be checked");
    assert!(!report.exploration.budget_reached, "the search did not end");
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

/// The transitions that fire in a run, by name.
fn fired(process: &Process, run: &Counterexample) -> Vec<String> {
    let names = Names::of(process);
    run.steps
        .iter()
        .filter(|s| s.kind == StepKind::Fire)
        .map(|s| names.transition(s.transition))
        .collect()
}

/// The places that hold tokens at the end of a run, by name, with their tokens.
fn left(process: &Process, run: &Counterexample) -> Vec<(String, usize)> {
    let names = Names::of(process);
    run.end
        .tokens
        .iter()
        .map(|&(p, n)| (names.place(p), n))
        .collect()
}

fn transition(process: &Process, name: &str) -> usize {
    let names = Names::of(process);
    names
        .transitions
        .iter()
        .position(|t| t == name)
        .unwrap_or_else(|| panic!("no transition {name}"))
}

fn place(process: &Process, name: &str) -> usize {
    let names = Names::of(process);
    names
        .places
        .iter()
        .position(|p| p == name)
        .unwrap_or_else(|| panic!("no place {name}"))
}

fn main_example_3() -> Process {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/main/multi-approval.getriebe");
    compiled(&std::fs::read_to_string(path).unwrap())
}

// --- The constructs alone: sound, and no transition dead by construction ---

/// Models of every construct of multi-instance nodes, partial joins and inclusive gateways, with the control variables
/// that their start data set.
const CONSTRUCTS: &[(&str, &str, &[&str])] = &[
    (
        "parallel copies, fixed number",
        "process p
start s
service r [multi=parallel count=3 in=index]
end e
s -> r -> e
",
        &[],
    ),
    (
        "sequential copies, fixed number",
        "process p
start s
service r [multi=sequential count=3 in=index]
end e
s -> r -> e
",
        &[],
    ),
    (
        "parallel copies, number from a variable that may be 0",
        "process p
data n: int[0..3] control
start s
service r [multi=parallel count=n in=index,count]
end e
s -> r -> e
",
        &["n"],
    ),
    (
        "sequential copies, number from a variable that may be 0",
        "process p
data n: int[0..3] control
start s
service r [multi=sequential count=n in=index]
end e
s -> r -> e
",
        &["n"],
    ),
    (
        "a sub-process as the body",
        "process p
data n: int[1..3] control
data total: int
start s
subprocess r [multi=parallel count=n]
  start rs
  service a [in=total,index]
  service b
  end re
  rs -> a -> b -> re
end e
s -> r -> e
",
        &["n"],
    ),
    (
        "copies inside the copies of a sub-process",
        "process p
data n: int[1..2] control
start s
subprocess outer [multi=parallel count=2]
  start os
  service inner [multi=parallel count=n in=index]
  end oe
  os -> inner -> oe
end e
s -> outer -> e
",
        &["n"],
    ),
    (
        "a partial join of an and block",
        "process p
start s
and f
service a
service b
service c
and q [wait=2]
service d
end e
s -> f
f -> a -> q
f -> b -> q
f -> c -> q
q -> d -> e
",
        &[],
    ),
    (
        "a partial join of an and block with an empty branch",
        "process p
start s
and f
service a
service b
and q [wait=1]
service d
end e
s -> f
f -> a -> q
f -> b -> q
f -> q
q -> d -> e
",
        &[],
    ),
    (
        "a partial join behind copies whose number is from a variable",
        "process p
data n: int[2..4] control
start s
user r [multi=parallel count=n in=index]
and q [wait=2]
service d
end e
s -> r -> q -> d -> e
",
        &["n"],
    ),
    (
        "an inclusive block with three conditions and a default",
        "process p
data x: bool control
data y: bool control
data z: bool control
start s
or f
service a
service b
service c
service d
or j
end e
s -> f
f -[x]-> a -> j
f -[y]-> b -> j
f -[z]-> c -> j
f ==> d -> j
j -> e
",
        &["x", "y", "z"],
    ),
    (
        "an inclusive block with a branch that is always taken",
        "process p
data k: enum(red, blue) control
start s
or f
service a
service b
or j
end e
s -> f
f -[k = red]-> a -> j
f -[k = red or k = blue]-> b -> j
j -> e
",
        &["k"],
    ),
    (
        "a nested inclusive block and an and block in a branch",
        "process p
data x: bool control
data y: bool control
start s
or f
service a
or g
service b
service c
or h
and p2
service d
service g2
and q2
or j
end e
s -> f
f -[x]-> a -> j
f -[y]-> g
g -[x]-> b -> h
g ==> c -> h
h -> j
f ==> p2
p2 -> d -> q2
p2 -> g2 -> q2
q2 -> j
j -> e
",
        &["x", "y"],
    ),
];

// TRANS-033, TRANS-028 to TRANS-031, TRANS-025 to TRANS-027, SOUND-006: every construct, translated, is sound: every
// run can complete, no place holds more than its capacity (the counters included), and every transition fires in
// some run, so `W-SOUND-DEAD` reports nothing that the translation built.
#[test]
fn the_constructs_are_sound_and_have_no_dead_transition() {
    for (what, text, start) in CONSTRUCTS {
        let process = compiled(text);
        let report = run(&process, start);
        assert_eq!(verdicts(&report), [Verdict::Holds; 3], "{what}");
        assert_eq!(dead(&process, &report), Vec::<String>::new(), "{what}");
    }
}

// TRANS-033, the exception: the copies share their body, and the translation does not specialise it per copy. A
// gateway in the body that reads `count` has transitions that never fire in some copies: copy 2 runs only when the
// count is at least 2, so its branch for a smaller count is dead, and so is that of copy 3. The finding names them.
#[test]
fn a_gateway_over_the_count_in_the_body_is_dead_in_some_copies() {
    let process = compiled(
        "process p
data n: int[1..3] control
start s
subprocess r [multi=parallel count=n]
  start rs
  xor g
  service a
  service b
  xor m
  end re
  rs -> g
  g -[count >= 2]-> a -> m
  g ==> b -> m
  m -> re
end e
s -> r -> e
",
    );
    let report = run(&process, &["n"]);
    assert_eq!(
        verdicts(&report),
        [Verdict::Holds, Verdict::Holds, Verdict::Violated]
    );
    assert_eq!(
        dead(&process, &report),
        [
            "r.2.g.b",
            "r.2.b.start",
            "r.2.b.done",
            "r.2.m.b",
            "r.3.g.b",
            "r.3.b.start",
            "r.3.b.done",
            "r.3.m.b"
        ]
    );
}

// SOUND-004, SOUND-012, LANG-019: main example 3 is sound when the start data set the number of reviewers, which the
// configuration states and the report lists as an assumption; the search ends well inside `quick`. Without the
// assumption, an instance whose start leaves `reviewers` unset hangs at the split, and the check shows that run.
#[test]
fn main_example_3_is_sound() {
    let process = main_example_3();
    let report = run(&process, &["reviewers"]);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    assert_eq!(dead(&process, &report), Vec::<String>::new());
    assert!(report.exploration.states * 2 <= Configuration::default().budget());
    assert_eq!(
        report.assumptions.last(),
        Some(&getriebe_check::Assumption::StartSets)
    );
    assert!(
        report
            .text(&Names::of(&process))
            .contains("the start data of every instance set: reviewers")
    );

    let report = run(&process, &[]);
    assert_eq!(report.verdict(Property::Complete), Verdict::Violated);
    assert_eq!(report.verdict(Property::Safe), Verdict::Holds);
    // Copies 1 and 2, up to the lower bound, run without a guard and the order is released; copies 3 to 5 can neither
    // start nor be skipped.
    let run = stuck(&report);
    assert_eq!(run.start, []);
    let fired = fired(&process, run);
    assert!(fired.contains(&"quorum".to_string()), "{fired:?}");
    assert!(fired.contains(&"release.done".to_string()), "{fired:?}");
    let left = left(&process, run);
    for copy in 3..=5 {
        assert!(left.contains(&(format!("review.{copy}.in"), 1)), "{left:?}");
    }
}

// SOUND-004: the configuration can name only control variables of the process.
#[test]
fn the_start_can_set_only_control_variables() {
    let process = main_example_3();
    for name in ["total", "nothing"] {
        assert_eq!(
            check(&process, &Configuration::default().with_start_set(name)).err(),
            Some(CheckError::StartData(name.to_string()))
        );
    }
}

// --- The catalogue of known flaws ---

// SOUND-005, SOUND-007, TRANS-031: a partial join does not hide a branch that never delivers. The join fires with the
// other two branches and the order is released, but the branch behind the exclusive split waits at its parallel join
// for ever, so the `late` token waits with it and the instance never completes.
#[test]
fn a_partial_join_whose_branch_never_delivers_is_stuck() {
    let process = compiled(
        "process p
data large: bool
start s
and f
service a
service b
user c [out=large]
xor route
service x
service y
and inner
and q [wait=2]
service release
end e
s -> f
f -> a -> q
f -> b -> q
f -> c -> route
route -[large]-> x
route ==> y
x -> inner
y -> inner
inner -> q
q -> release -> e
",
    );
    let report = run(&process, &[]);
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::Violated]
    );
    assert_eq!(dead(&process, &report), ["inner", "q.inner", "q.drop.real"]);
    let run = stuck(&report);
    let fired = fired(&process, run);
    assert!(fired.contains(&"q".to_string()), "{fired:?}");
    assert!(fired.contains(&"release.done".to_string()), "{fired:?}");
    let left = left(&process, run);
    assert!(left.contains(&("q.late".to_string(), 1)), "{left:?}");
}

// SOUND-006: a branch that delivers twice, here through a parallel split in the branch that an exclusive merge joins,
// brings one token more than the join counts on: the edge into the join holds two (and the counter would hold one
// token over its capacity of three). The state over the capacity is a finding of its own.
#[test]
fn a_branch_that_delivers_twice_is_unsafe() {
    let process = compiled(
        "process p
start s
and f
service a
service b
service c
and g
service x
service y
xor m
and q [wait=2]
service release
end e
s -> f
f -> a -> q
f -> b -> q
f -> c -> g
g -> x -> m
g -> y -> m
m -> q
q -> release -> e
",
    );
    let report = run(&process, &[]);
    assert_eq!(report.verdict(Property::Safe), Verdict::Violated);
    match report.property(Property::Safe).findings.as_slice() {
        [
            Finding::Unsafe {
                place: p, tokens, ..
            },
        ] => {
            assert_eq!(
                (Names::of(&process).place(*p), *tokens),
                ("m->q".to_string(), 2)
            );
        }
        other => panic!("expected one unsafe finding, got {other:?}"),
    }
}

/// Three reviewers, two of whom must approve; `nodes` and `rejected` are the nodes and edges that follow the default
/// edge of a rejected review.
fn reviewers(nodes: &str, rejected: &str) -> Process {
    compiled(&format!(
        "process p
data total: int
data approved: bool control
start placed
subprocess review [multi=parallel count=3]
  start rs
  user ask [handler=review in=total,index out=approved]
  xor look
  xor decided
  {nodes}end re
  rs -> ask -> look -> decided
  decided -[approved]-> re
  {rejected}
and quorum [wait=2]
service release
end released
placed -> review -> quorum -> release -> released
"
    ))
}

/// The number of stuck states of the one `E-SOUND-STUCK` finding.
fn stuck_states(report: &Report) -> usize {
    match report.property(Property::Complete).findings.as_slice() {
        [Finding::Stuck { stuck_states, .. }] => *stuck_states,
        other => panic!("expected one stuck finding, got {other:?}"),
    }
}

// SOUND-005, LANG-019, LANG-020: copies whose reviewer can reject. A copy that ends is an arrival at the partial join,
// whatever its review says: a body cannot end without delivering (terminate ends the copy too, TRANS-020, and the node
// hosts no boundary event), so a rejection that ends the copy is counted like an approval, which is no question of
// control flow and which the check cannot see. A join that counts only approvals therefore needs copies that do not end
// on a rejection: here a rejected review waits for the approval (`decided ==> look`), which nothing gives. If fewer than
// two approve, the join waits for ever; if two do, the order is released and still never completes.
//
// The check finds the model stuck, but so it finds the model in which a rejection ends the copy (`decided ==> rj`):
// a review whose answer leaves `approved` unset (FIRE-011) leaves every copy at its decision, which is the shortest
// run in both. The flaw shows in the states that the waiting rejections add: more stuck states than in the model whose
// copies end. Main example 3 has no rejection.
#[test]
fn copies_whose_reviewer_can_reject_are_stuck() {
    let process = reviewers("", "decided ==> look");
    let flawed = run(&process, &[]);
    assert_eq!(
        verdicts(&flawed),
        [Verdict::Violated, Verdict::Holds, Verdict::Holds]
    );
    let run_ = stuck(&flawed);
    // No review approves, and the join has not fired.
    assert!(
        run_.steps
            .iter()
            .flat_map(|s| &s.choices)
            .all(|(_, v)| *v != Some(getriebe_store::Value::Bool(true)))
    );
    assert!(!fired(&process, run_).contains(&"quorum".to_string()));
    assert!(left(&process, run_).contains(&("quorum.gate".to_string(), 1)));

    let counted = run(&reviewers("end rj\n  ", "decided ==> rj"), &[]);
    assert_eq!(
        verdicts(&counted),
        [Verdict::Violated, Verdict::Holds, Verdict::Holds]
    );
    assert!(
        stuck_states(&flawed) > stuck_states(&counted),
        "{} stuck states with waiting rejections, {} with counted ones",
        stuck_states(&flawed),
        stuck_states(&counted)
    );
}

// LANG-020, soundness.md "Scope": a partial join on a cycle never reaches the check. Late branches of one round would
// be counted in the next, so the compiler rejects it first.
#[test]
fn a_partial_join_on_a_cycle_is_rejected_before_the_check() {
    assert_eq!(
        rejected(
            "process p
data again: bool control
start s
xor merge
and f
user a [out=again]
service b
service c
and q [wait=2]
xor more
end e
s -> merge -> f
f -> a -> q
f -> b -> q
f -> c -> q
q -> more
more -[again]-> merge
more ==> e
"
        ),
        [Code::JoinCycle]
    );
}

// LANG-021, TRANS-004, soundness.md "Scope": an inclusive block whose default goes past the join to a merge behind it
// is no block; the compiler rejects it before the check could find the join waiting for a branch that was not taken.
#[test]
fn an_inclusive_block_with_an_unstructured_join_is_rejected_before_the_check() {
    assert_eq!(
        rejected(
            "process p
data x: bool control
data y: bool control
start s
user pick [out=x,y]
or split
service a
service b
or j
xor m
end e
s -> pick -> split
split -[x]-> a
split -[y]-> b
split ==> m
a -> j
b -> j
j -> m
m -> e
"
        ),
        [Code::OrBlock]
    );
}

// --- Mutants of the translated counters ---

/// An `and` block of `width` branches with a partial join `q` that waits for two.
fn partial_join_block(width: usize) -> Process {
    let tasks: String = (0..width).map(|b| format!("service b{b}\n")).collect();
    let edges: String = (0..width).map(|b| format!("f -> b{b} -> q\n")).collect();
    compiled(&format!(
        "process p\nstart s\nand f\n{tasks}and q [wait=2]\nservice d\nend e\ns -> f\n{edges}q -> d -> e\n"
    ))
}

// TRANS-031, SOUND-005, SOUND-007: a join that puts no `late` tokens leaves the branches it does not wait for in its
// counter: the instance never completes, and the transition that would consume them is dead.
#[test]
fn a_partial_join_without_late_tokens_is_stuck() {
    let mut process = partial_join_block(3);
    let report = run(&process, &[]);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    let (q, late) = (transition(&process, "q"), place(&process, "q.late"));
    process.net.transitions[q].post[late] = 0;
    let report = run(&process, &[]);
    assert_eq!(
        verdicts(&report),
        [Verdict::Violated, Verdict::Holds, Verdict::Violated]
    );
    assert_eq!(dead(&process, &report), ["q.drop.real"]);
    assert!(left(&process, stuck(&report)).contains(&("q.real".to_string(), 1)));
}

// TRANS-031, SOUND-006: without the gate, a join of five branches that waits for two fires again when four have
// arrived before it, so the order goes on twice: a place over its capacity.
#[test]
fn a_partial_join_without_its_gate_fires_twice() {
    let mut process = partial_join_block(5);
    let report = run(&process, &[]);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    let (q, gate) = (transition(&process, "q"), place(&process, "q.gate"));
    process.net.transitions[q].pre[gate] = 0;
    let report = run(&process, &[]);
    assert_eq!(report.verdict(Property::Safe), Verdict::Violated);
}

// TRANS-026, TRANS-027, SOUND-005: an inclusive split that takes one branch and puts no empty token on the other
// leaves the join waiting for it.
#[test]
fn an_inclusive_split_without_its_empty_token_is_stuck() {
    let mut process = compiled(
        "process p
data x: bool control
start s
or f
service a
service b
or j
end e
s -> f
f -[x]-> a -> j
f ==> b -> j
j -> e
",
    );
    let report = run(&process, &["x"]);
    assert_eq!(verdicts(&report), [Verdict::Holds; 3]);
    // `f.a` is the split for the set {a}: it puts a token on the edge to `a` and an empty token on the edge to `b`.
    let split = transition(&process, "f.a");
    let skip = place(&process, "f->b.skip");
    process.net.transitions[split].post[skip] = 0;
    let report = run(&process, &["x"]);
    assert_eq!(report.verdict(Property::Complete), Verdict::Violated);
}
