//! Tests of the step of a firing worker: reading an instance, preparing its firing, and what it finds in a complete
//! instance.

mod common;

use common::*;
use statur_shell::machine::{Last, Plan};
use statur_shell::read;
use statur_store::{InstanceId, ModelStore, Store};

/// An instance of [`waiting`] after transitions 0 and 1: no token, the effect entry open.
fn waiting_without_tokens() -> (ModelStore, InstanceId) {
    let net = waiting();
    let description = waiting_description();
    let mut store = ModelStore::new();
    let id = store.create(&net, &waiting_counts(), 0).unwrap();
    for _ in 0..2 {
        let p = read::prepare(&mut store, &net, &description, id, Last::Unknown, None).unwrap();
        let Plan::Fire(fire) = p.plan else {
            panic!("{p:?}")
        };
        assert!(
            !store
                .fire(&net, &description.schema, id, &fire)
                .unwrap()
                .completed
        );
    }
    assert!(
        Store::load(&mut store, &net, id)
            .unwrap()
            .marking
            .token_slice()
            .is_empty()
    );
    (store, id)
}

// FIRE-008: an instance without tokens but with an open entry has nothing to fire and is not complete; the firing
// after the answer completes it in the store, and the worker then finds it complete. Tokens left in a dead marking
// keep an instance from completing.
#[test]
fn a_complete_instance_has_nothing_to_fire() {
    let net = waiting();
    let description = waiting_description();
    let (mut store, id) = waiting_without_tokens();
    let p = read::prepare(&mut store, &net, &description, id, Last::Unknown, None).unwrap();
    assert_eq!((p.version, p.last, p.plan), (2, Some(1), Plan::Idle));

    answer_in(&mut store, &net, waiting_entry(id));
    let p = read::prepare(
        &mut store,
        &net,
        &description,
        id,
        Last::Known(Some(1)),
        None,
    )
    .unwrap();
    let Plan::Fire(fire) = p.plan else {
        panic!("{p:?}")
    };
    assert_eq!(fire.transition, 2);
    assert!(
        store
            .fire(&net, &description.schema, id, &fire)
            .unwrap()
            .completed
    );
    let p = read::prepare(&mut store, &net, &description, id, Last::Unknown, None).unwrap();
    assert_eq!((p.version, p.plan), (5, Plan::Complete));
    assert!(
        read::scan(&mut store, &net, &description, true)
            .unwrap()
            .ready
            .is_empty()
    );

    let net = countdown();
    let mut store = ModelStore::new();
    let id = store.create(&net, &[0, 1], 0).unwrap();
    let p = read::prepare(
        &mut store,
        &net,
        &Default::default(),
        id,
        Last::Unknown,
        None,
    )
    .unwrap();
    assert_eq!(p.plan, Plan::Idle);
    assert!(!store.load(&net, id).unwrap().completed);
}

// FIRE-008: an instance that its creation completed is complete for the worker that reads it; the scans pass it by.
#[test]
fn an_instance_complete_from_its_creation_is_reported_by_its_read() {
    let net = waiting();
    let mut store = ModelStore::new();
    let id = store.create(&net, &[0, 0, 0, 0], 0).unwrap();
    let p = read::prepare(
        &mut store,
        &net,
        &waiting_description(),
        id,
        Last::Unknown,
        None,
    )
    .unwrap();
    assert_eq!((p.version, p.last, p.plan), (1, None, Plan::Complete));
    assert!(
        read::scan(&mut store, &net, &waiting_description(), true)
            .unwrap()
            .ready
            .is_empty()
    );
}
