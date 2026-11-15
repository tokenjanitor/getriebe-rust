//! The model store: process instances in memory, the oracle of the differential and crash tests.
//!
//! It shares nothing with the SQLite store but the net core and the store interface: no SQL, no encoding, no
//! transactions. It runs on the reference stepper (`exec`), which the SQLite store does not use: every instance is a
//! state of the stepper, and every write that changes an instance is a step of it: a creation with its start data, a
//! firing with the writes and effect specs of the caller, an answer, or a message. The stepper gets the net, the full
//! description and the inbox kinds of the instance's process version, so it decides completion with the guards and data
//! functions and without the message places (EXEC-003, EXEC-007). What the model store adds is its own reading of the
//! rest of the store contract: deployments and process versions, instance ids, versions and their check, leases and
//! attempts, the journal, the entries and messages of the inbox tokens, and the outbox scan. A write checks everything
//! first and then replaces entries of its maps, or changes nothing, which makes atomicity and the version check
//! evident.

use crate::data::Data;
use crate::deploy::{
    Bundle, Deployed, Deployment, DeploymentId, ProcessId, ProcessVersion, Source,
};
use crate::exec::{self, Kind, Reply, State};
use crate::store::{
    Accepted, Answer, Attempt, Commit, Effect, EntryKind, EntryState, FireArgs, Instance,
    InstanceId, MAX_STORED, Message, OutboxEntry, OutboxId, Record, Store, StoreError,
};
use statur_core::net::{Id, Marking, Timestamp};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct ModelStore {
    /// The sources of every deployment, in path order.
    deployments: BTreeMap<DeploymentId, Vec<Source>>,
    /// Every process version; ids are issued in increasing order from 1 and never reused.
    processes: BTreeMap<ProcessId, Arc<Deployed>>,
    instances: BTreeMap<InstanceId, InstanceState>,
    /// The current attempt of every effect entry that has had a lease, with the expiry of that lease (STORE-009).
    leases: BTreeMap<OutboxId, (Attempt, Timestamp)>,
    /// The id of the next instance; ids are never reused.
    next_instance: InstanceId,
}

impl Default for ModelStore {
    fn default() -> ModelStore {
        ModelStore {
            deployments: BTreeMap::new(),
            processes: BTreeMap::new(),
            instances: BTreeMap::new(),
            leases: BTreeMap::new(),
            next_instance: 1,
        }
    }
}

#[derive(Clone, Debug)]
struct InstanceState {
    /// The process version of the instance.
    process: Arc<Deployed>,
    /// The state of the stepper; its position is the version.
    state: State,
    /// The start data.
    start: Data,
    journal: Vec<Record>,
    /// The entry each live inbox token answers.
    answers: BTreeMap<Id, OutboxId>,
    /// The message id of each live message token.
    messages: BTreeMap<Id, String>,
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
    fn marking(&self) -> Result<Marking, StoreError> {
        self.state
            .marking(&self.process.net)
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
    fn deploy(&mut self, bundle: &Bundle) -> Result<Deployment, StoreError> {
        bundle.validate().map_err(StoreError::Bundle)?;
        let id = storable(self.deployments.len() as u64 + 1)?;
        let mut versions = Vec::with_capacity(bundle.processes.len());
        let mut added = BTreeMap::new();
        for (i, process) in bundle.processes.iter().enumerate() {
            let pid = storable(self.processes.len() as u64 + 1 + i as u64)?;
            let latest = self
                .processes
                .values()
                .filter(|d| d.version.name == process.name)
                .map(|d| d.version.version)
                .max()
                .unwrap_or(0);
            let version = ProcessVersion {
                id: pid,
                name: process.name.clone(),
                version: storable(latest + 1)?,
                deployment: id,
            };
            added.insert(
                pid,
                Arc::new(Deployed::new(version.clone(), process.clone())?),
            );
            versions.push(version);
        }
        let mut sources = bundle.sources.clone();
        sources.sort_by(|a, b| a.path.cmp(&b.path));
        self.deployments.insert(id, sources);
        self.processes.extend(added);
        Ok(Deployment {
            id,
            processes: versions,
        })
    }

    fn processes(&mut self) -> Result<Vec<ProcessVersion>, StoreError> {
        Ok(self.processes.values().map(|d| d.version.clone()).collect())
    }

    fn process(&mut self, id: ProcessId) -> Result<Arc<Deployed>, StoreError> {
        self.processes
            .get(&id)
            .cloned()
            .ok_or(StoreError::NoProcess(id))
    }

    fn sources(&mut self, id: DeploymentId) -> Result<Vec<Source>, StoreError> {
        self.deployments
            .get(&id)
            .cloned()
            .ok_or(StoreError::NoDeployment(id))
    }

    fn create(
        &mut self,
        process: ProcessId,
        start: Timestamp,
        data: &Data,
    ) -> Result<InstanceId, StoreError> {
        let deployed = self.process(process)?;
        let id = self.next_instance;
        // FIRE-008, STORE-011: an instance that starts complete is completed by its creation.
        let state = State::create(
            &deployed.net,
            deployed.description(),
            &deployed.process.inbox,
            id,
            &deployed.process.counts,
            start,
            data,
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
                process: deployed,
                start: state.data.clone(),
                state,
                journal,
                answers: BTreeMap::new(),
                messages: BTreeMap::new(),
            },
        );
        Ok(id)
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        Ok(self.instances.keys().copied().collect())
    }

    fn load(&mut self, id: InstanceId) -> Result<Instance, StoreError> {
        let e = self.instance(id)?;
        Ok(Instance {
            id,
            process: e.process.version.id,
            version: e.state.position,
            counts: e.process.process.counts.clone(),
            start: e.start.clone(),
            marking: e.marking()?,
            answers: e.answers.iter().map(|(&k, &a)| (k, a)).collect(),
            messages: e.messages.iter().map(|(&k, m)| (k, m.clone())).collect(),
            data: e.state.data.clone(),
            completed: e.state.complete,
        })
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        Ok(self.instance(id)?.journal.clone())
    }

    fn fire(&mut self, id: InstanceId, fire: &FireArgs) -> Result<Commit, StoreError> {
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
        let mut state = e.state.clone();
        let fired = state.fire(
            &e.process.net,
            e.process.description(),
            &e.process.process.inbox,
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
        // The consumed tokens and those of the reset places (NET-010) are gone.
        for k in fire
            .binding
            .consumed
            .iter()
            .flatten()
            .chain(fired.firing.withdrawn.iter().map(|k| &k.id))
        {
            e.answers.remove(k);
            e.messages.remove(k);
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
            withdrawn: fired.withdrawn,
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

    fn answer(&mut self, entry: OutboxId, answer: Answer) -> Result<Accepted, StoreError> {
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
        let mut state = e.state.clone();
        let answered = state.answer(&e.process.net, e.process.description(), entry, &reply)?;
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

    fn message(&mut self, id: InstanceId, message: &Message) -> Result<Accepted, StoreError> {
        storable(message.time)?;
        let e = self.instance(id)?;
        let mut state = e.state.clone();
        let messaged = state.message(
            &e.process.net,
            e.process.description(),
            &e.process.process.inbox,
            message,
        )?;
        let e = self
            .instances
            .get_mut(&id)
            .ok_or(StoreError::NoInstance(id))?;
        e.messages.insert(messaged.token.id, message.id.clone());
        e.journal.push(Record::Message {
            place: messaged.place,
            time: message.time,
            name: message.name.clone(),
            message: message.id.clone(),
            values: messaged.values,
        });
        e.state = state;
        Ok(Accepted {
            version: messaged.position,
            token: messaged.token,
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
    use crate::deploy::Process;
    use crate::driver::Description;
    use statur_core::example;
    use statur_core::net::Token;

    // The model store applies the range limit of the SQLite store: no id above `MAX_STORED`.
    #[test]
    fn ids_above_the_stored_range_are_rejected() {
        let net = example::net();
        let mut store = ModelStore::new();
        let process = Process::from_net(
            "example",
            &net,
            &example::initial_counts(),
            Description::default(),
        );
        let deployment = store.deploy(&Bundle::of(vec![process])).unwrap();
        let id = store
            .create(deployment.processes[0].id, 0, &Data::new())
            .unwrap();
        let e = &mut store.instances.get_mut(&id).unwrap().state;
        e.tokens = vec![Token {
            id: MAX_STORED - 1,
            place: example::START,
            time: 0,
        }];
        e.next = MAX_STORED;
        let m = store.load(id).unwrap().marking;
        let fire = FireArgs {
            version: 0,
            transition: 0,
            binding: m.lowest_binding(&net, 0).unwrap(),
            effects: vec![],
            writes: Writes::new(),
        };
        assert!(matches!(store.fire(id, &fire), Err(StoreError::OutOfRange)));
        assert_eq!(store.load(id).unwrap().version, 0);
    }
}
