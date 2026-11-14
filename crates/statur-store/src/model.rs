//! The model store: process instances in memory, the oracle of the differential and crash tests.
//!
//! It shares nothing with the SQLite store but the net core and the store interface: no SQL, no encoding, no
//! transactions, and its own reading of the rules for outbox entries, leases and answers. A write checks everything
//! first and then replaces entries of its maps, or changes nothing, which makes atomicity and the version check
//! evident.
//!
//! Both stores fire through the proven net core (`Marking::fire`, `Marking::write_inbox`), so the differential tests
//! check what the stores add: persistence, encoding, the version check, the conditions of leases and answers, and
//! atomicity, not the firing rule itself.

use crate::store::{
    Accepted, Answer, Attempt, Commit, Effect, EffectSpec, EntryKind, EntryState, FireArgs,
    Instance, InstanceId, MAX_STORED, OutboxEntry, OutboxId, Outcome, Record, Store, StoreError,
};
use statur_core::net::{Id, Marking, Net, Output, Timestamp, Token};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct ModelStore {
    instances: BTreeMap<InstanceId, InstanceState>,
    outbox: BTreeMap<OutboxId, OutboxEntry>,
    /// The id of the next instance; ids are never reused.
    next_instance: InstanceId,
}

impl Default for ModelStore {
    fn default() -> ModelStore {
        ModelStore {
            instances: BTreeMap::new(),
            outbox: BTreeMap::new(),
            next_instance: 1,
        }
    }
}

#[derive(Clone, Debug)]
struct InstanceState {
    version: u64,
    counts: Vec<usize>,
    tokens: Vec<Token>,
    start: Timestamp,
    next: Id,
    journal: Vec<Record>,
    /// The entry each live inbox token answers.
    answers: BTreeMap<Id, OutboxId>,
}

impl ModelStore {
    pub fn new() -> ModelStore {
        ModelStore::default()
    }

    fn instance(&self, id: InstanceId) -> Result<&InstanceState, StoreError> {
        self.instances.get(&id).ok_or(StoreError::NoInstance(id))
    }

    fn outbox_entry(&self, id: OutboxId) -> Result<&OutboxEntry, StoreError> {
        self.outbox.get(&id).ok_or(StoreError::NoEntry(id))
    }
}

impl InstanceState {
    fn marking(&self, net: &Net) -> Result<Marking, StoreError> {
        if self.counts.len() != net.places() {
            return Err(StoreError::WrongNet);
        }
        Marking::from_parts(net, self.tokens.clone(), self.start, self.next)
            .map_err(|_| StoreError::Corrupt("malformed marking".to_string()))
    }
}

/// Checks that `v` (an id bound, a version, a duration or a timestamp) fits the range of the embedded store, so that
/// both stores accept the same inputs.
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
        let marking = Marking::initial(net, counts, start)?;
        storable(marking.next_id())?;
        storable(start)?;
        let id = self.next_instance;
        self.next_instance += 1;
        self.instances.insert(
            id,
            InstanceState {
                version: 0,
                counts: counts.to_vec(),
                tokens: marking.token_slice().to_vec(),
                start,
                next: marking.next_id(),
                journal: Vec::new(),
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
            version: e.version,
            counts: e.counts.clone(),
            marking: e.marking(net)?,
            answers: e.answers.iter().map(|(&k, &a)| (k, a)).collect(),
        })
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        Ok(self.instance(id)?.journal.clone())
    }

    fn fire(&mut self, net: &Net, id: InstanceId, fire: &FireArgs) -> Result<Commit, StoreError> {
        let e = self.instance(id)?;
        if e.version != fire.version {
            return Err(StoreError::Stale {
                expected: fire.version,
                actual: e.version,
            });
        }
        let mut marking = e.marking(net)?;
        let firing = marking.fire(net, fire.transition, fire.binding.clone())?;
        storable(marking.next_id())?;
        let position = fire.version.checked_add(1).ok_or(StoreError::OutOfRange)?;
        // One spec per effect output, in order, each with at least one attempt.
        let effect_outputs = firing
            .outputs
            .iter()
            .filter(|o| matches!(o, Output::Effect { .. }));
        if effect_outputs.count() != fire.effects.len()
            || fire.effects.iter().any(|s| s.attempt_limit < 1)
        {
            return Err(StoreError::WrongEffects);
        }
        let mut specs: std::slice::Iter<'_, EffectSpec> = fire.effects.iter();
        let mut created = Vec::new();
        for output in &firing.outputs {
            let (index, kind) = match output {
                Output::Timer {
                    index,
                    place,
                    deadline,
                } => (
                    *index,
                    EntryKind::Timer {
                        place: *place,
                        deadline: storable(*deadline)?,
                    },
                ),
                Output::Effect {
                    index,
                    result,
                    failure,
                } => {
                    let spec = specs.next().ok_or(StoreError::WrongEffects)?;
                    (
                        *index,
                        EntryKind::Effect(Effect {
                            handler: spec.handler.clone(),
                            result_place: *result,
                            failure_place: *failure,
                            attempt_limit: spec.attempt_limit,
                            lease_duration: storable(spec.lease_duration)?,
                            attempt: 0,
                            expiry: None,
                        }),
                    )
                }
            };
            created.push(OutboxEntry {
                id: OutboxId {
                    instance: id,
                    position,
                    index,
                },
                state: EntryState::Open,
                kind,
            });
        }
        storable(position)?;
        let e = self
            .instances
            .get_mut(&id)
            .ok_or(StoreError::NoInstance(id))?;
        e.version = position;
        e.tokens = marking.token_slice().to_vec();
        e.next = marking.next_id();
        for k in fire.binding.consumed.iter().flatten() {
            e.answers.remove(k);
        }
        e.journal.push(Record::Fire {
            transition: fire.transition,
            binding: fire.binding.clone(),
        });
        for entry in &created {
            self.outbox.insert(entry.id, entry.clone());
        }
        Ok(Commit {
            version: position,
            firing,
            entries: created,
        })
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        storable(now)?;
        let current = self.outbox_entry(entry)?;
        let mut updated = current.clone();
        let EntryKind::Effect(effect) = &mut updated.kind else {
            return Err(StoreError::WrongKind(entry));
        };
        match (current.state, effect.attempt) {
            (EntryState::Closed(_), _) => return Err(StoreError::EntryClosed(entry)),
            (EntryState::Open, a) if a != attempt => {
                return Err(StoreError::StaleAttempt {
                    expected: attempt,
                    actual: a,
                });
            }
            (EntryState::Open, a) if a == effect.attempt_limit => {
                return Err(StoreError::AttemptLimit(entry));
            }
            (EntryState::Open, _) => {}
        }
        let expiry = storable(
            now.checked_add(effect.lease_duration)
                .ok_or(StoreError::OutOfRange)?,
        )?;
        effect.attempt += 1;
        effect.expiry = Some(expiry);
        self.outbox.insert(entry, updated.clone());
        Ok(updated)
    }

    fn answer(
        &mut self,
        net: &Net,
        entry: OutboxId,
        answer: Answer,
    ) -> Result<Accepted, StoreError> {
        let given = match answer {
            Answer::Result { attempt, time } => Some((attempt, time, Outcome::Result)),
            Answer::Failure { attempt, time } => Some((attempt, time, Outcome::Failed)),
            Answer::Timer => None,
        };
        if let Some((_, time, _)) = given {
            storable(time)?;
        }
        let current = self.outbox_entry(entry)?;
        let (place, time, outcome) = match (&current.kind, given) {
            (EntryKind::Timer { place, deadline }, None) => (*place, *deadline, Outcome::Fired),
            (EntryKind::Effect(effect), Some((_, time, outcome))) => {
                let place = if outcome == Outcome::Result {
                    effect.result_place
                } else {
                    effect.failure_place
                };
                (place, time, outcome)
            }
            _ => return Err(StoreError::WrongKind(entry)),
        };
        if current.state != EntryState::Open {
            return Err(StoreError::EntryClosed(entry));
        }
        if let (EntryKind::Effect(effect), Some((attempt, _, _))) = (&current.kind, given) {
            if effect.attempt == 0 {
                return Err(StoreError::NoAttempt(entry));
            }
            if effect.attempt != attempt {
                return Err(StoreError::StaleAttempt {
                    expected: attempt,
                    actual: effect.attempt,
                });
            }
            if outcome == Outcome::Failed && attempt != effect.attempt_limit {
                return Err(StoreError::AttemptLimit(entry));
            }
        }
        let e = self.instance(entry.instance)?;
        let mut marking = e.marking(net)?;
        let write = marking.write_inbox(net, place, time)?;
        storable(marking.next_id())?;
        let version = storable(e.version.checked_add(1).ok_or(StoreError::OutOfRange)?)?;
        let mut closed = current.clone();
        closed.state = EntryState::Closed(outcome);
        let e = self
            .instances
            .get_mut(&entry.instance)
            .ok_or(StoreError::NoInstance(entry.instance))?;
        e.version = version;
        e.tokens = marking.token_slice().to_vec();
        e.next = marking.next_id();
        e.answers.insert(write.token.id, entry);
        e.journal.push(Record::Inbox {
            place,
            time,
            answers: entry,
        });
        self.outbox.insert(entry, closed);
        Ok(Accepted {
            version,
            token: write.token,
        })
    }

    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        self.instance(id)?;
        Ok(self
            .outbox
            .values()
            .filter(|e| e.id.instance == id)
            .cloned()
            .collect())
    }

    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        Ok(self
            .outbox
            .values()
            .filter(|e| e.state == EntryState::Open)
            .cloned()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use statur_core::example;

    // The model store applies the range limit of the SQLite store: no id above `MAX_STORED`.
    #[test]
    fn ids_above_the_stored_range_are_rejected() {
        let net = example::net();
        let mut store = ModelStore::new();
        let id = store.create(&net, &example::initial_counts(), 0).unwrap();
        let e = store.instances.get_mut(&id).unwrap();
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
        };
        assert!(matches!(
            store.fire(&net, id, &fire),
            Err(StoreError::OutOfRange)
        ));
        assert_eq!(store.load(&net, id).unwrap().version, 0);
    }
}
