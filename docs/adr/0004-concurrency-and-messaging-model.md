# Concurrency and messaging model

Firings of one process instance are serialized: one transition fires at a time, and a run is equivalent to a
sequential sequence of firings. Parallelism comes from many instances and from external work running side by side. A
node lets one worker handle an instance at a time through a queue per instance; the version check of the store contract
is the safety net, and a conflict is retried. Properties hold for every choice among enabled transitions; the scheduler
only refines it, deterministically by default, and must be weakly fair. Between instances at most a bounded number of
consecutive firings runs per turn, and instances take turns.

Instances communicate only through the outbox and inbox: a message is an outbox entry of the sender, and a delivery
worker writes it into the receiver's inbox in the receiver's own transaction, at least once and deduplicated by message
id. External work is handed out with a lease; an expired lease re-issues the work with the same effect id, stale
results are dropped, and after a bounded number of attempts a failure token enters the instance.

**Guaranteed:** the total order of firings per instance; consumption in commit order of tokens in the same inbox place;
messages of one sender to one instance in the sender's order. **Not guaranteed:** a global order, order between
instances, order between messages of different senders.

We rejected parallel firings inside one instance for now. They are verifiable in principle (independent transitions
commute) but need finer isolation in the store contract and an atomic completion check across branches, and they gain
little because firings are short and external work already runs in parallel.

## Consequences

- No janitor-like process is needed for completion: the transaction of the firing that leaves an instance complete
  also records its completion.
- The ready-to-run hint for an instance is only a hint; the marking is the truth, so a lost hint is found again by a
  scan of instances with enabled automatic transitions.
- Throughput is measured with a reference benchmark but not optimized yet. The store may batch commits as long as each
  firing stays atomic and no answer leaves before the sync.
