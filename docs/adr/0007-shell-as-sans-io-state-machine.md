# Shell as a sans-IO state machine, driven by standard-library threads

The logic of the shell (scheduler, ready hints, firing workers, effects with leases, the timer service and the restart
scan) is a deterministic state machine without input and output of its own: it takes events (a reply of the store
thread, a report of a handler, the current time of the injected clock, a start or a stop) and returns commands (a
write for the store thread, a read of an instance, an attempt to hand out, a wake-up at a time). It reads no clock,
opens no file and starts no thread. A driver connects it to the world: in the first version plain threads and bounded
channels of the Rust standard library (`std::thread`, `std::sync::mpsc::sync_channel`), with one thread for the store
(ADR 0006), a configured number of firing workers and a pool for handlers. The thread that runs the state machine also
reads the clock and waits for the next wake-up. The shell adds no dependency. A driver on an asynchronous runtime such
as tokio may follow when an embedding needs one; it would drive the same state machine. The server does not need one: it
connects its own runtime to these threads with channels ([ADR 0009](0009-standalone-server.md)).

External work runs in the same process here; handlers in other processes are served by pull in the server
([ADR 0009](0009-standalone-server.md)). An effect names a handler; the embedding registers handlers behind a
trait, and the shell calls a handler with the effect id, the attempt number and the inputs, and takes its report
(result values or an error) through a reply value that may be used late, twice or never. A controllable fake handler
(hang, report late, report twice, fail) serves the tests.

We chose this because the shell is where the protocol model applies, and a state machine without input and output can
be driven step by step by the model-based tests, its crash points can be enumerated (every command is a hand-off to
the outside, and dropping the state machine is a crash), and the clock is a value, so no firing can read it. Threads and
channels of the standard library keep the engine light and its build small. The price is that I/O-heavy handlers
occupy a thread each while they run, and that embeddings built on an asynchronous runtime need a second driver.

## Considered options

- **tokio from the start:** natural for I/O-heavy handlers and timers, and many embeddings already use it, but a large
  dependency for an embedded engine, and tests of an async shell need a controllable runtime to stay deterministic.
- **Logic written directly against threads or async tasks:** less code at first, but the protocol steps would be spread
  over threads, and model-based tests and crash enumeration would have to work through timing.
- **Handlers in other processes (HTTP or similar):** needed for workers in other languages and on other machines, but
  it brings authentication, serialization and partial failures of its own; not behind the handler trait, because a
  handler that keeps its reply frees its slot and the effect worker would lease every open entry at once. The server
  serves them by pull instead ([ADR 0009](0009-standalone-server.md)).

## Consequences

- The model-based tests call the state machine directly and replay traces of the protocol model action by action; the
  driver gets its own, smaller tests.
- Only the driver reads the clock and passes the time as an event; the clock is a trait with the system clock and a
  controllable test clock (TIME-001).
- Every reply to a write comes from the store thread after the commit (STORE-004), so a store error stops all replies
  at once (STORE-005).
- A handler must be safe against being called again with the same effect id; the shell guarantees at least once, not
  exactly once.
