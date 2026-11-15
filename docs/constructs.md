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
| Multi-choice and synchronizing merge (inclusive split and join) in acyclic blocks | dead-path elimination: skipped branches deliver empty tokens; at most 5 branches of tasks and nested blocks; compile error in a cycle | TRANS-004, TRANS-025, TRANS-026, TRANS-027 |
| Task kinds: service, script, business rule, send, receive, user, manual | external work as start and completion firings; a script runs in a handler, not in the engine; a failure without a catcher leaves the instance stuck unless a cancel takes the task | TRANS-009, TRANS-010, TRANS-013 (receive) |
| Embedded sub-process and call activity | embedded: in place; call: inlined from the same deployment, with its own namespace for data; no recursion | TRANS-015, TRANS-016 |
| Boundary events at tasks (timer, message, error), interrupting and non-interrupting | the boundary event takes the busy token and withdraws the requests of the task; no reset of ordinary places | TRANS-017, TRANS-019 |
| Scope cancel (interrupting boundary events at a sub-process or call activity, terminate end event) | resets the places of one properly nested scope in one firing | TRANS-005, TRANS-018, TRANS-019, TRANS-020 |
| Event sub-process, interrupting and non-interrupting | handler net on top of scope cancel; a non-interrupting one fires at most once per run of its scope | TRANS-022 |
| Error end event, error catching | the catcher is resolved statically, inside the process that throws the error; a catch-all also catches the failure of a task, also one in a called process | TRANS-006, TRANS-021 |
| Multi-instance: parallel and sequential, fixed count, count known at run time up to a bound | up to 16 copies of the body, each under its own names; the copies of a count read at run time beyond the number that runs are skipped; no list, no completion condition | TRANS-028, TRANS-029, TRANS-030 |
| Partial join (n out of m) in acyclic blocks | counter places and a gate; later arrivals are consumed, not cancelled | TRANS-031 |
| Intermediate timer and message catch | time and messages as tokens in inbox places | TRANS-013 |
| Message start, throw, message end, send task | message events between instances; the sender does not wait; the receiver is picked by process and key | TRANS-007, TRANS-024 |
| Message flow between processes, correlation | outbox and inbox; one correlation variable per process; order per sender, receiver and name; a message that cannot be delivered stays visible as undeliverable | TRANS-007, TRANS-024, CONC-006, CONC-007, CONC-012 |

## Model check

The model check ([soundness.md](spec/soundness.md)) covers every construct that the compiler translates, as it explores
the translation. It finds, among others, an exclusive split whose branches end in a parallel join (the join waits for
ever), a parallel split whose branches meet in an exclusive merge (two tokens on the outgoing edge), a loop without an
exit, and a branch whose condition over control data never holds. Multi-instance nodes, partial joins and inclusive
gateways need no step of their own: they are ordinary firings, and the counters of their schemes are places whose
capacity is the bound that the check holds them to (TRANS-032), so a branch that delivers twice shows as a counter over
its capacity. A construct that needs a new step becomes part of the check with that step in the reference stepper.

## Deferred

| Construct | Reason |
|---|---|
| Arbitrary cancellation regions | Reset arcs make soundness undecidable in general |
| Exact (non-local) inclusive join | Needs look-ahead or a reachability question |
| Completion condition of multi-instance | Rare; needs cancellation of the remaining instances |
| Multi-instance over a list, with an unbounded number of copies, with data per instance | Needs a list type and instances or tokens that carry an identity; the net core would change (ADR 0008) |
| Inclusive gateway with anything but tasks, `and` blocks and nested `or` blocks in its branches (`xor`, event-based gateways, loops, call activities, sub-processes, events, multi-instance nodes, partial joins, boundary events) | The skipping of such a branch is not defined yet; a compile error for now |
| Non-interrupting boundary events in a sub-process, an event sub-process or a called process, at a host on a cycle or with `loop`, and with a branch that merges with the rest of the process or shares its end nodes | The branch of the event may never start, so nothing may wait for it, and a host that runs again could start it twice; a compile error for now. At the top level of a process the branch runs to end nodes of its own (LANG-013) |
| An error that leaves its process, to a catcher at the call activity that calls it | Every process of a deployment is also translated on its own, and there nothing would catch the error, so an error end needs a catcher inside its own process (`E-ERROR-NOCATCH`), and an error catcher with a code at a call activity is rejected. A failure of a task does go to a catch-all at the call activity (TRANS-021) |
| A terminate or error end in one of several parallel branches of a sub-process or called process, cancelling the others | The branches of a block join before every end node of the block (LANG-012), terminate and error ends included; at the top level of a process a terminate does end the branches that still run |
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
  (TRANS-010), unless an interrupting boundary event at the task or the cancel of an enclosing scope takes it, instead
  of raising an error that could end it. A handler reports only a result or a failure, so an error with a code is thrown
  only by an error end event of the model (TRANS-006), and an error boundary event with a code at a task never fires: it
  is rejected, as at a call activity, since an error does not leave its process.
- **Cancelled work is not recalled.** When a scope or a task is cancelled, the effects that run for it are not stopped:
  their entries are closed, a late answer is rejected, and no new attempt begins (FIRE-012); an attempt leased before
  may still reach its handler once, and the handler may have carried the effect out or still does. There is no
  compensation. Handlers must work idempotently on the effect id.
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
- **Multi-instance.** A node runs a bounded number of copies of its body, not one instance per element of a
  collection. The number is a whole number or a `control` variable with a range, and the translation unfolds the body
  as many times as the largest number of the range, at most 16 (TRANS-028, TRANS-030); the count is read once, when the
  node starts. The copies are not instances: they share the data of the process, except for the variables that they
  write, which each copy owns under a name of its own (`review.2.approved`, DATA-008). There is no collection and no
  `item`; a copy learns its number from `index`, and the application finds its element. A multi-instance node takes
  no boundary event and no completion condition.
- **Partial join.** The branches that arrive late are not cancelled: they run to their end, their results are written,
  and the instance completes only after the last of them has arrived and been consumed (TRANS-031). A join fires after
  `wait` branches have really arrived; a copy that was skipped does not count, so `wait` may not exceed the least
  number of copies that run. A partial join is allowed only at the top level of a process that no call activity calls,
  in an acyclic block of an `and` split or behind a parallel multi-instance node: a scope that ended while late branches
  still run would copy its results and settle its boundary events too early.
- **Inclusive gateway.** The join is local: it waits for the branches of its own split and not for every token that
  could still reach it from anywhere in the model, which the exact join would need (ADR 0002). All conditions of the
  split are evaluated together in one firing, and the default edge is taken only if none holds. A split has at most 5
  outgoing edges, and the branches of the block hold tasks and nested `and` and `or` blocks only (TRANS-004).
- **Boundary events at a receive task.** A receive task has no state that a boundary event could attach to, so a
  boundary event at one is rejected; an event-based gateway with a timer catch does the same job.

## Dropped

The complex gateway with a free activation condition (only its n-out-of-m case is well defined, and that is the partial
join) and recursion (needs dynamic instantiation of nets).

## Translation schemes

The pictures show the net that the compiler makes of a small model of each construct, with the names it gives
(TRANS-001). Circles are places, double circles inbox places, boxes transitions with their guard; a dotted arrow is a
request (an effect or a timer), whose answer arrives in the inbox place from outside, and `withdraw` in a box names
the inbox places that its firing empties (NET-010); `reset` names places of either kind, and `scope b` stands for the
place set of the scope of `b` (TRANS-005). A place with `•` holds a token in the initial marking. Where a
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
| sub-process `b` | `b.active` (with boundary events) | `b.entry` |
| call `c` | `c.exit`, `c.active` (with boundary events), and the names of the called process under `c.` | `c.entry`, `c.return` |
| `[loop while=(…)]` on `n` | `n.ran`, `n.back` | `n.again`, `n.leave` |
| boundary event `b` at task `t` | `b.timer` (timer), the message place of its name (message), `b.armed` and `b.done` (`nonint`) | `b`; the variants `b.<ids>` and `t.done.<ids>` with the ids of the non-interrupting events of `t` that have fired |
| boundary event `b` at sub-process or call | as at a task | `b` for a timer or message; an error catcher has no transition of its own: the error ends and failures inside are its triggers |
| terminate or error end `e` | | `e` |
| task `t` whose failure a catch-all further out catches | | `t.caught` |
| `[multi=parallel …]` on `m` | `m.k.in`, `m.k.out` (not behind a partial join), and the places of the body under `m.k.` | `m.split`, `m.join` (not behind a partial join), the transitions of the body under `m.k.`, `m.k.skip` (count from a variable) |
| `[multi=sequential …]` on `m` | `m.1.in`, `m.k.out` for every copy but the last, and the places of the body under `m.k.` | `m.entry`, the transitions of the body under `m.k.`, `m.k.skip` (count from a variable) |
| partial join `q` | `q.gate`, `q.real`, `q.late`, `q.skip` | `q`, `q.drop.real`, `q.drop.skip`, an arrival `q.<source>` per incoming edge |
| inclusive split `x` | the skip edge `a->b.skip` of every edge in a branch that can be left empty | `x.<targets>` per set of edges (`x.a+b`), `x.default`, `x.skip` (empty case); `<node>.skip` per node in such a branch |
| inclusive join `j` | `j.real`, `j.skip` | `j.<source>` per incoming edge and `j.<source>.skip` per skip edge, `j.fire.<a>`, `j.none` (empty case) |

The pictures of multi-instance nodes, partial joins and inclusive gateways show what the compiler builds (TRANS-025 to
TRANS-031). A place has the capacity 1 where the picture says nothing else (EXEC-010).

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

**Boundary events at a task** (TRANS-017, TRANS-021, FIRE-012): `service t` with `boundary late timer "PT1H" on t`,
`boundary stop message "stop" on t` and `boundary broken error on t`, the catch-all. The start requests the timer with
the effect, and the completion withdraws it. Each event takes the busy token with its trigger, withdraws what the task
still waits for (an open entry is closed as `withdrawn`, and a result that comes later is rejected) and the timers of
the other events, and produces the token of its own outgoing edge. Without a catch-all, a failure stays next to the
busy token (TRANS-010) until a timer or message event takes the task.

```mermaid
flowchart LR
  in(("s->t")) --> tstart["t.start"] --> busy(("t.busy"))
  tstart -.->|"effect t"| res((("t.result")))
  tstart -.-> fail((("t.failure")))
  tstart -.->|"timer PT1H"| timer((("late.timer")))
  busy --> tdone["t.done<br/>withdraw late.timer"] --> out(("t->e"))
  res --> tdone
  busy --> late["late<br/>withdraw t.result, t.failure"] --> lo(("late->x"))
  timer --> late
  busy --> stop["stop<br/>withdraw t.result, t.failure, late.timer"] --> so(("stop->y"))
  msg((("message #quot;stop#quot;"))) --> stop
  busy --> broken["broken<br/>withdraw t.result, late.timer"] --> bo(("broken->z"))
  fail --> broken
```

**Non-interrupting boundary event at a task** (TRANS-017, TRANS-019): `boundary nudge timer "PT10M" on t [nonint]`. The
start puts a token in `nudge.armed`; the event takes it with the busy token and the timer, gives the busy token back
and puts a token in `nudge.done`, so it fires once per run of the task. Every transition that ends the run consumes the
armed or the done token: the completion is `t.done` before the event and `t.done.nudge` after it. With *k* such events
each of these transitions has 2^*k* variants, and so has every interrupting event of the task (`late` and
`late.nudge`).

```mermaid
flowchart LR
  in(("s->t")) --> tstart["t.start"] --> busy(("t.busy"))
  tstart --> armed(("nudge.armed"))
  tstart -.->|"timer PT10M"| timer((("nudge.timer")))
  tstart -.->|"effect t"| res((("t.result")))
  busy & armed & timer --> nudge["nudge"]
  nudge --> busy
  nudge --> done(("nudge.done"))
  nudge --> no(("nudge->r"))
  busy & armed & res --> tdone["t.done<br/>withdraw nudge.timer"]
  busy & done & res --> tdone2["t.done.nudge<br/>withdraw nudge.timer"]
  tdone & tdone2 --> out(("t->e"))
```

**Multi-instance, fixed count** (TRANS-028, DATA-008): `service r [multi=parallel count=2 in=x out=a]`. The split writes
the count and unsets the variables of the copies; every copy is the scheme of a task under its own names and writes
its index at its start; the join takes one token of each copy. The handler of copy 2 gets `x` and `index` (2) and
answers with `a`, which lands in `r.2.a` (DATA-009).

```mermaid
flowchart LR
  in(("s->r")) --> split["r.split<br/>r.count := 2<br/>unset r.1.a, r.2.a"]
  split --> in1(("r.1.in")) --> c1(["r.1.start, r.1.done, as a task<br/>r.1.index := 1"]) --> out1(("r.1.out")) --> join["r.join"]
  split --> in2(("r.2.in")) --> c2(["r.2.start, r.2.done, as a task<br/>r.2.index := 2"]) --> out2(("r.2.out")) --> join
  join --> out(("r->e"))
```

**Multi-instance, sequential** (TRANS-029): `[multi=sequential count=3]` is a chain: `r.1.out` is the entry of copy 2,
`r.2.out` that of copy 3, and the outgoing edge of the node comes out of copy 3. With a count from a variable, every
copy after the lower bound also has a skip transition from its entry to its exit.

```mermaid
flowchart LR
  in(("s->r")) --> entry["r.entry<br/>r.count := 3"] --> in1(("r.1.in")) --> c1(["r.1, as a task"]) --> o1(("r.1.out"))
  o1 --> c2(["r.2, as a task"]) --> o2(("r.2.out")) --> c3(["r.3, as a task"]) --> out(("r->e"))
```

**Multi-instance, count at run time** (TRANS-030): `[multi=parallel count=n]` with `data n: int[1..3] control`. The
split copies `n` into `r.count`. Copy 1 always runs; copies 2 and 3 start only while `r.count` is at least their number,
and otherwise a skip transition gives the join its token without running the body.

```mermaid
flowchart LR
  in(("s->r")) --> split["r.split<br/>r.count := n"]
  split --> in1(("r.1.in")) --> c1(["r.1, as a task"]) --> out1(("r.1.out")) --> join["r.join"]
  split --> in2(("r.2.in")) --> c2(["r.2.start<br/>r.count >= 2"]) --> out2(("r.2.out")) --> join
  in2 --> s2["r.2.skip<br/>r.count < 2"] --> out2
  split --> in3(("r.3.in")) --> c3(["r.3.start<br/>r.count >= 3"]) --> out3(("r.3.out")) --> join
  in3 --> s3["r.3.skip<br/>r.count < 3"] --> out3
  join --> out(("r->e"))
```

**Multi-instance, sequential, count at run time** (TRANS-029, TRANS-030): `[multi=sequential count=n]` with
`data n: int[0..2] control`. The entry copies `n` into `r.count`. Every copy may be skipped, since the lower bound is 0;
a skipped copy passes the token on to the next one, and when copy 1 is skipped, so is copy 2 (`r.count` < 1 < 2). With
`n` = 0 the token goes through the chain without running the body.

```mermaid
flowchart LR
  in(("s->r")) --> entry["r.entry<br/>r.count := n"] --> in1(("r.1.in"))
  in1 --> c1(["r.1.start<br/>r.count >= 1"]) --> o1(("r.1.out"))
  in1 --> s1["r.1.skip<br/>r.count < 1"] --> o1
  o1 --> c2(["r.2.start<br/>r.count >= 2"]) --> out(("r->e"))
  o1 --> s2["r.2.skip<br/>r.count < 2"] --> out
```

**Partial join of an `and` block** (TRANS-011, TRANS-031): `and f` splits into `a`, `b` and `c`, and `and q [wait=2]`
closes the block. The split puts a token in the gate, each branch puts its token in `q.real` through an arrival
transition, and the join takes the gate token and two real tokens at once and leaves one `late` token for the branch
that comes last, before or after the join has fired (capacity of `q.real`: 3, of `q.late`: 1).

```mermaid
flowchart LR
  in(("s->f")) --> f["f"] --> fa(("f->a")) & fb(("f->b")) & fc(("f->c"))
  f --> gate(("q.gate"))
  aq(("a->q")) --> qa["q.a"] --> real(("q.real<br/>capacity 3"))
  bq(("b->q")) --> qb["q.b"] --> real
  cq(("c->q")) --> qc["q.c"] --> real
  gate --> q["q<br/>gate and 2 x real"]
  real --> q
  q --> out(("q->d"))
  q --> late(("q.late"))
  real --> drop["q.drop.real"]
  late --> drop
```

**Partial join behind a multi-instance node** (TRANS-031): `service review [multi=parallel count=n …]` with
`data n: int[2..3] control`, followed by `and q [wait=2]`. The copies deliver to the counters of the join; copy 3 may
be skipped (capacity of `q.skip`: 1, of `q.late`: 1). The join takes the gate token and two real tokens at once.
Whatever arrives afterwards (a real or a skipped copy) is consumed together with the one `late` token.

```mermaid
flowchart LR
  in(("s->review")) --> split["review.split<br/>review.count := n"]
  split --> gate(("q.gate"))
  split --> in1(("review.1.in")) --> c1(["review.1, as a task"]) --> real(("q.real<br/>capacity 3"))
  split --> in2(("review.2.in")) --> c2(["review.2, as a task"]) --> real
  split --> in3(("review.3.in")) --> c3(["review.3.start<br/>review.count >= 3"]) --> real
  in3 --> s3["review.3.skip<br/>review.count < 3"] --> skip(("q.skip"))
  gate --> q["q<br/>gate and 2 x real"]
  real --> q
  q --> out(("q->e"))
  q --> late(("q.late"))
  real --> d1["q.drop.real"]
  late --> d1
  skip --> d2["q.drop.skip"]
  late --> d2
```

**Inclusive split and join** (TRANS-025 to TRANS-027): `or x` with `x -[c1]-> a` and `x ==> b`, tasks `a` and `b`, and
`or j` behind them. The split has a transition for each set of edges that can hold together; with a default edge these
are `{a}` and the default `{b}`. The edge that is not taken gets an empty token on its skip edge, and a skip transition
carries it through the node of its branch. The join counts real and empty arrivals and fires when both branches have
arrived. A default edge is taken alone, so the join has no transition for two real arrivals. A branch that the split
takes in every case has no skip edge and no skip transition (TRANS-033).

```mermaid
flowchart LR
  in(("s->x")) --> xa["x.a<br/>c1"] --> ra(("x->a"))
  xa --> sb(("x->b.skip"))
  in --> xb["x.default<br/>not c1"] --> rb(("x->b"))
  xb --> sa(("x->a.skip"))
  ra --> a(["a, as a task"]) --> aj(("a->j"))
  sa --> askip["a.skip"] --> ajs(("a->j.skip"))
  rb --> b(["b, as a task"]) --> bj(("b->j"))
  sb --> bskip["b.skip"] --> bjs(("b->j.skip"))
  aj --> ja["j.a"] --> real(("j.real<br/>capacity 1"))
  bj --> jb["j.b"] --> real
  ajs --> jas["j.a.skip"] --> skip(("j.skip<br/>capacity 1"))
  bjs --> jbs["j.b.skip"] --> skip
  real --> f1["j.fire.1<br/>1 x real, 1 x skip"]
  skip --> f1
  f1 --> out(("j->e"))
```

**Nested inclusive block** (TRANS-025 to TRANS-027): the block of `or y` with `y -[c2]-> a`, `y ==> f` and the join `k`
lies in the branch `x -[c1]-> y` of an outer block, which `x ==> d` leaves empty. The picture shows the nested block
only. When that branch is skipped, the empty case `y.skip` puts an empty token on both edges of `y`, the skip
transitions carry them to `k`, and the empty case `k.none` passes one empty token on to the outer join. All arrivals at
`k` can be empty, so `k.skip` has the capacity 2.

```mermaid
flowchart LR
  in(("x->y")) --> ya["y.a<br/>c2"] --> ra(("y->a"))
  ya --> sf(("y->f.skip"))
  in --> yd["y.default<br/>not c2"] --> rf(("y->f"))
  yd --> sa(("y->a.skip"))
  ins(("x->y.skip")) --> yskip["y.skip"]
  yskip --> sa
  yskip --> sf
  ra --> a(["a, as a task"]) --> ak(("a->k")) --> ka["k.a"] --> real(("k.real<br/>capacity 1"))
  rf --> f(["f, as a task"]) --> fk(("f->k")) --> kf["k.f"] --> real
  sa --> askip["a.skip"] --> aks(("a->k.skip")) --> kas["k.a.skip"] --> skip(("k.skip<br/>capacity 2"))
  sf --> fskip["f.skip"] --> fks(("f->k.skip")) --> kfs["k.f.skip"] --> skip
  real --> f1["k.fire.1<br/>1 x real, 1 x skip"]
  skip --> f1
  f1 --> out(("k->j"))
  skip --> none["k.none<br/>2 x skip"] --> outs(("k->j.skip"))
```

**Boundary event at a sub-process** (TRANS-005, TRANS-018, FIRE-012): `subprocess pay` with the block
`ps -> w -> pe` and `boundary late timer "PT1H" on pay`. The entry puts a token in `pay.active` and requests the
timer; the end of the block takes the active token and withdraws the timer. The event takes the active token with its
trigger and resets the place set of the scope, `scope pay`: the edges, busy, result and failure places of the block,
of nested blocks and of inlined calls, with `pay.active`, but no message place, and not `late.timer`, which lies
outside and is reset as the settling of the host. Every token in the block goes in that one firing, however many there
are, and every open entry of the block is closed as `withdrawn`. A call activity is the same, with its exit place in
its place set and its return as the end that takes the active token: `c.return` consumes `c.exit` and `c.active`.

```mermaid
flowchart LR
  in(("s->pay")) --> entry["pay.entry"] --> pw(("ps->w")) --> w(["w, as a task"]) --> we(("w->pe"))
  entry --> active(("pay.active"))
  entry -.->|"timer PT1H"| timer((("late.timer")))
  we & active --> pe["pe<br/>reset late.timer"] --> out(("pay->e"))
  active & timer --> late["late<br/>reset scope pay, late.timer"] --> lo(("late->x"))
```

A non-interrupting event at a sub-process (top level only, LANG-013) takes `pay.active`, `nudge.armed` and its trigger
and gives the active token back with `nudge.done`, as at a task. The ends of the scope reset `nudge.armed`,
`nudge.done` and `nudge.timer` instead of consuming them, so a sub-process needs no variants of its ends.

**Terminate end** (TRANS-020): in a sub-process, `end quit terminate` resets the place set of the scope, settles its
node and produces the token behind the sub-process; at the top level of a process it resets every place except the
message places and produces nothing, and the instance completes. In a called process it produces the token behind the
call, past its return, so that no `out` variable is copied.

```mermaid
flowchart LR
  xq(("x->quit")) --> quit["quit<br/>reset scope b, late.timer"] --> out(("b->after"))
  fs(("fast->stop")) --> stop["stop (top level)<br/>reset every place but the message places"]
```

**Error end and failure** (TRANS-006, TRANS-021): `end bad error "rejected"` in the block of `inner`, which lies in the
block of `outer`, with `boundary rejected error "rejected" on outer` and the catch-all `boundary any error on outer`.
The catcher is resolved when the model is translated, from the inside out: `inner` has no catcher, so the catcher with
the code at `outer` takes the error, before the catch-all of the same level. The end node consumes its token and the
active token of `outer`, resets its scope and produces the token of the catcher. A task `check` in the block without a
catch-all of its own gets one transition `check.caught` for the nearest catch-all further out; it consumes the failure
token in the same way.

```mermaid
flowchart LR
  xb(("x->bad")) --> bad["bad<br/>reset scope outer"] --> rh(("rejected->handle"))
  active(("outer.active")) --> bad
  fail((("check.failure"))) --> caught["check.caught<br/>reset scope outer"] --> ao(("any->other"))
  active --> caught
```

