# Supported constructs

The workflow layer follows BPMN 2.0 semantics and terminology where BPMN has a clear, verifiable interpretation. This
page names each construct as core, deferred or dropped. The translation scheme per construct (with a net picture) is
added as the construct is implemented.

## Core

| Construct | Notes | Translation scheme |
|---|---|---|
| Sequence, parallel split and merge, exclusive choice and merge, multi-choice, multi-merge, deferred choice (event-based gateway), cycles, standard loop | exclusive choice: conditions in order, default flow, error if none | open |
| Task kinds: service, script, business rule, send, receive, user, manual | external work as start and completion firings | open |
| Embedded sub-process and call activity | translated as nested or inlined net; no recursion | open |
| Scope cancel (interrupting boundary events, terminate end event, aborting a sub-process) | resets the tokens of one properly nested scope | open |
| Event sub-process, interrupting and non-interrupting | handler net on top of scope cancel | open |
| Multi-instance: sequential, fixed count, count known at run time | token identity; no completion condition | open |
| Inclusive split; inclusive join in acyclic blocks | dead-path elimination; compile error in a cycle | open |
| Partial join (n out of m) | counter place; later arrivals are ignored | open |
| Message, timer and error events | time and messages as tokens in inbox places; error catcher resolved statically | open |
| Message flow between processes, correlation | outbox and inbox; correlation by key fields | open |

## Deferred

| Construct | Reason |
|---|---|
| Arbitrary cancellation regions | Reset arcs make soundness undecidable in general |
| Exact (non-local) inclusive join | Needs look-ahead or a reachability question |
| Completion condition of multi-instance | Rare; needs cancellation of the remaining instances |
| Compensation, transaction sub-process | Rare; needs a journal of completed steps |
| Signal, escalation, multiple and link events | Rare |
| Data, resource and exception patterns beyond BPMN | Beyond the BPMN scope; rare |
| Model syntax for milestone, interleaved routing and critical section | Rare, and BPMN has no construct for them |
| Moving running instances to a new model version | Needs a state mapping between nets |
| Parallel firings inside one instance | Verifiable in principle; little gain, needs finer isolation |

## Dropped

The complex gateway with a free activation condition (only its n-out-of-m case is well defined, and that is the partial
join) and recursion (needs dynamic instantiation of nets).
