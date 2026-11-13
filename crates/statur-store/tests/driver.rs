//! The driver runs the example net durably, and the store keeps one writer, checks versions and ranges.

mod common;

use common::Scratch;
use statur_core::example;
use statur_core::net::{Binding, JournalEntry, Token};
use statur_store::driver;
use statur_store::{ModelStore, Profile, SqliteStore, Store, StoreError};

const SPLIT: usize = 0;
const WORK: usize = 1;
const JOIN: usize = 4;

fn entry(transition: usize, consumed: Vec<Vec<u64>>) -> JournalEntry {
    JournalEntry::Fire {
        transition,
        binding: Binding { consumed },
    }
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
        let end = driver::run(&mut store, &net, id, |c| versions.push(c.version)).unwrap();
        assert_eq!(end, 3);
        id
    };
    assert_eq!(versions, vec![1, 2, 3]);

    let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
    let instance = driver::check(&mut store, &net, id).unwrap();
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
    assert_eq!(driver::fire_next(&mut store, &net, id).unwrap(), None);

    let mut model = ModelStore::new();
    let mid = model.create(&net, &example::initial_counts(), 0).unwrap();
    driver::run(&mut model, &net, mid, |_| {}).unwrap();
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
                driver::fire_next(&mut store, &net, id).unwrap();
            }
        }
    }
    let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let mut commits = 0;
    let ids = driver::recover(&mut store, &net, |_, _| commits += 1).unwrap();
    assert_eq!(ids, vec![1, 2, 3, 4]);
    assert_eq!(commits, 3 + 2 + 1);
    let first = store.journal(1).unwrap();
    for id in ids {
        assert_eq!(driver::check(&mut store, &net, id).unwrap().version, 3);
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
        .fire(&net, id, seen.version, SPLIT, b.clone())
        .unwrap();
    let before = store.load(&net, id).unwrap();
    match store.fire(&net, id, seen.version, SPLIT, b) {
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
        store.fire(&net, id, 0, SPLIT, b),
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
