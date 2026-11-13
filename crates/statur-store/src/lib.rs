//! Store of Statur: the embedded SQLite store (see `docs/adr/0006-embedded-store-sqlite.md`) and an in-memory model
//! store that serves as the oracle in differential tests.
//!
//! The store is part of the shell: it is tested, not proven. The crate holds only a scaffold so far; the store follows
//! with the first milestone of `docs/roadmap.md`.
