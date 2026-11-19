# Roadmap

Getriebe grows in vertical increments. Each milestone is a thin slice through every layer it needs and ends with
something that runs. Each one has an example as its acceptance test. The examples are described in
[examples/README.md](../examples/README.md); the requirement ids are in [spec](spec/README.md).

| Milestone | Content | Acceptance test |
|---|---|---|
| **M0 Foundation** | Cargo workspace with the crates `getriebe-core` (net core, verified with Verus) and `getriebe-store` (SQLite and a model store); pinned toolchains; local gate scripts for quick checks and for merges; a check that every requirement id is listed in the status table; license; pull-request workflow | the gates pass |
| **M1 First slice** | Net core with token identity: enabling and firing with a binding, a journal record per firing, and journal replay, all proven. SQLite store with one transaction per firing and a version check, `durable` and `dev` profiles, and a model store as test oracle. A synchronous driver; nets are given as Rust structures | a pure net runs durably; after a kill at any point, the recovered state equals the model up to the last commit |
| **M2 Effects and inbox** | First the protocol model in Quint. Then inbox places, requests and token timestamps in the net core; instance data with typed variables declared per net version; the store thread with group commit; the shell as a state machine driven by threads ([ADR 0007](adr/0007-shell-as-sans-io-state-machine.md)); the outbox and in-process handlers with leases; inbox tokens with effect ids; a timer service with an injectable clock; model-based tests; and a first reference benchmark, with its results in [benchmark.md](benchmark.md). Nets are still given as Rust structures | crash and recovery: wherever the process crashes, the result is the same as without the crash, and no effect is lost |
| **M3 Workflow layer** | Compiler for the text notation: basic control flow and tasks, conditions on control data at gateways (guards outside the net core), the event-based gateway with timers withdrawn by the net core, messages from outside addressed by instance, translation into nets, versioned deployment, diagrams from the example files | the three introductory examples compile and run |
| **M4 Model checking** | A model check as a component of its own ([ADR 0011](adr/0011-model-check-by-explicit-state-exploration.md), [soundness](spec/soundness.md)): exhaustive search with a budget over the state space of the reference stepper, a verdict per property (option to complete, one token per place, no dead transitions), profiles and a policy per property (`enforce`, `warn`, `skip`; `warn` by default), a counterexample run with diagnostics, called by `getriebec check` and by the engine, a measurement of its cost | a flawed model is rejected with a run that shows where it gets stuck, under the policy `enforce` |
| **M5 Cancellation and events** | The reset of a scope in the net core (proven), scope cancel, boundary events at tasks and sub-processes, event sub-processes, terminate, error events and the catching of failed tasks; two stages: boundary events at tasks need only the withdraw, the rest needs the reset | timeout and cancel: when a deadline expires, the whole scope is cancelled cleanly, no token is left behind, the instance ends |
| **M5b Messages between instances** | Messages between instances with correlation: throw, send and message end events, message start, one correlation key per process, delivery in order per sender, receiver and name, a bounded retry for a key that no instance has yet; runs alongside M5 and M6 | an example in which an order and its payment exchange messages: every message arrives once, in order per name; a message to a completed instance is rejected and stays visible; a used key is rejected at start; model-based tests of the protocol model with messages |
| **M6 Multi-instance and joins** | Multi-instance with a fixed count or a count known at run time (bounded: the body is unfolded up to 16 times, parallel and sequential), partial join with counters, inclusive split and join in acyclic blocks with dead-path elimination; a capacity per place in the description, which the model check holds each place to, and an alias for the inputs and results of an effect; runs alongside M5 and M5b | multi-approval: two of three approvals suffice, late ones are ignored and no token is left behind, the number of reviewers is known only at run time, and the model check finds the model sound |
| **MVP** | Documentation pass, start of the handbook and tutorials, a checkpoint of the trusted base and of tool upgrades | all examples pass; no requirement of the core is still open |

Model checking comes before cancellation, because the soundness of models that use scope cancel is checked per model
([ADR 0002](adr/0002-scope-of-supported-constructs.md)); later milestones extend the check with their steps. Effects
come before the workflow layer, because the introductory examples already use external work and timers.

Later milestones are refined when they start, with what the earlier ones taught.

## Standalone server

The server ([ADR 0009](adr/0009-standalone-server.md)) starts after M3 and runs alongside M4. It is not part of the MVP
row. It has two stages, each a thin slice that ends with something that runs.

| Stage | Content | Acceptance test |
|---|---|---|
| **Server 1: server with remote handlers** | `getriebe-server` with configuration, deployment of bundles with the compiler in the server, starting instances, queries, the journal, messages from outside, an event stream, the pull mode of the effect worker, remote handlers, operation (logs, metrics, backup, termination), a clock for tests, a command-line tool, the OpenAPI document | `waiting.getriebe` runs over HTTP with a remote handler that is not written in Rust, a message and a timer; the test setup moves the injected clock, so the timer does not take its real duration |
| **Server 2: worklist, administration, distribution** | The entry kind `user_task` and the worklist of user tasks (claims are kept by the server, outside the engine), administration (open failures and the state of shell and store; retrying an effect, and ending an instance with the cancellation of M5), a release script for the binary, preparation for publishing the crates; example user interfaces in a repository of their own | `approval.getriebe` and `parallel.getriebe` (as a bundle with the process `invoicing` that it calls) run over the API, and a test client completes a user task; the example interface is checked in its own repository |

Together they are accepted by crash and recovery over the server: an example run is killed with `SIGKILL` in the middle
and, after the restart, ends in the state of an uninterrupted run of the same example, and no effect is lost.
