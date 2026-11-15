//! Guards and data functions in the shell, driven step by step over the model store: the choice is fair among the
//! transitions whose guard holds, a guard that a result makes true lets its transition fire, and a guard or data
//! function that cannot be evaluated is reported once per version and tried again after a change or a restart.

mod common;

use common::*;
use statur_core::net::{Net, Request};
use statur_shell::effects::Report;
use statur_shell::machine::{Config, Event, Notice};
use statur_store::driver::{self, Description, TransitionSpec};
use statur_store::expr::{self, Assignment, EvalError};
use statur_store::{DataSchema, EffectSpec, ModelStore, Store, Type, Value, Variable};

fn config(turn: usize) -> Config {
    Config {
        workers: 1,
        turn,
        ..Config::default()
    }
}

/// A net with one place and `n` transitions, each of which takes the token and puts it back: they stay enabled in the
/// net forever.
fn loops(n: usize) -> Net {
    Net::new(
        1,
        vec![],
        (0..n)
            .map(|_| transition(1, &[(0, 1)], &[(0, 1)], vec![]))
            .collect(),
    )
    .unwrap()
}

/// The transitions that fired, in order.
fn transitions(h: &Harness) -> Vec<usize> {
    h.fired().iter().map(|&(_, t, _)| t).collect()
}

/// The evaluation failures the machine reported: (transition, version, error).
fn failures(h: &Harness) -> Vec<(usize, u64, EvalError)> {
    h.notices
        .iter()
        .filter_map(|n| match n {
            Notice::EvalFailed {
                transition,
                version,
                error,
                ..
            } => Some((*transition, *version, error.clone())),
            _ => None,
        })
        .collect()
}

// CONC-003, CONC-004, DATA-005, EXEC-003: among four loops, 0 sets `open`, 1 and 3 hold while it is set and 2 never
// holds. The choice goes round in cyclic order and passes over the transition whose guard does not hold, so 1 and 3,
// which stay enabled, fire in every round; 2 never fires. The firing step of the driver, lowest first, would fire 0
// forever.
#[test]
fn the_choice_is_fair_among_the_transitions_whose_guard_holds() {
    let open = || expr::eq(expr::var("open"), expr::boolean(true));
    let description = Description {
        schema: DataSchema::new([("open".to_string(), Variable::new(Type::Bool).control())]),
        transitions: vec![
            TransitionSpec {
                data: vec![Assignment::set("open", expr::boolean(true))],
                ..TransitionSpec::default()
            },
            TransitionSpec {
                guard: Some(open()),
                ..TransitionSpec::default()
            },
            TransitionSpec {
                guard: Some(expr::not(open())),
                ..TransitionSpec::default()
            },
            TransitionSpec {
                guard: Some(open()),
                ..TransitionSpec::default()
            },
        ],
    };
    assert_eq!(description.validate(), Ok(()));
    let run = || {
        let mut h = Harness::start(ModelStore::new(), loops(4), description.clone(), config(4));
        h.create(&[1]);
        h.run(60);
        h
    };
    let h = run();
    let fired = transitions(&h);
    assert!(fired.len() >= 12, "{fired:?}");
    assert_eq!(&fired[..6], &[0, 1, 3, 0, 1, 3]);
    assert!(!fired.contains(&2));
    // Every round of three firings has 1 and 3: neither waits longer than a round.
    for round in fired.as_chunks::<3>().0 {
        assert_eq!(round, &[0, 1, 3]);
    }
    // Nothing was reported: the guards of 1 to 3 were first evaluated after 0 had set `open`.
    assert!(failures(&h).is_empty());
    // CONC-004: the same events lead to the same firings.
    assert_eq!(transitions(&run()), fired);

    let mut store = ModelStore::new();
    let id = store.create(&loops(4), &[1], 0).unwrap();
    for _ in 0..5 {
        driver::fire_next(&mut store, &loops(4), &description, id).unwrap();
    }
    let lowest: Vec<usize> = store
        .journal(id)
        .unwrap()
        .iter()
        .filter_map(|r| match r {
            statur_store::Record::Fire { transition, .. } => Some(*transition),
            _ => None,
        })
        .collect();
    assert_eq!(lowest, vec![0; 5]);
}

/// Places of the approval net.
const START: usize = 0;
const WAIT: usize = 1;
const RESULT: usize = 2;
const FAILURE: usize = 3;

/// The approval net: transition 0 asks for an approval (an effect) and leaves a token in `WAIT`; transition 1 takes it
/// if `approved` holds; transition 2 takes the result token, transition 3 the failure token.
fn approval() -> Net {
    let t = |pre: &[(usize, usize)], post: &[(usize, usize)], requests| {
        transition(4, pre, post, requests)
    };
    Net::new(
        4,
        vec![RESULT, FAILURE],
        vec![
            t(
                &[(START, 1)],
                &[(WAIT, 1)],
                vec![Request::Effect {
                    result: RESULT,
                    failure: FAILURE,
                }],
            ),
            t(&[(WAIT, 1)], &[], vec![]),
            t(&[(RESULT, 1)], &[], vec![]),
            t(&[(FAILURE, 1)], &[], vec![]),
        ],
    )
    .unwrap()
}

/// The description of the approval net: the effect `approve` may write `approved`, which the guard of transition 1
/// reads.
fn approval_description() -> Description {
    Description {
        schema: DataSchema::new([("approved".to_string(), Variable::new(Type::Bool).control())]),
        transitions: vec![
            TransitionSpec {
                effects: vec![EffectSpec {
                    handler: "approve".to_string(),
                    attempt_limit: 1,
                    lease_duration: 1000,
                    inputs: Default::default(),
                    results: ["approved".to_string()].into(),
                }],
                ..TransitionSpec::default()
            },
            TransitionSpec {
                guard: Some(expr::eq(expr::var("approved"), expr::boolean(true))),
                ..TransitionSpec::default()
            },
        ],
    }
}

// DATA-005, EXEC-003, CONC-009, FIRE-011: the guard of transition 1 reads `approved`, which is unset until the result
// of the effect writes it. Until then the guard cannot be evaluated: the machine reports it once at that version, and
// the read that the periodic scan causes passes over it and reports nothing again. The result changes the instance and writes `approved`;
// then the guard holds, transition 1 fires, and the instance completes.
#[test]
fn a_guard_that_a_result_makes_true_lets_its_transition_fire() {
    let mut h = Harness::start(
        ModelStore::new(),
        approval(),
        approval_description(),
        config(8),
    );
    let id = h.create(&[1, 0, 0, 0]);
    while h.step() {}
    assert_eq!(transitions(&h), vec![0]);
    let unset = EvalError::Unset("approved".to_string());
    assert_eq!(failures(&h), vec![(1, 1, unset.clone())]);
    // The periodic scan finds the instance again, but the read passes over the guard it could not evaluate.
    h.event(Event::Tick);
    while h.step() {}
    assert_eq!(failures(&h), vec![(1, 1, unset.clone())]);

    // The effect is leased and handed out, and its result writes `approved`.
    assert!(h.step_effect());
    let entry = waiting_entry(id);
    h.report(
        entry,
        1,
        Report::Result([("approved".to_string(), Value::Bool(true))].into()),
    );
    h.run(100);
    assert!(h.machine.is_idle());
    assert_eq!(transitions(&h), vec![0, 1, 2]);
    assert_eq!(failures(&h), vec![(1, 1, unset)]);
    assert_eq!(h.completed(), vec![id]);
    let instance = driver::check(&mut h.store, &h.net, &h.description, id).unwrap();
    assert!(instance.completed);
}

// DATA-005, EXEC-003: a result that makes the guard false leaves the token where it is: transition 1 does not fire,
// and nothing is reported, since a guard that does not hold is no error.
#[test]
fn a_guard_that_a_result_makes_false_keeps_its_transition_from_firing() {
    let mut h = Harness::start(
        ModelStore::new(),
        approval(),
        approval_description(),
        config(8),
    );
    let id = h.create(&[1, 0, 0, 0]);
    while h.step() {}
    assert!(h.step_effect());
    h.report(
        waiting_entry(id),
        1,
        Report::Result([("approved".to_string(), Value::Bool(false))].into()),
    );
    h.run(100);
    assert!(h.machine.is_idle());
    assert_eq!(transitions(&h), vec![0, 2]);
    assert_eq!(
        failures(&h).len(),
        1,
        "only the unset guard before the result"
    );
    let instance = driver::check(&mut h.store, &h.net, &h.description, id).unwrap();
    assert!(!instance.completed);
    assert_eq!(instance.marking.token_slice().len(), 1);
    // The scan passes the instance by: its only transition enabled in the net has a guard that does not hold.
    let scan = statur_shell::read::scan(&mut h.store, &h.net, &h.description, false).unwrap();
    assert!(scan.ready.is_empty());
}

// DATA-003, DATA-005: transition 0 has a data function that reads the unset `count`, transition 1 a guard that reads
// it, and transition 2 sets it. The machine reports both failures at version 0, fires 2 meanwhile, and after that
// change evaluates them again and fires them. A restart forgets the failures: the read reports them again.
#[test]
fn what_cannot_be_evaluated_is_reported_and_tried_again_after_a_change_or_a_restart() {
    let net = || {
        Net::new(
            4,
            vec![],
            vec![
                transition(4, &[(0, 1)], &[], vec![]),
                transition(4, &[(1, 1)], &[], vec![]),
                transition(4, &[(2, 1)], &[], vec![]),
            ],
        )
        .unwrap()
    };
    let description = Description {
        schema: DataSchema::new([
            ("count".to_string(), Variable::range(0, 3)),
            ("copy".to_string(), Variable::range(0, 3)),
        ]),
        transitions: vec![
            TransitionSpec {
                data: vec![Assignment::set("copy", expr::var("count"))],
                ..TransitionSpec::default()
            },
            TransitionSpec {
                guard: Some(expr::ge(expr::var("count"), expr::int(1))),
                ..TransitionSpec::default()
            },
            TransitionSpec {
                data: vec![Assignment::set("count", expr::int(2))],
                ..TransitionSpec::default()
            },
        ],
    };
    assert_eq!(description.validate(), Ok(()));
    let unset = EvalError::Unset("count".to_string());

    // Without transition 2's token, nothing fires; a restart reports the failures again.
    let mut h = Harness::start(ModelStore::new(), net(), description.clone(), config(8));
    let id = h.create(&[1, 1, 0, 0]);
    while h.step() {}
    assert_eq!(
        failures(&h),
        vec![(0, 0, unset.clone()), (1, 0, unset.clone())]
    );
    assert!(transitions(&h).is_empty());
    h.restart();
    while h.step() {}
    assert_eq!(failures(&h).len(), 4, "reported again after the restart");
    assert_eq!(h.store.load(&h.net, id).unwrap().version, 0);

    // With it, 2 fires meanwhile; then 0 and 1 are evaluated again on the new version and fire.
    let mut h = Harness::start(ModelStore::new(), net(), description, config(8));
    let id = h.create(&[1, 1, 1, 0]);
    h.run(100);
    assert!(h.machine.is_idle());
    assert_eq!(failures(&h), vec![(0, 0, unset.clone()), (1, 0, unset)]);
    assert_eq!(transitions(&h), vec![2, 0, 1]);
    let instance = driver::check(&mut h.store, &h.net, &h.description, id).unwrap();
    assert_eq!(instance.data.get("copy"), Some(&Value::Int(2)));
    assert_eq!(h.completed(), vec![id]);
}
