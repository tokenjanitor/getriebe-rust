//! The shell's description of a net, a single firing step for tests, and the consistency check of a stored instance.
//! (The driver of the shell's state machine, in the glossary's sense, is the engine of `statur-shell`.)
//!
//! The step fires through the store, one firing per call of `Store::fire`. Its choice (`choose_firing`) is the lowest
//! transition, with its lowest binding, that is enabled in the net and whose guard holds and whose data function
//! evaluates on the instance data it loaded (EXEC-003), so the store's version check covers both (DATA-003,
//! DATA-005); the shell (`statur-shell`) runs instances with a fair choice instead. The step leaves the check of the
//! writes to the store.

use crate::data::{Data, DataSchema, Value, Writes, apply_writes};
use crate::expr::{self, Assignment, EvalError, Expr};
use crate::store::{
    Commit, EffectSpec, EntryKind, EntryState, FireArgs, Instance, InstanceId, OutboxId, Outcome,
    Record, Store, StoreError, is_complete,
};
use statur_core::net::{Binding, Id, Marking, Net, Output};
use std::collections::BTreeMap;

/// What the shell adds to a transition of the net core: one effect spec per effect request, in request order, the
/// guard (DATA-005; none holds always) and the data function, a list of assignments (DATA-003; empty if the transition
/// writes no instance data).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransitionSpec {
    pub effects: Vec<EffectSpec>,
    pub guard: Option<Expr>,
    pub data: Vec<Assignment>,
}

/// The shell's description of a net: the schema of its instance data, and per transition what the shell adds to it.
/// Transitions beyond the end of `transitions` have no effect requests, no guard and no data function.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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

    /// Whether the guard of transition `t` holds on the instance data `data`; `true` without a guard (DATA-005).
    pub fn guard(&self, t: usize, data: &Data) -> Result<bool, EvalError> {
        match self.transitions.get(t).and_then(|s| s.guard.as_ref()) {
            Some(g) => g.holds(data),
            None => Ok(true),
        }
    }

    /// The writes of a firing of transition `t` on the instance data `data`, computed by its data function (DATA-003).
    pub fn writes(&self, t: usize, data: &Data) -> Result<Writes, EvalError> {
        match self.transitions.get(t) {
            Some(s) => expr::writes(&s.data, data),
            None => Ok(Writes::new()),
        }
    }

    /// The writes of a firing of transition `t` on `data` if its guard holds, `None` if it does not (EXEC-003).
    pub fn evaluate(&self, t: usize, data: &Data) -> Result<Option<Writes>, EvalError> {
        if self.guard(t, data)? {
            self.writes(t, data).map(Some)
        } else {
            Ok(None)
        }
    }

    /// Checks the description against its schema: the domains fit their types (DATA-001), every guard is a well-typed
    /// `bool` expression (DATA-005, DATA-006), and every assignment is well typed (DATA-003). A description that passes
    /// never fails an evaluation with `EvalError::IllTyped`. Returns the first failure, transition by transition.
    pub fn validate(&self) -> Result<(), String> {
        self.schema.validate()?;
        for (t, spec) in self.transitions.iter().enumerate() {
            if let Some(g) = &spec.guard {
                match g.type_of(&self.schema) {
                    Ok(crate::data::Type::Bool) => {}
                    Ok(ty) => return Err(format!("transition {t}: the guard is a {ty:?}")),
                    Err(e) => return Err(format!("transition {t}: guard: {e}")),
                }
            }
            for a in &spec.data {
                a.check(&self.schema)
                    .map_err(|e| format!("transition {t}: {e}"))?;
            }
        }
        Ok(())
    }
}

/// The lowest enabled transition of `net` in `m`, with the binding of the lowest token ids, in the net alone: without
/// guards and data functions.
pub fn choose(net: &Net, m: &Marking) -> Option<(usize, Binding)> {
    (0..net.transition_count()).find_map(|t| m.lowest_binding(net, t).map(|b| (t, b)))
}

/// The lowest transition of `net` in `m`, with the binding of the lowest token ids, that is enabled in the net and
/// whose guard holds and data function evaluates on `data` (EXEC-003), with the writes of that data function.
pub fn choose_firing(
    net: &Net,
    description: &Description,
    m: &Marking,
    data: &Data,
) -> Option<(usize, Binding, Writes)> {
    (0..net.transition_count()).find_map(|t| {
        let b = m.lowest_binding(net, t)?;
        match description.evaluate(t, data) {
            Ok(Some(w)) => Some((t, b, w)),
            Ok(None) | Err(_) => None,
        }
    })
}

/// Loads instance `id`, chooses a transition (see `choose_firing`) and fires it, with the writes of its data function
/// computed on the loaded instance data. `None` if no transition is enabled; a guard or a data function that cannot be
/// evaluated enables nothing. A store refusal, of writes that fail the check for example, is returned.
pub fn fire_next<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    description: &Description,
    id: InstanceId,
) -> Result<Option<Commit>, StoreError> {
    let instance = store.load(net, id)?;
    match choose_firing(net, description, &instance.marking, &instance.data) {
        None => Ok(None),
        Some((transition, binding, writes)) => {
            let fire = FireArgs {
                version: instance.version,
                transition,
                binding,
                effects: description.effects(transition).to_vec(),
                writes,
            };
            store.fire(net, &description.schema, id, &fire).map(Some)
        }
    }
}

/// Checks the stored instance `id` and returns it:
///
/// - the journal has one record per version, and its replay from the initial counts, firing by firing and token by
///   token through the net core, yields the stored marking (FIRE-004);
/// - the instance is marked complete exactly when its journal ends with the completion record, which is its only
///   completion record, and exactly when it is complete: no token, no open outbox entry and no enabled transition
///   (FIRE-008, STORE-011);
/// - the outbox entries of the instance are exactly those that the firings of the journal requested, with the ids of
///   FIRE-009 and the places and deadlines of the outputs;
/// - every inbox record answers an entry created earlier, and every entry is answered at most once: exactly the closed
///   entries are answered (FIRE-007, STORE-010), each into the place that fits its outcome, a timer with its deadline
///   as the timestamp (TIME-002), a result after at least one attempt and a failure at the attempt limit (CONC-008);
/// - the live inbox tokens name the entries their records answered;
/// - replaying the recorded values, without data functions, yields the stored instance data (DATA-004), every
///   recorded write passes the check of `schema` (DATA-002), and only firings and results write (DATA-003, FIRE-011);
/// - every firing was enabled when it fired (EXEC-003): on the replayed instance data before it, the guard of its
///   transition holds (DATA-005) and its data function evaluates to exactly the recorded writes (DATA-003);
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
    check_with(store, net, description, id, true)
}

/// The check of `check` without the guards and data functions of `description`: for instances whose firings were
/// given their writes by a test rather than computed by the description. The rest of the description (schema, effect
/// specs) is checked as in `check`.
pub fn check_stored<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    description: &Description,
    id: InstanceId,
) -> Result<Instance, StoreError> {
    check_with(store, net, description, id, false)
}

fn check_with<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    description: &Description,
    id: InstanceId,
    described: bool,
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
                // EXEC-003, DATA-003, DATA-005: the guard held and the data function computed the writes, on the data
                // at the version the firing checked.
                match description.evaluate(*transition, &data) {
                    _ if !described => {}
                    Ok(Some(w)) if w == *writes => {}
                    other => {
                        return Err(corrupt(format!(
                            "record {position} is no firing of the description: {other:?}"
                        )));
                    }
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
                apply(schema, &mut data, &values_as_writes(values))
                    .map_err(|what| corrupt(format!("record {position}: {what}")))?;
                live.insert(write.token.id, *answers);
            }
            Record::Complete if position == journal.len() as u64 => {}
            Record::Complete => {
                return Err(corrupt(format!(
                    "the completion is record {position}, not the last one"
                )));
            }
        }
    }
    // FIRE-008, STORE-011: marked complete exactly when the journal ends with the completion, and that exactly when the
    // instance is complete.
    let recorded = matches!(journal.last(), Some(Record::Complete));
    let open = outbox.iter().any(|e| e.state == EntryState::Open);
    let complete = is_complete(net, &m, open);
    if instance.completed != recorded || recorded != complete {
        return Err(corrupt(format!(
            "marked complete: {}, completion recorded: {recorded}, complete: {complete}",
            instance.completed
        )));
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
    let entries: Vec<_> = journal.iter().filter_map(Record::entry).collect();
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

/// The values of an effect result as writes.
fn values_as_writes(values: &Data) -> Writes {
    values
        .iter()
        .map(|(n, v)| (n.clone(), Some(v.clone())))
        .collect()
}

/// Applies the recorded `writes` to `data`, after checking them against `schema` as DATA-002 requires: a value is
/// declared, of its type, in its domain and within the limit of a value; an unset write is declared.
fn apply(schema: &DataSchema, data: &mut Data, writes: &Writes) -> Result<(), String> {
    for (name, value) in writes {
        let fits = match (schema.variable(name), value) {
            (Some(v), Some(value)) => {
                v.ty == value.ty() && v.contains(value) && value.size() <= schema.limits.value
            }
            (Some(_), None) => true,
            (None, _) => false,
        };
        if !fits {
            return Err(format!("the write of {name:?} fails the check"));
        }
    }
    apply_writes(data, writes);
    if !writes.is_empty() && data.values().map(Value::size).sum::<usize>() > schema.limits.instance
    {
        return Err("the instance data exceed the limit".to_string());
    }
    Ok(())
}
