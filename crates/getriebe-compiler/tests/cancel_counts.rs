//! Scope cancel and terminate over the schemes of multi-instance nodes and joins (TRANS-005, TRANS-018, TRANS-020,
//! TRANS-028, TRANS-030, TRANS-031, TRANS-025 to TRANS-027): a cancel resets copies, counters, gates, `late` tokens and
//! empty tokens with everything else of its scope, and leaves no token and no open entry behind. Each model is compiled,
//! deployed into the model store and explored: from every reachable state every enabled transition fires and every open
//! entry is answered, on clones of the store, so that a cancel or terminate comes in every state the instance can be in.
//! Every end state is checked with `driver::check`, and the tokens that the cancels took show that the cancels did
//! meet the copies, counters and empty tokens.

mod common;

use std::collections::{BTreeSet, HashSet};

use common::*;
use getriebe_store::deploy::Process;
use getriebe_store::{Data, Effect, EntryKind, FireArgs, OutboxEntry, Record, Store, Value};

/// What an exploration found.
struct Explored {
    /// The distinct states.
    states: usize,
    /// The end states, all completed with no token and no open entry.
    ends: usize,
    /// The firings of the cancel transitions.
    cancels: usize,
    /// The places that the cancels took tokens from, over all firings.
    taken: BTreeSet<String>,
    /// The end states in which every transition of `once` has fired.
    all_once: usize,
}

enum Step {
    Fire(usize),
    Answer(OutboxEntry, Data),
}

/// Explores every interleaving of firings and answers from `start`. An effect is answered with each of the results
/// `replies` gives for it, a timer once. `cancels` names the transitions that cancel a scope; `closes_all` says that a
/// cancel leaves no entry open (a cancel of a scope that holds every open entry). Every end state must be completed,
/// with no token and no open entry, and pass `driver::check`. States are merged by their marking counts and data, which
/// decide what is enabled and what is open; the checks that read the journal (the transitions of `once` fire at most
/// once, and `all_once` counts the end states where each has fired) see the first path to a state only.
fn explore(
    mut start: Run,
    cancels: &[&str],
    once: &[&str],
    closes_all: bool,
    replies: impl Fn(&Effect) -> Vec<Data>,
) -> Explored {
    let instance = start.store.load(start.id).unwrap();
    let deployed = start.store.process(instance.process).unwrap();
    let (net, description, process) = (
        deployed.net.clone(),
        deployed.description().clone(),
        deployed.process.clone(),
    );
    let cancel: Vec<usize> = cancels.iter().map(|c| transition(&process, c)).collect();
    let once: Vec<usize> = once.iter().map(|c| transition(&process, c)).collect();
    let mut found = Explored {
        states: 0,
        ends: 0,
        cancels: 0,
        taken: BTreeSet::new(),
        all_once: 0,
    };
    let mut seen: HashSet<(Vec<usize>, String)> = HashSet::new();
    let mut stack = vec![start];
    while let Some(mut run) = stack.pop() {
        let instance = run.store.load(run.id).unwrap();
        let mut counts = vec![0; process.places.len()];
        for token in instance.marking.token_slice() {
            counts[token.place] += 1;
        }
        for (p, &c) in counts.iter().enumerate() {
            assert!(
                c <= process.capacities[p],
                "{} holds {c} tokens, more than its capacity",
                process.places[p].name
            );
        }
        if !seen.insert((counts, format!("{:?}", instance.data))) {
            continue;
        }
        found.states += 1;
        let journal = run.store.journal(run.id).unwrap();
        let runs: Vec<usize> = once
            .iter()
            .map(|&t| {
                journal
                    .iter()
                    .filter(|r| matches!(r, Record::Fire { transition, .. } if *transition == t))
                    .count()
            })
            .collect();
        assert!(runs.iter().all(|&r| r <= 1), "{runs:?}");
        let open = run.open();
        let mut steps: Vec<Step> = (0..net.transition_count())
            .filter(|&t| {
                instance.marking.lowest_binding(&net, t).is_some()
                    && matches!(description.evaluate(t, &instance.data), Ok(Some(_)))
            })
            .map(Step::Fire)
            .collect();
        for entry in &open {
            match &entry.kind {
                EntryKind::Effect(effect) => steps.extend(
                    replies(effect)
                        .into_iter()
                        .map(|r| Step::Answer(entry.clone(), r)),
                ),
                EntryKind::Timer { .. } => steps.push(Step::Answer(entry.clone(), Data::new())),
            }
        }
        if steps.is_empty() {
            let i = run.check();
            assert!(i.completed, "an end state is complete: {:?}", i.marking);
            assert_eq!(tokens(&i), 0, "no token is left");
            assert!(run.open().is_empty(), "no entry is left open");
            found.ends += 1;
            if runs.iter().all(|&r| r == 1) {
                found.all_once += 1;
            }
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
                    let commit = next.store.fire(next.id, &fire).unwrap();
                    if cancel.contains(&t) {
                        found.cancels += 1;
                        found.taken.extend(
                            commit
                                .firing
                                .withdrawn
                                .iter()
                                .map(|token| process.places[token.place].name.clone()),
                        );
                        if closes_all {
                            let closed: BTreeSet<_> = commit.withdrawn.iter().copied().collect();
                            let left: BTreeSet<_> = open
                                .iter()
                                .filter(|e| matches!(e.kind, EntryKind::Effect(_)))
                                .map(|e| e.id)
                                .collect();
                            assert_eq!(closed, left, "the cancel closes every open effect");
                            assert!(next.open().is_empty(), "{:?}", next.open());
                        }
                    }
                }
                Step::Answer(entry, values) => match entry.kind {
                    EntryKind::Effect(_) => next.answer_effect(&entry, Reply::Result(values)),
                    _ => next.answer_timer(&entry),
                },
            }
            stack.push(next);
        }
    }
    found
}

/// Every effect answered with no values.
fn plain(_: &Effect) -> Vec<Data> {
    vec![Data::new()]
}

/// The names of the places of the process.
fn all(process: &Process) -> BTreeSet<String> {
    places(process).into_iter().map(String::from).collect()
}

/// The names of the places that start with one of `prefixes`.
fn starting(process: &Process, prefixes: &[&str]) -> BTreeSet<String> {
    all(process)
        .into_iter()
        .filter(|p| prefixes.iter().any(|x| p.starts_with(x)))
        .collect()
}

/// A sub-process with a deadline. Inside, in parallel: up to three reviews by a count from a variable, of which those
/// above `n` are skipped, and an inclusive block that always leaves one branch empty.
const DEADLINE: &str = "process p
data n: int[0..3] control
data c: bool control
start s
subprocess box
  start bs
  and f
  service review [multi=parallel count=n]
  or x
  service u
  service v
  or j
  and g
  end be
  bs -> f
  f -> review -> g
  f -> x
  x -[c]-> u -> j
  x ==> v -> j
  j -> g
  g -> be
boundary late timer \"PT1H\" on box
service after
end e
end expired
s -> box -> after -> e
late -> expired
";

// TRANS-005, TRANS-018, TRANS-028, TRANS-030, TRANS-026, TRANS-027: the place set of the sub-process holds every place
// of the copies, those that may be skipped included, the counters of the inclusive join and the skip edges of both
// branches; the deadline resets exactly the places of the block, its active place and its own timer.
#[test]
fn the_place_set_holds_every_copy_and_counter() {
    let process = bundle(&[("p.getriebe", DEADLINE)]).processes.remove(0);
    let copies = starting(&process, &["review."]);
    for k in 1..=3 {
        for part in ["in", "out", "busy", "result", "failure"] {
            assert!(
                copies.contains(&format!("review.{k}.{part}")),
                "review.{k}.{part}"
            );
        }
    }
    let empty: BTreeSet<String> = all(&process)
        .into_iter()
        .filter(|p| p.ends_with(".skip") && p.contains("->"))
        .collect();
    assert_eq!(
        empty,
        set(&["x->u.skip", "u->j.skip", "x->v.skip", "v->j.skip"])
    );
    let [_, _, reset] = arcs(&process, "late");
    for p in copies
        .iter()
        .chain(&empty)
        .chain(&set(&["j.real", "j.skip", "box.active"]))
    {
        assert!(reset.contains(p), "{p} is not in the place set");
    }
    let outside = set(&[
        "s->box",
        "box->after",
        "after->e",
        "after.busy",
        "after.result",
        "after.failure",
        "late->expired",
    ]);
    let expected: BTreeSet<String> = all(&process).difference(&outside).cloned().collect();
    assert_eq!(reset, expected);
}

// TRANS-018, TRANS-005, FIRE-012, TRANS-030, TRANS-025 to TRANS-027: the deadline comes in every state of the block,
// for every count, and either branch: with copies running, finished, skipped or waiting at the join of the node, with
// empty tokens on skip edges and arrivals in the counters of the inclusive join. The cancel closes every open effect
// and nothing is left; without the deadline the block ends and withdraws it.
#[test]
fn a_deadline_cancels_copies_counters_and_empty_tokens_in_every_state() {
    let mut taken = BTreeSet::new();
    // n = 0 skips every copy and the join of the node fires at once; n = 2 skips copy 3 next to running copies. The
    // branches are alike, so the other one is taken for one count only; this keeps the test fast.
    for n in [0, 2] {
        for c in [true, false].into_iter().filter(|&c| c || n == 0) {
            let start = [("n", Value::Int(n)), ("c", Value::Bool(c))];
            let run = Run::new(&[("p.getriebe", DEADLINE)], "p", &start);
            let found = explore(
                run,
                &["late"],
                &["late", "review.join", "j.fire.1"],
                true,
                plain,
            );
            assert!(
                found.ends >= 2 && found.cancels > found.ends,
                "n = {n}, c = {c}: {} states, {} ends, {} cancels",
                found.states,
                found.ends,
                found.cancels
            );
            taken.extend(found.taken);
        }
    }
    for p in [
        "review.1.in",
        "review.1.busy",
        "review.1.result",
        "review.1.out",
        "review.3.out",
        "x->u.skip",
        "x->v.skip",
        "u->j.skip",
        "v->j.skip",
        "u.busy",
        "j.real",
        "j.skip",
        "j->g",
    ] {
        assert!(taken.contains(p), "no cancel took a token from {p}");
    }
}

/// Up to three reviews of which the partial join waits for two, next to a watch whose end terminates the instance.
const QUORUM: &str = "process p
data n: int[2..3] control
start s
and f
service review [multi=parallel count=n]
and quorum [wait=2]
service release
end done
service watch
end stop terminate
s -> f
f -> review -> quorum -> release -> done
f -> watch -> stop
";

// TRANS-020, TRANS-005, TRANS-031, TRANS-030: terminate at the top level resets every place but the message places,
// the gate, counters and copies of the partial join among them; it comes before the join, between the join and the
// last arrival, while `late` tokens wait for the later copies, and after the end of the other branch. No token and no
// open entry is left, and the instance completes.
#[test]
fn terminate_at_the_top_level_resets_the_partial_join_in_every_state() {
    let process = bundle(&[("p.getriebe", QUORUM)]).processes.remove(0);
    // the reset of every place also covers the counters and skip edges of an inclusive block at the top level, which
    // this model does not explore
    let [_, _, reset] = arcs(&process, "stop");
    assert_eq!(reset, all(&process));
    for p in ["quorum.gate", "quorum.real", "quorum.late", "quorum.skip"] {
        assert!(reset.contains(p), "{p}");
    }
    let mut taken = BTreeSet::new();
    for n in 2..=3 {
        let run = Run::new(&[("p.getriebe", QUORUM)], "p", &[("n", Value::Int(n))]);
        let found = explore(run, &["stop"], &["quorum", "release.start"], true, plain);
        assert!(
            found.ends >= 2 && found.cancels >= found.ends,
            "n = {n}: {} states, {} ends, {} cancels",
            found.states,
            found.ends,
            found.cancels
        );
        taken.extend(found.taken);
    }
    for p in [
        "quorum.gate",
        "quorum.real",
        "quorum.late",
        "quorum.skip",
        "review.1.in",
        "review.1.busy",
        "review.3.in",
        "review.3.result",
        "quorum->release",
        "release.busy",
    ] {
        assert!(taken.contains(p), "no terminate took a token from {p}");
    }
}

/// Up to three checks, each a sub-process whose block ends normally or terminates, behind them a partial join that
/// waits for two.
const BODY: &str = "process p
data n: int[2..3] control
data ok: bool
start s
subprocess review [multi=parallel count=n]
  start rs
  service check [out=ok]
  xor x
  end fine
  end quit terminate
  rs -> check -> x
  x -[ok]-> fine
  x ==> quit
and quorum [wait=2]
service release
end done
s -> review -> quorum -> release -> done
";

// TRANS-020, TRANS-005, TRANS-028, TRANS-031: terminate in the block of a copy cancels that copy only. Its place set is
// the block of the copy; the gate and counters of the join, the other copies and the incoming place of the copy lie
// outside, and the terminate delivers to the counter `real` as the ordinary end of the copy does.
#[test]
fn terminate_in_a_copy_cancels_the_copy_only() {
    let process = bundle(&[("p.getriebe", BODY)]).processes.remove(0);
    for k in 1..=3 {
        let quit = format!("review.{k}.quit");
        let fine = format!("review.{k}.fine");
        let [pre, post, reset] = arcs(&process, &quit);
        assert_eq!(pre, set(&[&format!("review.{k}.x->review.{k}.quit")]));
        assert_eq!(post, set(&["quorum.real"]));
        assert_eq!(arcs(&process, &fine)[1], post);
        let block: BTreeSet<String> = starting(&process, &[&format!("review.{k}.")])
            .into_iter()
            .filter(|p| *p != format!("review.{k}.in"))
            .collect();
        assert!(block.contains(&format!("review.{k}.check.busy")));
        assert_eq!(reset, block, "copy {k}");
    }
}

// TRANS-020, TRANS-031, TRANS-030: the copies end normally or terminate, in every order and with every answer, also
// after the join has fired, when a `late` token takes their arrival. The join fires once, after two arrivals, and no
// token and no open entry is left.
#[test]
fn copies_that_terminate_deliver_to_the_partial_join_in_every_order() {
    let answers = |e: &Effect| match e.handler.as_str() {
        "check" => [true, false]
            .into_iter()
            .map(|ok| data(&[("ok", Value::Bool(ok))]))
            .collect(),
        _ => vec![Data::new()],
    };
    let cancels = ["review.1.quit", "review.2.quit", "review.3.quit"];
    let mut taken = BTreeSet::new();
    for n in 2..=3 {
        let run = Run::new(&[("p.getriebe", BODY)], "p", &[("n", Value::Int(n))]);
        let found = explore(run, &cancels, &["quorum", "release.start"], false, answers);
        assert_eq!(
            found.all_once, found.ends,
            "the join and the release run once in every run"
        );
        assert!(
            found.ends >= 2 && found.cancels > 0,
            "n = {n}: {} states, {} ends, {} cancels",
            found.states,
            found.ends,
            found.cancels
        );
        taken.extend(found.taken);
    }
    // the block of a copy holds only the token that the terminate consumes (LANG-012), and nothing outside it is taken
    assert!(taken.is_empty(), "{taken:?}");

    // one order by hand: copy 1 terminates, copy 2 passes, the join fires, copy 3 terminates late
    let mut run = Run::new(&[("p.getriebe", BODY)], "p", &[("n", Value::Int(3))]);
    run.settle();
    let checks: Vec<OutboxEntry> = run.open();
    assert_eq!(checks.len(), 3);
    for (entry, ok) in checks.iter().zip([false, true, false]).take(2) {
        run.answer_effect(entry, Reply::Result(data(&[("ok", Value::Bool(ok))])));
    }
    run.settle();
    // two arrivals: the join has fired, and the release runs next to the third check
    let release = run
        .open()
        .into_iter()
        .find(|e| matches!(&e.kind, EntryKind::Effect(x) if x.handler == "release"))
        .expect("the release is open");
    assert_eq!(run.open().len(), 2);
    run.answer_effect(
        &checks[2],
        Reply::Result(data(&[("ok", Value::Bool(false))])),
    );
    run.answer_effect(&release, Reply::Result(Data::new()));
    finish(&mut run);
    assert!(run.open().is_empty());
}
