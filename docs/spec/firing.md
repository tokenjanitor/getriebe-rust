# Firing, durability and recovery

- **FIRE-001** A firing is atomic and runs within one transaction. With group commit, that transaction may hold
  several writes, each under its own savepoint: a write that fails on its own (for example a stale firing) changes
  nothing, and the outcome is that of the writes committed one after another, each in a transaction of its own.
- **FIRE-002** The transaction consumes and produces tokens, removes the tokens of reset places (NET-010), writes
  the instance data, appends the outbox entries of the firing's requests, closes the entries that answer into reset
  places (FIRE-012), appends a journal record, and checks the version of the process instance.
- **FIRE-003** Effects requested through the outbox run only after the commit, and an attempt is handed out only after
  its lease has committed.
- **FIRE-004** Replaying the journal of an instance from its initial marking yields the live marking. The journal
  records every change of the marking (each firing and each token written into an inbox place) and the completion of
  the instance; each record increments the version, and a firing or a token also checks it.
- **FIRE-005** After a crash, no committed firing is lost and no uncommitted firing is visible.
- **FIRE-006** Every committed outbox entry is executed at least once, unless a reset closes it first (FIRE-012).
  Recovery is a scan of the outbox; the marking is not rebuilt from a log.
- **FIRE-007** Every effect has a stable id that all its attempts carry. Its result returns as a token in its result
  place, or its failure as a token in its failure place, carrying that id; duplicate results and results of stale
  attempts are dropped.
- **FIRE-008** A process instance is complete when it has no token outside its message places (EXEC-007), no open
  outbox entry and no enabled transition. The transaction that leaves an instance in this state (a firing, or its
  creation if the initial marking is already so) completes it: it appends a completion record to the journal after the
  record of the firing, increments the version once more and marks the instance complete. An accepted token that
  answers an outbox entry and an accepted message never complete an instance, since the instance was not complete
  before and they add no token outside the message places. A complete instance stays complete; the shell schedules it
  no more. Tokens in message places stay in its marking.

## Outbox and inbox

A firing creates one outbox entry per request of the fired transition (NET-007). The net core knows of a request only
its kind, its inbox places and, for a timer, its duration; the rest belongs to the shell's description of the net. An
outbox entry holds:

- its id (FIRE-009) and its kind: `effect` or `timer` (`message` follows with messages between instances);
- its state: open, or closed with an outcome (`result`, `failed`, `fired` or `withdrawn`);
- for an effect: the handler that carries it out, its inputs (FIRE-010), its result place and failure place, the names
  of its result variables, the attempt limit and the lease duration (CONC-008), the current attempt number (0 before
  the first attempt) and the expiry of the current lease;
- for a timer: its inbox place and its deadline (NET-008).

A token in an inbox place carries, besides its id and timestamp, the id of the outbox entry it answers, or for a
message the message name and id (STORE-012). Its journal record holds the place, the timestamp, that id and the values
written with the token (FIRE-011, DATA-007), so replay rebuilds the token and the instance data completely.

- **FIRE-009** The id of an outbox entry is derived from the process instance, the journal position of the firing that
  created it (the version that firing produced, counted from 1) and the index of its request within that firing
  (counted from 0). It is unique among the outbox entries of the engine and
  never reused, and it appears to the outside as text of the form `instance-position-index`, for example `17-42-0`.
- **FIRE-010** The inputs of an effect are a copy of the instance data variables that its request names, taken after
  the writes of the firing and stored in the outbox entry. Every attempt of the effect receives the same inputs.
- **FIRE-011** The transaction that accepts the result of an effect writes the result values into the instance data,
  under result variables that the request declares (a result may leave some of them unset), and the token into the
  result place; the journal record of the
  token holds the values. A result whose values fail the check of DATA-002 is dropped like the result of a stale
  attempt. When the last attempt expires, a failure token without data enters the failure place instead.
- **FIRE-012** A firing that resets inbox places (NET-010: a withdraw, or the cancel of a scope whose places include
  inbox places) closes, in its transaction, every outbox entry of the instance that was open before the firing and
  answers into one of them, with the outcome `withdrawn`: for an effect an entry whose result or failure place is
  reset, for a timer an entry whose place is reset. The entries follow from the reset places of the transition alone,
  whichever part of the process opened them. The record of the firing in the journal names its transition and its
  binding, so replay repeats the reset (FIRE-004). Afterwards:
  - a later answer to such an entry is rejected (STORE-010), and no further attempt is handed out, since a lease can
    no longer be written to a closed entry (STORE-009);
  - the handler gets at most one more call for the entry, the attempt whose lease had committed before the firing and
    that the shell had not handed out yet (CONC-010); its answer is rejected as well;
  - an attempt that is already running is not recalled: the effect may have happened or may still happen outside the
    engine, and the engine does not compensate it. Handlers therefore work idempotently on the effect id (FIRE-007).

## Store contract

The net core and the shell assume the following from the store; for them these are trusted assumptions. The embedded
store establishes STORE-003 and STORE-009 to STORE-013 with its own code, checked by tests, and the others by relying
on SQLite and the platform (see below).

- **STORE-001** A commit is atomic.
- **STORE-002** A committed transaction survives a crash of the process. In the `durable` profile it also survives a
  crash of the operating system and a power loss, provided the storage device honours flushes.
- **STORE-003** Writes to one process instance are isolated. A firing carries the version it was computed on and fails
  if that version is stale; the other writes (a lease, an answering token) apply to the version current in their own
  transaction.
- **STORE-004** A reply to a write (the creation of an instance, a firing, a lease, an accepted token or message, a
  deployment) leaves the store only after the transaction that contains the write has committed.
- **STORE-005** An error from a commit or a sync stops the engine: no further replies, recovery at the next start.
- **STORE-009** Writing a lease is a conditional update of an open effect entry: it moves the entry from attempt `n` to
  attempt `n + 1` with a new lease expiry only if the entry still has attempt `n`. It changes neither the marking nor
  the version and appends no journal record.
- **STORE-010** A token that answers an outbox entry (a result, a failure or a timer token) is accepted only if the
  entry is open and, for an effect, the token belongs to the current attempt. Accepting writes the token, the data that
  comes with it and the journal record, increments the version current in the transaction and closes the entry, all in
  one transaction; otherwise nothing changes. An entry closed with the outcome `withdrawn` (FIRE-012) is closed like
  any other: an answer to it is rejected, and the caller learns that the entry is closed.
- **STORE-011** Completion is part of the transaction that makes an instance complete (FIRE-008): within it the store
  checks that the instance has no token outside its message places, no open outbox entry and no enabled transition, and
  only then appends the completion record and marks it complete. A write to a complete instance is rejected and changes
  nothing: a firing, a lease, a token that answers an outbox entry, a message (STORE-012) and, with messages between
  instances, a delivery (CONC-006).
- **STORE-012** A message for an instance is accepted only if the instance exists and is not complete, its process has a
  message place for the message name, that place holds no token, and the instance has not accepted a message with the
  same id. Accepting writes the token into the message place of its name, the values that come with it and the journal
  record, records the message id and increments the version current in the transaction, all in one transaction;
  otherwise nothing changes, and the caller learns why. The ids are kept until the instance is complete; after that,
  every message is rejected anyway.
- **STORE-013** A deployment is stored in one transaction: all process versions of its bundle, each with its net, its
  description and its source, or none. A stored process version never changes, and every instance names the process
  version it was created from.

The embedded store meets the contract with SQLite in WAL mode behind one writing connection (see
[ADR 0006](../adr/0006-embedded-store-sqlite.md)). It relies on these assumptions:

- **STORE-006** SQLite implements atomic commit, WAL and durability as documented for the chosen settings.
- **STORE-007** `fsync` on Linux and `F_FULLFSYNC` on macOS reach the storage medium before they return, and the
  storage device does not lie about flushes.
- **STORE-008** The file system is local and supports POSIX locks; no other process writes to the database file.
