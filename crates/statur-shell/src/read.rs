//! What a firing worker reads: an instance, to prepare its next firing, and the scans of the instances and of the
//! outbox. The reads go through a [`View`] of committed state, a reading connection of the embedded store or, in
//! tests, the model store.

use crate::choice::{self, Refused};
use crate::machine::{Last, Plan, Prepared, Scan};
use statur_core::net::Net;
use statur_store::driver::Description;
use statur_store::{
    Instance, InstanceId, ModelStore, OutboxEntry, Reader, Record, Store, StoreError,
};

/// Reads of committed state, each in a read transaction of its own.
pub trait View {
    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError>;
    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError>;
    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError>;
    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError>;
    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError>;
}

impl View for Reader {
    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        Reader::instances(self)
    }
    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        Reader::load(self, net, id)
    }
    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        Reader::journal(self, id)
    }
    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        Reader::outbox(self, id)
    }
    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        Reader::open_entries(self)
    }
}

impl View for ModelStore {
    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        Store::instances(self)
    }
    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        Store::load(self, net, id)
    }
    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        Store::journal(self, id)
    }
    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        Store::outbox(self, id)
    }
    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        Store::open_entries(self)
    }
}

/// The step of a firing worker for `Command::Read`: reads instance `id` and prepares its next firing. If the
/// transition that fired last is not known (`Last::Unknown`, after a start), it is taken from the journal.
///
/// The store completes an instance in the transaction that leaves it complete (FIRE-008), so a complete instance has
/// nothing to fire. Its plan is `Plan::Complete` only if its creation completed it (its journal holds only the
/// completion record): the creation reported no completion, and nothing but the creation wakes such an instance.
/// Otherwise the firing that completed it has reported it, and the plan is `Plan::Idle`.
pub fn prepare<V: View + ?Sized>(
    view: &mut V,
    net: &Net,
    description: &Description,
    id: InstanceId,
    last: Last,
    refused: Option<&Refused>,
) -> Result<Prepared, StoreError> {
    let instance = view.load(net, id)?;
    if instance.completed {
        return Ok(Prepared {
            version: instance.version,
            last: None,
            plan: if instance.version == 1 {
                Plan::Complete
            } else {
                Plan::Idle
            },
        });
    }
    let last = match last {
        Last::Known(t) => t,
        Last::Unknown => choice::last_fired(&view.journal(id)?),
    };
    let plan = match choice::prepare(net, description, &instance, last, refused) {
        Some(fire) => Plan::Fire(fire),
        None => Plan::Idle,
    };
    Ok(Prepared {
        version: instance.version,
        last,
        plan,
    })
}

/// The scan of the instances (ADR 0004, CONC-009): the instances that have an enabled transition, in id order; a
/// complete instance has none (FIRE-008). With `outbox`, also the open outbox entries of all instances (the outbox scan
/// at start, FIRE-006).
pub fn scan<V: View + ?Sized>(view: &mut V, net: &Net, outbox: bool) -> Result<Scan, StoreError> {
    let mut ready = Vec::new();
    for id in view.instances()? {
        let instance = view.load(net, id)?;
        if !instance.completed && choice::choose(net, &instance.marking, None, |_| false).is_some()
        {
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
