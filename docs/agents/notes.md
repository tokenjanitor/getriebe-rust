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
- **Partial verification needs `cargo verus focus`.** `cargo verus verify -- --verify-module m` is refused; use
  `cargo verus focus -p statur-core -- --verify-module m` while working on one module, and the full run before a commit.
- **`vstd::set::Set` is finite.** In the pinned `vstd`, `Set::new` returns an `Option`; infinite sets are `ISet`. Build
  ranges with `Set::range(lo, hi)` (lemma `range_set_properties`).
- **Loops forget what is not in the invariant.** Ghost values bound before a `while` (for example `let ghost w = ...`)
  keep their name, but facts about them must be repeated in the invariant.
- **`use_type_invariant` needs a tracked or exec value.** A `proof fn` that relies on a type invariant takes its
  argument as `tracked`; exec values can be passed there.
