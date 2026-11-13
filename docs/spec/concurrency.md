# Concurrency, messaging and time

- **CONC-001** Firings of one process instance are serialized. Every run is equivalent to a sequential sequence of
  firings.
- **CONC-002** A conflicting write (stale version) is retried, not discarded.
- **CONC-003** Every property holds for any choice among the enabled transitions. The scheduler only refines the choice.
- **CONC-004** The default scheduler is deterministic and weakly fair: a transition that stays enabled fires eventually.
- **CONC-005** At most a configured number of consecutive firings of one instance runs per turn; instances take turns.
- **CONC-006** Instances communicate only through outbox and inbox. A delivery worker writes a message into the
  receiver's inbox in the receiver's own transaction, at least once, deduplicated by message id. A message to a
  completed instance is rejected, and the sender's outbox entry is closed as undeliverable.
- **CONC-007** Guaranteed order: the firings of one instance are totally ordered; tokens in one inbox place are consumed
  in commit order; messages of one sender to one instance arrive in the sender's order. No global order, no order between
  instances or between different senders.
- **CONC-008** External work is handed out with a lease. An expired lease re-issues the work with the same effect id.
  After a bounded number of retries a failure token enters the instance.
- **TIME-001** Time enters as tokens in an inbox place written by a timer service. The clock is injectable, and the wall
  clock is never read on the firing path. A deadline is stored as data.
