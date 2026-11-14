//! The store interface: process instances with a version, their markings, their journals and their outbox entries.

use statur_core::net::{
    Binding, FireError, Firing, Id, InboxError, JournalEntry, Marking, MarkingError, Net, Output,
    Timestamp, Token,
};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

/// Identity of a process instance. The store issues ids from 1 in creation order.
pub type InstanceId = u64;

/// Version of a process instance: the number of its journal records, that is of its firings and of the tokens written
/// into its inbox places. A new instance has version 0, and journal record `seq` moved the instance from version
/// `seq - 1` to `seq`.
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
    pub version: Version,
    /// The initial counts per place; replay of the journal starts from them.
    pub counts: Vec<usize>,
    pub marking: Marking,
    /// For every token of the marking that was written into an inbox place, in token id order: its id and the outbox
    /// entry it answers.
    pub answers: Vec<(Id, OutboxId)>,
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

/// What the shell adds to an effect request of the net core when it fires a transition: the handler that carries the
/// effect out, the attempt limit and the lease duration in milliseconds (CONC-008). The outbox entry keeps them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectSpec {
    pub handler: String,
    /// At least 1.
    pub attempt_limit: Attempt,
    pub lease_duration: u64,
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

/// How an outbox entry was closed: by the result or the failure token of an effect, or by the token of a timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Result,
    Failed,
    Fired,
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
    pub result: usize,
    /// The inbox place of the failure token.
    pub failure: usize,
    pub attempt_limit: Attempt,
    pub lease_duration: u64,
    /// The current attempt, 0 before the first lease.
    pub attempt: Attempt,
    /// The expiry of the lease of the current attempt; `None` exactly when `attempt` is 0.
    pub expiry: Option<Timestamp>,
}

/// A token that answers an outbox entry (STORE-010).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The result of attempt `attempt` of an effect, written at `time` (TIME-003).
    Result { attempt: Attempt, time: Timestamp },
    /// The failure of an effect after its last attempt `attempt` has expired, written at `time` (FIRE-011, CONC-008).
    Failure { attempt: Attempt, time: Timestamp },
    /// The token of a timer; it carries the deadline as its timestamp (TIME-002).
    Timer,
}

/// A journal record: a firing, or a token written into an inbox place together with the outbox entry it answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    Fire {
        transition: usize,
        binding: Binding,
    },
    Inbox {
        place: usize,
        time: Timestamp,
        answers: OutboxId,
    },
}

impl Record {
    /// The journal entry of the net core that this record replays as (FIRE-004).
    pub fn entry(&self) -> JournalEntry {
        match self {
            Record::Fire {
                transition,
                binding,
            } => JournalEntry::Fire {
                transition: *transition,
                binding: binding.clone(),
            },
            Record::Inbox { place, time, .. } => JournalEntry::Inbox {
                place: *place,
                time: *time,
            },
        }
    }
}

/// A committed firing: the version it produced, what it changed, and the outbox entries it created, one per output in
/// request order.
#[derive(Debug, PartialEq, Eq)]
pub struct Commit {
    pub version: Version,
    pub firing: Firing,
    pub entries: Vec<OutboxEntry>,
}

/// An accepted answer: the version it produced and the token it wrote.
#[derive(Debug, PartialEq, Eq)]
pub struct Accepted {
    pub version: Version,
    pub token: Token,
}

/// The store interface, implemented by the SQLite store and by the model store.
///
/// A store keeps no nets; the caller passes the net of an instance to every call that needs it. Every write is
/// atomic: it takes effect completely or not at all (STORE-001), and a write that fails changes nothing. The writes
/// are `create`, `fire`, `lease` and `answer`; both stores check the conditions of a write in the order given here,
/// so that they fail alike.
pub trait Store {
    /// Creates a process instance that starts at `start`, with the initial marking of `counts` at version 0. NET-005,
    /// NET-008
    fn create(
        &mut self,
        net: &Net,
        counts: &[usize],
        start: Timestamp,
    ) -> Result<InstanceId, StoreError>;

    /// The ids of all process instances, in increasing order.
    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError>;

    /// Loads instance `id` with its marking.
    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError>;

    /// The journal of instance `id`, in order: record `i` (from 0) produced version `i + 1`.
    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError>;

    /// Fires transition `t` of instance `id` with `binding`, if the instance still has `version` (FIRE-001,
    /// STORE-003). `effects` holds one spec per effect request of the transition, in request order. On success the
    /// consumed tokens are gone, the produced tokens are stored, one outbox entry per request is stored with the id
    /// `(id, version + 1, index)` (FIRE-009), open, and for an effect at attempt 0; the journal has the record with
    /// `seq = version + 1`, and the instance has version `version + 1`. Of FIRE-002 the instance data are missing
    /// still.
    ///
    /// Fails, in this order: `NoInstance`; `Stale`; `WrongNet`; the errors of the net core (`NotEnabled`,
    /// `IdsExhausted`, `DeadlineOverflow`); `OutOfRange` if a new id is above `MAX_STORED`; `WrongEffects` if
    /// `effects` does not have one spec per effect request or a spec has attempt limit 0; `OutOfRange` if a
    /// deadline, a lease duration or the new version is above `MAX_STORED`.
    fn fire(
        &mut self,
        net: &Net,
        id: InstanceId,
        version: Version,
        t: usize,
        binding: Binding,
        effects: &[EffectSpec],
    ) -> Result<Commit, StoreError>;

    /// Writes the lease of the next attempt of the effect in entry `entry` (STORE-009): moves the entry from attempt
    /// `attempt` to `attempt + 1`, with the lease expiring at `expiry`, if the entry is open, still has attempt
    /// `attempt`, and `attempt` is below its attempt limit. It changes neither the marking nor the version and appends
    /// no journal record. Returns the updated entry.
    ///
    /// Fails, in this order: `OutOfRange` if `expiry` is above `MAX_STORED`; `NoEntry`; `WrongKind` for a timer;
    /// `EntryClosed`; `StaleAttempt` if the entry has another attempt; `AttemptLimit` if `attempt` is the attempt
    /// limit.
    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        expiry: Timestamp,
    ) -> Result<OutboxEntry, StoreError>;

    /// Accepts the token `answer` for outbox entry `entry` (STORE-010, FIRE-007): writes the token into the result
    /// place, the failure place or the timer's place, appends the journal record, increments the version current in
    /// this transaction (STORE-003) and closes the entry, all in one transaction. A result or failure token carries
    /// `time`, a timer token the deadline. A result is accepted only for the current attempt; a failure only for the
    /// current attempt when it is the last one.
    ///
    /// Fails, in this order: `OutOfRange` if `time` is above `MAX_STORED`; `NoEntry`; `WrongKind` if the answer does
    /// not fit the kind of the entry; `EntryClosed` (a duplicate); `StaleAttempt` if the attempt is not the current
    /// one or is 0; `AttemptLimit` for a failure before the last attempt; `WrongNet`; `IdsExhausted` if the token
    /// needs an id above `Id::MAX`; `OutOfRange` if the new id or the new version is above `MAX_STORED`.
    fn answer(
        &mut self,
        net: &Net,
        entry: OutboxId,
        answer: Answer,
    ) -> Result<Accepted, StoreError>;

    /// The outbox entries of instance `id`, open and closed, in id order.
    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError>;

    /// The outbox scan (FIRE-006, CONC-009): the open outbox entries of all instances, in id order.
    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError>;
}

#[derive(Debug)]
pub enum StoreError {
    /// There is no instance with this id.
    NoInstance(InstanceId),
    /// The instance has another version than the caller expected: the caller's view is stale. STORE-003
    Stale {
        expected: Version,
        actual: Version,
    },
    /// The initial counts do not have the place count of the net, or the net does not fit the stored instance.
    WrongNet,
    /// The transition does not exist, or the binding does not enable it. NET-003
    NotEnabled,
    /// The net core cannot issue the ids the firing, the inbox token or the initial marking needs.
    IdsExhausted,
    /// The deadline of a timer request lies above the range of a timestamp. NET-008
    DeadlineOverflow,
    /// A token id, place, transition, count, version, duration or timestamp is above `MAX_STORED`.
    OutOfRange,
    /// The effect specs of a firing do not match the effect requests of the transition.
    WrongEffects,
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
    /// A lease beyond the attempt limit, or a failure before the last attempt. CONC-008
    AttemptLimit(OutboxId),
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
    /// A commit or a sync failed. Whether the write took effect is unknown, and the store has stopped. STORE-005
    Commit(rusqlite::Error),
    /// An earlier commit failed; the store accepts no further calls. STORE-005
    Stopped,
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::NoInstance(id) => write!(f, "no process instance {id}"),
            StoreError::Stale { expected, actual } => {
                write!(
                    f,
                    "stale version: expected {expected}, the instance has {actual}"
                )
            }
            StoreError::WrongNet => write!(f, "the net does not fit"),
            StoreError::NotEnabled => write!(f, "the binding does not enable the transition"),
            StoreError::IdsExhausted => write!(f, "token ids exhausted"),
            StoreError::DeadlineOverflow => write!(f, "a timer deadline is out of range"),
            StoreError::OutOfRange => write!(f, "a value is above the range of the store"),
            StoreError::WrongEffects => {
                write!(f, "the effect specs do not match the effect requests")
            }
            StoreError::NoEntry(e) => write!(f, "no outbox entry {e}"),
            StoreError::WrongKind(e) => write!(f, "the write does not fit outbox entry {e}"),
            StoreError::EntryClosed(e) => write!(f, "outbox entry {e} is closed"),
            StoreError::StaleAttempt { expected, actual } => write!(
                f,
                "stale attempt: expected {expected}, the effect has {actual}"
            ),
            StoreError::AttemptLimit(e) => {
                write!(f, "outbox entry {e} is not at the fitting attempt limit")
            }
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
            StoreError::Commit(e) => write!(f, "commit failed, the store stopped: {e}"),
            StoreError::Stopped => write!(f, "the store stopped after a failed commit"),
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

// ---- Rules shared by both stores ----
//
// The functions below decide what a write does; both stores apply them, the model store to its maps and the SQLite
// store inside its transaction, where conditional updates enforce them once more. Sharing them keeps the two stores
// from drifting apart on the rules, which are checked by the unit tests below; the differential tests then check what
// each store adds: persistence, encoding, atomicity and the rules applied to the stored data.

/// The outbox entries that a firing of instance `id`, producing version `position`, creates from its outputs: one per
/// output, open, effects at attempt 0. `effects` holds one spec per effect output, in order.
pub(crate) fn new_entries(
    id: InstanceId,
    position: Version,
    outputs: &[Output],
    effects: &[EffectSpec],
) -> Result<Vec<OutboxEntry>, StoreError> {
    let wanted = outputs
        .iter()
        .filter(|o| matches!(o, Output::Effect { .. }))
        .count();
    if wanted != effects.len() || effects.iter().any(|s| s.attempt_limit == 0) {
        return Err(StoreError::WrongEffects);
    }
    let mut specs = effects.iter();
    let mut entries = Vec::with_capacity(outputs.len());
    for o in outputs {
        let (index, kind) = match *o {
            Output::Effect {
                index,
                result,
                failure,
            } => {
                let spec = specs.next().ok_or(StoreError::WrongEffects)?;
                check_stored(spec.lease_duration)?;
                (
                    index,
                    EntryKind::Effect(Effect {
                        handler: spec.handler.clone(),
                        result,
                        failure,
                        attempt_limit: spec.attempt_limit,
                        lease_duration: spec.lease_duration,
                        attempt: 0,
                        expiry: None,
                    }),
                )
            }
            Output::Timer {
                index,
                place,
                deadline,
            } => {
                check_stored(deadline)?;
                (index, EntryKind::Timer { place, deadline })
            }
        };
        entries.push(OutboxEntry {
            id: OutboxId {
                instance: id,
                position,
                index,
            },
            state: EntryState::Open,
            kind,
        });
    }
    Ok(entries)
}

impl OutboxEntry {
    /// The entry after a lease of attempt `attempt + 1` expiring at `expiry` (STORE-009), or why there is none. The
    /// caller checks the range of `expiry` and the existence of the entry first.
    pub(crate) fn leased(
        &self,
        attempt: Attempt,
        expiry: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        let EntryKind::Effect(effect) = &self.kind else {
            return Err(StoreError::WrongKind(self.id));
        };
        if self.state != EntryState::Open {
            return Err(StoreError::EntryClosed(self.id));
        }
        if effect.attempt != attempt {
            return Err(StoreError::StaleAttempt {
                expected: attempt,
                actual: effect.attempt,
            });
        }
        if attempt >= effect.attempt_limit {
            return Err(StoreError::AttemptLimit(self.id));
        }
        Ok(OutboxEntry {
            kind: EntryKind::Effect(Effect {
                attempt: attempt + 1,
                expiry: Some(expiry),
                ..effect.clone()
            }),
            ..self.clone()
        })
    }

    /// Where `answer` puts its token, with which timestamp, and with which outcome it closes the entry (STORE-010), or
    /// why it is refused. The caller checks the range of the time and the existence of the entry first.
    pub(crate) fn answered_by(
        &self,
        answer: Answer,
    ) -> Result<(usize, Timestamp, Outcome), StoreError> {
        match (&self.kind, answer) {
            (EntryKind::Timer { place, deadline }, Answer::Timer) => {
                self.check_open()?;
                Ok((*place, *deadline, Outcome::Fired))
            }
            (EntryKind::Effect(effect), Answer::Result { attempt, time })
            | (EntryKind::Effect(effect), Answer::Failure { attempt, time }) => {
                self.check_open()?;
                if attempt == 0 || attempt != effect.attempt {
                    return Err(StoreError::StaleAttempt {
                        expected: attempt,
                        actual: effect.attempt,
                    });
                }
                if matches!(answer, Answer::Result { .. }) {
                    Ok((effect.result, time, Outcome::Result))
                } else if attempt == effect.attempt_limit {
                    Ok((effect.failure, time, Outcome::Failed))
                } else {
                    Err(StoreError::AttemptLimit(self.id))
                }
            }
            _ => Err(StoreError::WrongKind(self.id)),
        }
    }

    fn check_open(&self) -> Result<(), StoreError> {
        match self.state {
            EntryState::Open => Ok(()),
            EntryState::Closed(_) => Err(StoreError::EntryClosed(self.id)),
        }
    }
}

/// The time an answer names, if any; both stores check it against the stored range before anything else.
pub(crate) fn answer_time(answer: Answer) -> Option<Timestamp> {
    match answer {
        Answer::Result { time, .. } | Answer::Failure { time, .. } => Some(time),
        Answer::Timer => None,
    }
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

    fn effect(attempt: Attempt, limit: Attempt, state: EntryState) -> OutboxEntry {
        OutboxEntry {
            id: OutboxId {
                instance: 1,
                position: 1,
                index: 0,
            },
            state,
            kind: EntryKind::Effect(Effect {
                handler: "h".to_string(),
                result: 1,
                failure: 2,
                attempt_limit: limit,
                lease_duration: 10,
                attempt,
                expiry: if attempt == 0 { None } else { Some(5) },
            }),
        }
    }

    fn timer(state: EntryState) -> OutboxEntry {
        OutboxEntry {
            kind: EntryKind::Timer {
                place: 3,
                deadline: 7,
            },
            ..effect(0, 1, state)
        }
    }

    // STORE-009, CONC-008: a lease moves an open effect from attempt n to n + 1 below the limit, and nothing else.
    #[test]
    fn a_lease_needs_an_open_effect_at_its_attempt_below_the_limit() {
        let open = effect(1, 2, EntryState::Open);
        let EntryKind::Effect(leased) = open.leased(1, 99).unwrap().kind else {
            panic!("an effect");
        };
        assert_eq!((leased.attempt, leased.expiry), (2, Some(99)));
        assert!(matches!(
            open.leased(0, 99),
            Err(StoreError::StaleAttempt {
                expected: 0,
                actual: 1
            })
        ));
        assert!(matches!(
            effect(2, 2, EntryState::Open).leased(2, 99),
            Err(StoreError::AttemptLimit(_))
        ));
        assert!(matches!(
            effect(1, 2, EntryState::Closed(Outcome::Result)).leased(1, 99),
            Err(StoreError::EntryClosed(_))
        ));
        assert!(matches!(
            timer(EntryState::Open).leased(0, 99),
            Err(StoreError::WrongKind(_))
        ));
    }

    // STORE-010, FIRE-007, FIRE-011: only an open entry and its current attempt are answered; a failure only at the
    // last attempt; a timer token carries the deadline.
    #[test]
    fn an_answer_needs_an_open_entry_and_the_current_attempt() {
        let open = effect(1, 2, EntryState::Open);
        let result = |attempt| Answer::Result { attempt, time: 4 };
        let failure = |attempt| Answer::Failure { attempt, time: 4 };
        assert_eq!(
            open.answered_by(result(1)).unwrap(),
            (1, 4, Outcome::Result)
        );
        assert!(matches!(
            open.answered_by(result(2)),
            Err(StoreError::StaleAttempt { .. })
        ));
        assert!(matches!(
            effect(0, 2, EntryState::Open).answered_by(result(0)),
            Err(StoreError::StaleAttempt { .. })
        ));
        assert!(matches!(
            open.answered_by(failure(1)),
            Err(StoreError::AttemptLimit(_))
        ));
        assert_eq!(
            effect(2, 2, EntryState::Open)
                .answered_by(failure(2))
                .unwrap(),
            (2, 4, Outcome::Failed)
        );
        assert!(matches!(
            effect(1, 2, EntryState::Closed(Outcome::Result)).answered_by(result(1)),
            Err(StoreError::EntryClosed(_))
        ));
        assert!(matches!(
            open.answered_by(Answer::Timer),
            Err(StoreError::WrongKind(_))
        ));
        assert_eq!(
            timer(EntryState::Open).answered_by(Answer::Timer).unwrap(),
            (3, 7, Outcome::Fired)
        );
        assert!(matches!(
            timer(EntryState::Open).answered_by(result(1)),
            Err(StoreError::WrongKind(_))
        ));
        assert!(matches!(
            timer(EntryState::Closed(Outcome::Fired)).answered_by(Answer::Timer),
            Err(StoreError::EntryClosed(_))
        ));
    }
}
