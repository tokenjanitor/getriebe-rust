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
- **`cargo verus verify` caches regardless of Verus arguments.** A second run with another
  `--smt-option smt.random_seed=<n>` reports nothing new. To verify again, remove the results of the crate first
  (`cargo clean -p getriebe-core`, in the target folder used); `scripts/s2.sh` does that for its seed runs.
- **Partial verification needs `cargo verus focus`.** `cargo verus verify -- --verify-module m` is refused; use
  `cargo verus focus -p getriebe-core -- --verify-module m` while working on one module, and the full run before a commit.
- **`vstd::set::Set` is finite.** In the pinned `vstd`, `Set::new` returns an `Option`; infinite sets are `ISet`. Build
  ranges with `Set::range(lo, hi)` (lemma `range_set_properties`).
- **Loops forget what is not in the invariant.** Ghost values bound before a `while` (for example `let ghost w = ...`)
  keep their name, but facts about them must be repeated in the invariant.
- **`use_type_invariant` needs a tracked or exec value.** A `proof fn` that relies on a type invariant takes its
  argument as `tracked`; exec values can be passed there.
- **A struct with a type invariant is checked where it is built.** Building it before the `proof` block that
  establishes the invariant fails with "constructed value may fail to meet its declared type invariant"; prove first,
  construct last.
- **A parameter used only in specifications warns in the plain build.** `cargo build` erases the specifications, so
  the parameter is unused and clippy (`-D warnings`) fails S0. Pass it as `Ghost(x): Ghost<T>` instead.
- **A local variable hides a spec function of the same name.** In `proof` blocks, `let outputs = ...` shadows
  `spec::outputs`, and rustc reports "expected function" (E0618). Name locals differently.
- **`quint compile --target=tlaplus` emits only what `init`, `step` and `--invariant` reach.** Without
  `--invariant`, TLC reports the invariant as undefined. The output also needs the `Apalache` and `Variants` modules
  from the Apalache jar and starts with server log lines; `models/quint/check.sh` handles all three.
- **`quint compile` can fail or cut its output short under load.** It goes through the Apalache server; a call
  sometimes ends with `RST_STREAM` and no output, or with a module cut off at 64 KiB and exit code 0. `check.sh`
  checks for the closing `=====` line and repeats the call; do the same when you call it yourself.
- **TLC's `-deadlock` flag turns the deadlock check off.** The protocol model relies on the deadlock check for its
  terminal states; `check.sh` passes `-deadlock` only for mutants that must violate an invariant.
- **In a Quint `run`, a step after `A.fail()` sees no state.** Put `.fail()` last in a run, or test enabledness with
  a predicate in `.expect`.
- **A mutant that cannot occur in a configuration passes silently.** Check that each mutant is detected; for example
  `consume_any` needs two tokens in one inbox place, which only the `messages` configuration produces.
- **A failed random store test names its seed after the panic message.** The tests in `crates/getriebe-store/tests`
  seed from the clock; the line `<test> failed with GETRIEBE_SEED=<seed>` follows the panic (the seed line at the start
  is buried under the warnings of the dev profile), and `GETRIEBE_SEED=<seed>` repeats the run. `not exercised within
  <n> nets` in the differential test means that the generator has made an outcome unreachable or much rarer, not that
  the stores differ. `crates/getriebe-shell/tests/machine.rs` still prints its seed only at the start.
- **The cross-check of the model check runs on a fixed seed.** `crates/getriebe-check/tests/cross_check.rs` is ignored
  and runs in S2; run it with `cargo test --release -p getriebe-check --test cross_check -- --ignored`. A failure names
  the net as `GETRIEBE_NET_SEED=<seed>`, which runs that net alone; `GETRIEBE_CROSS_SEED` and `GETRIEBE_CROSS_NETS` run
  another set (not `GETRIEBE_SEED` of the store tests).
  In a debug build it is many times slower.
- **`driver::check` checks firings against the description.** It requires that the guard of every fired transition
  held and that its writes are exactly those of its data function, on the replayed data before the firing. A test that
  fires with writes of its own choosing fails that check; it uses `driver::check_stored`, which checks the rest.
- **`Engine::wait_idle` does not wait for handlers.** An attempt that is with its handler counts as outside work, so
  the engine can be idle before the handler reports and before its result or failure token is written. A test that
  needs the token waits for the notice of the effect worker (`Accepted`, `Failed`) and then calls `wait_idle`.
- **A `HandedOut` notice comes before the handler is called.** The machine thread tells the hand-out when it gives
  the attempt to the pool, so a test that holds an attempt back with a hanging fake waits for the call
  (`Fake::wait_calls`) before it takes the reply from `Fake::calls`.
- **`Engine::wait_idle` has no timeout.** A defect in the shell that leaves an instance under way makes an engine test
  hang instead of fail. Reproduce it with the harness in `crates/getriebe-shell/tests/common`, which drives the state
  machine step by step over the model store.
- **The harness keeps the effect worker apart.** In `crates/getriebe-shell/tests/common`, the writes of the effect worker
  wait in `Harness::effects` and the attempts it hands out land in `Harness::calls`; `step` carries out only the other
  commands, `step_effect` one write, and `run` both. `set_time` moves `Harness::now` (the time of the effect worker's
  writes) and tells both the effect worker and the timer service; `clock` tells only the timer service and leaves
  `now` alone.
- **`quint test` writes no action names, and a run ending in `.fail()` ends with an empty state.** Its ITF traces lack
  `mbt::actionTaken`; the model-based tests infer every step from the change of state. `models/quint/traces.sh`
  drops the empty last state of a run whose last step must fail.
- **Crash tests slow each other down.** Every crash point of the harness in `crates/getriebe-shell/tests/crash` syncs its
  log; a child run of main example 2 (108 points) takes about half a second alone and several times that while
  another crash test runs. Measure the time of a crash test on its own.
- **The `Example` helper of the shell tests counts a dropped report as the end of an attempt.** A report that comes
  after a cancel has closed its entry is `Dropped`, not `Accepted`; `Example::settle` then no longer counts the attempt
  as with its handler, and a dropped report of an earlier attempt leaves the current one counted. A report whose write
  is under way when the cancel commits ends with no notice at all (the effect worker has let go of the entry), and
  `settle` waits for it until it panics: let a held handler report only after the cancel has committed.
- **A file restored with an older modification time leaves the build stale.** Putting a file back with `mv` (as when a
  mutant is undone) restores the time of the copy, which is older than the last build, so cargo runs the mutant
  again. `touch` the file after restoring it.

- **Default `warn` accepting an example does not show soundness.** Check every verdict under `enforce` and document
  start assumptions. Approval and release need their control boolean set at start, waiting needs its counter, and
  multi-approval needs its count. An omitted effect result preserves a set value; a later explicit unset can still
  invalidate a start assumption. The cases and structural-check limits are in `docs/model-check-catalog.md`.
