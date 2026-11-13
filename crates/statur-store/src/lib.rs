//! Store of Statur: the embedded SQLite store (see `docs/adr/0006-embedded-store-sqlite.md`), an in-memory model
//! store that serves as the oracle in differential tests, and a synchronous driver that runs a process instance.
//!
//! The store is part of the shell: it is tested, not proven. Both stores implement [`Store`]; a firing is one call of
//! [`Store::fire`] and, in the SQLite store, one transaction with a version check (FIRE-001, FIRE-002, STORE-003).
//!
//! - `store`: the store interface and its types;
//! - `sqlite`: the SQLite store;
//! - `profile`: the durability profiles and the one place that opens connections;
//! - `model`: the model store;
//! - `driver`: the synchronous driver and the consistency check of an instance.

pub mod driver;
pub mod model;
pub mod profile;
pub mod sqlite;
pub mod store;

pub use model::ModelStore;
pub use profile::Profile;
pub use sqlite::SqliteStore;
pub use store::{Commit, Instance, InstanceId, Store, StoreError, Version};
