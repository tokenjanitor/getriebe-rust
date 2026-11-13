# Statur

A small, persistent workflow engine prototype with durable execution, Petri-net-style semantics and a formally
verified core. The repository is in an early stage.

## Rules for this repository

- Code, comments and documentation are written in English.
- The repository must be publishable at any time. Do not add references to private repositories, local paths, ticket
  systems or internal tooling.
- Domain vocabulary lives in `GLOSSARY.md` and design decisions in `docs/adr/` (both are created when the first term or
  decision is settled).

## Documentation

- Until the first release there are no external users: rewrite and condense documents instead of keeping history. Edit
  ADRs in place rather than superseding them; git holds the history.
- Artifacts: `GLOSSARY.md`, `docs/adr/`, `docs/spec/` (semantics as readable text, every requirement has an id),
  `docs/constructs.md` (supported and deferred BPMN constructs, deviations, translation scheme per construct),
  `docs/architecture.md` (short overview) and `docs/roadmap.md` (milestones and their acceptance tests).
- The formal artifact decides; the prose explains. If they differ, the prose is wrong. `docs/spec/status.md` lists each
  requirement id with a status (proven, checked, tested, assumed, open) and where the proof or test lives; CI checks that
  every id is listed and every proof refers to an id.
- A feature is done when the spec has an entry, the glossary knows new terms, `docs/constructs.md` names the construct,
  an ADR exists if the decision is hard to reverse, surprising and a real trade-off, and the status table shows the
  proof status.
- The documentation stands on its own: it cites primary sources and links to nothing private.
- Example models live as files under `examples/` and are compiled (and verified where possible) in CI; the docs show
  excerpts of those files.
- A handbook, tutorials and how-tos will be written later, from the implementation. Aim for high quality.

