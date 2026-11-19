//! Shell of Getriebe: the part of the engine around the net core and the store (see `docs/architecture.md`).
//!
//! Its logic is a state machine without input and output of its own
//! (`docs/adr/0007-shell-as-sans-io-state-machine.md`), driven by threads of the standard library. The shell is
//! tested, not proven; a protocol model in Quint checks its interplay with the store and crashes
//! (`models/quint/README.md`).
//!
//! - `clock`: the injected clock, read only by the engine, never on the firing path;
//! - `machine`: the state machine: scheduler, ready hints, the firing protocol, completion and the stop;
//! - `choice`: the deterministic, weakly fair choice of the next firing of an instance;
//! - `read`: what a firing worker reads: an instance, to prepare its firing, and the scans; the stuck instances;
//! - `outbox`: the open outbox entries, handed by kind to the effect worker and the timer service;
//! - `effects`: the effect worker: leases, attempts, reports, results and failure tokens;
//! - `handler`: the handlers of effects in the same process, the pool of threads that calls them, and a fake for tests;
//! - `timers`: the timer service;
//! - `engine`: the driver on threads and channels: the engine.

pub mod check;
pub mod choice;
pub mod clock;
pub mod effects;
pub mod engine;
pub mod handler;
pub mod machine;
pub mod outbox;
pub mod read;
pub mod timers;

pub use clock::{Clock, SystemClock, TestClock};
pub use engine::{Config, Delivery, DeployError, Embedding, Engine, Rejection, Start, StartError};
pub use machine::{Command, Event, Machine, Notice};
