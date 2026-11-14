//! Store of Statur: the embedded SQLite store (see `docs/adr/0006-embedded-store-sqlite.md`), an in-memory model
//! store that serves as the oracle in differential tests, a wrapper that injects commit and sync errors, and a
//! synchronous driver that runs a process instance.
//!
//! The store is part of the shell: it is tested, not proven. Both stores implement [`Store`]; every write is one call
//! and, in the SQLite store, one transaction: a firing with its instance data, its outbox entries and a version check
//! (FIRE-001, FIRE-002, STORE-003), the lease of an attempt (STORE-009), or the token that answers an outbox entry,
//! with the values of an effect result (STORE-010, FIRE-011).
//!
//! - `data`: instance data, their schema and the errors of their check;
//! - `store`: the store interface and its types;
//! - `sqlite`: the SQLite store and its rules for outbox entries;
//! - `profile`: the durability profiles and the one place that opens connections;
//! - `model`: the model store;
//! - `fault`: fault injection at the store interface;
//! - `driver`: the synchronous driver and the consistency check of an instance.

pub mod data;
pub mod driver;
pub mod fault;
pub mod model;
pub mod profile;
pub mod sqlite;
pub mod store;

pub use data::{Data, DataError, DataSchema, Limits, Type, Value};
pub use fault::{Fault, Faulty};
pub use model::ModelStore;
pub use profile::Profile;
pub use sqlite::SqliteStore;
pub use store::{
    Accepted, Answer, Attempt, Commit, Effect, EffectSpec, EntryKind, EntryState, FireArgs,
    Instance, InstanceId, OutboxEntry, OutboxId, Outcome, Record, Store, StoreError, Version,
};
