# Supported constructs

The workflow layer follows BPMN 2.0 semantics and terminology where BPMN has a clear, verifiable interpretation. This
page names each construct as core, deferred or dropped. The translation scheme of each construct is a requirement in
[translation.md](spec/translation.md); a net picture is added here as the construct is implemented.

## Core

| Construct | Notes | Translation scheme |
|---|---|---|
| Sequence, parallel split and merge, exclusive choice and merge, cycles, standard loop | exclusive choice: conditions as guards, in order, default flow; without a match the token stays | TRANS-008, TRANS-003, TRANS-011, TRANS-012 |
| Deferred choice (event-based gateway) with timer and message catches | the first event wins; timers of the other branches are withdrawn | TRANS-014 |
| Multi-choice, multi-merge | inclusive gateway | open |
| Task kinds: service, script, business rule, send, receive, user, manual | external work as start and completion firings; a script runs in a handler, not in the engine; a failure without a catcher leaves the instance stuck | TRANS-009, TRANS-010, TRANS-013 (receive) |
| Embedded sub-process and call activity | embedded: in place; call: inlined from the same deployment, with its own namespace for data; no recursion | TRANS-015, TRANS-016 |
| Scope cancel (interrupting boundary events, terminate end event, aborting a sub-process) | resets the tokens of one properly nested scope | open |
| Event sub-process, interrupting and non-interrupting | handler net on top of scope cancel | open |
| Multi-instance: sequential, fixed count, count known at run time | token identity; no completion condition | open |
| Inclusive split; inclusive join in acyclic blocks | dead-path elimination; compile error in a cycle | open |
| Partial join (n out of m) | counter place; later arrivals are ignored | open |
| Intermediate timer and message catch | time and messages as tokens in inbox places | TRANS-013 |
| Message start, throw, error and message end, boundary events | error catcher resolved statically | open |
| Message flow between processes, correlation | outbox and inbox; correlation by key fields | open |

## Model check

The model check ([soundness.md](spec/soundness.md)) covers every construct that the compiler translates, as it
explores the translation. It finds, among others, an exclusive split whose branches end in a parallel join (the join
waits for ever), a parallel split whose branches meet in an exclusive merge (two tokens on the outgoing edge), a loop
without an exit, an event-based gateway with an outgoing branch that cannot be taken, and a conditional split without a
default whose conditions over control data do not cover every value. Constructs of later milestones become part of the
check with their steps in the reference stepper.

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

## Deviations from BPMN

- **Messages wait.** A message from outside waits in its place until a catch consumes it, at most one per message
  name: a second message of that name is rejected until the first is consumed, so a catch always reads the values of
  the message it consumes (EXEC-006). BPMN drops a message that no catch awaits.
- **Failed tasks.** Until boundary events exist, a task whose effect fails leaves the instance stuck and visible
  (TRANS-010) instead of raising an error that could end it.

## Dropped

The complex gateway with a free activation condition (only its n-out-of-m case is well defined, and that is the partial
join) and recursion (needs dynamic instantiation of nets).
