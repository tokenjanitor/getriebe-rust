//! Inclusive gateways (LANG-021, TRANS-004, TRANS-025 to TRANS-027, TRANS-032, TRANS-033): compiled from the
//! notation, deployed into the model store and run with `driver::fire_next` for every combination of the conditions;
//! every run ends with `driver::check`, which replays the journal and checks every firing against the description.

mod common;

use std::collections::BTreeSet;

use common::{Run, bundle, codes, done, tokens};
use getriebe_compiler::Code;
use getriebe_store::Value;
use getriebe_store::deploy::Process;

fn names(p: &Process) -> BTreeSet<&str> {
    p.transitions.iter().map(|t| t.name.as_str()).collect()
}

/// The names of the transitions of `p` that start with `prefix`.
fn with<'p>(p: &'p Process, prefix: &str) -> BTreeSet<&'p str> {
    names(p)
        .into_iter()
        .filter(|n| n.starts_with(prefix))
        .collect()
}

fn capacity(p: &Process, place: &str) -> usize {
    let i = p
        .places
        .iter()
        .position(|o| o.name == place)
        .unwrap_or_else(|| panic!("no place {place}"));
    p.capacities[i]
}

/// Runs `text` with the boolean control variables `vars` set to `values` and returns the handlers in the order they
/// ran; the instance completes and no token is left.
fn run(text: &str, vars: &[&str], values: &[bool]) -> Vec<String> {
    let start: Vec<(&str, Value)> = vars
        .iter()
        .zip(values)
        .map(|(v, b)| (*v, Value::Bool(*b)))
        .collect();
    let mut r = Run::new(&[("p.getriebe", text)], "p", &start);
    let i = r.run(done);
    assert!(i.completed, "{values:?}");
    assert_eq!(tokens(&i), 0, "{values:?}");
    r.log
}

fn sorted(log: Vec<String>) -> Vec<String> {
    let mut log = log;
    log.sort();
    log
}

fn bools(n: usize) -> impl Iterator<Item = Vec<bool>> {
    (0..1u32 << n).map(move |m| (0..n).map(|i| m & (1 << i) != 0).collect())
}

const THREE: &str = "process p
data c1: bool control
data c2: bool control
data c3: bool control
start s
or x
service a
service b
service c
service d
or j
service after
end e
s -> x
x -[c1]-> a -> j
x -[c2]-> b -> j
x -[c3]-> c -> j
x ==> d -> j
j -> after -> e
";

// TRANS-025, TRANS-026, TRANS-027: every set of conditions takes exactly its branches, the others are skipped, and
// the join fires once after all four branches have arrived.
#[test]
fn every_set_of_conditions_takes_its_branches() {
    for values in bools(3) {
        let mut expected: Vec<String> = ["a", "b", "c"]
            .iter()
            .zip(&values)
            .filter(|(_, v)| **v)
            .map(|(h, _)| h.to_string())
            .collect();
        if expected.is_empty() {
            expected.push("d".into());
        }
        let log = run(THREE, &["c1", "c2", "c3"], &values);
        assert_eq!(log.last().map(String::as_str), Some("after"), "{values:?}");
        assert_eq!(
            sorted(log[..log.len() - 1].to_vec()),
            expected,
            "{values:?}"
        );
    }
}

// TRANS-025, TRANS-027, TRANS-032: the transitions and capacities of a split with three conditions and a default.
#[test]
fn a_split_has_a_transition_per_set_and_the_join_one_per_count() {
    let p = &bundle(&[("p.getriebe", THREE)]).processes[0];
    assert_eq!(
        with(p, "x."),
        BTreeSet::from([
            "x.a",
            "x.b",
            "x.c",
            "x.a+b",
            "x.a+c",
            "x.b+c",
            "x.a+b+c",
            "x.default"
        ])
    );
    // a default is taken alone, so at most three real arrivals; no empty case outside a branch
    assert_eq!(
        with(p, "j.fire."),
        BTreeSet::from(["j.fire.1", "j.fire.2", "j.fire.3"])
    );
    assert!(!names(p).contains("j.none") && !names(p).contains("x.skip"));
    assert_eq!(capacity(p, "j.real"), 3);
    assert_eq!(capacity(p, "j.skip"), 3);
    for task in ["a", "b", "c", "d"] {
        assert!(names(p).contains(format!("{task}.skip").as_str()), "{task}");
        assert_eq!(capacity(p, &format!("x->{task}.skip")), 1);
        assert_eq!(capacity(p, &format!("{task}->j.skip")), 1);
    }
    // the edge after the join is in no branch
    assert!(!p.places.iter().any(|o| o.name == "j->after.skip"));
    assert!(!names(p).contains("after.skip"));
}

// TRANS-025, TRANS-033: conditions over control data that cover every case need no default, and a set that no value
// allows gets no transition; neither does a number of arrivals the split cannot produce, nor a branch that is never
// skipped.
#[test]
fn sets_that_no_value_allows_get_no_transition() {
    let text = "process p
data k: enum(red, blue) control
start s
or x
service a
service b
service c
or j
end e
s -> x
x -[k = red]-> a -> j
x -[k = blue]-> b -> j
x -[k = red or k = blue]-> c -> j
j -> e
";
    let p = &bundle(&[("p.getriebe", text)]).processes[0];
    assert_eq!(with(p, "x."), BTreeSet::from(["x.a+c", "x.b+c"]));
    assert_eq!(with(p, "j.fire."), BTreeSet::from(["j.fire.2"]));
    assert_eq!(capacity(p, "j.real"), 2);
    // TRANS-026, TRANS-033: branch `c` is taken in every case, so it never carries an empty token
    assert!(!names(p).contains("c.skip") && !names(p).contains("j.c.skip"));
    assert!(
        !p.places
            .iter()
            .any(|o| o.name == "x->c.skip" || o.name == "c->j.skip")
    );
    assert!(names(p).contains("a.skip") && names(p).contains("j.b.skip"));
    for (k, expected) in [("red", ["a", "c"]), ("blue", ["b", "c"])] {
        let mut r = Run::new(
            &[("p.getriebe", text)],
            "p",
            &[("k", Value::Text(k.into()))],
        );
        let i = r.run(done);
        assert!(i.completed && tokens(&i) == 0);
        assert_eq!(sorted(r.log), expected);
    }
}

// TRANS-025: a condition over data that is not control can hold or not, together with the others.
#[test]
fn a_condition_over_other_data_can_hold_with_any() {
    let text = "process p
data amount: int
data rush: bool control
start s
or x
service big
service fast
service plain
or j
end e
s -> x
x -[amount > 10]-> big -> j
x -[rush]-> fast -> j
x ==> plain -> j
j -> e
";
    let p = &bundle(&[("p.getriebe", text)]).processes[0];
    assert_eq!(
        with(p, "x."),
        BTreeSet::from(["x.big", "x.fast", "x.big+fast", "x.default"])
    );
    for (amount, rush, expected) in [
        (5, false, vec!["plain"]),
        (50, false, vec!["big"]),
        (5, true, vec!["fast"]),
        (50, true, vec!["big", "fast"]),
    ] {
        let mut r = Run::new(
            &[("p.getriebe", text)],
            "p",
            &[("amount", Value::Int(amount)), ("rush", Value::Bool(rush))],
        );
        let i = r.run(done);
        assert!(i.completed && tokens(&i) == 0);
        assert_eq!(sorted(r.log), expected, "{amount} {rush}");
    }
}

// TRANS-003, TRANS-025: an unset variable leaves the guards undecided, as at an exclusive split: the token stays.
#[test]
fn an_unset_condition_leaves_the_token() {
    let mut r = Run::new(&[("p.getriebe", THREE)], "p", &[("c1", Value::Bool(true))]);
    let i = r.run(done);
    assert!(!i.completed);
    assert!(r.log.is_empty());
    assert_eq!(tokens(&i), 1);
}

const NESTED: &str = "process p
data c1: bool control
data c2: bool control
data c3: bool control
start s
or x
or y
service a
service b
service f
or k
service d
or j
end e
s -> x
x -[c1]-> y
y -[c2]-> a -> k
y -[c3]-> b -> k
y ==> f -> k
k -> j
x ==> d -> j
j -> e
";

// TRANS-025 to TRANS-027: a nested inclusive block takes its sets when its branch is taken, and is emptied by its
// empty cases when it is not.
#[test]
fn a_nested_block_runs_or_is_skipped() {
    for values in bools(3) {
        let expected: Vec<&str> = match (values[0], values[1], values[2]) {
            (false, _, _) => vec!["d"],
            (true, false, false) => vec!["f"],
            (true, c2, c3) => [("a", c2), ("b", c3)]
                .iter()
                .filter(|(_, v)| *v)
                .map(|(h, _)| *h)
                .collect(),
        };
        assert_eq!(
            sorted(run(NESTED, &["c1", "c2", "c3"], &values)),
            expected,
            "{values:?}"
        );
    }
    let p = &bundle(&[("p.getriebe", NESTED)]).processes[0];
    // the nested split and join have their empty cases, the outer ones none
    assert!(names(p).contains("y.skip") && names(p).contains("k.none"));
    assert!(!names(p).contains("x.skip") && !names(p).contains("j.none"));
    // TRANS-032: in a branch, all arrivals at the nested join can be empty
    assert_eq!(capacity(p, "k.skip"), 3);
    assert_eq!(capacity(p, "k.real"), 2);
    assert_eq!(capacity(p, "j.skip"), 1);
    assert_eq!(capacity(p, "j.real"), 1);
    // the edges of the nested block lie in a branch of the outer one
    for edge in ["x->y", "y->a", "a->k", "k->j", "x->d", "d->j"] {
        assert!(
            p.places.iter().any(|o| o.name == format!("{edge}.skip")),
            "{edge}"
        );
    }
    // a nested block in a branch that is taken in every case has no empty case, and one real arrival is certain
    let always = NESTED
        .replace("x -[c1]-> y", "x -[true]-> y")
        .replace("x ==> d", "x -[c1]-> d");
    let p = &bundle(&[("p.getriebe", &always)]).processes[0];
    assert!(!names(p).contains("y.skip") && !names(p).contains("k.none"));
    assert_eq!(capacity(p, "k.skip"), 2);
    assert!(!p.places.iter().any(|o| o.name == "x->y.skip"));
}

const PARALLEL: &str = "process p
data c: bool control
start s
or x
and f
service a
service b
and g
service d
or j
end e
s -> x
x -[c]-> f
f -> a -> g
f -> b -> g
g -> j
x ==> d -> j
j -> e
";

// TRANS-026: an `and` block in a branch runs as a whole, or is emptied as a whole.
#[test]
fn an_and_block_in_a_branch_runs_or_is_skipped() {
    assert_eq!(sorted(run(PARALLEL, &["c"], &[true])), ["a", "b"]);
    assert_eq!(run(PARALLEL, &["c"], &[false]), ["d"]);
    let p = &bundle(&[("p.getriebe", PARALLEL)]).processes[0];
    for t in ["f.skip", "a.skip", "b.skip", "g.skip", "d.skip"] {
        assert!(names(p).contains(t), "{t}");
    }
    // the skip transition of the `and` join consumes the empty tokens of both its edges
    let g = p
        .transitions
        .iter()
        .position(|o| o.name == "g.skip")
        .expect("g.skip");
    let place = |n: &str| p.places.iter().position(|o| o.name == n).expect(n);
    let pre = &p.net.transitions[g].pre;
    assert_eq!(pre[place("a->g.skip")], 1);
    assert_eq!(pre[place("b->g.skip")], 1);
    assert_eq!(pre.iter().sum::<usize>(), 2);
}

// TRANS-026: a branch without a node is one edge from the split to the join.
#[test]
fn a_branch_without_a_node_is_one_edge() {
    let text = "process p
data c: bool control
start s
or x
service a
or j
end e
s -> x
x -[c]-> a -> j
x ==> j
j -> e
";
    assert_eq!(run(text, &["c"], &[true]), ["a"]);
    assert!(run(text, &["c"], &[false]).is_empty());
    let p = &bundle(&[("p.getriebe", text)]).processes[0];
    assert!(p.places.iter().any(|o| o.name == "x->j.skip"));
    assert!(names(p).contains("j.x") && names(p).contains("j.x.skip"));
}

// TRANS-004, TRANS-015, TRANS-016: an inclusive block in a sub-process and in a called process, whose names carry
// the id of the call.
#[test]
fn a_block_in_a_sub_process_and_in_a_called_process() {
    let inner = "process q
data c: bool control
start s
or x
service a
service b
or j
end e
s -> x
x -[c]-> a -> j
x ==> b -> j
j -> e
";
    let outer = "process p
data c: bool control
data d: bool control
start s
subprocess sub
  start ss
  or x2
  service u
  service v
  or j2
  end se
  ss -> x2
  x2 -[d]-> u -> j2
  x2 ==> v -> j2
  j2 -> se
call run [process=q in=c]
end e
s -> sub -> run -> e
";
    let files = [("p.getriebe", outer), ("q.getriebe", inner)];
    for (c, d) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut r = Run::new(&files, "p", &[("c", Value::Bool(c)), ("d", Value::Bool(d))]);
        let i = r.run(done);
        assert!(i.completed && tokens(&i) == 0);
        let first = if d { "u" } else { "v" };
        let second = if c { "a" } else { "b" };
        assert_eq!(r.log, [first, second]);
    }
    let p = &bundle(&files).processes[0];
    assert!(names(p).contains("run.j.fire.1") && names(p).contains("run.a.skip"));
    assert!(p.places.iter().any(|o| o.name == "run.x->run.a.skip"));
    assert_eq!(capacity(p, "run.j.skip"), 1);
}

/// The codes of the diagnostics of the process `p` in `text`.
fn diagnose(text: &str) -> Vec<Code> {
    codes(&[("p.getriebe", text)])
}

/// A process with an `or` block whose branch `a` is replaced by `branch` (its nodes) with the edges `edges`.
fn block(decls: &str, branch: &str, edges: &str) -> String {
    format!(
        "process p\ndata c: bool control\n{decls}start s\nor x\nor j\nservice d\nend e\n{branch}\n\
         s -> x\nx ==> d -> j\nj -> e\n{edges}\n"
    )
}

// LANG-021: what a branch may hold, and blocks that are not closed.
#[test]
fn e_or_block() {
    let cases = [
        // an exclusive gateway, an end node, a catch, a sub-process and a call in a branch
        (
            "xor y\nservice a\nservice b\n",
            "x -[c]-> y\ny -[c]-> a -> j2\ny ==> b -> j2\nor j2\n",
        ),
        ("end f\n", "x -[c]-> f\n"),
        ("catch t timer \"PT1H\"\n", "x -[c]-> t -> j\n"),
        (
            "subprocess b\n  start bs\n  end be\n  bs -> be\n",
            "x -[c]-> b -> j\n",
        ),
        ("call q [process=p]\n", "x -[c]-> q -> j\n"),
        // a task with a boundary event, and a looping task
        (
            "service a\nboundary late timer \"PT1H\" on a\nend f\n",
            "x -[c]-> a -> j\nlate -> f\n",
        ),
        ("service a [loop while=(c)]\n", "x -[c]-> a -> j\n"),
        // an edge from outside into a branch
        ("service a\n", "x -[c]-> a -> j\ns -> a\n"),
        // a branch that leaves the block
        ("service a\nend f\n", "x -[c]-> a -> f\n"),
    ];
    for (branch, edges) in cases {
        let text = block("", branch, edges);
        let found = diagnose(&text);
        assert!(found.contains(&Code::OrBlock), "{text}\n{found:?}");
    }
    // a join that closes no split, and a gateway that neither splits nor joins
    let lone_join =
        "process p\nstart s\nservice a\nservice b\nor j\nend e\ns -> a -> j\ns -> b -> j\nj -> e\n";
    assert_eq!(diagnose(lone_join), [Code::OrBlock]);
    let pass = "process p\nstart s\nor x\nend e\ns -> x -> e\n";
    assert_eq!(diagnose(pass), [Code::OrBlock]);
    // branches that end at two joins
    let two = "process p\ndata c: bool control\nstart s\nor x\nservice a\nservice b\nor j\nor k\nend e\nend f\n\
               s -> x\nx -[c]-> a -> j\nx ==> b -> k\nj -> e\nk -> f\n";
    assert!(
        diagnose(two).contains(&Code::OrBlock),
        "{:?}",
        diagnose(two)
    );
    // a fault inside a nested block is reported once, at its cause, and the joins after it are no orphans
    let nested = "process p\ndata c1: bool control\ndata c2: bool control\nstart s\nor x\nor y\nxor q\n\
                  service f\nor k\nservice d\nor j\nend e\n\
                  s -> x\nx -[c1]-> y\nx ==> d -> j\ny -[c2]-> q\ny ==> f\nq -[c1]-> k\nq ==> f\nf -> k\n\
                  k -> j\nj -> e\n";
    assert_eq!(diagnose(nested), [Code::OrBlock], "{nested}");
    let pass = "process p\ndata c: bool control\nstart s\nor x\nor z\nservice a\nservice d\nor j\nend e\n\
                s -> x\nx -[c]-> z -> a -> j\nx ==> d -> j\nj -> e\n";
    assert_eq!(diagnose(pass), [Code::OrBlock], "{pass}");
    // an `and` join that closes no `and` block in a branch
    let and = "process p\ndata c: bool control\nstart s\nor x\nservice a\nand g\nor j\nend e\n\
               s -> x\nx -[c]-> a -> g\nx ==> g\ng -> j\nj -> e\n";
    assert!(
        diagnose(and).contains(&Code::OrBlock),
        "{:?}",
        diagnose(and)
    );
}

// LANG-021: at most 5 outgoing edges, the default among them.
#[test]
fn e_or_wide() {
    let mut text = String::from("process p\n");
    for i in 1..=4 {
        text.push_str(&format!("data c{i}: bool control\nservice t{i}\n"));
    }
    text.push_str("start s\nor x\nor j\nservice d\nend e\ns -> x\nj -> e\nx ==> d -> j\n");
    for i in 1..=4 {
        text.push_str(&format!("x -[c{i}]-> t{i} -> j\n"));
    }
    assert!(diagnose(&text).is_empty(), "{:?}", diagnose(&text));
    text.push_str("data c5: bool control\nservice t5\nx -[c5]-> t5 -> j\n");
    assert_eq!(diagnose(&text), [Code::OrWide]);
}

// LANG-021, LANG-020: a block on a cycle, in a sub-process on a cycle or with a loop, and in a process that a call on
// a cycle runs.
#[test]
fn e_or_cycle() {
    let body = "or x\nservice a\nservice b\nor j\nx -[c]-> a -> j\nx ==> b -> j\n";
    let cycle = format!(
        "process p\ndata c: bool control\nstart s\nxor m\nxor again\nend e\n{body}\
         s -> m -> x\nj -> again\nagain -[c]-> m\nagain ==> e\n"
    );
    assert_eq!(diagnose(&cycle), [Code::OrCycle, Code::OrCycle]);

    let indented: String = body.lines().map(|l| format!("  {l}\n")).collect();
    let looping = format!(
        "process p\ndata c: bool control\nstart s\nsubprocess sub [loop while=(c)]\n  start ss\n  end se\n\
         {indented}  ss -> x\n  j -> se\nend e\ns -> sub -> e\n"
    );
    assert_eq!(diagnose(&looping), [Code::OrCycle, Code::OrCycle]);

    let callee = format!("process q\ndata c: bool control\nstart s\nend e\n{body}s -> x\nj -> e\n");
    let caller = "process p\ndata c: bool control\nstart s\nxor m\nxor again\ncall r [process=q in=c]\nend e\n\
                  s -> m -> r -> again\nagain -[c]-> m\nagain ==> e\n";
    let found = codes(&[("p.getriebe", caller), ("q.getriebe", &callee)]);
    assert_eq!(found, [Code::OrCycle, Code::OrCycle]);
    // the same call outside a cycle is fine
    let straight =
        "process p\ndata c: bool control\nstart s\ncall r [process=q in=c]\nend e\ns -> r -> e\n";
    assert!(codes(&[("p.getriebe", straight), ("q.getriebe", &callee)]).is_empty());
}

// LANG-005: an inclusive split needs a default unless its conditions cover every case, and every edge of a split has
// a condition or is the default.
#[test]
fn an_inclusive_split_needs_a_default_or_exhaustive_conditions() {
    let no_default = "process p\ndata c: bool control\ndata d: bool control\nstart s\nor x\nservice a\nservice b\n\
                      or j\nend e\ns -> x\nx -[c]-> a -> j\nx -[d]-> b -> j\nj -> e\n";
    assert_eq!(diagnose(no_default), [Code::XorNoDefault]);
    let exhaustive = no_default.replace("x -[d]->", "x -[not c]->");
    assert!(
        diagnose(&exhaustive).is_empty(),
        "{:?}",
        diagnose(&exhaustive)
    );
    let plain = no_default.replace("x -[d]->", "x ->");
    assert!(diagnose(&plain).contains(&Code::EdgeCond));
}
