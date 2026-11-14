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
| `crates/statur-compiler` | compiler: reads the text notation into process graphs and checks them; binary `staturc` |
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

Commands, run from any directory:

| Command | Purpose | Budget |
|---|---|---|
| `scripts/s0.sh` | quick local gate: status check, format, clippy, build, tests | 30 s |
| `scripts/s1.sh` | merge gate: the S0 checks plus verification of `statur-core` if the branch touches it (`--verify` forces it) | 5 min |
| `scripts/verify.sh` | verifies `statur-core` with Verus | 2 min |
| `scripts/check-status.sh` | checks `docs/spec/status.md` against the specification | |
| `scripts/bench.sh` | reference benchmark, outside the gates ([docs/benchmark.md](docs/benchmark.md)); `--quick` for a short run | about 5 min |

Slow tests (for example the long crash tests of `statur-store`) are marked `#[ignore]` and run outside the gates with
`cargo test --workspace --release -- --ignored`, using the pinned toolchain.

The protocol model has its own checks, outside the gates for now: `models/quint/check.sh quick` (type check,
scenarios, simulation, mutants; about a minute) and `models/quint/check.sh full` (Apalache, TLC and mutants under TLC;
about two hours). They need Node.js and Java 17 or later; see [models/quint/README.md](models/quint/README.md).

Budgets assume a warm build cache; the gates print their times and warn when a budget is exceeded. The first run
downloads and builds the dependencies and takes longer.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work, as defined
in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
