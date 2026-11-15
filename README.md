# Statur

A small, persistent workflow engine prototype with durable execution, Petri-net-style semantics and a formally
verified core. The repository is in an early stage; [docs/roadmap.md](docs/roadmap.md) shows the plan and
[docs/architecture.md](docs/architecture.md) the parts.

## Layout

| Path | Content |
|---|---|
| `crates/statur-core` | net core: pure, synchronous, verified with Verus |
| `crates/statur-store` | store: embedded SQLite store with its store thread, and in-memory model store |
| `crates/statur-shell` | shell: state machine with scheduler, ready hints and firing protocol, driven by threads |
| `crates/statur-compiler` | compiler: reads the text notation into process graphs, checks them, draws them as Mermaid diagrams and translates them into nets with their descriptions, ready to deploy; binary `staturc` |
| `crates/statur-check` | model check: explores every run of a deployed process on the reference stepper and reports soundness per property |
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
- For the protocol model, Node.js 18 or later (S1 when the model changes, and S2), and Java 17 or later (S2).
  `scripts/doctor.sh <stage>` names what a stage needs and is missing.

Commands, run from any directory. The stages and their rules are described in [docs/ci.md](docs/ci.md).

| Command | Purpose | Budget |
|---|---|---|
| `scripts/s0.sh` | S0, quick local gate: status check, format, clippy, build, tests | 30 s |
| `scripts/s1.sh` | S1, merge gate: the S0 checks, plus verification of `statur-core` and the quick checks of the protocol model if the branch touches them (`--verify`, `--quint`, `--all` force them) | 5 min |
| `scripts/s2.sh` | S2, nightly stage: verification from nothing and with other solver seeds, slow tests, model checking, short benchmark; `--weekly` checks the model exhaustively | 1 h, weekly 3 h |
| `scripts/s3.sh` | S3, data for a checkpoint: trusted shortcuts, tool versions, licenses, full benchmark, probe upgrades | 15 min |
| `scripts/doctor.sh [stage]` | names what a stage needs and is missing | |
| `scripts/verify.sh` | verifies `statur-core` with Verus | 2 min |
| `scripts/check-status.sh` | checks `docs/spec/status.md` against the specification | |
| `scripts/trusted.sh` | lists the trusted shortcuts of the net core | |
| `scripts/diagrams.sh` | writes the diagrams of the example files into `examples/README.md`; `--check` only compares | |
| `scripts/bench.sh` | reference benchmark ([docs/benchmark.md](docs/benchmark.md)); `--quick` for a short run | about 5 min |
| `scripts/bench-check.sh` | measurement of the model check ([docs/benchmark.md](docs/benchmark.md#model-check)); `--quick` for a short run | about 12 min |

Slow tests (for example the long crash tests of `statur-store`) are marked `#[ignore]` and run in S2, or by hand with
`cargo test --workspace --release -- --ignored`, using the pinned toolchain.

The protocol model has its own checks, `models/quint/check.sh quick` (in S1) and `models/quint/check.sh full` (in the
weekly S2); they need Node.js and Java 17 or later, see [models/quint/README.md](models/quint/README.md).

Budgets assume a warm build cache; the stages print their times, warn when a budget is exceeded and record every run
in `~/.local/state/statur/history.tsv`. The first run downloads and builds the dependencies and takes longer.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work, as defined
in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
