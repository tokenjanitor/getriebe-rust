//! Tests of the step of a firing worker: reading an instance, preparing its firing and the check of completion.

mod common;

use common::*;
use statur_core::net::Net;
use statur_shell::machine::{Last, Plan};
use statur_shell::read::{self, View};
use statur_store::{Instance, InstanceId, ModelStore, OutboxEntry, Record, Store, StoreError};

/// A view of a model store that writes the result of an effect into it right before the first read of the outbox, as
/// an answer committed between two reads of a worker would.
struct AnswerBetween {
    store: ModelStore,
    net: Net,
    pending: Option<statur_store::OutboxId>,
}

impl View for AnswerBetween {
    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        Store::instances(&mut self.store)
    }
    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        Store::load(&mut self.store, net, id)
    }
    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        Store::journal(&mut self.store, id)
    }
    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        if let Some(entry) = self.pending.take() {
            answer_in(&mut self.store, &self.net, entry);
        }
        Store::outbox(&mut self.store, id)
    }
    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        Store::open_entries(&mut self.store)
    }
}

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
        store.fire(&net, &description.schema, id, &fire).unwrap();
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

// FIRE-008: an instance is complete when no token is left and no outbox entry is open, not before.
#[test]
fn complete_needs_no_token_and_no_open_entry() {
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
    store.fire(&net, &description.schema, id, &fire).unwrap();
    let p = read::prepare(&mut store, &net, &description, id, Last::Unknown, None).unwrap();
    assert_eq!((p.version, p.last, p.plan), (4, Some(2), Plan::Complete));

    // Tokens left in a dead marking: not complete.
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
}

// FIRE-008: an answer committed between the worker's read of the instance and its read of the outbox closes the last
// open entry and writes a token; the worker does not report the instance complete.
#[test]
fn an_answer_between_the_reads_keeps_the_instance_open() {
    let (store, id) = waiting_without_tokens();
    let mut view = AnswerBetween {
        store,
        net: waiting(),
        pending: Some(waiting_entry(id)),
    };
    let net = waiting();
    let p = read::prepare(
        &mut view,
        &net,
        &waiting_description(),
        id,
        Last::Unknown,
        None,
    )
    .unwrap();
    assert_eq!(p.plan, Plan::Idle);
    assert!(view.pending.is_none(), "the answer was written in between");
    let p = read::prepare(
        &mut view,
        &net,
        &waiting_description(),
        id,
        Last::Unknown,
        None,
    )
    .unwrap();
    assert!(matches!(p.plan, Plan::Fire(f) if f.transition == 2));
}
