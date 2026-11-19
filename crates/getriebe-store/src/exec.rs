//! The reference stepper: the execution of a deployed process as one transition system (`docs/spec/execution.md`),
//! written as functions on the state of an instance, without a store, a clock or a crash.
//!
//! A deployed process is a net, its description and the kinds of its inbox places (EXEC-001). The state of an instance
//! (EXEC-002) is its marking, its instance data, its outbox entries with their state, the ids of the messages it has
//! accepted, and whether it is complete. The steps are the creation (EXEC-008, [`State::create`]), a firing
//! (EXEC-003, EXEC-004), an answer (EXEC-005) and a message (EXEC-006), each with the time and values it carries
//! ([`Step`], [`step`]). A firing resets the places its transition names (NET-010) and closes the entries that answer
//! into them with the outcome `withdrawn` (FIRE-012); the cancel of a scope is such a firing, whose reset places are
//! the places of the scope, ordinary ones among them (EXEC-004). The completion is part of the step that leaves an
//! instance complete (EXEC-007); tokens in message places do not keep it from completing. A step that is not possible
//! returns the reason ([`Refusal`]) and changes nothing.
//!
//! The model store keeps its instances as such states and runs its writes through [`State::create`],
//! [`State::fire`], [`State::answer`] and [`State::message`], with the writes and effect specs its caller computed; it
//! adds what the stepper leaves out: versions and their check, leases and attempts, the journal and the instance ids.
//! `driver::check` replays the journal of a stored instance through the stepper and compares. The model check of a
//! process (`getriebe-check`) explores the states this module reaches.
//!
//! The stepper names outbox entries as the stores do (FIRE-009), so it counts the records of the run
//! ([`State::position`]: one per firing, per accepted token or message and the completion), and it keeps numbers in
//! the range of the store (`MAX_STORED`), so that it refuses the same steps as the stores and in the same order.

use crate::data::{Data, DataError, DataSchema, Value, Writes, apply_writes};
use crate::deploy::InboxKind;
use crate::driver::Description;
use crate::expr::EvalError;
use crate::store::{
    Aliases, Attempt, EffectSpec, EntryState, InstanceId, MAX_STORED, Message, OutboxId, Outcome,
    StoreError, Version,
};
use getriebe_core::net::{
    Binding, FireError, Firing, Id, InboxError, Marking, MarkingError, Net, Output, Timestamp,
    Token,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The kinds of the inbox places of a deployed process, by place (EXEC-001): which places are message places, with
/// their names and the variables a message may write.
pub type Inbox = BTreeMap<usize, InboxKind>;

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
    /// The ids of the messages the instance has accepted (STORE-012).
    pub messages: BTreeSet<String>,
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

/// The effect of an outbox entry: its spec in the description (EXEC-001), its places, the copy of its input variables
/// after the writes of the firing that requested it, under their aliases (FIRE-010, DATA-009), and its result
/// variables by their aliases: per alias the variable behind it (FIRE-011).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effect {
    pub handler: String,
    pub result_place: usize,
    pub failure_place: usize,
    pub attempt_limit: Attempt,
    pub lease_duration: u64,
    pub inputs: BTreeMap<String, Option<Value>>,
    pub results: BTreeMap<String, String>,
}

/// A step of an instance that exists: a firing of a transition with a binding (EXEC-004), an answer to one of its
/// outbox entries (EXEC-005), or a message from outside with its name, id, time and values (EXEC-006). The creation is
/// [`State::create`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Fire { transition: usize, binding: Binding },
    Answer { entry: OutboxId, reply: Reply },
    Message(Message),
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
    Messaged(Messaged),
}

/// What a firing changed: the position it reached, the firing of the net core, the writes of its data function, the
/// outbox entries it created, one per request in request order, the entries it closed with the outcome `withdrawn`, in
/// id order (FIRE-012), and whether it completed the instance, with the completion at `position + 1` (EXEC-007).
#[derive(Debug, PartialEq, Eq)]
pub struct Fired {
    pub position: Version,
    pub firing: Firing,
    pub writes: Writes,
    pub entries: Vec<OutboxId>,
    pub withdrawn: Vec<OutboxId>,
    pub completed: bool,
}

/// What a message changed: the position it reached, the token it wrote with its place, and the values it wrote.
#[derive(Debug, PartialEq, Eq)]
pub struct Messaged {
    pub position: Version,
    pub token: Token,
    pub place: usize,
    pub values: Data,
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
    /// The instance has accepted a message with this id (STORE-012).
    Duplicate(String),
    /// The process has no message place for this name (STORE-012).
    NoMessagePlace(String),
    /// The message place of this name holds a token (EXEC-006).
    MessageWaiting(String),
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
            Refusal::Duplicate(m) => write!(f, "message {m:?} has been accepted already"),
            Refusal::NoMessagePlace(n) => write!(f, "no message place for the name {n:?}"),
            Refusal::MessageWaiting(n) => write!(f, "a message {n:?} waits already"),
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
            Refusal::Duplicate(m) => StoreError::Duplicate(m),
            Refusal::NoMessagePlace(n) => StoreError::NoMessagePlace(n),
            Refusal::MessageWaiting(n) => StoreError::MessageWaiting(n),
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

/// The instance data after `writes`, if they pass the check (DATA-002): each write in name order must be one of
/// `allowed` if given (the variables of a message name, DATA-007; `NotResult`) and be declared by `schema`; a value
/// must have its declared type, lie in its domain and fit the limit of a value; an unset write checks only the
/// declaration. Then, if anything is written, the values of the instance must fit the limit of an instance.
pub fn check_writes(
    schema: &DataSchema,
    data: &Data,
    writes: &Writes,
    allowed: Option<&BTreeSet<String>>,
) -> Result<Data, DataError> {
    for (name, value) in writes {
        if allowed.is_some_and(|r| !r.contains(name)) {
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

/// Whether the marking `m` has no token outside the message places of `inbox` (EXEC-007).
fn only_messages(inbox: &Inbox, m: &Marking) -> bool {
    m.token_slice()
        .iter()
        .all(|k| matches!(inbox.get(&k.place), Some(InboxKind::Message { .. })))
}

/// The pure step: the state after `step` from `state`, with what it changed, or the reason why it is not possible.
/// A firing takes the writes of the data function and the effect specs of `description`; see [`State::apply`].
pub fn step(
    net: &Net,
    description: &Description,
    inbox: &Inbox,
    state: &State,
    step: &Step,
) -> Result<(State, Change), Refusal> {
    let mut next = state.clone();
    let change = next.apply(net, description, inbox, step)?;
    Ok((next, change))
}

impl State {
    /// The creation step (EXEC-008): a state of instance `instance` with the initial marking of `counts`, every token
    /// stamped with `start` (NET-005, NET-008), the start data `data` (DATA-007), no outbox entry and no message id,
    /// at position 0. If that state is complete, the creation completes it, at position 1 (EXEC-007).
    ///
    /// Refuses, in this order: `WrongNet` and `IdsExhausted` from the net core; `OutOfRange` if the next id or `start`
    /// is above `MAX_STORED`; `Data` if the start data fail the check.
    pub fn create(
        net: &Net,
        description: &Description,
        inbox: &Inbox,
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
            messages: BTreeSet::new(),
            position: 0,
            complete: false,
        };
        if state.completable(net, description, inbox, &marking) {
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

    /// Whether the state, with its marking `m`, is complete (EXEC-007): no token outside the message places, no open
    /// outbox entry and no enabled transition.
    fn completable(
        &self,
        net: &Net,
        description: &Description,
        inbox: &Inbox,
        m: &Marking,
    ) -> bool {
        only_messages(inbox, m)
            && self.entries.values().all(|e| e.state != EntryState::Open)
            && quiescent(net, description, m, &self.data)
    }

    /// Applies `step` in place; on a refusal the state is unchanged. A firing must be possible in the sense of
    /// EXEC-003 with the given binding: it computes its writes with the data function of `description` and takes the
    /// effect specs of the transition from it (see [`State::fire`] for the rest). An answer is [`State::answer`], a
    /// message [`State::message`].
    ///
    /// A firing refuses, in this order: `Complete`; `Malformed`; the errors of the net core (`NotEnabled`,
    /// `IdsExhausted`, `DeadlineOverflow`); `OutOfRange` for a new id; `Unevaluable` and `Guard` for the guard,
    /// `DataFunction` for the data function; then as [`State::fire`].
    pub fn apply(
        &mut self,
        net: &Net,
        description: &Description,
        inbox: &Inbox,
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
                    inbox,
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
            Step::Message(message) => self
                .message(net, description, inbox, message)
                .map(Change::Messaged),
        }
    }

    /// The firing step (EXEC-004) with given effect specs and writes, as a store fires: transition `transition` with
    /// `binding` through the net core (NET-003, NET-010), the writes `writes` (DATA-003), one open outbox entry per
    /// request with the id `(instance, position + 1, index)` (FIRE-009) and, for an effect, its spec and the copy of
    /// its input variables after the writes (FIRE-010). Every entry that was open before and answers into a place the
    /// transition resets is closed with the outcome `withdrawn` (FIRE-012). If the instance is complete then, the step
    /// completes it (EXEC-007). The guards and data functions of `description` count only for that completion; its
    /// schema checks the writes.
    ///
    /// Refuses, in this order: `Complete`; `Malformed`; the errors of the net core (`NotEnabled`, `IdsExhausted`,
    /// `DeadlineOverflow`); `OutOfRange` if a new id is above `MAX_STORED` or the position cannot grow; `WrongEffects`;
    /// `OutOfRange` if a deadline, a lease duration or the new position is above `MAX_STORED`; `Data` if the writes
    /// fail the check (DATA-002); `OutOfRange` if the position of the completion is above `MAX_STORED`.
    #[allow(clippy::too_many_arguments)]
    pub fn fire(
        &mut self,
        net: &Net,
        description: &Description,
        inbox: &Inbox,
        transition: usize,
        binding: Binding,
        effects: &[EffectSpec],
        writes: &Writes,
    ) -> Result<Fired, Refusal> {
        self.fire_with(
            net,
            description,
            inbox,
            transition,
            binding,
            effects,
            |_| Ok(writes.clone()),
        )
    }

    /// The firing step, with the writes computed by `writes` from the instance data before the step, after the net
    /// core has accepted the binding.
    #[allow(clippy::too_many_arguments)]
    fn fire_with(
        &mut self,
        net: &Net,
        description: &Description,
        inbox: &Inbox,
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
        let declared = |names: &Aliases| names.keys().all(|n| schema.variables.contains_key(n));
        let effect_outputs = firing
            .outputs
            .iter()
            .filter(|o| matches!(o, Output::Effect { .. }))
            .count();
        if effect_outputs != effects.len()
            || effects.iter().any(|s| {
                s.attempt_limit < 1
                    || !declared(&s.inputs)
                    || !declared(&s.results)
                    || !s.aliases_valid()
            })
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
                                .map(|(n, alias)| (alias.clone(), written.get(n).cloned()))
                                .collect(),
                            results: spec
                                .results
                                .iter()
                                .map(|(n, alias)| (alias.clone(), n.clone()))
                                .collect(),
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
        // FIRE-012: the entries open before the firing that answer into a place it resets.
        let reset = &net.transitions()[transition].withdraw;
        let withdrawn: Vec<OutboxId> = self
            .entries
            .iter()
            .filter(|(_, e)| e.state == EntryState::Open && e.answers_into(reset))
            .map(|(id, _)| *id)
            .collect();
        // The open entries after the firing are those before it that it does not close, and those it creates.
        let completes = created.is_empty()
            && only_messages(inbox, &marking)
            && self
                .entries
                .iter()
                .all(|(id, e)| e.state != EntryState::Open || withdrawn.contains(id))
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
        for id in &withdrawn {
            if let Some(e) = self.entries.get_mut(id) {
                e.state = EntryState::Closed(Outcome::Withdrawn);
            }
        }
        self.entries.extend(created);
        self.position = completion.unwrap_or(position);
        self.complete = completes;
        Ok(Fired {
            position,
            firing,
            writes,
            entries: ids,
            withdrawn,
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
                (e.failure_place, *time, Outcome::Failed, None)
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
        // DATA-009: a result comes under aliases and is written into the variables behind them.
        let writes = match (reply, results) {
            (Reply::Result { values, .. }, Some(results)) => {
                let mut writes = Writes::new();
                for (alias, v) in values {
                    let variable = results
                        .get(alias)
                        .ok_or_else(|| Refusal::Data(DataError::NotResult(alias.clone())))?;
                    writes.insert(variable.clone(), Some(v.clone()));
                }
                writes
            }
            _ => Writes::new(),
        };
        let data =
            check_writes(&description.schema, &self.data, &writes, None).map_err(Refusal::Data)?;
        let values: Data = writes
            .into_iter()
            .filter_map(|(n, v)| v.map(|v| (n, v)))
            .collect();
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

    /// The place of the message name `name` in `inbox` and the variables a message of it writes, or `NoMessagePlace`.
    fn message_place<'a>(
        inbox: &'a Inbox,
        name: &str,
    ) -> Result<(usize, &'a BTreeSet<String>), Refusal> {
        inbox
            .iter()
            .find_map(|(&p, k)| match k {
                InboxKind::Message { name: n, writes } if n == name => Some((p, writes)),
                _ => None,
            })
            .ok_or_else(|| Refusal::NoMessagePlace(name.to_string()))
    }

    /// The message step (EXEC-006, STORE-012): writes a token with the time of `message` into the message place of its
    /// name (NET-009), writes its values (DATA-007) and remembers its id. A message never completes an instance: it
    /// adds a token and enables no step that completes by itself (FIRE-008). The schema of `description` checks the
    /// values, and a value of a variable that the message name does not write fails with `NotMessage`. A message whose
    /// id was accepted before is no step, whatever else is the case, also on a complete instance.
    ///
    /// Refuses, in this order: `Duplicate` if the id has been accepted; `OutOfRange` if the time is above `MAX_STORED`;
    /// `Complete`; `NoMessagePlace`; `MessageWaiting` if the place holds a token; `Malformed`; `WrongNet` or
    /// `IdsExhausted` from the net core; `OutOfRange` if the new id or the new position is above `MAX_STORED`; `Data`
    /// if the values fail the check (DATA-002, DATA-007).
    pub fn message(
        &mut self,
        net: &Net,
        description: &Description,
        inbox: &Inbox,
        message: &Message,
    ) -> Result<Messaged, Refusal> {
        if self.messages.contains(&message.id) {
            return Err(Refusal::Duplicate(message.id.clone()));
        }
        bound(message.time)?;
        if self.complete {
            return Err(Refusal::Complete(self.instance));
        }
        let (place, writes) = Self::message_place(inbox, &message.name)?;
        if self.tokens.iter().any(|k| k.place == place) {
            return Err(Refusal::MessageWaiting(message.name.clone()));
        }
        let mut marking = self.marking(net)?;
        let write = marking.write_inbox(net, place, message.time)?;
        bound(marking.next_id())?;
        let position = bound(self.position.checked_add(1).ok_or(Refusal::OutOfRange)?)?;
        let data = check_writes(
            &description.schema,
            &self.data,
            &as_writes(&message.values),
            Some(writes),
        )
        .map_err(|e| match e {
            DataError::NotResult(n) => Refusal::Data(DataError::NotMessage(n)),
            e => Refusal::Data(e),
        })?;
        self.tokens = marking.token_slice().to_vec();
        self.next = marking.next_id();
        self.data = data;
        self.position = position;
        self.messages.insert(message.id.clone());
        Ok(Messaged {
            position,
            token: write.token,
            place,
            values: message.values.clone(),
        })
    }
}

impl Entry {
    /// Whether the entry answers into one of `places`: a timer into its place, an effect into its result or failure
    /// place.
    pub fn answers_into(&self, places: &[usize]) -> bool {
        match &self.kind {
            Kind::Timer { place, .. } => places.contains(place),
            Kind::Effect(e) => {
                places.contains(&e.result_place) || places.contains(&e.failure_place)
            }
        }
    }
}
