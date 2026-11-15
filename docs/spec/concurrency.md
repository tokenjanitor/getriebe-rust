# Concurrency, messaging and time

For a deployed process, an enabled transition is one whose guard also holds (EXEC-003).

- **CONC-001** Firings of one process instance are serialized. Every run is equivalent to a sequential sequence of
  firings.
- **CONC-002** A conflicting write (stale version) is retried, not discarded.
- **CONC-003** Every property holds for any choice among the enabled transitions. The scheduler only refines the choice.
- **CONC-004** The default scheduler is deterministic and weakly fair: a transition that stays enabled fires eventually.
  It walks the transitions in a cyclic order that starts after the transition that fired last, so it reaches every
  transition within one round. When it reaches an enabled transition that competes with other enabled transitions
  (CONC-011), it fires the one among them whose firing time (NET-008) is the earliest, and among equals the first in
  the order of the net's transitions. So the event that happened first wins a race, and a choice remains a refinement
  of CONC-003: any other choice would be allowed too.
- **CONC-005** At most a configured number of consecutive firings of one instance runs per turn; instances take turns.
- **CONC-006** Instances communicate only through outbox and inbox. A delivery worker writes a message into the
  receiver's inbox in the receiver's own transaction, at least once, deduplicated by message id. A message to a
  completed instance is rejected, and the sender's outbox entry is closed as undeliverable.
- **CONC-007** Guaranteed order: the firings of one instance are totally ordered; tokens in one inbox place are consumed
  in commit order; messages of one sender to one instance arrive in the sender's order. No global order, no order between
  instances or between different senders.
- **CONC-008** External work is handed out with a lease. An expired lease re-issues the work with the same effect id.
  The attempt limit and the lease duration come from the request and are stored in the outbox entry when it is created;
  the shell has no defaults for them. A handler that reports an error ends its attempt early: if the attempt is still
  current, the shell treats its lease as expired. After the last attempt expires, a failure token enters the instance.
- **CONC-009** Every change that can enable a transition of an instance (an inbox token, the closing of an outbox
  entry) sets the ready hint of the instance. A worker that finds nothing to fire clears the hint first and then reads
  the instance again. At start the shell scans all instances and all open outbox entries.
- **CONC-010** An attempt is handed to its handler right after its lease has committed, and well within the lease: if
  less than a configured margin of the lease is left when the shell would hand it out, it lets the lease expire
  instead. The last attempt of an entry that stays open is the exception: it is always handed out, however little of
  its lease is left, even none, so that every effect is executed at least once (FIRE-006). Only a crash, a store error
  or a shutdown between its lease and its hand-out keeps it from its handler. An entry that a reset closes (FIRE-012)
  is no longer open: the shell hands out no attempt for it after it has seen the closing, and an attempt whose lease
  committed before the closing may still be handed out once. Closing and hand-out are not one transaction, so the
  handler can get one call for an entry that is closed by then, and the shell cannot recall a call that runs.

- **CONC-011** Two enabled transitions compete when some place holds too few tokens for both: whichever fires first
  disables the other (the completion of a task and a boundary event on its busy token, a timer and a message at an event-based gateway, the
  end of a scope and an event sub-process that handles it). The specification allows either outcome, and every
  property holds for both (CONC-003). The version check (STORE-003) settles only concurrent writers, not which of the
  two transitions the scheduler picks. What the other one asked for does not stay behind: the firing takes back its
  requests (TRANS-014, FIRE-012), and a late answer to a closed entry is rejected (STORE-010), so a result that arrives
  after its task was cancelled changes nothing.

## Time

Timestamps and deadlines are milliseconds of the injected clock.

- **TIME-001** Time enters as tokens in an inbox place written by a timer service. The clock is injectable; the shell
  reads it only for the timer service, for leases (writing them, their expiry and the margin of CONC-010) and for the
  transactions that write a result or failure token, accept a message or create an instance. The firing path never
  receives it. A deadline is stored as data in the outbox entry (NET-008).
- **TIME-002** The timer service writes the timer token and closes the timer entry in one transaction (STORE-010), not
  before the deadline and at most once. The timer token carries the deadline as its timestamp, so a chain of timers
  does not drift by the time the engine was down.
- **TIME-003** A result, failure or message token carries the time of the injected clock read for the transaction that
  writes it, and the start time of an instance is the time read for the transaction that creates it.
