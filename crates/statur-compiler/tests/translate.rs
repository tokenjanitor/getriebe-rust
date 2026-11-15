//! The translation of process graphs into nets (`docs/spec/translation.md`). Each construct is compiled from the
//! notation, deployed into the model store and run with `driver::fire_next` and answers set by the test; every run
//! ends with `driver::check`, which replays the journal through the reference stepper and checks every firing against
//! the description.

use std::collections::{BTreeMap, BTreeSet};

use statur_compiler::{
    Bundle, Code, DEFAULT_ATTEMPTS, DEFAULT_LEASE, Source, compile, parse, translate,
};
use statur_store::deploy::InboxKind;
use statur_store::driver;
use statur_store::{
    Answer, Data, Effect, EntryKind, EntryState, Instance, InstanceId, ModelStore, OutboxEntry,
    Record, Store, Value,
};

fn bundle(files: &[(&str, &str)]) -> Bundle {
    let sources: Vec<Source> = files
        .iter()
        .map(|&(file, text)| Source { file, text })
        .collect();
    let bundle = compile(&sources).unwrap_or_else(|d| {
        panic!(
            "{}",
            d.iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    bundle
        .validate()
        .expect("the bundle passes the check of the store");
    bundle
}

fn codes(files: &[(&str, &str)]) -> Vec<Code> {
    let sources: Vec<Source> = files
        .iter()
        .map(|&(file, text)| Source { file, text })
        .collect();
    match compile(&sources) {
        Ok(_) => Vec::new(),
        Err(d) => d.iter().map(|d| d.code).collect(),
    }
}

fn data(values: &[(&str, Value)]) -> Data {
    values
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

/// A deployed bundle and one instance of its process `name`, created at time 0 with `start`.
struct Run {
    store: ModelStore,
    id: InstanceId,
    /// The handlers of the effects that were answered and `timer` for each timer, in order.
    log: Vec<String>,
    now: u64,
}

/// What a test answers to an effect.
enum Reply {
    Result(Data),
    Failure,
}

impl Run {
    fn new(files: &[(&str, &str)], name: &str, start: &[(&str, Value)]) -> Run {
        let bundle = bundle(files);
        let mut store = ModelStore::new();
        let deployment = store
            .deploy(&bundle)
            .expect("the model store deploys the bundle");
        let version = deployment
            .processes
            .iter()
            .find(|v| v.name == name)
            .expect("the process is in the bundle");
        let id = store
            .create(version.id, 0, &data(start))
            .expect("the instance is created");
        Run {
            store,
            id,
            log: Vec::new(),
            now: 0,
        }
    }

    /// Fires until no transition is enabled.
    fn settle(&mut self) {
        for _ in 0..1000 {
            if driver::fire_next(&mut self.store, self.id)
                .expect("the firing step succeeds")
                .is_none()
            {
                return;
            }
        }
        panic!("more than 1000 firings in a row");
    }

    fn open(&mut self) -> Vec<OutboxEntry> {
        self.store
            .outbox(self.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.state == EntryState::Open)
            .collect()
    }

    /// Answers the open effect `entry` with `reply`, after one lease, or after every attempt for a failure.
    fn answer_effect(&mut self, entry: &OutboxEntry, reply: Reply) {
        let EntryKind::Effect(effect) = &entry.kind else {
            panic!("not an effect: {entry:?}");
        };
        self.now += 10;
        self.log.push(effect.handler.clone());
        match reply {
            Reply::Result(values) => {
                self.store.lease(entry.id, 0, self.now).unwrap();
                self.store
                    .answer(
                        entry.id,
                        Answer::Result {
                            attempt: 1,
                            time: self.now,
                            values,
                        },
                    )
                    .unwrap();
            }
            Reply::Failure => {
                for a in 0..effect.attempt_limit {
                    self.store.lease(entry.id, a, self.now).unwrap();
                }
                self.store
                    .answer(
                        entry.id,
                        Answer::Failure {
                            attempt: effect.attempt_limit,
                            time: self.now,
                        },
                    )
                    .unwrap();
            }
        }
    }

    fn answer_timer(&mut self, entry: &OutboxEntry) {
        assert!(matches!(entry.kind, EntryKind::Timer { .. }), "{entry:?}");
        self.log.push("timer".to_string());
        self.store.answer(entry.id, Answer::Timer).unwrap();
    }

    /// Fires and answers until nothing is enabled and no entry is open: the first open effect first, with `reply`,
    /// and a timer only when no effect is open.
    fn run(&mut self, mut reply: impl FnMut(&Effect) -> Reply) -> Instance {
        for _ in 0..1000 {
            self.settle();
            let open = self.open();
            let effect = open.iter().find(|e| matches!(e.kind, EntryKind::Effect(_)));
            match (effect, open.first()) {
                (Some(entry), _) => {
                    let EntryKind::Effect(effect) = &entry.kind else {
                        unreachable!()
                    };
                    let r = reply(effect);
                    self.answer_effect(&entry.clone(), r);
                }
                (None, Some(timer)) => self.answer_timer(&timer.clone()),
                (None, None) => return self.check(),
            }
        }
        panic!("more than 1000 answers");
    }

    fn check(&mut self) -> Instance {
        driver::check(&mut self.store, self.id).expect("the stored instance passes the check")
    }
}

/// An effect handler that answers every effect with no values.
fn done(_: &Effect) -> Reply {
    Reply::Result(Data::new())
}

fn tokens(i: &Instance) -> usize {
    i.marking.token_slice().len()
}

// TRANS-008, TRANS-009
#[test]
fn a_sequence_runs_to_its_end() {
    let text = "process p\nstart s\nservice a\nuser b\nend e\ns -> a -> b -> e\n";
    let mut run = Run::new(&[("p.statur", text)], "p", &[]);
    let i = run.run(done);
    assert!(i.completed);
    assert_eq!(run.log, ["a", "b"]);
}

// TRANS-008: several edges leave the start node, and the branches end on their own at the top level.
#[test]
fn edges_from_the_start_node_start_parallel_branches() {
    let text = "process p\nstart s\nservice a\nservice b\nend e\nend f\ns -> a -> e\ns -> b -> f\n";
    let bundle = bundle(&[("p.statur", text)]);
    assert_eq!(bundle.processes[0].counts.iter().sum::<usize>(), 2);
    let mut run = Run::new(&[("p.statur", text)], "p", &[]);
    run.settle();
    assert_eq!(run.open().len(), 2, "both tasks start");
    assert!(run.run(done).completed);
}

// TRANS-009, LANG-009: handler, input and result variables, attempts and lease from the task, then from the
// process, then the defaults of the compiler.
#[test]
fn effects_take_their_settings_from_the_task_the_process_and_the_defaults() {
    let with_defaults = "process p\ndata x: int\ndata y: text\neffects attempts=4 lease=PT30S\n\
                         start s\n\
                         service a [handler=billing.charge in=x out=y attempts=5 lease=PT2M]\n\
                         service b [lease=PT5S]\n\
                         end e\ns -> a -> b -> e\n";
    let plain = "process q\nstart s\nscript c\nend e\ns -> c -> e\n";
    let bundle = bundle(&[("p.statur", with_defaults), ("q.statur", plain)]);
    let spec = |process: usize, handler: &str| {
        bundle.processes[process]
            .description
            .transitions
            .iter()
            .flat_map(|t| &t.effects)
            .find(|e| e.handler == handler)
            .unwrap_or_else(|| panic!("no effect {handler}"))
            .clone()
    };
    let a = spec(0, "billing.charge");
    assert_eq!((a.attempt_limit, a.lease_duration), (5, 120_000));
    assert_eq!(a.inputs, BTreeSet::from(["x".to_string()]));
    assert_eq!(a.results, BTreeSet::from(["y".to_string()]));
    let b = spec(0, "b");
    assert_eq!((b.attempt_limit, b.lease_duration), (4, 5_000));
    assert!(b.inputs.is_empty() && b.results.is_empty());
    let c = spec(1, "c");
    assert_eq!(
        (c.attempt_limit, c.lease_duration),
        (DEFAULT_ATTEMPTS, DEFAULT_LEASE)
    );
    assert_eq!((DEFAULT_ATTEMPTS, DEFAULT_LEASE), (3, 60_000));

    // the store writes them into the outbox entries, with the inputs after the writes and the results
    let mut run = Run::new(
        &[("p.statur", with_defaults), ("q.statur", plain)],
        "p",
        &[("x", Value::Int(7))],
    );
    run.settle();
    let open = run.open();
    let EntryKind::Effect(effect) = &open[0].kind else {
        panic!("{open:?}")
    };
    assert_eq!((effect.attempt_limit, effect.lease_duration), (5, 120_000));
    assert_eq!(
        effect.inputs,
        BTreeMap::from([("x".to_string(), Some(Value::Int(7)))])
    );
    let i = run.run(|e| {
        if e.handler == "billing.charge" {
            Reply::Result(data(&[("y", Value::Text("paid".into()))]))
        } else {
            Reply::Result(Data::new())
        }
    });
    assert!(i.completed);
    assert_eq!(i.data["y"], Value::Text("paid".into()));
    assert_eq!(run.log, ["billing.charge", "b"]);
}

// TRANS-009: every task kind with a handler is an effect; several incoming edges merge, several outgoing ones split.
#[test]
fn every_task_kind_is_an_effect() {
    let text = "process p\nstart s\nuser a\nservice b\nscript c\nsend d\nmanual f\nrule g\nend e\n\
                s -> a -> b -> c -> d -> f -> g -> e\n";
    let mut run = Run::new(&[("p.statur", text)], "p", &[]);
    assert!(run.run(done).completed);
    assert_eq!(run.log, ["a", "b", "c", "d", "f", "g"]);

    let merge = "process p\nstart s\nservice a\nservice b\nservice c\nand j\nend e\n\
                 s -> a\na -> b -> j\na -> c -> j\nj -> e\n";
    let mut run = Run::new(&[("p.statur", merge)], "p", &[]);
    assert!(run.run(done).completed);
    assert_eq!(run.log, ["a", "b", "c"]);
}

// TRANS-010: a failure without a catcher leaves the busy and the failure token; the instance does not complete.
#[test]
fn a_failed_task_leaves_the_instance_stuck() {
    let text = "process p\nstart s\nservice a [attempts=2]\nend e\ns -> a -> e\n";
    let mut run = Run::new(&[("p.statur", text)], "p", &[]);
    let i = run.run(|_| Reply::Failure);
    assert!(!i.completed);
    assert_eq!(tokens(&i), 2);
    let process = &bundle(&[("p.statur", text)]).processes[0];
    let mut places: Vec<&str> = i
        .marking
        .token_slice()
        .iter()
        .map(|t| process.places[t.place].name.as_str())
        .collect();
    places.sort_unstable();
    assert_eq!(places, ["a.busy", "a.failure"]);
}

const APPROVAL: &str = include_str!("../../../examples/intro/approval.statur");

// TRANS-003: the introductory approval example, both ways.
#[test]
fn an_exclusive_split_takes_the_edge_of_its_condition() {
    for (approved, handler) in [(true, "book"), (false, "reject")] {
        let mut run = Run::new(
            &[("approval.statur", APPROVAL)],
            "order_approval",
            &[("total", Value::Int(100))],
        );
        let i = run.run(|e| {
            if e.handler == "check" {
                Reply::Result(data(&[("approved", Value::Bool(approved))]))
            } else {
                Reply::Result(Data::new())
            }
        });
        assert!(i.completed);
        assert_eq!(run.log, ["check", handler]);
    }
}

// TRANS-003: the conditions are tried in file order, the default takes what none matches, and an unset variable
// leaves the token in place.
#[test]
fn exclusive_conditions_apply_in_file_order() {
    let text = "process p\ndata n: int\nstart s\nxor g\nservice small\nservice middle\nservice other\n\
                xor m\nend e\n\
                s -> g\ng -[n < 10]-> small -> m\ng -[n < 100]-> middle -> m\ng ==> other -> m\nm -> e\n";
    for (n, handler) in [(5, "small"), (50, "middle"), (500, "other")] {
        let mut run = Run::new(&[("p.statur", text)], "p", &[("n", Value::Int(n))]);
        assert!(run.run(done).completed, "{n}");
        assert_eq!(run.log, [handler], "{n}");
    }
    let mut run = Run::new(&[("p.statur", text)], "p", &[]);
    let i = run.run(done);
    assert!(!i.completed);
    assert!(run.log.is_empty());
    assert_eq!(tokens(&i), 1);

    // the guards themselves: the second condition excludes the first, the default excludes both
    let process = &bundle(&[("p.statur", text)]).processes[0];
    let guard = |name: &str| {
        let t = process
            .transitions
            .iter()
            .position(|o| o.name == name)
            .unwrap_or_else(|| panic!("no transition {name}"));
        process.description.transitions[t]
            .guard
            .as_ref()
            .map(statur_store::expr::encode)
    };
    assert_eq!(guard("g.small").unwrap(), "(< (var \"n\") 10)");
    assert_eq!(
        guard("g.middle").unwrap(),
        "(and (< (var \"n\") 100) (not (< (var \"n\") 10)))"
    );
    assert_eq!(
        guard("g.other").unwrap(),
        "(and (not (< (var \"n\") 10)) (not (< (var \"n\") 100)))"
    );
    assert_eq!(guard("m.small"), None);
}

// TRANS-003, DATA-006: enum values and control data in conditions.
#[test]
fn conditions_compare_enum_values() {
    let text = "process p\ndata level: enum(low, high) control\nstart s\nxor g\nservice a\nservice b\nend e\nend f\n\
                s -> g\ng -[level = low]-> a -> e\ng -[level = high]-> b -> f\n";
    for (level, handler) in [("low", "a"), ("high", "b")] {
        let mut run = Run::new(
            &[("p.statur", text)],
            "p",
            &[("level", Value::Text(level.into()))],
        );
        assert!(run.run(done).completed);
        assert_eq!(run.log, [handler]);
    }
}

// TRANS-011: both branches run, in either order of the answers, and the join waits for both.
#[test]
fn a_parallel_split_and_join() {
    let text = "process p\nstart s\nand f\nservice a\nservice b\nand j\nservice c\nend e\n\
                s -> f\nf -> a -> j\nf -> b -> j\nj -> c -> e\n";
    for first in [0, 1] {
        let mut run = Run::new(&[("p.statur", text)], "p", &[]);
        run.settle();
        let open = run.open();
        assert_eq!(open.len(), 2);
        run.answer_effect(&open[first], Reply::Result(Data::new()));
        run.settle();
        assert_eq!(run.open().len(), 1, "the join waits for the other branch");
        let i = run.run(done);
        assert!(i.completed);
        assert_eq!(run.log.last().map(String::as_str), Some("c"));
        assert_eq!(run.log.len(), 3);
    }
}

// TRANS-012: a cycle through an exclusive merge and split.
#[test]
fn a_cycle_through_exclusive_gateways() {
    let text = "process p\ndata n: int[0..5] control\nstart s\nxor back\nservice inc [in=n out=n]\nxor again\n\
                end e\n\
                s -> back -> inc -> again\nagain -[n < 3]-> back\nagain ==> e\n";
    let mut run = Run::new(&[("p.statur", text)], "p", &[("n", Value::Int(0))]);
    let i = run.run(increment);
    assert!(i.completed);
    assert_eq!(run.log, ["inc", "inc", "inc"]);
    assert_eq!(i.data["n"], Value::Int(3));
}

/// Answers every effect with its input `n` plus one.
fn increment(e: &Effect) -> Reply {
    let Some(Some(Value::Int(n))) = e.inputs.get("n") else {
        panic!("no n: {e:?}")
    };
    Reply::Result(data(&[("n", Value::Int(n + 1))]))
}

// TRANS-012, TRANS-015: `loop while` tests after each run, so the node runs at least once.
#[test]
fn a_standard_loop_tests_after_each_run() {
    let text = "process p\ndata n: int\nstart s\nservice inc [in=n out=n loop while=(n < 3)]\nend e\n\
                s -> inc -> e\n";
    for (start, runs) in [(0, 3), (5, 1)] {
        let mut run = Run::new(&[("p.statur", text)], "p", &[("n", Value::Int(start))]);
        let i = run.run(increment);
        assert!(i.completed);
        assert_eq!(run.log.len(), runs, "from {start}");
    }
    let process = bundle(&[("p.statur", text)]).processes.remove(0);
    let names: Vec<&str> = process
        .places
        .iter()
        .chain(&process.transitions)
        .map(|o| o.name.as_str())
        .collect();
    for name in [
        "inc.ran",
        "inc.back",
        "inc.start.s",
        "inc.start.loop",
        "inc.again",
        "inc.leave",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    assert!(!names.iter().any(|n| n.contains('#')), "{names:?}");
    // a sub-process loops as a whole
    let block = "process p\ndata n: int\nstart s\nsubprocess b [loop while=(n < 2)]\n  start bs\n\
                 \x20 service inc [in=n out=n]\n  service log\n  end be\n  bs -> inc -> log -> be\n\
                 end e\ns -> b -> e\n";
    let mut run = Run::new(&[("p.statur", block)], "p", &[("n", Value::Int(0))]);
    assert!(run.run(increment_or_done).completed);
    assert_eq!(run.log, ["inc", "log", "inc", "log"]);
}

fn increment_or_done(e: &Effect) -> Reply {
    if e.inputs.contains_key("n") {
        increment(e)
    } else {
        done(e)
    }
}

// TRANS-013: a timer catch waits for its timer, whose deadline is the duration after the firing.
#[test]
fn a_timer_catch_waits_for_its_timer() {
    let text = "process p\nstart s\ncatch t timer \"PT1H\"\nend e\ns -> t -> e\n";
    let mut run = Run::new(&[("p.statur", text)], "p", &[]);
    run.settle();
    let open = run.open();
    assert_eq!(open.len(), 1);
    assert!(
        matches!(open[0].kind, EntryKind::Timer { deadline, .. } if deadline == 3_600_000),
        "{open:?}"
    );
    let i = run.run(done);
    assert!(i.completed);
    assert_eq!(run.log, ["timer"]);
}

// TRANS-013: a message catch and a receive task consume a token of the message place of their name; both catches of
// one name share it, with the `out` variables as the variables a message writes. Running them needs the message
// step of the store.
#[test]
fn message_catches_share_the_place_of_their_name() {
    let text = "process p\ndata amount: int\nstart s\ncatch c message \"payment\" [out=amount]\n\
                receive r \"Receive\" message \"payment\" [out=amount]\ncatch d message \"note\"\nend e\n\
                s -> c -> r -> d -> e\n";
    let process = &bundle(&[("p.statur", text)]).processes[0];
    let messages: Vec<(&str, &InboxKind)> = process
        .inbox
        .iter()
        .filter(|(_, k)| matches!(k, InboxKind::Message { .. }))
        .map(|(&p, k)| (process.places[p].name.as_str(), k))
        .collect();
    assert_eq!(
        messages,
        [
            (
                "message \"payment\"",
                &InboxKind::Message {
                    name: "payment".into(),
                    writes: BTreeSet::from(["amount".to_string()])
                }
            ),
            (
                "message \"note\"",
                &InboxKind::Message {
                    name: "note".into(),
                    writes: BTreeSet::new()
                }
            ),
        ]
    );
    let consumes = |name: &str| {
        let t = process
            .transitions
            .iter()
            .position(|o| o.name == name)
            .unwrap();
        let pre = &process.net.transitions[t].pre;
        (0..pre.len())
            .filter(|&p| pre[p] > 0)
            .map(|p| process.places[p].name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(consumes("c"), ["s->c", "message \"payment\""]);
    assert_eq!(consumes("r"), ["c->r", "message \"payment\""]);
    // the instance waits for the message
    let mut run = Run::new(&[("p.statur", text)], "p", &[]);
    let i = run.run(done);
    assert!(!i.completed);
    assert_eq!(tokens(&i), 1);
}

const WAITING: &str = include_str!("../../../examples/intro/waiting.statur");

// TRANS-014: the introductory waiting example without a payment: after three deadlines with a reminder each, the
// instance is cancelled.
#[test]
fn an_event_based_gateway_takes_the_timer_when_no_message_comes() {
    let mut run = Run::new(
        &[("waiting.statur", WAITING)],
        "payment_wait",
        &[("reminders", Value::Int(0))],
    );
    let reminders = |e: &Effect| {
        let Some(Some(Value::Int(n))) = e.inputs.get("reminders") else {
            panic!("{e:?}")
        };
        Reply::Result(data(&[("reminders", Value::Int(n + 1))]))
    };
    let i = run.run(reminders);
    assert!(i.completed);
    assert_eq!(
        run.log,
        ["timer", "remind", "timer", "remind", "timer", "remind"]
    );
    assert_eq!(i.data["reminders"], Value::Int(3));
    // the gateway requests the timer and waits in its place; the payment would come through the message place
    let process = &bundle(&[("waiting.statur", WAITING)]).processes[0];
    let names: Vec<&str> = process.places.iter().map(|o| o.name.as_str()).collect();
    for name in ["wait.waiting", "late.timer", "message \"payment\""] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    assert!(!names.iter().any(|n| n.starts_with("wait->")), "{names:?}");
}

// TRANS-014, NET-010: the first event wins and withdraws the timers of the other branches.
#[test]
fn the_first_timer_withdraws_the_others() {
    let text = "process p\nstart s\neventgw g\ncatch soon timer \"PT1M\"\ncatch late timer \"PT1H\"\n\
                service a\nservice b\nend e\nend f\n\
                s -> g\ng -> soon -> a -> e\ng -> late -> b -> f\n";
    let process = bundle(&[("p.statur", text)]).processes.remove(0);
    let at = |name: &str| {
        process
            .transitions
            .iter()
            .position(|o| o.name == name)
            .unwrap()
    };
    let place = |name: &str| process.places.iter().position(|o| o.name == name).unwrap();
    assert_eq!(
        process.net.transitions[at("soon")].withdraw,
        [place("late.timer")]
    );
    assert_eq!(
        process.net.transitions[at("late")].withdraw,
        [place("soon.timer")]
    );
    // both timers have answered before the gateway fires: the first catch consumes its token, the withdraw removes
    // the other, and the instance completes without a token left behind
    let mut run = Run::new(&[("p.statur", text)], "p", &[]);
    run.settle();
    let timers = run.open();
    assert_eq!(timers.len(), 2);
    for t in &timers {
        run.answer_timer(t);
    }
    let commit = driver::fire_next(&mut run.store, run.id).unwrap().unwrap();
    assert_eq!(commit.firing.withdrawn.len(), 1);
    assert_eq!(commit.firing.withdrawn[0].place, place("late.timer"));
    let i = run.run(done);
    assert!(i.completed);
    assert_eq!(run.log, ["timer", "timer", "a"]);
}

// TRANS-015: an embedded sub-process runs in place on the data of its process, and its end produces the outgoing
// tokens of the sub-process.
#[test]
fn an_embedded_sub_process_runs_in_place() {
    let text = "process p\ndata n: int\nstart s\nsubprocess b\n  start bs\n  service inc [in=n out=n]\n\
                \x20 end be\n  bs -> inc -> be\nservice after [in=n]\nend e\ns -> b -> after -> e\n";
    let mut run = Run::new(&[("p.statur", text)], "p", &[("n", Value::Int(1))]);
    let mut seen = None;
    let i = run.run(|e| {
        if e.handler == "after" {
            seen = e.inputs.get("n").cloned();
            done(e)
        } else {
            increment(e)
        }
    });
    assert!(i.completed);
    assert_eq!(run.log, ["inc", "after"]);
    assert_eq!(seen, Some(Some(Value::Int(2))));
}

const FULFILMENT: &str = include_str!("../../../examples/intro/parallel.statur");
const INVOICING: &str = include_str!("../../../examples/intro/invoicing.statur");

// TRANS-016: the introductory parallel example: the call copies `order` into the called process and `invoice` back.
#[test]
fn a_call_activity_copies_its_data_in_and_out() {
    let files = [
        ("parallel.statur", FULFILMENT),
        ("invoicing.statur", INVOICING),
    ];
    let mut run = Run::new(
        &files,
        "fulfilment",
        &[("order", Value::Bytes(b"order 1".to_vec()))],
    );
    let mut inputs = None;
    let i = run.run(|e| {
        if e.handler == "write" {
            inputs = Some(e.inputs.clone());
            assert_eq!(e.results, BTreeSet::from(["invoice.invoice".to_string()]));
            Reply::Result(data(&[(
                "invoice.invoice",
                Value::Bytes(b"invoice 1".to_vec()),
            )]))
        } else {
            done(e)
        }
    });
    assert!(i.completed);
    assert_eq!(
        inputs,
        Some(BTreeMap::from([(
            "invoice.order".to_string(),
            Some(Value::Bytes(b"order 1".to_vec()))
        )]))
    );
    assert_eq!(i.data["invoice"], Value::Bytes(b"invoice 1".to_vec()));
    assert_eq!(i.data["invoice.order"], Value::Bytes(b"order 1".to_vec()));
    let mut handlers = run.log.clone();
    handlers.sort();
    assert_eq!(handlers, ["box", "pick", "write"]);
}

// TRANS-016, DATA-003: the entry of a call unsets every variable of the called process before it copies the inputs,
// so a call in a loop does not see the values of its last run; the messages of the called process are named under
// the call.
#[test]
fn a_call_starts_from_unset_variables() {
    let caller = "process a\ndata x: int\ndata y: int\nstart s\n\
                  call c [process=b in=x out=y loop while=(y < 2)]\nend e\ns -> c -> e\n";
    let called = "process b\ndata x: int\ndata y: int\ndata seen: int\nstart s\n\
                  service w [in=x,seen out=y,seen]\nend e\ns -> w -> e\n";
    let files = [("a.statur", caller), ("b.statur", called)];
    let mut run = Run::new(&files, "a", &[("x", Value::Int(0))]);
    let mut seen = Vec::new();
    let mut runs = 0;
    let i = run.run(|e| {
        seen.push(e.inputs.get("c.seen").cloned().flatten());
        runs += 1;
        Reply::Result(data(&[
            ("c.y", Value::Int(runs)),
            ("c.seen", Value::Int(runs)),
        ]))
    });
    assert!(i.completed);
    assert_eq!(seen, [None, None], "every run starts with `seen` unset");
    assert_eq!(i.data["y"], Value::Int(2));
    // the record of the entry unsets every variable of the called process and copies `x`
    let journal = run.store.journal(run.id).unwrap();
    let process = &bundle(&files).processes[0];
    let entry = process
        .transitions
        .iter()
        .position(|o| o.name == "c.entry.s")
        .unwrap();
    let Record::Fire { writes, .. } = journal
        .iter()
        .find(|r| matches!(r, Record::Fire { transition, .. } if *transition == entry))
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(
        writes,
        &BTreeMap::from([
            ("c.seen".to_string(), None),
            ("c.x".to_string(), Some(Value::Int(0))),
            ("c.y".to_string(), None),
        ])
    );

    let with_message = "process b\nstart s\ncatch m message \"ping\"\nend e\ns -> m -> e\n";
    let caller = "process a\nstart s\ncall c [process=b]\nend e\ns -> c -> e\n";
    let process = &bundle(&[("a.statur", caller), ("b.statur", with_message)]).processes[0];
    assert!(process.inbox.values().any(|k| matches!(
        k,
        InboxKind::Message { name, .. } if name == "c.ping"
    )));
}

// TRANS-016, DATA-007: a message of the caller named like a message of the called process after the naming of the
// call must declare the same variables.
#[test]
fn messages_agree_after_the_naming_of_calls() {
    let called =
        "process b\ndata v: int\nstart s\ncatch m message \"ping\" [out=v]\nend e\ns -> m -> e\n";
    let caller = "process a\ndata v: int\nstart s\ncall c [process=b]\ncatch m message \"c.ping\" [out=v]\n\
                  end e\ns -> c -> m -> e\n";
    assert_eq!(
        codes(&[("a.statur", caller), ("b.statur", called)]),
        [Code::MsgOut]
    );
}

/// The line (from 1) of the first line of `text` that starts with `start`.
fn line_of(text: &str, start: &str) -> u32 {
    text.lines()
        .position(|l| l.starts_with(start))
        .map(|i| u32::try_from(i + 1).unwrap())
        .unwrap_or_else(|| panic!("no line starts with {start:?}"))
}

// TRANS-001: names derived from the node ids, with the node, the file and the line they come from; the call is
// inlined with the names, nodes and files of the called process.
#[test]
fn places_and_transitions_are_named_after_their_nodes() {
    let process = bundle(&[("approval.statur", APPROVAL)]).processes.remove(0);
    let names = |origins: &[statur_store::deploy::Origin]| {
        origins.iter().map(|o| o.name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(
        names(&process.places),
        [
            "s->check",
            "check->decide",
            "decide->book",
            "decide->reject",
            "book->done_ok",
            "reject->done_no",
            "check.busy",
            "check.result",
            "check.failure",
            "book.busy",
            "book.result",
            "book.failure",
            "reject.busy",
            "reject.result",
            "reject.failure",
        ]
    );
    assert_eq!(
        names(&process.transitions),
        [
            "check.start",
            "check.done",
            "decide.book",
            "decide.reject",
            "book.start",
            "book.done",
            "reject.start",
            "reject.done",
            "done_ok",
            "done_no",
        ]
    );
    let check = process
        .transitions
        .iter()
        .find(|o| o.name == "check.start")
        .unwrap();
    assert_eq!(
        (check.node.as_str(), check.file.as_str(), check.line),
        ("check", "approval.statur", line_of(APPROVAL, "user "))
    );
    let edge = &process.places[0];
    assert_eq!(
        (edge.node.as_str(), edge.line),
        ("s", line_of(APPROVAL, "s -> check"))
    );

    let fulfilment = bundle(&[
        ("parallel.statur", FULFILMENT),
        ("invoicing.statur", INVOICING),
    ])
    .processes
    .remove(0);
    let write = fulfilment
        .transitions
        .iter()
        .find(|o| o.name == "invoice.write.start")
        .unwrap();
    assert_eq!(
        (write.node.as_str(), write.file.as_str(), write.line),
        ("write", "invoicing.statur", line_of(INVOICING, "service "))
    );
    assert!(
        fulfilment
            .places
            .iter()
            .any(|o| o.name == "invoice.s->invoice.write")
    );
}

// TRANS-002: every process of the bundle is compiled; all example files compile and deploy.
#[test]
fn the_examples_compile_and_deploy() {
    let mut files = Vec::new();
    for dir in ["intro", "main"] {
        let path = format!("{}/../../examples/{dir}", env!("CARGO_MANIFEST_DIR"));
        for entry in std::fs::read_dir(&path).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "statur") {
                let name = format!("{dir}/{}", path.file_name().unwrap().to_string_lossy());
                files.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    files.sort();
    // the intro examples form one bundle; the main examples are separate models, compiled one by one
    // (the collaboration example is a draft that waits for messages between instances; examples.rs checks it with the
    // other drafts)
    let draft = |n: &str| ["intro/ordering.statur", "intro/payment.statur"].contains(&n);
    let intro: Vec<(&str, &str)> = files
        .iter()
        .filter(|(n, _)| n.starts_with("intro/") && !draft(n))
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .collect();
    let b = bundle(&intro);
    assert_eq!(b.processes.len(), intro.len());
    ModelStore::new().deploy(&b).unwrap();
    let drafts: Vec<Source> = files
        .iter()
        .filter(|(n, _)| draft(n))
        .map(|(file, text)| Source { file, text })
        .collect();
    assert_eq!(drafts.len(), 2);
    let found = compile(&drafts).expect_err("the drafts wait for constructs");
    assert!(found.iter().all(|d| d.code == Code::NotYet), "{found:?}");
    for (n, t) in files.iter().filter(|(n, _)| n.starts_with("main/")) {
        let source = Source { file: n, text: t };
        match compile(&[source]) {
            Ok(b) => {
                b.validate().unwrap();
                ModelStore::new().deploy(&b).unwrap();
            }
            // a draft that waits for constructs of a later milestone
            Err(d) => assert!(d.iter().all(|d| d.code == Code::NotYet), "{n}: {d:?}"),
        }
    }
}

// LANG-010: the translation takes graphs from any reader, and checks them first.
#[test]
fn the_translation_works_on_graphs() {
    let text = "process p\nstart s\nservice a\nend e\ns -> a -> e\n";
    let mut p = parse("p.statur", text).unwrap();
    let source = Source {
        file: "p.statur",
        text,
    };
    let b = translate(std::slice::from_ref(&p), &[source]).unwrap();
    assert_eq!(b.processes[0].description.transitions.len(), 3);
    assert_eq!(b.sources[0].text, text);
    // a graph without its source text gets an empty one
    let b = translate(std::slice::from_ref(&p), &[]).unwrap();
    assert_eq!(b.sources[0].path, "p.statur");
    b.validate().unwrap();
    p.body.edges.pop();
    let codes: Vec<Code> = translate(&[p], &[])
        .unwrap_err()
        .iter()
        .map(|d| d.code)
        .collect();
    assert_eq!(codes, [Code::FlowDangling, Code::FlowOrphan]);
}

// TRANS-008, TRANS-009, TRANS-013, TRANS-014: a task, a timer catch, an event-based gateway and an end node with two
// incoming edges each have one consuming transition per edge, named after the node the edge comes from.
#[test]
fn several_incoming_edges_get_one_transition_each() {
    let text = "process p\ndata ok: bool control\nstart s\n\
                xor g1\nservice a\nservice b\nservice t\n\
                xor g2\nservice c\nservice d\ncatch w timer \"PT1M\"\n\
                xor g3\nservice f\nservice h\neventgw gw\ncatch late timer \"PT1H\"\n\
                xor g4\nservice i\nservice j\nend e\n\
                s -> g1\ng1 -[ok]-> a -> t\ng1 ==> b -> t\nt -> g2\n\
                g2 -[ok]-> c -> w\ng2 ==> d -> w\nw -> g3\n\
                g3 -[ok]-> f -> gw\ng3 ==> h -> gw\ngw -> late -> g4\n\
                g4 -[ok]-> i -> e\ng4 ==> j -> e\n";
    let process = bundle(&[("p.statur", text)]).processes.remove(0);
    let names: Vec<&str> = process
        .transitions
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    for name in [
        "t.start.a",
        "t.start.b",
        "w.start.c",
        "w.start.d",
        "gw.f",
        "gw.h",
        "e.i",
        "e.j",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    for (ok, expected) in [
        (true, ["a", "t", "c", "timer", "f", "timer", "i"]),
        (false, ["b", "t", "d", "timer", "h", "timer", "j"]),
    ] {
        let mut run = Run::new(&[("p.statur", text)], "p", &[("ok", Value::Bool(ok))]);
        assert!(run.run(done).completed);
        assert_eq!(run.log, expected);
    }
}

// TRANS-001, TRANS-016: the names of a call itself are given before those of the called process, so a node of the
// called process cannot take them.
#[test]
fn a_call_keeps_its_names() {
    let called =
        "process q\nstart s\nservice exit\nxor entry\nend return\ns -> entry -> exit -> return\n";
    let caller = "process p\nstart s\ncall c [process=q]\nend e\ns -> c -> e\n";
    let files = [("p.statur", caller), ("q.statur", called)];
    let process = bundle(&files).processes.remove(0);
    let origin = |name: &str| {
        process
            .places
            .iter()
            .chain(&process.transitions)
            .find(|o| o.name == name)
            .unwrap_or_else(|| panic!("no {name}"))
    };
    for name in ["c.entry", "c.exit", "c.return"] {
        let o = origin(name);
        assert_eq!(
            (o.node.as_str(), o.file.as_str()),
            ("c", "p.statur"),
            "{name}"
        );
    }
    let o = origin("c.return#2");
    assert_eq!((o.node.as_str(), o.file.as_str()), ("return", "q.statur"));
    let mut run = Run::new(&files, "p", &[]);
    assert!(run.run(done).completed);
    assert_eq!(run.log, ["exit"]);
}
