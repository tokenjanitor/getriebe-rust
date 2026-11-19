//! Multi-instance nodes with a fixed count (TRANS-028, TRANS-029, DATA-008, DATA-009, LANG-019): compiled, deployed
//! in the model store and run with `driver::fire_next` and answers set by the test, with `driver::check` at the end.

mod common;

use std::collections::BTreeMap;

use common::{Reply, Run, bundle, codes, data, done, tokens};
use getriebe_compiler::Code;
use getriebe_store::deploy::Process;
use getriebe_store::{Effect, EntryKind, OutboxEntry, Value};

/// Three reviews in parallel; the release reads the result of the second copy.
const PARALLEL: &str = "process order
data total: int
data approved: bool
start placed
user review \"Review\" [multi=parallel count=3 in=total,index,count out=approved]
xor second
service release
service hold
end done
end held
placed -> review -> second
second -[review.2.approved]-> release -> done
second ==> hold -> held
";

fn names(origins: &[getriebe_store::deploy::Origin]) -> Vec<String> {
    origins.iter().map(|o| o.name.clone()).collect()
}

/// The open effect entries of the run, by the index of their copy.
fn by_index(run: &mut Run) -> BTreeMap<i64, OutboxEntry> {
    run.open()
        .into_iter()
        .filter_map(|e| {
            let EntryKind::Effect(effect) = &e.kind else {
                return None;
            };
            match effect.inputs.get("index") {
                Some(Some(Value::Int(k))) => Some((*k, e.clone())),
                _ => None,
            }
        })
        .collect()
}

fn effect(entry: &OutboxEntry) -> &Effect {
    match &entry.kind {
        EntryKind::Effect(e) => e,
        other => panic!("not an effect: {other:?}"),
    }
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

// TRANS-028, DATA-008, DATA-009, TRANS-001: three copies behind a split, in every order of arrival; each handler sees
// `index`, `count` and `total` under their plain names and answers `approved`, which lands in the variable of its
// copy; the join waits for all three, and a guard after it reads one copy by its full name.
#[test]
fn parallel_copies_join_in_every_order_of_arrival() {
    for order in permutations(&[1, 2, 3]) {
        let mut run = Run::new(
            &[("order.getriebe", PARALLEL)],
            "order",
            &[("total", Value::Int(70))],
        );
        run.settle();
        let open = by_index(&mut run);
        assert_eq!(
            open.keys().copied().collect::<Vec<_>>(),
            [1, 2, 3],
            "{order:?}"
        );
        for (&k, entry) in &open {
            let e = effect(entry);
            assert_eq!(e.handler, "review");
            assert_eq!(
                e.inputs,
                BTreeMap::from([
                    ("count".to_string(), Some(Value::Int(3))),
                    ("index".to_string(), Some(Value::Int(k))),
                    ("total".to_string(), Some(Value::Int(70))),
                ])
            );
            assert_eq!(
                e.results,
                BTreeMap::from([("approved".to_string(), format!("review.{k}.approved"))])
            );
        }
        for (n, &k) in order.iter().enumerate() {
            // nothing goes on before the last copy has ended
            assert!(
                run.open().iter().all(|e| effect(e).handler == "review"),
                "{order:?}"
            );
            run.answer_effect(
                &open[&k],
                Reply::Result(data(&[("approved", Value::Bool(k != 1))])),
            );
            run.settle();
            if n < 2 {
                assert_eq!(run.open().len(), 2 - n, "{order:?}");
            }
        }
        let i = run.run(done);
        assert!(i.completed, "{order:?}");
        assert_eq!(tokens(&i), 0);
        assert_eq!(
            run.log.last().map(String::as_str),
            Some("release"),
            "{order:?}"
        );
        for k in 1..=3 {
            assert_eq!(i.data[&format!("review.{k}.approved")], Value::Bool(k != 1));
            assert_eq!(i.data[&format!("review.{k}.index")], Value::Int(k));
        }
        assert_eq!(i.data["review.count"], Value::Int(3));
        // the node never writes the plain variable
        assert!(!i.data.contains_key("approved"));
    }
}

// TRANS-028, TRANS-001: the names and the origins of the places and transitions of a parallel node.
#[test]
fn parallel_copies_are_named_under_the_node() {
    let process = bundle(&[("order.getriebe", PARALLEL)]).processes.remove(0);
    let places = names(&process.places);
    for k in 1..=3 {
        for role in ["in", "out", "busy", "result", "failure"] {
            assert!(places.contains(&format!("review.{k}.{role}")), "{places:?}");
        }
    }
    let transitions = names(&process.transitions);
    assert!(transitions.starts_with(&[
        "review.split".to_string(),
        "review.1.start".to_string(),
        "review.1.done".to_string(),
    ]));
    assert!(transitions.contains(&"review.join".to_string()));
    for o in process.places.iter().chain(&process.transitions) {
        if o.name.starts_with("review.") {
            assert_eq!(o.node, "review", "{}", o.name);
        }
    }
    // the variables of the copies and their ranges
    let schema = &process.description.schema.variables;
    for k in 1..=3 {
        assert!(schema.contains_key(&format!("review.{k}.approved")));
        assert!(schema.contains_key(&format!("review.{k}.index")));
    }
    assert!(schema["review.count"].control);
    // every place of the scheme has the capacity 1 (TRANS-032)
    assert!(process.capacities.iter().all(|&c| c == 1));
}

const SEQUENTIAL: &str = "process order
data total: int
data approved: bool
start placed
user review \"Review\" [multi=sequential count=3 in=total,index out=approved]
end done
placed -> review -> done
";

// TRANS-029, DATA-008: a chain of three copies, one at a time, in the order of their index.
#[test]
fn sequential_copies_run_one_after_the_other() {
    let mut run = Run::new(
        &[("order.getriebe", SEQUENTIAL)],
        "order",
        &[("total", Value::Int(5))],
    );
    for k in 1..=3 {
        run.settle();
        let open = by_index(&mut run);
        assert_eq!(open.keys().copied().collect::<Vec<_>>(), [k]);
        let entry = &open[&k];
        assert_eq!(effect(entry).inputs["total"], Some(Value::Int(5)));
        run.answer_effect(
            entry,
            Reply::Result(data(&[("approved", Value::Bool(k == 2))])),
        );
    }
    let i = run.run(done);
    assert!(i.completed);
    assert_eq!(tokens(&i), 0);
    for k in 1..=3 {
        assert_eq!(i.data[&format!("review.{k}.approved")], Value::Bool(k == 2));
        assert_eq!(i.data[&format!("review.{k}.index")], Value::Int(k));
    }
    let process = bundle(&[("order.getriebe", SEQUENTIAL)])
        .processes
        .remove(0);
    let places = names(&process.places);
    // the outgoing edge of a copy is the entry of the next; the last one ends on the edge of the node
    for p in ["review.1.in", "review.1.out", "review.2.out"] {
        assert!(places.contains(&p.to_string()), "{places:?}");
    }
    for p in ["review.2.in", "review.3.in", "review.3.out"] {
        assert!(!places.contains(&p.to_string()), "{places:?}");
    }
    let transitions = names(&process.transitions);
    assert_eq!(transitions[0], "review.entry");
    assert!(!transitions.iter().any(|t| t == "review.join"));
}

const CALLER: &str = "process caller
data total: int
data ok: bool
start s
call check [multi=parallel count=2 process=checking in=total,index,count out=ok]
end e
s -> check -> e
";

const CHECKING: &str = "process checking
data total: int
data index: int
data count: int
data ok: bool
data note: text
start s
service look [in=total,index,count out=ok,note]
end e
s -> look -> e
";

// TRANS-028, TRANS-016, DATA-008, DATA-009: a call activity as the body; the called process of copy k is named
// `check.k`, so its variables are those of the copy and its handler sees the names written in the model.
#[test]
fn a_call_activity_as_body_runs_once_per_copy() {
    let files = [("caller.getriebe", CALLER), ("checking.getriebe", CHECKING)];
    let mut run = Run::new(&files, "caller", &[("total", Value::Int(9))]);
    run.settle();
    let open = by_index(&mut run);
    assert_eq!(open.keys().copied().collect::<Vec<_>>(), [1, 2]);
    for (&k, entry) in open.iter().rev() {
        let e = effect(entry);
        assert_eq!(e.handler, "look");
        assert_eq!(e.inputs["total"], Some(Value::Int(9)));
        assert_eq!(e.inputs["count"], Some(Value::Int(2)));
        assert_eq!(
            e.results,
            BTreeMap::from([
                ("note".to_string(), format!("check.{k}.note")),
                ("ok".to_string(), format!("check.{k}.ok")),
            ])
        );
        run.answer_effect(
            entry,
            Reply::Result(data(&[
                ("ok", Value::Bool(k == 2)),
                ("note", Value::Text(format!("copy {k}"))),
            ])),
        );
    }
    let i = run.run(done);
    assert!(i.completed);
    assert_eq!(tokens(&i), 0);
    for k in 1..=2 {
        assert_eq!(i.data[&format!("check.{k}.ok")], Value::Bool(k == 2));
        assert_eq!(i.data[&format!("check.{k}.index")], Value::Int(k));
        // the count of the called process is that of the node (DATA-008)
        assert!(!i.data.contains_key(&format!("check.{k}.count")));
        assert_eq!(
            i.data[&format!("check.{k}.note")],
            Value::Text(format!("copy {k}"))
        );
    }
    assert!(!i.data.contains_key("ok"));
    assert_eq!(i.data["check.count"], Value::Int(2));
}

const SUBPROCESS: &str = "process order
data total: int
data approved: bool
data small: bool
start s
subprocess review [multi=parallel count=2]
  start rs
  xor first
  service quick [in=index out=approved]
  service full [in=total,index out=approved]
  xor merge
  end re
  rs -> first
  first -[index = 1]-> quick -> merge
  first ==> full -> merge
  merge -> re
service report [in=review.1.approved,review.2.approved]
end e
s -> review -> report -> e
";

// TRANS-028, TRANS-015, DATA-008: a sub-process as the body; its block runs once per copy under `review.k.`, a
// condition inside it reads `index`, and the task after the join reads the results of both copies.
#[test]
fn a_sub_process_as_body_runs_its_block_once_per_copy() {
    let mut run = Run::new(
        &[("order.getriebe", SUBPROCESS)],
        "order",
        &[("total", Value::Int(3))],
    );
    let mut seen = Vec::new();
    let i = run.run(|e| {
        seen.push((e.handler.clone(), e.inputs.clone()));
        match e.handler.as_str() {
            "quick" => Reply::Result(data(&[("approved", Value::Bool(true))])),
            "full" => Reply::Result(data(&[("approved", Value::Bool(false))])),
            _ => done(e),
        }
    });
    assert!(i.completed);
    assert_eq!(tokens(&i), 0);
    assert!(seen.contains(&(
        "quick".to_string(),
        BTreeMap::from([("index".to_string(), Some(Value::Int(1)))])
    )));
    assert!(seen.contains(&(
        "full".to_string(),
        BTreeMap::from([
            ("index".to_string(), Some(Value::Int(2))),
            ("total".to_string(), Some(Value::Int(3))),
        ])
    )));
    assert_eq!(
        seen.last(),
        Some(&(
            "report".to_string(),
            BTreeMap::from([
                ("review.1.approved".to_string(), Some(Value::Bool(true))),
                ("review.2.approved".to_string(), Some(Value::Bool(false))),
            ])
        ))
    );
    let process = bundle(&[("order.getriebe", SUBPROCESS)])
        .processes
        .remove(0);
    let places = names(&process.places);
    for p in [
        "review.1.rs->review.1.first",
        "review.2.quick.busy",
        "review.1.full.result",
    ] {
        assert!(places.contains(&p.to_string()), "{places:?}");
    }
    let transitions = names(&process.transitions);
    for t in [
        "review.split",
        "review.1.entry",
        "review.2.first.quick",
        "review.2.re",
        "review.join",
    ] {
        assert!(transitions.contains(&t.to_string()), "{transitions:?}");
    }
    // the nodes of the block keep their own ids as origin
    let busy = process
        .places
        .iter()
        .find(|o| o.name == "review.2.quick.busy")
        .unwrap();
    assert_eq!(busy.node, "quick");
}

const NESTED: &str = "process order
data ok: bool
start s
subprocess outer [multi=parallel count=2]
  start os
  service inner [multi=sequential count=2 in=index out=ok]
  end oe
  os -> inner -> oe
service report [in=outer.2.inner.1.ok]
end e
s -> outer -> report -> e
";

// DATA-008: a multi-instance node in the body of another one adds its own parts to the names; inside it, `index` is
// the index of the inner copy.
#[test]
fn nested_copies_add_their_parts_to_the_names() {
    let mut run = Run::new(&[("order.getriebe", NESTED)], "order", &[]);
    let mut seen = Vec::new();
    let i = run.run(|e| {
        seen.push((e.handler.clone(), e.inputs.clone()));
        match e.inputs.get("index") {
            Some(Some(Value::Int(k))) => Reply::Result(data(&[("ok", Value::Bool(*k == 1))])),
            _ => done(e),
        }
    });
    assert!(i.completed);
    assert_eq!(tokens(&i), 0);
    assert_eq!(seen.iter().filter(|(h, _)| h == "inner").count(), 4);
    for (j, k) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
        assert_eq!(
            i.data[&format!("outer.{j}.inner.{k}.ok")],
            Value::Bool(k == 1)
        );
        assert_eq!(i.data[&format!("outer.{j}.inner.{k}.index")], Value::Int(k));
    }
    assert_eq!(
        seen.last().map(|(_, inputs)| inputs.clone()),
        Some(BTreeMap::from([(
            "outer.2.inner.1.ok".to_string(),
            Some(Value::Bool(true))
        )]))
    );
}

/// The places of `process` whose origin is one of the nodes `nodes`.
fn places_of(process: &Process, nodes: &[&str]) -> Vec<String> {
    process
        .places
        .iter()
        .filter(|o| nodes.contains(&o.node.as_str()))
        .map(|o| o.name.clone())
        .collect()
}

// TRANS-005, TRANS-028, TRANS-029: the places of the copies of a multi-instance node in a sub-process have origins in
// the block of the sub-process, and the place set of its scope holds the copy, edge and body places of every copy and
// no place outside: a deadline at the sub-process resets exactly these, its active place and its own timer.
#[test]
fn the_places_of_copies_lie_in_the_scope_of_the_block() {
    let text = "process p
start s
subprocess box
  start bs
  service par [multi=parallel count=2]
  service seq [multi=sequential count=2]
  end be
  bs -> par -> seq -> be
service after
end e
s -> box -> after -> e
";
    let process = bundle(&[("p.getriebe", text)]).processes.remove(0);
    let block = ["bs", "par", "seq", "be"];
    assert_eq!(
        places_of(&process, &block),
        [
            "bs->par",
            "par->seq",
            "seq->be",
            "par.1.in",
            "par.2.in",
            "par.1.out",
            "par.1.busy",
            "par.1.result",
            "par.1.failure",
            "par.2.out",
            "par.2.busy",
            "par.2.result",
            "par.2.failure",
            "seq.1.in",
            "seq.1.out",
            "seq.1.busy",
            "seq.1.result",
            "seq.1.failure",
            "seq.2.busy",
            "seq.2.result",
            "seq.2.failure",
        ]
    );
    // the places outside the block are those of the edges around it and of the task after it
    let all: Vec<String> = names(&process.places);
    let outside: Vec<&String> = all
        .iter()
        .filter(|n| !places_of(&process, &block).contains(n))
        .collect();
    assert_eq!(
        outside,
        [
            "s->box",
            "box->after",
            "after->e",
            "after.busy",
            "after.result",
            "after.failure"
        ]
    );
    let mut run = Run::new(&[("p.getriebe", text)], "p", &[]);
    let i = run.run(done);
    assert!(i.completed);
    assert_eq!(run.log, ["par", "par", "seq", "seq", "after"]);

    // TRANS-018: with a deadline at the sub-process, its cancel resets exactly the places of the block
    let timed = text
        .replace(
            "service after\n",
            "boundary late timer \"PT1H\" on box\nservice after\nend x\n",
        )
        .replace(
            "s -> box -> after -> e\n",
            "s -> box -> after -> e\nlate -> x\n",
        );
    let timed = bundle(&[("p.getriebe", &timed)]).processes.remove(0);
    let late = timed
        .transitions
        .iter()
        .position(|o| o.name == "late")
        .expect("the deadline has a transition");
    let mut reset: Vec<String> = timed.net.transitions[late]
        .withdraw
        .iter()
        .map(|&p| timed.places[p].name.clone())
        .collect();
    reset.sort();
    let mut expected = places_of(&timed, &block);
    expected.extend(["box.active".to_string(), "late.timer".to_string()]);
    expected.sort();
    assert_eq!(reset, expected);
}

// LANG-019, DATA-008: the diagnostics of multi-instance nodes with a fixed count.
#[test]
fn diagnostics_of_multi_instance_nodes() {
    let base = |node: &str, tail: &str| {
        format!("process p\ndata v: bool\ndata w: int\nstart s\n{node}\nend e\ns -> m -> e\n{tail}")
    };
    let cases: Vec<(String, Vec<Code>)> = vec![
        // more than 16 copies
        (base("service m [multi=parallel count=17]", ""), vec![Code::MultiSize]),
        // 16 is allowed
        (base("service m [multi=parallel count=16]", ""), vec![]),
        // multi and count go together
        (base("service m [multi=parallel]", ""), vec![Code::Attr]),
        (base("service m [count=2]", ""), vec![Code::Attr]),
        // not with loop
        (base("service m [multi=parallel count=2 loop while=(v)]", ""), vec![Code::Attr]),
        // a receive task is no body
        (base("receive m message \"x\" [multi=parallel count=2]", ""), vec![Code::Attr]),
        // index and count are read only inside the body
        (base("service m [multi=parallel count=2 out=index]", ""), vec![Code::Attr]),
        // one outgoing edge
        (
            "process p\nstart s\nservice m [multi=parallel count=2]\nend e\nend f\ns -> m -> e\nm -> f\n"
                .to_string(),
            vec![Code::LoopOut],
        ),
        // the body variable is written only by the copies, and read plainly outside
        (
            "process p\ndata v: bool\nstart s\nservice m [multi=parallel count=2 out=v]\nservice n [in=v]\nend e\ns -> m -> n -> e\n"
                .to_string(),
            vec![Code::MultiOut],
        ),
        (
            "process p\ndata v: bool\nstart s\nservice m [multi=sequential count=2 out=v]\nxor x\nend e\nend f\ns -> m -> x\nx -[v]-> e\nx ==> f\n"
                .to_string(),
            vec![Code::MultiOut],
        ),
        // a node outside the body that writes it makes the plain read fine
        (
            "process p\ndata v: bool\nstart s\nservice m [multi=parallel count=2 out=v]\nservice o [out=v]\nservice n [in=v]\nend e\ns -> m -> o -> n -> e\n"
                .to_string(),
            vec![],
        ),
        // the variables of a copy that does not exist
        (
            "process p\ndata v: bool\nstart s\nservice m [multi=parallel count=2 out=v]\nservice n [in=m.3.v]\nend e\ns -> m -> n -> e\n"
                .to_string(),
            vec![Code::DataUnknown],
        ),
        (
            "process p\ndata v: bool\nstart s\nservice m [multi=parallel count=2 out=v]\nxor x\nend e\nend f\ns -> m -> x\nx -[m.3.v]-> e\nx ==> f\n"
                .to_string(),
            vec![Code::DataUnknown],
        ),
        // `index` outside a body is no variable
        (base("service m [in=index]", ""), vec![Code::DataUnknown]),
        // a dotted part is a name or a number
        (
            "process p\ndata v: bool\nstart s\nservice m [multi=parallel count=2 out=v]\nxor x\nend e\nend f\ns -> m -> x\nx -[m.2x.v]-> e\nx ==> f\n"
                .to_string(),
            vec![Code::Syntax],
        ),
    ];
    for (text, expected) in &cases {
        assert_eq!(&codes(&[("p.getriebe", text)]), expected, "{text}");
    }
}

// LANG-019, TRANS-016: the called process of a multi-instance call shares `index` and `count` with the copy, so it
// declares them as an int, if at all.
#[test]
fn a_called_body_declares_index_and_count_as_int() {
    let caller = "process a\nstart s\ncall c [multi=parallel count=2 process=b in=index]\nend e\ns -> c -> e\n";
    let text_index = "process b\ndata index: text\nstart s\nend e\ns -> e\n";
    let no_index = "process b\nstart s\nend e\ns -> e\n";
    let int_index = "process b\ndata index: int[1..2]\nstart s\nend e\ns -> e\n";
    assert_eq!(
        codes(&[("a.getriebe", caller), ("b.getriebe", text_index)]),
        [Code::CallData]
    );
    assert_eq!(
        codes(&[("a.getriebe", caller), ("b.getriebe", no_index)]),
        [Code::CallData]
    );
    assert_eq!(
        codes(&[("a.getriebe", caller), ("b.getriebe", int_index)]),
        []
    );
}

// TRANS-028, TRANS-029, TRANS-001: a node with several incoming edges has one split or entry per input, named after
// the node the edge comes from.
#[test]
fn several_inputs_get_one_split_each() {
    for (order, opening) in [("parallel", "split"), ("sequential", "entry")] {
        let text = format!(
            "process p\ndata v: bool control\nstart s\nxor x\nservice a\nservice m [multi={order} count=2]\nend e\n\
             s -> x\nx -[v]-> a -> m\nx ==> m -> e\n"
        );
        let process = bundle(&[("p.getriebe", &text)]).processes.remove(0);
        let transitions = names(&process.transitions);
        for t in [format!("m.{opening}.a"), format!("m.{opening}.x")] {
            assert!(transitions.contains(&t), "{transitions:?}");
        }
        for v in [true, false] {
            let mut run = Run::new(&[("p.getriebe", &text)], "p", &[("v", Value::Bool(v))]);
            let i = run.run(done);
            assert!(i.completed);
            let expected: &[&str] = if v { &["a", "m", "m"] } else { &["m", "m"] };
            assert_eq!(run.log, expected);
        }
    }
}

// DATA-008, LANG-019, TRANS-016: a call inside a sub-process body gets `index` and `count` of the copy; the called
// process declares them as an int whose range holds their values.
#[test]
fn a_call_in_a_body_gets_index_and_count_of_the_copy() {
    let caller = "process a\ndata r: int\nstart s\nsubprocess m [multi=parallel count=3]\n  start bs\n  \
                  call c [process=b in=index,count out=r]\n  end be\n  bs -> c -> be\nend e\ns -> m -> e\n";
    let callee = |decl: &str| {
        format!(
            "process b\n{decl}\ndata r: int\nstart s\nservice w [in=index,count out=r]\nend e\ns -> w -> e\n"
        )
    };
    for (decl, expected) in [
        ("data index: int\ndata count: int", vec![]),
        ("data index: int[1..3]\ndata count: int[0..3]", vec![]),
        (
            "data index: int[1..2]\ndata count: int",
            vec![Code::CallData],
        ),
        (
            "data index: int\ndata count: int[1..2]",
            vec![Code::CallData],
        ),
        ("data index: text\ndata count: int", vec![Code::CallData]),
    ] {
        let text = callee(decl);
        let found: Vec<Code> = codes(&[("a.getriebe", caller), ("b.getriebe", &text)])
            .into_iter()
            .filter(|c| *c != Code::DataType)
            .collect();
        assert_eq!(found, expected, "{decl}");
    }
    let text = callee("data index: int[1..3]\ndata count: int[0..3]");
    let mut run = Run::new(&[("a.getriebe", caller), ("b.getriebe", &text)], "a", &[]);
    let i = run.run(|e| {
        // a call outside the copies keeps the names under its id (DATA-009)
        let (Some(Some(Value::Int(k))), Some(Some(Value::Int(n)))) =
            (e.inputs.get("c.index"), e.inputs.get("c.count"))
        else {
            panic!("{e:?}")
        };
        Reply::Result(data(&[("c.r", Value::Int(10 * n + k))]))
    });
    assert!(i.completed);
    for k in 1..=3 {
        assert_eq!(i.data[&format!("m.{k}.r")], Value::Int(30 + k));
    }
}

// DATA-008, DATA-009: the called process of a multi-instance call sees `count` of the copy, given as `in` or not, as it
// sees `index`; a range of its own that holds the count is enough.
#[test]
fn a_called_body_shares_index_and_count_with_its_copy() {
    let caller = "process a\ndata r: int\nstart s\ncall c [multi=parallel count=3 process=b out=r]\nend e\ns -> c -> e\n";
    let callee = "process b\ndata index: int[1..3]\ndata count: int[1..3]\ndata r: int\nstart s\n\
                  service w [in=index,count out=r]\nend e\ns -> w -> e\n";
    let mut run = Run::new(&[("a.getriebe", caller), ("b.getriebe", callee)], "a", &[]);
    let i = run.run(|e| {
        assert_eq!(e.inputs["count"], Some(Value::Int(3)), "{e:?}");
        let Some(Some(Value::Int(k))) = e.inputs.get("index") else {
            panic!("{e:?}")
        };
        Reply::Result(data(&[("r", Value::Int(*k))]))
    });
    assert!(i.completed);
    for k in 1..=3 {
        assert_eq!(i.data[&format!("c.{k}.r")], Value::Int(k));
    }
    // the count of the copy is not declared again under the copy
    let process = bundle(&[("a.getriebe", caller), ("b.getriebe", callee)])
        .processes
        .remove(0);
    assert!(
        !process
            .description
            .schema
            .variables
            .contains_key("c.1.count")
    );
    assert!(
        process
            .description
            .schema
            .variables
            .contains_key("c.1.index")
    );
    // nothing in the called body writes them
    let writes = callee.replace("out=r", "out=r,count");
    assert_eq!(
        codes(&[("a.getriebe", caller), ("b.getriebe", &writes)]),
        [Code::Attr]
    );
    // a range that does not hold the count is refused
    let narrow = callee.replace("data count: int[1..3]", "data count: int[1..2]");
    assert_eq!(
        codes(&[("a.getriebe", caller), ("b.getriebe", &narrow)]),
        [Code::CallData]
    );
}

// DATA-008, LANG-019: the results of a nested multi-instance node belong to its own copies, not to the copies of the
// node around it, so a plain read of them in the outer body is `E-MULTI-OUT`.
#[test]
fn a_nested_result_read_plainly_is_multi_out() {
    let text = "process p\ndata x: bool\nstart s\nsubprocess m [multi=parallel count=2]\n  start bs\n  \
                service n [multi=parallel count=2 out=x]\n  service after [in=x]\n  end be\n  bs -> n -> after -> be\n\
                end e\ns -> m -> e\n";
    assert_eq!(codes(&[("p.getriebe", text)]), [Code::MultiOut]);
    let fixed = text.replace("[in=x]", "[in=n.2.x]");
    let process = bundle(&[("p.getriebe", &fixed)]).processes.remove(0);
    let schema = &process.description.schema.variables;
    assert!(schema.contains_key("m.1.n.2.x"));
    assert!(!schema.contains_key("m.1.x"));
}

// DATA-009, LANG-019: inside a copy, two names in the model that mean one variable of the copy are refused, since a variable has
// one alias and the aliases of a request differ.
#[test]
fn two_names_of_one_copy_variable_are_refused() {
    for attrs in ["in=v,m.1.v out=v", "in=count,m.count"] {
        let text = format!(
            "process p\ndata v: bool\nstart s\nservice m [multi=parallel count=2 {attrs}]\nend e\ns -> m -> e\n"
        );
        assert_eq!(codes(&[("p.getriebe", &text)]), [Code::Attr], "{attrs}");
    }
}

/// Three reviews in parallel and a partial join that waits for two of them.
const QUORUM: &str = "process order
data approved: bool
start placed
user review \"Review\" [multi=parallel count=3 in=index out=approved]
and quorum \"2 of 3\" [wait=2]
service release
end done
placed -> review -> quorum -> release -> done
";

// TRANS-028, TRANS-031, TRANS-008: behind a parallel multi-instance node a partial join counts the copies itself: the
// split fills its gate, each copy ends in its counter `real`, the node has no join of its own and the edge to the join
// no place. In every order of arrival the release starts after the second copy, the third is consumed late, and no
// token is left.
#[test]
fn copies_deliver_to_a_partial_join_behind_them() {
    let process = bundle(&[("order.getriebe", QUORUM)]).processes.remove(0);
    let places = names(&process.places);
    assert!(!places.iter().any(|p| p == "review->quorum"), "{places:?}");
    assert!(!places.iter().any(|p| p.ends_with(".out")), "{places:?}");
    let transitions = names(&process.transitions);
    assert!(
        !transitions.iter().any(|t| t == "review.join"),
        "{transitions:?}"
    );
    for order in permutations(&[1, 2, 3]) {
        let mut run = Run::new(&[("order.getriebe", QUORUM)], "order", &[]);
        run.settle();
        let open = by_index(&mut run);
        for (n, &k) in order.iter().enumerate() {
            run.answer_effect(
                &open[&k],
                Reply::Result(data(&[("approved", Value::Bool(true))])),
            );
            run.settle();
            let release = run.open().iter().any(|e| effect(e).handler == "release");
            assert_eq!(release, n >= 1, "{order:?} after {}", n + 1);
        }
        let i = run.run(done);
        assert!(i.completed, "{order:?}");
        assert_eq!(tokens(&i), 0, "{order:?}");
        for k in 1..=3 {
            assert_eq!(i.data[&format!("review.{k}.approved")], Value::Bool(true));
        }
    }
}

// TRANS-025, DATA-008: an inclusive split in a body evaluates its conditions over `index` and `count` of the copy, so
// copy 1 takes both branches and copy 2 only the one that holds for it.
#[test]
fn an_inclusive_split_in_a_body_sees_its_copy() {
    let text = "process p
start s
subprocess m [multi=parallel count=2]
  start bs
  or g
  service a [in=index]
  service b [in=index]
  service c [in=index]
  or j
  end be
  bs -> g
  g -[index = 1]-> a -> j
  g -[count = 2]-> b -> j
  g ==> c -> j
  j -> be
end e
s -> m -> e
";
    let mut run = Run::new(&[("p.getriebe", text)], "p", &[]);
    let mut seen = Vec::new();
    let i = run.run(|e| {
        if let Some(Some(Value::Int(k))) = e.inputs.get("index") {
            seen.push((e.handler.clone(), *k));
        }
        done(e)
    });
    assert!(i.completed);
    assert_eq!(tokens(&i), 0);
    seen.sort();
    assert_eq!(
        seen,
        [
            ("a".to_string(), 1),
            ("b".to_string(), 1),
            ("b".to_string(), 2)
        ]
    );
}
