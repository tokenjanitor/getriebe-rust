# Concurrency, messaging and time

For a deployed process, an enabled transition is one whose guard also holds (EXEC-003).

- **CONC-001** Firings of one process instance are serialized. Every run is equivalent to a sequential sequence of
  firings.
- **CONC-002** A conflicting write (stale version) is retried, not discarded.
- **CONC-003** Every property holds for any choice among the enabled transitions. The scheduler only refines the choice.
- **CONC-004** The default scheduler is deterministic and weakly fair: a transition that stays enabled fires eventually.
  It walks the transitions in a cyclic order that starts after the transition that fired last, so it reaches every
  transition within one round. When it reaches an enabled transition that competes with other enabled transitions
  (CONC-011), it fires the one among them whose firing time (NET-008, for the binding with the lowest token ids) is the
  earliest, and among equals the first in the order of the net's transitions, but only if that does not skip a
  transition that stays enabled: the winner may pass over the transitions between the one reached and itself in the
  cyclic order only if its firing leaves none of those that are enabled in the net still enabled; otherwise the one
  reached fires. So the event that happened first wins a race unless an unrelated enabled transition lies between the
  competitors in the cyclic order, where the order decides; the start of each round moves towards every transition that
  stays enabled; and a choice remains a refinement of CONC-003: any other choice would be allowed too. A reset that
  takes away what another transition needs is no competition in the sense of CONC-011, and time does not decide it.
- **CONC-005** At most a configured number of consecutive firings of one instance runs per turn; instances take turns.
- **CONC-006** Instances communicate only through outbox and inbox. A message is an outbox entry of the sender,
  created by a firing (NET-012, STORE-015); the sender does not wait for it: its token goes on, and only the
  completion of the instance waits until the entry is closed (FIRE-008). A delivery worker accepts the message into
  the receiver's inbox in the receiver's own transaction (STORE-016), at least once and deduplicated by message id,
  and closes the entry as delivered in a transaction of its own right after. A message to a completed instance is not
  accepted, and the entry is closed at once as undeliverable; so is a message that cannot be accepted ever (CONC-012).
  Any number of delivery workers run, in any order.
- **CONC-007** Guaranteed order: the firings of one instance are totally ordered; tokens in one inbox place are
  consumed in commit order; messages of one sender to one receiver with the same name arrive in the sender's order,
  since a message is accepted only after every earlier message of its stream is closed (STORE-016); one that is closed
  as undeliverable no longer holds back the later ones. Not guaranteed: a global order, an order between different
  names, between instances or between different senders.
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
  disables the other (the completion of a task and a boundary event on its busy token, a timer and a message at an
  event-based gateway, the end of a scope and an event sub-process that handles it). The specification allows either
  outcome, and every property holds for both (CONC-003). The version check (STORE-003) settles only concurrent writers,
  not which of the two transitions the scheduler picks. What the other one asked for does not stay behind: the firing
  takes back its requests (TRANS-014, FIRE-012), and a late answer to a closed entry is rejected (STORE-010), so a
  result that arrives after its task was cancelled changes nothing.
- **CONC-012** A delivery that cannot be decided yet is tried again. While an earlier message of its stream is open,
  or the place of its name holds a token, it is tried again without limit and without counting an attempt, since the
  receiver may consume later; the sender stays incomplete meanwhile, which shows as an open entry. While no instance
  has the key and the message cannot start one, it is tried again, but not before the next attempt of the entry (the
  retry delay after the previous one), up to the attempt limit, and then closed as undeliverable (STORE-016). A
  complete receiver, a missing place, a second start and invalid values close the entry at once. The shell tries a
  waiting entry again when something changed that may let it through (an entry of its stream was closed, a token left
  the place of its name) and at the latest after its retry delay, so that a lost hint does not leave it waiting
  (CONC-009). Every open entry is thus eventually delivered or closed as undeliverable, unless the receiver never
  consumes. That can hold two instances for ever: each keeps an open entry for a message that the other no longer
  awaits, so neither completes and neither entry can be accepted. The model check is to report such a state once it
  covers messages (SOUND-005).

## Time

Timestamps and deadlines are milliseconds of the injected clock.

- **TIME-001** Time enters as tokens in an inbox place written by a timer service. The clock is injectable; the shell
  reads it only for the timer service, for leases (writing them, their expiry and the margin of CONC-010), for the
  next attempt of a message entry (STORE-016) and for the transactions that write a result or failure token, accept a
  message or create an instance. The firing path never receives it. A deadline is stored as data in the outbox entry
  (NET-008).
- **TIME-002** The timer service writes the timer token and closes the timer entry in one transaction (STORE-010), not
  before the deadline and at most once. The timer token carries the deadline as its timestamp, so a chain of timers
  does not drift by the time the engine was down.
- **TIME-003** A result, failure or message token carries the time of the injected clock read for the transaction that
  writes it, and the start time of an instance is the time read for the transaction that creates it.
