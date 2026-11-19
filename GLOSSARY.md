# Getriebe

A small persistent workflow engine. A Petri-net core executes process models written in a BPMN 2.0 workflow layer.

## Language

### Net layer

**Place**:
A node of the net that holds tokens.
_Avoid_: State, condition

**Transition**:
A node of the net that consumes tokens from its input places and produces tokens in its output places when it fires.
_Avoid_: Step, action

**Token**:
A unit of control flow in a place. A token carries an identity, so that tokens of parallel branches stay distinguishable.

**Marking**:
The distribution of tokens over the places of a net at one moment: a map from places to the tokens they hold.
_Avoid_: State

**Binding**:
The tokens a firing consumes, named by their ids, for each input place. A firing is determined by the marking, the transition and its binding.

**Firing**:
One execution of an enabled transition. A firing is atomic and runs as one transaction.
_Avoid_: Step, tick

**Inbox place**:
A place into which only the environment puts tokens, for external events (effect results and failures, timer
expirations, messages). No transition has an arc into it.
_Avoid_: Queue, mailbox

**Reset**:
The removal, by a firing, of every token of some places that its transition names, together with the closing of the open
outbox entries that answer into the inbox places among them. The places are fixed when the net is built, a reset adds no
token, and it leaves the instance data alone. A reset of inbox places only is a withdraw; a reset of the places of a
scope is a scope cancel.
_Avoid_: Clear, flush

**Withdraw**:
A reset of inbox places only. It takes back a timer or an effect that is no longer awaited.
_Avoid_: Cancel (reserved for scope cancel), reset (alone)

**Request**:
An entry in a transition's ordered list of effects, timers and messages. A firing hands one output per request to the
shell, which turns it into an outbox entry.
_Avoid_: Call, action

**Timestamp**:
The time a token carries: for a token written into an inbox place the time of the injected clock (for a timer token
its deadline), for a token of the initial marking the start time of the instance, and for a token a firing produces
the time of the firing, which is the latest timestamp among the consumed tokens.
_Avoid_: Creation time (a produced token keeps the time of the firing, not of its commit)

**Deadline**:
The time at which a timer expires: the time of the firing that requested it plus the duration of the request. It is
stored in the outbox entry; no clock is read to compute it.
_Avoid_: Due date, expiry (used for leases)

### Workflow layer

**Process model**:
A description in BPMN 2.0 terms, translated into a net when it is deployed. Names in the net stay traceable to the model.
_Avoid_: Workflow definition, template

**Bundle**:
The process models that are compiled and deployed together, as one unit. Calls between processes are resolved inside a
bundle.
_Avoid_: Package

**Process instance**:
One execution of a process model.
_Avoid_: Case, job

**Completion**:
The end of a process instance: it has no token outside its message places, no open outbox entry and no enabled
transition. The transaction that brings it there records it in the journal, and the instance accepts no write
afterwards.
_Avoid_: Termination, finish

**Process graph**:
The form of a process model that the compiler works on: nodes, edges with their conditions, sub-process blocks and
declared data, each with its source position. It does not depend on the syntax the model was written in.
_Avoid_: AST, syntax tree

**Deployed process**:
One version of a process model as the engine runs it: a net together with its description, that is the data schema,
the guards and data functions of its transitions, the capacity of each place, the effect specs of its requests and the
kind of each inbox place.
_Avoid_: Compiled model, definition

**Description**:
What a deployed process adds to its net: the data schema, the guard and data function of every transition, the capacity
of every place, the effect spec of every effect request (with an alias for each input and result variable), and the kind
of every inbox place (result, failure, timer, message).
_Avoid_: Metadata, annotations

**Stuck instance**:
A process instance that cannot go on and is not complete, for example because a failure token of a task has no catcher,
or because a join waits for a token that no branch will bring. It stays visible to the embedding. The model check finds
the second kind before the instance runs.
_Avoid_: Incident, dead instance

**Deployment**:
A bundle of process models compiled together and stored as a whole. Every process in it gets a new process version.
_Avoid_: Release, upload

**Process version**:
The number of one deployed process among the deployments of its process, counted from 1. A version never changes, and
an instance stays on the version it was started from. The store also gives every version an id of its own, unique
across processes, by which an instance names it.
_Avoid_: Revision

**Origin**:
Where a place or a transition of a deployed process comes from: its name in the net and the node, source file and line
of the model it was translated from. A deployed process keeps the origin of every place and transition.
_Avoid_: Source map, debug info

**Guard**:
A condition of a transition over the instance data, evaluated outside the net core. A transition of a deployed process
is enabled only if its guard holds. Conditions on the edges of exclusive gateways become guards.
_Avoid_: Precondition, filter

**Message place**:
An inbox place into which messages of one name are written, at most one waiting at a time. Its tokens do not keep an
instance from completing.
_Avoid_: Mailbox, queue

**Message**:
An input to one process instance, with a message name, an id by which duplicates are dropped and optional values. It
comes from outside, addressed by the instance id, or from another instance, addressed by a process and a correlation
key.
_Avoid_: Event (alone), signal

**Correlation key**:
The value of the correlation variable of a process, which picks one instance of that process for messages from other
instances. It is set when the instance is created and never changes. A key value belongs to one instance for ever, also
after the instance has completed, until archiving.
_Avoid_: Correlation id, client key (the key a client chooses to repeat a start safely, see Server)

**Message start**:
The start node of a process that a message can trigger: a message with the name of the start and a key that no instance
has creates the instance, with the values of the message and the key as its correlation variable.
_Avoid_: Start message

**Message stream**:
The messages of one sender instance to one process and key with one message name. A stream delivers in the order of the
sender, one message after the other; there is no order between streams.
_Avoid_: Channel, queue

**Undeliverable**:
The outcome of a message entry whose message was not accepted and never will be: the receiver is complete, has no place
for the name, has used the key for another start, would not accept the values, or no instance had the key within the
attempts. The entry stays closed in the store with this outcome and its reason, so the loss is visible.
_Avoid_: Lost, dropped, failed

**Scope**:
A properly nested part of a process model (a sub-process, a called process, an event sub-process, or the process
itself) that can be cancelled as a whole. Its place set is the set of places that the translation creates for the nodes
and edges inside it, message places excepted.

**Scope cancel**:
A firing that resets the place set of one scope: every token inside the scope goes, and so do the open requests that
answer into it. It is the only form of cancelling a scope in the core; withdraw only takes back requests.
_Avoid_: Abort, kill

**Active place**:
The place of a scope whose token says that the scope runs. Its entry puts the token there and every ordinary end takes
it away; whatever reacts to something from outside the scope (a boundary event, an event sub-process) consumes it, so
it can fire only while the scope runs.

**Armed token, done token**:
The two tokens of a non-interrupting trigger. The start of its host or scope puts the armed token; the trigger
consumes it, which is why it fires at most once per run; the done token marks that it has fired (and, for an event
sub-process, that its handler has ended). The end of the run takes one of the two away.

**Settle**:
What every end of a run of a host does besides ending it: withdraw the timers of the host's boundary events and take
away the armed or done tokens of its non-interrupting boundary events.

**Host**:
The task, sub-process or call activity that a boundary event is attached to.

**Boundary event**:
An event attached to a host that fires while the host runs: a timer, a message or an error. It is interrupting (the
default: it ends the host and goes on from the event) or non-interrupting (the host goes on and the event starts a
second path, at most once per run of the host).
_Avoid_: Escalation

**Catcher**:
A boundary event or event sub-process for errors. It is found by the walk outward from the node that throws the error or
from the task that fails, innermost level first. A catcher with the thrown code comes before the catch-all of its level.

**Catch-all**:
A catcher without a code: it catches every error whose code no other catcher of its level names and, as the only catcher
that does, the failure of a task.

**Event sub-process**:
A block inside a sub-process that starts on a timer, a message or an error while the sub-process runs. Interrupting, it
cancels the rest of its sub-process and then runs; non-interrupting, it runs next to it, at most once per run, and the
sub-process ends only after it.

**Partial join**:
A join that fires once a given number of its incoming branches have arrived and ignores the later ones: they are
consumed without effect, not cancelled, and the instance completes after them. It closes a block of an `and` split, or
follows a parallel multi-instance node, whose copies are its branches. Only in acyclic blocks.
_Avoid_: Discriminator (the special case n = 1), complex gateway

**Multi-instance**:
A node that runs its body once per copy, with a number of copies that is a whole number or the value of a `control`
variable with a range. The translation unfolds the body as many times as the upper bound of the range, at most 16, and
skips the copies above the number that runs. The copies are no instances: they are parts of one net, and each has its
own variables.
_Avoid_: Loop, instance (for a copy)

**Copy**:
One of the unfolded runs of the body of a multi-instance node. Its places, transitions and variables are named under
the id of the node and its number (`review.2.approved`); inside the body, `index` is its number and `count` the number
of copies that run.

**Block**:
An `and` or `or` split, the join that closes it and the branches between them: every outgoing edge of the split starts
a branch that ends at an incoming edge of the join, and no edge crosses the border of a branch. The unit of the
inclusive gateway and of the partial join.

**Dead-path elimination**:
The way an inclusive join learns that a branch was not taken: the split puts an *empty token* on the edge of every
branch it does not take, a skip transition of each node carries it to the join, and the join counts one arrival per
branch, real or empty.
_Avoid_: Skipping (alone)

**Empty token**:
A token that stands for a branch that does not run. It lies in the skip edge of an edge, or in the skip counter of a
join, and no node does anything with it.

**Counter place**:
A place that holds as many tokens as events have been counted, such as the arrivals at a join. A transition with a
weighted arc consumes the right number of them at once. It has a capacity above 1.
_Avoid_: Semaphore

**Gate token**:
The token that the opening split of a partial join puts in the gate place of the join. The join consumes it, so it fires
once, however many branches arrive afterwards.

**Late token**:
A token that the partial join produces when it fires, one for each branch still to come. Each later arrival is consumed
together with one of them.

**Capacity**:
The number of tokens a place holds at most in any run, as the translation intends it; 1 unless the translation says
otherwise (a counter has the number of branches of its join). The description holds it for every place. Nothing
enforces it while an instance runs; the model check reports a place that exceeds it.
_Avoid_: Bound (alone)

**Alias**:
The name under which a handler sees an input variable or answers with a result variable of an effect request. It is the
name of the variable, except in a copy of a multi-instance node, where the handler sees `index` and not
`review.2.index`.

### Data

**Instance data**:
The named, typed variables of a process instance, declared by its process version. The start of the instance,
firings, accepted effect results and accepted messages write them; the journal records the written values.
_Avoid_: Process variables, payload, context

**Data schema**:
The variables that a process version declares for its instance data, each with its type and domain, together with the
limits that every write is checked against.

**Input variable**:
A variable of the instance data that an effect request names; the outbox entry keeps a copy of its value, taken after
the writes of the firing, and every attempt of the effect receives that copy.

**Result variable**:
A variable of the instance data that an effect request names for its result; accepting the result writes its values
into these variables and no others.

**Control variable**:
A variable of the instance data marked `control`, with a finite domain (`bool`, an `int` with a range, or an `enum`).
The model check knows its values exactly.
_Avoid_: Flag, state variable

**Unset write**:
A write that makes a variable unset again, recorded in the journal like any other write.
_Avoid_: Delete, null

**Data function**:
The writes of a transition, outside the net core: a list of assignments, each setting a variable to the value of an
expression over the instance data or unsetting it. It is evaluated deterministically, without a clock or input and
output.
_Avoid_: Script, handler (reserved for external work)

### Durability

**Outbox**:
The rows written in a firing's transaction that describe external effects to run after the commit.
_Avoid_: Queue, event table

**Outbox entry**:
One row of the outbox: an effect, a timer, a message or a user task (later) with its id, state and, for an effect, its
inbox places, inputs, attempt and lease; for a message, its target, name, values, sequence number and delivery attempts.

**User task entry**:
The outbox entry of a task that a person carries out. It has no attempts and no lease and is open until its result
token closes it. Who claimed it is not part of the entry; the worklist of the server keeps that.
_Avoid_: Work item, human effect

**Effect**:
Work outside the engine that a firing requests through the outbox. An effect has a stable id, and its result returns as a token in an inbox place.
_Avoid_: Side task, callback

**Effect id**:
The id of an outbox entry, derived from the instance, the journal position of the firing that created it and the index
of its request. Every attempt and every token that answers the entry carries it; the receiver deduplicates on it.
_Avoid_: Request id, correlation id (the correlation key picks an instance, the effect id names an entry)

**Attempt**:
One hand-out of an effect to its handler, numbered from 1. Only a result of the current attempt is accepted.
_Avoid_: Try, retry

**Lease**:
The time an attempt may take, recorded at the outbox entry with the attempt number before the attempt is handed out.
When it expires, the effect is handed out again with the same effect id, up to the attempt limit.
_Avoid_: Lock, timeout

**Failure token**:
The token that enters the failure place of an effect when its last attempt has expired without a result.
_Avoid_: Error token, exception

**Journal**:
The record of every change of a process instance's marking: fired transitions with their bindings and tokens written
into inbox places, the closing of message entries, and at its end the completion, each written in the same transaction
and used for audit.
_Avoid_: Event log, history

**Model store**:
An in-memory implementation of the store interface, written independently of the embedded store on top of the reference stepper, and used as the oracle in differential and crash tests.
_Avoid_: Mock, fake

**Durability profile**:
The configured trade-off between durability and speed of the embedded store: `durable` survives a power loss, `dev` only a process crash.
_Avoid_: Mode

**Store contract**:
The guarantees the engine assumes from its storage: atomic commit, durability and isolation per process instance through a version check.
_Avoid_: Persistence layer

### Verification

**Reference stepper**:
The executable form of the execution of a deployed process: a pure function from a state and a step to the next state.
It is the oracle for the model store and the basis of the model check.
_Avoid_: Interpreter, simulator

**Model check**:
The exploration of every run of a deployed process, with the answers of effects, timers and messages as moves of the
environment, that decides the properties of a model. It is a pure function from a deployed process and a configuration
to a report, and it is called by the compiler's command-line tool and by the engine, not fixed in a deployment. It is
not the Quint and TLA+ model of the protocol, which checks the shell and is part of the CI stages.
_Avoid_: Verification (alone, ambiguous with the proofs of the net core), validation, simulation

**Soundness**:
The correctness a model is checked for: from every reachable state completion stays reachable, no place holds more than
its capacity (by default one token), and no transition is dead. After the soundness of workflow nets (van der Aalst), adapted to the execution of
a deployed process. A model that is not sound has defined behaviour: the instance stays stuck.
_Avoid_: Correctness (alone), validity

**Property**:
A named evaluation on the explored graph of the model check, with a verdict (holds, violated, unknown, not checked), a
maturity (stable or experimental) and a cost class. The properties are `P-COMPLETE`, `P-SAFE` (no place over its
capacity) and `P-LIVE`.
_Avoid_: Rule, invariant

**Policy**:
What the caller of the model check does with the verdict of a property: `enforce` rejects the model unless the
property holds, `warn` accepts it and reports, `skip` does not check the property.
_Avoid_: Mode, level

**Counterexample**:
A shortest run from the creation of an instance to a finding of the model check, a list of steps with node ids,
replayed through the reference stepper before it is reported.
_Avoid_: Trace (alone), error path

**Environment move**:
A step of the explored system that the process does not take itself: the answer of an effect, the expiry of a timer, the
arrival of a message. The model check lets every possible one happen, in every order.
_Avoid_: Event (alone), input

**Driver**:
The part of the shell that connects its state machine to the world: it carries out the commands of the machine (reads, writes for the store thread, notices) and reports their outcomes to it as events. The first driver uses threads and channels of the standard library.
_Avoid_: Runner, engine (the whole system)

**Net core**:
The pure part of the engine that computes a firing: from a marking, a transition and a binding it derives the new marking, the outputs of the requests and the journal record; it also adds the tokens written into inbox places. It is proven.
_Avoid_: Kernel (reserved for the proof checker of a prover), core (alone, ambiguous with the supported constructs)

**Shell**:
The part of the engine around the net core that talks to the outside world: store access, the transaction of a firing, effects, timers, workers and message delivery. It is tested, not proven.
_Avoid_: Runtime, wrapper, host

**Store thread**:
The thread that owns the only writing connection of the embedded store. It takes writes from a bounded queue and
replies only after the commit.
_Avoid_: Writer, database thread

**Group commit**:
Several writes (creations of instances, firings, leases, answering tokens) committed in one transaction of the store
thread, each under its own savepoint, so that one sync covers them all. A write that fails is rolled back to its
savepoint; the others commit as if they had run one after another.
_Avoid_: Batch (alone)

**Reader**:
A reading connection of the embedded store, for scans and tools. It cannot write and sees only committed writes.
_Avoid_: Replica

**Ready hint**:
A volatile mark that an instance may have an enabled transition. It is set by every change that can enable one and
cleared before the instance is read again; the marking stays the truth.
_Avoid_: Wake-up flag, dirty bit

**Firing worker**:
A thread of the shell that reads an instance through a reader, chooses its next firing and computes the writes of its data function; the store thread commits the firing. A firing worker also runs the scans.
_Avoid_: Worker (alone, ambiguous with a handler)

**Turn**:
The consecutive firings of one instance that a firing worker runs before the instance goes to the back of the queue: at most a configured number, so that instances take turns.
_Avoid_: Quantum, time slice

**Effect worker**:
The part of the shell that carries out the open effect entries: it writes the lease of each attempt, hands the attempt
to its handler once the lease has committed, watches the lease, and writes the result or, after the last attempt, the
failure token.
_Avoid_: Dispatcher, worker (alone)

**Handler**:
The code that carries out an effect: called by the shell in the same process through a trait, or a remote handler in
another process. It may run long, hang, or report late or twice.
_Avoid_: Callback, external worker

**Handler slot**:
The room for one attempt with a handler in the effect worker: a lease is written only while a slot is free, and a slot
is held from the lease until the handler call has returned. In the pull mode an open ask takes its place.

**Timer service**:
The part of the shell that waits for deadlines, given the time of the injected clock, and writes timer tokens.
_Avoid_: Scheduler (the part that chooses which instance fires next)

**Injected clock**:
The only source of time of the engine, handed to it by the embedding: the system clock, or in tests a clock that moves
only when it is told to. The engine reads it for the timer service, for leases and for the transactions that need a
time; the firing path never receives it.
_Avoid_: Wall clock, system time (the system clock is one injected clock among others)

**Protocol model**:
An abstract model of how shell, store, workers and crashes interact over time, checked by a model checker against the durability and ordering guarantees.
_Avoid_: Specification (alone), TLA model

### Server

**Remote handler**:
A handler in another process, in any language, that asks the server for attempts by handler name and reports their
outcome over the API of the server (ADR 0009).
_Avoid_: External worker, job worker

**Client key**:
A key chosen by the client of the server for the start of an instance, so that a repeated request returns the same
instance. A message uses its message id.

**Event stream**:
The hints about changes of instances that the server sends as server-sent events. It is fed by the notices of the shell
and is not a log; the journal is.
_Avoid_: Log

**User identifier**:
An opaque string that the caller of the server supplies for the worklist of user tasks. The engine has no user management.
_Avoid_: User, account

**Pull mode**:
The mode of the effect worker in which the lease of an attempt is written when a remote handler asks for it, not as
soon as a handler thread is free.
_Avoid_: Job queue

**Worklist**:
The open user task entries as a person sees them, with the performer of the task and the user identifier of whoever has
claimed it. The server keeps the claims in a table of its own; they are not part of the net, the journal or the protocol model.
_Avoid_: Task list, inbox
