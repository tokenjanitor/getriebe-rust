//! The store interface: process instances with a version, their markings, their instance data, their journals and
//! their outbox entries.

use crate::data::{Data, DataError, Value, Writes};
use crate::deploy::{
    Bundle, Deployed, Deployment, DeploymentId, InboxKind, ProcessId, ProcessVersion, Source,
};
use crate::driver::Description;
use statur_core::net::{
    Binding, FireError, Firing, Id, InboxError, JournalEntry, Marking, MarkingError, Net,
    Timestamp, Token,
};
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;

/// Identity of a process instance. The store issues ids from 1 in creation order.
pub type InstanceId = u64;

/// Version of a process instance: the number of its journal records, that is of its firings, of the tokens written
/// into its inbox places and of its completion. A new instance has version 0, and journal record `seq` moved the
/// instance from version `seq - 1` to `seq`.
pub type Version = u64;

/// The number of an attempt of an effect, counted from 1; 0 stands for no attempt yet.
pub type Attempt = u32;

/// The highest token id, place, transition, count, version, duration or timestamp the store keeps. The SQLite store
/// keeps them in `INTEGER` columns (`i64`); the model store applies the same limit so that both behave alike.
pub const MAX_STORED: u64 = i64::MAX as u64;

/// A process instance as loaded from the store.
#[derive(Debug, PartialEq, Eq)]
pub struct Instance {
    pub id: InstanceId,
    /// The process version the instance was created from (STORE-013); it runs on its net and description.
    pub process: ProcessId,
    pub version: Version,
    /// The initial counts per place, those of the process version; replay of the journal starts from them.
    pub counts: Vec<usize>,
    /// The start data (DATA-007): the values the creation wrote. Replay starts from them.
    pub start: Data,
    pub marking: Marking,
    /// For every token of the marking that answers an outbox entry, in token id order: its id and the entry.
    pub answers: Vec<(Id, OutboxId)>,
    /// For every token of the marking that a message wrote into its message place, in token id order: its id and the
    /// message id (STORE-012).
    pub messages: Vec<(Id, String)>,
    /// The instance data: the value of every variable that has been written (DATA-001).
    pub data: Data,
    /// Whether the instance is complete: its journal ends with the completion record (FIRE-008).
    pub completed: bool,
}

/// The id of an outbox entry: the process instance, the journal position of the firing that created it (the version
/// that firing produced) and the index of its request within that firing (FIRE-009). Its text form is
/// `instance-position-index`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutboxId {
    pub instance: InstanceId,
    pub position: Version,
    pub index: usize,
}

impl fmt::Display for OutboxId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}-{}", self.instance, self.position, self.index)
    }
}

/// The text is not of the form `instance-position-index` with canonical decimal numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseOutboxIdError;

impl fmt::Display for ParseOutboxIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "not an outbox entry id of the form instance-position-index"
        )
    }
}

impl std::error::Error for ParseOutboxIdError {}

impl FromStr for OutboxId {
    type Err = ParseOutboxIdError;

    /// Parses the text form. Only canonical numbers are accepted (digits, no sign, no leading zero), so that every id
    /// has exactly one text form.
    fn from_str(text: &str) -> Result<OutboxId, ParseOutboxIdError> {
        let parts: Vec<&str> = text.split('-').collect();
        let [instance, position, index] = parts.as_slice() else {
            return Err(ParseOutboxIdError);
        };
        Ok(OutboxId {
            instance: canonical(instance).ok_or(ParseOutboxIdError)?,
            position: canonical(position).ok_or(ParseOutboxIdError)?,
            index: canonical(index).ok_or(ParseOutboxIdError)?,
        })
    }
}

/// A canonical decimal number: digits only, no sign, no leading zero.
pub(crate) fn canonical<T: FromStr>(text: &str) -> Option<T> {
    let ok = !text.is_empty()
        && text.bytes().all(|c| c.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    if ok { text.parse().ok() } else { None }
}

/// Variables of an effect request with their aliases (DATA-009): per variable the name under which the handler sees it.
pub type Aliases = BTreeMap<String, String>;

/// The aliases of variables that the handler sees under their own names, as outside a multi-instance copy (DATA-009).
pub fn own_names<S: AsRef<str>>(variables: impl IntoIterator<Item = S>) -> Aliases {
    variables
        .into_iter()
        .map(|v| (v.as_ref().to_string(), v.as_ref().to_string()))
        .collect()
}

/// What the shell adds to an effect request of the net core when it fires a transition: the handler that carries the
/// effect out, the attempt limit and the lease duration in milliseconds (CONC-008), the variables whose values the
/// effect receives (FIRE-010) and the variables its result may write (FIRE-011), each with its alias (DATA-009). The
/// outbox entry keeps them, under the aliases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectSpec {
    pub handler: String,
    /// At least 1.
    pub attempt_limit: Attempt,
    pub lease_duration: u64,
    /// The input variables with their aliases; the schema declares them.
    pub inputs: Aliases,
    /// The result variables with their aliases; the schema declares them.
    pub results: Aliases,
}

impl EffectSpec {
    /// Whether the aliases are well formed (DATA-009): none is empty, a variable that is both input and result has one
    /// alias, and no two variables of the request share an alias.
    pub fn aliases_valid(&self) -> bool {
        let mut by_variable: BTreeMap<&str, &str> = BTreeMap::new();
        let mut by_alias: BTreeMap<&str, &str> = BTreeMap::new();
        self.inputs.iter().chain(&self.results).all(|(v, a)| {
            !a.is_empty()
                && *by_variable.entry(v).or_insert(a) == a.as_str()
                && *by_alias.entry(a).or_insert(v) == v.as_str()
        })
    }
}

/// An outbox entry (FIRE-009).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxEntry {
    pub id: OutboxId,
    pub state: EntryState,
    pub kind: EntryKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryState {
    Open,
    Closed(Outcome),
}

/// How an outbox entry was closed: by the result or the failure token of an effect, by the token of a timer, or by a
/// firing that resets a place the entry answers into (FIRE-012).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Result,
    Failed,
    Fired,
    Withdrawn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Effect(Effect),
    /// A timer: its inbox place and its deadline (NET-008).
    Timer {
        place: usize,
        deadline: Timestamp,
    },
}

/// The effect of an outbox entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effect {
    pub handler: String,
    /// The inbox place of the result token.
    pub result_place: usize,
    /// The inbox place of the failure token.
    pub failure_place: usize,
    pub attempt_limit: Attempt,
    pub lease_duration: u64,
    /// The current attempt, 0 before the first lease.
    pub attempt: Attempt,
    /// The expiry of the lease of the current attempt; `None` exactly when `attempt` is 0.
    pub expiry: Option<Timestamp>,
    /// The copy of the input variables, taken after the writes of the firing that created the entry: per input
    /// variable, under its alias, its value, or `None` if it was unset (FIRE-010, DATA-009). Every attempt receives
    /// these inputs.
    pub inputs: BTreeMap<String, Option<Value>>,
    /// The result variables by their aliases: per alias the variable that a result under it writes (FIRE-011,
    /// DATA-009).
    pub results: BTreeMap<String, String>,
}

impl Effect {
    /// The writes of a result with `values` under aliases: each value written into the variable behind its alias, or
    /// `NotResult` with the first name that is no alias of a result variable (DATA-009, FIRE-011).
    pub fn result_writes(&self, values: &Data) -> Result<Writes, DataError> {
        values
            .iter()
            .map(|(alias, v)| match self.results.get(alias) {
                Some(variable) => Ok((variable.clone(), Some(v.clone()))),
                None => Err(DataError::NotResult(alias.clone())),
            })
            .collect()
    }
}

/// A token that answers an outbox entry (STORE-010).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The result of attempt `attempt` of an effect, written at `time` (TIME-003), with the values it writes into
    /// result variables of the request, each under the alias of its variable (FIRE-011, DATA-009).
    Result {
        attempt: Attempt,
        time: Timestamp,
        values: Data,
    },
    /// The failure of an effect after its last attempt `attempt` has expired, written at `time` (FIRE-011, CONC-008).
    Failure { attempt: Attempt, time: Timestamp },
    /// The token of a timer; it carries the deadline as its timestamp (TIME-002).
    Timer,
}

/// A journal record: a firing with the writes it made, unset writes included, a token written into an inbox place
/// together with the outbox entry it answers and the values written with it (DATA-004), an accepted message with its
/// place, name, id and values (STORE-012, DATA-007), or the completion of the instance (FIRE-008), which is its last
/// record. The values of a failure or a timer token are empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    Fire {
        transition: usize,
        binding: Binding,
        writes: Writes,
    },
    Inbox {
        place: usize,
        time: Timestamp,
        answers: OutboxId,
        values: Data,
    },
    Message {
        place: usize,
        time: Timestamp,
        name: String,
        message: String,
        values: Data,
    },
    Complete,
}

impl Record {
    /// The journal entry of the net core that this record replays as (FIRE-004); `None` for the completion, which
    /// changes no marking.
    pub fn entry(&self) -> Option<JournalEntry> {
        match self {
            Record::Fire {
                transition,
                binding,
                ..
            } => Some(JournalEntry::Fire {
                transition: *transition,
                binding: binding.clone(),
            }),
            Record::Inbox { place, time, .. } | Record::Message { place, time, .. } => {
                Some(JournalEntry::Inbox {
                    place: *place,
                    time: *time,
                })
            }
            Record::Complete => None,
        }
    }
}

/// Whether an instance with marking `m` of `net` and instance data `data` is complete (FIRE-008, EXEC-007), given
/// whether it has an open outbox entry: no token outside the message places of `inbox`, no open entry and no enabled
/// transition. Enabled is meant as EXEC-003 says, with the guards and data functions of `description`.
pub fn is_complete(
    net: &Net,
    description: &Description,
    inbox: &BTreeMap<usize, InboxKind>,
    m: &Marking,
    data: &Data,
    open_entry: bool,
) -> bool {
    m.token_slice()
        .iter()
        .all(|k| matches!(inbox.get(&k.place), Some(InboxKind::Message { .. })))
        && !open_entry
        && (0..net.transition_count())
            .all(|t| !m.is_enabled(net, t) || crate::exec::evaluate(description, data, t).is_err())
}

/// What a firing names: the version it was computed on, the transition, the binding, one effect spec per effect
/// request of the transition, in request order, and the writes that the data function of the transition computed
/// from the instance data at that version (DATA-003), unset writes included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FireArgs {
    pub version: Version,
    pub transition: usize,
    pub binding: Binding,
    pub effects: Vec<EffectSpec>,
    pub writes: Writes,
}

/// A committed firing: the version it produced, what it changed, the outbox entries it created, one per output in
/// request order, the entries it closed with the outcome `withdrawn` because they answer into a place it resets, in
/// id order (FIRE-012), and whether its transaction also completed the instance, with a completion record at
/// `version + 1` (FIRE-008).
#[derive(Debug, PartialEq, Eq)]
pub struct Commit {
    pub version: Version,
    pub firing: Firing,
    pub entries: Vec<OutboxEntry>,
    pub withdrawn: Vec<OutboxId>,
    pub completed: bool,
}

/// A message from outside for an instance (STORE-012, EXEC-006): its message name, its id, the values it writes
/// (DATA-007) and the time its token carries, the time of the clock read for its transaction (TIME-003).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub name: String,
    pub id: String,
    pub time: Timestamp,
    pub values: Data,
}

/// An accepted answer: the version it produced and the token it wrote.
#[derive(Debug, PartialEq, Eq)]
pub struct Accepted {
    pub version: Version,
    pub token: Token,
}

/// The store interface, implemented by the SQLite store and by the model store.
///
/// A store keeps deployments (STORE-013): every process version with its net, its initial counts and its description,
/// stored once and never changed. Every instance names the process version it was created from, and every write on it
/// uses the net and the description of that version: the net for the net core, the schema to check instance data, and
/// the guards and data functions to decide completion. Every write is atomic: it takes effect completely or not at
/// all (STORE-001), and a write that fails changes nothing. The writes are `deploy`, `create`, `fire`, `lease`,
/// `answer` and `message`; only `create`, `fire`, `answer` and `message` change instance data (DATA-003). Both stores
/// check the conditions of a write in the order given here, so that they fail alike.
///
/// A creation or a firing that leaves the instance complete (FIRE-008, EXEC-007: no token outside its message places,
/// no open outbox entry, no enabled transition, with the guards of the description) completes it in the same
/// transaction: it appends the completion record and increments the version once more (STORE-011). A complete instance
/// accepts no write: a firing and a message fail with `Completed` (a message whose id it accepted before with
/// `Duplicate`), and a lease or an answer with `EntryClosed`, since a complete instance has no open entry.
///
/// The check of instance data (DATA-002) goes through the written values in name order: for each, the name is
/// declared by the schema (`Undeclared`), the value has the declared type (`WrongType`), lies in the declared domain
/// (`OutOfDomain`) and is at most the limit of a value (`TooLarge`); an unset write checks only the name. Then, if
/// anything is written, the sum of the sizes of the instance's values after the write is at most the limit of an
/// instance (`InstanceTooLarge`). An effect result first maps its values, in alias order, from their aliases to the
/// variables behind them and fails with `NotResult` at the first name that is no alias of a result variable of the
/// request (DATA-009); the check then goes through the variables. A message checks per value that the name is one its
/// message name writes (`NotMessage`, DATA-007).
pub trait Store {
    /// Stores the deployment of `bundle` in one transaction (STORE-013, TRANS-002): every process of the bundle becomes
    /// a new process version, numbered one above the highest version of its name so far (from 1), with the next
    /// process id; the deployment keeps the sources. Returns the deployment with its versions, in the order of the
    /// processes of the bundle.
    ///
    /// Fails, in this order: `Bundle` if the bundle does not pass `Bundle::validate`; `OutOfRange` if the next id of a
    /// deployment, a process version or a version of a name is above `MAX_STORED`.
    fn deploy(&mut self, bundle: &Bundle) -> Result<Deployment, StoreError>;

    /// All process versions, in id order.
    fn processes(&mut self) -> Result<Vec<ProcessVersion>, StoreError>;

    /// The process version `id` with its compiled process, as it was deployed; `NoProcess` if there is none.
    fn process(&mut self, id: ProcessId) -> Result<Arc<Deployed>, StoreError>;

    /// The sources of deployment `id`, in path order; `NoDeployment` if there is none.
    fn sources(&mut self, id: DeploymentId) -> Result<Vec<Source>, StoreError>;

    /// Creates an instance of process version `process` that starts at `start` (EXEC-008, TRANS-002): the initial
    /// marking of the version's counts at version 0 (NET-005, NET-008), and the start data `data` as its instance data
    /// (DATA-007), kept with the instance for replay (DATA-004). If the instance is complete then, it is completed at
    /// version 1 (FIRE-008, STORE-011).
    ///
    /// Fails, in this order: `NoProcess`; `IdsExhausted`; `OutOfRange` if the next id or `start` is above
    /// `MAX_STORED`; `Data` if the start data fail the check (DATA-002).
    fn create(
        &mut self,
        process: ProcessId,
        start: Timestamp,
        data: &Data,
    ) -> Result<InstanceId, StoreError>;

    /// The ids of all process instances, in increasing order.
    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError>;

    /// Loads instance `id` with its marking and its instance data.
    fn load(&mut self, id: InstanceId) -> Result<Instance, StoreError>;

    /// The journal of instance `id`, in order: record `i` (from 0) produced version `i + 1`.
    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError>;

    /// Fires transition `fire.transition` of instance `id` with `fire.binding`, if the instance still has
    /// `fire.version` (FIRE-001, FIRE-002, STORE-003). On success the consumed tokens are gone, the produced tokens are
    /// stored, the written variables hold the values of `fire.writes`, the variables of its unset writes are unset,
    /// and the other variables keep theirs, one outbox entry per request is stored with the id
    /// `(id, version + 1, index)` (FIRE-009), open, and for an effect at attempt 0 with the handler, attempt limit,
    /// lease duration and result variables of its spec, by their aliases, and the copy of its input variables after
    /// the writes, under their aliases (FIRE-010, DATA-009); the journal has the record with `seq = version + 1` and the writes (DATA-004), and the instance has
    /// version `version + 1`. The tokens of the places that the transition resets are gone (NET-010), and every outbox
    /// entry of the instance that was open before and answers into one of them is closed with the outcome `withdrawn`
    /// (FIRE-002, FIRE-012). If the instance is complete then, the same transaction completes it: the completion
    /// record follows with `seq = version + 2`, and the instance has version `version + 2` (FIRE-008, STORE-011).
    ///
    /// The writes and effect specs are the caller's: the store checks the writes against the schema, but it does not
    /// evaluate the guard or the data function of the transition.
    ///
    /// Fails, in this order: `NoInstance`; `Completed`; `Stale`; the errors of the net core (`NotEnabled`,
    /// `IdsExhausted`, `DeadlineOverflow`); `OutOfRange` if a new id is above `MAX_STORED`; `WrongEffects` if
    /// `fire.effects` does not have one spec per effect request, a spec has attempt limit 0, a spec names a
    /// variable that the schema does not declare, or its aliases are not well formed (`EffectSpec::aliases_valid`); `OutOfRange` if a deadline, a lease duration or the new version is
    /// above `MAX_STORED`; `Data` if the writes fail the check (DATA-002); `OutOfRange` if the version of the
    /// completion is above `MAX_STORED`.
    fn fire(&mut self, id: InstanceId, fire: &FireArgs) -> Result<Commit, StoreError>;

    /// Writes the lease of the next attempt of the effect in entry `entry` (STORE-009): moves the entry from attempt
    /// `attempt` to `attempt + 1`, with the lease expiring at `now` plus the lease duration of the entry, if the entry
    /// is open, still has attempt `attempt`, and `attempt` is below its attempt limit (CONC-008). It changes neither
    /// the marking nor the version and appends no journal record. Returns the updated entry.
    ///
    /// Fails, in this order: `OutOfRange` if `now` is above `MAX_STORED`; `NoEntry`; `WrongKind` for a timer;
    /// `EntryClosed`; `StaleAttempt` if the entry has another attempt; `AttemptLimit` if `attempt` is the attempt
    /// limit; `OutOfRange` if the expiry is above `MAX_STORED`.
    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError>;

    /// Accepts the token `answer` for outbox entry `entry` (STORE-010, FIRE-007): writes the token into the result
    /// place, the failure place or the timer's place, writes the values of a result into the instance data,
    /// each into the variable behind its alias (FIRE-011, DATA-009), appends the journal record with those values under
    /// their variables (DATA-004), increments the version current in this
    /// transaction (STORE-003) and closes the entry, all in one transaction. A result or failure token carries `time`,
    /// a timer token the deadline. A result is accepted only for the current attempt; a failure only for the current
    /// attempt when it is the last one.
    ///
    /// Fails, in this order: `OutOfRange` if `time` is above `MAX_STORED`; `NoEntry`; `WrongKind` if the answer does
    /// not fit the kind of the entry; `EntryClosed` (a duplicate); `NoAttempt` if the effect has no lease yet;
    /// `StaleAttempt` if the attempt is not the current one; `AttemptLimit` for a failure before the last attempt;
    /// `IdsExhausted` if the token needs an id above `Id::MAX`; `OutOfRange` if the new id or the new version is above
    /// `MAX_STORED`; `Data` if the values of a result fail the check (FIRE-011, DATA-002).
    fn answer(&mut self, entry: OutboxId, answer: Answer) -> Result<Accepted, StoreError>;

    /// Accepts `message` for instance `id` (STORE-012, EXEC-006, DATA-007): writes a token with the time of the
    /// message into the message place of its name, writes its values into the instance data, appends the journal
    /// record with the place, name, id and values (DATA-004) and increments the version current in this transaction
    /// (STORE-003), all in one transaction. The id stays recorded in the journal, also after the completion, so a
    /// message with the same id is never accepted twice by the instance, whatever its name, and is answered as accepted
    /// before whatever else is the case. A message never completes an instance (FIRE-008).
    ///
    /// Fails, in this order: `NoInstance`; `Duplicate` if the instance has accepted a message with this id;
    /// `OutOfRange` if the time is above `MAX_STORED`; `Completed`; `NoMessagePlace` if its process version has no
    /// message place for the name; `MessageWaiting` if that place holds a token; `IdsExhausted` if the token needs an
    /// id above `Id::MAX`; `OutOfRange` if the new id or the new version is above `MAX_STORED`; `Data` if the values
    /// fail the check (DATA-002, DATA-007).
    fn message(&mut self, id: InstanceId, message: &Message) -> Result<Accepted, StoreError>;

    /// The outbox entries of instance `id`, open and closed, in id order.
    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError>;

    /// The outbox scan (FIRE-006, CONC-009): the open outbox entries of all instances, in id order.
    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError>;
}

#[derive(Debug)]
pub enum StoreError {
    /// There is no instance with this id.
    NoInstance(InstanceId),
    /// The instance is complete and accepts no write. STORE-011
    Completed(InstanceId),
    /// The instance has another version than the caller expected: the caller's view is stale. STORE-003
    Stale {
        expected: Version,
        actual: Version,
    },
    /// There is no process version with this id.
    NoProcess(ProcessId),
    /// There is no deployment with this id.
    NoDeployment(DeploymentId),
    /// The bundle of a deployment cannot be stored: the reason why it fails `Bundle::validate`. STORE-013
    Bundle(String),
    /// A stored outbox entry or token names a place that is not an inbox place of the instance's net, or tokens lie in
    /// places the net lacks: the stored data do not fit the net of the process version.
    WrongNet,
    /// The transition does not exist, or the binding does not enable it. NET-003
    NotEnabled,
    /// The net core cannot issue the ids the firing, the inbox token or the initial marking needs.
    IdsExhausted,
    /// The deadline of a timer request lies above the range of a timestamp. NET-008
    DeadlineOverflow,
    /// A token id, place, transition, count, version, duration or timestamp is above `MAX_STORED`.
    OutOfRange,
    /// The effect specs of a firing do not match the effect requests of the transition, or name an undeclared
    /// variable.
    WrongEffects,
    /// A write of instance data fails the check. DATA-002, FIRE-011
    Data(DataError),
    /// There is no outbox entry with this id.
    NoEntry(OutboxId),
    /// The write does not fit the kind of the outbox entry (a lease or an effect answer for a timer, a timer answer
    /// for an effect).
    WrongKind(OutboxId),
    /// The outbox entry is closed already. STORE-010
    EntryClosed(OutboxId),
    /// The effect has another attempt than the caller named: the caller's attempt is stale. STORE-009, STORE-010
    StaleAttempt {
        expected: Attempt,
        actual: Attempt,
    },
    /// An answer for an effect that has no attempt yet. STORE-010
    NoAttempt(OutboxId),
    /// A lease beyond the attempt limit, or a failure before the last attempt. CONC-008
    AttemptLimit(OutboxId),
    /// The instance has accepted a message with this id already. STORE-012
    Duplicate(String),
    /// The process version of the instance has no message place for this message name. STORE-012
    NoMessagePlace(String),
    /// A message of this name waits in its message place, not consumed yet. STORE-012, EXEC-006
    MessageWaiting(String),
    /// The stored data violate an invariant of the store.
    Corrupt(String),
    /// An effective pragma differs from the profile, so the store refuses to start. STORE-006
    Profile {
        pragma: &'static str,
        expected: &'static str,
        actual: String,
    },
    /// Another store holds the lock on this database.
    Locked(PathBuf),
    /// A commit or a sync failed, or a rollback. Whether the write took effect is unknown, and the store has
    /// stopped. STORE-005
    CommitFailed(rusqlite::Error),
    /// The store accepts no further calls: an earlier commit failed (STORE-005), or its store thread has ended.
    Stopped,
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::NoInstance(id) => write!(f, "no process instance {id}"),
            StoreError::Completed(id) => write!(f, "process instance {id} is complete"),
            StoreError::Stale { expected, actual } => {
                write!(
                    f,
                    "stale version: expected {expected}, the instance has {actual}"
                )
            }
            StoreError::NoProcess(id) => write!(f, "no process version {id}"),
            StoreError::NoDeployment(id) => write!(f, "no deployment {id}"),
            StoreError::Bundle(why) => write!(f, "the bundle cannot be deployed: {why}"),
            StoreError::WrongNet => write!(f, "the net does not fit"),
            StoreError::NotEnabled => write!(f, "the binding does not enable the transition"),
            StoreError::IdsExhausted => write!(f, "token ids exhausted"),
            StoreError::DeadlineOverflow => write!(f, "a timer deadline is out of range"),
            StoreError::OutOfRange => write!(f, "a value is above the range of the store"),
            StoreError::WrongEffects => {
                write!(f, "the effect specs do not match the effect requests")
            }
            StoreError::Data(e) => write!(f, "instance data: {e}"),
            StoreError::NoEntry(e) => write!(f, "no outbox entry {e}"),
            StoreError::WrongKind(e) => write!(f, "the write does not fit outbox entry {e}"),
            StoreError::EntryClosed(e) => write!(f, "outbox entry {e} is closed"),
            StoreError::StaleAttempt { expected, actual } => write!(
                f,
                "stale attempt: expected {expected}, the effect has {actual}"
            ),
            StoreError::NoAttempt(e) => write!(f, "outbox entry {e} has no attempt yet"),
            StoreError::AttemptLimit(e) => write!(
                f,
                "outbox entry {e}: a lease beyond the attempt limit or a failure before it"
            ),
            StoreError::Duplicate(m) => write!(f, "message {m:?} has been accepted already"),
            StoreError::NoMessagePlace(n) => write!(f, "no message place for the name {n:?}"),
            StoreError::MessageWaiting(n) => write!(f, "a message {n:?} waits already"),
            StoreError::Corrupt(what) => write!(f, "corrupt store: {what}"),
            StoreError::Profile {
                pragma,
                expected,
                actual,
            } => write!(
                f,
                "pragma {pragma} is {actual}, the profile requires {expected}"
            ),
            StoreError::Locked(path) => write!(f, "{} is locked by another store", path.display()),
            StoreError::CommitFailed(e) => write!(f, "commit failed, the store stopped: {e}"),
            StoreError::Stopped => write!(f, "the store has stopped"),
            StoreError::Io(e) => write!(f, "i/o error: {e}"),
            StoreError::Sqlite(e) => write!(f, "sqlite error: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

impl From<FireError> for StoreError {
    fn from(e: FireError) -> Self {
        match e {
            FireError::NotEnabled => StoreError::NotEnabled,
            FireError::IdsExhausted => StoreError::IdsExhausted,
            FireError::DeadlineOverflow => StoreError::DeadlineOverflow,
        }
    }
}

impl From<MarkingError> for StoreError {
    fn from(e: MarkingError) -> Self {
        match e {
            MarkingError::WrongNet => StoreError::WrongNet,
            MarkingError::IdsExhausted => StoreError::IdsExhausted,
            MarkingError::Malformed => StoreError::Corrupt("malformed marking".to_string()),
        }
    }
}

impl From<InboxError> for StoreError {
    fn from(e: InboxError) -> Self {
        match e {
            // The stored entry names a place that is no inbox place of this net.
            InboxError::NotInbox => StoreError::WrongNet,
            InboxError::IdsExhausted => StoreError::IdsExhausted,
        }
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

/// Converts a value to the stored range, or fails with `OutOfRange`.
pub(crate) fn to_stored(v: u64) -> Result<i64, StoreError> {
    i64::try_from(v).map_err(|_| StoreError::OutOfRange)
}

/// Checks that a value fits the stored range.
pub(crate) fn check_stored(v: u64) -> Result<(), StoreError> {
    to_stored(v).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    // FIRE-009: the text form of an outbox entry id is `instance-position-index`, and it parses back.
    #[test]
    fn outbox_ids_have_one_text_form() {
        let id = OutboxId {
            instance: 17,
            position: 42,
            index: 0,
        };
        assert_eq!(id.to_string(), "17-42-0");
        assert_eq!("17-42-0".parse(), Ok(id));
        let max = OutboxId {
            instance: u64::MAX,
            position: u64::MAX,
            index: usize::MAX,
        };
        assert_eq!(max.to_string().parse(), Ok(max));
        for text in [
            "",
            "17",
            "17-42",
            "17-42-0-1",
            "17-042-0",
            "+17-42-0",
            "17--0",
            "17-42-0 ",
            "a-1-0",
            "18446744073709551616-1-0",
        ] {
            assert_eq!(text.parse::<OutboxId>(), Err(ParseOutboxIdError), "{text}");
        }
    }
}
