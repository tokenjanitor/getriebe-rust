# Specification

The semantics of the engine as readable text. The formal artifacts (proofs and machine-checked models) decide; this
text explains. If they differ, the text is wrong.

Every requirement has an id of the form `AREA-NNN` and a normative statement. [status.md](status.md) lists every id with
its status and where the proof or test lives.

| File | Area |
|---|---|
| [net.md](net.md) | `NET`: places, transitions, tokens, markings, firing |
| [firing.md](firing.md) | `FIRE`, `STORE`: the transaction of a firing, durability, recovery |
| [data.md](data.md) | `DATA`: instance data, its types, writes and replay |
| [concurrency.md](concurrency.md) | `CONC`, `TIME`: serialization, scheduling, messaging, ordering, time |
| [execution.md](execution.md) | `EXEC`: how an instance of a deployed process runs, as one transition system |
| [translation.md](translation.md) | `TRANS`: process models to nets, deployment, translation schemes |
| [soundness.md](soundness.md) | `SOUND`: the model check: properties, verdicts, policy, counterexamples |
| [notation.md](notation.md) | `LANG`: the text notation for process models |

Status values: **proven** (machine-checked proof), **checked** (model or state-space check), **tested**, **assumed**
(part of the trusted base), **open** (not yet established).
