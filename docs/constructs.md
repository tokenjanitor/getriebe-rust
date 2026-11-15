# Supported constructs

The workflow layer follows BPMN 2.0 semantics and terminology where BPMN has a clear, verifiable interpretation. This
page names each construct as core, deferred or dropped. The translation scheme of each construct is a requirement in
[translation.md](spec/translation.md); [Translation schemes](#translation-schemes) below shows a net picture of each
scheme that the compiler implements.

## Core

| Construct | Notes | Translation scheme |
|---|---|---|
| Sequence, parallel split and merge, exclusive choice and merge, cycles, standard loop | exclusive choice: conditions as guards, in order, default flow; without a match the token stays | TRANS-008, TRANS-003, TRANS-011, TRANS-012 |
| Deferred choice (event-based gateway) with timer and message catches | the first event wins; timers of the other branches are withdrawn | TRANS-014 |
| Multi-choice, multi-merge | inclusive gateway | open |
| Task kinds: service, script, business rule, send, receive, user, manual | external work as start and completion firings; a script runs in a handler, not in the engine; a failure without a catcher leaves the instance stuck | TRANS-009, TRANS-010, TRANS-013 (receive) |
| Embedded sub-process and call activity | embedded: in place; call: inlined from the same deployment, with its own namespace for data; no recursion | TRANS-015, TRANS-016 |
| Boundary events at tasks (timer, message, error), interrupting and non-interrupting | the boundary event takes the busy token and withdraws the requests of the task; no reset of ordinary places | TRANS-017, TRANS-019 |
| Scope cancel (interrupting boundary events at a sub-process or call activity, terminate end event) | resets the places of one properly nested scope in one firing | TRANS-005, TRANS-018, TRANS-019, TRANS-020 |
| Event sub-process, interrupting and non-interrupting | handler net on top of scope cancel; a non-interrupting one fires at most once per run of its scope | TRANS-022 |
| Error end event, error catching | the catcher is resolved statically; a catch-all also catches the failure of a task | TRANS-006, TRANS-021 |
| Multi-instance: sequential, fixed count, count known at run time | token identity; no completion condition | open |
| Inclusive split; inclusive join in acyclic blocks | dead-path elimination; compile error in a cycle | open |
| Partial join (n out of m) | counter place; later arrivals are ignored | open |
| Intermediate timer and message catch | time and messages as tokens in inbox places | TRANS-013 |
| Message start, throw, message end, send task | message events between instances; the sender does not wait; the receiver is picked by process and key | TRANS-007, TRANS-024 |
| Message flow between processes, correlation | outbox and inbox; one correlation variable per process; order per sender, receiver and name; a message that cannot be delivered stays visible as undeliverable | TRANS-007, TRANS-024, CONC-006, CONC-007, CONC-012 |

## Model check

The model check ([soundness.md](spec/soundness.md)) covers every construct that the compiler translates, as it explores
the translation. It finds, among others, an exclusive split whose branches end in a parallel join (the join waits for
ever), a parallel split whose branches meet in an exclusive merge (two tokens on the outgoing edge), a loop without an
exit, and a branch whose condition over control data never holds. Constructs of later milestones become part of the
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
- **Failed tasks.** A task whose effect fails and for which no catch-all exists (an error boundary event without code at
  the task or an enclosing scope, or an error event sub-process without code) leaves the instance stuck and visible
  (TRANS-010) instead of raising an error that could end it. A handler reports only a result or a failure, so an error
  with a code is thrown only by an error end event of the model (TRANS-006), and an error boundary event with a code at
  a task never fires: it is rejected.
- **Cancelled work is not recalled.** When a scope or a task is cancelled, the effects that run for it are not stopped:
  their entries are closed, a late answer is rejected, and no new attempt begins (FIRE-012); an attempt leased before
  may still reach its handler once, and the handler may have carried the effect out or still does. There is no compensation. Handlers must work idempotently on
  the effect id.
- **Messages between instances.** A message to another instance is sent without waiting for an answer, as a send task
  or a throw event does in BPMN, and also without an answer about its delivery (TRANS-007). A BPMN correlation key may
  combine several properties; here a process declares one correlation variable, a sender names the receiving process
  and the key variable, and the key value belongs to one instance for ever, also after it has completed, so a late or
  repeated message can never start a second instance (STORE-014). A message waits while the place of its name is taken
  or an earlier message of the same name is still on its way, and the sender is not complete before (CONC-012); a
  message that can never be accepted, for example to a completed instance, stays as a closed entry with the outcome
  undeliverable and does not vanish (STORE-015). A message with a key that no instance has yet is tried again for a
  while, since the instance may be started by another message, and then closed as undeliverable (STORE-016). Messages
  of different names are not ordered with respect to each other.
- **A message after a cancel.** A cancel leaves the message places alone (TRANS-023): a message that waits there stays
  for a later catch, and one that arrives after the cancel is accepted and waits (it never keeps the instance from
  completing). A message boundary event or a message start of an event sub-process consumes a message that arrived
  before its host started, as soon as the host runs.
- **Terminate.** A terminate end event ends the nearest enclosing scope (a sub-process, an event sub-process, a called
  process) and the flow continues behind it; only at the top level of a process does it end the instance. It does not
  recall running effects.
- **Event sub-processes.** A non-interrupting event sub-process, like a non-interrupting boundary event, triggers at
  most once per run of its scope or host (TRANS-019); a later occurrence is not handled. An event sub-process at the
  top level of a process is not supported yet, and a scope with an event sub-process ends only after every handler
  that started has ended. An error thrown inside an event sub-process is not caught by the event sub-processes of its
  own scope.
- **Failures as errors.** The failure of a task after its last attempt is caught by a catch-all (an error boundary event
  or an error event sub-process without code), which BPMN does not define for a technical failure (TRANS-021).
- **Boundary events at a receive task.** A receive task has no state that a boundary event could attach to, so a
  boundary event at one is rejected; an event-based gateway with a timer catch does the same job.

## Dropped

The complex gateway with a free activation condition (only its n-out-of-m case is well defined, and that is the partial
join) and recursion (needs dynamic instantiation of nets).

## Translation schemes

The pictures show the net that the compiler makes of a small model of each construct, with the names it gives
(TRANS-001). Circles are places, double circles inbox places, boxes transitions with their guard; a dotted arrow is a
request (an effect or a timer), whose answer arrives in the inbox place from outside, and `withdraw` in a box names
the inbox places that its firing empties (NET-010). A place with `•` holds a token in the initial marking. Where a
construct has several inputs (incoming edges, or the loop of the node), it has one consuming transition per input,
named after the node the edge comes from or `loop` (`m.a` and `m.b`, `t.start.s` and `t.start.loop`); several
outgoing edges get a token each. The names of a called process carry the id of the call as a first part; its origins
keep the node ids and lines of its own file.

| Construct | Places | Transitions |
|---|---|---|
| edge `a -> b` | `a->b` | |
| task `t` | `t.busy`, `t.result`, `t.failure` | `t.start`, `t.done` |
| timer catch `c` | `c.waiting`, `c.timer` | `c.start`, `c.done`; `c` after an event-based gateway |
| message catch or receive `c` | `message "<name>"`, one per message name | `c` |
| exclusive gateway `x` | | `x.<target>` per edge of a split, `x` for a merge with one input |
| parallel gateway `a`, end `e` | | `a`, `e` |
| event-based gateway `g` | `g.waiting` | `g` |
| sub-process `b` | | `b.entry` |
| call `c` | `c.exit`, and the names of the called process under `c.` | `c.entry`, `c.return` |
| `[loop while=(…)]` on `n` | `n.ran`, `n.back` | `n.again`, `n.leave` |

**Sequence, task and end** (TRANS-008, TRANS-009, TRANS-010): `s -> t -> e`, with `service t [in=x out=y]`. A failure
token stays in `t.failure` next to the busy token, and the instance is stuck.

```mermaid
flowchart LR
  st(("s->t •")) --> tstart["t.start"] --> busy(("t.busy")) --> tdone["t.done"] --> te(("t->e")) --> e["e"]
  tstart -.->|"effect t, in x, out y"| res((("t.result")))
  tstart -.-> fail((("t.failure")))
  res --> tdone
```

**Exclusive split and merge** (TRANS-003): `x -[c1]-> a`, `x -[c2]-> b`, `x ==> d`; the merge `m` has one transition
per incoming edge.

```mermaid
flowchart LR
  in(("s->x")) --> xa["x.a<br/>c1"] --> pa(("x->a"))
  in --> xb["x.b<br/>c2 and not c1"] --> pb(("x->b"))
  in --> xd["x.d<br/>not c1 and not c2"] --> pd(("x->d"))
  ma(("a->m")) --> mta["m.a"] --> out(("m->n"))
  mb(("b->m")) --> mtb["m.b"] --> out
```

**Parallel split and join** (TRANS-011): `f` splits into `a` and `b`, `j` joins them.

```mermaid
flowchart LR
  in(("s->f")) --> f["f"] --> fa(("f->a")) & fb(("f->b"))
  aj(("a->j")) & bj(("b->j")) --> j["j"] --> out(("j->e"))
```

**Standard loop** (TRANS-012): `service n [loop while=(c)]`; the node runs as its own scheme from either input and
tests the condition after each run.

```mermaid
flowchart LR
  in(("s->n")) --> run(["n, as its scheme"]) --> ran(("n.ran"))
  ran --> again["n.again<br/>c"] --> back(("n.back")) --> run
  ran --> leave["n.leave<br/>not c"] --> out(("n->e"))
```

**Timer and message catch** (TRANS-013): `catch t timer "PT1H"` and `catch m message "go"`; all catches and receive
tasks of one message name share its place.

```mermaid
flowchart LR
  in(("s->t")) --> tstart["t.start"] --> waiting(("t.waiting")) --> tdone["t.done"] --> tm(("t->m"))
  tstart -.->|"timer PT1H"| timer((("t.timer")))
  timer --> tdone
  tm --> m["m"] --> out(("m->e"))
  msg((("message #quot;go#quot;"))) --> m
```

**Event-based gateway** (TRANS-014): `g -> paid` (`message "payment"`), `g -> late` (`timer "P7D"`) and `g -> soon`
(`timer "P1D"`). The gateway requests every timer, and each catch withdraws the timers of the others.

```mermaid
flowchart LR
  in(("s->g")) --> g["g"] --> w(("g.waiting"))
  g -.-> lt((("late.timer")))
  g -.-> st((("soon.timer")))
  w --> paid["paid<br/>withdraw late.timer, soon.timer"]
  w --> late["late<br/>withdraw soon.timer"]
  w --> soon["soon<br/>withdraw late.timer"]
  msg((("message #quot;payment#quot;"))) --> paid
  lt --> late
  st --> soon
```

**Embedded sub-process** (TRANS-015): `subprocess b` with the block `bs -> x -> be`.

```mermaid
flowchart LR
  in(("s->b")) --> entry["b.entry"] --> bsx(("bs->x")) --> x(["x, as its scheme"]) --> xbe(("x->be"))
  xbe --> be["be"] --> out(("b->e"))
```

**Call activity** (TRANS-016): `call c [process=q in=a out=r]`, where `q` is `s -> w -> e` and declares `a`, `r` and
`tmp`. The called net is inlined under `c.`, with its own variables `c.a`, `c.r` and `c.tmp`.

```mermaid
flowchart LR
  in(("s->c")) --> entry["c.entry<br/>unset c.a, c.r, c.tmp<br/>c.a := a"] --> sw(("c.s->c.w"))
  sw --> w(["c.w, as its scheme"]) --> we(("c.w->c.e")) --> ce["c.e"] --> exit(("c.exit"))
  exit --> ret["c.return<br/>r := c.r"] --> out(("c->d"))
```

