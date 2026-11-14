# Roadmap

Statur grows in vertical increments. Each milestone is a thin slice through every layer it needs and ends with
something that runs. Each one has an example as its acceptance test. The examples are described in
[examples/README.md](../examples/README.md); the requirement ids are in [spec](spec/README.md).

| Milestone | Content | Acceptance test |
|---|---|---|
| **M0 Foundation** | Cargo workspace with the crates `statur-core` (net core, verified with Verus) and `statur-store` (SQLite and a model store); pinned toolchains; local gate scripts for quick checks and for merges; a check that every requirement id is listed in the status table; license; pull-request workflow | the gates pass |
| **M1 First slice** | Net core with token identity: enabling and firing with a binding, a journal record per firing, and journal replay, all proven. SQLite store with one transaction per firing and a version check, `durable` and `dev` profiles, and a model store as test oracle. A synchronous driver; nets are given as Rust structures | a pure net runs durably; after a kill at any point, the recovered state equals the model up to the last commit |
| **M2 Effects and inbox** | First the protocol model in Quint. Then inbox places, requests and token timestamps in the net core; instance data with typed variables declared per net version; the store thread with group commit; the shell as a state machine driven by threads ([ADR 0007](adr/0007-shell-as-sans-io-state-machine.md)); the outbox and in-process handlers with leases; inbox tokens with effect ids; a timer service with an injectable clock; model-based tests; and a first reference benchmark, with its results in [benchmark.md](benchmark.md). Nets are still given as Rust structures | crash and recovery: wherever the process crashes, the result is the same as without the crash, and no effect is lost |
| **M3 Workflow layer** | Compiler for the text notation: basic control flow and tasks, conditions on control data at gateways (guards outside the net core), the event-based gateway with timers withdrawn by the net core, messages from outside addressed by instance, translation into nets, versioned deployment, diagrams from the example files | the three introductory examples compile and run |
| **M4 Model checking** | Soundness check per process model over its state space, with a counterexample run and diagnostics | a flawed model is rejected with a run that shows where it gets stuck |
| **M5 Cancellation, events, messages** | Scope cancel, boundary events, event sub-processes; message, timer and error events; messages between instances with correlation | timeout and cancel: when a deadline expires, the whole scope is cancelled cleanly, no token is left behind, the instance ends |
| **M6 Multi-instance and joins** | Multi-instance with a count known at run time, partial join, inclusive join in acyclic blocks | multi-approval: two of three approvals suffice, late ones are ignored, the number of reviewers is known only at run time |
| **MVP** | Documentation pass, start of the handbook and tutorials, a checkpoint of the trusted base and of tool upgrades | all examples pass; no requirement of the core is still open |

Model checking comes before cancellation, because the soundness of models that use scope cancel is checked per model
([ADR 0002](adr/0002-scope-of-supported-constructs.md)). Effects come before the workflow layer, because the
introductory examples already use external work and timers.

Later milestones are refined when they start, with what the earlier ones taught.
