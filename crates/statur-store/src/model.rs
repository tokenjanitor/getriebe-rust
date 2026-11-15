//! The model store: process instances in memory, the oracle of the differential and crash tests.
//!
//! It shares nothing with the SQLite store but the net core and the store interface: no SQL, no encoding, no
//! transactions, and its own reading of the rules for outbox entries, leases, answers and instance data. A write
//! checks everything first and then replaces entries of its maps, or changes nothing, which makes atomicity and the
//! version check evident.
//!
//! Both stores fire through the proven net core (`Marking::fire`, `Marking::write_inbox`), so the differential tests
//! check what the stores add: persistence, encoding, the version check, the conditions of leases and answers, and
//! atomicity, not the firing rule itself.

use crate::data::{Data, DataError, DataSchema, Value, Writes, apply_writes};
use crate::store::{
    Accepted, Answer, Attempt, Commit, Effect, EffectSpec, EntryKind, EntryState, FireArgs,
    Instance, InstanceId, MAX_STORED, OutboxEntry, OutboxId, Outcome, Record, Store, StoreError,
};
use statur_core::net::{Id, Marking, Net, Output, Timestamp, Token};
use std::collections::{BTreeMap, BTreeSet};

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
    data: Data,
    completed: bool,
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

    /// Whether instance `id`, with marking `m`, would be complete (FIRE-008): no token left, none of its outbox entries
    /// open, and no transition of `net` that can fire, which without tokens means none without input arcs.
    fn completable(&self, net: &Net, id: InstanceId, m: &Marking) -> bool {
        let open = self
            .outbox
            .values()
            .any(|e| e.id.instance == id && e.state == EntryState::Open);
        m.token_slice().is_empty()
            && !open
            && (0..net.transition_count()).all(|t| m.lowest_binding(net, t).is_none())
    }
}

impl InstanceState {
    /// Appends the completion record and marks the instance complete (FIRE-008, STORE-011).
    fn complete(&mut self) {
        self.version += 1;
        self.journal.push(Record::Complete);
        self.completed = true;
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

/// The instance data after `writes` (DATA-002): each write in name order must be declared by `schema` (and, for an
/// effect result, be one of `results`); a value must have its declared type, lie in its domain and fit the limit of a
/// value. Then, if anything is written, the values of the instance must fit the limit of an instance.
fn after_writes(
    schema: &DataSchema,
    data: &Data,
    writes: &Writes,
    results: Option<&BTreeSet<String>>,
) -> Result<Data, DataError> {
    for (name, value) in writes {
        if results.is_some_and(|r| !r.contains(name)) {
            return Err(DataError::NotResult(name.clone()));
        }
        let Some(variable) = schema.variables.get(name) else {
            return Err(DataError::Undeclared(name.clone()));
        };
        let Some(value) = value else { continue };
        if variable.ty != value.ty() {
            return Err(DataError::WrongType(name.clone()));
        }
        if !variable.contains(value) {
            return Err(DataError::OutOfDomain(name.clone()));
        }
        if value.size() > schema.limits.value {
            return Err(DataError::TooLarge(name.clone()));
        }
    }
    let mut after = data.clone();
    apply_writes(&mut after, writes);
    if !writes.is_empty() && after.values().map(Value::size).sum::<usize>() > schema.limits.instance
    {
        return Err(DataError::InstanceTooLarge);
    }
    Ok(after)
}

/// The values of an effect result as writes; a result sets values only.
fn as_writes(values: &Data) -> Writes {
    values
        .iter()
        .map(|(n, v)| (n.clone(), Some(v.clone())))
        .collect()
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
                data: Data::new(),
                completed: false,
            },
        );
        // FIRE-008, STORE-011: an instance that starts complete is completed by its creation.
        if self.completable(net, id, &marking) {
            self.instances
                .get_mut(&id)
                .ok_or(StoreError::NoInstance(id))?
                .complete();
        }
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
            data: e.data.clone(),
            completed: e.completed,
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
        if e.completed {
            return Err(StoreError::Completed(id));
        }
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
        // One spec per effect output, in order, each with at least one attempt and with declared variables only.
        let effect_outputs = firing
            .outputs
            .iter()
            .filter(|o| matches!(o, Output::Effect { .. }));
        let declared =
            |names: &BTreeSet<String>| names.iter().all(|n| schema.variables.contains_key(n));
        if effect_outputs.count() != fire.effects.len()
            || fire
                .effects
                .iter()
                .any(|s| s.attempt_limit < 1 || !declared(&s.inputs) || !declared(&s.results))
        {
            return Err(StoreError::WrongEffects);
        }
        // The inputs are copied after the writes (FIRE-010); the writes are checked last.
        let mut written = e.data.clone();
        apply_writes(&mut written, &fire.writes);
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
                            inputs: spec
                                .inputs
                                .iter()
                                .map(|n| (n.clone(), written.get(n).cloned()))
                                .collect(),
                            results: spec.results.clone(),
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
        let data = after_writes(schema, &e.data, &fire.writes, None).map_err(StoreError::Data)?;
        // The firing closes no entry; the entries it creates are open.
        let completes = created.is_empty() && self.completable(net, id, &marking);
        if completes {
            storable(position.checked_add(1).ok_or(StoreError::OutOfRange)?)?;
        }
        let e = self
            .instances
            .get_mut(&id)
            .ok_or(StoreError::NoInstance(id))?;
        e.version = position;
        e.data = data;
        e.tokens = marking.token_slice().to_vec();
        e.next = marking.next_id();
        for k in fire.binding.consumed.iter().flatten() {
            e.answers.remove(k);
        }
        e.journal.push(Record::Fire {
            transition: fire.transition,
            binding: fire.binding.clone(),
            writes: fire.writes.clone(),
        });
        if completes {
            e.complete();
        }
        for entry in &created {
            self.outbox.insert(entry.id, entry.clone());
        }
        Ok(Commit {
            version: position,
            firing,
            entries: created,
            completed: completes,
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
        schema: &DataSchema,
        entry: OutboxId,
        answer: Answer,
    ) -> Result<Accepted, StoreError> {
        let empty = Data::new();
        let (given, values) = match &answer {
            Answer::Result {
                attempt,
                time,
                values,
            } => (Some((*attempt, *time, Outcome::Result)), values),
            Answer::Failure { attempt, time } => (Some((*attempt, *time, Outcome::Failed)), &empty),
            Answer::Timer => (None, &empty),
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
        // FIRE-011: only a result has values, and they go into result variables of the request.
        let data = match &current.kind {
            EntryKind::Effect(effect) => {
                after_writes(schema, &e.data, &as_writes(values), Some(&effect.results))
            }
            EntryKind::Timer { .. } => after_writes(schema, &e.data, &as_writes(values), None),
        }
        .map_err(StoreError::Data)?;
        let mut closed = current.clone();
        closed.state = EntryState::Closed(outcome);
        let e = self
            .instances
            .get_mut(&entry.instance)
            .ok_or(StoreError::NoInstance(entry.instance))?;
        e.version = version;
        e.data = data;
        e.tokens = marking.token_slice().to_vec();
        e.next = marking.next_id();
        e.answers.insert(write.token.id, entry);
        e.journal.push(Record::Inbox {
            place,
            time,
            answers: entry,
            values: values.clone(),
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
            writes: Writes::new(),
        };
        assert!(matches!(
            store.fire(&net, &DataSchema::default(), id, &fire),
            Err(StoreError::OutOfRange)
        ));
        assert_eq!(store.load(&net, id).unwrap().version, 0);
    }
}
