# Statur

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
A place into which the environment puts tokens for external events (messages, timer expirations).
_Avoid_: Queue, mailbox

### Workflow layer

**Process model**:
A description in BPMN 2.0 terms, translated into a net when it is deployed. Names in the net stay traceable to the model.
_Avoid_: Workflow definition, template

**Process instance**:
One execution of a process model.
_Avoid_: Case, job

**Scope**:
A properly nested part of a process model (a sub-process or the process itself) that can be cancelled as a whole.

**Scope cancel**:
The removal of all tokens that lie inside one scope. It is the only form of cancellation in the core.
_Avoid_: Reset (reserved for the net-level mechanism), abort

**Partial join**:
A join that fires once a given number of its incoming branches have arrived and ignores the later ones.
_Avoid_: Discriminator (the special case n = 1), complex gateway

### Durability

**Outbox**:
The rows written in a firing's transaction that describe external effects to run after the commit.
_Avoid_: Queue, event table

**Effect**:
Work outside the engine that a firing requests through the outbox. An effect has a stable id, and its result returns as a token in an inbox place.
_Avoid_: Side task, callback

**Journal**:
The record of every change of a process instance's marking: fired transitions with their bindings and tokens written
into inbox places, each written in the same transaction and used for audit.
_Avoid_: Event log, history

**Model store**:
An in-memory implementation of the store interface, written independently of the embedded store and used as the oracle in differential and crash tests.
_Avoid_: Mock, fake

**Durability profile**:
The configured trade-off between durability and speed of the embedded store: `durable` survives a power loss, `dev` only a process crash.
_Avoid_: Mode

**Store contract**:
The guarantees the engine assumes from its storage: atomic commit, durability and isolation per process instance through a version check.
_Avoid_: Persistence layer

### Verification

**Driver**:
The synchronous loop of the first milestone that runs a process instance through the store: it loads the instance, chooses the lowest enabled transition with the lowest token ids, fires it, and repeats until nothing is enabled. It also checks stored instances and finishes unfinished ones at start.
_Avoid_: Runner, engine (the whole system)

**Net core**:
The pure part of the engine that computes a firing: from a marking, a transition and inbox tokens it derives the new marking, the outbox entries and the journal record. It is proven.
_Avoid_: Kernel (reserved for the proof checker of a prover), core (alone, ambiguous with the supported constructs)

**Shell**:
The part of the engine around the net core that talks to the outside world: store access, the transaction of a firing, effects, timers, workers and message delivery. It is tested, not proven.
_Avoid_: Runtime, wrapper, host

**Protocol model**:
An abstract model of how shell, store, workers and crashes interact over time, checked by a model checker against the durability and ordering guarantees.
_Avoid_: Specification (alone), TLA model
