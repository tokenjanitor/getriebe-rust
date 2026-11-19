//! The shell's description of a net, a single firing step for tests, and the consistency check of a stored instance.
//! (The driver of the shell's state machine, in the glossary's sense, is the engine of `getriebe-shell`.)
//!
//! The step fires through the store, one firing per call of `Store::fire`. Its choice (`choose_firing`) is the lowest
//! transition, with its lowest binding, that is enabled in the net and whose guard holds and whose data function
//! evaluates on the instance data it loaded (EXEC-003), so the store's version check covers both (DATA-003,
//! DATA-005); the shell (`getriebe-shell`) runs instances with a fair choice instead. The step leaves the check of the
//! writes to the store.

use crate::data::{Data, DataSchema, Writes};
use crate::exec::{self, Kind, Reply, State};
use crate::expr::{self, Assignment, EvalError, Expr};
use crate::store::{
    Commit, EffectSpec, EntryKind, EntryState, FireArgs, Instance, InstanceId, Message,
    OutboxEntry, OutboxId, Outcome, Record, Store, StoreError, is_complete,
};
use getriebe_core::net::{Binding, Id, Marking, Net};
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

/// Loads instance `id`, chooses a transition with the net and the description of its process version (see
/// `choose_firing`) and fires it, with the writes of its data function computed on the loaded instance data. `None` if
/// no transition is enabled; a guard or a data function that cannot be evaluated enables nothing. A store refusal, of
/// writes that fail the check for example, is returned.
pub fn fire_next<S: Store + ?Sized>(
    store: &mut S,
    id: InstanceId,
) -> Result<Option<Commit>, StoreError> {
    let instance = store.load(id)?;
    let deployed = store.process(instance.process)?;
    let (net, description) = (&deployed.net, deployed.description());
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
            store.fire(id, &fire).map(Some)
        }
    }
}

/// Checks the stored instance `id` and returns it. The check replays the journal through the reference stepper
/// (`exec`), with the net, the description and the inbox kinds of the instance's process version as the store keeps
/// them (STORE-013),
/// from the initial counts of the version and the start data, and compares the state it reaches with the stored
/// instance:
///
/// - the instance starts as the version says: its initial counts are those of the version, and its start data pass
///   the check of the schema (EXEC-008, DATA-007);
/// - the journal has one record per version, and the stepper takes every record: each firing is enabled in the net
///   (NET-003, EXEC-004) and its writes pass the check of the schema (DATA-002), each inbox record answers an open
///   entry that an earlier firing created, into the place that fits it, a timer with its deadline as the timestamp
///   (TIME-002), and writes values only for a result, into its result variables (FIRE-007, FIRE-011, STORE-010,
///   DATA-003, EXEC-005); each message record names the message place of its name, an id not accepted before, and
///   only variables its name writes, and its place was empty (STORE-012, EXEC-006, DATA-007); a firing closes exactly
///   the open entries that answer into the places it resets (FIRE-012, EXEC-004);
/// - the stored marking, instance data and version are those of the stepper (FIRE-004, DATA-004), and the proven
///   replay of the net core yields the same marking;
/// - the instance is complete exactly when the stepper completed it, with the completion as the last record, right
///   after the step that left the instance complete (FIRE-008, STORE-011, EXEC-007), with the guards and data
///   functions of the description (EXEC-003) and tokens left in message places; `store::is_complete` on the replayed
///   marking agrees;
/// - the outbox entries of the instance are exactly those of the stepper, with the ids of FIRE-009, the places and
///   deadlines of the outputs, the handler, attempt limit, lease duration and result variables of the effect specs in
///   `description`, the inputs copied after the writes (FIRE-010), and the same state; an effect has an attempt at
///   most its attempt limit and a lease exactly from its first attempt, a result after at least one attempt and a
///   failure at the attempt limit (CONC-008);
/// - the live inbox tokens name the entries their records answered, and the live message tokens the ids of their
///   messages;
/// - every firing was enabled when it fired (EXEC-003): on the replayed instance data before it, the guard of its
///   transition holds (DATA-005) and its data function evaluates to exactly the recorded writes (DATA-003), as the
///   stepper's firing step computes them.
pub fn check<S: Store + ?Sized>(store: &mut S, id: InstanceId) -> Result<Instance, StoreError> {
    check_with(store, id, true)
}

/// The check of `check` without checking that every firing was one of the description: for instances whose firings
/// were given their writes by a test rather than computed by the data function. The rest of the description (schema,
/// effect specs, and the guards for the completion) counts as in `check`.
pub fn check_stored<S: Store + ?Sized>(
    store: &mut S,
    id: InstanceId,
) -> Result<Instance, StoreError> {
    check_with(store, id, false)
}

fn check_with<S: Store + ?Sized>(
    store: &mut S,
    id: InstanceId,
    described: bool,
) -> Result<Instance, StoreError> {
    let corrupt = |what: String| StoreError::Corrupt(format!("instance {id}: {what}"));
    let instance = store.load(id)?;
    let journal = store.journal(id)?;
    let outbox = store.outbox(id)?;
    let deployed = store.process(instance.process)?;
    let (net, description, inbox) = (
        &*deployed.net,
        deployed.description(),
        &deployed.process.inbox,
    );
    if journal.len() as u64 != instance.version {
        return Err(corrupt(format!(
            "version {} but {} journal records",
            instance.version,
            journal.len()
        )));
    }
    let start = instance.marking.start_time();
    let mut state = State::create(
        net,
        description,
        inbox,
        id,
        &instance.counts,
        start,
        &instance.start,
    )
    .map_err(|r| corrupt(format!("the instance does not start: {r}")))?;
    let mut live: BTreeMap<Id, OutboxId> = BTreeMap::new();
    let mut messages: BTreeMap<Id, String> = BTreeMap::new();
    for (i, record) in journal.iter().enumerate() {
        let position = i as u64 + 1;
        // FIRE-008: the step before left the instance complete; this record must be its completion.
        if state.position >= position {
            if *record != Record::Complete {
                return Err(corrupt(format!(
                    "record {position} is not the completion that the step before it requires"
                )));
            }
            continue;
        }
        match record {
            Record::Fire {
                transition,
                binding,
                writes,
            } => {
                // EXEC-003, DATA-003, DATA-005: the guard held and the data function computed the writes, on the data
                // at the version the firing checked.
                if described {
                    match exec::evaluate(description, &state.data, *transition) {
                        Ok(w) if w == *writes => {}
                        other => {
                            return Err(corrupt(format!(
                                "record {position} is no firing of the description: {other:?}"
                            )));
                        }
                    }
                }
                let fired = state
                    .fire(
                        net,
                        description,
                        inbox,
                        *transition,
                        binding.clone(),
                        description.effects(*transition),
                        writes,
                    )
                    .map_err(|r| corrupt(format!("record {position} does not fire: {r}")))?;
                for k in binding
                    .consumed
                    .iter()
                    .flatten()
                    .chain(fired.firing.withdrawn.iter().map(|k| &k.id))
                {
                    live.remove(k);
                    messages.remove(k);
                }
            }
            Record::Inbox {
                place,
                time,
                answers,
                values,
            } => {
                // The token that the record stands for: a timer's, or an effect's result or failure by its place.
                let reply = match state.entries.get(answers).map(|e| &e.kind) {
                    Some(Kind::Timer { .. }) if values.is_empty() => Some(Reply::Timer),
                    // The record holds the values under their variables; the result came under their aliases
                    // (DATA-009). A variable without an alias keeps its name, and the step refuses it.
                    Some(Kind::Effect(e)) if e.result_place == *place => Some(Reply::Result {
                        time: *time,
                        values: values
                            .iter()
                            .map(|(n, v)| {
                                let alias = e.results.iter().find(|(_, var)| *var == n);
                                (alias.map_or(n, |(a, _)| a).clone(), v.clone())
                            })
                            .collect(),
                    }),
                    Some(Kind::Effect(e)) if e.failure_place == *place && values.is_empty() => {
                        Some(Reply::Failure { time: *time })
                    }
                    _ => None,
                };
                let answered = reply
                    .ok_or_else(|| format!("no token of entry {answers} fits it"))
                    .and_then(|reply| {
                        state
                            .answer(net, description, *answers, &reply)
                            .map_err(|r| r.to_string())
                    })
                    .map_err(|what| corrupt(format!("record {position} is refused: {what}")))?;
                if answered.place != *place || answered.time != *time {
                    return Err(corrupt(format!(
                        "record {position} writes into place {place} at {time}, entry {answers} into {} at {}",
                        answered.place, answered.time
                    )));
                }
                live.insert(answered.token.id, *answers);
            }
            Record::Message {
                place,
                time,
                name,
                message,
                values,
            } => {
                let messaged = state
                    .message(
                        net,
                        description,
                        inbox,
                        &Message {
                            name: name.clone(),
                            id: message.clone(),
                            time: *time,
                            values: values.clone(),
                        },
                    )
                    .map_err(|r| corrupt(format!("record {position} is refused: {r}")))?;
                if messaged.place != *place {
                    return Err(corrupt(format!(
                        "record {position} writes into place {place}, message {name:?} into {}",
                        messaged.place
                    )));
                }
                messages.insert(messaged.token.id, message.clone());
            }
            Record::Complete => {
                return Err(corrupt(format!(
                    "record {position} is a completion that the replay does not reach"
                )));
            }
        }
    }
    if state.position != instance.version {
        return Err(corrupt(format!(
            "the journal ends at {}, the replay at {} (a missing completion)",
            instance.version, state.position
        )));
    }
    // FIRE-008, STORE-011: marked complete exactly when the replay completed the instance.
    if instance.completed != state.complete {
        return Err(corrupt(format!(
            "marked complete: {}, completed by the replay: {}",
            instance.completed, state.complete
        )));
    }
    let m = state
        .marking(net)
        .map_err(|r| corrupt(format!("the replayed marking: {r}")))?;
    // The same, read from the replayed marking alone, independently of the stepper.
    let open = outbox.iter().any(|e| e.state == EntryState::Open);
    if instance.completed != is_complete(net, description, inbox, &m, &state.data, open) {
        return Err(corrupt(format!(
            "marked complete: {}, but complete in the net: {}",
            instance.completed, !instance.completed
        )));
    }
    if m != instance.marking {
        return Err(corrupt("the replay differs from the marking".to_string()));
    }
    if state.data != instance.data {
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
    if !outbox
        .iter()
        .map(|e| e.id)
        .eq(state.entries.keys().copied())
    {
        return Err(corrupt(
            "the outbox entries differ from the requests of the journal".to_string(),
        ));
    }
    for (stored, (eid, entry)) in outbox.iter().zip(&state.entries) {
        if !fits_entry(stored, entry) {
            return Err(corrupt(format!(
                "entry {eid} is {stored:?}, the replay has {entry:?}"
            )));
        }
    }
    if instance.answers != live.into_iter().collect::<Vec<_>>() {
        return Err(corrupt(
            "the inbox tokens name other entries than their records".to_string(),
        ));
    }
    if instance.messages != messages.into_iter().collect::<Vec<_>>() {
        return Err(corrupt(
            "the message tokens name other messages than their records".to_string(),
        ));
    }
    Ok(instance)
}

/// Whether the stored outbox entry `stored` is the stepper's entry `entry` with a lease that fits it (CONC-008): an
/// attempt at most the attempt limit, a lease expiry exactly from the first attempt, a result after at least one
/// attempt and a failure at the attempt limit.
fn fits_entry(stored: &OutboxEntry, entry: &exec::Entry) -> bool {
    if stored.state != entry.state {
        return false;
    }
    match (&stored.kind, &entry.kind) {
        (
            EntryKind::Timer { place, deadline },
            Kind::Timer {
                place: p,
                deadline: d,
            },
        ) => place == p && deadline == d,
        (EntryKind::Effect(s), Kind::Effect(e)) => {
            let same = s.handler == e.handler
                && s.result_place == e.result_place
                && s.failure_place == e.failure_place
                && s.attempt_limit == e.attempt_limit
                && s.lease_duration == e.lease_duration
                && s.inputs == e.inputs
                && s.results == e.results;
            let lease = s.attempt <= s.attempt_limit && s.expiry.is_some() == (s.attempt > 0);
            let outcome = match stored.state {
                EntryState::Closed(Outcome::Result) => s.attempt >= 1,
                EntryState::Closed(Outcome::Failed) => s.attempt == s.attempt_limit,
                EntryState::Closed(Outcome::Fired) => false,
                EntryState::Closed(Outcome::Withdrawn) => true,
                EntryState::Open => true,
            };
            same && lease && outcome
        }
        _ => false,
    }
}
