//! The synchronous driver: it runs a process instance by firing one enabled transition after another until none is
//! enabled, and checks the consistency of a stored instance.
//!
//! The driver fires through the store, one firing per call of `Store::fire`, so firings of one instance are a
//! sequence (CONC-001). Its choice is deterministic: the lowest enabled transition with the lowest binding
//! (CONC-004, deterministic part). Fairness among transitions that stay enabled is not provided yet. The driver
//! creates outbox entries but carries out no effects and no timers; that is the work of the shell.
//!
//! The driver computes the writes of a firing with the data function of the transition from the instance data it
//! loaded, so the store's version check covers them (DATA-003). Its data functions cannot fail; what the shell does
//! when a data function fails is not part of the driver.

use crate::data::{Data, DataSchema, Value};
use crate::store::{
    Commit, EffectSpec, EntryKind, EntryState, FireArgs, Instance, InstanceId, OutboxId, Outcome,
    Record, Store, StoreError, Version,
};
use statur_core::net::{Binding, Id, Marking, Net, Output};
use std::collections::BTreeMap;

/// The data function of a transition (DATA-003): the writes of a firing, computed deterministically from the
/// instance data, without a clock or input and output.
pub type DataFunction = fn(&Data) -> Data;

/// What the shell adds to a transition of the net core: one effect spec per effect request, in request order, and the
/// data function, if the transition writes instance data.
#[derive(Clone, Debug, Default)]
pub struct TransitionSpec {
    pub effects: Vec<EffectSpec>,
    pub data: Option<DataFunction>,
}

/// The shell's description of a net: the schema of its instance data, and per transition what the shell adds to it.
/// Transitions beyond the end of `transitions` have no effect requests and no data function.
#[derive(Clone, Debug, Default)]
pub struct Description {
    pub schema: DataSchema,
    pub transitions: Vec<TransitionSpec>,
}

impl Description {
    /// The effect specs of transition `t`.
    pub fn effects(&self, t: usize) -> &[EffectSpec] {
        self.transitions
            .get(t)
            .map_or(&[], |s| s.effects.as_slice())
    }

    /// The writes of a firing of transition `t` on the instance data `data`.
    pub fn writes(&self, t: usize, data: &Data) -> Data {
        match self.transitions.get(t).and_then(|s| s.data) {
            Some(f) => f(data),
            None => Data::new(),
        }
    }
}

/// The lowest enabled transition of `net` in `m`, with the binding of the lowest token ids.
pub fn choose(net: &Net, m: &Marking) -> Option<(usize, Binding)> {
    (0..net.transition_count()).find_map(|t| m.lowest_binding(net, t).map(|b| (t, b)))
}

/// Loads instance `id`, chooses a transition and fires it, with the writes of its data function computed on the
/// loaded instance data. `None` if no transition is enabled.
pub fn fire_next<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    description: &Description,
    id: InstanceId,
) -> Result<Option<Commit>, StoreError> {
    let instance = store.load(net, id)?;
    match choose(net, &instance.marking) {
        None => Ok(None),
        Some((transition, binding)) => {
            let fire = FireArgs {
                version: instance.version,
                transition,
                binding,
                effects: description.effects(transition).to_vec(),
                writes: description.writes(transition, &instance.data),
            };
            store.fire(net, &description.schema, id, &fire).map(Some)
        }
    }
}

/// Runs instance `id` until no transition is enabled; calls `on_commit` after every committed firing. Returns the
/// final version.
pub fn run<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    description: &Description,
    id: InstanceId,
    mut on_commit: impl FnMut(&Commit),
) -> Result<Version, StoreError> {
    loop {
        match fire_next(store, net, description, id)? {
            Some(commit) => on_commit(&commit),
            None => return Ok(store.load(net, id)?.version),
        }
    }
}

/// Checks the stored instance `id` and returns it:
///
/// - the journal has one record per version, and its replay from the initial counts, firing by firing and token by
///   token through the net core, yields the stored marking (FIRE-004);
/// - the outbox entries of the instance are exactly those that the firings of the journal requested, with the ids of
///   FIRE-009 and the places and deadlines of the outputs;
/// - every inbox record answers an entry created earlier, and every entry is answered at most once: exactly the closed
///   entries are answered (FIRE-007, STORE-010), each into the place that fits its outcome, a timer with its deadline
///   as the timestamp (TIME-002), a result after at least one attempt and a failure at the attempt limit (CONC-008);
/// - the live inbox tokens name the entries their records answered;
/// - replaying the recorded values, without data functions, yields the stored instance data (DATA-004), every
///   recorded write passes the check of `schema` (DATA-002), and only firings and results write (DATA-003, FIRE-011);
/// - every effect entry carries the handler, attempt limit, lease duration, input variables and result variables of
///   its spec in `description`, its inputs are the values of its input variables after the firing that created it
///   (FIRE-010), and a result writes only result variables of its entry (FIRE-011).
///
/// The check needs the description that the instance was fired with; a store does not keep it.
pub fn check<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    description: &Description,
    id: InstanceId,
) -> Result<Instance, StoreError> {
    let schema = &description.schema;
    let corrupt = |what: String| StoreError::Corrupt(format!("instance {id}: {what}"));
    let instance = store.load(net, id)?;
    let journal = store.journal(id)?;
    let outbox = store.outbox(id)?;
    if journal.len() as u64 != instance.version {
        return Err(corrupt(format!(
            "version {} but {} journal records",
            instance.version,
            journal.len()
        )));
    }
    let mut m = Marking::initial(net, &instance.counts, instance.marking.start_time())?;
    let mut requested: BTreeMap<OutboxId, Output> = BTreeMap::new();
    let mut answered: BTreeMap<OutboxId, (usize, u64)> = BTreeMap::new();
    let mut live: BTreeMap<Id, OutboxId> = BTreeMap::new();
    let stored: BTreeMap<OutboxId, _> = outbox.iter().map(|e| (e.id, e)).collect();
    let mut data = Data::new();
    for (i, record) in journal.iter().enumerate() {
        let position = i as u64 + 1;
        match record {
            Record::Fire {
                transition,
                binding,
                writes,
            } => {
                let firing = m
                    .fire(net, *transition, binding.clone())
                    .map_err(|e| corrupt(format!("record {position} does not fire: {e:?}")))?;
                for k in binding.consumed.iter().flatten() {
                    live.remove(k);
                }
                apply(schema, &mut data, writes)
                    .map_err(|what| corrupt(format!("record {position}: {what}")))?;
                let mut specs = description.effects(*transition).iter();
                for o in firing.outputs {
                    let index = match o {
                        Output::Effect { index, .. } | Output::Timer { index, .. } => index,
                    };
                    let eid = OutboxId {
                        instance: id,
                        position,
                        index,
                    };
                    // The entry follows its spec, and its inputs are copied after the writes of the firing (FIRE-010).
                    let spec = match o {
                        Output::Effect { .. } => specs.next(),
                        Output::Timer { .. } => None,
                    };
                    if let (Some(EntryKind::Effect(e)), Some(spec)) =
                        (stored.get(&eid).map(|e| &e.kind), spec)
                    {
                        let follows = e.handler == spec.handler
                            && e.attempt_limit == spec.attempt_limit
                            && e.lease_duration == spec.lease_duration
                            && e.inputs.keys().eq(spec.inputs.iter())
                            && e.results == spec.results;
                        let copied = e.inputs.iter().all(|(n, v)| data.get(n) == v.as_ref());
                        if !follows || !copied {
                            return Err(corrupt(format!(
                                "entry {eid} does not fit its spec or the data after record {position}"
                            )));
                        }
                    }
                    requested.insert(eid, o);
                }
            }
            Record::Inbox {
                place,
                time,
                answers,
                values,
            } => {
                let write = m.write_inbox(net, *place, *time).map_err(|e| {
                    corrupt(format!("record {position} writes no inbox token: {e:?}"))
                })?;
                if !requested.contains_key(answers) {
                    return Err(corrupt(format!(
                        "record {position} answers {answers}, which no earlier firing requested"
                    )));
                }
                if answered.insert(*answers, (*place, *time)).is_some() {
                    return Err(corrupt(format!("entry {answers} is answered twice")));
                }
                // FIRE-011: only a result token writes, and only into result variables of its entry.
                let results = match (requested.get(answers), stored.get(answers).map(|e| &e.kind)) {
                    (Some(Output::Effect { result, .. }), Some(EntryKind::Effect(e)))
                        if result == place =>
                    {
                        Some(&e.results)
                    }
                    _ => None,
                };
                let fits = match results {
                    Some(results) => values.keys().all(|n| results.contains(n)),
                    None => values.is_empty(),
                };
                if !fits {
                    return Err(corrupt(format!(
                        "record {position} writes values its answer may not write"
                    )));
                }
                apply(schema, &mut data, values)
                    .map_err(|what| corrupt(format!("record {position}: {what}")))?;
                live.insert(write.token.id, *answers);
            }
        }
    }
    if m != instance.marking {
        return Err(corrupt("the replay differs from the marking".to_string()));
    }
    if data != instance.data {
        return Err(corrupt(
            "the replay differs from the instance data".to_string(),
        ));
    }
    // The proven replay of the net core agrees (FIRE-004).
    let entries: Vec<_> = journal.iter().map(Record::entry).collect();
    match Marking::replay(net, &instance.counts, m.start_time(), &entries) {
        Ok(replayed) if replayed == m => {}
        other => return Err(corrupt(format!("the journal does not replay: {other:?}"))),
    }
    if requested.keys().ne(stored.keys()) {
        return Err(corrupt(
            "the outbox entries differ from the requests of the journal".to_string(),
        ));
    }
    for (eid, output) in &requested {
        let entry = stored[eid];
        let fits = match (output, &entry.kind) {
            (
                Output::Effect {
                    result, failure, ..
                },
                EntryKind::Effect(e),
            ) if e.result_place == *result
                && e.failure_place == *failure
                && e.attempt <= e.attempt_limit =>
            {
                match (entry.state, answered.get(eid)) {
                    (EntryState::Open, None) => true,
                    (EntryState::Closed(Outcome::Result), Some(&(p, _))) => {
                        p == *result && e.attempt >= 1
                    }
                    (EntryState::Closed(Outcome::Failed), Some(&(p, _))) => {
                        p == *failure && e.attempt == e.attempt_limit
                    }
                    _ => false,
                }
            }
            (
                Output::Timer {
                    place, deadline, ..
                },
                EntryKind::Timer {
                    place: p,
                    deadline: d,
                },
            ) if p == place && d == deadline => match (entry.state, answered.get(eid)) {
                (EntryState::Open, None) => true,
                (EntryState::Closed(Outcome::Fired), Some(&(p, t))) => {
                    p == *place && t == *deadline
                }
                _ => false,
            },
            _ => return Err(corrupt(format!("entry {eid} differs from its request"))),
        };
        if !fits {
            return Err(corrupt(format!(
                "entry {eid} is {:?}, answered by {:?}",
                entry.state,
                answered.get(eid)
            )));
        }
    }
    if instance.answers != live.into_iter().collect::<Vec<_>>() {
        return Err(corrupt(
            "the inbox tokens name other entries than their records".to_string(),
        ));
    }
    Ok(instance)
}

/// Applies the recorded `writes` to `data`, after checking them against `schema` as DATA-002 requires.
fn apply(schema: &DataSchema, data: &mut Data, writes: &Data) -> Result<(), String> {
    for (name, value) in writes {
        match schema.variables.get(name) {
            Some(&ty) if ty == value.ty() && value.size() <= schema.limits.value => {}
            _ => return Err(format!("the write of {name:?} fails the check")),
        }
        data.insert(name.clone(), value.clone());
    }
    if !writes.is_empty() && data.values().map(Value::size).sum::<usize>() > schema.limits.instance
    {
        return Err("the instance data exceed the limit".to_string());
    }
    Ok(())
}

/// Recovery at start: checks every instance, then runs every instance until nothing is enabled. All instances must
/// belong to `net` and `description`. Returns the instance ids.
pub fn recover<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    description: &Description,
    mut on_commit: impl FnMut(InstanceId, &Commit),
) -> Result<Vec<InstanceId>, StoreError> {
    let ids = store.instances()?;
    for &id in &ids {
        check(store, net, description, id)?;
    }
    for &id in &ids {
        run(store, net, description, id, |c| on_commit(id, c))?;
    }
    Ok(ids)
}
