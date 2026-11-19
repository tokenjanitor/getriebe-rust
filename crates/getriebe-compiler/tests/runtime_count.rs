//! Multi-instance nodes with a count from a variable (TRANS-030, DATA-008, LANG-019): *K* copies, of which the first
//! *n* run and the others are skipped. The models are compiled, deployed in the model store and run with
//! `driver::fire_next` and answers set by the test, or with every interleaving of firings and answers; every run ends
//! with `driver::check`. The diagnostics are tested at the end.

mod common;

use std::collections::{BTreeMap, HashSet};

use common::{Reply, Run, bundle, codes, data, done, tokens};
use getriebe_compiler::Code;
use getriebe_store::data::Domain;
use getriebe_store::deploy::Process;
use getriebe_store::expr::{Assignment, Expr, Op};
use getriebe_store::{Data, EntryKind, FireArgs, OutboxEntry, Record, Store, Value};

/// Up to three reviews in parallel, at least none.
const PARALLEL: &str = "process order
data n: int[0..3] control
data approved: bool
start placed
service review [multi=parallel count=n in=index,count out=approved]
service release
end done
placed -> review -> release -> done
";

/// The same as a chain.
const SEQUENTIAL: &str = "process order
data n: int[0..3] control
data approved: bool
start placed
service review [multi=sequential count=n in=index,count out=approved]
service release
end done
placed -> review -> release -> done
";

/// Two to four reviews, of which the partial join waits for two.
const QUORUM: &str = "process order
data n: int[2..4] control
start placed
service review [multi=parallel count=n in=index]
and quorum [wait=2]
service release
end done
placed -> review -> quorum -> release -> done
";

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

fn has_transition(process: &Process, name: &str) -> bool {
    process.transitions.iter().any(|o| o.name == name)
}

/// What transition `name` consumes and produces, as place names.
fn arcs(process: &Process, name: &str) -> [Vec<String>; 2] {
    let t = &process.net.transitions[transition(process, name)];
    let row = |r: &[usize]| {
        (0..r.len())
            .flat_map(|p| std::iter::repeat_n(process.places[p].name.clone(), r[p]))
            .collect()
    };
    [row(&t.pre), row(&t.post)]
}

fn guard(process: &Process, name: &str) -> Option<Expr> {
    process.description.transitions[transition(process, name)]
        .guard
        .clone()
}

fn compare(op: Op, var: &str, k: i64) -> Expr {
    Expr::Binary(
        op,
        Box::new(Expr::Var(var.to_string())),
        Box::new(Expr::Lit(Value::Int(k))),
    )
}

fn handler(entry: &OutboxEntry) -> &str {
    match &entry.kind {
        EntryKind::Effect(e) => &e.handler,
        other => panic!("not an effect: {other:?}"),
    }
}

/// The open effect entries of the review copies, by the index of their copy.
fn reviews(run: &mut Run) -> BTreeMap<i64, OutboxEntry> {
    run.open()
        .into_iter()
        .filter_map(|e| {
            let EntryKind::Effect(effect) = &e.kind else {
                return None;
            };
            match effect.inputs.get("index") {
                Some(Some(Value::Int(k))) if effect.handler == "review" => Some((*k, e.clone())),
                _ => None,
            }
        })
        .collect()
}

fn permutations(items: &[i64]) -> Vec<Vec<i64>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut out = Vec::new();
    for (i, &x) in items.iter().enumerate() {
        let mut rest = items.to_vec();
        rest.remove(i);
        for mut p in permutations(&rest) {
            p.insert(0, x);
            out.push(p);
        }
    }
    out
}

/// The number of firings of transition `name` in the journal of the run.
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

// TRANS-030, TRANS-033, DATA-008, TRANS-001, TRANS-032: the split copies `n` into `review.count`; copies above the
// lower bound start only while the copy is at least their number and have a skip transition with the opposite guard;
// copies up to the lower bound have neither. `review.count` has the range of `n` and is control data.
#[test]
fn copies_above_the_lower_bound_have_a_guard_and_a_skip() {
    let text = PARALLEL.replace("int[0..3]", "int[1..3]");
    let process = bundle(&[("order.getriebe", &text)]).processes.remove(0);
    let split = &process.description.transitions[transition(&process, "review.split")];
    assert_eq!(split.data[0], Assignment::copy("review.count", "n"));
    assert!(!has_transition(&process, "review.1.skip"));
    assert_eq!(guard(&process, "review.1.start"), None);
    for k in 2..=3 {
        let skip = format!("review.{k}.skip");
        assert_eq!(
            arcs(&process, &skip),
            [
                vec![format!("review.{k}.in")],
                vec![format!("review.{k}.out")]
            ]
        );
        assert_eq!(
            guard(&process, &skip),
            Some(compare(Op::Lt, "review.count", k))
        );
        assert_eq!(
            guard(&process, &format!("review.{k}.start")),
            Some(compare(Op::Ge, "review.count", k))
        );
        // the completion of the copy needs no guard: it follows its start
        assert_eq!(guard(&process, &format!("review.{k}.done")), None);
        let spec = &process.description.transitions[transition(&process, &skip)];
        assert!(spec.data.is_empty() && spec.effects.is_empty());
        assert!(
            process.net.transitions[transition(&process, &skip)]
                .requests
                .is_empty()
        );
        assert_eq!(
            process.transitions[transition(&process, &skip)].node,
            "review"
        );
    }
    let count = &process.description.schema.variables["review.count"];
    assert!(count.control);
    assert_eq!(count.domain, Domain::Range { lo: 1, hi: 3 });
    assert!(process.capacities.iter().all(|&c| c == 1));
    // with a range of one value, every copy runs and none has a guard
    let text = PARALLEL.replace("int[0..3]", "int[3..3]");
    let process = bundle(&[("order.getriebe", &text)]).processes.remove(0);
    for k in 1..=3 {
        assert!(!has_transition(&process, &format!("review.{k}.skip")));
        assert_eq!(guard(&process, &format!("review.{k}.start")), None);
    }
}

// TRANS-030, TRANS-028, DATA-008, DATA-009: for every n from the lower to the upper bound and in every order of
// arrival, copies 1 to n run and see `index` and `count` = n, the others are skipped and leave their variables unset,
// and the join waits for every copy; for n = 0 it fires at once. No token is left.
#[test]
fn parallel_runs_n_copies_for_every_n_in_every_order() {
    for n in 0..=3 {
        let all: Vec<i64> = (1..=n).collect();
        for order in permutations(&all) {
            let mut run = Run::new(
                &[("order.getriebe", PARALLEL)],
                "order",
                &[("n", Value::Int(n))],
            );
            run.settle();
            let open = reviews(&mut run);
            assert_eq!(open.keys().copied().collect::<Vec<_>>(), all, "n = {n}");
            for (&k, entry) in &open {
                let EntryKind::Effect(e) = &entry.kind else {
                    unreachable!()
                };
                assert_eq!(e.inputs["index"], Some(Value::Int(k)));
                assert_eq!(e.inputs["count"], Some(Value::Int(n)));
            }
            for (i, k) in order.iter().enumerate() {
                assert!(run.open().iter().all(|e| handler(e) == "review"));
                run.answer_effect(
                    &open[k],
                    Reply::Result(data(&[("approved", Value::Bool(true))])),
                );
                run.settle();
                assert_eq!(reviews(&mut run).len(), order.len() - i - 1);
            }
            let i = run.run(done);
            assert!(i.completed, "n = {n}, {order:?}");
            assert_eq!(tokens(&i), 0);
            assert_eq!(run.log.last().map(String::as_str), Some("release"));
            assert_eq!(i.data["review.count"], Value::Int(n));
            for k in 1..=3 {
                let ran = k <= n;
                assert_eq!(i.data.contains_key(&format!("review.{k}.index")), ran);
                assert_eq!(i.data.contains_key(&format!("review.{k}.approved")), ran);
                let skips = fired(&mut run, &format!("review.{k}.skip"));
                assert_eq!(skips, usize::from(!ran), "copy {k} of {n}");
            }
            assert_eq!(fired(&mut run, "review.join"), 1);
        }
    }
}

// TRANS-030, TRANS-029: the chain runs copies 1 to n one after the other and skips the rest, through to the outgoing
// edge of the node; n = 0 skips the whole chain.
#[test]
fn sequential_runs_n_copies_one_after_the_other() {
    let process = bundle(&[("order.getriebe", SEQUENTIAL)])
        .processes
        .remove(0);
    assert_eq!(
        arcs(&process, "review.3.skip"),
        [
            vec!["review.2.out".to_string()],
            vec!["review->release".to_string()]
        ]
    );
    assert_eq!(
        arcs(&process, "review.1.skip"),
        [
            vec!["review.1.in".to_string()],
            vec!["review.1.out".to_string()]
        ]
    );
    for n in 0..=3 {
        let mut run = Run::new(
            &[("order.getriebe", SEQUENTIAL)],
            "order",
            &[("n", Value::Int(n))],
        );
        for k in 1..=n {
            run.settle();
            let open = reviews(&mut run);
            assert_eq!(open.keys().copied().collect::<Vec<_>>(), [k], "n = {n}");
            run.answer_effect(
                &open[&k],
                Reply::Result(data(&[("approved", Value::Bool(true))])),
            );
        }
        let i = run.run(done);
        assert!(i.completed, "n = {n}");
        assert_eq!(tokens(&i), 0);
        assert_eq!(run.log.len(), n as usize + 1, "{:?}", run.log);
        for k in 1..=3 {
            assert_eq!(
                fired(&mut run, &format!("review.{k}.skip")),
                usize::from(k > n),
                "copy {k} of {n}"
            );
        }
    }
}

// LANG-019, DATA-005: a count variable that is unset when the node starts leaves `m.count` unset; no copy can start or
// be skipped, and the instance is stuck.
#[test]
fn an_unset_count_leaves_the_instance_stuck() {
    let mut run = Run::new(&[("order.getriebe", PARALLEL)], "order", &[]);
    let i = run.run(done);
    assert!(!i.completed);
    assert!(run.log.is_empty());
    assert!(!i.data.contains_key("review.count"));
    assert_eq!(fired(&mut run, "review.split"), 1);
    let process = bundle(&[("order.getriebe", PARALLEL)]).processes.remove(0);
    let marked: Vec<&str> = i
        .marking
        .token_slice()
        .iter()
        .map(|t| process.places[t.place].name.as_str())
        .collect();
    assert_eq!(marked, ["review.1.in", "review.2.in", "review.3.in"]);
}

/// A chain of copies next to a task `bump` that writes `n` while the copies run.
const BUMP: &str = "process order
data n: int[0..3] control
start placed
and fork
service review [multi=sequential count=n in=index]
service bump [out=n]
and both
end done
placed -> fork
fork -> review -> both
fork -> bump -> both
both -> done
";

// TRANS-030, DATA-008: the split copies `n` once; a write of `n` while the copies run changes neither the copy nor the
// number of copies that run, also for the copies of the chain that start after the write.
#[test]
fn the_count_is_copied_when_the_node_starts() {
    for (start, written) in [(1, 3), (3, 1), (0, 2), (2, 0)] {
        let mut run = Run::new(
            &[("order.getriebe", BUMP)],
            "order",
            &[("n", Value::Int(start))],
        );
        run.settle();
        let bump = run
            .open()
            .into_iter()
            .find(|e| handler(e) == "bump")
            .expect("bump is open");
        run.answer_effect(&bump, Reply::Result(data(&[("n", Value::Int(written))])));
        run.settle();
        let mut ran = Vec::new();
        loop {
            let open = reviews(&mut run);
            let Some((&k, entry)) = open.iter().next() else {
                break;
            };
            assert_eq!(open.len(), 1);
            ran.push(k);
            run.answer_effect(entry, Reply::Result(Data::new()));
            run.settle();
        }
        let i = run.run(done);
        assert!(i.completed);
        assert_eq!(tokens(&i), 0);
        assert_eq!(
            ran,
            (1..=start).collect::<Vec<_>>(),
            "{start} then {written}"
        );
        assert_eq!(i.data["n"], Value::Int(written));
        assert_eq!(i.data["review.count"], Value::Int(start));
    }
}

#[derive(Clone, Copy)]
enum Step {
    Fire(usize),
    Answer(usize),
}

// TRANS-030, TRANS-031, TRANS-032, LANG-020: with two to four copies before a join that waits for two, every
// interleaving of firings and answers, for every n, reaches completion with no token left: the join and the next
// step run once, after two real arrivals, no place holds more than its capacity, the skipped copies end in `skip`, and
// every end state passes `driver::check`. With n = 2 both reviews are needed.
#[test]
fn a_partial_join_behind_a_count_from_a_variable_in_every_interleaving() {
    let process = bundle(&[("order.getriebe", QUORUM)]).processes.remove(0);
    assert_eq!(
        arcs(&process, "review.4.skip")[1],
        vec!["quorum.skip".to_string()]
    );
    assert!(!has_transition(&process, "review.2.skip"));
    for (name, capacity) in [
        ("quorum.real", 4),
        ("quorum.skip", 2),
        ("quorum.late", 2),
        ("quorum.gate", 1),
    ] {
        assert_eq!(
            process.capacities[place(&process, name)],
            capacity,
            "{name}"
        );
    }
    for n in 2..=4 {
        let mut start = Run::new(
            &[("order.getriebe", QUORUM)],
            "order",
            &[("n", Value::Int(n))],
        );
        let instance = start.store.load(start.id).unwrap();
        let deployed = start.store.process(instance.process).unwrap();
        let (net, description, process) = (
            deployed.net.clone(),
            deployed.description().clone(),
            deployed.process.clone(),
        );
        let quorum = transition(&process, "quorum");
        let release = transition(&process, "release.start");
        let skips: Vec<usize> = (3..=4)
            .map(|k| transition(&process, &format!("review.{k}.skip")))
            .collect();
        let (mut ends, mut states) = (0, 0);
        let mut seen: HashSet<(Vec<usize>, Vec<i64>, usize)> = HashSet::new();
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
            let (joins, releases) = (runs(quorum), runs(release));
            assert!(joins <= 1 && releases <= 1);
            let answered = journal
                .iter()
                .filter(|r| matches!(r, Record::Inbox { .. }))
                .count();
            if joins == 1 {
                assert!(answered >= 2, "the join waits for two real arrivals");
            }
            let skipped: usize = skips.iter().map(|&t| runs(t)).sum();
            let open = run.open();
            let mut key: Vec<i64> = reviews(&mut run).keys().copied().collect();
            key.extend(open.iter().filter(|e| handler(e) == "release").map(|_| 0));
            if !seen.insert((counts.clone(), key, joins + 2 * releases + 4 * answered)) {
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
                assert_eq!(tokens(&i), 0, "no token is left");
                assert_eq!((joins, releases), (1, 1));
                assert_eq!(skipped, 4 - n as usize);
                assert_eq!(answered, n as usize + 1, "every review and the release ran");
                ends += 1;
                continue;
            }
            assert!(!instance.completed);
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
        assert!(ends >= 1 && states > 10, "n = {n}: {ends} ends of {states}");
    }
}

// TRANS-030, TRANS-025, TRANS-033, DATA-008: every copy has the same body; an inclusive split over `count` is counted
// over the values of `count` in all copies, so copy 2 has the transition for `count < 2` too, which never fires there
// (the exception of TRANS-033). Each copy takes the branch its count allows.
#[test]
fn an_inclusive_split_over_the_count_is_the_same_in_every_copy() {
    let text = "process p
data n: int[1..2] control
start s
subprocess r [multi=parallel count=n]
  start rs
  or x
  service a
  service b
  or j
  end re
  rs -> x
  x -[count >= 2]-> a -> j
  x -[count < 2]-> b -> j
  j -> re
end e
s -> r -> e
";
    let process = bundle(&[("p.getriebe", text)]).processes.remove(0);
    for k in 1..=2 {
        assert!(has_transition(&process, &format!("r.{k}.x.a")));
        assert!(has_transition(&process, &format!("r.{k}.x.b")));
    }
    for n in 1..=2 {
        let mut run = Run::new(&[("p.getriebe", text)], "p", &[("n", Value::Int(n))]);
        let i = run.run(done);
        assert!(i.completed);
        assert_eq!(tokens(&i), 0);
        let mut log = run.log.clone();
        log.sort();
        assert_eq!(log, if n == 1 { vec!["b"] } else { vec!["a", "a"] });
    }
}

// TRANS-030, DATA-008, LANG-019: a sub-process body with a count from a variable inside the body of another node: the
// inner count names a declared variable, which each outer copy copies for itself.
#[test]
fn a_nested_node_copies_its_count_per_outer_copy() {
    let text = "process p
data n: int[0..2] control
start s
subprocess outer [multi=parallel count=2]
  start os
  service inner [multi=parallel count=n in=index]
  end oe
  os -> inner -> oe
end e
s -> outer -> e
";
    let process = bundle(&[("p.getriebe", text)]).processes.remove(0);
    for j in 1..=2 {
        for k in 1..=2 {
            assert_eq!(
                guard(&process, &format!("outer.{j}.inner.{k}.skip")),
                Some(compare(Op::Lt, &format!("outer.{j}.inner.count"), k))
            );
        }
    }
    for n in 0..=2 {
        let mut run = Run::new(&[("p.getriebe", text)], "p", &[("n", Value::Int(n))]);
        let i = run.run(done);
        assert!(i.completed);
        assert_eq!(tokens(&i), 0);
        assert_eq!(run.log.len(), 2 * n as usize);
        assert_eq!(i.data["outer.1.inner.count"], Value::Int(n));
    }
}

// LANG-019, DATA-008: a called process that is the body declares `count` with a range that holds every n for which a
// copy runs, from the larger of 1 and the lower bound to K (`E-CALL-DATA`).
#[test]
fn a_called_body_declares_the_count_it_shares() {
    let callee = |range: &str| {
        format!(
            "process check\ndata count: int[{range}]\nstart s\nservice c [in=count]\nend e\ns -> c -> e\n"
        )
    };
    let caller = "process p\ndata n: int[0..3] control\nstart s\ncall r [multi=parallel count=n process=check]\n\
                  end e\ns -> r -> e\n";
    for (range, expected) in [
        ("1..3", vec![]),
        ("0..3", vec![]),
        ("2..3", vec![Code::CallData]),
        ("1..2", vec![Code::CallData]),
    ] {
        assert_eq!(
            codes(&[("p.getriebe", caller), ("check.getriebe", &callee(range))]),
            expected,
            "{range}"
        );
    }
    let callee = callee("1..3");
    for n in 0..=3 {
        let mut run = Run::new(
            &[("p.getriebe", caller), ("check.getriebe", &callee)],
            "p",
            &[("n", Value::Int(n))],
        );
        let mut seen = Vec::new();
        let i = run.run(|e| {
            seen.push(e.inputs["count"].clone());
            Reply::Result(Data::new())
        });
        assert!(i.completed);
        assert_eq!(tokens(&i), 0);
        assert_eq!(seen, vec![Some(Value::Int(n)); n as usize]);
    }
}

// LANG-019: the count variable is a declared int with a range marked control (`E-DATA-UNKNOWN`, `E-MULTI-UNBOUNDED`),
// whose upper bound is from 1 to 16 (`E-MULTI-SIZE`); inside a body, `index` and `count` are no count; a count read
// plainly outside the body that only the copies write is `E-MULTI-OUT`; `wait` above the lower bound is
// `E-JOIN-WAIT` (LANG-020).
#[test]
fn diagnostics_of_a_count_from_a_variable() {
    let model = |decl: &str, attrs: &str| {
        format!("process p\n{decl}start s\nservice r [{attrs}]\nend e\ns -> r -> e\n")
    };
    let cases: &[(&str, &str, &[Code])] = &[
        (
            "data n: int[1..16] control\n",
            "multi=parallel count=n",
            &[],
        ),
        (
            "data n: int[-2..1] control\n",
            "multi=sequential count=n",
            &[],
        ),
        ("", "multi=parallel count=n", &[Code::DataUnknown]),
        (
            "data n: int[1..3]\n",
            "multi=parallel count=n",
            &[Code::MultiUnbounded],
        ),
        (
            "data n: int\n",
            "multi=parallel count=n",
            &[Code::MultiUnbounded],
        ),
        (
            "data n: text\n",
            "multi=parallel count=n",
            &[Code::MultiUnbounded],
        ),
        (
            "data n: bool control\n",
            "multi=parallel count=n",
            &[Code::MultiUnbounded],
        ),
        (
            "data n: enum(a, b) control\n",
            "multi=parallel count=n",
            &[Code::MultiUnbounded],
        ),
        (
            "data n: int[1..17] control\n",
            "multi=parallel count=n",
            &[Code::MultiSize],
        ),
        (
            "data n: int[-3..0] control\n",
            "multi=parallel count=n",
            &[Code::MultiSize],
        ),
    ];
    for &(decl, attrs, expected) in cases {
        assert_eq!(
            codes(&[("p.getriebe", &model(decl, attrs))]),
            expected,
            "{decl} {attrs}"
        );
    }
    // inside a body, `index` and `count` are those of the copy
    for v in ["index", "count"] {
        let text = format!(
            "process p\ndata index: int[1..2] control\ndata count: int[1..2] control\nstart s\n\
             subprocess outer [multi=parallel count=2]\n  start os\n  service inner [multi=parallel count={v}]\n  \
             end oe\n  os -> inner -> oe\nend e\ns -> outer -> e\n"
        );
        assert_eq!(
            codes(&[("p.getriebe", &text)]),
            [Code::MultiUnbounded],
            "{v}"
        );
    }
    // a called process that is the body shares them with the copy; called from outside a body, they are its own
    for (v, body, expected) in [
        ("index", true, vec![Code::MultiUnbounded]),
        ("count", true, vec![Code::MultiUnbounded]),
        ("index", false, vec![]),
    ] {
        let callee = format!(
            "process q\ndata index: int[1..2] control\ndata count: int[2..2] control\nstart s\n\
             service a [multi=parallel count={v}]\nend e\ns -> a -> e\n"
        );
        let attrs = if body { " multi=parallel count=2" } else { "" };
        let caller = format!("process p\nstart s\ncall r [process=q{attrs}]\nend e\ns -> r -> e\n");
        assert_eq!(
            codes(&[("p.getriebe", &caller), ("q.getriebe", &callee)]),
            expected,
            "{v} {body}"
        );
    }
    // outside every body they are declared variables like any other
    assert_eq!(
        codes(&[(
            "p.getriebe",
            &model(
                "data count: int[1..2] control\n",
                "multi=parallel count=count"
            )
        )]),
        []
    );
    // the count of a node that only its copies write
    let text = "process p\ndata n: int[1..2] control\nstart s\nservice r [multi=parallel count=n out=n]\nend e\n\
                s -> r -> e\n";
    assert_eq!(codes(&[("p.getriebe", text)]), [Code::MultiOut]);
    // the partial join waits for at most the lower bound
    let quorum = |range: &str| QUORUM.replace("int[2..4]", range);
    assert_eq!(
        codes(&[("p.getriebe", &quorum("int[1..4]"))]),
        [Code::JoinWait]
    );
    assert_eq!(codes(&[("p.getriebe", &quorum("int[2..2]"))]), []);
}
