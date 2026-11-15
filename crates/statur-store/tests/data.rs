//! Instance data with domains, unset writes, guards and data functions as lists of assignments: both stores check and
//! keep them alike, the firing step of the driver respects guards, and the consistency check finds a firing that its
//! description does not allow.

mod common;

use common::{Scratch, data, names, sets};
use statur_core::net::{Net, Request, Transition};
use statur_store::driver::{self, Description, TransitionSpec};
use statur_store::expr::{self, Assignment, EvalError};
use statur_store::{
    Answer, DataError, DataSchema, EffectSpec, EntryKind, FireArgs, ModelStore, Profile, Record,
    SqliteStore, Store, StoreError, Type, Value, Variable, Writes,
};

/// A net with one place and `n` transitions, each of which takes the token and puts it back.
fn loops(n: usize) -> Net {
    Net::new(
        1,
        vec![],
        (0..n)
            .map(|_| Transition {
                pre: vec![1],
                post: vec![1],
                requests: vec![],
                withdraw: vec![],
            })
            .collect(),
    )
    .unwrap()
}

/// A schema with a range, an enum, a control flag and two plain variables.
fn schema() -> DataSchema {
    DataSchema::new([
        ("level".to_string(), Variable::range(-1, 2).control()),
        (
            "state".to_string(),
            Variable::values(["open", "done"]).control(),
        ),
        ("flag".to_string(), Variable::new(Type::Bool).control()),
        ("note".to_string(), Variable::new(Type::Text)),
        ("blob".to_string(), Variable::new(Type::Bytes)),
    ])
}

/// Writes from `(name, value)` pairs, `None` for an unset write.
fn writes(pairs: &[(&str, Option<Value>)]) -> Writes {
    pairs
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

/// Fires transition 0 of `loops` on instance `id` with `w`.
fn fire_with<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    schema: &DataSchema,
    id: u64,
    w: Writes,
) -> Result<statur_store::Commit, StoreError> {
    let instance = store.load(net, id).unwrap();
    let fire = FireArgs {
        version: instance.version,
        transition: 0,
        binding: instance.marking.lowest_binding(net, 0).unwrap(),
        effects: vec![],
        writes: w,
    };
    store.fire(net, schema, id, &fire)
}

// DATA-001, DATA-002: a value of a variable with a domain passes the check only inside it: both bounds of a range are
// included, an enum takes only its values. Both stores report the same failure, and a write that fails changes
// nothing; a valid schema with control variables passes its own check, and one whose domain does not fit fails it.
#[test]
fn values_outside_the_domain_are_refused() {
    let scratch = Scratch::new("values_outside_the_domain");
    let net = loops(1);
    let schema = schema();
    assert_eq!(schema.validate(), Ok(()));
    let int = |i| Some(Value::Int(i));
    let text = |t: &str| Some(Value::Text(t.to_string()));
    let cases: Vec<(Writes, Option<DataError>)> = vec![
        (writes(&[("level", int(-1))]), None),
        (writes(&[("level", int(2))]), None),
        (
            writes(&[("level", int(3))]),
            Some(DataError::OutOfDomain("level".to_string())),
        ),
        (
            writes(&[("level", int(-2))]),
            Some(DataError::OutOfDomain("level".to_string())),
        ),
        (
            writes(&[("level", text("1"))]),
            Some(DataError::WrongType("level".to_string())),
        ),
        (writes(&[("state", text("done"))]), None),
        (
            writes(&[("state", text("Done"))]),
            Some(DataError::OutOfDomain("state".to_string())),
        ),
        // In name order, `level` is checked before `state`.
        (
            writes(&[("state", text("x")), ("level", int(9))]),
            Some(DataError::OutOfDomain("level".to_string())),
        ),
        (writes(&[("note", text("anything"))]), None),
    ];
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let mut model = ModelStore::new();
    let stores: [&mut dyn Store; 2] = [&mut sqlite, &mut model];
    for store in stores {
        let id = store.create(&net, &[1], 0).unwrap();
        for (w, error) in &cases {
            let before = store.load(&net, id).unwrap();
            match (fire_with(store, &net, &schema, id, w.clone()), error) {
                (Err(StoreError::Data(e)), Some(error)) => {
                    assert_eq!(&e, error);
                    assert_eq!(store.load(&net, id).unwrap(), before);
                }
                (Ok(_), None) => {}
                (other, _) => panic!("{w:?}: expected {error:?}, got {other:?}"),
            }
        }
        let d = store.load(&net, id).unwrap().data;
        assert_eq!(
            d,
            data(&[
                ("level", Value::Int(2)),
                ("note", Value::Text("anything".to_string())),
                ("state", Value::Text("done".to_string())),
            ])
        );
        let description = Description {
            schema: schema.clone(),
            transitions: vec![],
        };
        driver::check_stored(store, &net, &description, id).unwrap();
    }
    for bad in [
        DataSchema::new([("x".to_string(), Variable::range(2, 1))]),
        DataSchema::new([("x".to_string(), Variable::values(Vec::<String>::new()))]),
        DataSchema::new([(
            "x".to_string(),
            Variable {
                domain: statur_store::Domain::Range { lo: 0, hi: 1 },
                ..Variable::new(Type::Text)
            },
        )]),
        DataSchema::new([("x".to_string(), Variable::new(Type::Int).control())]),
        DataSchema::new([("x".to_string(), Variable::new(Type::Text).control())]),
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
}

// DATA-002, FIRE-011: an effect result is checked against the domain too; both stores refuse it alike and change
// nothing.
#[test]
fn a_result_outside_the_domain_is_refused() {
    let scratch = Scratch::new("result_outside_the_domain");
    // Transition 0 requests an effect that answers into place 1 or 2.
    let net = Net::new(
        3,
        vec![1, 2],
        vec![Transition {
            pre: vec![1, 0, 0],
            post: vec![0, 0, 0],
            requests: vec![Request::Effect {
                result: 1,
                failure: 2,
            }],
            withdraw: vec![],
        }],
    )
    .unwrap();
    let schema = schema();
    let spec = EffectSpec {
        handler: "work".to_string(),
        attempt_limit: 1,
        lease_duration: 10,
        inputs: names(&[]),
        results: names(&["level", "state"]),
    };
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let mut model = ModelStore::new();
    let stores: [&mut dyn Store; 2] = [&mut sqlite, &mut model];
    for store in stores {
        let id = store.create(&net, &[1, 0, 0], 0).unwrap();
        let instance = store.load(&net, id).unwrap();
        let fire = FireArgs {
            version: 0,
            transition: 0,
            binding: instance.marking.lowest_binding(&net, 0).unwrap(),
            effects: vec![spec.clone()],
            writes: Writes::new(),
        };
        let entry = store.fire(&net, &schema, id, &fire).unwrap().entries[0].id;
        store.lease(entry, 0, 0).unwrap();
        let result = |values| Answer::Result {
            attempt: 1,
            time: 1,
            values,
        };
        let before = store.load(&net, id).unwrap();
        match store.answer(
            &net,
            &schema,
            entry,
            result(data(&[("state", Value::Text("closed".to_string()))])),
        ) {
            Err(StoreError::Data(e)) => assert_eq!(e, DataError::OutOfDomain("state".to_string())),
            other => panic!("expected a value outside the domain, got {other:?}"),
        }
        assert_eq!(store.load(&net, id).unwrap(), before);
        store
            .answer(
                &net,
                &schema,
                entry,
                result(data(&[("level", Value::Int(0))])),
            )
            .unwrap();
        assert_eq!(
            store.load(&net, id).unwrap().data,
            data(&[("level", Value::Int(0))])
        );
    }
}

// DATA-001, DATA-002, DATA-003, DATA-004, FIRE-010: an unset write makes the variable unset again, passes the check
// if the name is declared, is held by the journal record and survives a restart; an effect created by the same firing
// sees the variable unset. Replaying the journal yields the data without it.
#[test]
fn an_unset_write_unsets_and_is_journaled() {
    let scratch = Scratch::new("unset_write");
    let net = Net::new(
        3,
        vec![1, 2],
        vec![
            Transition {
                pre: vec![1, 0, 0],
                post: vec![1, 0, 0],
                requests: vec![],
                withdraw: vec![],
            },
            Transition {
                pre: vec![1, 0, 0],
                post: vec![1, 0, 0],
                requests: vec![Request::Effect {
                    result: 1,
                    failure: 2,
                }],
                withdraw: vec![],
            },
        ],
    )
    .unwrap();
    let schema = schema();
    let spec = EffectSpec {
        handler: "work".to_string(),
        attempt_limit: 1,
        lease_duration: 10,
        inputs: names(&["note", "level"]),
        results: names(&[]),
    };
    let description = Description {
        schema: schema.clone(),
        transitions: vec![
            TransitionSpec {
                data: vec![
                    Assignment::set("note", expr::text("hello")),
                    Assignment::set("level", expr::int(1)),
                ],
                ..TransitionSpec::default()
            },
            TransitionSpec {
                effects: vec![spec],
                guard: Some(expr::eq(expr::var("note"), expr::text("hello"))),
                data: vec![
                    Assignment::unset("level"),
                    Assignment::copy("note", "state"),
                ],
            },
        ],
    };
    assert_eq!(description.validate(), Ok(()));
    let id = {
        let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
        let mut model = ModelStore::new();
        let stores: [&mut dyn Store; 2] = [&mut sqlite, &mut model];
        let mut journals = Vec::new();
        let mut id = 0;
        for store in stores {
            id = store.create(&net, &[1, 0, 0], 0).unwrap();
            // Transition 1 is guarded by `note`, which is unset: the step fires transition 0.
            let c = driver::fire_next(store, &net, &description, id)
                .unwrap()
                .unwrap();
            assert_eq!(transition_of(&c), 0);
            // Now the guard of transition 1 holds, but the step takes the lowest transition, 0 again: the data function
            // of 1 is evaluated only when it fires.
            let instance = store.load(&net, id).unwrap();
            assert_eq!(description.guard(1, &instance.data), Ok(true));
            let w = description.writes(1, &instance.data).unwrap();
            assert_eq!(
                w,
                writes(&[("level", None), ("note", None)]),
                "a copy of the unset `state` unsets `note`"
            );
            let fire = FireArgs {
                version: instance.version,
                transition: 1,
                binding: instance.marking.lowest_binding(&net, 1).unwrap(),
                effects: description.effects(1).to_vec(),
                writes: w.clone(),
            };
            let commit = store.fire(&net, &schema, id, &fire).unwrap();
            assert!(store.load(&net, id).unwrap().data.is_empty());
            match &commit.entries[0].kind {
                EntryKind::Effect(e) => assert_eq!(
                    e.inputs,
                    [("level".to_string(), None), ("note".to_string(), None)].into()
                ),
                other => panic!("expected an effect, got {other:?}"),
            }
            let journal = store.journal(id).unwrap();
            assert!(matches!(&journal[1], Record::Fire { writes, .. } if *writes == w));
            driver::check(store, &net, &description, id).unwrap();
            journals.push(journal);
        }
        assert_eq!(journals[0], journals[1]);
        id
    };
    // The unset write and its record survive a restart.
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
    assert!(sqlite.load(&net, id).unwrap().data.is_empty());
    driver::check(&mut sqlite, &net, &description, id).unwrap();
    // An unset write of an undeclared variable fails the check; one of an unset variable passes.
    assert!(matches!(
        fire_with(&mut sqlite, &net, &schema, id, writes(&[("other", None)])),
        Err(StoreError::Data(DataError::Undeclared(n))) if n == "other"
    ));
    fire_with(&mut sqlite, &net, &schema, id, writes(&[("blob", None)])).unwrap();
}

// DATA-005, EXEC-003: the firing step of the driver fires the lowest transition that is enabled in the net and whose
// guard holds; a guard that does not hold or cannot be evaluated (it reads an unset variable), and a data function
// that cannot be evaluated, enable nothing. When nothing is left, the step fires nothing.
#[test]
fn the_firing_step_respects_guards() {
    let net = loops(4);
    let schema = schema();
    let description = Description {
        schema: schema.clone(),
        transitions: vec![
            // 0: reads the unset `level`.
            TransitionSpec {
                guard: Some(expr::ge(expr::var("level"), expr::int(0))),
                ..TransitionSpec::default()
            },
            // 1: holds while `flag` is false, and sets it to true.
            TransitionSpec {
                guard: Some(expr::not(expr::eq(expr::var("flag"), expr::boolean(true)))),
                data: vec![Assignment::set("flag", expr::boolean(true))],
                ..TransitionSpec::default()
            },
            // 2: never holds.
            TransitionSpec {
                guard: Some(expr::boolean(false)),
                ..TransitionSpec::default()
            },
            // 3: no guard, but a data function that reads the unset `note`.
            TransitionSpec {
                data: vec![
                    Assignment::copy("state", "state"),
                    Assignment::set("note", expr::var("note")),
                ],
                ..TransitionSpec::default()
            },
        ],
    };
    assert_eq!(description.validate(), Ok(()));
    let mut store = ModelStore::new();
    let id = store.create(&net, &[1], 0).unwrap();
    let data = store.load(&net, id).unwrap().data;
    assert_eq!(
        description.guard(0, &data),
        Err(EvalError::Unset("level".to_string()))
    );
    assert_eq!(
        description.evaluate(3, &data),
        Err(EvalError::Unset("note".to_string()))
    );
    // `flag` is unset, so the guard of 1 cannot be evaluated either.
    assert_eq!(
        driver::fire_next(&mut store, &net, &description, id).unwrap(),
        None
    );
    // With `flag` set to false, transition 1 holds and fires, setting it to true.
    fire_with(
        &mut store,
        &net,
        &schema,
        id,
        sets(&data_of(&[("flag", Value::Bool(false))])),
    )
    .unwrap();
    let c = driver::fire_next(&mut store, &net, &description, id)
        .unwrap()
        .unwrap();
    assert_eq!(transition_of(&c), 1);
    assert_eq!(
        store.load(&net, id).unwrap().data.get("flag"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        driver::fire_next(&mut store, &net, &description, id).unwrap(),
        None
    );
    // `level` set: transition 0 holds again and again.
    fire_with(
        &mut store,
        &net,
        &schema,
        id,
        sets(&data_of(&[("level", Value::Int(0))])),
    )
    .unwrap();
    for _ in 0..3 {
        let c = driver::fire_next(&mut store, &net, &description, id)
            .unwrap()
            .unwrap();
        assert_eq!(transition_of(&c), 0);
    }
}

/// The transition that commit `c` fired.
fn transition_of(c: &statur_store::Commit) -> usize {
    match &c.firing.entry {
        statur_core::net::JournalEntry::Fire { transition, .. } => *transition,
        other => panic!("expected a firing, got {other:?}"),
    }
}

fn data_of(pairs: &[(&str, Value)]) -> statur_store::Data {
    data(pairs)
}

// EXEC-003, DATA-003, DATA-005: the consistency check finds a firing whose guard did not hold and a firing whose
// writes are not those of its data function; the check of the store alone passes both.
#[test]
fn the_check_finds_firings_that_the_description_does_not_allow() {
    let net = loops(1);
    let schema = schema();
    let guarded = Description {
        schema: schema.clone(),
        transitions: vec![TransitionSpec {
            guard: Some(expr::boolean(false)),
            ..TransitionSpec::default()
        }],
    };
    let writing = Description {
        schema: schema.clone(),
        transitions: vec![TransitionSpec {
            data: vec![Assignment::set("level", expr::int(1))],
            ..TransitionSpec::default()
        }],
    };
    let cases = [
        (&guarded, Writes::new()),
        (&writing, writes(&[("level", Some(Value::Int(2)))])),
        (&writing, Writes::new()),
    ];
    for (description, w) in cases {
        let mut store = ModelStore::new();
        let id = store.create(&net, &[1], 0).unwrap();
        fire_with(&mut store, &net, &schema, id, w.clone()).unwrap();
        assert!(
            matches!(
                driver::check(&mut store, &net, description, id),
                Err(StoreError::Corrupt(_))
            ),
            "{w:?}"
        );
        driver::check_stored(&mut store, &net, description, id).unwrap();
    }
    // The firing that the description computes passes.
    let mut store = ModelStore::new();
    let id = store.create(&net, &[1], 0).unwrap();
    driver::fire_next(&mut store, &net, &writing, id).unwrap();
    driver::check(&mut store, &net, &writing, id).unwrap();
}

// DATA-006: a description passes its own check only if its guards are `bool` expressions and its assignments fit the
// types of their targets.
#[test]
fn descriptions_are_type_checked() {
    let with = |guard: Option<statur_store::expr::Expr>, data: Vec<Assignment>| Description {
        schema: schema(),
        transitions: vec![TransitionSpec {
            guard,
            data,
            ..TransitionSpec::default()
        }],
    };
    assert_eq!(with(None, vec![]).validate(), Ok(()));
    for bad in [
        with(Some(expr::var("level")), vec![]),
        with(Some(expr::lt(expr::var("state"), expr::text("x"))), vec![]),
        with(Some(expr::eq(expr::var("blob"), expr::var("blob"))), vec![]),
        with(None, vec![Assignment::set("level", expr::boolean(true))]),
        with(None, vec![Assignment::copy("note", "level")]),
        with(None, vec![Assignment::unset("missing")]),
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
}
