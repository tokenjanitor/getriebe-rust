# Architecture

Statur has two layers. A **net layer** is a Petri-net engine whose core is provable. A **workflow layer** follows BPMN
2.0 and is compiled into a net at deployment.

## One firing

A worker takes a process instance from its queue, chooses an enabled transition and runs one transaction against the
store: tokens are consumed and produced, instance data is written, outbox entries and a journal record are appended, and
the instance version is checked. After the commit, effects from the outbox run outside the engine. Their results come
back as tokens in inbox places.

```
inbox --> [ firing: one transaction ] --> store (marking, data, outbox, journal)
                                              |
                                  after commit: effects --> results --> inbox
```

## Parts

- **Net core** (crate `statur-core`): marking, enabling, firing. Pure, synchronous, the part that is proven (Rust
  with Verus, see [ADR 0005](adr/0005-verification-approach.md)).
- **Store** (crate `statur-store`): satisfies the store contract (see [spec](spec/firing.md)). The embedded
  implementation is SQLite in WAL mode behind the store thread, which owns the only writing connection, commits the
  writes waiting in its bounded queue together (group commit) and replies only after the commit
  ([ADR 0006](adr/0006-embedded-store-sqlite.md)); readers serve scans and tools. An in-memory model store serves as
  test oracle.
- **Shell** (crate `statur-shell`): input and output around the net core (scheduler, firing workers, effect handlers
  with leases, timer service, later delivery of messages between instances). Its logic is a state machine without
  input and output of its own, driven by threads ([ADR 0007](adr/0007-shell-as-sans-io-state-machine.md)): instances
  with a ready hint wait in a queue and take turns; a firing worker reads an instance and prepares its firing, the
  store thread commits it; open outbox entries go to the effect worker and the timer service. The effect worker writes
  the lease of an attempt through the store thread and hands the attempt to its handler, on a pool of handler threads,
  once the lease has committed; the result returns as a token. Only the engine reads the injected clock, for the timer
  service, leases, result and failure tokens and the start of an instance; no firing gets it. Not proven, tested; a
  [protocol model in Quint](../models/quint/README.md) checks its interplay with the store and crashes.
- **Compiler:** translates process models into nets and checks the rules of [constructs.md](constructs.md).

Instances run in parallel, firings inside one instance are serialized, and external work runs side by side. See
[spec/concurrency.md](spec/concurrency.md) and the ADRs in [adr](adr).
