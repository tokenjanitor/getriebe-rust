# Notes for agents

Pitfalls met while working in this repository. When you run into something that cost time and is likely to cost the
next agent time too, add it here: one short entry, what happens and what to do. Remove entries that no longer apply.

- **A `cargo` that is not a rustup proxy ignores `rust-toolchain.toml`.** A `cargo` from a system package manager can
  come first on `PATH` and silently build with another Rust version. The scripts in `scripts/` resolve the pinned
  toolchain through `rustup which cargo`; call cargo through them or put that directory first on `PATH` yourself.
- **`cargo verus verify` prints nothing about verification when nothing changed.** Results are cached in `target/`;
  a cached run ends with `Finished` and exit code 0, without a `verification results` line. A changed source file is
  verified again. The first run also verifies `vstd` (about 30 s).
- **`cargo fmt` does not format code inside `verus! { ... }`.** The fmt step of the gates leaves it as written; keep
  it tidy by hand.
- **Plain `cargo build` erases the proofs.** A green build or test run says nothing about the contracts; only
  `scripts/verify.sh` (or S1) checks them.
- **`quint compile --target=tlaplus` emits only what `init`, `step` and `--invariant` reach.** Without
  `--invariant`, TLC reports the invariant as undefined. The output also needs the `Apalache` and `Variants` modules
  from the Apalache jar and starts with server log lines; `models/quint/check.sh` handles all three.
- **TLC's `-deadlock` flag turns the deadlock check off.** The protocol model relies on the deadlock check for its
  terminal states; `check.sh` passes `-deadlock` only for mutants that must violate an invariant.
- **In a Quint `run`, a step after `A.fail()` sees no state.** Put `.fail()` last in a run, or test enabledness with
  a predicate in `.expect`.
- **A mutant that cannot occur in a configuration passes silently.** Check that each mutant is detected; for example
  `consume_any` needs two tokens in one inbox place, which only the `messages` configuration produces.
