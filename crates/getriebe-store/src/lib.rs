//! Store of Getriebe: the embedded SQLite store (see `docs/adr/0006-embedded-store-sqlite.md`), the store thread that
//! owns its writing connection, an in-memory model store that serves as the oracle in differential tests, a wrapper
//! that injects commit and sync errors, the description of a net with a firing step for tests, and the reference
//! stepper of the execution semantics.
//!
//! The store is part of the shell: it is tested, not proven. Both stores implement [`Store`]; every write is one call
//! and, in the SQLite store, one transaction: a deployment of a compiled bundle (STORE-013), the creation of an
//! instance of a process version with its start data, a firing with its instance data, its outbox entries and a version
//! check (FIRE-001, FIRE-002, STORE-003), which completes the instance if it leaves it complete (FIRE-008, STORE-011),
//! the lease of an attempt (STORE-009), the token that answers an outbox entry, with the values of an effect result
//! (STORE-010, FIRE-011), or a message from outside with its values (STORE-012). The store thread may commit several
//! writes in one transaction, each under its own savepoint (group commit), and replies only after the commit
//! (STORE-004).
//!
//! - `data`: instance data, their schema with domains, the writes of a firing and the errors of their check;
//! - `deploy`: the compiled bundle of a deployment and the process versions it creates;
//! - `expr`: expressions over instance data, guards and data functions as lists of assignments;
//! - `exec`: the reference stepper, the execution of a deployed process as one transition system;
//! - `store`: the store interface and its types;
//! - `sqlite`: the SQLite store, its reading connections and its rules for outbox entries;
//! - `thread`: the store thread with its bounded queue and group commit;
//! - `profile`: the durability profiles and the one place that opens connections;
//! - `model`: the model store, whose instances are states of the reference stepper;
//! - `fault`: fault injection at the store interface;
//! - `driver`: the description of a net, a firing step for tests and the consistency check of an instance.

pub mod data;
pub mod deploy;
pub mod driver;
pub mod exec;
pub mod expr;
pub mod fault;
pub mod model;
pub mod profile;
pub mod sqlite;
pub mod store;
pub mod thread;

pub use data::{Data, DataError, DataSchema, Domain, Limits, Type, Value, Variable, Writes};
pub use deploy::{
    Bundle, Deployed, Deployment, DeploymentId, InboxKind, NetParts, Origin, Process, ProcessId,
    ProcessVersion, Source,
};
pub use fault::{Fault, Faulty};
pub use model::ModelStore;
pub use profile::Profile;
pub use sqlite::{Reader, SqliteStore};
pub use store::{
    Accepted, Aliases, Answer, Attempt, Commit, Effect, EffectSpec, EntryKind, EntryState,
    FireArgs, Instance, InstanceId, Message, OutboxEntry, OutboxId, Outcome, Record, Store,
    StoreError, Version, own_names,
};
pub use thread::{
    Closed, Config, Ended, GroupStore, Reply, Stats, StoreHandle, StoreThread, Write,
};
