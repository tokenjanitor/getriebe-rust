# Getriebe

> [!NOTE]
> Development of this Rust prototype is currently paused. My work on Getriebe continues in
> [Getriebe TypeScript](https://github.com/tokenjanitor/getriebe-ts).

A small, persistent workflow engine prototype with durable execution, Petri-net-style semantics and a formally
verified core. The repository is in an early stage; [docs/roadmap.md](docs/roadmap.md) shows the plan and
[docs/architecture.md](docs/architecture.md) the parts.

## Layout

| Path | Content |
|---|---|
| `crates/getriebe-core` | net core: pure, synchronous, verified with Verus |
| `crates/getriebe-store` | store: embedded SQLite store with its store thread, and in-memory model store |
| `crates/getriebe-shell` | shell: state machine with scheduler, ready hints and firing protocol, driven by threads |
| `crates/getriebe-compiler` | compiler: reads the text notation into process graphs, checks them, draws them as Mermaid diagrams and translates them into nets with their descriptions, ready to deploy; binary `getriebec` |
| `crates/getriebe-check` | model check: explores every run of a deployed process on the reference stepper and reports soundness per property |
| `docs/` | specification with requirement ids, ADRs, constructs, architecture, roadmap |
| `examples/` | example process models |
| `models/quint` | protocol model of shell, store, workers and crashes, model-checked with Quint and TLC |
| `scripts/` | gates and checks |

## Development

Requirements:

- [rustup](https://rustup.rs). The toolchain is pinned in `rust-toolchain.toml`; the scripts take it from rustup even
  if another `cargo` comes first on `PATH`.
- For verification, the [Verus](https://github.com/verus-lang/verus) release named in `verus-version`, with `verus`
  and `cargo-verus` on `PATH` or `VERUS_DIR` set to the release folder.
- For the protocol model, Node.js 18 or later (S1 when the model changes, and S2), and Java 21 or later (S2).
  `scripts/doctor.sh <stage>` names what a stage needs and is missing.

Commands, run from any directory. The stages and their rules are described in [docs/ci.md](docs/ci.md).

| Command | Purpose | Budget |
|---|---|---|
| `scripts/s0.sh` | S0, quick local gate: status check, format, clippy, build, tests | 30 s |
| `scripts/s1.sh` | S1, merge gate: the S0 checks, plus verification of `getriebe-core` and the quick checks of the protocol model if the branch touches them (`--verify`, `--quint`, `--all` force them) | 5 min |
| `scripts/s2.sh` | S2, nightly stage: verification from nothing and with other solver seeds, slow tests, model checking, short benchmark; `--weekly` checks the model exhaustively | 1 h, weekly 3 h |
| `scripts/s3.sh` | S3, data for a checkpoint: trusted shortcuts, tool versions, licenses, full benchmark, probe upgrades | 15 min |
| `scripts/doctor.sh [stage]` | names what a stage needs and is missing | |
| `scripts/verify.sh` | verifies `getriebe-core` with Verus | 2 min |
| `scripts/check-status.sh` | checks `docs/spec/status.md` against the specification | |
| `scripts/trusted.sh` | lists the trusted shortcuts of the net core | |
| `scripts/diagrams.sh` | writes the diagrams of the example files into `examples/README.md`; `--check` only compares | |
| `scripts/bench.sh` | reference benchmark ([docs/benchmark.md](docs/benchmark.md)); `--quick` for a short run | about 5 min |
| `scripts/bench-check.sh` | measurement of the model check ([docs/benchmark.md](docs/benchmark.md#model-check)); `--quick` for a short run | about 12 min |

Slow tests (for example the long crash tests of `getriebe-store`) are marked `#[ignore]` and run in S2, or by hand with
`cargo test --workspace --release -- --ignored`, using the pinned toolchain.

The protocol model has its own checks, `models/quint/check.sh quick` (in S1) and `models/quint/check.sh full` (in the
weekly S2). Both need Node.js. The full check also needs Java 21 or later. See [models/quint/README.md](models/quint/README.md).

Budgets assume a warm build cache; the stages print their times, warn when a budget is exceeded and record every run
in `~/.local/state/getriebe/history.tsv`. The first run downloads and builds the dependencies and takes longer.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work, as defined
in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

## Checking a process model

`cargo run -p getriebe-compiler --bin getriebec -- check <file.getriebe>...` checks a bundle structurally, translates it,
then checks each process model. The default profile is `quick` and every property uses `warn`: findings are reported
with source locations and node-id traces, and the command accepts the bundle. `--no-sound` runs only the structural
checks. A checker error is reported separately from model findings and exits with code 2.

```sh
getriebec check --profile standard --policy enforce model.getriebe
getriebec check --policy P-COMPLETE=enforce --policy P-LIVE=warn model.getriebe
getriebec check --no-sound model.getriebe
```

`--profile` accepts `quick`, `standard` and `thorough`; `--policy` accepts `enforce`, `warn` and `skip`, for all
properties or one named property (`P-COMPLETE`, `P-SAFE`, `P-LIVE`). Repeated policy options apply in order.
`enforce` rejects both violated and unknown verdicts (exit code 1); warnings and information keep exit code 0.
If all properties are skipped, the model check is not called.

A repeated `--start-set <control-variable>` assumes that every instance's start data set that control variable;
it applies to every process in the bundle, and a name absent from a process is an input error. The report lists the
assumptions. Without this option, unset control variables are included among the initial states. An effect result
may still leave a variable unset: supplying start data does not promise that a later result writes it.

Library callers receive the report as data from `getriebe_check::check`, including counterexamples replayed through
the reference stepper before they are returned. `Report::diagnostics(process)` maps findings to source nodes,
severities and located steps; `Report::source_text(process)` renders them with the assumptions and end states.
Rendering a nonterminating loop diagnosis reconstructs the reachable graph from the recorded state to identify
transitions on cycles; quiet stuck states need no such search.
`getriebe_check::replay` also validates an existing counterexample against its process and configuration; it confirms
the abstract run, not the existence of concrete data for an unknown guard.
