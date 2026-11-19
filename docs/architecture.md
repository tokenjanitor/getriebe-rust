# Architecture

Getriebe has two layers. A **net layer** is a Petri-net engine whose core is provable. A **workflow layer** follows BPMN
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

- **Net core** (crate `getriebe-core`): marking, enabling, firing. Pure, synchronous, the part that is proven (Rust
  with Verus, see [ADR 0005](adr/0005-verification-approach.md)).
- **Store** (crate `getriebe-store`): satisfies the store contract (see [spec](spec/firing.md)). The embedded
  implementation is SQLite in WAL mode behind the store thread, which owns the only writing connection, commits the
  writes waiting in its bounded queue together (group commit) and replies only after the commit
  ([ADR 0006](adr/0006-embedded-store-sqlite.md)); readers serve scans and tools. The reference stepper is the
  execution of a deployed process ([spec](spec/execution.md)) as a pure function; an in-memory model store built on it
  serves as test oracle.
- **Shell** (crate `getriebe-shell`): input and output around the net core (scheduler, firing workers, effect handlers
  with leases, timer service, later delivery of messages between instances). Its logic is a state machine without
  input and output of its own, driven by threads ([ADR 0007](adr/0007-shell-as-sans-io-state-machine.md)): instances
  with a ready hint wait in a queue and take turns; a firing worker reads an instance and prepares its firing, the
  store thread commits it; open outbox entries go to the effect worker and the timer service. The effect worker writes
  the lease of an attempt through the store thread and hands the attempt to its handler, on a pool of handler threads,
  once the lease has committed; the result returns as a token. Only the engine reads the injected clock, for the timer
  service, leases, result and failure tokens and the start of an instance; no firing gets it. Not proven, tested; a
  [protocol model in Quint](../models/quint/README.md) checks its interplay with the store and crashes.
- **Compiler** (crate `getriebe-compiler`): parses a process model into a process graph, checks it and translates it into
  a deployed process, a net with its description: guards, data functions, effect specs and the kinds of inbox places
  ([translation.md](spec/translation.md), [ADR 0008](adr/0008-workflow-layer-compiled-to-net-and-description.md)). It
  also draws diagrams from the graph. It does no input and output; the binary `getriebec` reads files.
- **Model check** (crate `getriebe-check`): a pure function from a deployed process and a configuration to a report
  ([soundness.md](spec/soundness.md),
  [ADR 0011](adr/0011-model-check-by-explicit-state-exploration.md)). It explores the
  states of the reference stepper, abstracted to the marking, the control variables and the open requests, with the
  environment's answers, failures of tasks with a catcher, timers and messages as moves, resets of places (the
  event-based gateway) taken from the stepper, and guards evaluated on three values, in breadth-first order up to a
  budget; the properties are evaluations on the graph. It reads no store and no clock; callers decide when it runs.
  Tested, not proven.
- **Server** (crate `getriebe-server`, planned): runs the engine as its own process with an HTTP API, remote handlers
  and operation tools; it adds no engine logic of its own ([ADR 0009](adr/0009-standalone-server.md),
  [server.md](server.md)).


## Deployment and execution

A deployment is a bundle of process models, compiled and stored as a whole; every process gets a new, immutable
version, and the store keeps the compiled result, not only the source. The engine serves every stored version at once:
each instance runs on the net and the description of its own version, the scans cover all of them, and a version
deployed while the engine runs is served from its first instance on. A message from outside reaches an instance by its
id and the message name. How an instance of a deployed process runs is one transition system, described in
[execution.md](spec/execution.md); the store and the shell implement it durably and concurrently.

The engine (`getriebe_shell::Engine`) offers these calls to an embedding:

- **deploy** (`Engine::deploy::<Checker>(bundle)`) a compiled bundle: the compiler's output, a type of `getriebe-store`,
  so that the shell does not depend on the compiler. The embedding selects a `ModelCheck` type; its default configuration checks every
  process before the single store transaction (SOUND-013). `deploy_with(bundle, checker)` instead uses an explicitly
  configured checker. Both return a `CheckedDeployment`: the created versions in
  `deployment` and the per-process `reports`, in bundle order. A policy rejection returns every report in
  `DeployError::Rejected` and stores nothing. A failed check is `DeployError::Check`, distinct from a finding. The
  whole bundle is also rejected if a lease is not longer than its margin (LANG-009) or the bundle is invalid
  (STORE-013). A store commit failure still has the unknown outcome of STORE-005.
- **check** (`Engine::check(version, checker)`) a stored process version, with another policy or budget if wanted.
  It returns the report, including findings, without redeploying or storing it. The same operation without a running
  engine is `getriebe_shell::check::check_version(reader, version, checker)`; it needs only a store reader, no compiler.
  An entirely skipped check returns `None` and never calls the checker; deployment then returns no reports.
- **start** (`Engine::create`) a process by name (the latest version at the time of the start) or by version, with
  start data. It returns the id of the new instance, or why it was rejected: unknown process or version, data that
  fail the check (DATA-007), or, for a process with a correlation variable, a key that is missing or used already
  (STORE-014, not implemented yet). A start cannot be made idempotent yet.
- **message** an instance: instance id, message name, message id and values. It returns accepted, already accepted
  (same id, so a retrying sender knows it got through), or rejected with the reason: unknown or complete instance, no
  message place of that name, a message of that name still waiting, or values that fail the check (STORE-012).
  Messages from one instance to another do not pass through this call: the shell's delivery worker brings them over
  (STORE-016) and closes the entry of the sender afterwards (STORE-015). A message whose id the instance accepted
  before is answered as accepted before, also when the instance is complete.
- **stuck** (`Engine::stuck`) instances: those with a token in a failure place (TRANS-010), with the task and the
  effect id. Errors of guards and data functions are reported as notices when they happen (DATA-003, DATA-005).
- **answer** an outbox entry from outside (`Engine::answer`), **wait idle** (`Engine::wait_idle`) and **stop**
  (`Engine::stop`).

Instances run in parallel, firings inside one instance are serialized, and external work runs side by side. See
[spec/concurrency.md](spec/concurrency.md) and the ADRs in [adr](adr).

The model checker is selected per call through `getriebe_shell::check::ModelCheck`, whose report and error types belong
to the embedding. The checker holds its configuration and returns the full report with its policy decision: stable
properties under `enforce` must hold (including rejection of `unknown`); `warn` accepts with the report, and
experimental properties never reject. `Engine::deploy` constructs the adapter with `Default`, which selects `warn` for every property with the `quick`
profile. The [application adapter](../crates/getriebe-shell/examples/support/soundness.rs) shows the wiring to
`getriebe-check` and is exercised by the shell's acceptance tests. `SkipCheck` explicitly opts out for an embedding that
does not link the explorer. Raw deployments through `Engine::store()` bypass these shell checks.
