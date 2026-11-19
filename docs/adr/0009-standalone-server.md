# The standalone server as an adapter over the library

Getriebe also runs as a standalone server: a binary in the crate `getriebe-server` that turns HTTP into calls of the
library. It owns the store file and the shell ([ADR 0006](0006-embedded-store-sqlite.md),
[ADR 0007](0007-shell-as-sans-io-state-machine.md)), compiles process models, and offers one API to every kind of
client: a command-line tool, remote handlers, user interfaces and other programs. The libraries `getriebe-core`,
`getriebe-store` and `getriebe-shell` are kept usable on their own for embedding the engine. The server uses only the
interface that an embedding gets, and user interfaces are plain clients of the API, kept outside this repository. What
the server needs beyond today's library is listed under Consequences; it is not hidden in the server.

**API.** HTTP with JSON, described by an OpenAPI document that lives here, and server-sent events. Commands (deploy a
bundle, start an instance, send a message, report the outcome of an attempt, claim and complete a user task) are
separate from queries (models, instances, the journal of an instance, open attempts per handler name, the worklist,
failures). Starting an instance carries a key chosen by the client, so a repeated start returns the same instance; a
message carries its message id (CONC-006, STORE-012). The answer to a command is derived from the reply of the store, so
it never states more than is committed (STORE-004). The event stream is a hint, not a log: the shell's notices feed it
and can be missing after a stop, and a client that needs the whole history reads the journal. Encodings and the
retention of keys are in [server.md](../server.md) and the OpenAPI document.

**Deployment.** The server receives the source text of a bundle of process models, compiles it itself and answers with
diagnostics. A deployed net is immutable, versioned, and a running instance stays on its version (TRANS-002). As
[ADR 0008](0008-workflow-layer-compiled-to-net-and-description.md) decides, the store keeps the compiled result of every
process version and not only its source, so the server never compiles a stored bundle again under running instances.
Calls between processes are resolved inside the bundle.

**Remote handlers.** An effect names a handler. A handler in another process, in any language, asks the server for an
attempt by handler name with a long poll, receives the effect id, the attempt number, the inputs and the expiry of the
lease, and reports a result or an error. The rules are those of in-process handlers: at least once (FIRE-006, still
open in the status table), safe against the same effect id, only the first result of the current attempt counts
(FIRE-007, CONC-008). The lease of an attempt is written when the handler asks for it, not before, so a handler that is
slow to arrive or absent does not use up attempts. CONC-010 holds up to the hand-out by the server and cannot bound the
delivery over the network: an attempt that is lost on the way, or whose handler crashes, counts against the attempt
limit like one whose lease expires. The effect worker gets a pull mode for this. In the mode of ADR 0007 it writes a
lease as soon as a handler thread is free; in the pull mode the open asks take the place of the slots, one lease is
committed per ask, and the server refuses an ask for a handler name that no deployed bundle uses. There is no renewal of
a lease: an effect declares a lease as long as it needs, and a handler that crashes holds its attempt until the lease
expires.

**User tasks.** A user task is an outbox entry of its own kind, `user_task`, not an effect with a lease. The net is the
one that the workflow layer translates for every task (a start transition, a result place, a completion transition);
only the entry differs. The entry has no attempts and no lease and stays open until the result token that completes the
task closes it. The engine knows nothing of who works on it. Claiming, returning and assigning are the business of the
worklist: the server keeps them in a table of its own in the store file, outside the net, the journal and the protocol
model, and it refuses a completion by anyone but the claimant. The user identifier is an opaque string that the caller
supplies. With one static token for the whole server a claim is a marker for cooperation, not access control. Deadlines,
reminders and escalation are timers and nets of the process model, not leases; a deadline that cancels the task needs
the cancellation of M5.

**Access and runtime.** The server listens on the loopback address by default and checks one static token, or none if it
is switched off; it has no roles, no tenants and no transport encryption. Operation is described in
[server.md](../server.md). No crate of the workspace except `getriebe-server` may use an asynchronous runtime or an HTTP
library, and the libraries get no new dependency; a driver of the shell on an asynchronous runtime that an embedding
wants would live in a crate of its own. The shell stays a state machine on threads and channels; the server connects its
runtime to it with channels, and calls of the library that block on the reply of the store thread run on threads
reserved for them, not on the tasks of the runtime. The observer of the shell must not block. Further dependencies of the
server are approved one by one.

We chose this because one process with one store file is what ADR 0006 delivers, and a standalone engine needs no more to
be useful. The lease protocol already is job locking, so remote handlers add a transport and not a second protocol. A
person is not a handler with a deadline: engines keep human work apart from machine work, and the engine stays free of
users. HTTP and JSON work from every language and from a browser, so user interfaces and handlers are ordinary clients
and test the API from the outside. One compiler in the server avoids clients that disagree on the version of the
language, and the stored compiled nets keep running instances independent of upgrades. Keeping the asynchronous runtime in
the server crate keeps the libraries as light as ADR 0007 wants them.

## Considered options

- **The server in its own repository:** cheap to do later, as long as the server uses only the public interface of the
  libraries; one repository keeps the gates and the verification boundary in one place for now.
- **gRPC:** typed and efficient, but it needs code generation, and a browser needs a proxy. It can be added beside HTTP.
- **Calling remote handlers back at an address they register:** the engine would hold their addresses and retry; pulling
  keeps the lease honest and lets handlers sit behind firewalls.
- **A remote handler behind the handler trait of ADR 0007:** a handler that keeps its reply frees its slot, so the effect
  worker would write the lease of every open entry at once, and the leases of attempts that no handler has asked for
  would expire and use up the attempts. A handler that holds its slot until the remote handler reports has the same flaw,
  because its lease runs while the attempt waits for a remote handler.
- **Renewing a lease, or a heartbeat:** it would find a crashed remote handler early and let long tasks run, but it needs
  a store operation that STORE-009 does not have (it moves a lease only from attempt `n` to `n + 1`) and more protocol.
  The declared lease is enough for a first version.
- **A user task as an effect with a long lease:** it needs nothing new, but the entry has no claimed state, every open task
  would be a lease that the shell watches, and a person who completes after the lease has expired loses the result,
  because the result of a stale attempt is dropped (FIRE-007). Camunda 8 ran user tasks as jobs of a worker and replaced
  them with user tasks of their own, with claim, assign and complete
  ([job workers](https://docs.camunda.io/docs/components/concepts/job-workers/),
  [migration to Camunda user tasks](https://docs.camunda.io/docs/8.7/apis-tools/migration-manuals/migrate-to-camunda-user-tasks/)).
- **Claim and assignment as states of the entry in the engine:** the engine would enforce who completes and the journal
  could name the claimant, but the store contract and the protocol model would grow by two writes and the states of a
  person, and the engine would know users. It can be taken later if audit or enforced assignment is needed.
- **Compiling on the client:** the server would receive nets, and every client would need the compiler in the matching
  version. A command that embeds the compiler to check a bundle offline stays possible and needs no server.
- **Threads without an asynchronous runtime in the server:** fewer dependencies, but every long poll and every event
  stream holds a thread. How many remote handlers one server carries that way is not measured.

## Consequences

- The server needs these additions beyond today's library. Each is a statement of the specification, which the maintainer
  approves.
  - Several nets and versions in one engine, the deployment of a bundle, and messages from outside into an instance. The
    workflow layer specifies them (ADR 0008); this server builds on them once they are implemented. Message start
    events, which create an instance, come with the events.
  - The attempt limit and the lease of an effect are written into every request (LANG-009). CONC-008 still names the
    configuration of the shell as a fallback, which then never applies; the statement should say so.
  - A key for the start of an instance with a defined retention and answer for a repeat, also after the instance has
    completed; start data written in the transaction that creates the instance.
  - A report of a handler that returns its outcome to its caller, and a way to report an error (`Engine::answer` returns
    the outcome of a result today; an error report only ends an attempt early inside the effect worker).
  - The pull mode of the effect worker.
  - A clock for tests that the server accepts in a test configuration and that survives a restart.
  - A backup function of the store, which ADR 0006 does not mention and which may enlarge the trusted base.
  - The entry kind `user_task`. Its statement fixes what the entry carries (inputs, result variables, the performer that
    the notation gives the task, which the notation does not have yet), that it has no attempts and no lease, that a result
    that fails the check of the data is refused and the entry stays open, and that a repeated completion gets the same
    answer. It replaces the wording that outbox entries are `effect` or `timer`, and FIRE-006 has to say that an entry of
    this kind waits for a person and is not executed.
- The worklist table is written through the store thread and tested, not modelled. A claim neither changes the marking nor
  the version nor the journal, so the claimant is not in the journal.
- The protocol model and the model-based tests need the pull mode added, and a person as an actor of the environment, so
  that an open `user_task` entry does not break the assumption that every open entry resolves. Whether the model can
  express a lease that is written only when a handler asks is not yet checked.
- Closing an open entry without an answering token is the reset of a firing (FIRE-012). An entry that no firing resets,
  as an administrator ending an instance from the server would need, does not exist yet (STORE-010 closes only together
  with a token or a reset); the server adds it for user tasks and effects when it needs it.
- The API is a surface that user interfaces and handlers depend on; its queries must stay stable once a first client
  exists. A remote handler must be idempotent on the effect id, as an in-process handler must be, and a long effect needs
  a long lease, so a crash is noticed late.
- One server process owns the store file. Several processes, nodes or a server database need the tier that ADR 0006
  leaves for later.
- The architecture overview, the readme and `docs/constructs.md` take up `getriebe-server` and the user task with their
  first code.
- Publishing the crates and distributing the server binary is a separate step; the crate boundaries and features are kept
  fit for it.
