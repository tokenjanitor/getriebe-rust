# Verification approach: Rust with Verus for the net core, Quint for the protocol

The net core (marking, enabling, firing, journal replay) is pure, synchronous Rust code, proven with
[Verus](https://github.com/verus-lang/verus): the proofs sit in the code and are erased by a normal `cargo build`. The
shell around it (store access, the transaction of a firing, effects, timers, workers, delivery of messages) is ordinary
Rust around a state machine without input and output of its own ([ADR 0007](0007-shell-as-sans-io-state-machine.md)) and
is tested, not proven. The interplay of shell, store and crashes over time is described by a separate protocol model in
[Quint](https://github.com/informalsystems/quint), model-checked against the guarantees of [ADR
0003](0003-durability-model.md) and [ADR 0004](0004-concurrency-and-messaging-model.md), and used to drive tests of the
shell (model-based testing).

A comparison spike implemented the same small net core with the same eleven properties (enabling, firing only when
enabled, a weighted-sum invariant, replay equals the live marking, stale and repeated records are ignored, in-place
firing, a runnable example) in Verus, Lean 4, Dafny, Rust with Aeneas and Rust with Creusot. All five proved
everything, so provability did not decide. We chose Verus because it proves the executable code itself with machine
integers, keeps the contracts visible at the functions, needed the least effort among the Rust options, has the
broadest base of contributors and industrial users, and offers a growth path to concurrency, crash consistency and
refinement. We chose Quint over TLA+ for its type checker, a simulator that needs no JVM, and model-based testing; it
compiles to TLA+, so the model is not locked in.

## Considered options

- **Lean 4 for everything:** smallest trusted base and the most compact specification, but the shell would also be in
  Lean, and its proofs used unbounded numbers instead of machine integers.
- **Rust with Aeneas (proofs in Lean over code extracted from Rust):** the core stays plain Rust and the proofs are
  kernel-checked, but it took the most effort, needs a heavy toolchain, publishes nightly builds only, and the
  translation from Rust to Lean is not mechanically verified.
- **Dafny:** the smoothest proofs, but no stable release for more than a year and a runtime that reaches its end of
  life.
- **Creusot:** builds with plain `cargo` like Verus, but relies on four SMT solvers and gave little feedback on failed
  goals; no advantage over Verus for our criteria.
- **A verified model with conformance tests against unverified code:** rejected, because the executable net core itself
  should be proven.

## Trusted base

Each item is assumed, not proven:

- the store contract (atomic commit, durability, isolation per process instance), including the file system it relies
  on; the assumptions of the embedded store are listed in [ADR 0006](0006-embedded-store-sqlite.md);
- the Rust compiler and standard library;
- Verus, its translation to SMT, the `vstd` axioms and the Z3 solver;
- for the protocol model: Quint and the model checkers Apalache and TLC.

The shell is not in the trusted base; it is tested.

The model check of a process model ([ADR 0011](0011-model-check-by-explicit-state-exploration.md)) is not proven either.
A verdict *holds* of a model rests on the completeness of its explorer, which is tested: every counterexample is
replayed through the reference stepper, an independent reachability checker agrees with the explorer on small nets, and
a catalogue of known flaws names the expected findings. A finding is thus confirmed by the stepper; an absence of
findings is only as good as the explorer.

## Consequences

- The net core is a separate crate without I/O, inside the Rust subset that Verus supports (no `async`, limited
  iterators). The shell calls it through its public interface; functions that check preconditions at run time return
  an error instead of relying on the caller.
- The Verus version is pinned per repository and upgraded deliberately. Verification of the net core is part of the
  merge gate; heavier checks (full re-verification, solver stability, model checking, long tests, benchmarks) run
  nightly or at checkpoints, not on every change ([ADR 0010](0010-ci-stages.md)), and measure the exit criteria below.
- Without Verus the executable code still builds as plain Rust, so changing the proof tool later keeps the code.
- **Exit criteria.** Any one of these forces a review of the choice:
  - a property of the net core cannot be proven without trusted shortcuts after two focused attempts;
  - more than five trusted shortcuts in the net core, or one on the firing path;
  - an upgrade costs more than a day of proof repair, or we fall more than six months behind the current Verus
    release;
  - verification results change without a code change, or full verification of the net core takes more than a minute;
  - Verus has no release for three months, fewer than ten active contributors in a year, or leaves the MIT license.
- **Fallback order:** Rust with Aeneas, then Rust with Creusot, then a Lean model with differential tests against the
  Rust code.
