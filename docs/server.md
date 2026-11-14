# Server operation

Draft: this describes how the standalone server ([ADR 0009](adr/0009-standalone-server.md)) is meant to be operated.
The server does not exist yet; the behaviour is fixed when the first stage is built, and this page changes with it.

- **Platforms:** Linux and macOS.
- **Data:** one directory with the store file. The server holds the only writing connection (ADR 0006). The default
  profile is `durable`.
- **Configuration:** one file whose values environment variables override. The attempt limit and the lease of an effect
  come from the process model; the shell has no defaults for them. LANG-009 has the compiler write them into every request, so the
  fallback that CONC-008 allows never applies.
- **Access:** the server listens on the loopback address and checks one static token, which can be switched off. It
  has no roles, no tenants and no transport encryption; a reverse proxy in front of it adds what a deployment needs.
- **Logs:** structured, on the standard error stream.
- **Metrics:** an endpoint in a text format, with the queue lengths of the shell, the open leases and the latency of a
  commit. The shell and the store do not expose these counts yet.
- **Backup:** a command saves a consistent copy of the store while the server runs. The server holds the exclusive lock
  on the store file, so the copy is made through the server, with a function of the store that does not exist yet.
- **Termination:** on `SIGTERM` the server hands out no new attempt and starts no new firing, lets the writes under way
  commit, and exits.
- **Start:** recovery is the scan at start (FIRE-006); nothing has to be asked for.
- **Tests:** in a test configuration the server takes its clock from the test, and the clock keeps its time across a
  restart, so that a timer of seven days can fire in a test and a crash test can restart the server.

## API conventions

- **Values:** a value on the wire keeps its type in the instance data (DATA-001). JSON numbers lose precision above
  2^53, so `int` and `bytes` are encoded explicitly, and the 64-bit identifiers, versions and timestamps like `int`.
- **Keys:** the start of an instance carries a key chosen by the client; a repeated start returns the same instance. A
  message carries its message id. How long a key is kept, and what a repeat after the instance has completed returns, is
  fixed in the specification.
- **Reports:** a report of a handler is answered as accepted, stale or refused, derived from the reply of the store;
  during shutdown it is answered with an error.
- **Event stream:** server-sent events as hints about changes. It is fed by the notices of the shell, which can be missing
  after a stop; a client that needs the whole history reads the journal.
- **Worklist:** a query over the open `user_task` entries, by the performer of the task and by user identifier. A claim
  and a return are written to a table of the server in the store file; the server refuses a completion by anyone but the
  claimant. The identifier is supplied by the caller, so with one static token a claim is a marker for cooperation.
