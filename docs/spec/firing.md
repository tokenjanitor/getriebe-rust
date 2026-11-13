# Firing, durability and recovery

- **FIRE-001** A firing is atomic and runs as one transaction.
- **FIRE-002** The transaction consumes and produces tokens, writes the instance data, appends outbox entries and a
  journal record, and checks the version of the process instance.
- **FIRE-003** Effects requested through the outbox run only after the commit.
- **FIRE-004** Replaying the journal of an instance from its initial marking yields the live marking. The journal
  records every change of the marking: each firing and each token written into an inbox place, and each such change
  checks and increments the version.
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
- **STORE-002** A committed transaction survives a crash of the process. In the `durable` profile it also survives a
  crash of the operating system and a power loss, provided the storage device honours flushes.
- **STORE-003** Writes to one process instance are isolated by a version check: a write with a stale version fails.
- **STORE-004** A reply to a firing request leaves the store only after the transaction that contains the firing has
  committed.
- **STORE-005** An error from a commit or a sync stops the engine: no further replies, recovery at the next start.

The embedded store meets the contract with SQLite in WAL mode behind one writing connection (see
[ADR 0006](../adr/0006-embedded-store-sqlite.md)). It relies on these assumptions:

- **STORE-006** SQLite implements atomic commit, WAL and durability as documented for the chosen settings.
- **STORE-007** `fsync` on Linux and `F_FULLFSYNC` on macOS reach the storage medium before they return, and the
  storage device does not lie about flushes.
- **STORE-008** The file system is local and supports POSIX locks; no other process writes to the database file.
