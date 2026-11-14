//! The driver runs the example net durably, the effects net runs through leases and answers, and the store keeps one
//! writer, checks versions, attempts and ranges.

mod common;

use common::{
    ATTEMPT_LIMIT, DONE, FAILURE, RESULT, Scratch, TIMER, TIMER_DURATION, data,
    effects_description, effects_net, effects_schema, names, result_values, step,
};
use statur_core::example;
use statur_core::net::{Binding, Token};
use statur_store::driver::{self, Description, TransitionSpec};
use statur_store::{
    Answer, Data, DataError, DataSchema, EffectSpec, EntryKind, EntryState, FireArgs, Limits,
    ModelStore, OutboxId, Outcome, Profile, Record, SqliteStore, Store, StoreError, Type, Value,
};

const SPLIT: usize = 0;
const WORK: usize = 1;
const JOIN: usize = 4;

/// A firing without effect specs and without writes.
fn fire_args(version: u64, transition: usize, binding: Binding) -> FireArgs {
    FireArgs {
        version,
        transition,
        binding,
        effects: vec![],
        writes: Data::new(),
    }
}

fn entry(transition: usize, consumed: Vec<Vec<u64>>) -> Record {
    Record::Fire {
        transition,
        binding: Binding { consumed },
        writes: Data::new(),
    }
}

/// The empty description and schema, for the example net.
fn plain() -> Description {
    Description::default()
}

// CONC-001, FIRE-004, FIRE-005: the example net runs through the driver in the durable store. The firings
// form one sequence with the deterministic choice (lowest transition, lowest ids), and after closing and reopening
// the store the instance is complete, its journal replays to its marking, and it equals the model store's run.
#[test]
fn example_net_runs_durably_through_the_driver() {
    let scratch = Scratch::new("example_net_runs_durably");
    let net = example::net();
    let mut versions = Vec::new();
    let id = {
        let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
        let id = store.create(&net, &example::initial_counts(), 0).unwrap();
        let end =
            driver::run(&mut store, &net, &plain(), id, |c| versions.push(c.version)).unwrap();
        assert_eq!(end, 3);
        id
    };
    assert_eq!(versions, vec![1, 2, 3]);

    let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
    let instance = driver::check(&mut store, &net, &plain(), id).unwrap();
    assert_eq!(instance.version, 3);
    assert_eq!(
        instance.marking.token_slice(),
        &[Token {
            id: 4,
            place: example::DONE,
            time: 0
        }]
    );
    let none = vec![];
    assert_eq!(
        store.journal(id).unwrap(),
        vec![
            entry(
                SPLIT,
                vec![
                    vec![0],
                    none.clone(),
                    none.clone(),
                    none.clone(),
                    none.clone(),
                    none.clone()
                ]
            ),
            entry(
                WORK,
                vec![
                    none.clone(),
                    vec![1],
                    none.clone(),
                    none.clone(),
                    none.clone(),
                    none.clone()
                ]
            ),
            entry(
                JOIN,
                vec![
                    none.clone(),
                    none.clone(),
                    vec![2],
                    vec![3],
                    none.clone(),
                    none
                ]
            ),
        ]
    );
    assert_eq!(
        driver::fire_next(&mut store, &net, &plain(), id).unwrap(),
        None
    );

    let mut model = ModelStore::new();
    let mid = model.create(&net, &example::initial_counts(), 0).unwrap();
    driver::run(&mut model, &net, &plain(), mid, |_| {}).unwrap();
    assert_eq!(
        model.load(&net, mid).unwrap(),
        store.load(&net, id).unwrap()
    );
    assert_eq!(model.journal(mid).unwrap(), store.journal(id).unwrap());
}

// CONC-001: recovery runs every unfinished instance to its end with the same choices as an uninterrupted
// run.
#[test]
fn recovery_finishes_unfinished_instances() {
    let scratch = Scratch::new("recovery_finishes");
    let net = example::net();
    {
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        for steps in 0..4 {
            let id = store.create(&net, &example::initial_counts(), 0).unwrap();
            for _ in 0..steps {
                driver::fire_next(&mut store, &net, &plain(), id).unwrap();
            }
        }
    }
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let mut commits = 0;
    let ids = driver::recover(&mut store, &net, &plain(), |_, _| commits += 1).unwrap();
    assert_eq!(ids, vec![1, 2, 3, 4]);
    assert_eq!(commits, 3 + 2 + 1);
    let first = store.journal(1).unwrap();
    for id in ids {
        assert_eq!(
            driver::check(&mut store, &net, &plain(), id)
                .unwrap()
                .version,
            3
        );
        assert_eq!(store.journal(id).unwrap(), first);
    }
}

// STORE-003, CONC-001: a firing with a stale version fails and changes nothing, so two writers that read the same
// version cannot both fire.
#[test]
fn a_stale_version_is_rejected() {
    let scratch = Scratch::new("stale_version");
    let net = example::net();
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let id = store.create(&net, &example::initial_counts(), 0).unwrap();
    let seen = store.load(&net, id).unwrap();
    let b = seen.marking.lowest_binding(&net, SPLIT).unwrap();
    store
        .fire(
            &net,
            &DataSchema::default(),
            id,
            &fire_args(seen.version, SPLIT, b.clone()),
        )
        .unwrap();
    let before = store.load(&net, id).unwrap();
    match store.fire(
        &net,
        &DataSchema::default(),
        id,
        &fire_args(seen.version, SPLIT, b),
    ) {
        Err(StoreError::Stale {
            expected: 0,
            actual: 1,
        }) => {}
        other => panic!("expected a stale version, got {other:?}"),
    }
    assert_eq!(store.load(&net, id).unwrap(), before);
    assert_eq!(store.journal(id).unwrap().len(), 1);
}

// STORE-008: one store owns the database file; a second open fails while the first is open, and succeeds after it
// is closed.
#[cfg(unix)]
#[test]
fn the_database_is_locked_by_its_store() {
    let scratch = Scratch::new("locked");
    let first = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let canonical = scratch.db().canonicalize().unwrap();
    match SqliteStore::open(&scratch.db(), Profile::Dev) {
        Err(StoreError::Locked(path)) => assert_eq!(path, canonical),
        other => panic!("expected a locked database, got {other:?}"),
    }
    // A symbolic link to the database meets the same lock.
    let link = scratch.path().join("link.db");
    std::os::unix::fs::symlink(scratch.db(), &link).unwrap();
    match SqliteStore::open(&link, Profile::Dev) {
        Err(StoreError::Locked(path)) => assert_eq!(path, canonical),
        other => panic!("expected a locked database through the link, got {other:?}"),
    }
    drop(first);
    SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
}

// Token ids above `i64::MAX` do not fit the store and are rejected; nothing changes.
#[test]
fn ids_above_the_stored_range_are_rejected() {
    let scratch = Scratch::new("ids_range");
    let net = example::net();
    let id = {
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        store.create(&net, &example::initial_counts(), 0).unwrap()
    };
    // Move the instance to the end of the id range behind the store's back.
    let max = i64::MAX;
    let raw = rusqlite::Connection::open(scratch.db()).unwrap();
    raw.execute_batch(&format!(
        "UPDATE token SET id = {} WHERE instance = {id}; UPDATE instance SET next_id = {max} WHERE id = {id};",
        max - 1
    ))
    .unwrap();
    drop(raw);

    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let before = store.load(&net, id).unwrap();
    assert_eq!(before.marking.next_id(), max as u64);
    let b = before.marking.lowest_binding(&net, SPLIT).unwrap();
    assert!(matches!(
        store.fire(&net, &DataSchema::default(), id, &fire_args(0, SPLIT, b)),
        Err(StoreError::OutOfRange)
    ));
    assert_eq!(store.load(&net, id).unwrap(), before);
    assert!(store.journal(id).unwrap().is_empty());
}

// The stored data are checked when they are read: a token in a place the net does not have is reported as corrupt.
#[test]
fn corrupt_data_are_reported() {
    let scratch = Scratch::new("corrupt");
    let net = example::net();
    let id = {
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        store.create(&net, &example::initial_counts(), 0).unwrap()
    };
    let raw = rusqlite::Connection::open(scratch.db()).unwrap();
    raw.execute_batch(&format!(
        "UPDATE token SET place = 17 WHERE instance = {id}"
    ))
    .unwrap();
    drop(raw);
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    assert!(matches!(store.load(&net, id), Err(StoreError::Corrupt(_))));
    let other = statur_core::net::Net::new(2, vec![], vec![]).unwrap();
    assert!(matches!(store.load(&other, id), Err(StoreError::WrongNet)));
}

/// The id of entry `index` that the first firing of instance `id` created.
fn first(id: u64, index: usize) -> OutboxId {
    OutboxId {
        instance: id,
        position: 1,
        index,
    }
}

// FIRE-002, FIRE-009, FIRE-006: a firing stores one outbox entry per request in its transaction, with the id of its
// journal position and request index, and the outbox scan finds them after a restart.
#[test]
fn a_firing_stores_its_outbox_entries() {
    let scratch = Scratch::new("firing_stores_entries");
    let net = effects_net();
    let id = {
        let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
        let id = store
            .create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 50)
            .unwrap();
        let commit = driver::fire_next(&mut store, &net, &effects_description(), id)
            .unwrap()
            .unwrap();
        assert_eq!(commit.version, 1);
        assert_eq!(
            commit
                .entries
                .iter()
                .map(|e| e.id.to_string())
                .collect::<Vec<_>>(),
            vec![format!("{id}-1-0"), format!("{id}-1-1")]
        );
        id
    };
    let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
    let open = store.open_entries().unwrap();
    assert_eq!(open, store.outbox(id).unwrap());
    assert_eq!(open.len(), 2);
    match &open[0].kind {
        EntryKind::Effect(e) => {
            assert_eq!((e.result_place, e.failure_place), (RESULT, FAILURE));
            assert_eq!(
                (e.handler.as_str(), e.attempt_limit),
                ("work", ATTEMPT_LIMIT)
            );
            assert_eq!((e.attempt, e.expiry), (0, None));
        }
        other => panic!("expected an effect, got {other:?}"),
    }
    // The deadline is the time of the firing (the start time) plus the duration.
    assert_eq!(
        open[1].kind,
        EntryKind::Timer {
            place: TIMER,
            deadline: 50 + TIMER_DURATION
        }
    );
    // A firing with the wrong effect specs fails and changes nothing.
    let id2 = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
    let b = store
        .load(&net, id2)
        .unwrap()
        .marking
        .lowest_binding(&net, 0)
        .unwrap();
    assert!(matches!(
        store.fire(&net, &effects_schema(), id2, &fire_args(0, 0, b)),
        Err(StoreError::WrongEffects)
    ));
    assert_eq!(store.load(&net, id2).unwrap().version, 0);
    assert!(store.outbox(id2).unwrap().is_empty());
}

// STORE-009, CONC-008: a lease moves the attempt and sets the expiry from the lease duration, conditionally on the
// attempt and below the attempt limit, and changes neither the marking nor the version nor the journal.
#[test]
fn a_lease_changes_only_its_entry() {
    let scratch = Scratch::new("lease_only_entry");
    let net = effects_net();
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
    driver::fire_next(&mut store, &net, &effects_description(), id).unwrap();
    let before = store.load(&net, id).unwrap();
    let journal = store.journal(id).unwrap();
    let leased = store.lease(first(id, 0), 0, 700).unwrap();
    match &leased.kind {
        EntryKind::Effect(e) => assert_eq!((e.attempt, e.expiry), (1, Some(1700))),
        other => panic!("expected an effect, got {other:?}"),
    }
    assert_eq!(store.outbox(id).unwrap()[0], leased);
    assert_eq!(store.load(&net, id).unwrap(), before);
    assert_eq!(store.journal(id).unwrap(), journal);
    // A second issuer that read attempt 0 cannot lease the same attempt.
    assert!(matches!(
        store.lease(first(id, 0), 0, 800),
        Err(StoreError::StaleAttempt {
            expected: 0,
            actual: 1
        })
    ));
    // An expiry beyond the range of the store is refused.
    assert!(matches!(
        store.lease(first(id, 0), 1, i64::MAX as u64),
        Err(StoreError::OutOfRange)
    ));
    store.lease(first(id, 0), 1, 900).unwrap();
    assert!(matches!(
        store.lease(first(id, 0), 2, 1000),
        Err(StoreError::AttemptLimit(_))
    ));
    assert!(matches!(
        store.lease(first(id, 1), 0, 1000),
        Err(StoreError::WrongKind(_))
    ));
    assert!(matches!(
        store.lease(first(id, 2), 0, 1000),
        Err(StoreError::NoEntry(_))
    ));
}

// STORE-010, FIRE-007, TIME-002, TIME-003: an answer writes the token with its timestamp and the journal record,
// increments the version and closes the entry; a stale or duplicate answer changes nothing.
#[test]
fn an_answer_writes_its_token_and_closes_its_entry() {
    let scratch = Scratch::new("answer_closes");
    let net = effects_net();
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 5).unwrap();
    driver::fire_next(&mut store, &net, &effects_description(), id).unwrap();
    store.lease(first(id, 0), 0, 700).unwrap();
    store.lease(first(id, 0), 1, 900).unwrap();
    let before = store.load(&net, id).unwrap();
    for stale in [0, 1, 3] {
        assert!(matches!(
            store.answer(
                &net,
                &effects_schema(),
                first(id, 0),
                Answer::Result {
                    attempt: stale,
                    time: 1,
                    values: Data::new(),
                }
            ),
            Err(StoreError::StaleAttempt { .. })
        ));
    }
    assert_eq!(store.load(&net, id).unwrap(), before);
    let accepted = store
        .answer(
            &net,
            &effects_schema(),
            first(id, 0),
            Answer::Result {
                attempt: 2,
                time: 333,
                values: result_values(id),
            },
        )
        .unwrap();
    assert_eq!(accepted.version, 2);
    assert_eq!((accepted.token.place, accepted.token.time), (RESULT, 333));
    assert_eq!(
        store.outbox(id).unwrap()[0].state,
        EntryState::Closed(Outcome::Result)
    );
    let instance = store.load(&net, id).unwrap();
    assert_eq!(instance.answers, vec![(accepted.token.id, first(id, 0))]);
    assert_eq!(
        store.journal(id).unwrap().last(),
        Some(&Record::Inbox {
            place: RESULT,
            time: 333,
            answers: first(id, 0),
            values: result_values(id),
        })
    );
    // A duplicate is dropped.
    assert!(matches!(
        store.answer(
            &net,
            &effects_schema(),
            first(id, 0),
            Answer::Result {
                attempt: 2,
                time: 334,
                values: Data::new(),
            }
        ),
        Err(StoreError::EntryClosed(_))
    ));
    assert_eq!(store.load(&net, id).unwrap(), instance);
    // The timer token carries the deadline, not a clock time.
    let timer = store
        .answer(&net, &effects_schema(), first(id, 1), Answer::Timer)
        .unwrap();
    assert_eq!(
        (timer.token.place, timer.token.time),
        (TIMER, 5 + TIMER_DURATION)
    );
    assert_eq!(timer.version, 3);
    driver::check(&mut store, &net, &effects_description(), id).unwrap();
}

// CONC-008, FIRE-011: the failure token enters the failure place only after the last attempt.
#[test]
fn a_failure_needs_the_last_attempt() {
    let scratch = Scratch::new("failure_last");
    let net = effects_net();
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
    driver::fire_next(&mut store, &net, &effects_description(), id).unwrap();
    let failure = |attempt| Answer::Failure { attempt, time: 9 };
    assert!(matches!(
        store.answer(&net, &effects_schema(), first(id, 0), failure(0)),
        Err(StoreError::NoAttempt(_))
    ));
    store.lease(first(id, 0), 0, 700).unwrap();
    assert!(matches!(
        store.answer(&net, &effects_schema(), first(id, 0), failure(1)),
        Err(StoreError::AttemptLimit(_))
    ));
    store.lease(first(id, 0), 1, 900).unwrap();
    let accepted = store
        .answer(&net, &effects_schema(), first(id, 0), failure(2))
        .unwrap();
    assert_eq!(accepted.token.place, FAILURE);
    assert_eq!(
        store.outbox(id).unwrap()[0].state,
        EntryState::Closed(Outcome::Failed)
    );
}

// FIRE-004, FIRE-006, FIRE-007: the policy of the tests carries instances of the effects net to their end in the
// durable store, through leases, results, failures and timers; after a restart every instance passes the check, its
// outbox is closed, and it equals the model store's run.
#[test]
fn the_effects_net_runs_to_its_end_durably() {
    let scratch = Scratch::new("effects_net_durably");
    let net = effects_net();
    let counts = [1, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut model = ModelStore::new();
    {
        let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
        for _ in 0..3 {
            let id = store.create(&net, &counts, 0).unwrap();
            assert_eq!(model.create(&net, &counts, 0).unwrap(), id);
            while step(&mut store, &net, id).unwrap() {
                assert!(step(&mut model, &net, id).unwrap());
            }
            assert!(!step(&mut model, &net, id).unwrap());
        }
    }
    let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
    assert!(store.open_entries().unwrap().is_empty());
    let mut outcomes = Vec::new();
    for id in store.instances().unwrap() {
        let instance = driver::check(&mut store, &net, &effects_description(), id).unwrap();
        assert_eq!(instance.marking.token_slice().len(), 1);
        assert_eq!(instance.marking.token_slice()[0].place, DONE);
        assert_eq!(instance, model.load(&net, id).unwrap());
        assert_eq!(store.journal(id).unwrap(), model.journal(id).unwrap());
        assert_eq!(store.outbox(id).unwrap(), model.outbox(id).unwrap());
        outcomes.push(store.outbox(id).unwrap()[0].state);
    }
    assert_eq!(
        outcomes,
        vec![
            EntryState::Closed(Outcome::Failed),
            EntryState::Closed(Outcome::Result),
            EntryState::Closed(Outcome::Result)
        ]
    );
}

// The consistency check notices an outbox that does not fit the journal: an entry closed without an answer, an
// answered entry that is open, an entry that no firing requested, an entry that differs from its request, and an
// inbox token that names another entry.
#[test]
fn check_reports_an_outbox_that_does_not_fit_the_journal() {
    let net = effects_net();
    for corruption in [
        "UPDATE outbox SET state = 'fired' WHERE idx = 1",
        "UPDATE outbox SET state = 'open' WHERE idx = 0",
        "INSERT INTO outbox (instance, position, idx, kind, state, place, deadline)
         VALUES (1, 1, 5, 'timer', 'open', 5, 0)",
        "UPDATE outbox SET deadline = 99 WHERE idx = 1",
        "UPDATE token SET answers_index = 1 WHERE answers_index = 0",
    ] {
        let scratch = Scratch::new("check_outbox");
        {
            let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
            let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
            driver::fire_next(&mut store, &net, &effects_description(), id).unwrap();
            store.lease(first(id, 0), 0, 0).unwrap();
            let result = Answer::Result {
                attempt: 1,
                time: 3,
                values: result_values(id),
            };
            store
                .answer(&net, &effects_schema(), first(id, 0), result)
                .unwrap();
            driver::check(&mut store, &net, &effects_description(), id).unwrap();
        }
        let raw = rusqlite::Connection::open(scratch.db()).unwrap();
        raw.execute_batch(corruption).unwrap();
        drop(raw);
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        assert!(
            matches!(
                driver::check(&mut store, &net, &effects_description(), 1),
                Err(StoreError::Corrupt(_))
            ),
            "{corruption}"
        );
    }
}

// STORE-003, DATA-002: a firing checks in the order the store interface promises: the version before the net, the
// effect specs before the range of their lease durations, and the writes last. Both stores agree.
#[test]
fn a_firing_checks_in_the_promised_order() {
    let scratch = Scratch::new("fire_order");
    let net = effects_net();
    let schema = effects_schema();
    let other = statur_core::net::Net::new(3, vec![], vec![]).unwrap();
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let mut model = ModelStore::new();
    let stores: [&mut dyn Store; 2] = [&mut sqlite, &mut model];
    for store in stores {
        let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
        let binding = store
            .load(&net, id)
            .unwrap()
            .marking
            .lowest_binding(&net, 0)
            .unwrap();
        let spec = |attempt_limit, lease_duration, input: &str| EffectSpec {
            handler: "work".to_string(),
            attempt_limit,
            lease_duration,
            inputs: names(&[input]),
            results: names(&["reply"]),
        };
        let bad = data(&[("count", Value::Text("not an int".to_string()))]);
        let fire = |version, effects, writes: &Data| FireArgs {
            version,
            transition: 0,
            binding: binding.clone(),
            effects,
            writes: writes.clone(),
        };
        let above = i64::MAX as u64 + 1;
        assert!(matches!(
            store.fire(&other, &schema, id, &fire(1, vec![], &bad)),
            Err(StoreError::Stale { .. })
        ));
        assert!(matches!(
            store.fire(&other, &schema, id, &fire(0, vec![], &bad)),
            Err(StoreError::WrongNet)
        ));
        for wrong in [spec(0, above, "count"), spec(1, above, "missing")] {
            assert!(matches!(
                store.fire(&net, &schema, id, &fire(0, vec![wrong], &bad)),
                Err(StoreError::WrongEffects)
            ));
        }
        assert!(matches!(
            store.fire(
                &net,
                &schema,
                id,
                &fire(0, vec![spec(1, above, "count")], &bad)
            ),
            Err(StoreError::OutOfRange)
        ));
        match store.fire(&net, &schema, id, &fire(0, vec![spec(1, 5, "count")], &bad)) {
            Err(StoreError::Data(DataError::WrongType(name))) => assert_eq!(name, "count"),
            other => panic!("expected a wrong type, got {other:?}"),
        }
        assert_eq!(store.load(&net, id).unwrap().version, 0);
        assert!(store.load(&net, id).unwrap().data.is_empty());
        let good = data(&[("count", Value::Int(1))]);
        store
            .fire(
                &net,
                &schema,
                id,
                &fire(0, vec![spec(1, 5, "count")], &good),
            )
            .unwrap();
        assert_eq!(store.load(&net, id).unwrap().data, good);
    }
}

/// The data of the effects net after its first firing: the counter and the text of the request.
fn requested() -> Data {
    data(&[
        ("count", Value::Int(1)),
        ("request", Value::Text("request 1".to_string())),
    ])
}

// FIRE-002, FIRE-010, DATA-001, DATA-003, DATA-004: a firing writes the instance data computed by the data function
// in its transaction, the journal record holds the writes, and the effect entry holds the copy of its inputs after
// the writes, with an unset input as unset; a lease keeps the inputs. All of it survives a restart.
#[test]
fn a_firing_writes_instance_data_and_copies_the_inputs() {
    let scratch = Scratch::new("firing_writes_data");
    let net = effects_net();
    let id = {
        let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
        let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
        // A new instance has no data: every variable is unset.
        assert!(store.load(&net, id).unwrap().data.is_empty());
        driver::fire_next(&mut store, &net, &effects_description(), id).unwrap();
        id
    };
    let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
    assert_eq!(store.load(&net, id).unwrap().data, requested());
    match &store.journal(id).unwrap()[0] {
        Record::Fire { writes, .. } => assert_eq!(writes, &requested()),
        other => panic!("expected a firing, got {other:?}"),
    }
    let inputs = |store: &mut SqliteStore| match &store.outbox(id).unwrap()[0].kind {
        EntryKind::Effect(e) => {
            assert_eq!(e.results, names(&["ok", "reply"]));
            e.inputs.clone()
        }
        other => panic!("expected an effect, got {other:?}"),
    };
    let copied = [
        ("count".to_string(), Some(Value::Int(1))),
        ("note".to_string(), None),
        (
            "request".to_string(),
            Some(Value::Text("request 1".to_string())),
        ),
    ]
    .into_iter()
    .collect();
    assert_eq!(inputs(&mut store), copied);
    // Every attempt is handed the entry its lease returns, with the same inputs.
    for attempt in 0..ATTEMPT_LIMIT {
        match store
            .lease(first(id, 0), attempt, 1000 * u64::from(attempt))
            .unwrap()
            .kind
        {
            EntryKind::Effect(e) => assert_eq!(e.inputs, copied),
            other => panic!("expected an effect, got {other:?}"),
        }
    }
    assert_eq!(inputs(&mut store), copied);
    driver::check(&mut store, &net, &effects_description(), id).unwrap();
}

// DATA-001: every kind of value comes back as it was written, at the edges of its range: booleans, the smallest and
// the largest integer, text with a NUL and with characters outside ASCII, the empty text and empty bytes.
#[test]
fn values_come_back_as_written() {
    let scratch = Scratch::new("values_round_trip");
    let net = effects_net();
    let schema = DataSchema::new([
        ("b".to_string(), Type::Bool),
        ("c".to_string(), Type::Bool),
        ("i".to_string(), Type::Int),
        ("j".to_string(), Type::Int),
        ("t".to_string(), Type::Text),
        ("u".to_string(), Type::Text),
        ("x".to_string(), Type::Bytes),
        ("y".to_string(), Type::Bytes),
    ]);
    let values = data(&[
        ("b", Value::Bool(false)),
        ("c", Value::Bool(true)),
        ("i", Value::Int(i64::MIN)),
        ("j", Value::Int(i64::MAX)),
        ("t", Value::Text("a\0b ä €".to_string())),
        ("u", Value::Text(String::new())),
        ("x", Value::Bytes(vec![])),
        ("y", Value::Bytes(vec![0, 255, 0])),
    ]);
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let mut model = ModelStore::new();
    let stores: [&mut dyn Store; 2] = [&mut sqlite, &mut model];
    for store in stores {
        let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
        let binding = store
            .load(&net, id)
            .unwrap()
            .marking
            .lowest_binding(&net, 0)
            .unwrap();
        let spec = EffectSpec {
            handler: "work".to_string(),
            attempt_limit: 1,
            lease_duration: 5,
            inputs: schema.variables.keys().cloned().collect(),
            results: names(&[]),
        };
        let description = Description {
            schema: schema.clone(),
            transitions: vec![TransitionSpec {
                effects: vec![spec.clone()],
                data: None,
            }],
        };
        let fire = FireArgs {
            version: 0,
            transition: 0,
            binding,
            effects: vec![spec],
            writes: values.clone(),
        };
        store.fire(&net, &schema, id, &fire).unwrap();
        assert_eq!(store.load(&net, id).unwrap().data, values);
        driver::check(store, &net, &description, id).unwrap();
        match &store.outbox(id).unwrap()[0].kind {
            EntryKind::Effect(e) => assert_eq!(
                e.inputs,
                values
                    .iter()
                    .map(|(n, v)| (n.clone(), Some(v.clone())))
                    .collect()
            ),
            other => panic!("expected an effect, got {other:?}"),
        }
    }
    drop(sqlite);
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    assert_eq!(sqlite.load(&net, 1).unwrap().data, values);
}

// DATA-002: a write passes the check only if its name is declared, its value has the declared type and fits the limit
// of a value, and the data of the instance fit the limit of an instance; the limits are configurable. A write that
// fails changes nothing, and both stores report the same first failure.
#[test]
fn writes_are_checked() {
    let scratch = Scratch::new("writes_checked");
    let net = loop_net();
    let schema = DataSchema {
        variables: [
            ("flag".to_string(), Type::Bool),
            ("n".to_string(), Type::Int),
            ("text".to_string(), Type::Text),
            ("blob".to_string(), Type::Bytes),
        ]
        .into_iter()
        .collect(),
        limits: Limits {
            value: 8,
            instance: 16,
        },
    };
    let text = |t: &str| Value::Text(t.to_string());
    let blob = |n: usize| Value::Bytes(vec![7; n]);
    let cases: Vec<(Data, Option<DataError>)> = vec![
        (
            data(&[("other", Value::Int(1))]),
            Some(DataError::Undeclared("other".to_string())),
        ),
        (
            data(&[("n", Value::Bool(true))]),
            Some(DataError::WrongType("n".to_string())),
        ),
        (
            data(&[("text", text("123456789"))]),
            Some(DataError::TooLarge("text".to_string())),
        ),
        // Sizes count bytes in UTF-8: "ääää" is 8 bytes, "äääää" 10.
        (
            data(&[("text", text("äääää"))]),
            Some(DataError::TooLarge("text".to_string())),
        ),
        // In name order, `blob` is checked before `n`.
        (
            data(&[("n", Value::Bool(false)), ("blob", blob(9))]),
            Some(DataError::TooLarge("blob".to_string())),
        ),
        // 8 + 4 + 5 = 17 bytes.
        (
            data(&[
                ("n", Value::Int(3)),
                ("text", text("ää")),
                ("blob", blob(5)),
            ]),
            Some(DataError::InstanceTooLarge),
        ),
        (data(&[("n", Value::Int(3)), ("text", text("ää"))]), None),
        // The instance holds 12 bytes; a write that replaces a value counts only the new one: 8 + 3.
        (data(&[("text", text("abc"))]), None),
        (data(&[("flag", Value::Bool(true))]), None),
        // 8 + 3 + 1 + 5 = 17 bytes.
        (
            data(&[("flag", Value::Bool(false)), ("blob", blob(5))]),
            Some(DataError::InstanceTooLarge),
        ),
        (data(&[("text", text("")), ("blob", blob(4))]), None),
    ];
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let mut model = ModelStore::new();
    let stores: [&mut dyn Store; 2] = [&mut sqlite, &mut model];
    for store in stores {
        let id = store.create(&net, &[1], 0).unwrap();
        let mut expected = Data::new();
        for (writes, error) in &cases {
            let before = store.load(&net, id).unwrap();
            let fire = FireArgs {
                version: before.version,
                transition: 0,
                binding: before.marking.lowest_binding(&net, 0).unwrap(),
                effects: vec![],
                writes: writes.clone(),
            };
            match (store.fire(&net, &schema, id, &fire), error) {
                (Err(StoreError::Data(e)), Some(error)) => {
                    assert_eq!(&e, error);
                    assert_eq!(store.load(&net, id).unwrap(), before);
                }
                (Ok(_), None) => expected.extend(writes.clone()),
                (other, _) => panic!("{writes:?}: expected {error:?}, got {other:?}"),
            }
            assert_eq!(store.load(&net, id).unwrap().data, expected);
            let description = Description {
                schema: schema.clone(),
                transitions: vec![],
            };
            driver::check(store, &net, &description, id).unwrap();
        }
        // An empty write is not held to the limit of the instance, which the caller lowered after the fact.
        let tight = DataSchema {
            limits: Limits {
                value: 4,
                instance: 1,
            },
            ..schema.clone()
        };
        let before = store.load(&net, id).unwrap();
        let fire = FireArgs {
            version: before.version,
            transition: 0,
            binding: before.marking.lowest_binding(&net, 0).unwrap(),
            effects: vec![],
            writes: Data::new(),
        };
        store.fire(&net, &tight, id, &fire).unwrap();
    }
}

/// A net with one place and one transition that takes the token and puts it back, so that it fires again and again.
fn loop_net() -> statur_core::net::Net {
    statur_core::net::Net::new(
        1,
        vec![],
        vec![statur_core::net::Transition {
            pre: vec![1],
            post: vec![1],
            requests: vec![],
        }],
    )
    .unwrap()
}

// FIRE-011, STORE-010, DATA-002, DATA-004: accepting a result writes its values into the instance data and its journal
// record in the same transaction; values that fail the check are dropped like a stale result and change nothing; a
// failure token carries no values.
#[test]
fn a_result_writes_its_values() {
    let scratch = Scratch::new("result_values");
    let net = effects_net();
    let schema = effects_schema();
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let mut model = ModelStore::new();
    let stores: [&mut dyn Store; 2] = [&mut sqlite, &mut model];
    for store in stores {
        let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
        driver::fire_next(store, &net, &effects_description(), id).unwrap();
        store.lease(first(id, 0), 0, 0).unwrap();
        let result = |values: Data| Answer::Result {
            attempt: 1,
            time: 7,
            values,
        };
        let before = store.load(&net, id).unwrap();
        let large = Value::Bytes(vec![0; schema.limits.value + 1]);
        for (values, error) in [
            // `count` is declared, but not a result variable of the request.
            (
                data(&[("count", Value::Int(2))]),
                DataError::NotResult("count".to_string()),
            ),
            (
                data(&[("missing", Value::Int(2))]),
                DataError::NotResult("missing".to_string()),
            ),
            (
                data(&[("ok", Value::Int(1))]),
                DataError::WrongType("ok".to_string()),
            ),
            (
                data(&[("reply", large)]),
                DataError::TooLarge("reply".to_string()),
            ),
        ] {
            match store.answer(&net, &schema, first(id, 0), result(values)) {
                Err(StoreError::Data(e)) => assert_eq!(e, error),
                other => panic!("expected {error:?}, got {other:?}"),
            }
            assert_eq!(store.load(&net, id).unwrap(), before);
            assert_eq!(store.outbox(id).unwrap()[0].state, EntryState::Open);
        }
        // A result may leave some of its result variables unset.
        let values = data(&[("reply", Value::Bytes(vec![1, 2, 3]))]);
        let accepted = store
            .answer(&net, &schema, first(id, 0), result(values.clone()))
            .unwrap();
        let mut expected = requested();
        expected.extend(values.clone());
        assert_eq!(store.load(&net, id).unwrap().data, expected);
        assert_eq!(
            store.journal(id).unwrap()[accepted.version as usize - 1],
            Record::Inbox {
                place: RESULT,
                time: 7,
                answers: first(id, 0),
                values,
            }
        );
        // The firing that takes the result reads it: its data function writes the length of the reply.
        driver::fire_next(store, &net, &effects_description(), id).unwrap();
        assert_eq!(
            store.load(&net, id).unwrap().data.get("note"),
            Some(&Value::Text("reply of 3 bytes".to_string()))
        );
        // The timer token carries no values.
        store
            .answer(&net, &schema, first(id, 1), Answer::Timer)
            .unwrap();
        match store.journal(id).unwrap().last() {
            Some(Record::Inbox { values, .. }) => assert!(values.is_empty()),
            other => panic!("expected an inbox record, got {other:?}"),
        }
        driver::check(store, &net, &effects_description(), id).unwrap();

        // A failure token carries no values either, and the result is gone with the last attempt.
        let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
        driver::fire_next(store, &net, &effects_description(), id).unwrap();
        for attempt in 0..ATTEMPT_LIMIT {
            store.lease(first(id, 0), attempt, 0).unwrap();
        }
        store
            .answer(
                &net,
                &schema,
                first(id, 0),
                Answer::Failure {
                    attempt: ATTEMPT_LIMIT,
                    time: 9,
                },
            )
            .unwrap();
        assert_eq!(store.load(&net, id).unwrap().data, requested());
        driver::check(store, &net, &effects_description(), id).unwrap();
    }
}

// DATA-004, FIRE-010, FIRE-011: the consistency check notices instance data that do not fit the journal: a changed
// or a missing variable, a recorded write that is gone, an input copy that differs from the data after its firing, an
// entry whose input or result variables or handler differ from its spec, a value written with a timer token, and a
// result that writes a variable that is not a result variable.
#[test]
fn check_reports_instance_data_that_do_not_fit_the_journal() {
    let net = effects_net();
    for corruption in [
        "UPDATE variable SET value = 5 WHERE name = 'count'",
        "DELETE FROM variable WHERE name = 'request'",
        "DELETE FROM journal_value WHERE seq = 1 AND name = 'count'",
        "UPDATE outbox_variable SET value = 2 WHERE name = 'count'",
        "UPDATE outbox_variable SET type = 'int', value = 1 WHERE name = 'note'",
        "DELETE FROM outbox_variable WHERE role = 'result' AND name = 'ok'",
        "DELETE FROM outbox_variable WHERE role = 'input' AND name = 'count'",
        "INSERT INTO outbox_variable (instance, position, idx, role, name) VALUES (1, 1, 0, 'result', 'count')",
        "UPDATE outbox SET handler = 'other' WHERE idx = 0",
        "INSERT INTO journal_value (instance, seq, name, type, value) VALUES (1, 3, 'note', 'text', 'x');
         INSERT INTO variable (instance, name, type, value) VALUES (1, 'note', 'text', 'x')",
        "UPDATE variable SET type = 'text', value = 'x' WHERE name = 'count';
         UPDATE journal_value SET type = 'text', value = 'x' WHERE name = 'count'",
    ] {
        let scratch = Scratch::new("check_data");
        {
            let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
            let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
            driver::fire_next(&mut store, &net, &effects_description(), id).unwrap();
            store.lease(first(id, 0), 0, 0).unwrap();
            let result = Answer::Result {
                attempt: 1,
                time: 3,
                values: result_values(id),
            };
            store
                .answer(&net, &effects_schema(), first(id, 0), result)
                .unwrap();
            store
                .answer(&net, &effects_schema(), first(id, 1), Answer::Timer)
                .unwrap();
            driver::check(&mut store, &net, &effects_description(), id).unwrap();
        }
        let raw = rusqlite::Connection::open(scratch.db()).unwrap();
        raw.execute_batch(corruption).unwrap();
        drop(raw);
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        assert!(
            matches!(
                driver::check(&mut store, &net, &effects_description(), 1),
                Err(StoreError::Corrupt(_))
            ),
            "{corruption}"
        );
    }
}

// The stored values are checked when they are written and read: a value whose type column does not fit is refused by
// the CHECK constraints of the tables, and a value that no journal record wrote is reported as corrupt.
#[test]
fn corrupt_values_are_refused_or_reported() {
    let scratch = Scratch::new("corrupt_values");
    let net = effects_net();
    {
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let id = store.create(&net, &[1, 0, 0, 0, 0, 0, 0, 0, 0], 0).unwrap();
        driver::fire_next(&mut store, &net, &effects_description(), id).unwrap();
    }
    let raw = rusqlite::Connection::open(scratch.db()).unwrap();
    for refused in [
        "UPDATE variable SET value = 'x' WHERE name = 'count'",
        "UPDATE variable SET type = 'bool', value = 2 WHERE name = 'count'",
        "UPDATE variable SET type = 'real' WHERE name = 'count'",
        "UPDATE journal_value SET value = x'00' WHERE name = 'request'",
        "UPDATE outbox_variable SET type = NULL WHERE name = 'count'",
        "UPDATE outbox_variable SET type = 'int', value = 1 WHERE name = 'ok'",
    ] {
        assert!(raw.execute_batch(refused).is_err(), "{refused}");
    }
    // Behind the store's back, without the foreign keys that would refuse it.
    raw.execute_batch(
        "PRAGMA foreign_keys = OFF;
         DELETE FROM journal_value WHERE seq = 1 AND name = 'count';
         INSERT INTO journal_value (instance, seq, name, type, value) VALUES (1, 7, 'count', 'int', 1)",
    )
    .unwrap();
    drop(raw);
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    assert!(matches!(store.journal(1), Err(StoreError::Corrupt(_))));
}
