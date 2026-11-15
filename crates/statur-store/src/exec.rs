//! The reference stepper: the execution of a deployed process as one transition system (`docs/spec/execution.md`),
//! written as functions on the state of an instance, without a store, a clock or a crash.
//!
//! A deployed process is a net and its description (EXEC-001). The state of an instance (EXEC-002) is its marking,
//! its instance data, its outbox entries with their state, and whether it is complete. The steps are the creation
//! (EXEC-008, [`State::create`]), a firing (EXEC-003, EXEC-004) and an answer (EXEC-005), each with the time and
//! values it carries ([`Step`], [`step`]). The completion is part of the step that leaves an instance complete
//! (EXEC-007). A step that is not possible returns the reason ([`Refusal`]) and changes nothing.
//!
//! The model store keeps its instances as such states and runs its writes through [`State::create`],
//! [`State::fire`] and [`State::answer`], with the writes and effect specs its caller computed; it adds what the
//! stepper leaves out: versions and their check, leases and attempts, the journal and the instance ids.
//! `driver::check` replays the journal of a stored instance through the stepper and compares. The model check of a
//! process (`statur-check`) explores the states this module reaches.
//!
//! The stepper names outbox entries as the stores do (FIRE-009), so it counts the records of the run
//! ([`State::position`]: one per firing, per accepted token and the completion), and it keeps numbers in the range
//! of the store (`MAX_STORED`), so that it refuses the same steps as the stores and in the same order.
//!
//! Not yet here: messages (EXEC-006) with the message places and the accepted message ids of a state, and the closing
//! of the outbox entries that a firing withdraws (FIRE-012). A firing removes the tokens of withdrawn places through
//! the net core (NET-010) already, but leaves their entries open; the stores do not handle withdraw yet either (the
//! model store keeps the answered entries of withdrawn tokens, the SQLite store keeps the tokens), so no net with
//! withdrawn places runs on a store.

use crate::data::{Data, DataError, DataSchema, Value, Writes, apply_writes};
use crate::driver::Description;
use crate::expr::EvalError;
use crate::store::{
    Attempt, EffectSpec, EntryState, InstanceId, MAX_STORED, OutboxId, Outcome, StoreError, Version,
};
use statur_core::net::{
    Binding, FireError, Firing, Id, InboxError, Marking, MarkingError, Net, Output, Timestamp,
    Token,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The state of an instance (EXEC-002).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    /// The id of the instance; it names its outbox entries (FIRE-009).
    pub instance: InstanceId,
    /// The tokens of the marking in id order (NET-001); see [`State::marking`].
    pub tokens: Vec<Token>,
    /// The start time of the instance (NET-008).
    pub start: Timestamp,
    /// The lowest unused token id.
    pub next: Id,
    /// The instance data: the values of the set variables (DATA-001).
    pub data: Data,
    /// The outbox entries of the instance, open and closed, by id.
    pub entries: BTreeMap<OutboxId, Entry>,
    /// The number of records of the run so far: one per firing, per accepted token and for the completion
    /// (FIRE-004). The entries of a firing are named by the position it reaches (FIRE-009); a store keeps it as the
    /// version.
    pub position: Version,
    /// Whether the instance is complete (EXEC-007).
    pub complete: bool,
}

/// An outbox entry of the stepper: its state and its request. The stepper knows no attempts and no leases; they
/// belong to the store (STORE-009, CONC-008).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub state: EntryState,
    pub kind: Kind,
}

/// The request of an outbox entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Effect(Effect),
    /// A timer: its inbox place and its deadline (NET-008).
    Timer {
        place: usize,
        deadline: Timestamp,
    },
}

/// The effect of an outbox entry: its spec in the description (EXEC-001), its places, and the copy of its input
/// variables after the writes of the firing that requested it (FIRE-010).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effect {
    pub handler: String,
    pub result_place: usize,
    pub failure_place: usize,
    pub attempt_limit: Attempt,
    pub lease_duration: u64,
    pub inputs: BTreeMap<String, Option<Value>>,
    pub results: BTreeSet<String>,
}

/// A step of an instance that exists: a firing of a transition with a binding (EXEC-004), or an answer to one of its
/// outbox entries (EXEC-005). The creation is [`State::create`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Fire { transition: usize, binding: Binding },
    Answer { entry: OutboxId, reply: Reply },
}

/// The token that answers an outbox entry (EXEC-005): the result of an effect at `time` with its values, the failure
/// of an effect at `time`, or the token of a timer, which carries the deadline as its timestamp (TIME-002). When a
/// failure or a timer token may come is the business of the effect worker (CONC-008) and the timer service; the
/// stepper has no clock and takes them whenever their entry is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Result { time: Timestamp, values: Data },
    Failure { time: Timestamp },
    Timer,
}

impl Reply {
    /// The time the reply carries, `None` for a timer.
    pub fn time(&self) -> Option<Timestamp> {
        match self {
            Reply::Result { time, .. } | Reply::Failure { time } => Some(*time),
            Reply::Timer => None,
        }
    }
}

/// What a step changed.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Fired(Fired),
    Answered(Answered),
}

/// What a firing changed: the position it reached, the firing of the net core, the writes of its data function, the
/// outbox entries it created, one per request in request order, and whether it completed the instance, with the
/// completion at `position + 1` (EXEC-007).
#[derive(Debug, PartialEq, Eq)]
pub struct Fired {
    pub position: Version,
    pub firing: Firing,
    pub writes: Writes,
    pub entries: Vec<OutboxId>,
    pub completed: bool,
}

/// What an answer changed: the position it reached, the token it wrote, into which place and with which timestamp,
/// the values it wrote and the outcome with which it closed the entry.
#[derive(Debug, PartialEq, Eq)]
pub struct Answered {
    pub position: Version,
    pub token: Token,
    pub place: usize,
    pub time: Timestamp,
    pub values: Data,
    pub outcome: Outcome,
}

/// Why a step is not possible. A step that is refused changes nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The instance is complete, and no step applies to it (EXEC-007).
    Complete(InstanceId),
    /// The counts or the state do not fit the net: another place count, or an outbox entry that answers into a place
    /// that is not an inbox place of the net.
    WrongNet,
    /// The tokens of the state are not in strictly increasing id order below `next`, or lie in places the net lacks.
    Malformed,
    /// The transition does not exist, or the binding does not enable it in the net (NET-002, NET-003).
    NotEnabled,
    /// The step needs a token id above `Id::MAX`.
    IdsExhausted,
    /// The deadline of a timer request lies above the range of a timestamp (NET-008).
    DeadlineOverflow,
    /// A token id, timestamp, deadline, lease duration or position lies above `MAX_STORED`.
    OutOfRange,
    /// The effect specs do not match the effect requests of the transition: one spec per effect request, each with an
    /// attempt limit of at least 1 and with declared variables only.
    WrongEffects,
    /// The guard of the transition does not hold (EXEC-003, DATA-005).
    Guard,
    /// The guard of the transition cannot be evaluated (EXEC-003, DATA-005).
    Unevaluable(EvalError),
    /// The data function of the transition fails (EXEC-003, DATA-003).
    DataFunction(EvalError),
    /// The writes fail the check (DATA-002, FIRE-011, DATA-007).
    Data(DataError),
    /// The instance has no outbox entry with this id.
    NoEntry(OutboxId),
    /// The reply does not fit the kind of the entry: a timer token for an effect, or a result or failure for a timer.
    WrongKind(OutboxId),
    /// The outbox entry is closed (STORE-010).
    EntryClosed(OutboxId),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Complete(id) => write!(f, "instance {id} is complete"),
            Refusal::WrongNet => write!(f, "the net does not fit"),
            Refusal::Malformed => write!(f, "the marking is malformed"),
            Refusal::NotEnabled => write!(f, "the binding does not enable the transition"),
            Refusal::IdsExhausted => write!(f, "token ids exhausted"),
            Refusal::DeadlineOverflow => write!(f, "a timer deadline is out of range"),
            Refusal::OutOfRange => write!(f, "a value is above the range of the store"),
            Refusal::WrongEffects => {
                write!(f, "the effect specs do not match the effect requests")
            }
            Refusal::Guard => write!(f, "the guard does not hold"),
            Refusal::Unevaluable(e) => write!(f, "the guard cannot be evaluated: {e}"),
            Refusal::DataFunction(e) => write!(f, "the data function fails: {e}"),
            Refusal::Data(e) => write!(f, "instance data: {e}"),
            Refusal::NoEntry(e) => write!(f, "no outbox entry {e}"),
            Refusal::WrongKind(e) => write!(f, "the reply does not fit outbox entry {e}"),
            Refusal::EntryClosed(e) => write!(f, "outbox entry {e} is closed"),
        }
    }
}

impl std::error::Error for Refusal {}

impl From<Refusal> for StoreError {
    /// The store error of a refusal. A store does not evaluate guards and data functions, so it meets their refusals
    /// only through the stepper used directly; as the transition is not enabled then (EXEC-003), they become
    /// `NotEnabled`.
    fn from(r: Refusal) -> StoreError {
        match r {
            Refusal::Complete(id) => StoreError::Completed(id),
            Refusal::WrongNet => StoreError::WrongNet,
            Refusal::Malformed => StoreError::Corrupt("malformed marking".to_string()),
            Refusal::NotEnabled
            | Refusal::Guard
            | Refusal::Unevaluable(_)
            | Refusal::DataFunction(_) => StoreError::NotEnabled,
            Refusal::IdsExhausted => StoreError::IdsExhausted,
            Refusal::DeadlineOverflow => StoreError::DeadlineOverflow,
            Refusal::OutOfRange => StoreError::OutOfRange,
            Refusal::WrongEffects => StoreError::WrongEffects,
            Refusal::Data(e) => StoreError::Data(e),
            Refusal::NoEntry(e) => StoreError::NoEntry(e),
            Refusal::WrongKind(e) => StoreError::WrongKind(e),
            Refusal::EntryClosed(e) => StoreError::EntryClosed(e),
        }
    }
}

impl From<FireError> for Refusal {
    fn from(e: FireError) -> Refusal {
        match e {
            FireError::NotEnabled => Refusal::NotEnabled,
            FireError::IdsExhausted => Refusal::IdsExhausted,
            FireError::DeadlineOverflow => Refusal::DeadlineOverflow,
        }
    }
}

impl From<MarkingError> for Refusal {
    fn from(e: MarkingError) -> Refusal {
        match e {
            MarkingError::WrongNet => Refusal::WrongNet,
            MarkingError::IdsExhausted => Refusal::IdsExhausted,
            MarkingError::Malformed => Refusal::Malformed,
        }
    }
}

impl From<InboxError> for Refusal {
    fn from(e: InboxError) -> Refusal {
        match e {
            InboxError::NotInbox => Refusal::WrongNet,
            InboxError::IdsExhausted => Refusal::IdsExhausted,
        }
    }
}

/// `v` if it lies in the range of the store, else `OutOfRange`.
fn bound(v: u64) -> Result<u64, Refusal> {
    if v > MAX_STORED {
        Err(Refusal::OutOfRange)
    } else {
        Ok(v)
    }
}

/// The instance data after `writes`, if they pass the check (DATA-002): each write in name order must be declared by
/// `schema` and, for an effect result, be one of `results` (FIRE-011); a value must have its declared type, lie in its
/// domain and fit the limit of a value; an unset write checks only the declaration. Then, if anything is written, the
/// values of the instance must fit the limit of an instance.
pub fn check_writes(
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

/// Values as writes that set them.
fn as_writes(values: &Data) -> Writes {
    values
        .iter()
        .map(|(n, v)| (n.clone(), Some(v.clone())))
        .collect()
}

/// The writes of a firing of transition `t` on the instance data `data`, if the transition may fire on them
/// (EXEC-003): its guard holds, and its data function succeeds with writes that pass the check. A transition beyond
/// the end of the description has no guard and no data function.
pub fn evaluate(description: &Description, data: &Data, t: usize) -> Result<Writes, Refusal> {
    if !description.guard(t, data).map_err(Refusal::Unevaluable)? {
        return Err(Refusal::Guard);
    }
    let writes = description.writes(t, data).map_err(Refusal::DataFunction)?;
    check_writes(&description.schema, data, &writes, None).map_err(Refusal::Data)?;
    Ok(writes)
}

/// Whether no transition of `net` is enabled in the marking `m` with the instance data `data` (EXEC-003).
fn quiescent(net: &Net, description: &Description, m: &Marking, data: &Data) -> bool {
    (0..net.transition_count())
        .all(|t| m.lowest_binding(net, t).is_none() || evaluate(description, data, t).is_err())
}

/// The pure step: the state after `step` from `state`, with what it changed, or the reason why it is not possible.
/// A firing takes the writes of the data function and the effect specs of `description`; see [`State::apply`].
pub fn step(
    net: &Net,
    description: &Description,
    state: &State,
    step: &Step,
) -> Result<(State, Change), Refusal> {
    let mut next = state.clone();
    let change = next.apply(net, description, step)?;
    Ok((next, change))
}

impl State {
    /// The creation step (EXEC-008): a state of instance `instance` with the initial marking of `counts`, every token
    /// stamped with `start` (NET-005, NET-008), the start data `data` (DATA-007), no outbox entry, at position 0. If
    /// that state is complete, the creation completes it, at position 1 (EXEC-007).
    ///
    /// Refuses, in this order: `WrongNet` and `IdsExhausted` from the net core; `OutOfRange` if the next id or `start`
    /// is above `MAX_STORED`; `Data` if the start data fail the check.
    pub fn create(
        net: &Net,
        description: &Description,
        instance: InstanceId,
        counts: &[usize],
        start: Timestamp,
        data: &Data,
    ) -> Result<State, Refusal> {
        let marking = Marking::initial(net, counts, start)?;
        bound(marking.next_id())?;
        bound(start)?;
        let data = check_writes(&description.schema, &Data::new(), &as_writes(data), None)
            .map_err(Refusal::Data)?;
        let mut state = State {
            instance,
            tokens: marking.token_slice().to_vec(),
            start,
            next: marking.next_id(),
            data,
            entries: BTreeMap::new(),
            position: 0,
            complete: false,
        };
        if state.completable(net, description, &marking) {
            state.position = 1;
            state.complete = true;
        }
        Ok(state)
    }

    /// The marking of the state in `net`.
    pub fn marking(&self, net: &Net) -> Result<Marking, Refusal> {
        Ok(Marking::from_parts(
            net,
            self.tokens.clone(),
            self.start,
            self.next,
        )?)
    }

    /// Whether transition `t` is enabled (EXEC-003): enabled in the net, with the lowest binding (NET-002), and its
    /// guard holds and its data function succeeds with writes that pass the check. Returns that binding and the
    /// writes, or why `t` is not enabled; a complete instance has no enabled transition.
    pub fn enabled(
        &self,
        net: &Net,
        description: &Description,
        t: usize,
    ) -> Result<(Binding, Writes), Refusal> {
        if self.complete {
            return Err(Refusal::Complete(self.instance));
        }
        let binding = self
            .marking(net)?
            .lowest_binding(net, t)
            .ok_or(Refusal::NotEnabled)?;
        Ok((binding, evaluate(description, &self.data, t)?))
    }

    /// Whether the state, with its marking `m`, is complete (EXEC-007): no token, no open outbox entry and no enabled
    /// transition.
    fn completable(&self, net: &Net, description: &Description, m: &Marking) -> bool {
        m.token_slice().is_empty()
            && self.entries.values().all(|e| e.state != EntryState::Open)
            && quiescent(net, description, m, &self.data)
    }

    /// Applies `step` in place; on a refusal the state is unchanged. A firing must be possible in the sense of
    /// EXEC-003 with the given binding: it computes its writes with the data function of `description` and takes the
    /// effect specs of the transition from it (see [`State::fire`] for the rest). An answer is [`State::answer`].
    ///
    /// A firing refuses, in this order: `Complete`; `Malformed`; the errors of the net core (`NotEnabled`,
    /// `IdsExhausted`, `DeadlineOverflow`); `OutOfRange` for a new id; `Unevaluable` and `Guard` for the guard,
    /// `DataFunction` for the data function; then as [`State::fire`].
    pub fn apply(
        &mut self,
        net: &Net,
        description: &Description,
        step: &Step,
    ) -> Result<Change, Refusal> {
        match step {
            Step::Fire {
                transition,
                binding,
            } => {
                let t = *transition;
                self.fire_with(
                    net,
                    description,
                    t,
                    binding.clone(),
                    description.effects(t),
                    |data| {
                        if !description.guard(t, data).map_err(Refusal::Unevaluable)? {
                            return Err(Refusal::Guard);
                        }
                        description.writes(t, data).map_err(Refusal::DataFunction)
                    },
                )
                .map(Change::Fired)
            }
            Step::Answer { entry, reply } => self
                .answer(net, description, *entry, reply)
                .map(Change::Answered),
        }
    }

    /// The firing step (EXEC-004) with given effect specs and writes, as a store fires: transition `transition` with
    /// `binding` through the net core (NET-003, NET-010), the writes `writes` (DATA-003), one open outbox entry per
    /// request with the id `(instance, position + 1, index)` (FIRE-009) and, for an effect, its spec and the copy of
    /// its input variables after the writes (FIRE-010). If the instance is complete then, the step completes it
    /// (EXEC-007). The guards and data functions of `description` count only for that completion; its schema checks
    /// the writes.
    ///
    /// Refuses, in this order: `Complete`; `Malformed`; the errors of the net core (`NotEnabled`, `IdsExhausted`,
    /// `DeadlineOverflow`); `OutOfRange` if a new id is above `MAX_STORED` or the position cannot grow; `WrongEffects`;
    /// `OutOfRange` if a deadline, a lease duration or the new position is above `MAX_STORED`; `Data` if the writes
    /// fail the check (DATA-002); `OutOfRange` if the position of the completion is above `MAX_STORED`.
    pub fn fire(
        &mut self,
        net: &Net,
        description: &Description,
        transition: usize,
        binding: Binding,
        effects: &[EffectSpec],
        writes: &Writes,
    ) -> Result<Fired, Refusal> {
        self.fire_with(net, description, transition, binding, effects, |_| {
            Ok(writes.clone())
        })
    }

    /// The firing step, with the writes computed by `writes` from the instance data before the step, after the net
    /// core has accepted the binding.
    fn fire_with(
        &mut self,
        net: &Net,
        description: &Description,
        transition: usize,
        binding: Binding,
        effects: &[EffectSpec],
        writes: impl FnOnce(&Data) -> Result<Writes, Refusal>,
    ) -> Result<Fired, Refusal> {
        if self.complete {
            return Err(Refusal::Complete(self.instance));
        }
        let schema = &description.schema;
        let mut marking = self.marking(net)?;
        let firing = marking.fire(net, transition, binding)?;
        bound(marking.next_id())?;
        let writes = writes(&self.data)?;
        let position = self.position.checked_add(1).ok_or(Refusal::OutOfRange)?;
        // One spec per effect output, in order, each with at least one attempt and with declared variables only.
        let declared =
            |names: &BTreeSet<String>| names.iter().all(|n| schema.variables.contains_key(n));
        let effect_outputs = firing
            .outputs
            .iter()
            .filter(|o| matches!(o, Output::Effect { .. }))
            .count();
        if effect_outputs != effects.len()
            || effects
                .iter()
                .any(|s| s.attempt_limit < 1 || !declared(&s.inputs) || !declared(&s.results))
        {
            return Err(Refusal::WrongEffects);
        }
        // The inputs are copied after the writes (FIRE-010); the writes are checked last.
        let mut written = self.data.clone();
        apply_writes(&mut written, &writes);
        let mut specs = effects.iter();
        let mut created = Vec::new();
        for output in &firing.outputs {
            let (index, kind) = match *output {
                Output::Timer {
                    index,
                    place,
                    deadline,
                } => (
                    index,
                    Kind::Timer {
                        place,
                        deadline: bound(deadline)?,
                    },
                ),
                Output::Effect {
                    index,
                    result,
                    failure,
                } => {
                    let spec = specs.next().ok_or(Refusal::WrongEffects)?;
                    (
                        index,
                        Kind::Effect(Effect {
                            handler: spec.handler.clone(),
                            result_place: result,
                            failure_place: failure,
                            attempt_limit: spec.attempt_limit,
                            lease_duration: bound(spec.lease_duration)?,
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
            let id = OutboxId {
                instance: self.instance,
                position,
                index,
            };
            created.push((
                id,
                Entry {
                    state: EntryState::Open,
                    kind,
                },
            ));
        }
        bound(position)?;
        let data = check_writes(schema, &self.data, &writes, None).map_err(Refusal::Data)?;
        // A firing closes no entry, so the open entries after it are those before it and those it creates.
        let completes = created.is_empty()
            && marking.token_slice().is_empty()
            && self.entries.values().all(|e| e.state != EntryState::Open)
            && quiescent(net, description, &marking, &data);
        let completion = if completes {
            Some(bound(position.checked_add(1).ok_or(Refusal::OutOfRange)?)?)
        } else {
            None
        };
        let ids = created.iter().map(|(id, _)| *id).collect();
        self.tokens = marking.token_slice().to_vec();
        self.next = marking.next_id();
        self.data = data;
        self.entries.extend(created);
        self.position = completion.unwrap_or(position);
        self.complete = completes;
        Ok(Fired {
            position,
            firing,
            writes,
            entries: ids,
            completed: completes,
        })
    }

    /// The open entry `entry` of this instance, if `reply` fits its kind. Refuses `NoEntry`, `WrongKind` and
    /// `EntryClosed`, in this order.
    pub fn answerable(&self, entry: OutboxId, reply: &Reply) -> Result<&Entry, Refusal> {
        let current = self.entries.get(&entry).ok_or(Refusal::NoEntry(entry))?;
        match (&current.kind, reply) {
            (Kind::Timer { .. }, Reply::Timer)
            | (Kind::Effect(_), Reply::Result { .. } | Reply::Failure { .. }) => {}
            _ => return Err(Refusal::WrongKind(entry)),
        }
        if current.state != EntryState::Open {
            return Err(Refusal::EntryClosed(entry));
        }
        Ok(current)
    }

    /// The answer step (EXEC-005): writes the token of `reply` into the place of the open entry `entry` (NET-009), a
    /// result or failure with its time, a timer token with the deadline (TIME-002), writes the values of a result
    /// (FIRE-011) and closes the entry with the outcome `result`, `failed` or `fired` (STORE-010). An answer never
    /// completes an instance: it adds a token (FIRE-008). The schema of `description` checks the values.
    ///
    /// Refuses, in this order: `OutOfRange` if the time is above `MAX_STORED`; `NoEntry`, `WrongKind`, `EntryClosed`
    /// (see [`State::answerable`]); `Complete` (a complete instance has no open entry, so only a state not reached by
    /// steps gets here); `Malformed`; `WrongNet` or `IdsExhausted` from the net core; `OutOfRange` if the new id or the
    /// new position is above `MAX_STORED`; `Data` if the values of a result fail the check (FIRE-011, DATA-002).
    pub fn answer(
        &mut self,
        net: &Net,
        description: &Description,
        entry: OutboxId,
        reply: &Reply,
    ) -> Result<Answered, Refusal> {
        if let Some(time) = reply.time() {
            bound(time)?;
        }
        let current = self.answerable(entry, reply)?;
        let (place, time, outcome, results) = match (&current.kind, reply) {
            (Kind::Timer { place, deadline }, Reply::Timer) => {
                (*place, *deadline, Outcome::Fired, None)
            }
            (Kind::Effect(e), Reply::Result { time, .. }) => {
                (e.result_place, *time, Outcome::Result, Some(&e.results))
            }
            (Kind::Effect(e), Reply::Failure { time }) => {
                (e.failure_place, *time, Outcome::Failed, Some(&e.results))
            }
            _ => return Err(Refusal::WrongKind(entry)),
        };
        if self.complete {
            return Err(Refusal::Complete(self.instance));
        }
        let mut marking = self.marking(net)?;
        let write = marking.write_inbox(net, place, time)?;
        bound(marking.next_id())?;
        let position = bound(self.position.checked_add(1).ok_or(Refusal::OutOfRange)?)?;
        let values = match reply {
            Reply::Result { values, .. } => values.clone(),
            _ => Data::new(),
        };
        let data = check_writes(
            &description.schema,
            &self.data,
            &as_writes(&values),
            results,
        )
        .map_err(Refusal::Data)?;
        self.tokens = marking.token_slice().to_vec();
        self.next = marking.next_id();
        self.data = data;
        self.position = position;
        if let Some(e) = self.entries.get_mut(&entry) {
            e.state = EntryState::Closed(outcome);
        }
        Ok(Answered {
            position,
            token: write.token,
            place,
            time,
            values,
            outcome,
        })
    }
}
