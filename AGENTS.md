# Getriebe

A small, persistent workflow engine prototype with durable execution, Petri-net-style semantics and a formally
verified core. The repository is in an early stage.

## Rules for this repository

- Code, comments and documentation are written in English.
- The repository must be publishable at any time. Do not add references to private repositories, local paths, ticket
  systems or internal tooling.
- Domain vocabulary lives in `GLOSSARY.md` and design decisions in `docs/adr/`.
- Pitfalls go to `docs/agents/notes.md`; read it before you start.

## Building and gates

Commands and requirements are in `README.md`, the stages and their rules in `docs/ci.md`. Run `scripts/s0.sh` before
every commit and `scripts/s1.sh` before asking for a merge; `scripts/doctor.sh` says what is missing. Call cargo
through the scripts or with the pinned toolchain first on `PATH`.

- `getriebe-core` stays inside the Rust subset that Verus supports and does no I/O. Every trusted shortcut
  (`external_body`, `assume`, `admit`) carries a comment that says why it is needed.
- Tests run in S0 and must stay fast. Slow tests are marked `#[ignore]`; they run outside S0 and S1.
- A proof, model or test names the requirement ids it establishes in a comment (for example `// NET-003`), and its
  path appears as evidence in `docs/spec/status.md`. `scripts/check-status.sh` rejects ids that are not defined.
- New checks start in S2, not in the merge gate; flakiness is a bug, and a flaky step leaves S1 until it is fixed.
- A gate blocks only what would make `main` wrong. Budgets are measurements: keep S0 and S1 within theirs, and do not
  add a slow check to them.

## Pull requests

- Changes reach `main` only through a pull request whose head passes S1.
- Before the merge, the change is reviewed against the rules of this repository and the task it implements, in a fresh
  agent run, not by the agent that wrote it.
- The maintainer approves before the merge if the change adds or changes a statement of the specification, adds a
  trusted shortcut, changes an ADR or the store contract, or adds a dependency. Anything else an agent may merge after
  a green S1 and a review.

## Documentation

- Until the first release there are no external users: rewrite and condense documents instead of keeping history. Edit
  ADRs in place rather than superseding them; git holds the history.
- Artifacts: `GLOSSARY.md`, `docs/adr/`, `docs/spec/` (semantics as readable text, every requirement has an id),
  `docs/constructs.md` (supported and deferred BPMN constructs, deviations, translation scheme per construct),
  `docs/architecture.md` (short overview), `docs/roadmap.md` (milestones and their acceptance tests) and
  `docs/benchmark.md` (the reference benchmark and its results, with the machine they were measured on),
  `docs/server.md` (operation of the standalone server) and `docs/ci.md` (the stages of checking, their steps,
  budgets and records).
- The formal artifact decides; the prose explains. If they differ, the prose is wrong. `docs/spec/status.md` lists each
  requirement id with a status (proven, checked, tested, assumed, open) and where the proof or test lives;
  `scripts/check-status.sh` checks in every gate that every id is listed and every proof or test refers to a defined id.
- A feature is done when the spec has an entry, the glossary knows new terms, `docs/constructs.md` names the construct,
  an ADR exists if the decision is hard to reverse, surprising and a real trade-off, and the status table shows the
  proof status.
- The documentation stands on its own: it cites primary sources and links to nothing private.
- Example models live as files under `examples/` and are compiled (and verified where possible) by the gates; the docs
  show excerpts of those files.
- A handbook, tutorials and how-tos will be written later, from the implementation. Aim for high quality.

