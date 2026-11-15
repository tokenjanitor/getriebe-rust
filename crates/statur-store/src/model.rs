//! The model store: process instances in memory, the oracle of the differential and crash tests.
//!
//! It shares nothing with the SQLite store but the net core and the store interface: no SQL, no encoding, no
//! transactions. It runs on the reference stepper (`exec`), which the SQLite store does not use: every instance is a
//! state of the stepper, and every write that changes an instance is a step of it: a creation, a firing with the writes
//! and effect specs of the caller, or an answer. What the model store adds is its own reading of the rest of the store
//! contract: instance ids, versions and their check, leases and attempts, the journal, the inbox tokens' entries and
//! the outbox scan. A write checks everything first and then replaces entries of its maps, or changes nothing, which
//! makes atomicity and the version check evident.
//!
//! The store does not know guards and data functions; it passes the stepper a description with its schema only, so
//! that a transition counts as enabled for the completion (FIRE-008) when the net enables it. The stepper agrees with
//! that unless a transition without input arcs has a guard that does not hold or a data function that fails.

use crate::data::{Data, DataSchema};
use crate::driver::Description;
use crate::exec::{self, Kind, Reply, State};
use crate::store::{
    Accepted, Answer, Attempt, Commit, Effect, EntryKind, EntryState, FireArgs, Instance,
    InstanceId, MAX_STORED, OutboxEntry, OutboxId, Record, Store, StoreError,
};
use statur_core::net::{Id, Marking, Net, Timestamp};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct ModelStore {
    instances: BTreeMap<InstanceId, InstanceState>,
    /// The current attempt of every effect entry that has had a lease, with the expiry of that lease (STORE-009).
    leases: BTreeMap<OutboxId, (Attempt, Timestamp)>,
    /// The id of the next instance; ids are never reused.
    next_instance: InstanceId,
}

impl Default for ModelStore {
    fn default() -> ModelStore {
        ModelStore {
            instances: BTreeMap::new(),
            leases: BTreeMap::new(),
            next_instance: 1,
        }
    }
}

#[derive(Clone, Debug)]
struct InstanceState {
    /// The state of the stepper; its position is the version.
    state: State,
    counts: Vec<usize>,
    journal: Vec<Record>,
    /// The entry each live inbox token answers.
    answers: BTreeMap<Id, OutboxId>,
}

/// The description a store can give the stepper: the schema of the instance data, no guards, no data functions and
/// no effect specs (a firing names those itself).
fn schema_only(schema: &DataSchema) -> Description {
    Description {
        schema: schema.clone(),
        transitions: Vec::new(),
    }
}

impl ModelStore {
    pub fn new() -> ModelStore {
        ModelStore::default()
    }

    fn instance(&self, id: InstanceId) -> Result<&InstanceState, StoreError> {
        self.instances.get(&id).ok_or(StoreError::NoInstance(id))
    }

    /// The stepper's entry `id`, or `NoEntry`.
    fn entry(&self, id: OutboxId) -> Result<&exec::Entry, StoreError> {
        self.instances
            .get(&id.instance)
            .and_then(|e| e.state.entries.get(&id))
            .ok_or(StoreError::NoEntry(id))
    }

    /// The current attempt of effect entry `id` and the expiry of its lease; attempt 0 without one.
    fn lease_of(&self, id: OutboxId) -> (Attempt, Option<Timestamp>) {
        match self.leases.get(&id) {
            Some(&(attempt, expiry)) => (attempt, Some(expiry)),
            None => (0, None),
        }
    }

    /// The outbox entry `id`, as the store interface shows it: the stepper's entry with its lease.
    fn outbox_entry(&self, id: OutboxId, entry: &exec::Entry) -> OutboxEntry {
        let kind = match &entry.kind {
            Kind::Timer { place, deadline } => EntryKind::Timer {
                place: *place,
                deadline: *deadline,
            },
            Kind::Effect(e) => {
                let (attempt, expiry) = self.lease_of(id);
                EntryKind::Effect(Effect {
                    handler: e.handler.clone(),
                    result_place: e.result_place,
                    failure_place: e.failure_place,
                    attempt_limit: e.attempt_limit,
                    lease_duration: e.lease_duration,
                    attempt,
                    expiry,
                    inputs: e.inputs.clone(),
                    results: e.results.clone(),
                })
            }
        };
        OutboxEntry {
            id,
            state: entry.state,
            kind,
        }
    }
}

impl InstanceState {
    /// Checks that `net` fits the instance: it has the place count of its initial counts.
    fn check_net(&self, net: &Net) -> Result<(), StoreError> {
        if self.counts.len() != net.places() {
            return Err(StoreError::WrongNet);
        }
        Ok(())
    }

    fn marking(&self, net: &Net) -> Result<Marking, StoreError> {
        self.check_net(net)?;
        self.state
            .marking(net)
            .map_err(|_| StoreError::Corrupt("malformed marking".to_string()))
    }
}

/// Checks that `v` (a version, a duration or a timestamp) fits the range of the embedded store, so that both stores
/// accept the same inputs.
fn storable(v: u64) -> Result<u64, StoreError> {
    if v > MAX_STORED {
        Err(StoreError::OutOfRange)
    } else {
        Ok(v)
    }
}

impl Store for ModelStore {
    fn create(
        &mut self,
        net: &Net,
        counts: &[usize],
        start: Timestamp,
    ) -> Result<InstanceId, StoreError> {
        let id = self.next_instance;
        // FIRE-008, STORE-011: an instance that starts complete is completed by its creation.
        let state = State::create(
            net,
            &Description::default(),
            id,
            counts,
            start,
            &Data::new(),
        )?;
        let journal = if state.complete {
            vec![Record::Complete]
        } else {
            Vec::new()
        };
        self.next_instance += 1;
        self.instances.insert(
            id,
            InstanceState {
                state,
                counts: counts.to_vec(),
                journal,
                answers: BTreeMap::new(),
            },
        );
        Ok(id)
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        Ok(self.instances.keys().copied().collect())
    }

    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        let e = self.instance(id)?;
        Ok(Instance {
            id,
            version: e.state.position,
            counts: e.counts.clone(),
            marking: e.marking(net)?,
            answers: e.answers.iter().map(|(&k, &a)| (k, a)).collect(),
            data: e.state.data.clone(),
            completed: e.state.complete,
        })
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        Ok(self.instance(id)?.journal.clone())
    }

    fn fire(
        &mut self,
        net: &Net,
        schema: &DataSchema,
        id: InstanceId,
        fire: &FireArgs,
    ) -> Result<Commit, StoreError> {
        let e = self.instance(id)?;
        if e.state.complete {
            return Err(StoreError::Completed(id));
        }
        if e.state.position != fire.version {
            return Err(StoreError::Stale {
                expected: fire.version,
                actual: e.state.position,
            });
        }
        e.check_net(net)?;
        let mut state = e.state.clone();
        let fired = state.fire(
            net,
            &schema_only(schema),
            fire.transition,
            fire.binding.clone(),
            &fire.effects,
            &fire.writes,
        )?;
        let entries = fired
            .entries
            .iter()
            .map(|eid| self.outbox_entry(*eid, &state.entries[eid]))
            .collect();
        let e = self
            .instances
            .get_mut(&id)
            .ok_or(StoreError::NoInstance(id))?;
        for k in fire.binding.consumed.iter().flatten() {
            e.answers.remove(k);
        }
        e.journal.push(Record::Fire {
            transition: fire.transition,
            binding: fire.binding.clone(),
            writes: fired.writes,
        });
        if fired.completed {
            e.journal.push(Record::Complete);
        }
        e.state = state;
        Ok(Commit {
            version: fired.position,
            firing: fired.firing,
            entries,
            completed: fired.completed,
        })
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        storable(now)?;
        let current = self.entry(entry)?;
        let Kind::Effect(effect) = &current.kind else {
            return Err(StoreError::WrongKind(entry));
        };
        let (actual, _) = self.lease_of(entry);
        match current.state {
            EntryState::Closed(_) => return Err(StoreError::EntryClosed(entry)),
            EntryState::Open if actual != attempt => {
                return Err(StoreError::StaleAttempt {
                    expected: attempt,
                    actual,
                });
            }
            EntryState::Open if actual == effect.attempt_limit => {
                return Err(StoreError::AttemptLimit(entry));
            }
            EntryState::Open => {}
        }
        let expiry = storable(
            now.checked_add(effect.lease_duration)
                .ok_or(StoreError::OutOfRange)?,
        )?;
        self.leases.insert(entry, (actual + 1, expiry));
        let current = self.entry(entry)?;
        Ok(self.outbox_entry(entry, current))
    }

    fn answer(
        &mut self,
        net: &Net,
        schema: &DataSchema,
        entry: OutboxId,
        answer: Answer,
    ) -> Result<Accepted, StoreError> {
        let (attempt, reply) = match answer {
            Answer::Result {
                attempt,
                time,
                values,
            } => (Some(attempt), Reply::Result { time, values }),
            Answer::Failure { attempt, time } => (Some(attempt), Reply::Failure { time }),
            Answer::Timer => (None, Reply::Timer),
        };
        if let Some(time) = reply.time() {
            storable(time)?;
        }
        let e = self
            .instances
            .get(&entry.instance)
            .ok_or(StoreError::NoEntry(entry))?;
        let current = e.state.answerable(entry, &reply)?;
        // STORE-010, CONC-008: a result for the current attempt, a failure for the last one.
        if let (Kind::Effect(effect), Some(attempt)) = (&current.kind, attempt) {
            let (actual, _) = self.lease_of(entry);
            if actual == 0 {
                return Err(StoreError::NoAttempt(entry));
            }
            if actual != attempt {
                return Err(StoreError::StaleAttempt {
                    expected: attempt,
                    actual,
                });
            }
            if matches!(reply, Reply::Failure { .. }) && attempt != effect.attempt_limit {
                return Err(StoreError::AttemptLimit(entry));
            }
        }
        e.check_net(net)?;
        let mut state = e.state.clone();
        let answered = state.answer(net, &schema_only(schema), entry, &reply)?;
        let e = self
            .instances
            .get_mut(&entry.instance)
            .ok_or(StoreError::NoEntry(entry))?;
        e.answers.insert(answered.token.id, entry);
        e.journal.push(Record::Inbox {
            place: answered.place,
            time: answered.time,
            answers: entry,
            values: answered.values,
        });
        e.state = state;
        Ok(Accepted {
            version: answered.position,
            token: answered.token,
        })
    }

    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        let e = self.instance(id)?;
        Ok(e.state
            .entries
            .iter()
            .map(|(eid, entry)| self.outbox_entry(*eid, entry))
            .collect())
    }

    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        Ok(self
            .instances
            .values()
            .flat_map(|e| e.state.entries.iter())
            .filter(|(_, entry)| entry.state == EntryState::Open)
            .map(|(eid, entry)| self.outbox_entry(*eid, entry))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Writes;
    use statur_core::example;
    use statur_core::net::Token;

    // The model store applies the range limit of the SQLite store: no id above `MAX_STORED`.
    #[test]
    fn ids_above_the_stored_range_are_rejected() {
        let net = example::net();
        let mut store = ModelStore::new();
        let id = store.create(&net, &example::initial_counts(), 0).unwrap();
        let e = &mut store.instances.get_mut(&id).unwrap().state;
        e.tokens = vec![Token {
            id: MAX_STORED - 1,
            place: example::START,
            time: 0,
        }];
        e.next = MAX_STORED;
        let m = store.load(&net, id).unwrap().marking;
        let fire = FireArgs {
            version: 0,
            transition: 0,
            binding: m.lowest_binding(&net, 0).unwrap(),
            effects: vec![],
            writes: Writes::new(),
        };
        assert!(matches!(
            store.fire(&net, &DataSchema::default(), id, &fire),
            Err(StoreError::OutOfRange)
        ));
        assert_eq!(store.load(&net, id).unwrap().version, 0);
    }
}
