//! Boundary events at tasks (TRANS-017, TRANS-019, TRANS-021, TRANS-010, TRANS-023, CONC-011): each construct is
//! compiled, deployed into the model store and run with `driver::fire_next` (or one chosen transition, for the other
//! side of a race), with answers and messages set by the test; every run ends with `driver::check`. The place-set
//! tests check, per construct, what each transition consumes, produces and withdraws, so that a place left out of a
//! withdraw or a settle shows.

mod common;

use std::collections::BTreeSet;

use common::{Run, bundle, data};
use statur_store::deploy::Process;
use statur_store::driver;
use statur_store::{
    Answer, Commit, EntryKind, EntryState, FireArgs, Instance, Message, OutboxEntry, Outcome,
    Record, Store, StoreError, Value,
};

/// The names of the places of a transition's row, or of a list of places.
fn named(process: &Process, places: impl IntoIterator<Item = usize>) -> BTreeSet<String> {
    places
        .into_iter()
        .map(|p| process.places[p].name.clone())
        .collect()
}

fn transition(process: &Process, name: &str) -> usize {
    process
        .transitions
        .iter()
        .position(|o| o.name == name)
        .unwrap_or_else(|| panic!("no transition {name}"))
}

/// What transition `name` consumes, produces and withdraws, by place name.
fn arcs(process: &Process, name: &str) -> [BTreeSet<String>; 3] {
    let t = &process.net.transitions[transition(process, name)];
    let row = |r: &[usize]| named(process, (0..r.len()).filter(|&p| r[p] > 0));
    [
        row(&t.pre),
        row(&t.post),
        named(process, t.withdraw.iter().copied()),
    ]
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn transitions(process: &Process) -> Vec<&str> {
    process
        .transitions
        .iter()
        .map(|o| o.name.as_str())
        .collect()
}

fn places(process: &Process) -> Vec<&str> {
    process.places.iter().map(|o| o.name.as_str()).collect()
}

/// The open entry of kind effect or timer.
fn open(run: &mut Run, effect: bool) -> OutboxEntry {
    run.open()
        .into_iter()
        .find(|e| matches!(e.kind, EntryKind::Effect(_)) == effect)
        .unwrap_or_else(|| panic!("no open {}", if effect { "effect" } else { "timer" }))
}

fn state(run: &mut Run, entry: &OutboxEntry) -> EntryState {
    run.store
        .outbox(run.id)
        .unwrap()
        .into_iter()
        .find(|e| e.id == entry.id)
        .expect("the entry exists")
        .state
}

/// Fires transition `name` of the instance, with the lowest binding and the writes of its data function: the choice
/// the scheduler may make instead of the lowest enabled transition (CONC-011).
fn fire(run: &mut Run, name: &str) -> Commit {
    let instance = run.store.load(run.id).unwrap();
    let deployed = run.store.process(instance.process).unwrap();
    let t = deployed
        .process
        .transitions
        .iter()
        .position(|o| o.name == name)
        .unwrap();
    let binding = instance
        .marking
        .lowest_binding(&deployed.net, t)
        .unwrap_or_else(|| panic!("{name} is not enabled"));
    let description = deployed.description();
    let fire = FireArgs {
        version: instance.version,
        transition: t,
        binding,
        effects: description.effects(t).to_vec(),
        writes: description.writes(t, &instance.data).unwrap(),
    };
    run.store.fire(run.id, &fire).unwrap()
}

/// The name of the transition a commit fired: the last firing in the journal.
fn fired(run: &mut Run, commit: &Commit) -> String {
    let instance = run.store.load(run.id).unwrap();
    let deployed = run.store.process(instance.process).unwrap();
    let journal = run.store.journal(run.id).unwrap();
    let transition = journal
        .iter()
        .rev()
        .find_map(|r| match r {
            Record::Fire { transition, .. } => Some(*transition),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no firing before {commit:?}"));
    deployed.process.transitions[transition].name.clone()
}

/// Takes the lease of the open effect, as a worker does before it calls the handler.
fn lease(run: &mut Run, entry: &OutboxEntry) {
    run.now += 10;
    run.store.lease(entry.id, 0, run.now).unwrap();
}

fn result(run: &mut Run, entry: &OutboxEntry) -> Result<statur_store::Accepted, StoreError> {
    run.store.answer(
        entry.id,
        Answer::Result {
            attempt: 1,
            time: run.now,
            values: data(&[]),
        },
    )
}

fn message(run: &mut Run, name: &str, id: &str) -> Result<statur_store::Accepted, StoreError> {
    run.now += 10;
    run.store.message(
        run.id,
        &Message {
            name: name.to_string(),
            id: id.to_string(),
            time: run.now,
            values: data(&[]),
        },
    )
}

/// Fires with `driver::fire_next` and returns the name of the transition, or `None` if nothing is enabled.
fn next(run: &mut Run) -> Option<String> {
    let commit = driver::fire_next(&mut run.store, run.id).unwrap()?;
    Some(fired(run, &commit))
}

fn finish(run: &mut Run) -> Instance {
    run.settle();
    let i = run.check();
    assert!(i.completed, "{:?}", i.marking);
    i
}

/// Task `pay` with an interrupting deadline `late` that leads to task `remind`.
const DEADLINE: &str = "process p
start s
service pay
boundary late timer \"PT1H\" on pay
service remind
end paid
end reminded
s -> pay -> paid
late -> remind -> reminded
";

// TRANS-017, FIRE-012: the result comes first; the completion withdraws the timer, whose late token is rejected.
#[test]
fn a_result_before_the_deadline_withdraws_the_timer() {
    let mut run = Run::new(&[("p.statur", DEADLINE)], "p", &[]);
    assert_eq!(next(&mut run).as_deref(), Some("pay.start"));
    let (effect, timer) = (open(&mut run, true), open(&mut run, false));
    lease(&mut run, &effect);
    result(&mut run, &effect).unwrap();
    let commit = driver::fire_next(&mut run.store, run.id).unwrap().unwrap();
    assert_eq!(fired(&mut run, &commit), "pay.done");
    assert_eq!(commit.withdrawn, [timer.id]);
    assert_eq!(
        state(&mut run, &timer),
        EntryState::Closed(Outcome::Withdrawn)
    );
    assert!(matches!(
        run.store.answer(timer.id, Answer::Timer),
        Err(StoreError::EntryClosed(_))
    ));
    let i = finish(&mut run);
    assert_eq!(i.marking.token_slice().len(), 0);
}

// TRANS-017, FIRE-012, STORE-010: the deadline comes first, while the handler runs; the boundary event takes the
// task, withdraws its effect, and the late result is rejected.
#[test]
fn the_deadline_before_the_result_withdraws_the_effect() {
    let mut run = Run::new(&[("p.statur", DEADLINE)], "p", &[]);
    run.settle();
    let (effect, timer) = (open(&mut run, true), open(&mut run, false));
    lease(&mut run, &effect);
    run.answer_timer(&timer);
    let commit = driver::fire_next(&mut run.store, run.id).unwrap().unwrap();
    assert_eq!(fired(&mut run, &commit), "late");
    assert_eq!(commit.withdrawn, [effect.id]);
    assert_eq!(
        state(&mut run, &effect),
        EntryState::Closed(Outcome::Withdrawn)
    );
    assert!(matches!(
        result(&mut run, &effect),
        Err(StoreError::EntryClosed(_))
    ));
    let i = run.run(common::done);
    assert!(i.completed);
    assert_eq!(run.log, ["timer", "remind"]);
}

// CONC-011: both tokens are there before a firing. The lowest enabled transition is the completion; the other choice,
// the boundary event, is allowed as well. Either way nothing is left: no token, no open entry.
#[test]
fn result_and_deadline_at_once_allow_either_side() {
    for side in ["pay.done", "late"] {
        let mut run = Run::new(&[("p.statur", DEADLINE)], "p", &[]);
        run.settle();
        let (effect, timer) = (open(&mut run, true), open(&mut run, false));
        lease(&mut run, &effect);
        result(&mut run, &effect).unwrap();
        run.answer_timer(&timer);
        let commit = if side == "pay.done" {
            driver::fire_next(&mut run.store, run.id).unwrap().unwrap()
        } else {
            fire(&mut run, side)
        };
        assert_eq!(fired(&mut run, &commit), side);
        // the other entry is answered already, so there is nothing to close; the withdraw removes its token
        assert_eq!(commit.withdrawn, []);
        assert_eq!(commit.firing.withdrawn.len(), 1, "{side}");
        let i = run.run(common::done);
        assert!(i.completed, "{side}");
        assert_eq!(i.marking.token_slice().len(), 0);
    }
}

// TRANS-017, TRANS-012: a loop on the host requests a new deadline in every run and withdraws it at every completion.
#[test]
fn a_loop_on_the_host_counts_the_deadline_per_run() {
    let text = "process p\ndata n: int\nstart s\nservice pay [in=n out=n loop while=(n < 2)]\n\
                boundary late timer \"PT1H\" on pay\nend paid\nend expired\ns -> pay -> paid\nlate -> expired\n";
    let process = bundle(&[("p.statur", text)]).processes.remove(0);
    for start in ["pay.start.s", "pay.start.loop"] {
        let t = &process.net.transitions[transition(&process, start)];
        assert_eq!(t.requests.len(), 2, "{start}");
    }
    let mut run = Run::new(&[("p.statur", text)], "p", &[("n", Value::Int(0))]);
    let i = run.run(|e| {
        let Some(Some(Value::Int(n))) = e.inputs.get("n") else {
            panic!("{e:?}")
        };
        common::Reply::Result(data(&[("n", Value::Int(n + 1))]))
    });
    assert!(i.completed);
    assert_eq!(run.log, ["pay", "pay"]);
    let timers: Vec<EntryState> = run
        .store
        .outbox(run.id)
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e.kind, EntryKind::Timer { .. }))
        .map(|e| e.state)
        .collect();
    assert_eq!(timers, [EntryState::Closed(Outcome::Withdrawn); 2]);
}

/// Task `pay` with an interrupting message boundary event `stop` that leads to task `refund`.
const STOP: &str = "process p
data reason: text
start s
service pay
boundary stop message \"stop\" on pay [out=reason]
service refund
end paid
end stopped
s -> pay -> paid
stop -> refund -> stopped
";

// TRANS-017, TRANS-023, DATA-007: a message against the result, both ways. The message takes the task and withdraws
// the effect; after the result, a message waits in its place and does not keep the instance from completing.
#[test]
fn a_message_against_the_result() {
    let process = bundle(&[("p.statur", STOP)]).processes.remove(0);
    let [pre, _, withdraw] = arcs(&process, "stop");
    assert_eq!(pre, set(&["pay.busy", "message \"stop\""]));
    assert_eq!(withdraw, set(&["pay.result", "pay.failure"]));

    // the message first
    let mut run = Run::new(&[("p.statur", STOP)], "p", &[]);
    run.settle();
    let effect = open(&mut run, true);
    lease(&mut run, &effect);
    run.now += 10;
    run.store
        .message(
            run.id,
            &Message {
                name: "stop".into(),
                id: "m1".into(),
                time: run.now,
                values: data(&[("reason", Value::Text("cancelled".into()))]),
            },
        )
        .unwrap();
    let commit = driver::fire_next(&mut run.store, run.id).unwrap().unwrap();
    assert_eq!(fired(&mut run, &commit), "stop");
    assert_eq!(commit.withdrawn, [effect.id]);
    assert!(matches!(
        result(&mut run, &effect),
        Err(StoreError::EntryClosed(_))
    ));
    let i = run.run(common::done);
    assert!(i.completed);
    assert_eq!(run.log, ["refund"]);
    assert_eq!(i.data["reason"], Value::Text("cancelled".into()));

    // the result first: the instance goes on, and a message after it is rejected once it has completed
    let text = STOP.replace(
        "s -> pay -> paid",
        "s -> pay -> wait -> paid\ncatch wait timer \"PT1M\"",
    );
    let mut run = Run::new(&[("p.statur", &text)], "p", &[]);
    run.settle();
    let effect = open(&mut run, true);
    lease(&mut run, &effect);
    result(&mut run, &effect).unwrap();
    assert_eq!(next(&mut run).as_deref(), Some("pay.done"));
    // the task is over; the message waits in its place (TRANS-023)
    message(&mut run, "stop", "m1").unwrap();
    run.settle();
    let i = run.run(common::done);
    assert!(i.completed);
    assert!(matches!(
        message(&mut run, "stop", "m2"),
        Err(StoreError::Completed(_))
    ));
}

// TRANS-023: a message that arrived before the task started triggers the boundary event as soon as the task runs.
#[test]
fn a_waiting_message_triggers_the_boundary_event_when_the_host_starts() {
    let text = STOP.replace(
        "s -> pay -> paid",
        "s -> wait -> pay -> paid\ncatch wait timer \"PT1M\"",
    );
    let mut run = Run::new(&[("p.statur", &text)], "p", &[]);
    run.settle();
    message(&mut run, "stop", "m1").unwrap();
    let timer = open(&mut run, false);
    run.answer_timer(&timer);
    assert_eq!(next(&mut run).as_deref(), Some("wait.done"));
    assert_eq!(next(&mut run).as_deref(), Some("pay.start"));
    let effect = open(&mut run, true);
    assert_eq!(next(&mut run).as_deref(), Some("stop"));
    assert_eq!(
        state(&mut run, &effect),
        EntryState::Closed(Outcome::Withdrawn)
    );
    let i = run.run(common::done);
    assert!(i.completed);
}

/// Task `pay` with a catch-all `broken`, which catches its failure and leads to task `report`.
const CATCH_ALL: &str = "process p
start s
service pay [attempts=2]
boundary broken error on pay
service report
end paid
end failed
s -> pay -> paid
broken -> report -> failed
";

// TRANS-021, TRANS-017: an error boundary event without a code at a task catches its failure; without one the
// failure stays (TRANS-010).
#[test]
fn a_failure_with_and_without_a_catcher() {
    let process = bundle(&[("p.statur", CATCH_ALL)]).processes.remove(0);
    let [pre, post, withdraw] = arcs(&process, "broken");
    assert_eq!(pre, set(&["pay.busy", "pay.failure"]));
    assert_eq!(post, set(&["broken->report"]));
    assert_eq!(withdraw, set(&["pay.result", "pay.failure"]));

    let mut run = Run::new(&[("p.statur", CATCH_ALL)], "p", &[]);
    let i = run.run(|e| {
        if e.handler == "pay" {
            common::Reply::Failure
        } else {
            common::done(e)
        }
    });
    assert!(i.completed);
    assert_eq!(run.log, ["pay", "report"]);

    // with a boundary event that is no catcher, the instance stays with the busy and the failure token
    let text = CATCH_ALL.replace("error on pay", "message \"stop\" on pay");
    let mut run = Run::new(&[("p.statur", &text)], "p", &[]);
    let i = run.run(|_| common::Reply::Failure);
    assert!(!i.completed);
    let process = bundle(&[("p.statur", &text)]).processes.remove(0);
    let left = named(&process, i.marking.token_slice().iter().map(|t| t.place));
    assert_eq!(left, set(&["pay.busy", "pay.failure"]));
}

// TRANS-010, TRANS-017: a failure without a catcher stays until a deadline at the task takes the task; the deadline
// withdraws the failure place with the result place.
#[test]
fn a_deadline_takes_a_failed_task() {
    let mut run = Run::new(&[("p.statur", DEADLINE)], "p", &[]);
    run.settle();
    let effect = open(&mut run, true);
    run.answer_effect(&effect, common::Reply::Failure);
    run.settle();
    let i = run.check();
    assert!(!i.completed);
    let process = bundle(&[("p.statur", DEADLINE)]).processes.remove(0);
    let left = named(&process, i.marking.token_slice().iter().map(|t| t.place));
    assert_eq!(left, set(&["pay.busy", "pay.failure"]));
    let timer = open(&mut run, false);
    run.answer_timer(&timer);
    assert_eq!(next(&mut run).as_deref(), Some("late"));
    let i = run.run(common::done);
    assert!(i.completed);
    assert_eq!(run.log, ["pay", "timer", "remind"]);
}

/// Task `pay` with a non-interrupting reminder `nudge` that runs task `remind` next to it.
const NUDGE: &str = "process p
start s
service pay
boundary nudge timer \"PT1H\" on pay [nonint]
service remind
end paid
end reminded
s -> pay -> paid
nudge -> remind -> reminded
";

// TRANS-017, TRANS-019: a non-interrupting timer fires once and the task goes on; the completion then consumes its
// done token. Without the timer, the completion consumes the armed token and withdraws the timer.
#[test]
fn a_non_interrupting_deadline_lets_the_task_go_on() {
    let process = bundle(&[("p.statur", NUDGE)]).processes.remove(0);
    assert_eq!(
        transitions(&process),
        [
            "pay.start",
            "pay.done",
            "pay.done.nudge",
            "nudge",
            "remind.start",
            "remind.done",
            "paid",
            "reminded"
        ]
    );

    // the timer first: the reminder runs next to the task
    let mut run = Run::new(&[("p.statur", NUDGE)], "p", &[]);
    run.settle();
    let (effect, timer) = (open(&mut run, true), open(&mut run, false));
    lease(&mut run, &effect);
    run.answer_timer(&timer);
    assert_eq!(next(&mut run).as_deref(), Some("nudge"));
    assert_eq!(state(&mut run, &effect), EntryState::Open);
    result(&mut run, &effect).unwrap();
    let i = run.run(common::done);
    assert!(i.completed);
    assert_eq!(run.log, ["timer", "remind"]);
    let names: Vec<String> = run
        .store
        .journal(run.id)
        .unwrap()
        .iter()
        .filter_map(|r| match r {
            Record::Fire { transition, .. } => Some(process.transitions[*transition].name.clone()),
            _ => None,
        })
        .collect();
    assert!(names.contains(&"pay.done.nudge".to_string()), "{names:?}");

    // the result first: the timer is withdrawn and never fires
    let mut run = Run::new(&[("p.statur", NUDGE)], "p", &[]);
    run.settle();
    let (effect, timer) = (open(&mut run, true), open(&mut run, false));
    lease(&mut run, &effect);
    result(&mut run, &effect).unwrap();
    assert_eq!(next(&mut run).as_deref(), Some("pay.done"));
    assert_eq!(
        state(&mut run, &timer),
        EntryState::Closed(Outcome::Withdrawn)
    );
    let i = finish(&mut run);
    assert_eq!(i.marking.token_slice().len(), 0);
}

// TRANS-019, TRANS-023: a non-interrupting message boundary event fires at most once per run of its host; a second
// message waits in its place and does not keep the instance from completing (FIRE-008).
#[test]
fn a_non_interrupting_message_fires_once() {
    let text = NUDGE.replace(
        "timer \"PT1H\" on pay [nonint]",
        "message \"ping\" on pay [nonint]",
    );
    let mut run = Run::new(&[("p.statur", &text)], "p", &[]);
    run.settle();
    let effect = open(&mut run, true);
    message(&mut run, "ping", "m1").unwrap();
    assert_eq!(next(&mut run).as_deref(), Some("nudge"));
    // the reminder has started; a second message is accepted, but nothing consumes it during this run
    assert_eq!(next(&mut run).as_deref(), Some("remind.start"));
    message(&mut run, "ping", "m2").unwrap();
    assert_eq!(next(&mut run), None);
    let process = bundle(&[("p.statur", &text)]).processes.remove(0);
    let waiting = named(
        &process,
        run.check().marking.token_slice().iter().map(|t| t.place),
    );
    assert!(waiting.contains("message \"ping\""), "{waiting:?}");
    lease(&mut run, &effect);
    result(&mut run, &effect).unwrap();
    assert_eq!(next(&mut run).as_deref(), Some("pay.done.nudge"));
    let i = run.run(common::done);
    assert!(i.completed);
    assert_eq!(run.log, ["remind"]);
}

// TRANS-009, TRANS-017, TRANS-019: the place set of every transition of a task with all kinds of boundary events. A place
// that a withdraw or a settle leaves out shows here.
#[test]
fn the_places_of_a_task_with_boundary_events() {
    let text = "process p
data why: text
start s
service pay
boundary late timer \"PT1H\" on pay
boundary nudge timer \"PT10M\" on pay [nonint]
boundary stop message \"stop\" on pay [out=why]
boundary broken error on pay
end paid
end e1
end e2
end e3
end e4
s -> pay -> paid
late -> e1
nudge -> e2
stop -> e3
broken -> e4
";
    let process = bundle(&[("p.statur", text)]).processes.remove(0);
    assert_eq!(
        places(&process),
        [
            "s->pay",
            "pay->paid",
            "late->e1",
            "nudge->e2",
            "stop->e3",
            "broken->e4",
            "pay.busy",
            "pay.result",
            "pay.failure",
            "late.timer",
            "nudge.timer",
            "nudge.armed",
            "nudge.done",
            "message \"stop\"",
        ]
    );
    let timers = ["late.timer", "nudge.timer"];
    let start = &process.net.transitions[transition(&process, "pay.start")];
    assert_eq!(
        arcs(&process, "pay.start"),
        [
            set(&["s->pay"]),
            set(&["pay.busy", "nudge.armed"]),
            set(&[])
        ]
    );
    let requested: BTreeSet<String> = start
        .requests
        .iter()
        .map(|r| match *r {
            statur_core::net::Request::Effect { result, failure } => {
                format!(
                    "{}+{}",
                    process.places[result].name, process.places[failure].name
                )
            }
            statur_core::net::Request::Timer { place, .. } => process.places[place].name.clone(),
        })
        .collect();
    assert_eq!(
        requested,
        set(&["pay.result+pay.failure", "late.timer", "nudge.timer"])
    );
    // the completion settles: every timer withdrawn, armed or done consumed
    assert_eq!(
        arcs(&process, "pay.done"),
        [
            set(&["pay.busy", "pay.result", "nudge.armed"]),
            set(&["pay->paid"]),
            set(&timers)
        ]
    );
    assert_eq!(
        arcs(&process, "pay.done.nudge"),
        [
            set(&["pay.busy", "pay.result", "nudge.done"]),
            set(&["pay->paid"]),
            set(&timers)
        ]
    );
    // an interrupting event withdraws result and failure and settles; its trigger it consumes as well
    // every interrupting event withdraws the same places: result, failure and all timers
    let withdraw = ["pay.result", "pay.failure", "late.timer", "nudge.timer"];
    for (event, trigger, out) in [
        ("late", "late.timer", "late->e1"),
        ("stop", "message \"stop\"", "stop->e3"),
        ("broken", "pay.failure", "broken->e4"),
    ] {
        for (variant, token) in [
            (event.to_string(), "nudge.armed"),
            (format!("{event}.nudge"), "nudge.done"),
        ] {
            assert_eq!(
                arcs(&process, &variant),
                [
                    set(&["pay.busy", trigger, token]),
                    set(&[out]),
                    set(&withdraw)
                ],
                "{variant}"
            );
        }
    }
    // the non-interrupting event gives the busy token back and settles nothing
    assert_eq!(
        arcs(&process, "nudge"),
        [
            set(&["pay.busy", "nudge.armed", "nudge.timer"]),
            set(&["pay.busy", "nudge.done", "nudge->e2"]),
            set(&[])
        ]
    );
    // nothing else: the start, two completions, two variants per interrupting event, the event itself, five ends
    assert_eq!(process.transitions.len(), 1 + 2 + 3 * 2 + 1 + 5);
}

// TRANS-019: k non-interrupting events give 2^k variants of every transition that ends the run.
#[test]
fn every_combination_of_non_interrupting_events_has_a_variant() {
    let text = "process p\nstart s\nservice pay\nboundary a timer \"PT1H\" on pay [nonint]\n\
                boundary b message \"m\" on pay [nonint]\nboundary c timer \"PT2H\" on pay\n\
                end paid\nend ea\nend eb\nend ec\ns -> pay -> paid\na -> ea\nb -> eb\nc -> ec\n";
    let process = bundle(&[("p.statur", text)]).processes.remove(0);
    let names = transitions(&process);
    for t in [
        "pay.done",
        "pay.done.a",
        "pay.done.b",
        "pay.done.a.b",
        "c",
        "c.a",
        "c.b",
        "c.a.b",
    ] {
        assert!(names.contains(&t), "{t} in {names:?}");
    }
    let [pre, _, _] = arcs(&process, "c.b");
    assert_eq!(pre, set(&["pay.busy", "c.timer", "a.armed", "b.done"]));
}

// TRANS-016, TRANS-017: a host in a called process has its names under the call; a host with two incoming edges arms
// and requests in each start; an interrupting event may lead back to its host, which starts a new run with a new timer.
#[test]
fn boundary_events_in_a_call_and_with_several_inputs() {
    let called = "process q\nstart s\nservice pay\nboundary late timer \"PT1H\" on pay\n\
                  boundary stop message \"stop\" on pay\nend e\nend f\nend g\ns -> pay -> e\nlate -> f\nstop -> g\n";
    let caller = "process p\nstart s\ncall k [process=q]\nend e\ns -> k -> e\n";
    let process = bundle(&[("p.statur", caller), ("q.statur", called)])
        .processes
        .remove(0);
    let names = places(&process);
    for name in ["k.late.timer", "message \"k.stop\""] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    let names = transitions(&process);
    for name in ["k.pay.done", "k.late", "k.stop"] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }

    let text = "process p\ndata again: bool\nstart s\nxor x\nservice pay [out=again]\n\
                boundary late timer \"PT1H\" on pay\nxor y\nend e\n\
                s -> x -> pay -> y\nlate -> x\ny -[again]-> x\ny ==> e\n";
    let process = bundle(&[("p.statur", text)]).processes.remove(0);
    let start = &process.net.transitions[transition(&process, "pay.start")];
    assert_eq!(start.requests.len(), 2);
    // the deadline twice, then the result: three runs, three timers, the last one withdrawn
    let mut run = Run::new(&[("p.statur", text)], "p", &[]);
    for _ in 0..2 {
        run.settle();
        let timer = open(&mut run, false);
        run.answer_timer(&timer);
        assert_eq!(next(&mut run).as_deref(), Some("late"));
    }
    let i = run.run(|_| common::Reply::Result(data(&[("again", Value::Bool(false))])));
    assert!(i.completed);
    assert_eq!(run.log, ["timer", "timer", "pay"]);
    let outcomes: Vec<EntryState> = run
        .store
        .outbox(run.id)
        .unwrap()
        .into_iter()
        .map(|e| e.state)
        .collect();
    assert_eq!(
        outcomes,
        [
            EntryState::Closed(Outcome::Withdrawn),
            EntryState::Closed(Outcome::Fired),
            EntryState::Closed(Outcome::Withdrawn),
            EntryState::Closed(Outcome::Fired),
            EntryState::Closed(Outcome::Result),
            EntryState::Closed(Outcome::Withdrawn),
        ]
    );
}
