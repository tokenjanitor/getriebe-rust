# Stages of checking

The checks of this repository run in four stages ([ADR 0010](adr/0010-ci-stages.md)). Each stage is a script in
`scripts/` that runs the same way on any machine that has the tools; the script is the definition of the stage. Only
one stage runs on its own: S1 on a hosted runner after every merge into `main`. When the other stages run is up to
whoever operates the repository; the repository holds no schedule.

| Stage | Script | Purpose | Blocks | Budget | Meant to run |
|---|---|---|---|---|---|
| S0 | `scripts/s0.sh` | quick feedback while working | the commit | 30 s | before every commit |
| S1 | `scripts/s1.sh` | keeps `main` correct | the merge | 5 min | before asking for a merge; on a hosted runner after every merge |
| S2 | `scripts/s2.sh` | checks that are too slow or too new for S1 | nothing | 1 h | every night, also when `main` has not changed |
| S2 weekly | `scripts/s2.sh --weekly` | exhaustive model checking | nothing | 3 h | once a week, instead of that night's S2 |
| S3 | `scripts/s3.sh` | data for a checkpoint decision | nothing | 15 min | at the end of a milestone, before a tool upgrade, every quarter, and when S2 reports an exit criterion |

## Rules

- **A gate blocks only what would make `main` wrong.** Everything else informs and runs at set times.
- **Budgets are measurements.** The scripts print the time of every step and warn when a step or the stage is over
  its budget, but they do not fail for it. A budget exceeded in three runs in a row is a finding: shorten the check,
  move it to a later stage, or run it in parallel.
- **Flakiness is a bug.** A step that fails and passes without a change to the code leaves S1 until it is fixed.
- **New checks start in S2.** A check moves to S1 only when it is fast, stable and needed for the correctness of
  `main`.

## S0: before every commit

`scripts/check-status.sh` (requirement ids, [docs/spec/status.md](spec/status.md)), `cargo fmt --check`, clippy with
`-D warnings`, build and tests of the whole workspace. Slow tests are marked `#[ignore]` and run in S2. The budget
assumes a warm build cache.

## S1: the merge gate

A pull request merges into `main` only when S1 passes on its head. S1 runs the checks of S0 and two checks behind
path filters:

| Check | Budget | Runs if the branch changes | Forced by |
|---|---|---|---|
| `verify`: Verus verification of `getriebe-core` | 2 min | `crates/getriebe-core/`, `.cargo/`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `verus-version`, `scripts/lib.sh`, `s1.sh`, `verify.sh` | `--verify` |
| `quint`: `models/quint/check.sh quick` (type check, scenarios, simulation, mutants in the simulator) | 2 min | `models/quint/`, `scripts/lib.sh`, `s1.sh` | `--quint` |

`--all` forces both. The filter compares the branch, including uncommitted and untracked files, with its merge base
on `origin/main` (`S1_BASE` names another base); without a merge base both checks run. The protocol model reads no
Rust code, so a change to the shell does not run the model check. Verus caches its results in `target/`: a forced
verification of unchanged sources ends after a few seconds.

When the model check runs and its Node packages are missing or older than `models/quint/package-lock.json`, S1 runs
`npm ci` there.

### S1 after the merge

[.github/workflows/s1.yml](../.github/workflows/s1.yml) runs `scripts/s1.sh --all` on a hosted Linux runner after
every push to `main`, and on demand (`workflow_dispatch`). It blocks nothing; the merge gate is the S1 run before the
merge. A red run means that `main` is broken: two pull requests that pass on their own may fail together, and a check
may pass only on the machine that ran it. It also runs the gate on a second operating system. The workflow installs
the Verus release named in `verus-version` and checks it against the checksum in the workflow; upgrading Verus means
updating both.

## S2: every night and every week

S2 checks the checkout it runs in. A failed step does not stop it: every step runs, the report shows what failed, and
the exit code is 1 if anything did.

| Step | Budget | What |
|---|---|---|
| `doctor` | 30 s | `scripts/doctor.sh s2`; S2 stops here if a tool is missing |
| `status` … `test` | | the checks of S0 |
| `verify-fresh` | 2 min | verification of `getriebe-core` and `vstd` from nothing, in `target/s2-verify` |
| `verify-seeds` | 5 min | verification of `getriebe-core` again with solver seeds 1 to 5 (`--seeds <n>`); a failure where the default seed passed is an unstable proof |
| `trusted` | 10 s | counts the trusted shortcuts of the net core (`scripts/trusted.sh`) |
| `diagrams` | 30 s | the diagrams in `examples/README.md` match the example files (`scripts/diagrams.sh --check`) |
| `slow-tests` | 10 min | `cargo test --release -- --ignored`: the long crash and differential tests, and the cross-check of the model check against a second reachability checker |
| `quint-quick` | 2 min | `models/quint/check.sh quick` |
| `model-based-fresh` | 3 min | the fixed traces in `crates/getriebe-shell/tests/traces`, which run with the tests of S0, are current with the model (`models/quint/traces.sh check`); fresh traces with a random seed are replayed against the shell |
| `quint-apalache` | 10 min | bounded model checking with Apalache |
| `quint-tlc` | 30 min | TLC on the configuration `effects`, with liveness; weekly on all configurations (2 h) |
| `quint-mutants` | 25 min | every mutant violates its property under TLC |
| `bench` | 2 min | `scripts/bench.sh --quick`, for the trend only; the reference numbers come from the full run in S3 |

## S3: checkpoints

S3 collects the data for a checkpoint; the decision itself is written by a person or an agent from the report, with
a look at the quality that no script measures: documentation, glossary and the readability of the specification. S3
fails only if it could not collect the data.

| Step | What |
|---|---|
| `trusted` | every trusted shortcut of the net core with its place and the comment that says why it is needed |
| `upstream` | each pinned tool (Verus, Rust, Quint, Apalache, TLC, Z3) against its latest release: age of the pin, days since the last release, active contributors in twelve months, license (public GitHub API; `GITHUB_TOKEN` raises the rate limit) |
| `licenses` | licenses of all Rust and npm dependencies against an allowlist, and the dependencies added since the previous S3 run |
| `bench` | the full reference benchmark, compared with the results in [docs/benchmark.md](benchmark.md) |
| `probe-verus` | with `--verus <dir>`: verification with another, already installed Verus release and the Rust toolchain it names |
| `probe-rust` | with `--toolchain <name>`: clippy and tests with another, already installed Rust toolchain |

S3 downloads nothing and changes no pinned version. `--no-bench` leaves out the benchmark. The budget of 15 min
(about 5 min of it the benchmark) grows by 5 min with `--verus` and by 10 min with `--toolchain`.

## Measurements

S2 and S3 record the values behind the exit criteria of the proof tool ([ADR 0005](adr/0005-verification-approach.md)).
A value past its limit does not fail the stage; it is a reason for a checkpoint, not for an automatic change of tool.

| Measurement | Limit | Stage | Exit criterion |
|---|---|---|---|
| `trusted-shortcuts` | at most 5 | S2, S3 | trusted shortcuts in the net core (S3 lists them, to check that none is on the firing path) |
| `verify-seconds` | at most 60 | S2 | full verification of the net core takes more than a minute |
| `unstable-seeds` | 0 | S2 | verification results change without a code change |
| `verus-days-behind` | at most 183 | S3 | more than six months behind the current Verus release |
| `verus-days-since-release` | at most 92 | S3 | no Verus release for three months |
| `verus-contributors`, `quint-contributors` | at least 10 | S3 | fewer than ten active contributors in a year |
| `verus-not-mit` | 0 | S3 | Verus leaves the MIT license |
| `licenses-outside-allowlist` | 0 | S3 | (not an exit criterion) a license to look at |

## Records and reports

Every stage appends its steps, measurements and total to `$GETRIEBE_STATE/history.tsv` (default
`~/.local/state/getriebe`; `GETRIEBE_STATE=none` records nothing). Each line has the columns `started`, `stage`, `run`,
`commit` (with `+` for local changes), `kind` (`step`, `metric` or `total`), `name`, `value` (seconds, or the
measured value), `limit` (the budget, or the limit of a measurement) and `result`.

S2 and S3 also write a folder `$GETRIEBE_STATE/reports/<run>/` with `report.md` (steps, measurements, the last lines of
each failed step, and sections such as the benchmark) and one log per step, and point
`$GETRIEBE_STATE/reports/latest-<stage>` at it. A run whose report is missing stopped before it could write one; its
output then is all there is.

## Running a stage

```bash
scripts/doctor.sh s2     # what is missing for S2, and how to install it
scripts/s2.sh            # the nightly stage, by hand
scripts/s2.sh --weekly   # the weekly one
scripts/s3.sh --no-bench # checkpoint data without the benchmark
```

`scripts/doctor.sh [s0|s1|s2|s3]` installs nothing. Each stage needs what the one before it needs:

- S0: rustup with the toolchain and components of `rust-toolchain.toml`.
- S1: the Verus release of `verus-version` (`verus` and `cargo-verus` on `PATH`, or `VERUS_DIR`), Node.js 18 or later
  with npm, python3.
- S2: Java 21 or later, curl, unzip, `sha256sum` or `shasum`, and about 20 GB of free disk for the states of TLC.
  Quint downloads Apalache, and `models/quint/check.sh` downloads `tla2tools.jar` (checked against its checksum), on
  first use.
- S3: access to the GitHub API.

Whoever schedules S2 and S3 runs them on a clean checkout of `main`, not on a working tree, and treats exit code 1 as
a finding and the report as its description.

## Changing the stages

- A new check starts in S2, with a budget, and moves to S1 only when it is fast, stable and needed for the correctness
  of `main`.
- A step that becomes flaky leaves S1 until it is fixed.
- Upgrading Verus changes `verus-version`, `rust-toolchain.toml` (the Rust release that Verus requires) and the
  checksum in `.github/workflows/s1.yml` together; S3 with `--verus` shows beforehand what the upgrade breaks.
