//! Net core of Getriebe: places, transitions, markings, enabling, firing and journal replay.
//!
//! The crate is pure and synchronous: no I/O, no `async`, no clocks. Its functions carry Verus contracts that are
//! proven by `scripts/verify.sh` and erased by a normal `cargo build` (see `docs/adr/0005-verification-approach.md`).
//!
//! - `spec`: the abstract semantics over unbounded numbers and finite sets;
//! - `proofs`: statements about the abstract semantics;
//! - `rows`: token rows, the executable form of a marking, and their view;
//! - `net`: the executable net core over machine integers, proven against `spec`;
//! - `example`: a small example net used by tests and examples.

pub mod example;
pub mod net;
pub mod proofs;
pub mod rows;
pub mod spec;
