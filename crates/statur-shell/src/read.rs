//! What a firing worker reads: an instance, to prepare its next firing, and the scans of the instances and of the
//! outbox; and the query of the stuck instances. The reads go through a [`View`] of committed state, a reading
//! connection of the embedded store or, in tests, the model store.
//!
//! Every instance runs on the net and the description of its own process version (TRANS-002, STORE-013), so a read
//! takes the version the instance names from the view. A stored version never changes, and a reading connection keeps
//! the versions it has read, so the lookup costs one query per version and connection.

use crate::choice::{self, Refused};
use crate::machine::{Last, Plan, Prepared, Scan};
use statur_store::{
    Deployed, InboxKind, Instance, InstanceId, ModelStore, OutboxEntry, OutboxId, ProcessId,
    Reader, Record, Store, StoreError,
};
use std::sync::Arc;

/// Reads of committed state, each in a read transaction of its own.
pub trait View {
    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError>;
    fn load(&mut self, id: InstanceId) -> Result<Instance, StoreError>;
    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError>;
    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError>;
    fn process(&mut self, id: ProcessId) -> Result<Arc<Deployed>, StoreError>;
}

impl View for Reader {
    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        Reader::instances(self)
    }
    fn load(&mut self, id: InstanceId) -> Result<Instance, StoreError> {
        Reader::load(self, id)
    }
    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        Reader::journal(self, id)
    }
    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        Reader::open_entries(self)
    }
    fn process(&mut self, id: ProcessId) -> Result<Arc<Deployed>, StoreError> {
        Reader::process(self, id)
    }
}

impl View for ModelStore {
    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        Store::instances(self)
    }
    fn load(&mut self, id: InstanceId) -> Result<Instance, StoreError> {
        Store::load(self, id)
    }
    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        Store::journal(self, id)
    }
    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        Store::open_entries(self)
    }
    fn process(&mut self, id: ProcessId) -> Result<Arc<Deployed>, StoreError> {
        Store::process(self, id)
    }
}

/// The step of a firing worker for `Command::Read`: reads instance `id` and prepares its next firing on the net and
/// the description of its process version. If the transition that fired last is not known (`Last::Unknown`, after a
/// start), it is taken from the journal.
///
/// The store completes an instance in the transaction that leaves it complete (FIRE-008), so a complete instance has
/// nothing to fire; its plan is `Plan::Complete`.
pub fn prepare<V: View + ?Sized>(
    view: &mut V,
    id: InstanceId,
    last: Last,
    refused: Option<&Refused>,
) -> Result<Prepared, StoreError> {
    let instance = view.load(id)?;
    if instance.completed {
        return Ok(Prepared {
            version: instance.version,
            last: None,
            plan: Plan::Complete,
            failed: Vec::new(),
        });
    }
    let last = match last {
        Last::Known(t) => t,
        Last::Unknown => choice::last_fired(&view.journal(id)?),
    };
    let deployed = view.process(instance.process)?;
    let choice = choice::prepare(
        &deployed.net,
        deployed.description(),
        &instance,
        last,
        refused,
    );
    let plan = match choice.fire {
        Some(fire) => Plan::Fire(fire),
        None => Plan::Idle,
    };
    Ok(Prepared {
        version: instance.version,
        last,
        plan,
        failed: choice.failed,
    })
}

/// The scan of the instances of every process version (ADR 0004, CONC-009): the instances that may have a firing, in
/// id order: a transition enabled in the net of its version whose guard holds or cannot be evaluated
/// (`choice::may_fire`); a complete instance has none (FIRE-008). With `outbox`, also the open outbox entries of all
/// instances (the outbox scan at start, FIRE-006).
pub fn scan<V: View + ?Sized>(view: &mut V, outbox: bool) -> Result<Scan, StoreError> {
    let mut ready = Vec::new();
    for id in view.instances()? {
        let instance = view.load(id)?;
        if instance.completed {
            continue;
        }
        let deployed = view.process(instance.process)?;
        if choice::may_fire(&deployed.net, deployed.description(), &instance) {
            ready.push(id);
        }
    }
    let entries = if outbox {
        view.open_entries()?
    } else {
        Vec::new()
    };
    Ok(Scan { ready, entries })
}

/// A failure token in an instance (TRANS-010): the effect of a task has failed after its last attempt, and the token
/// lies in the failure place of the task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stuck {
    pub instance: InstanceId,
    /// The process version of the instance.
    pub process: ProcessId,
    /// The node of the model that the failure place belongs to: the task (TRANS-001).
    pub task: String,
    /// The failure place in the net of the version.
    pub place: usize,
    /// The id of the effect whose failure the token reports (FIRE-009).
    pub effect: OutboxId,
}

/// The query of the stuck instances (TRANS-010): every failure token of an instance that is not complete, in the
/// order of instance and token id. A failure token that no catcher takes stays in its place, and the instance does not
/// complete; one that a catcher takes (TRANS-021) is listed until the catcher fires, so after the engine is idle only
/// the tokens without a catcher, or whose catcher cannot fire, are left.
pub fn stuck<V: View + ?Sized>(view: &mut V) -> Result<Vec<Stuck>, StoreError> {
    let mut out = Vec::new();
    for id in view.instances()? {
        let instance = view.load(id)?;
        if instance.completed {
            continue;
        }
        let deployed = view.process(instance.process)?;
        let process = &deployed.process;
        for token in instance.marking.token_slice() {
            if process.inbox.get(&token.place) != Some(&InboxKind::Failure) {
                continue;
            }
            let effect = instance
                .answers
                .iter()
                .find(|(t, _)| *t == token.id)
                .map(|&(_, entry)| entry)
                .ok_or_else(|| {
                    StoreError::Corrupt(format!(
                        "the failure token {} of instance {id} answers no outbox entry",
                        token.id
                    ))
                })?;
            out.push(Stuck {
                instance: id,
                process: instance.process,
                task: process.places[token.place].node.clone(),
                place: token.place,
                effect,
            });
        }
    }
    Ok(out)
}
