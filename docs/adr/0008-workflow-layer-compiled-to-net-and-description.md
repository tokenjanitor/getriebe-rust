# Workflow layer compiled to a net and its description, stored compiled

A process model is parsed into a process graph that does not depend on the syntax, checked on that graph, and compiled
into a deployed process: a net for the net core and a description for the shell and the store. The description holds
what the net core does not know: the data schema, for each transition a guard and a data function, for each place its
capacity, for each effect request its handler, data (each variable with the alias under which the handler sees it) and
limits, and the kind of each inbox place. Conditions on gateways become guards. A guard
is evaluated outside the net core, like a data function, on the instance data of the version that the firing checks,
so replay never evaluates it; the net core and its proofs stay as they are. A call activity is inlined from the same
deployment, with the data of the called process under its own names. A deployment is a bundle of models stored as a
whole, and the store keeps the compiled result of every process version, not only its source; the engine serves all
stored versions at once. How an instance of a deployed process runs is one transition system, written down in
[execution.md](../spec/execution.md) and executed by a reference stepper that serves as the oracle in tests and as the
basis of the model check.

We chose this because control data then needs no new proof in the net core: what the net core proves (enabling,
firing, replay) holds for every guard, and the scheduler only narrows the choice, as CONC-003 already allows. Storing
the compiled result keeps deployed versions immutable in fact, also across changes of the compiler. A process graph
behind a small hand-written parser keeps the text notation replaceable by another input format. Inlining needs no
messages between instances, which come later.

The price is that guards are tested, not proven, and that the semantics of a deployed process spans the net core and
the description; [execution.md](../spec/execution.md) and the reference stepper hold the two together. The store
needs tables for compiled processes, and data functions become data (assignments) instead of code.

## Considered options

- **Control data in the net core:** a vector of control values in the marking and proven guards on transitions; the
  semantics would be in one proven place, but the net core and its proofs would grow, without a need of the model
  check, which works on the deployed process anyway.
- **Storing only the source and compiling at start:** fewer tables, but a change of the compiler could make an old
  version load differently or not at all, which breaks the replay of its instances.
- **A call activity as a child instance:** closer to BPMN's process boundary, but it needs messages between instances
  and correlation of the reply.
- **Scope cancel without a reset in the core (drain transitions):** every transition inside a scope reads a token
  "scope active", the cancel consumes it, and one drain transition per place empties the scope, the inbox places through
  the withdraw that exists. It needs no new proof, but the cancel is no longer one atomic firing: the scope drains in
  steps that interleave with the rest of the instance and with late answers, the nets grow by a drain per place and a
  read per transition, and the model check has to explore those interleavings. The reset is one firing and one
  proof in the net core instead. Not built.
- **Coloured tokens for multi-instance:** a token that carries the number of its copy would allow a run-time number of
  copies without unfolding the body, but it changes the net core and every proof about it (the identity of a token is
  its id and timestamp today), the journal and the protocol of the workers. Not built: the body is unfolded as many
  times as the upper bound of the count, a bounded number of copies that needs only weighted arcs, counters and guards.
  A later project may revisit this for an unbounded number.
- **A parser library:** a grammar in a library, at the cost of a dependency for a syntax that may change; the process
  graph makes the parser a replaceable part either way.

## Consequences

- A transition of a deployed process is enabled when it is enabled in the net and its guard holds (EXEC-003).
- The model check of a process explores the transition system of [execution.md](../spec/execution.md), with control
  data known exactly and other data as a free choice.
- A guard that reads an unset variable enables nothing and is reported, like a failing data function.
- The net core gains one reset (NET-010): a firing empties the places that its transition names, together with the
  open outbox entries that answer into them. The places are inbox places (a withdraw: no transition feeds those places,
  and only the environment writes into them) or the ordinary places of a scope (a scope cancel, TRANS-005). The set is
  fixed at translation time, a reset never adds a token (NET-011) and leaves the instance data alone. So the model
  check explores it as any firing (EXEC-004), and under the capacity of every place (SOUND-006) the state space
  stays finite as it is without resets.
- Multi-instance, partial joins and inclusive gateways need no change of the net core: a counter is a place, the
  consumption of several tokens at once is a weighted arc (NET-001), and skipping is a guarded transition
  (TRANS-025 to TRANS-031). What the net does not know, how many tokens a place may hold, is the capacity in the
  description (EXEC-010), which the translation sets and the model check holds the place to. The description also
  gives an alias to every input and result variable of an effect request, so that a handler sees the same names in
  every copy of a multi-instance node (DATA-009). Both fields are part of what the store keeps of a deployed process
  (STORE-013).
- Messages from outside wait in their place, at most one per name; a second one is rejected until the first is
  consumed. BPMN instead drops a message that no catch awaits.
