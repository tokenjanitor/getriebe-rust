//! The store interface: process instances with a version, their markings and their journals.

use statur_core::net::{
    Binding, FireError, Firing, Id, JournalEntry, Marking, MarkingError, Net, Timestamp,
};
use std::fmt;
use std::path::PathBuf;

/// Identity of a process instance. The store issues ids from 1 in creation order.
pub type InstanceId = u64;

/// Version of a process instance: the number of committed firings. A new instance has version 0, and journal entry
/// `seq` is the firing that moved the instance from version `seq - 1` to `seq`.
pub type Version = u64;

/// The highest token id, place, transition, count, version or timestamp the store keeps. The SQLite store keeps them in
/// `INTEGER` columns (`i64`); the model store applies the same limit so that both behave alike.
pub const MAX_STORED: u64 = i64::MAX as u64;

/// A process instance as loaded from the store.
#[derive(Debug, PartialEq, Eq)]
pub struct Instance {
    pub id: InstanceId,
    pub version: Version,
    /// The initial counts per place; replay of the journal starts from them.
    pub counts: Vec<usize>,
    pub marking: Marking,
}

/// A committed firing: the version it produced and what it changed.
#[derive(Debug, PartialEq, Eq)]
pub struct Commit {
    pub version: Version,
    pub firing: Firing,
}

/// The store interface, implemented by the SQLite store and by the model store.
///
/// A store keeps no nets; the caller passes the net of an instance to every call that needs it. Every write is
/// atomic: it takes effect completely or not at all (STORE-001).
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

    /// The journal of instance `id`, in firing order. The stores write only firings so far.
    fn journal(&mut self, id: InstanceId) -> Result<Vec<JournalEntry>, StoreError>;

    /// Fires transition `t` of instance `id` with `binding`, if the instance still has `version` (FIRE-001,
    /// STORE-003; of FIRE-002 the tokens, the journal entry and the version: the store keeps no outbox entries or
    /// instance data yet, so the outputs of the firing are returned but not stored). On success the consumed tokens
    /// are gone, the produced tokens are stored, the journal
    /// has the entry with `seq = version + 1`, and the instance has version `version + 1`. On an error nothing
    /// changed.
    fn fire(
        &mut self,
        net: &Net,
        id: InstanceId,
        version: Version,
        t: usize,
        binding: Binding,
    ) -> Result<Commit, StoreError>;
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
    /// The initial counts do not have the place count of the net.
    WrongNet,
    /// The transition does not exist, or the binding does not enable it. NET-003
    NotEnabled,
    /// The net core cannot issue the ids the firing or the initial marking needs.
    IdsExhausted,
    /// The deadline of a timer request lies above the range of a timestamp. NET-008
    DeadlineOverflow,
    /// A token id, place, transition, count, version or timestamp is above `MAX_STORED`.
    OutOfRange,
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
            StoreError::WrongNet => write!(f, "the counts do not fit the net"),
            StoreError::NotEnabled => write!(f, "the binding does not enable the transition"),
            StoreError::IdsExhausted => write!(f, "token ids exhausted"),
            StoreError::DeadlineOverflow => write!(f, "a timer deadline is out of range"),
            StoreError::OutOfRange => write!(f, "a value is above the range of the store"),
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

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

/// Converts a value to the stored range, or fails with `OutOfRange`.
pub(crate) fn to_stored(v: u64) -> Result<i64, StoreError> {
    i64::try_from(v).map_err(|_| StoreError::OutOfRange)
}

/// Checks that a marking's ids fit the store: every id is below `next`, so checking `next` suffices.
pub(crate) fn check_ids_storable(next: Id) -> Result<(), StoreError> {
    to_stored(next).map(|_| ())
}
