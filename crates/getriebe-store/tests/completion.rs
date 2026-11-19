//! The completion of a process instance (FIRE-008, STORE-011): the transaction that leaves an instance without a
//! token, an open outbox entry and an enabled transition completes it, and a complete instance accepts no write. Each
//! test runs against both stores.

mod common;

use common::Scratch;
use getriebe_core::net::{Binding, Net, Request, Transition};
use getriebe_store::driver::{self, Description};
use getriebe_store::{
    Answer, Data, DataSchema, FireArgs, InstanceId, ModelStore, OutboxId, Profile, Record,
    SqliteStore, Store, StoreError,
};

const START: usize = 0;
const WAIT: usize = 1;
const RESULT: usize = 2;
const FAILURE: usize = 3;
const ASK: usize = 0;
const OK: usize = 1;

/// A net that ends without a token: `ask` consumes the start token, keeps a token in `WAIT` and requests an effect;
/// `ok` and `failed` consume the waiting token with the result or the failure and produce nothing.
fn ending_net() -> Net {
    let row = |pairs: &[usize]| {
        let mut v = vec![0; 4];
        for &p in pairs {
            v[p] = 1;
        }
        v
    };
    Net::new(
        4,
        vec![RESULT, FAILURE],
        vec![
            Transition {
                pre: row(&[START]),
                post: row(&[WAIT]),
                requests: vec![Request::Effect {
                    result: RESULT,
                    failure: FAILURE,
                }],
                withdraw: vec![],
            },
            Transition {
                pre: row(&[WAIT, RESULT]),
                post: row(&[]),
                requests: vec![],
                withdraw: vec![],
            },
            Transition {
                pre: row(&[WAIT, FAILURE]),
                post: row(&[]),
                requests: vec![],
                withdraw: vec![],
            },
        ],
    )
    .unwrap()
}

/// The description of the ending net: one attempt of a handler, no instance data.
fn ending_description() -> Description {
    Description {
        schema: DataSchema::default(),
        transitions: vec![getriebe_store::driver::TransitionSpec {
            effects: vec![getriebe_store::EffectSpec {
                handler: "work".to_string(),
                attempt_limit: 1,
                lease_duration: 1000,
                inputs: Default::default(),
                results: Default::default(),
            }],
            ..Default::default()
        }],
    }
}

/// The places and transitions of the open net.
const RESULT_OF_OPEN: usize = 1;
const FAILURE_OF_OPEN: usize = 2;
const LATER: usize = 3;
const DROP_TRANSITION: usize = 1;
const TAKE_TRANSITION: usize = 2;

/// A net whose `ask` consumes the start token, produces nothing and requests an effect; `drop` consumes a token in
/// `LATER`, and `take` and `lose` consume the result or the failure.
fn open_net() -> Net {
    let row = |p: Option<usize>| {
        let mut v = vec![0; 4];
        if let Some(p) = p {
            v[p] = 1;
        }
        v
    };
    let t = |pre: usize, requests| Transition {
        pre: row(Some(pre)),
        post: row(None),
        requests,
        withdraw: vec![],
    };
    Net::new(
        4,
        vec![RESULT_OF_OPEN, FAILURE_OF_OPEN],
        vec![
            t(
                START,
                vec![Request::Effect {
                    result: RESULT_OF_OPEN,
                    failure: FAILURE_OF_OPEN,
                }],
            ),
            t(LATER, vec![]),
            t(RESULT_OF_OPEN, vec![]),
            t(FAILURE_OF_OPEN, vec![]),
        ],
    )
    .unwrap()
}

/// The description of the open net: like that of the ending net.
fn open_description() -> Description {
    ending_description()
}

/// A net of one place whose transition `drain` consumes its token and produces nothing; with `source`, a second
/// transition without input and output arcs, which is always enabled.
fn drain_net(source: bool) -> Net {
    let mut transitions = vec![Transition {
        pre: vec![1],
        post: vec![0],
        requests: vec![],
        withdraw: vec![],
    }];
    if source {
        transitions.push(Transition {
            pre: vec![0],
            post: vec![0],
            requests: vec![],
            withdraw: vec![],
        });
    }
    Net::new(1, vec![], transitions).unwrap()
}

/// The firing of `transition` at `version` with the lowest binding, without writes.
fn fire<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    description: &Description,
    id: InstanceId,
    transition: usize,
) -> Result<getriebe_store::Commit, StoreError> {
    let instance = store.load(id)?;
    let binding = instance
        .marking
        .lowest_binding(net, transition)
        .unwrap_or(Binding {
            consumed: vec![vec![]; net.places()],
        });
    let args = FireArgs {
        version: instance.version,
        transition,
        binding,
        effects: description.effects(transition).to_vec(),
        writes: Default::default(),
    };
    store.fire(id, &args)
}

/// Runs `test` on the model store and on a SQLite store.
fn both(name: &str, test: impl Fn(&mut dyn Store)) {
    test(&mut ModelStore::new());
    let scratch = Scratch::new(name);
    test(&mut SqliteStore::open(&scratch.db(), Profile::Dev).unwrap());
}

/// The instance of the ending net with its effect answered by a result, before the last firing; returns it and the id
/// of its outbox entry.
fn answered<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    d: &Description,
) -> (InstanceId, OutboxId) {
    let id = common::create(store, net, &[1, 0, 0, 0], d, 5).unwrap();
    let commit = fire(store, net, d, id, ASK).unwrap();
    assert!(
        !commit.completed,
        "the effect entry is open and a token waits"
    );
    let entry = commit.entries[0].id;
    store.lease(entry, 0, 10).unwrap();
    store
        .answer(
            entry,
            Answer::Result {
                attempt: 1,
                time: 20,
                values: Data::new(),
            },
        )
        .unwrap();
    assert!(!store.load(id).unwrap().completed);
    (id, entry)
}

// FIRE-008, STORE-011, FIRE-004: the firing that consumes the last tokens of an instance without open entries completes
// it in its own transaction: the completion record follows the firing, the version counts it, and the check of the
// instance (replay, outbox, completion) passes.
#[test]
fn the_last_firing_completes_the_instance() {
    let (net, d) = (ending_net(), ending_description());
    both("last_firing_completes", |store| {
        let (id, _) = answered(store, &net, &d);
        let commit = fire(store, &net, &d, id, OK).unwrap();
        assert_eq!((commit.version, commit.completed), (3, true));
        let instance = driver::check(store, id).unwrap();
        assert!(instance.completed);
        assert_eq!(instance.version, 4);
        assert!(instance.marking.token_slice().is_empty());
        let journal = store.journal(id).unwrap();
        assert_eq!(journal.len(), 4);
        assert!(matches!(journal[2], Record::Fire { transition: OK, .. }));
        assert_eq!(journal[3], Record::Complete);
    });
}

// FIRE-008: an instance is not complete while a token is left, an outbox entry is open, or a transition is enabled:
// a firing that consumes the last token and requests an effect does not complete, nor does one that consumes the last
// token while an earlier effect is open, nor one that leaves a transition without input arcs enabled. The answer then
// leaves a token, and the firing that consumes it completes.
#[test]
fn an_open_entry_or_an_enabled_transition_keeps_an_instance_from_completing() {
    let (net, d) = (open_net(), open_description());
    both("open_entry_keeps", |store| {
        // `ask` consumes the only token and requests an effect.
        let a = common::create(store, &net, &[1, 0, 0, 0], &d, 0).unwrap();
        // `ask` leaves the token in `LATER`, and `drop` consumes it while the effect is open.
        let b = common::create(store, &net, &[1, 0, 0, 1], &d, 0).unwrap();
        let commit = fire(store, &net, &d, a, ASK).unwrap();
        assert!(!commit.completed && commit.entries.len() == 1);
        assert!(!fire(store, &net, &d, b, ASK).unwrap().completed);
        assert!(!fire(store, &net, &d, b, DROP_TRANSITION).unwrap().completed);
        for id in [a, b] {
            let instance = driver::check(store, id).unwrap();
            assert!(!instance.completed && instance.marking.token_slice().is_empty());
            let entry = store.outbox(id).unwrap()[0].id;
            store.lease(entry, 0, 10).unwrap();
            let accepted = store
                .answer(
                    entry,
                    Answer::Result {
                        attempt: 1,
                        time: 20,
                        values: Data::new(),
                    },
                )
                .unwrap();
            assert!(!store.load(id).unwrap().completed, "{accepted:?}");
            assert!(
                fire(store, &net, &d, id, TAKE_TRANSITION)
                    .unwrap()
                    .completed
            );
            driver::check(store, id).unwrap();
        }
    });
    let source = drain_net(true);
    both("enabled_keeps", |store| {
        let id = common::create(store, &source, &[1], &Description::default(), 0).unwrap();
        let commit = fire(store, &source, &Description::default(), id, 0).unwrap();
        assert!(!commit.completed);
        let instance = driver::check(store, id).unwrap();
        assert!(!instance.completed && instance.marking.token_slice().is_empty());
        // The source transition fires on, and the instance never completes.
        assert!(
            !fire(store, &source, &Description::default(), id, 1)
                .unwrap()
                .completed
        );
    });
    let drain = drain_net(false);
    both("drain_completes", |store| {
        let id = common::create(store, &drain, &[2], &Description::default(), 0).unwrap();
        assert!(
            !fire(store, &drain, &Description::default(), id, 0)
                .unwrap()
                .completed
        );
        assert!(
            fire(store, &drain, &Description::default(), id, 0)
                .unwrap()
                .completed
        );
        driver::check(store, id).unwrap();
    });
}

// FIRE-008, STORE-011: an instance whose initial marking is complete is completed by its creation, at version 1; one
// with a transition without input arcs is not.
#[test]
fn an_instance_without_tokens_is_complete_from_its_creation() {
    let (net, d) = (ending_net(), ending_description());
    let source = drain_net(true);
    both("complete_at_creation", |store| {
        let id = common::create(store, &net, &[0, 0, 0, 0], &d, 7).unwrap();
        let instance = driver::check(store, id).unwrap();
        assert!(instance.completed);
        assert_eq!(instance.version, 1);
        assert_eq!(store.journal(id).unwrap(), vec![Record::Complete]);
        let other = common::create(store, &source, &[0], &Description::default(), 7).unwrap();
        let instance = driver::check(store, other).unwrap();
        assert!(!instance.completed);
        assert_eq!(instance.version, 0);
    });
}

// STORE-011: a complete instance accepts no write, and a refused write changes nothing: a firing fails with
// `Completed` (before the version check, so a firing computed on an older version gets the same answer), a lease and
// an answer of its closed entry with `EntryClosed`.
#[test]
fn a_complete_instance_accepts_no_write() {
    let (net, d) = (ending_net(), ending_description());
    both("complete_accepts_nothing", |store| {
        let (id, entry) = answered(store, &net, &d);
        fire(store, &net, &d, id, OK).unwrap();
        let (instance, journal, outbox) = (
            store.load(id).unwrap(),
            store.journal(id).unwrap(),
            store.outbox(id).unwrap(),
        );
        for version in [0, 3, 4, 5] {
            for transition in [ASK, OK, 2, 9] {
                let args = FireArgs {
                    version,
                    transition,
                    binding: Binding {
                        consumed: vec![vec![]; 4],
                    },
                    effects: vec![],
                    writes: Default::default(),
                };
                match store.fire(id, &args) {
                    Err(StoreError::Completed(c)) => assert_eq!(c, id),
                    other => panic!("expected a complete instance, got {other:?}"),
                }
            }
        }
        for attempt in [0, 1] {
            assert!(
                matches!(store.lease(entry, attempt, 30), Err(StoreError::EntryClosed(e)) if e == entry)
            );
        }
        for answer in [
            Answer::Result {
                attempt: 1,
                time: 40,
                values: Data::new(),
            },
            Answer::Failure {
                attempt: 1,
                time: 40,
            },
        ] {
            assert!(matches!(
                store.answer(entry, answer),
                Err(StoreError::EntryClosed(e)) if e == entry
            ));
        }
        assert_eq!(store.load(id).unwrap(), instance);
        assert_eq!(store.journal(id).unwrap(), journal);
        assert_eq!(store.outbox(id).unwrap(), outbox);
        assert!(store.open_entries().unwrap().is_empty());
    });
}

// FIRE-008, STORE-011, EXEC-003, EXEC-007: the stores decide completion with the guards and data functions of the
// stored description. A transition without input arcs is enabled in the net in every marking; with a guard that does
// not hold, a guard that cannot be evaluated or a data function that fails, it enables nothing, and the instance
// completes. With a guard that holds, it keeps the instance from completing. The check of the instance agrees.
#[test]
fn completion_counts_the_guards_of_the_stored_description() {
    use getriebe_store::driver::TransitionSpec;
    use getriebe_store::expr::{self, Assignment};
    use getriebe_store::{Type, Value};
    let net = drain_net(true);
    let schema = DataSchema::new([
        ("x".to_string(), Type::Int),
        ("flag".to_string(), Type::Bool),
    ]);
    let with = |guard: Option<expr::Expr>, data: Vec<Assignment>| Description {
        schema: schema.clone(),
        transitions: vec![
            TransitionSpec::default(),
            TransitionSpec {
                guard,
                data,
                ..Default::default()
            },
        ],
    };
    let cases = [
        ("false", with(Some(expr::boolean(false)), vec![]), true),
        ("unset", with(Some(expr::var("flag")), vec![]), true),
        (
            "failing",
            with(None, vec![Assignment::set("x", expr::var("x"))]),
            true,
        ),
        (
            "holds",
            with(Some(expr::eq(expr::int(1), expr::int(1))), vec![]),
            false,
        ),
    ];
    for (name, d, completes) in cases {
        both(&format!("guarded_completion_{name}"), |store| {
            // At the creation, with the start token, and after the drain.
            let empty = common::create(store, &net, &[0], &d, 0).unwrap();
            assert_eq!(
                driver::check(store, empty).unwrap().completed,
                completes,
                "{name}"
            );
            let id = common::create(store, &net, &[1], &d, 0).unwrap();
            assert!(!store.load(id).unwrap().completed);
            assert_eq!(
                fire(store, &net, &d, id, 0).unwrap().completed,
                completes,
                "{name}"
            );
            let instance = driver::check(store, id).unwrap();
            assert_eq!(instance.completed, completes, "{name}");
            // A start value can make the guard hold: then the instance does not complete at its creation.
            if name == "unset" {
                let p = common::deploy(store, &net, &[0], &d);
                let data = common::data(&[("flag", Value::Bool(true))]);
                let held = store.create(p, 0, &data).unwrap();
                let instance = driver::check(store, held).unwrap();
                assert!(!instance.completed);
                assert_eq!(instance.start, data);
            }
        });
    }
}

// FIRE-008, STORE-011: the consistency check notices a completion that does not fit: an instance that is complete
// but not completed (the defect of a completion outside the firing's transaction), one marked complete without the
// record, and a completion record that is not the last one.
#[test]
fn check_reports_a_completion_that_does_not_fit() {
    let net = drain_net(false);
    let d = Description::default();
    let cases = [
        // Complete, but neither marked nor recorded.
        "DELETE FROM journal WHERE kind = 'complete'; UPDATE instance SET version = 2, completed = 0;",
        // Recorded, but not marked.
        "UPDATE instance SET completed = 0;",
        // Marked, but not recorded.
        "DELETE FROM journal WHERE kind = 'complete'; UPDATE instance SET version = 2;",
        // A completion record before a firing.
        "UPDATE journal SET kind = 'fire', transition = 0, binding = (SELECT binding FROM journal WHERE seq = 2) \
         WHERE seq = 3; UPDATE journal SET kind = 'complete', transition = NULL, binding = NULL WHERE seq = 2;",
    ];
    for (n, sql) in cases.iter().enumerate() {
        let scratch = Scratch::new(&format!("check_completion_{n}"));
        let id = {
            let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
            let id = common::create(&mut store, &net, &[2], &d, 0).unwrap();
            fire(&mut store, &net, &d, id, 0).unwrap();
            assert!(fire(&mut store, &net, &d, id, 0).unwrap().completed);
            driver::check(&mut store, id).unwrap();
            id
        };
        let raw = rusqlite::Connection::open(scratch.db()).unwrap();
        raw.execute_batch(sql).unwrap();
        drop(raw);
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        match driver::check(&mut store, id) {
            Err(StoreError::Corrupt(_)) => {}
            other => panic!("case {n}: expected a corrupt instance, got {other:?}"),
        }
    }
}
