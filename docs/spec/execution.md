# Execution of a deployed process

This page describes how an instance of a deployed process runs, as one transition system. It leaves out what the
store and the shell add to make the run durable and concurrent: transactions, versions, leases, attempts, crashes and
recovery ([firing.md](firing.md), [concurrency.md](concurrency.md)). Without a crash, the committed changes of an
instance form a run of this system; after a crash, the committed prefix does (FIRE-005). The other pages define the
parts; this page says how they fit together and refers to them instead of repeating them.

The workflow layer has no semantics of its own beyond this system: a process model means what its translation
([translation.md](translation.md)) does when it runs as described here.

- **EXEC-001** A deployed process version consists of a net (NET-001) and its description: the data schema (DATA-001),
  for every transition a guard (DATA-005) and a data function (DATA-003), for every effect request its handler, input
  variables, result variables, attempt limit and lease duration (FIRE-010, CONC-008), and for every inbox place its
  kind: result, failure, timer or message, with the message name and the variables a message may write (DATA-007).
  Both parts are fixed at deployment (TRANS-002).
- **EXEC-002** The state of an instance consists of its marking (NET-001), its instance data (DATA-001), its outbox
  entries with their state, the ids of the messages it has accepted, and whether it is complete.
- **EXEC-003** A transition of a deployed process is enabled when it is enabled in the net with a binding (NET-002)
  and its guard holds on the instance data. Wherever the specification speaks of enabled transitions for a deployed
  process (CONC-003, CONC-004, FIRE-008), it means this. A guard that cannot be evaluated enables nothing and is
  reported (DATA-005).
- **EXEC-004** A firing step takes an enabled transition and its binding. It applies the net core (NET-003, NET-010),
  writes the result of the data function evaluated on the data before the step (DATA-003), creates one outbox entry per
  request (NET-007, FIRE-010), and closes every open entry that answers into a withdrawn place (FIRE-012). If the data
  function fails or its writes fail the check, there is no step (DATA-003).
- **EXEC-005** An answer step accepts a token for an open outbox entry: the result of an effect with its values, the
  failure of an effect after its last attempt, or a timer token at or after its deadline. It writes the token into the
  entry's place (NET-009), writes the values (FIRE-011) and closes the entry (STORE-010).
- **EXEC-006** A message step accepts a message for an instance that is not complete and has not accepted a message
  with the same id: it writes a token into the inbox place of the message name (NET-009) and the message's values
  (DATA-007), and remembers the id (STORE-012).
- **EXEC-007** An instance is complete when it has no token outside its message places, no open outbox entry and no
  enabled transition. The step that leaves it so completes it, and no step applies to a complete instance (FIRE-008).
  Tokens left in message places stay in the marking.

The order of steps is free within these rules: a run of an instance is any sequence of steps that are possible one
after another. The scheduler of the shell picks one run (CONC-003, CONC-004); the model check of a process (planned)
explores all of them, with the answer and message steps as moves of the environment.

## Reference stepper

The system is also written as a pure function from a state and a step to the next state, without a store, a clock or
crashes. It is the oracle for the model store and through it for the differential tests of the embedded store and the
shell, and the basis of the model check. It lives with the description of a deployed process in `statur-store` and
is listed as evidence for the ids above once it exists.
