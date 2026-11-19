# Execution of a deployed process

This page describes how an instance of a deployed process runs, as one transition system. It leaves out what the
store and the shell add to make the run durable and concurrent: transactions, versions, leases, attempts, crashes and
recovery ([firing.md](firing.md), [concurrency.md](concurrency.md)). Without a crash, the committed changes of an
instance form a run of this system; after a crash, the committed prefix does (FIRE-005). The other pages define the
parts; this page says how they fit together and refers to them instead of repeating them.

The workflow layer has no semantics of its own beyond this system: a process model means what its translation
([translation.md](translation.md)) does when it runs as described here.

- **EXEC-001** A deployed process version consists of a net (NET-001) and its description: the data schema (DATA-001),
  for every transition a guard (DATA-005) and a data function (DATA-003), for every place other than a message place its
  capacity (EXEC-010), for every effect request its handler, input variables, result variables, each with its alias
  (DATA-009), attempt limit and lease duration (FIRE-010, CONC-008), for every message request its target process, key
  variable, message name, input variables, attempt limit and retry delay (TRANS-007), and for every inbox place its
  kind: result, failure, timer or message, with the message name and the variables a message may write (DATA-007). If
  the process declares a correlation variable (LANG-016), the description names it, and if it has a message start, the
  description holds the message name and the variables that the start writes (TRANS-024). Both parts are fixed at
  deployment (TRANS-002).
- **EXEC-002** The state of an instance consists of its marking (NET-001), its instance data (DATA-001), its outbox
  entries with their state, the ids of the messages it has accepted, and whether it is complete.
- **EXEC-003** A transition of a deployed process is enabled when it is enabled in the net with a binding (NET-002), its
  guard holds on the instance data, and its data function succeeds with writes that pass the check (DATA-003). Wherever
  the specification speaks of enabled transitions for a deployed process (CONC-003, CONC-004, FIRE-008), it means this.
  A guard that cannot be evaluated and a data function that fails enable nothing and are reported (DATA-003, DATA-005).
- **EXEC-004** A firing step takes an enabled transition and its binding. It applies the net core (NET-003, NET-010),
  which includes the reset of the places the transition names, writes the result of the data function evaluated on the
  data before the step (DATA-003), creates one outbox entry per request (NET-007, NET-012, FIRE-010), and closes every
  entry that was open before the step and answers into a reset place (FIRE-012). The cancel of a scope is part of this
  step: it is not a step of its own, and it leaves the instance data as they are.
- **EXEC-005** An answer step accepts a token for an open outbox entry: the result of an effect with its values, the
  failure of an effect after its last attempt, or a timer token at or after its deadline. It writes the token into the
  entry's place (NET-009), writes the values (FIRE-011) and closes the entry (STORE-010).
- **EXEC-006** A message step accepts a message for an instance that exists, is not complete, has a message place for
  the message name, holds no token in that place, has not accepted a message with the same id and gets values that
  pass the check: it writes a token into that place (NET-009) and the message's values (DATA-007), and remembers the
  id (STORE-012). So at most one message of a name waits at a time, and the values a catch reads are those of the
  message it consumes. A message whose id was accepted before is no step: it changes nothing. The message comes from
  outside, or from a message entry of another instance, whose delivery (STORE-016) is this step on the receiver and a
  close step on the sender (EXEC-009).
- **EXEC-007** An instance is complete when it has no token outside its message places, no open outbox entry and no
  enabled transition. The step that leaves it so completes it, and no step applies to a complete instance (FIRE-008).
  Tokens left in message places stay in the marking.
- **EXEC-008** A creation step starts an instance of a process version at a start time: the initial marking of the net
  (TRANS-008), with every token stamped with the start time (NET-008), the start data (DATA-007), no outbox entry and
  no message id. For a message start (TRANS-024) the start data are the values of the message, and the correlation
  variable gets the key of the message; the id of the message is remembered as accepted. If a process declares a
  correlation variable, the creation needs a value for it that no other instance of the process has (STORE-014). If
  the state is already complete, the creation completes it (FIRE-008).
- **EXEC-009** A close step closes an open message entry of an instance with the outcome `delivered`, or
  `undeliverable` with a reason (STORE-015). It changes neither the marking nor the data, and it needs nothing but the
  entry being open; whether the message arrived, or never can, is decided by the delivery (STORE-016), not by the
  step. It is recorded in the journal. If it leaves the instance with no token outside the message places, no open
  entry and no enabled transition, it completes it (EXEC-007).

- **EXEC-010** Every place of a deployed process has a *capacity* in its description: a whole number of at least 1, by
  default 1. It says how many tokens the place holds at most in any run of the process, as its translation intends
  (TRANS-032): a counter of a partial join has the number of its branches, an ordinary edge has 1. The net core and the
  firing step do not enforce it; a transition that would put a place over its capacity still fires. A reachable state
  in which a place holds more than its capacity is a flaw of the model or of the translation, and the model check reports
  it (SOUND-006). A message place has no capacity of its own: it holds at most one token by EXEC-006.

The order of steps is free within these rules: a run of an instance is any sequence of steps that are possible one
after another. The scheduler of the shell picks one run (CONC-003, CONC-004); the model check of a process explores
all of them.

## Reference stepper

The system is also written as a pure function: given a deployed process, a state and a step (a creation, a firing with
its transition and binding, an answer, a message, or the close of a message entry, each with the time and values it
carries), it returns the next state or the reason why the step is not possible. It has no store, no clock and no crash.
It is the oracle for the model store and through it for the differential tests of the embedded store and the shell, and
the basis of the model check. It is the module `exec` of `getriebe-store`, next to the description of a deployed process.
The model store keeps its instances as states of the stepper and runs its writes that change an instance as steps of it,
and the consistency check of a stored instance replays the journal through it. The stepper has no clock: it takes a
failure or a timer token whenever its entry is open, and when they may come is the business of the effect worker and the
timer service (CONC-008, TIME-001). It knows one instance only: what looks at several, the key index, the streams and
the choice among the outcomes of a delivery (STORE-014, STORE-016), belongs to the store, which applies the rules and
then runs the receiver's step and the sender's close.

## Model check

The model check ([soundness.md](soundness.md)) explores this system for one deployed process, from the creation of an
instance. The firing steps are moves of the process itself; the answer steps and message steps are moves of the
environment, which the check lets happen in every order. It keeps of a state what decides which steps are possible and
what ends the instance (the marking, the control variables and the open outbox entries) and leaves out ids, timestamps
and all other data. It asks, for the abstract system, whether completion (EXEC-007) stays reachable from every
reachable state, whether a place ever holds more tokens than its capacity (EXEC-010), and whether every transition
fires. The reference
stepper above carries out each step of an exploration and replays the shortest run to a finding before it is
reported.
