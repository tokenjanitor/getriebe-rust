//! Partial joins (LANG-020, TRANS-031 to TRANS-033): an `and` join with `wait` at the end of the branches of an `and`
//! split. The model is compiled, deployed into the model store and run with `driver::fire_next`, or with every
//! interleaving of firings and answers; every run ends with `driver::check`. The diagnostics of LANG-020 are tested at
//! the end.

mod common;

use std::collections::{BTreeMap, HashSet};

use common::{Reply, Run, bundle, codes};
use getriebe_compiler::Code;
use getriebe_store::deploy::Process;
use getriebe_store::{Data, EntryKind, FireArgs, Record, Store};

/// Three branches from the `and` split `f`, of which the partial join `q` waits for two; `d` runs after the join.
const TWO_OF_THREE: &str = "process p\nstart s\nand f\nservice a\nservice b\nservice c\n\
                            and q \"2 of 3\" [wait=2]\nservice d\nend e\n\
                            s -> f\nf -> a -> q\nf -> b -> q\nf -> c -> q\nq -> d -> e\n";

fn place(process: &Process, name: &str) -> usize {
    process
        .places
        .iter()
        .position(|o| o.name == name)
        .unwrap_or_else(|| panic!("no place {name}"))
}

fn transition(process: &Process, name: &str) -> usize {
    process
        .transitions
        .iter()
        .position(|o| o.name == name)
        .unwrap_or_else(|| panic!("no transition {name}"))
}

/// What transition `name` consumes and produces, as place name and weight.
fn arcs(process: &Process, name: &str) -> [BTreeMap<String, usize>; 2] {
    let t = &process.net.transitions[transition(process, name)];
    let row = |r: &[usize]| {
        (0..r.len())
            .filter(|&p| r[p] > 0)
            .map(|p| (process.places[p].name.clone(), r[p]))
            .collect()
    };
    [row(&t.pre), row(&t.post)]
}

fn weights(pairs: &[(&str, usize)]) -> BTreeMap<String, usize> {
    pairs.iter().map(|&(n, w)| (n.to_string(), w)).collect()
}

/// The handler of an open effect entry.
fn handler(kind: &EntryKind) -> &str {
    match kind {
        EntryKind::Effect(e) => &e.handler,
        other => panic!("not an effect: {other:?}"),
    }
}

/// Answers the open effect of handler `h` with no values.
fn answer(run: &mut Run, h: &str) {
    let entry = run
        .open()
        .into_iter()
        .find(|e| handler(&e.kind) == h)
        .unwrap_or_else(|| panic!("no open effect {h}"));
    run.answer_effect(&entry, Reply::Result(Data::new()));
}

fn open_handlers(run: &mut Run) -> Vec<String> {
    let mut hs: Vec<String> = run
        .open()
        .iter()
        .map(|e| handler(&e.kind).to_string())
        .collect();
    hs.sort();
    hs
}

/// The number of firings of transition `name` in the journal.
fn fired(run: &mut Run, name: &str) -> usize {
    let instance = run.store.load(run.id).unwrap();
    let deployed = run.store.process(instance.process).unwrap();
    let t = transition(&deployed.process, name);
    run.store
        .journal(run.id)
        .unwrap()
        .iter()
        .filter(|r| matches!(r, Record::Fire { transition, .. } if *transition == t))
        .count()
}

// TRANS-031, TRANS-032, TRANS-033, TRANS-001: the counters with their capacities, the gate from the split, the
// arrivals, the join with its weighted arcs and the drop; no skip counter, since no branch can be skipped.
#[test]
fn a_partial_join_has_a_gate_and_counters() {
    let bundle = bundle(&[("p.getriebe", TWO_OF_THREE)]);
    let process = &bundle.processes[0];
    let capacity = |name: &str| process.capacities[place(process, name)];
    assert_eq!(
        [capacity("q.gate"), capacity("q.real"), capacity("q.late")],
        [1, 3, 1]
    );
    assert!(process.places.iter().all(|o| o.name != "q.skip"));
    assert_eq!(capacity("a->q"), 1);
    let [_, post] = arcs(process, "f");
    assert_eq!(
        post,
        weights(&[("f->a", 1), ("f->b", 1), ("f->c", 1), ("q.gate", 1)])
    );
    for source in ["a", "b", "c"] {
        let edge = format!("{source}->q");
        assert_eq!(
            arcs(process, &format!("q.{source}")),
            [weights(&[(&edge, 1)]), weights(&[("q.real", 1)])]
        );
    }
    assert_eq!(
        arcs(process, "q"),
        [
            weights(&[("q.gate", 1), ("q.real", 2)]),
            weights(&[("q->d", 1), ("q.late", 1)])
        ]
    );
    assert_eq!(
        arcs(process, "q.drop.real"),
        [weights(&[("q.real", 1), ("q.late", 1)]), weights(&[])]
    );
    assert!(process.transitions.iter().all(|o| o.name != "q.drop.skip"));
    let origin = &process.places[place(process, "q.late")];
    assert_eq!((origin.node.as_str(), origin.line), ("q", 7));
}

// TRANS-031, TRANS-032: with `wait=1` of four branches, `late` holds three.
#[test]
fn late_holds_the_branches_the_join_does_not_wait_for() {
    let text = "process p\nstart s\nand f\nservice a\nservice b\nservice c\nservice d\nand q [wait=1]\nend e\n\
                s -> f\nf -> a -> q\nf -> b -> q\nf -> c -> q\nf -> d -> q\nq -> e\n";
    let bundle = bundle(&[("p.getriebe", text)]);
    let process = &bundle.processes[0];
    assert_eq!(process.capacities[place(process, "q.real")], 4);
    assert_eq!(process.capacities[place(process, "q.late")], 3);
    assert_eq!(
        arcs(process, "q")[1],
        weights(&[("q->e", 1), ("q.late", 3)])
    );
    let mut run = Run::new(&[("p.getriebe", text)], "p", &[]);
    let i = run.run(common::done);
    assert!(i.completed);
    assert_eq!(common::tokens(&i), 0);
    assert_eq!(fired(&mut run, "q"), 1);
    assert_eq!(fired(&mut run, "q.drop.real"), 3);
}

// TRANS-011, TRANS-033: a join whose `wait` equals its width is a parallel join without counters.
#[test]
fn wait_equal_to_the_width_is_a_parallel_join() {
    let text = TWO_OF_THREE.replace("[wait=2]", "[wait=3]");
    let bundle = bundle(&[("p.getriebe", &text)]);
    let process = &bundle.processes[0];
    assert!(
        process.places.iter().all(|o| !o.name.starts_with("q.")),
        "no counters"
    );
    let [pre, post] = arcs(process, "q");
    assert_eq!(pre, weights(&[("a->q", 1), ("b->q", 1), ("c->q", 1)]));
    assert_eq!(post, weights(&[("q->d", 1)]));
    assert_eq!(
        arcs(process, "f")[1],
        weights(&[("f->a", 1), ("f->b", 1), ("f->c", 1)])
    );
}

// TRANS-031, LANG-020: in every order of the three answers, `d` starts after the second; the third branch is not
// cancelled, its token is consumed with the `late` token, whether it arrives before or after `d` has ended, and the
// instance completes only after it.
#[test]
fn two_of_three_in_every_order() {
    let orders = [
        ["a", "b", "c"],
        ["a", "c", "b"],
        ["b", "a", "c"],
        ["b", "c", "a"],
        ["c", "a", "b"],
        ["c", "b", "a"],
    ];
    for order in orders {
        for late_first in [true, false] {
            let mut run = Run::new(&[("p.getriebe", TWO_OF_THREE)], "p", &[]);
            run.settle();
            assert_eq!(open_handlers(&mut run), ["a", "b", "c"]);
            answer(&mut run, order[0]);
            run.settle();
            assert!(
                !open_handlers(&mut run).contains(&"d".to_string()),
                "{order:?}: one arrival is not enough"
            );
            answer(&mut run, order[1]);
            run.settle();
            let mut expected = vec![order[2].to_string(), "d".to_string()];
            expected.sort();
            assert_eq!(
                open_handlers(&mut run),
                expected,
                "{order:?}: the join has fired"
            );
            assert_eq!(fired(&mut run, "q"), 1);
            let (next, last) = if late_first {
                (order[2], "d")
            } else {
                ("d", order[2])
            };
            answer(&mut run, next);
            run.settle();
            assert!(
                !run.check().completed,
                "{order:?}: `{last}` is still running"
            );
            answer(&mut run, last);
            run.settle();
            let i = run.check();
            assert!(i.completed, "{order:?}");
            assert_eq!(common::tokens(&i), 0, "{order:?}: no token is left");
            assert_eq!(fired(&mut run, "q"), 1);
            assert_eq!(fired(&mut run, "q.drop.real"), 1);
            assert_eq!(fired(&mut run, "d.start"), 1);
        }
    }
}

/// What a step of the exploration does: fire a transition, or answer an open effect.
enum Step {
    Fire(usize),
    Answer(usize),
}

// TRANS-031, TRANS-032, EXEC-010, LANG-020: every interleaving of firings and answers (all three branches may arrive
// before the join fires, or one after it, before or after `d`) reaches completion with no token left; the join and
// `d` run once on every path, no place ever holds more than its capacity, and each end state passes `driver::check`.
#[test]
fn every_interleaving_completes_with_no_token_left() {
    let mut start = Run::new(&[("p.getriebe", TWO_OF_THREE)], "p", &[]);
    let instance = start.store.load(start.id).unwrap();
    let deployed = start.store.process(instance.process).unwrap();
    let (net, description, process) = (
        deployed.net.clone(),
        deployed.description().clone(),
        deployed.process.clone(),
    );
    let (q, d_start) = (transition(&process, "q"), transition(&process, "d.start"));
    let real = place(&process, "q.real");
    let (mut ends, mut states, mut all_three_before) = (0, 0, false);
    let mut seen: HashSet<(Vec<usize>, Vec<String>, usize)> = HashSet::new();
    let mut stack = vec![start];
    while let Some(mut run) = stack.pop() {
        let instance = run.store.load(run.id).unwrap();
        let mut counts = vec![0; process.places.len()];
        for token in instance.marking.token_slice() {
            counts[token.place] += 1;
        }
        let journal = run.store.journal(run.id).unwrap();
        let runs = |t: usize| {
            journal
                .iter()
                .filter(|r| matches!(r, Record::Fire { transition, .. } if *transition == t))
                .count()
        };
        let (joins, ds) = (runs(q), runs(d_start));
        assert!(joins <= 1 && ds <= 1, "the join and `d` run once");
        if joins == 0 && counts[real] == 3 {
            all_three_before = true;
        }
        let open = run.open();
        let mut key_open: Vec<String> = open.iter().map(|e| handler(&e.kind).to_string()).collect();
        key_open.sort();
        if !seen.insert((counts.clone(), key_open, joins + 2 * ds)) {
            continue;
        }
        states += 1;
        for (p, &c) in counts.iter().enumerate() {
            assert!(
                c <= process.capacities[p],
                "{} holds {c} tokens, more than its capacity",
                process.places[p].name
            );
        }
        let mut steps: Vec<Step> = (0..net.transition_count())
            .filter(|&t| {
                instance.marking.lowest_binding(&net, t).is_some()
                    && matches!(description.evaluate(t, &instance.data), Ok(Some(_)))
            })
            .map(Step::Fire)
            .collect();
        steps.extend((0..open.len()).map(Step::Answer));
        if steps.is_empty() {
            let i = run.check();
            assert!(i.completed, "an end state is complete");
            assert_eq!(counts.iter().sum::<usize>(), 0, "no token is left");
            assert_eq!((joins, ds), (1, 1));
            ends += 1;
            continue;
        }
        assert!(
            !instance.completed,
            "the instance completes only when nothing is left"
        );
        for step in steps {
            let mut next = Run {
                store: run.store.clone(),
                id: run.id,
                log: Vec::new(),
                now: run.now,
            };
            match step {
                Step::Fire(t) => {
                    let fire = FireArgs {
                        version: instance.version,
                        transition: t,
                        binding: instance.marking.lowest_binding(&net, t).unwrap(),
                        effects: description.effects(t).to_vec(),
                        writes: description.writes(t, &instance.data).unwrap(),
                    };
                    next.store.fire(next.id, &fire).unwrap();
                }
                Step::Answer(k) => next.answer_effect(&open[k], Reply::Result(Data::new())),
            }
            stack.push(next);
        }
    }
    assert!(
        all_three_before,
        "some interleaving lets all three arrive before the join fires"
    );
    assert!(ends >= 1 && states > 100, "{ends} end states of {states}");
}

// LANG-020: `wait` larger than the number of branches, behind a sequential multi-instance node, or above the lower
// bound of a count from a variable.
#[test]
fn join_wait() {
    assert_eq!(
        codes(&[("p.getriebe", &TWO_OF_THREE.replace("[wait=2]", "[wait=4]"))]),
        [Code::JoinWait]
    );
    let multi = |attrs: &str, wait: usize| {
        format!(
            "process p\ndata n: int[1..3] control\nstart s\nservice r [{attrs}]\nand q [wait={wait}]\nend e\n\
             s -> r -> q -> e\n"
        )
    };
    for (attrs, wait, expected) in [
        ("multi=parallel count=3", 3, vec![]),
        ("multi=parallel count=3", 4, vec![Code::JoinWait]),
        ("multi=parallel count=n", 1, vec![]),
        ("multi=parallel count=n", 2, vec![Code::JoinWait]),
        ("multi=sequential count=3", 1, vec![Code::JoinWait]),
    ] {
        assert_eq!(
            codes(&[("p.getriebe", &multi(attrs, wait))]),
            expected,
            "{attrs} wait={wait}"
        );
    }
    // `wait` is a whole number of at least 1
    assert_eq!(
        codes(&[("p.getriebe", &TWO_OF_THREE.replace("[wait=2]", "[wait=0]"))]),
        [Code::Attr]
    );
}

// LANG-020: a partial join closes the block of an `and` split, at the top level of a process that no call calls.
#[test]
fn join_block() {
    let cases = [
        // no split: the branches start at the start node
        "process p\nstart s\nservice a\nservice b\nand q [wait=1]\nend e\ns -> a -> q\ns -> b -> q\nq -> e\n",
        // one incoming edge, no multi-instance node before it
        "process p\nstart s\nservice a\nand q [wait=1]\nend e\ns -> a -> q -> e\n",
        // a third branch of the split ends elsewhere
        "process p\nstart s\nand f\nservice a\nservice b\nservice c\nand q [wait=1]\nend e\nend g\n\
         s -> f\nf -> a -> q\nf -> b -> q\nf -> c -> g\nq -> e\n",
        // an edge leaves a branch
        "process p\ndata ok: bool control\nstart s\nand f\nservice a\nxor x\nservice b\nand q [wait=1]\nend e\n\
         end g\ns -> f\nf -> a -> x\nx -[ok]-> q\nx ==> g\nf -> b -> q\nq -> e\n",
        // an edge enters a branch from outside
        "process p\nstart s\nand f\nxor m\nservice a\nservice b\nservice t\nand q [wait=1]\nend e\n\
         s -> f\ns -> t -> m\nf -> m -> a -> q\nf -> b -> q\nq -> e\n",
        // a branch with two edges into the join
        "process p\nstart s\nand f\nservice a\nservice b\nand q [wait=1]\nend e\n\
         s -> f\nf -> a -> q\nf -> b -> q\na -> q\nq -> e\n",
        // a branch whose path leaves for a cycle without an exit
        "process p\ndata ok: bool control\nstart s\nand f\nservice a\nxor x\nxor y\nservice z\nservice b\n\
         and q [wait=1]\nend e\n\
         s -> f\nf -> a -> x\nx -[ok]-> q\nx ==> y\ny -> z -> y\nf -> b -> q\nq -> e\n",
        // two edges of one branch into the join, and a branch that never reaches it
        "process p\nstart s\nand f\nservice a\nservice x\nservice b\nxor y\nand q [wait=1]\nend e\n\
         s -> f\nf -> a -> q\na -> x -> q\nf -> b -> y -> b\nq -> e\n",
        // in a sub-process
        "process p\nstart s\nsubprocess sub\n  start x\n  and f\n  service a\n  service b\n  and q [wait=1]\n\
         \x20 end y\n  x -> f\n  f -> a -> q\n  f -> b -> q\n  q -> y\nend e\ns -> sub -> e\n",
    ];
    for text in cases {
        assert!(
            codes(&[("p.getriebe", text)]).contains(&Code::JoinBlock),
            "{text}"
        );
        assert_eq!(
            codes(&[("p.getriebe", text)])
                .iter()
                .filter(|&&c| c == Code::JoinBlock)
                .count(),
            1,
            "{text}"
        );
    }
    // in a process that a call activity calls
    let caller = "process main\nstart s\ncall c [process=p]\nend e\ns -> c -> e\n";
    assert_eq!(
        codes(&[("main.getriebe", caller), ("p.getriebe", TWO_OF_THREE)]),
        [Code::JoinBlock]
    );
    // in a branch of an inclusive block
    let inclusive = "process p\ndata c: bool control\nstart s\nor x\nand f\nservice a\nservice b\n\
                     and q [wait=1]\nservice d\nor j\nend e\n\
                     s -> x\nx -[c]-> f\nx ==> d\nf -> a -> q\nf -> b -> q\nq -> j\nd -> j\nj -> e\n";
    assert_eq!(codes(&[("p.getriebe", inclusive)]), [Code::OrBlock]);
    // a branch without a node, a nested `and` block and a cycle inside a branch are fine
    let fine = "process p\ndata n: int[0..3] control\nstart s\nand f\nand g\nservice a\nservice b\nand h\nxor m\n\
                service inc [in=n out=n]\nxor back\nand q [wait=1]\nend e\n\
                s -> f\nf -> q\nf -> g\ng -> a -> h\ng -> b -> h\nh -> q\nf -> m -> inc -> back\nback -[n < 3]-> m\n\
                back ==> q\nq -> e\n";
    let mut run = Run::new(
        &[("p.getriebe", fine)],
        "p",
        &[("n", getriebe_store::Value::Int(0))],
    );
    let i = run.run(|e| {
        if e.handler == "inc" {
            Reply::Result(common::data(&[("n", getriebe_store::Value::Int(3))]))
        } else {
            Reply::Result(Data::new())
        }
    });
    assert!(i.completed);
    assert_eq!(common::tokens(&i), 0);
}

// LANG-020: a partial join on a cycle.
#[test]
fn join_cycle() {
    let text = "process p\ndata again: bool control\nstart s\nxor m\nand f\nservice a\nservice b\n\
                and q [wait=1]\nservice t [out=again]\nxor x\nend e\n\
                s -> m -> f\nf -> a -> q\nf -> b -> q\nq -> t -> x\nx -[again]-> m\nx ==> e\n";
    assert_eq!(codes(&[("p.getriebe", text)]), [Code::JoinCycle]);
    // the edge of a boundary event leads back too
    let text = "process p\nstart s\nxor m\nand f\nservice a\nservice b\nand q [wait=1]\nservice h\n\
                boundary t timer \"PT1H\" on h\nend e\n\
                s -> m -> f\nf -> a -> q\nf -> b -> q\nq -> h -> e\nt -> m\n";
    assert_eq!(codes(&[("p.getriebe", text)]), [Code::JoinCycle]);
}
