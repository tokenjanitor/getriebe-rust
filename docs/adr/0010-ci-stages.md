# Stages of checking: local gate scripts, a hosted check after the merge, scheduled stages outside the repository

The checks run in four stages, and only S1 blocks a merge. S0 (30 s) runs before every commit. S1 (5 min) is the
merge gate: the checks of S0, Verus verification of the net core and the quick checks of the protocol model, the
last two behind path filters. S2 (1 h) runs every night and once a week in a longer form (3 h): verification from
nothing and with other solver seeds, the slow tests, model checking with Apalache and TLC, a short benchmark. S3
(about 15 min, plus the review) collects the data for a checkpoint decision. [docs/ci.md](../ci.md) lists the steps,
budgets, path filters and measurements.

Each stage is a script in `scripts/` and runs the same way on a developer's machine, an agent's machine or a CI
runner. A pull request merges only when S1 passed on its head, run by whoever asks for the merge. In addition, a
hosted Linux runner of GitHub Actions runs S1 with all checks after every merge into `main`. That run blocks nothing;
it finds what only the combination of merged changes breaks, or what passes only on the machine that ran the gate,
and it runs the gate on a second operating system. The repository says what each of S2 and S3 is for, but holds no
schedule and no reaction to findings; whoever operates it schedules them on a clean checkout of `main` and decides
who acts on a failure.

S2 and S3 run on a machine of the maintainer, not on hosted runners: model checking with TLC takes about two hours,
more than hosted minutes allow every night; the durable profile on macOS rests on `F_FULLFSYNC`, which only a Mac has;
and benchmark numbers from shared runners do not compare from run to run.

## Considered options

- **S1 on a hosted runner for every push, or when a pull request is ready for review, as a required check:** an
  independent gate on every merge, but several runs per pull request in a clean runner cost minutes, and the local S1
  already gates the merge. A merge queue, which would run the check exactly once per merge, is not available for this
  repository.
- **Only local scripts:** no cost, but no independent confirmation that `main` passes in a clean environment, and
  only one operating system.
- **A self-hosted runner on the maintainer's machine:** status on the pull request and all tools at hand, but no clean
  environment, a machine that has to be awake, and still one operating system.
- **S2 on hosted runners:** model checking would have to be cut down or run weekly to fit the minutes, and the
  benchmark and `F_FULLFSYNC` would be missing.
- **S2 with a budget of 3 h every night, or TLC configurations in rotation:** simpler, or within an hour, but the first
  makes the budget a loose measurement and the second makes the reports hard to compare.
- **Schedules and ticketing in the repository:** they depend on the machine and the issue tracker of whoever operates
  the repository, and a change to them would need a pull request with gate and review.

## Consequences

- Budgets are measurements. The scripts warn when a step or a stage is over its budget and record every run in a
  history file outside the build folder; a budget exceeded in three runs in a row is a finding.
- Flakiness is a bug: a step that fails and passes without a change to the code leaves S1 until it is fixed. New
  checks start in S2 and move to S1 only when they are fast, stable and needed for the correctness of `main`.
- S2 and S3 measure the exit criteria of [ADR 0005](0005-verification-approach.md) (trusted shortcuts, verification
  time, unstable proofs, age of the Verus pin, releases and contributors, license). A value past its limit is a reason
  for a checkpoint, not an automatic change of tool.
- A red S1 on `main` does not stop other merges; it is a finding like a failed S2 step, and its fix comes first once
  someone takes it up.
- Upgrading Verus also updates the checksum of its Linux release in the workflow. S3 can verify the net core with a
  newer release before the upgrade.
- The stages need a few tools beyond Rust: Verus, Node.js for Quint, Java for TLC. `scripts/doctor.sh` names what is
  missing for a stage and installs nothing.
