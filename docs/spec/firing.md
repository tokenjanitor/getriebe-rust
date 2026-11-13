# Firing, durability and recovery

- **FIRE-001** A firing is atomic and runs as one transaction.
- **FIRE-002** The transaction consumes and produces tokens, writes the instance data, appends outbox entries and a
  journal record, and checks the version of the process instance.
- **FIRE-003** Effects requested through the outbox run only after the commit.
- **FIRE-004** Replaying the journal of an instance from its initial marking yields the live marking.
- **FIRE-005** After a crash, no committed firing is lost and no uncommitted firing is visible.
- **FIRE-006** Every committed outbox entry is executed at least once. Recovery is a scan of the outbox; the marking is
  not rebuilt from a log.
- **FIRE-007** Every effect has a stable id. Its result returns as a token in an inbox place carrying that id; duplicate
  results and results of stale attempts are dropped.
- **FIRE-008** A process instance is complete when no token is left and nothing is running. The check happens inside the
  firing step.

## Store contract

The engine assumes the following from its storage. These are trusted assumptions.

- **STORE-001** A commit is atomic.
- **STORE-002** A committed transaction survives a crash.
- **STORE-003** Writes to one process instance are isolated by a version check: a write with a stale version fails.
