//! Scopes and their cancel (TRANS-005, TRANS-006, TRANS-018, TRANS-020, TRANS-021, TRANS-023, FIRE-012): boundary events
//! at sub-processes and call activities, terminate end nodes and error end nodes. Each construct is compiled, deployed
//! into the model store and run with `driver::fire_next`, with answers and messages set by the test; every run ends
//! with `driver::check`. The place-set tests check what a cancel resets, so that a place left out of a scope, or one
//! that lies outside and is reset all the same, shows.

mod common;

use std::collections::BTreeSet;

use common::*;
use getriebe_store::deploy::Process;
use getriebe_store::driver;
use getriebe_store::{EntryKind, EntryState, Instance, OutboxEntry, Outcome, StoreError, Value};

/// The index of place `name`.
fn place(process: &Process, name: &str) -> usize {
    process
        .places
        .iter()
        .position(|o| o.name == name)
        .unwrap_or_else(|| panic!("no place {name}"))
}

/// The open timer entry into place `name`.
fn timer(run: &mut Run, process: &Process, name: &str) -> OutboxEntry {
    let p = place(process, name);
    run.open()
        .into_iter()
        .find(|e| matches!(e.kind, EntryKind::Timer { place, .. } if place == p))
        .unwrap_or_else(|| panic!("no open timer {name}"))
}

/// The open effect entries, by handler.
fn effects(run: &mut Run) -> Vec<(String, OutboxEntry)> {
    run.open()
        .into_iter()
        .filter_map(|e| match &e.kind {
            EntryKind::Effect(effect) => Some((effect.handler.clone(), e.clone())),
            _ => None,
        })
        .collect()
}

/// The names of all places of the process but the message places.
fn all_but_messages(process: &Process) -> BTreeSet<String> {
    places(process)
        .into_iter()
        .filter(|p| !p.starts_with("message "))
        .map(String::from)
        .collect()
}

/// Answers `check` with `ok` and every other effect with no values.
fn checked(ok: bool) -> impl FnMut(&getriebe_store::Effect) -> Reply {
    move |e| match e.handler.as_str() {
        "check" => Reply::Result(data(&[("ok", Value::Bool(ok))])),
        _ => Reply::Result(data(&[])),
    }
}

fn completed(run: &mut Run) -> Instance {
    let i = run.check();
    assert!(i.completed, "{:?}", i.marking);
    assert_eq!(tokens(&i), 0);
    assert!(run.open().is_empty(), "{:?}", run.open());
    i
}

/// Sub-process `pay` with two tasks in parallel and an interrupting deadline `late` that leads to task `remind`.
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

// TRANS-005, TRANS-018: the place set of the sub-process is every place of its block with its active place; the
// timer of its boundary event lies outside and is withdrawn as the settling of the host. The entry puts the active
// token there and requests the timer; the end consumes the active token and settles the host.
#[test]
fn the_place_set_of_a_sub_process() {
    let process = bundle(&[("p.getriebe", DEADLINE)]).processes.remove(0);
    let block = [
        "pay.active",
        "ps->f",
        "f->a",
        "f->b",
        "a->j",
        "b->j",
        "j->pe",
        "a.busy",
        "a.result",
        "a.failure",
        "b.busy",
        "b.result",
        "b.failure",
    ];
    let [pre, post, reset] = arcs(&process, "late");
    assert_eq!(pre, set(&["pay.active", "late.timer"]));
    assert_eq!(post, set(&["late->remind"]));
    let mut expected = set(&block);
    expected.insert("late.timer".into());
    assert_eq!(reset, expected);

    let [pre, post, reset] = arcs(&process, "pay.entry");
    assert_eq!(pre, set(&["s->pay"]));
    assert_eq!(post, set(&["ps->f", "pay.active"]));
    assert_eq!(reset, set(&[]));
    let entry = &process.net.transitions[transition(&process, "pay.entry")];
    assert_eq!(entry.requests.len(), 1);

    let [pre, post, reset] = arcs(&process, "pe");
    assert_eq!(pre, set(&["j->pe", "pay.active"]));
    assert_eq!(post, set(&["pay->paid"]));
    assert_eq!(reset, set(&["late.timer"]));
}

// TRANS-018, FIRE-012, STORE-010: the deadline comes while both tasks of the sub-process run. The cancel takes both
// busy tokens in one firing and closes both effect entries; late results are rejected, and the instance completes on
// the path of the deadline.
#[test]
fn a_deadline_cancels_a_sub_process_with_several_tokens() {
    let process = bundle(&[("p.getriebe", DEADLINE)]).processes.remove(0);
    let mut run = Run::new(&[("p.getriebe", DEADLINE)], "p", &[]);
    run.settle();
    let running = effects(&mut run);
    assert_eq!(running.len(), 2);
    for (_, e) in &running {
        lease(&mut run, e);
    }
    let late = timer(&mut run, &process, "late.timer");
    run.answer_timer(&late);
    let commit = driver::fire_next(&mut run.store, run.id).unwrap().unwrap();
    assert_eq!(fired(&mut run, &commit), "late");
    let closed: BTreeSet<_> = commit.withdrawn.iter().copied().collect();
    assert_eq!(closed, running.iter().map(|(_, e)| e.id).collect());
    for (_, e) in &running {
        assert_eq!(state(&mut run, e), EntryState::Closed(Outcome::Withdrawn));
        assert!(matches!(
            result(&mut run, e),
            Err(StoreError::EntryClosed(_))
        ));
    }
    // the two busy tokens; the active token is consumed
    assert_eq!(commit.firing.withdrawn.len(), 2);
    run.run(done);
    completed(&mut run);
    assert_eq!(run.log, ["timer", "remind"]);
}

// TRANS-018: one task has ended and waits at the join, the other runs; the cancel takes the token at the join too.
#[test]
fn a_deadline_takes_a_token_that_waits_at_a_join() {
    let process = bundle(&[("p.getriebe", DEADLINE)]).processes.remove(0);
    let mut run = Run::new(&[("p.getriebe", DEADLINE)], "p", &[]);
    run.settle();
    let (_, a) = effects(&mut run)
        .into_iter()
        .find(|(h, _)| h == "a")
        .unwrap();
    run.answer_effect(&a, Reply::Result(data(&[])));
    run.settle();
    let late = timer(&mut run, &process, "late.timer");
    run.answer_timer(&late);
    let commit = driver::fire_next(&mut run.store, run.id).unwrap().unwrap();
    assert_eq!(fired(&mut run, &commit), "late");
    assert_eq!(commit.withdrawn.len(), 1);
    let removed: BTreeSet<String> = commit
        .firing
        .withdrawn
        .iter()
        .map(|t| process.places[t.place].name.clone())
        .collect();
    assert_eq!(removed, set(&["a->j", "b.busy"]));
    run.run(done);
    completed(&mut run);
}

// TRANS-018: the sub-process ends first; its end withdraws the deadline, whose late token is rejected.
#[test]
fn the_end_of_a_sub_process_withdraws_its_deadline() {
    let process = bundle(&[("p.getriebe", DEADLINE)]).processes.remove(0);
    let mut run = Run::new(&[("p.getriebe", DEADLINE)], "p", &[]);
    run.settle();
    let late = timer(&mut run, &process, "late.timer");
    for (_, e) in effects(&mut run) {
        run.answer_effect(&e, Reply::Result(data(&[])));
    }
    run.settle();
    assert_eq!(
        state(&mut run, &late),
        EntryState::Closed(Outcome::Withdrawn)
    );
    completed(&mut run);
    assert_eq!(run.log, ["a", "b"]);
}

/// An outer sub-process with a deadline around an inner one with a deadline of its own.
const NESTED: &str = "process p
start s
subprocess o
  start os
  subprocess i
    start is
    service w
    end ie
    is -> w -> ie
  boundary soon timer \"PT30M\" on i
  end oe
  end oe2
  os -> i -> oe
  soon -> oe2
boundary late timer \"PT1H\" on o
end done
end expired
s -> o -> done
late -> expired
";

// TRANS-005: the place set of the outer scope holds that of the inner one, the inner active place and the timer of
// the inner boundary event among them; the inner cancel resets only its own block.
#[test]
fn nested_scopes_nest_their_place_sets() {
    let process = bundle(&[("p.getriebe", NESTED)]).processes.remove(0);
    let inner = set(&[
        "i.active",
        "is->w",
        "w->ie",
        "w.busy",
        "w.result",
        "w.failure",
    ]);
    let [_, _, reset] = arcs(&process, "soon");
    let mut expected = inner.clone();
    expected.insert("soon.timer".into());
    assert_eq!(reset, expected);

    let [_, _, reset] = arcs(&process, "late");
    let mut expected = inner;
    expected.extend(set(&[
        "o.active",
        "os->i",
        "i->oe",
        "soon->oe2",
        "soon.timer",
        "late.timer",
    ]));
    assert_eq!(reset, expected);
}

// TRANS-018: the outer deadline cancels the outer scope while the inner one runs: the inner timer is closed as well.
#[test]
fn the_outer_deadline_cancels_the_inner_scope() {
    let process = bundle(&[("p.getriebe", NESTED)]).processes.remove(0);
    let mut run = Run::new(&[("p.getriebe", NESTED)], "p", &[]);
    run.settle();
    let soon = timer(&mut run, &process, "soon.timer");
    let late = timer(&mut run, &process, "late.timer");
    let (_, w) = effects(&mut run).remove(0);
    run.answer_timer(&late);
    let commit = driver::fire_next(&mut run.store, run.id).unwrap().unwrap();
    assert_eq!(fired(&mut run, &commit), "late");
    let closed: BTreeSet<_> = commit.withdrawn.iter().copied().collect();
    assert_eq!(closed, BTreeSet::from([soon.id, w.id]));
    run.settle();
    completed(&mut run);
}

// TRANS-018: the inner deadline cancels only the inner scope; the outer one goes on and ends, withdrawing its own.
#[test]
fn the_inner_deadline_leaves_the_outer_scope_running() {
    let process = bundle(&[("p.getriebe", NESTED)]).processes.remove(0);
    let mut run = Run::new(&[("p.getriebe", NESTED)], "p", &[]);
    run.settle();
    let soon = timer(&mut run, &process, "soon.timer");
    let late = timer(&mut run, &process, "late.timer");
    run.answer_timer(&soon);
    assert_eq!(next(&mut run).as_deref(), Some("soon"));
    assert_eq!(next(&mut run).as_deref(), Some("oe2"));
    assert_eq!(
        state(&mut run, &late),
        EntryState::Closed(Outcome::Withdrawn)
    );
    run.settle();
    completed(&mut run);
}

const CALLER: &str = "process p
data total: int
data paid: bool
start s
call c [process=q in=total out=paid]
boundary late timer \"PT1H\" on c
end done
end expired
s -> c -> done
late -> expired
";

const CALLEE: &str = "process q
data total: int
data paid: bool
start s
service charge [in=total out=paid]
end e
s -> charge -> e
";

// TRANS-016, TRANS-018: the place set of a call activity holds its exit place and the places of the called process.
// A cancel copies no `out` variables; the return does, after it has consumed the active token and withdrawn the
// deadline.
#[test]
fn a_deadline_at_a_call_activity() {
    let files = [("p.getriebe", CALLER), ("q.getriebe", CALLEE)];
    let process = bundle(&files).processes.remove(0);
    let [pre, _, reset] = arcs(&process, "late");
    assert_eq!(pre, set(&["c.active", "late.timer"]));
    assert_eq!(
        reset,
        set(&[
            "c.active",
            "c.exit",
            "c.s->c.charge",
            "c.charge->c.e",
            "c.charge.busy",
            "c.charge.result",
            "c.charge.failure",
            "late.timer",
        ])
    );
    let [pre, _, reset] = arcs(&process, "c.return");
    assert_eq!(pre, set(&["c.exit", "c.active"]));
    assert_eq!(reset, set(&["late.timer"]));

    // the deadline first: nothing is copied back
    let start = [("total", Value::Int(5))];
    let mut run = Run::new(&files, "p", &start);
    run.settle();
    let late = timer(&mut run, &process, "late.timer");
    let (_, charge) = effects(&mut run).remove(0);
    run.answer_timer(&late);
    assert_eq!(next(&mut run).as_deref(), Some("late"));
    assert_eq!(
        state(&mut run, &charge),
        EntryState::Closed(Outcome::Withdrawn)
    );
    run.settle();
    let i = completed(&mut run);
    assert_eq!(i.data.get("paid"), None);

    // the result first: `paid` is copied back, and the deadline is withdrawn
    let mut run = Run::new(&files, "p", &start);
    run.settle();
    let late = timer(&mut run, &process, "late.timer");
    let (_, charge) = effects(&mut run).remove(0);
    run.answer_effect(
        &charge,
        Reply::Result(data(&[("c.paid", Value::Bool(true))])),
    );
    run.settle();
    assert_eq!(
        state(&mut run, &late),
        EntryState::Closed(Outcome::Withdrawn)
    );
    let i = completed(&mut run);
    assert_eq!(i.data["paid"], Value::Bool(true));
}

// TRANS-018, TRANS-023: a message boundary event at a sub-process cancels it; the message place lies outside every
// place set.
#[test]
fn a_message_cancels_a_sub_process() {
    let text = "process p
start s
subprocess b
  start bs
  catch go message \"go\"
  service w
  end be
  bs -> w -> go -> be
boundary stop message \"stop\" on b
end e
end stopped
s -> b -> e
stop -> stopped
";
    let process = bundle(&[("p.getriebe", text)]).processes.remove(0);
    let [pre, _, reset] = arcs(&process, "stop");
    assert_eq!(pre, set(&["b.active", "message \"stop\""]));
    assert!(
        !reset.iter().any(|p| p.starts_with("message ")),
        "{reset:?}"
    );
    let mut run = Run::new(&[("p.getriebe", text)], "p", &[]);
    run.settle();
    let (_, w) = effects(&mut run).remove(0);
    message(&mut run, "go", "g1").unwrap();
    message(&mut run, "stop", "m1").unwrap();
    assert_eq!(next(&mut run).as_deref(), Some("stop"));
    assert_eq!(state(&mut run, &w), EntryState::Closed(Outcome::Withdrawn));
    run.settle();
    // the message `go` waits in its place and does not keep the instance from completing (TRANS-023)
    let i = run.check();
    assert!(i.completed);
    assert_eq!(tokens(&i), 1);
}

// TRANS-019, TRANS-018: a non-interrupting deadline at a sub-process at the top level fires once and lets the scope
// go on; every end of the scope resets its armed and done places and withdraws its timer.
#[test]
fn a_non_interrupting_deadline_at_a_sub_process() {
    let text = "process p
start s
subprocess b
  start bs
  service w
  end be
  bs -> w -> be
boundary nudge timer \"PT10M\" on b [nonint]
service remind
end e
end r
s -> b -> e
nudge -> remind -> r
";
    let process = bundle(&[("p.getriebe", text)]).processes.remove(0);
    let [pre, post, reset] = arcs(&process, "nudge");
    assert_eq!(pre, set(&["b.active", "nudge.armed", "nudge.timer"]));
    assert_eq!(post, set(&["b.active", "nudge.done", "nudge->remind"]));
    assert_eq!(reset, set(&[]));
    let [pre, _, reset] = arcs(&process, "be");
    assert_eq!(pre, set(&["w->be", "b.active"]));
    assert_eq!(reset, set(&["nudge.timer", "nudge.armed", "nudge.done"]));

    // the timer first: the reminder runs next to the task
    let mut run = Run::new(&[("p.getriebe", text)], "p", &[]);
    run.settle();
    let nudge = timer(&mut run, &process, "nudge.timer");
    run.answer_timer(&nudge);
    assert_eq!(next(&mut run).as_deref(), Some("nudge"));
    run.run(done);
    completed(&mut run);
    assert_eq!(run.log, ["timer", "w", "remind"]);

    // the task first: the end takes the armed token and withdraws the timer
    let mut run = Run::new(&[("p.getriebe", text)], "p", &[]);
    run.settle();
    let nudge = timer(&mut run, &process, "nudge.timer");
    let (_, w) = effects(&mut run).remove(0);
    run.answer_effect(&w, Reply::Result(data(&[])));
    run.settle();
    assert_eq!(
        state(&mut run, &nudge),
        EntryState::Closed(Outcome::Withdrawn)
    );
    completed(&mut run);
}

/// A sub-process that ends normally or terminates, with a deadline.
const TERMINATE: &str = "process p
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
";

// TRANS-020: a terminate end in a sub-process resets the place set of the sub-process, settles it and goes on behind
// it, as an ordinary end does.
#[test]
fn terminate_ends_the_sub_process() {
    let process = bundle(&[("p.getriebe", TERMINATE)]).processes.remove(0);
    let [pre, post, reset] = arcs(&process, "quit");
    assert_eq!(pre, set(&["x->quit"]));
    assert_eq!(post, set(&["b->after"]));
    let [_, _, cancel] = arcs(&process, "late");
    assert_eq!(reset, cancel);
    let mut run = Run::new(&[("p.getriebe", TERMINATE)], "p", &[]);
    run.settle();
    let late = timer(&mut run, &process, "late.timer");
    let i = run.run(checked(false));
    assert!(i.completed);
    assert_eq!(run.log, ["check", "after"]);
    assert_eq!(
        state(&mut run, &late),
        EntryState::Closed(Outcome::Withdrawn)
    );
    completed(&mut run);
}

// TRANS-020: at the top level, terminate resets every place but the message places and the instance completes; the
// effect that still runs in the other branch is closed.
#[test]
fn terminate_at_the_top_level_ends_the_instance() {
    let text = "process p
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
";
    let process = bundle(&[("p.getriebe", text)]).processes.remove(0);
    let [pre, post, reset] = arcs(&process, "stop");
    assert_eq!(pre, set(&["fast->stop"]));
    assert_eq!(post, set(&[]));
    assert_eq!(reset, all_but_messages(&process));
    assert!(places(&process).contains(&"message \"go\""));

    let mut run = Run::new(&[("p.getriebe", text)], "p", &[]);
    run.settle();
    let running = effects(&mut run);
    let (_, slow) = running.iter().find(|(h, _)| h == "slow").unwrap().clone();
    let (_, fast) = running.iter().find(|(h, _)| h == "fast").unwrap().clone();
    lease(&mut run, &slow);
    run.answer_effect(&fast, Reply::Result(data(&[])));
    assert_eq!(next(&mut run).as_deref(), Some("fast.done"));
    let commit = driver::fire_next(&mut run.store, run.id).unwrap().unwrap();
    assert_eq!(fired(&mut run, &commit), "stop");
    assert_eq!(commit.withdrawn, [slow.id]);
    assert!(commit.completed);
    assert!(matches!(
        result(&mut run, &slow),
        Err(StoreError::EntryClosed(_))
    ));
    completed(&mut run);
}

// TRANS-020: terminate in a called process ends the scope of the call activity behind its return, so that no `out`
// variable is copied; the ordinary end goes through the return and copies.
#[test]
fn terminate_in_a_called_process_copies_nothing() {
    let caller = "process p
data ok: bool
data r: int
start s
call c [process=q in=ok out=r]
end e
s -> c -> e
";
    let callee = "process q
data ok: bool
data r: int
start s
service work [out=r]
xor x
end fine
end quit terminate
s -> work -> x
x -[ok]-> fine
x ==> quit
";
    let files = [("p.getriebe", caller), ("q.getriebe", callee)];
    let process = bundle(&files).processes.remove(0);
    let [_, post, reset] = arcs(&process, "c.quit");
    assert_eq!(post, set(&["c->e"]));
    assert!(reset.contains("c.exit"), "{reset:?}");
    assert!(!reset.contains("s->c"), "{reset:?}");
    for (ok, copied) in [(true, Some(Value::Int(7))), (false, None)] {
        let mut run = Run::new(&files, "p", &[("ok", Value::Bool(ok))]);
        run.run(|_| Reply::Result(data(&[("c.r", Value::Int(7))])));
        let i = completed(&mut run);
        assert_eq!(i.data.get("r").cloned(), copied, "ok={ok}");
    }
}

/// An error end two levels down, with a catcher for its code and a catch-all at the outer sub-process.
const ERROR: &str = "process p
data ok: bool
start s
subprocess outer
  start os
  subprocess inner
    start is
    service check [out=ok]
    xor x
    end fine
    end bad error \"rejected\"
    is -> check -> x
    x -[ok]-> fine
    x ==> bad
  service more
  end oe
  os -> inner -> more -> oe
boundary rejected error \"rejected\" on outer
boundary any error on outer
service handle
end done
end handled
end other
s -> outer -> done
rejected -> handle -> handled
any -> other
";

// TRANS-006: the error goes out through two levels to the catcher with its code, which comes before the catch-all of
// the same level; it cancels the outer scope and goes on along the edge of the catcher.
#[test]
fn an_error_through_two_levels() {
    let process = bundle(&[("p.getriebe", ERROR)]).processes.remove(0);
    let [pre, post, reset] = arcs(&process, "bad");
    assert_eq!(pre, set(&["x->bad", "outer.active"]));
    assert_eq!(post, set(&["rejected->handle"]));
    assert!(
        reset.contains("outer.active")
            && reset.contains("check.busy")
            && reset.contains("more->oe")
    );
    assert!(!reset.contains("rejected->handle"));
    // the catchers have no transition of their own
    assert!(!transitions(&process).contains(&"rejected"));
    assert!(!transitions(&process).contains(&"any"));

    let mut run = Run::new(&[("p.getriebe", ERROR)], "p", &[]);
    let i = run.run(checked(false));
    assert!(i.completed);
    assert_eq!(run.log, ["check", "handle"]);
    completed(&mut run);

    // no error: the outer scope ends normally
    let mut run = Run::new(&[("p.getriebe", ERROR)], "p", &[]);
    run.run(checked(true));
    completed(&mut run);
    assert_eq!(run.log, ["check", "more"]);
}

// TRANS-006: the first level with a catcher decides, so a catch-all at the inner sub-process comes before the
// catcher of the code further out; an error with another code goes to the catch-all.
#[test]
fn the_nearest_level_catches() {
    let near = ERROR.replace(
        "  service more\n",
        "  boundary near error on inner\n  end caught\n  near -> caught\n  service more\n",
    );
    let process = bundle(&[("p.getriebe", &near)]).processes.remove(0);
    let [pre, post, _] = arcs(&process, "bad");
    assert_eq!(pre, set(&["x->bad", "inner.active"]));
    assert_eq!(post, set(&["near->caught"]));
    let mut run = Run::new(&[("p.getriebe", &near)], "p", &[]);
    run.run(checked(false));
    completed(&mut run);
    assert_eq!(run.log, ["check"]);

    let other = ERROR.replace("end bad error \"rejected\"", "end bad error \"other\"");
    let process = bundle(&[("p.getriebe", &other)]).processes.remove(0);
    let [_, post, _] = arcs(&process, "bad");
    assert_eq!(post, set(&["any->other"]));
    let mut run = Run::new(&[("p.getriebe", &other)], "p", &[]);
    run.run(checked(false));
    completed(&mut run);
    assert_eq!(run.log, ["check"]);
}

// TRANS-021: the failure of a task without a catch-all of its own goes to the nearest catch-all further out, here two
// levels up; the transition `check.caught` consumes the failure token and cancels the outer scope.
#[test]
fn a_failure_goes_to_the_catch_all_further_out() {
    let process = bundle(&[("p.getriebe", ERROR)]).processes.remove(0);
    let [pre, post, reset] = arcs(&process, "check.caught");
    assert_eq!(pre, set(&["check.failure", "outer.active"]));
    assert_eq!(post, set(&["any->other"]));
    let [_, _, cancel] = arcs(&process, "bad");
    assert_eq!(reset, cancel);
    let mut run = Run::new(&[("p.getriebe", ERROR)], "p", &[]);
    run.run(|_| Reply::Failure);
    completed(&mut run);
    assert_eq!(run.log, ["check"]);
}

// TRANS-021, TRANS-016: a catch-all at a call activity catches the failure of a task of the called process, and its
// own task keeps the failure where no catcher exists (TRANS-010).
#[test]
fn a_failure_in_a_called_process() {
    let caller = "process p
data total: int
data paid: bool
start s
call c [process=q in=total out=paid]
boundary broken error on c
end done
end failed
s -> c -> done
broken -> failed
";
    let files = [("p.getriebe", caller), ("q.getriebe", CALLEE)];
    let bundle = bundle(&files);
    let process = &bundle.processes[0];
    let [pre, post, _] = arcs(process, "c.charge.caught");
    assert_eq!(pre, set(&["c.charge.failure", "c.active"]));
    assert_eq!(post, set(&["broken->failed"]));
    // the called process on its own has no catcher
    let callee = &bundle.processes[1];
    assert!(!transitions(callee).iter().any(|t| t.ends_with(".caught")));

    let mut run = Run::new(&files, "p", &[("total", Value::Int(1))]);
    run.run(|_| Reply::Failure);
    completed(&mut run);
}

// TRANS-018, TRANS-023: a message boundary event at a call activity cancels the called process; nothing is copied back.
#[test]
fn a_message_cancels_a_call_activity() {
    let caller = "process p
data total: int
data paid: bool
start s
call c [process=q in=total out=paid]
boundary stop message \"stop\" on c
end done
end stopped
s -> c -> done
stop -> stopped
";
    let files = [("p.getriebe", caller), ("q.getriebe", CALLEE)];
    let process = bundle(&files).processes.remove(0);
    let [pre, _, reset] = arcs(&process, "stop");
    assert_eq!(pre, set(&["c.active", "message \"stop\""]));
    assert!(
        reset.contains("c.exit") && reset.contains("c.charge.busy"),
        "{reset:?}"
    );
    let mut run = Run::new(&files, "p", &[("total", Value::Int(1))]);
    run.settle();
    let (_, charge) = effects(&mut run).remove(0);
    message(&mut run, "stop", "m1").unwrap();
    assert_eq!(next(&mut run).as_deref(), Some("stop"));
    assert_eq!(
        state(&mut run, &charge),
        EntryState::Closed(Outcome::Withdrawn)
    );
    run.settle();
    let i = completed(&mut run);
    assert_eq!(i.data.get("paid"), None);
}

// TRANS-019, TRANS-018: a non-interrupting deadline at a call activity at the top level; the return of the call is
// the end of its scope, so it resets the armed and done places and withdraws the timer.
#[test]
fn a_non_interrupting_deadline_at_a_call_activity() {
    let caller = "process p
data total: int
data paid: bool
start s
call c [process=q in=total out=paid]
boundary nudge timer \"PT10M\" on c [nonint]
service remind
end done
end reminded
s -> c -> done
nudge -> remind -> reminded
";
    let files = [("p.getriebe", caller), ("q.getriebe", CALLEE)];
    let process = bundle(&files).processes.remove(0);
    let [pre, _, reset] = arcs(&process, "c.return");
    assert_eq!(pre, set(&["c.exit", "c.active"]));
    assert_eq!(reset, set(&["nudge.timer", "nudge.armed", "nudge.done"]));
    for timer_first in [true, false] {
        let mut run = Run::new(&files, "p", &[("total", Value::Int(1))]);
        run.settle();
        let nudge = timer(&mut run, &process, "nudge.timer");
        if timer_first {
            run.answer_timer(&nudge);
            assert_eq!(next(&mut run).as_deref(), Some("nudge"));
        }
        let charge = effects(&mut run)
            .into_iter()
            .find(|(h, _)| h == "charge")
            .unwrap()
            .1;
        run.answer_effect(
            &charge,
            Reply::Result(data(&[("c.paid", Value::Bool(true))])),
        );
        run.run(done);
        let i = completed(&mut run);
        assert_eq!(i.data["paid"], Value::Bool(true));
        let expected = if timer_first {
            vec!["timer", "charge", "remind"]
        } else {
            vec!["charge"]
        };
        assert_eq!(run.log, expected, "timer first: {timer_first}");
    }
}

// TRANS-019, TRANS-023: a non-interrupting message at a sub-process fires once; a second message waits in its place.
#[test]
fn a_non_interrupting_message_at_a_sub_process() {
    let text = "process p
start s
subprocess b
  start bs
  service w
  end be
  bs -> w -> be
boundary ping message \"ping\" on b [nonint]
service answer
end e
end r
s -> b -> e
ping -> answer -> r
";
    let mut run = Run::new(&[("p.getriebe", text)], "p", &[]);
    run.settle();
    message(&mut run, "ping", "m1").unwrap();
    assert_eq!(next(&mut run).as_deref(), Some("ping"));
    message(&mut run, "ping", "m2").unwrap();
    run.run(done);
    let i = run.check();
    assert!(i.completed);
    // the second message is left in its place: the event fired once (TRANS-019)
    assert_eq!(tokens(&i), 1);
    let mut log = run.log.clone();
    log.sort();
    assert_eq!(log, ["answer", "w"]);
}
