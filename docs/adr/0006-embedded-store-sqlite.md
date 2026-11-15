# Embedded store: SQLite in WAL mode behind a single writer thread

The embedded tier of the store contract is SQLite, linked into the binary through `rusqlite` with its bundled build,
in WAL mode. One engine process owns a database file, holds an exclusive lock on a lock file beside it (taken on the
canonical path, apart from the POSIX locks SQLite keeps on the database), and has exactly one writing connection,
owned by a dedicated store thread. The shell sends its writes to that thread through a bounded
queue. The thread runs the net core inside the transaction: it reads the instance, fires, and writes tokens, instance
data, outbox entries, the journal record and the new version. It may group the writes waiting in its queue
(deployments, creations of instances, firings, leases, answering tokens), up to a limit, into one transaction, each under its own
savepoint, so that one sync commits them all (group commit). A write that fails is rolled back to its savepoint and
changes nothing; the others see the writes before them and commit as if they had run one after another. If the
transaction itself does not hold, for example because SQLite abandons it after a full disk or an I/O error, nothing of
the group takes effect, and the writes run again, each in a transaction of its own. Replies leave only after the commit
has returned. Group commit can be switched off in the configuration. Reading connections serve scans and tools, with
short read transactions.

We chose SQLite over a key-value store because it has by far the strongest crash-safety evidence (crash simulation
with reordered and damaged unsynced writes, and a published analysis that found no vulnerability in WAL mode), a file
format that is promised to stay compatible until 2050, and a relational model that serves every access pattern of the
engine with plain indexes and carries over to a server database. The price is a large trusted base that includes the
SQL layer.

## Durability profiles

The profile is chosen in the configuration; `durable` is the default.

- **durable:** `synchronous=FULL`, and on macOS also `fullfsync=ON` and `checkpoint_fullfsync=ON`, because a plain
  `fsync` there does not flush the drive cache. A committed transaction survives a process crash, an operating system
  crash and a power loss, provided the storage device honours flushes.
- **dev:** `synchronous=NORMAL`. A committed transaction survives a process crash, but the last commits may roll back
  after a power loss. Atomicity and isolation are unchanged. Starting with this profile logs a warning, and the
  active profile can be queried at run time.

One place in the code opens connections and sets the pragmas; it reads the effective values back and refuses to start
if they differ from the profile.

## Considered options

- **redb:** pure Rust with a smaller code base and an excellent hook for crash tests, but practically one maintainer,
  durability bugs fixed as recently as 2026, format changes in recent major versions, and every index built by hand.
  It remains the alternative if the trusted base must be pure Rust.
- **LMDB, fjall, RocksDB, Turso, libSQL, sled:** rejected (memory-mapped with unsafe open and a format break; durability
  only on request and thin crash testing; a heavy C++ build; not yet 1.0; maintenance mode; dormant).

## Trusted base

Assumed, not proven, in addition to [ADR 0005](0005-verification-approach.md):

- SQLite implements atomic commit, WAL and durability as documented for the chosen settings; the bundled version is
  pinned and upgraded deliberately;
- `rusqlite` passes transactions, pragmas and errors through correctly;
- `fsync` on Linux and `F_FULLFSYNC` on macOS reach the storage medium before they return;
- the storage device does not lie about flushes;
- the file system is local, supports POSIX locks and the powersafe-overwrite property;
- no other process writes to the database file.

## Consequences

- An error from a commit or a sync is fatal: no further replies, the process stops, and recovery runs at the next
  start.
- Tests target our use of SQLite: an independent in-memory model store as oracle for differential tests, crash tests by
  killing a child process (including a crash during recovery), fault injection for sync and commit errors at the store
  interface, and a check of the effective pragmas. A power-loss simulation follows later on Linux.
- The bundled build drops loadable extensions and unused modules to keep the trusted base small.
- Several processes or nodes need the server-database tier behind the same store interface.
