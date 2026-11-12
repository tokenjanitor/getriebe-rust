# Durability model: database as source of truth, one transaction per firing

The marking and the data of each process instance are rows in a transactional database; there is no log as the source
of truth. A firing runs in one transaction that consumes and produces tokens, writes instance data, appends outbox
entries and a journal record, and checks the instance version. Side effects run only after the commit. The journal
serves audit; recovery needs no replay, only a scan of the outbox.

We chose this over a log-first design (state derived from a replicated log) because it keeps the verified surface small:
the firing function is pure and its commit is one atomic step. A log would make "replay equals live state" a permanent
contract and force a log format that can never change.

Guarantees after a crash: no committed firing is lost, no uncommitted firing is visible, and every committed outbox
entry is executed at least once. Inside the engine each state change takes effect exactly once. Towards the outside
world delivery is at least once with a stable effect id, and the receiver deduplicates. Results return as inbox tokens
that carry the effect id; duplicates and results of stale attempts are dropped.

## Consequences

- The store is specified as a contract: atomic commit, durability, and isolation per process instance through the
  version check. The contract is a trusted assumption. An embedded implementation comes first; an implementation on a
  server database may follow behind the same contract.
- Time and messages enter as tokens in inbox places. The clock is injected, and the wall clock is never read on the
  firing path. Messages carry stable ids; ids are kept at least until the instance ends.
- Deployed nets are immutable and versioned. A running instance stays on its version.
- Replay of the journal equal to the live marking is a checked property.
