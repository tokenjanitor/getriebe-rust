//! The reference stepper (`exec`), step by step: the creation, a firing with its guard, data function, requests and
//! withdraw, an answer, a message, and the completion, each with the reasons why a step is not possible. A refused
//! step changes nothing.

mod common;

use common::gateway;
use getriebe_core::net::{Binding, Net, Request, Transition};
use getriebe_store::driver::{Description, TransitionSpec};
use getriebe_store::exec::{self, Change, Inbox, Kind, Refusal, Reply, State, Step};
use getriebe_store::expr::{self, Assignment, EvalError};
use getriebe_store::own_names;
use getriebe_store::{
    Data, DataError, DataSchema, EffectSpec, EntryState, Message, OutboxId, Outcome, Type, Value,
    Variable,
};
use std::collections::BTreeSet;

/// The task net has no message place.
const NONE: Inbox = Inbox::new();

const START: u64 = 1_000;

// Places of the task net.
const READY: usize = 0;
const BUSY: usize = 1;
const RESULT: usize = 2;
const FAILURE: usize = 3;
const TIMER: usize = 4;
const DONE: usize = 5;

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn data(pairs: &[(&str, Value)]) -> Data {
    pairs
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

fn transition(
    pre: &[(usize, usize)],
    post: &[(usize, usize)],
    requests: Vec<Request>,
) -> Transition {
    let weights = |arcs: &[(usize, usize)]| {
        let mut w = vec![0; 6];
        for &(p, n) in arcs {
            w[p] = n;
        }
        w
    };
    Transition {
        pre: weights(pre),
        post: weights(post),
        requests,
        withdraw: vec![],
    }
}

/// A task with a timer beside it: `begin` (0) takes the ready token, requests the effect and a timer of 50 and marks
/// the task busy; `finish` (1) takes the result, `fail` (2) the failure, `late` (3) the timer token, each into `done`;
/// `end` (4) takes the done token and leaves nothing.
fn task_net() -> Net {
    task_net_with(50, vec![])
}

/// The task net with a timer of `duration`, in which `finish` withdraws the places `withdraw`.
fn task_net_with(duration: u64, withdraw: Vec<usize>) -> Net {
    Net::new(
        6,
        vec![RESULT, FAILURE, TIMER],
        vec![
            transition(
                &[(READY, 1)],
                &[(BUSY, 1)],
                vec![
                    Request::Effect {
                        result: RESULT,
                        failure: FAILURE,
                    },
                    Request::Timer {
                        place: TIMER,
                        duration,
                    },
                ],
            ),
            Transition {
                withdraw,
                ..transition(&[(BUSY, 1), (RESULT, 1)], &[(DONE, 1)], vec![])
            },
            transition(&[(BUSY, 1), (FAILURE, 1)], &[(DONE, 1)], vec![]),
            transition(&[(TIMER, 1)], &[], vec![]),
            transition(&[(DONE, 1)], &[], vec![]),
        ],
    )
    .unwrap()
}

/// The description of the task: `begin` fires while `level` is below 2, raises it to 1 and copies `note` into
/// `input`, the input of the effect; the effect may write `answer`. `end` sets `state` to "done".
fn task_description() -> Description {
    let schema = DataSchema::new([
        ("level".to_string(), Variable::range(0, 2)),
        ("note".to_string(), Variable::new(Type::Text)),
        ("input".to_string(), Variable::new(Type::Text)),
        ("answer".to_string(), Variable::new(Type::Int)),
        ("state".to_string(), Variable::values(["open", "done"])),
    ]);
    let begin = TransitionSpec {
        effects: vec![EffectSpec {
            handler: "work".to_string(),
            attempt_limit: 3,
            lease_duration: 60_000,
            inputs: own_names(["input", "level"]),
            results: own_names(["answer"]),
        }],
        guard: Some(expr::lt(expr::var("level"), expr::int(2))),
        data: vec![
            Assignment::set("level", expr::int(1)),
            Assignment::copy("input", "note"),
        ],
    };
    let end = TransitionSpec {
        data: vec![Assignment::set("state", expr::text("done"))],
        ..TransitionSpec::default()
    };
    Description {
        schema,
        transitions: vec![
            begin,
            TransitionSpec::default(),
            TransitionSpec::default(),
            TransitionSpec::default(),
            end,
        ],
    }
}

/// A task instance with one ready token and the start data `start`.
fn task(start: &Data) -> State {
    State::create(
        &task_net(),
        &task_description(),
        &NONE,
        7,
        &[1, 0, 0, 0, 0, 0],
        START,
        start,
    )
    .unwrap()
}

fn lowest(net: &Net, state: &State, t: usize) -> Binding {
    state.marking(net).unwrap().lowest_binding(net, t).unwrap()
}

/// Fires `t` with its lowest binding.
fn fire(net: &Net, d: &Description, state: &mut State, t: usize) -> Result<exec::Fired, Refusal> {
    let binding = state
        .marking(net)
        .unwrap()
        .lowest_binding(net, t)
        .ok_or(Refusal::NotEnabled)?;
    match state.apply(
        net,
        d,
        &NONE,
        &Step::Fire {
            transition: t,
            binding,
        },
    )? {
        Change::Fired(f) => Ok(f),
        other => panic!("a firing answered {other:?}"),
    }
}

fn answer(
    net: &Net,
    d: &Description,
    state: &mut State,
    entry: OutboxId,
    reply: Reply,
) -> Result<exec::Answered, Refusal> {
    match state.apply(net, d, &NONE, &Step::Answer { entry, reply })? {
        Change::Answered(a) => Ok(a),
        other => panic!("an answer answered {other:?}"),
    }
}

/// The entries of the firing of `begin` at position 1: the effect and the timer.
fn begun() -> (OutboxId, OutboxId) {
    let id = |index| OutboxId {
        instance: 7,
        position: 1,
        index,
    };
    (id(0), id(1))
}

/// Asserts that `step` is refused with `refusal` and leaves `state` as it was.
fn refused(net: &Net, d: &Description, state: &State, step: Step, refusal: Refusal) {
    let mut after = state.clone();
    assert_eq!(
        after.apply(net, d, &NONE, &step),
        Err(refusal.clone()),
        "{step:?}"
    );
    assert_eq!(&after, state, "a refused {step:?} changed the state");
    assert_eq!(exec::step(net, d, &NONE, state, &step).err(), Some(refusal));
}

// EXEC-008: the creation gives the initial marking, every token stamped with the start time, the start data, no outbox
// entry and position 0. Start data that fail the check refuse the creation, and so do counts that do not fit the net. A
// net whose initial state is complete is completed by its creation, at position 1.
#[test]
fn the_creation_starts_with_the_initial_marking_and_the_start_data() {
    let net = task_net();
    let d = task_description();
    let start = data(&[
        ("note", Value::Text("hello".into())),
        ("level", Value::Int(0)),
    ]);
    let s = State::create(&net, &d, &NONE, 7, &[2, 0, 0, 0, 0, 0], START, &start).unwrap();
    assert_eq!(s.instance, 7);
    assert_eq!(s.tokens.len(), 2);
    assert!(s.tokens.iter().all(|k| k.place == READY && k.time == START));
    assert_eq!(s.data, start);
    assert!(s.entries.is_empty());
    assert_eq!((s.position, s.complete), (0, false));

    let refuse = |start: Data, counts: &[usize]| {
        State::create(&net, &d, &NONE, 7, counts, START, &start).err()
    };
    let counts = [1, 0, 0, 0, 0, 0];
    assert_eq!(
        refuse(data(&[("level", Value::Int(3))]), &counts),
        Some(Refusal::Data(DataError::OutOfDomain("level".into())))
    );
    assert_eq!(
        refuse(data(&[("other", Value::Int(0))]), &counts),
        Some(Refusal::Data(DataError::Undeclared("other".into())))
    );
    assert_eq!(
        refuse(data(&[("note", Value::Int(0))]), &counts),
        Some(Refusal::Data(DataError::WrongType("note".into())))
    );
    assert_eq!(refuse(Data::new(), &[1, 0]), Some(Refusal::WrongNet));
    assert_eq!(
        State::create(&net, &d, &NONE, 7, &counts, u64::MAX, &Data::new()).err(),
        Some(Refusal::OutOfRange)
    );

    // EXEC-007: no token, no entry and no transition enabled in the net.
    let empty = State::create(&net, &d, &NONE, 7, &[0; 6], START, &Data::new()).unwrap();
    assert_eq!((empty.position, empty.complete), (1, true));
}

// EXEC-003, EXEC-004: a firing of an enabled transition consumes and produces through the net core, writes the result
// of its data function computed on the data before the step, and creates one open outbox entry per request: the effect
// with its spec and the inputs copied after the writes, the timer with its deadline. Its entries are named by the
// position it reaches.
#[test]
fn a_firing_applies_the_net_core_the_data_function_and_the_requests() {
    let net = task_net();
    let d = task_description();
    let mut s = task(&data(&[
        ("level", Value::Int(0)),
        ("note", Value::Text("n".into())),
    ]));
    let (binding, writes) = s.enabled(&net, &d, 0).unwrap();
    assert_eq!(binding, lowest(&net, &s, 0));
    let before = s.clone();
    let f = fire(&net, &d, &mut s, 0).unwrap();
    assert_eq!(f.writes, writes);
    assert_eq!((f.position, s.position, f.completed), (1, 1, false));
    assert_eq!(
        s.data,
        data(&[
            ("level", Value::Int(1)),
            ("note", Value::Text("n".into())),
            ("input", Value::Text("n".into())),
        ])
    );
    assert_eq!(s.tokens.len(), 1);
    assert_eq!((s.tokens[0].place, s.tokens[0].time), (BUSY, START));
    assert_eq!(s.tokens, f.firing.produced);
    let (effect, timer) = begun();
    assert_eq!(f.entries, vec![effect, timer]);
    assert!(s.entries.values().all(|e| e.state == EntryState::Open));
    let Kind::Effect(e) = &s.entries[&effect].kind else {
        panic!("{:?}", s.entries[&effect]);
    };
    assert_eq!(
        (e.handler.as_str(), e.result_place, e.failure_place),
        ("work", RESULT, FAILURE)
    );
    assert_eq!((e.attempt_limit, e.lease_duration), (3, 60_000));
    // The inputs after the writes: `input` was copied, `level` raised.
    assert_eq!(e.inputs["input"], Some(Value::Text("n".into())));
    assert_eq!(e.inputs["level"], Some(Value::Int(1)));
    assert_eq!(e.results, own_names(["answer"]));
    assert_eq!(
        s.entries[&timer].kind,
        Kind::Timer {
            place: TIMER,
            deadline: START + 50
        }
    );

    // The pure step reaches the same state and leaves its argument alone.
    let binding = lowest(&net, &before, 0);
    let (next, change) = exec::step(
        &net,
        &d,
        &NONE,
        &before,
        &Step::Fire {
            transition: 0,
            binding,
        },
    )
    .unwrap();
    assert_eq!(next, s);
    assert!(matches!(change, Change::Fired(g) if g.entries == f.entries));
    assert_eq!(before.position, 0);
}

// EXEC-003: a transition whose guard does not hold, or reads an unset variable, is not enabled, and its firing is
// refused; so is a binding that does not enable it in the net, which the stepper reports first.
#[test]
fn a_guard_that_does_not_hold_or_cannot_be_evaluated_refuses_the_firing() {
    let net = task_net();
    let d = task_description();
    let fire0 = |s: &State| Step::Fire {
        transition: 0,
        binding: lowest(&net, s, 0),
    };

    let high = task(&data(&[("level", Value::Int(2))]));
    assert_eq!(high.enabled(&net, &d, 0), Err(Refusal::Guard));
    refused(&net, &d, &high, fire0(&high), Refusal::Guard);

    let unset = task(&Data::new());
    let cannot = Refusal::Unevaluable(EvalError::Unset("level".into()));
    assert_eq!(unset.enabled(&net, &d, 0), Err(cannot.clone()));
    refused(&net, &d, &unset, fire0(&unset), cannot);

    // The net first: `finish` is not enabled, `begin` not with a binding from an empty place.
    assert_eq!(high.enabled(&net, &d, 1), Err(Refusal::NotEnabled));
    let wrong = Binding {
        consumed: vec![vec![], vec![0], vec![], vec![], vec![], vec![]],
    };
    refused(
        &net,
        &d,
        &high,
        Step::Fire {
            transition: 0,
            binding: wrong,
        },
        Refusal::NotEnabled,
    );
    refused(
        &net,
        &d,
        &high,
        Step::Fire {
            transition: 9,
            binding: lowest(&net, &high, 0),
        },
        Refusal::NotEnabled,
    );
}

// EXEC-003: a data function that reads an unset variable fails and refuses the firing, and so do writes of a data
// function that fail the check (here a value outside the domain); the firing then changes nothing.
#[test]
fn a_failing_data_function_or_check_refuses_the_firing() {
    let net = task_net();
    let mut d = task_description();
    d.transitions[0].guard = None;
    d.transitions[0].data = vec![Assignment::set("level", expr::var("answer"))];
    let s = task(&Data::new());
    let fails = Refusal::DataFunction(EvalError::Unset("answer".into()));
    assert_eq!(s.enabled(&net, &d, 0), Err(fails.clone()));
    let step = Step::Fire {
        transition: 0,
        binding: lowest(&net, &s, 0),
    };
    refused(&net, &d, &s, step.clone(), fails);

    let s = task(&data(&[("answer", Value::Int(5))]));
    let outside = Refusal::Data(DataError::OutOfDomain("level".into()));
    assert_eq!(s.enabled(&net, &d, 0), Err(outside.clone()));
    refused(&net, &d, &s, step.clone(), outside);

    // Effect specs that do not fit the requests are refused before the writes are checked.
    let mut wrong = d.clone();
    wrong.transitions[0].effects.clear();
    refused(&net, &wrong, &s, step, Refusal::WrongEffects);
}

// EXEC-005: an answer writes its token into the place of its open entry, a result with its time and values, a failure
// with its time, a timer token with the deadline, and closes the entry with its outcome. An answer to a closed entry,
// of the wrong kind, to no entry, with values that are not result variables or out of range is refused.
#[test]
fn an_answer_writes_its_token_and_closes_its_entry() {
    let net = task_net();
    let d = task_description();
    let mut s = task(&data(&[("level", Value::Int(0))]));
    fire(&net, &d, &mut s, 0).unwrap();
    let (effect, timer) = begun();

    let result = |values: Data| Reply::Result {
        time: START + 5,
        values,
    };
    let step = |entry, reply| Step::Answer { entry, reply };
    refused(
        &net,
        &d,
        &s,
        step(effect, result(data(&[("level", Value::Int(0))]))),
        Refusal::Data(DataError::NotResult("level".into())),
    );
    refused(
        &net,
        &d,
        &s,
        step(effect, result(data(&[("answer", Value::Bool(true))]))),
        Refusal::Data(DataError::WrongType("answer".into())),
    );
    refused(
        &net,
        &d,
        &s,
        step(effect, Reply::Timer),
        Refusal::WrongKind(effect),
    );
    refused(
        &net,
        &d,
        &s,
        step(timer, Reply::Failure { time: START }),
        Refusal::WrongKind(timer),
    );
    let none = OutboxId {
        position: 9,
        ..effect
    };
    refused(
        &net,
        &d,
        &s,
        step(none, Reply::Timer),
        Refusal::NoEntry(none),
    );
    refused(
        &net,
        &d,
        &s,
        step(effect, Reply::Failure { time: u64::MAX }),
        Refusal::OutOfRange,
    );

    let a = answer(
        &net,
        &d,
        &mut s,
        effect,
        result(data(&[("answer", Value::Int(42))])),
    )
    .unwrap();
    assert_eq!(
        (a.place, a.time, a.outcome, a.position),
        (RESULT, START + 5, Outcome::Result, 2)
    );
    assert_eq!((a.token.place, a.token.time), (RESULT, START + 5));
    assert!(s.tokens.contains(&a.token));
    assert_eq!(s.data["answer"], Value::Int(42));
    assert_eq!(
        s.entries[&effect].state,
        EntryState::Closed(Outcome::Result)
    );
    refused(
        &net,
        &d,
        &s,
        step(effect, result(Data::new())),
        Refusal::EntryClosed(effect),
    );

    let t = answer(&net, &d, &mut s, timer, Reply::Timer).unwrap();
    assert_eq!(
        (t.place, t.time, t.outcome, t.position),
        (TIMER, START + 50, Outcome::Fired, 3)
    );
    assert!(t.values.is_empty());
    assert_eq!(s.entries[&timer].state, EntryState::Closed(Outcome::Fired));

    // A failure goes into the failure place, without values.
    let mut f = task(&data(&[("level", Value::Int(0))]));
    fire(&net, &d, &mut f, 0).unwrap();
    let failed = answer(&net, &d, &mut f, effect, Reply::Failure { time: START + 9 }).unwrap();
    assert_eq!(
        (failed.place, failed.time, failed.outcome),
        (FAILURE, START + 9, Outcome::Failed)
    );
    assert_eq!(
        f.entries[&effect].state,
        EntryState::Closed(Outcome::Failed)
    );
}

// EXEC-007: the step that leaves an instance without token, open entry and enabled transition completes it, with the
// completion as one more position; an answer never completes, since it adds a token; and no step applies to a complete
// instance: a firing is refused as complete, an answer finds no open entry.
#[test]
fn the_step_that_leaves_the_instance_complete_completes_it() {
    let net = task_net();
    let d = task_description();
    let mut s = task(&data(&[("level", Value::Int(0))]));
    fire(&net, &d, &mut s, 0).unwrap();
    let (effect, timer) = begun();
    let a = answer(&net, &d, &mut s, effect, Reply::Failure { time: START + 1 }).unwrap();
    assert!(!s.complete);
    assert_eq!(a.position, 2);
    let f = fire(&net, &d, &mut s, 2).unwrap();
    assert!(!f.completed, "the timer is still open");
    answer(&net, &d, &mut s, timer, Reply::Timer).unwrap();
    assert!(!s.complete, "an answer does not complete");
    assert!(
        !fire(&net, &d, &mut s, 3).unwrap().completed,
        "the done token is left"
    );
    let end = fire(&net, &d, &mut s, 4).unwrap();
    assert!(end.completed);
    assert_eq!((end.position, s.position, s.complete), (6, 7, true));
    assert_eq!(s.data["state"], Value::Text("done".into()));
    assert!(s.tokens.is_empty());

    let any = Binding {
        consumed: vec![vec![]; 6],
    };
    refused(
        &net,
        &d,
        &s,
        Step::Fire {
            transition: 4,
            binding: any,
        },
        Refusal::Complete(7),
    );
    refused(
        &net,
        &d,
        &s,
        Step::Answer {
            entry: timer,
            reply: Reply::Timer,
        },
        Refusal::EntryClosed(timer),
    );
    assert_eq!(s.enabled(&net, &d, 0), Err(Refusal::Complete(7)));
}

// EXEC-007, EXEC-003: completion counts enabled transitions of the deployed process. A transition without input arcs is
// enabled in the net in every marking; when its guard cannot be evaluated or does not hold, the instance without tokens
// is complete. The stores decide it alike with the stored description (`tests/completion.rs`).
#[test]
fn completion_counts_the_guards_of_transitions_without_input_arcs() {
    let net = Net::new(
        1,
        vec![],
        vec![Transition {
            pre: vec![0],
            post: vec![1],
            requests: vec![],
            withdraw: vec![],
        }],
    )
    .unwrap();
    let mut d = Description {
        schema: DataSchema::new([("go".to_string(), Type::Bool)]),
        transitions: vec![TransitionSpec {
            guard: Some(expr::var("go")),
            ..TransitionSpec::default()
        }],
    };
    let create = |d: &Description, start: &Data| {
        State::create(&net, d, &NONE, 1, &[0], START, start).unwrap()
    };
    assert!(
        create(&d, &Data::new()).complete,
        "the guard cannot be evaluated"
    );
    assert!(create(&d, &data(&[("go", Value::Bool(false))])).complete);
    assert!(!create(&d, &data(&[("go", Value::Bool(true))])).complete);
    d.transitions.clear();
    assert!(
        !create(&d, &Data::new()).complete,
        "without the guard the transition is enabled"
    );
}

// EXEC-004, FIRE-012: a timer whose deadline lies above the range of a timestamp refuses the firing. A firing that
// withdraws an inbox place removes its tokens through the net core (NET-010) and closes the entries open before it that
// answer into the place, with the outcome `withdrawn`; an entry closed already stays as it was.
#[test]
fn a_firing_refuses_an_overflowing_deadline_and_withdraws_tokens() {
    let late = task_net_with(u64::MAX, vec![]);
    let d = task_description();
    let s = task(&data(&[("level", Value::Int(0))]));
    let step = Step::Fire {
        transition: 0,
        binding: lowest(&late, &s, 0),
    };
    refused(&late, &d, &s, step, Refusal::DeadlineOverflow);

    // `finish` withdraws the timer place: an answered timer's token goes, an open timer entry is closed.
    let net = task_net_with(50, vec![TIMER]);
    let (effect, timer) = begun();
    let result = Reply::Result {
        time: START,
        values: Data::new(),
    };
    let mut answered = s.clone();
    fire(&net, &d, &mut answered, 0).unwrap();
    answer(&net, &d, &mut answered, timer, Reply::Timer).unwrap();
    answer(&net, &d, &mut answered, effect, result.clone()).unwrap();
    let f = fire(&net, &d, &mut answered, 1).unwrap();
    assert_eq!(f.firing.withdrawn.len(), 1);
    assert!(f.withdrawn.is_empty());
    assert!(answered.tokens.iter().all(|k| k.place != TIMER));
    assert_eq!(
        answered.entries[&timer].state,
        EntryState::Closed(Outcome::Fired)
    );

    let mut open = s.clone();
    fire(&net, &d, &mut open, 0).unwrap();
    answer(&net, &d, &mut open, effect, result).unwrap();
    let f = fire(&net, &d, &mut open, 1).unwrap();
    assert!(f.firing.withdrawn.is_empty());
    assert_eq!(f.withdrawn, vec![timer]);
    assert_eq!(
        open.entries[&timer].state,
        EntryState::Closed(Outcome::Withdrawn)
    );
    // STORE-010: a late timer token for the closed entry is refused.
    refused(
        &net,
        &d,
        &open,
        Step::Answer {
            entry: timer,
            reply: Reply::Timer,
        },
        Refusal::EntryClosed(timer),
    );
}

/// The gateway (`common::gateway`) as the stepper takes it: net, description and inbox kinds, and a new instance.
fn gateway_state() -> (Net, Description, Inbox, State) {
    let (net, d) = (gateway::net(), gateway::description());
    let inbox = gateway::process(&[1, 0, 0, 0, 0, 0, 0]).inbox;
    let s = State::create(
        &net,
        &d,
        &inbox,
        3,
        &[1, 0, 0, 0, 0, 0, 0],
        START,
        &Data::new(),
    )
    .unwrap();
    (net, d, inbox, s)
}

/// Applies `step` to `state` with the gateway, or asserts that it is refused with `refusal` and changes nothing.
fn gateway_apply(
    (net, d, inbox): (&Net, &Description, &Inbox),
    state: &mut State,
    step: Step,
    refusal: Option<Refusal>,
) -> Option<Change> {
    match refusal {
        None => Some(state.apply(net, d, inbox, &step).unwrap()),
        Some(r) => {
            let before = state.clone();
            assert_eq!(
                state.apply(net, d, inbox, &step),
                Err(r.clone()),
                "{step:?}"
            );
            assert_eq!(*state, before, "a refused {step:?} changed the state");
            assert_eq!(exec::step(net, d, inbox, &before, &step).err(), Some(r));
            None
        }
    }
}

// EXEC-006, EXEC-002, STORE-012, DATA-007: the message step writes a token with its time into the message place of its
// name, writes its values and remembers its id. It refuses, in this order and changing nothing: an id accepted before,
// whatever the name and the time, a time above the range of the store, an unknown name, a place that holds a token,
// and values that the name does not write or that fail the check. After the token is consumed, the next message is
// accepted.
#[test]
fn the_message_step_takes_one_message_of_a_name_at_a_time() {
    let (net, d, inbox, mut s) = gateway_state();
    let p = (&net, &d, &inbox);
    let message = |id: &str, amount: i64| Step::Message(gateway::paid(id, START + 5, amount));
    let Some(Change::Messaged(m)) = gateway_apply(p, &mut s, message("a", 4), None) else {
        panic!("no message");
    };
    assert_eq!(
        (m.position, m.place, m.token.time),
        (1, gateway::PAID, START + 5)
    );
    assert_eq!(s.data, data(&[("amount", Value::Int(4))]));
    assert_eq!(s.messages, names(&["a"]));
    let renamed = |id: &str| {
        Step::Message(Message {
            name: "other".to_string(),
            ..gateway::paid(id, START, 0)
        })
    };
    let late = Step::Message(gateway::paid("b", u64::MAX, 0));
    for (step, refusal) in [
        (
            Step::Message(gateway::paid("a", u64::MAX, 0)),
            Refusal::Duplicate("a".to_string()),
        ),
        (late, Refusal::OutOfRange),
        (message("a", 5), Refusal::Duplicate("a".to_string())),
        (renamed("a"), Refusal::Duplicate("a".to_string())),
        (renamed("b"), Refusal::NoMessagePlace("other".to_string())),
        (
            message("b", 5),
            Refusal::MessageWaiting(gateway::NAME.to_string()),
        ),
    ] {
        gateway_apply(p, &mut s, step, Some(refusal));
    }
    for t in [gateway::OPEN, gateway::PAY] {
        let binding = lowest(&net, &s, t);
        gateway_apply(
            p,
            &mut s,
            Step::Fire {
                transition: t,
                binding,
            },
            None,
        );
    }
    let noted = Step::Message(Message {
        values: data(&[("note", Value::Text("x".into()))]),
        ..gateway::paid("b", START, 0)
    });
    gateway_apply(
        p,
        &mut s,
        noted,
        Some(Refusal::Data(DataError::NotMessage("note".to_string()))),
    );
    gateway_apply(p, &mut s, message("b", 6), None);
    assert_eq!(s.messages, names(&["a", "b"]));
}

// EXEC-004, FIRE-012, EXEC-007, FIRE-008: `late` takes the timer token and withdraws the effect, which was open: the
// entry is closed as `withdrawn`. A message after it waits in its place; `end` completes the instance with the token
// left there, and no step applies to the complete instance, a message neither.
#[test]
fn a_firing_closes_what_it_withdraws_and_completion_leaves_a_message() {
    let (net, d, inbox, mut s) = gateway_state();
    let p = (&net, &d, &inbox);
    let fire = |s: &mut State, t: usize| {
        let binding = lowest(&net, s, t);
        match gateway_apply(
            p,
            s,
            Step::Fire {
                transition: t,
                binding,
            },
            None,
        ) {
            Some(Change::Fired(f)) => f,
            other => panic!("{other:?}"),
        }
    };
    let opened = fire(&mut s, gateway::OPEN);
    let (timer, effect) = (opened.entries[0], opened.entries[1]);
    gateway_apply(
        p,
        &mut s,
        Step::Answer {
            entry: timer,
            reply: Reply::Timer,
        },
        None,
    );
    let late = fire(&mut s, gateway::LATE);
    assert_eq!(late.withdrawn, vec![effect]);
    assert_eq!(
        s.entries[&effect].state,
        EntryState::Closed(Outcome::Withdrawn)
    );
    gateway_apply(
        p,
        &mut s,
        Step::Answer {
            entry: effect,
            reply: Reply::Failure { time: START },
        },
        Some(Refusal::EntryClosed(effect)),
    );
    gateway_apply(
        p,
        &mut s,
        Step::Message(gateway::paid("m", START + 60, 1)),
        None,
    );
    let end = fire(&mut s, gateway::END);
    assert!(end.completed && s.complete);
    assert_eq!(s.tokens.len(), 1);
    assert_eq!(s.tokens[0].place, gateway::PAID);
    gateway_apply(
        p,
        &mut s,
        Step::Message(gateway::paid("n", START + 70, 1)),
        Some(Refusal::Complete(3)),
    );
    // STORE-012: the id it accepted is answered as accepted before, whatever else is the case.
    gateway_apply(
        p,
        &mut s,
        Step::Message(gateway::paid("m", u64::MAX, 1)),
        Some(Refusal::Duplicate("m".to_string())),
    );
}
