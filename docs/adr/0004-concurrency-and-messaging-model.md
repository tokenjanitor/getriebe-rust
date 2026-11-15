# Concurrency and messaging model

Firings of one process instance are serialized: one transition fires at a time, and a run is equivalent to a
sequential sequence of firings. Parallelism comes from many instances and from external work running side by side. A
node lets one worker handle an instance at a time through a queue per instance; the version check of the store contract
is the safety net, and a conflict is retried. Properties hold for every choice among enabled transitions; the scheduler
only refines it, deterministically by default, and must be weakly fair. Between instances at most a bounded number of
consecutive firings runs per turn, and instances take turns.

Instances communicate only through the outbox and inbox: a message is an outbox entry of the sender, and a delivery
worker writes it into the receiver's inbox in the receiver's own transaction, at least once and deduplicated by message
id. The sender does not wait: its token goes on, and only the completion of the instance waits until the entry is closed
as delivered or undeliverable. A receiver is picked by a process and a *correlation key*, the value of the one variable
that the receiving process declares as its correlation variable; the store keeps an index from key to instance, and a
key value belongs to one instance for ever, so a message that arrives twice or late cannot start a second instance. A
message that is not accepted yet is tried again; one that can never be accepted is closed as undeliverable and stays
visible. External work is handled with a lease; an expired lease re-issues the work with the same effect id, stale
results are dropped, and after a bounded number of attempts a failure token enters the instance.

**Guaranteed:** the total order of firings per instance; consumption in commit order of tokens in the same inbox place;
messages of one sender to one instance with the same name in the sender's order. **Not guaranteed:** a global order,
order between instances, between messages of different senders, or between messages of different names.

Order is per sender, receiver and name, not per sender and receiver: a message is accepted only when every earlier
message of its stream is closed. A stricter order would let one message block all later ones whatever their names. The
receiver holds at most one message per name (STORE-012), so a second message of a name has to wait for the first to be
consumed; had the order spanned names, a sender that sends A, A, B would block B behind the second A for as long as the
receiver waits for B first.

We rejected parallel firings inside one instance for now. They are verifiable in principle (independent transitions
commute) but need finer isolation in the store contract and an atomic completion check across branches, and they gain
little because firings are short and external work already runs in parallel.

We rejected a sender that waits for its message: a failure token at the send node, or an answer about the delivery,
would make every send a wait and turn the model of the sender into one that needs the receiver to run. A model that
needs an answer awaits a reply message, with a timer at an event-based gateway if it must not wait for ever.

We rejected keys that are valid only while their instance runs: a message repeated after a crash between delivery and
closing would find the key free and start a second instance. Keys stay until the instance is archived.

## Consequences

- No janitor-like process is needed for completion: the transaction that leaves an instance complete (a firing, or the
  closing of its last message entry) also records its completion.
- The ready-to-run hint for an instance is only a hint; the marking is the truth, so a lost hint is found again by a
  scan of instances with enabled automatic transitions.
- Throughput is measured with a reference benchmark but not optimized yet. The store may batch commits as long as each
  firing stays atomic and no answer leaves before the sync.
- A sender that sends faster than its receiver consumes holds its entries open and does not complete; the stuck
  instance is visible by its open entries, as an instance that waits for a failed effect is.
- A key value is never reused until archiving, so a long-lived system accumulates index entries; archiving has to
  remove them with their instances.
