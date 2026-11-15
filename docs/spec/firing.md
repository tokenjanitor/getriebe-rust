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
  records every change of the marking (each firing and each token written into an inbox place), the closing of a
  message entry and the completion of the instance; each record increments the version, and a firing or a token also
  checks it. The record of the creation of an instance holds its start data and, for a message start, the id of the
  message.
- **FIRE-005** After a crash, no committed firing is lost and no uncommitted firing is visible.
- **FIRE-006** Every committed outbox entry is executed at least once, unless a reset closes it first (FIRE-012); a
  message entry is delivered at least once or closed as undeliverable (CONC-012). Recovery is a scan of the outbox; the
  marking is not rebuilt from a log.
- **FIRE-007** Every effect has a stable id that all its attempts carry. Its result returns as a token in its result
  place, or its failure as a token in its failure place, carrying that id; duplicate results and results of stale
  attempts are dropped.
- **FIRE-008** A process instance is complete when it has no token outside its message places (EXEC-007), no open
  outbox entry (a message entry stays open until it is delivered or found undeliverable, STORE-015) and no enabled
  transition. The transaction that leaves an instance in this state (a firing, the closing of its last open message
  entry, or its creation if the initial marking is already so) completes it: it appends a completion record to the
  journal after the record of the firing, if there is one, increments the version once more and marks the instance
  complete. An accepted token that answers an outbox entry and an accepted message never complete an instance, since
  the instance was not complete before and they add no token outside the message places. A complete instance stays
  complete; the shell schedules it no more. Tokens in message places stay in its marking.

## Outbox and inbox

A firing creates one outbox entry per request of the fired transition (NET-007, NET-012). The net core knows of a
request only its kind, its inbox places and, for a timer, its duration (a message request names no place); the rest
belongs to the shell's description of the net. An outbox entry holds:

- its id (FIRE-009) and its kind: `effect`, `timer` or `message`;
- its state: open, or closed with an outcome (`result`, `failed`, `fired`, `withdrawn`, `delivered` or
  `undeliverable`);
- for an effect: the handler that carries it out, its inputs (FIRE-010), its result place and failure place, the names
  of its result variables, the attempt limit and the lease duration (CONC-008), the current attempt number (0 before
  the first attempt) and the expiry of the current lease;
- for a timer: its inbox place and its deadline (NET-008);
- for a message: its target, name, values, sequence number and delivery attempts (see below).

A token in an inbox place carries, besides its id and timestamp, the id of the outbox entry it answers, or for a
message the message name and id (STORE-012). Its journal record holds the place, the timestamp, that id and the values
written with the token (FIRE-011, DATA-007), so replay rebuilds the token and the instance data completely.

- **FIRE-009** The id of an outbox entry is derived from the process instance, the journal position of the firing that
  created it (the version that firing produced, counted from 1) and the index of its request within that firing
  (counted from 0). It is unique among the outbox entries of the engine and
  never reused, and it appears to the outside as text of the form `instance-position-index`, for example `17-42-0`.
- **FIRE-010** The inputs of an effect are a copy of the instance data variables that its request names, taken after
  the writes of the firing and stored in the outbox entry. Every attempt of the effect receives the same inputs, under
  their aliases (DATA-009).
- **FIRE-011** The transaction that accepts the result of an effect writes the result values into the instance data,
  under result variables that the request declares, which the handler names by their aliases (DATA-009; a result may
  leave some of them unset), and the token into the
  result place; the journal record of the
  token holds the values. A result whose values fail the check of DATA-002 is dropped like the result of a stale
  attempt. When the last attempt expires, a failure token without data enters the failure place instead.
- **FIRE-012** A firing that resets inbox places (NET-010: a withdraw, or the cancel of a scope whose places include
  inbox places) closes, in its transaction, every outbox entry of the instance that was open before the firing and
  answers into one of them, with the outcome `withdrawn`: for an effect an entry whose result or failure place is
  reset, for a timer an entry whose place is reset. The entries follow from the reset places of the transition alone,
  whichever part of the process opened them. The record of the firing in the journal names its transition and its
  binding, so replay repeats the reset (FIRE-004). Afterwards:
  - a later answer to such an entry is rejected (STORE-010), and no new attempt begins after the commit, since a lease
    can no longer be written to a closed entry (STORE-009);
  - an attempt whose lease had committed before the firing may still go to its handler, once (CONC-010); its answer is
    rejected like any other, so the shell needs no check before the hand-out;
  - an attempt that is already running is not recalled: the effect may have happened or may still happen outside the
    engine, and the engine does not compensate it. Handlers therefore work idempotently on the effect id (FIRE-007);
  - a message entry answers into no place, so no reset closes it: a message that has been sent stays on its way when
    its sender cancels a scope.

### Message entries, keys and streams

A message entry is the request of a sender to hand one message to another instance. It carries, besides the fields
every entry has (the id of the message is the id of the entry, FIRE-009):

| Field | Content |
|---|---|
| target | the name of the receiver's process and the key value that picks its instance (`text` or `int`, as the receiver declares its correlation variable, LANG-016) |
| name | the message name |
| values | a copy of the variables that the request names, taken after the writes of the firing (FIRE-010) |
| stream | the sender instance, the target process, the key value and the name together; the entries of one stream are numbered |
| sequence | the number of the entry in its stream, from 1 (STORE-015) |
| attempt limit, retry delay | from the request, written by the compiler (LANG-017): how many attempts may find no instance with the key, and the time between two such attempts |
| attempt, next attempt | the number of attempts that found no instance, and the earliest time of the next one (empty before the first) |
| reason | when the outcome is `undeliverable`: `complete`, `no_place`, `key_used`, `values` or `unknown_key` (STORE-016) |

The store keeps three more records for messages between instances; with the entries they are the contract that the
model store and the embedded store both meet (STORE-014 to STORE-016):

| Record | Identity | Content | Written |
|---|---|---|---|
| key index | process name and key value | the instance | in the transaction that creates the instance (STORE-014) |
| stream index | stream and sequence number | the entry | with the entry (STORE-015) |
| accepted message ids | instance and message id | nothing | in the transaction that accepts the message or creates the instance by it (STORE-012) |

The key index covers all versions of a process that declare a correlation variable, and an open-entry index serves the
scan of the shell (CONC-009). The receiver deduplicates on the id of the message.

## Store contract

The net core and the shell assume the following from the store; for them these are trusted assumptions. The embedded
store establishes STORE-003 and STORE-009 to STORE-016 with its own code, checked by tests, and the others by relying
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
  nothing: a firing, a lease, a token that answers an outbox entry, a message (STORE-012) and a delivery (STORE-016). A
  message whose id the instance accepted before is no write (STORE-012).
- **STORE-012** A message for an instance, from outside or from another instance (STORE-016), is accepted only if the
  instance exists and is not complete, its process version has a message place for the message name, that place holds
  no token, the instance has not accepted a message with the same id, and the values that come with it pass the check
  (DATA-007). Accepting writes the token into the message place of its name, the values and the journal record,
  records the message id and increments the version current in the transaction, all in one transaction; otherwise
  nothing changes, and the caller learns why, checked in this order: the instance is unknown, the instance has accepted
  a message with this id before, the instance is complete, there is no place of that name, the place holds a token
  (*occupied*), or the values fail the check. A message whose id the instance has accepted before is answered as
  accepted before, whatever else is the case, and changes nothing, so a sender that tries again learns that its message
  got through, also after the instance has completed. The ids count per instance across all message names: an id
  accepted under one name is answered as accepted before under any other. The ids are kept as long as the instance is
  stored, also after it is complete, until it is archived. They share one space with the ids of message entries
  (FIRE-009): a caller of the engine keeps off the form `instance-position-index` for its own ids.
- **STORE-013** A deployment is stored in one transaction: all process versions of its bundle, each with its net, its
  description and its source, or none. A stored process version never changes, and every instance names the process
  version it was created from. The description that is stored holds, besides what EXEC-001 lists, the capacity of every
  place (EXEC-010) and the alias of every input and result variable of every effect request (DATA-009); a store reads
  them back as it wrote them. A store written before these two fields existed is not read (the specification keeps no
  old data until the first release).
- **STORE-014** A process whose versions declare a correlation variable (LANG-016) has at most one instance per key
  value, over all the versions that declare it. The key index maps the name of the process and the key value (a `text`
  of at most 1 KiB, or an `int`) to the instance. Every creation of an instance of such a process, a start with data
  (TRANS-002) or a message start (TRANS-024), takes the key value from its data (for a message start from the key of
  the message) and writes the index entry in the transaction that creates the instance. If the data hold no value for
  the variable, the value has the wrong type or is too long, or the entry exists already, the creation is rejected
  with the reason (*key missing*, *key invalid*, *key used*) and nothing changes. An entry is never changed or
  removed, also not when its instance completes, until the instance is archived (not specified yet). Since only the
  creation writes the correlation variable (LANG-016), the index never has to follow a change of data.
- **STORE-015** A firing creates one message entry per message request of its transition (FIRE-002, NET-012), in its
  transaction. The entry is open and holds the target, name and values of its request, the attempt limit and retry
  delay of the description, no attempt yet, and the next sequence number of its stream: 1 for the first entry of the
  stream, otherwise one more than the highest number the sender has used for it. An entry is closed once, by a
  conditional update that needs it open (as in STORE-009 and STORE-010), with the outcome `delivered`, or
  `undeliverable` and a reason; a second closing finds it closed, changes nothing and tells the caller. Closing
  appends a journal record that names the entry, its outcome and its reason, increments the version current in the
  transaction (it does not check the version a firing was computed on, as for a token, STORE-003), changes neither the
  marking nor the data of the sender, and sets its ready hint (CONC-009). If it leaves the sender complete (FIRE-008,
  STORE-011), the same transaction appends the completion record. A closed entry is never opened again; it stays in
  the store with its outcome and reason until the sender is archived, so a message that was not delivered stays
  visible.
- **STORE-016** A delivery tries to bring the message of one open entry *e* to its receiver in one transaction. The
  first of these rules that applies decides:
  1. An entry of the stream of *e* with a lower sequence number is still open: nothing changes, *e* waits.
  2. The key index names an instance *R* for the target process and key:
     1. *R* has accepted the id of *e*: nothing changes; the message is delivered.
     2. The name is that of the message start of the process version of *R*: *e* is closed `undeliverable` with the
        reason `key_used` (a second start with the key, also when *R* has completed since).
     3. *R* is complete, or its process version has no message place for the name: *e* is closed `undeliverable` with
        the reason `complete` or `no_place`.
     4. The values fail the check (DATA-007): *e* is closed `undeliverable` with the reason `values`.
     5. The place of the name holds a token: nothing changes, *e* waits.
     6. Otherwise *R* accepts the message as STORE-012 says; the message is delivered.
  3. There is no such instance, and the newest version of the target process has a message start with the name of *e*:
     the transaction creates the instance with the values of the message and the key (TRANS-024, STORE-014); if the
     values or the key fail the check, *e* is closed `undeliverable` with the reason `values` and nothing is created.
     Otherwise the message is delivered.
  4. There is no such instance and no start: if the time is before the next attempt of *e*, nothing changes. Otherwise
     the transaction counts an attempt at *e* and sets its next attempt to the time plus the retry delay; if the
     attempts have reached the limit, it closes *e* `undeliverable` with the reason `unknown_key`; otherwise *e* waits.

  A closing in the rules above is part of the delivery transaction, since nothing has been written to a receiver. A
  message that is *delivered* is not closed there: the entry is closed in a transaction of its own right after
  (STORE-015). A crash between the two leaves *e* open, and the next delivery finds the id accepted (rule 2.1), so the
  message arrives once however often the delivery runs. The rules read the state of the store only, so any number of
  workers may deliver in any order. A message of a stream that is closed as undeliverable no longer holds back the later
  ones.

The embedded store meets the contract with SQLite in WAL mode behind one writing connection (see
[ADR 0006](../adr/0006-embedded-store-sqlite.md)). It relies on these assumptions:

- **STORE-006** SQLite implements atomic commit, WAL and durability as documented for the chosen settings.
- **STORE-007** `fsync` on Linux and `F_FULLFSYNC` on macOS reach the storage medium before they return, and the
  storage device does not lie about flushes.
- **STORE-008** The file system is local and supports POSIX locks; no other process writes to the database file.
