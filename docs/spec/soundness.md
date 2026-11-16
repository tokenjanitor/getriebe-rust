# Model check: soundness of a process model

A process model can be wrong in a way that no single node shows: a split sends one token down a branch, and a join
further on waits for a second one that never comes. The instance then hangs, visibly, as a stuck instance (glossary;
EXEC-007 defines the complete one), but only when it runs. The model check finds such models before they run. It
explores every run of a deployed process ([execution.md](execution.md)) and reports, for each property below, whether it
holds, and if it does not, a shortest run that shows it.

The check is a component of its own: a pure function from a deployed process and a configuration to a report. *When* it
runs and what happens with its findings is up to the caller (SOUND-013); a deployment is not tied to it.

## What soundness means

The classical definition is that of workflow nets (van der Aalst, *Verification of Workflow Nets*, Application and
Theory of Petri Nets 1997, LNCS 1248, Definition 7; DOI 10.1007/3-540-63139-9_48; restated as Definition 5.1 in van der
Aalst et al., *Soundness of workflow nets: classification, decidability, and analysis*, Formal Aspects of Computing
23(3), 2011; DOI 10.1007/s00165-010-0161-4). A workflow net has a source place `i` and a sink place `o`; it is sound if
(1) from every state reachable from `i`, the state with one token in `o` is reachable (option to complete), (2) `o` is
the only reachable state with a token in `o` and no other place marked (proper completion), and (3) every transition is
enabled in some reachable state (no dead transitions). The 1997 paper shows (Theorem 11) that a workflow net is sound if
and only if the net with an extra transition from `o` back to `i` is live and bounded; the 2011 paper notes that proper
completion follows from the option to complete.

The model check takes this definition and adapts it to the execution of a deployed process:

| Classical | Here |
|---|---|
| option to complete | `P-COMPLETE` (SOUND-005) |
| proper completion | part of completion (EXEC-007): an end node consumes its token, so there is no marked sink to compare with; an instance is complete only when no token is left outside the message places, so a token left behind shows as a state from which completion is not reachable. A branch that ends while another still runs is not a flaw here |
| no dead transitions | `P-LIVE` (SOUND-007) |
| bounded (Theorem 11) | `P-SAFE` (SOUND-006), stricter: a bound for every place, by default one token, set by the translation |

There is no sink place: the end nodes of a model consume their tokens (TRANS-008), and the instance is complete when
nothing is left. The environment (answers of effects, timers, messages) takes part in the runs (SOUND-003), and data
take part as far as the model says (SOUND-004). The classical definition assumes that choices are fair; so does this
one: `P-COMPLETE` says that completion can be reached, not that every run reaches it.

## The explored system

- **SOUND-001** The model check is a pure function `check(deployed process, configuration) → report`. It reads the net,
  the description and the map from names to node ids of a deployed process (EXEC-001, TRANS-001) and nothing else: no
  store, no engine, no clock, no input or output. Equal inputs give equal reports.
- **SOUND-002** The model check explores the transition system of [execution.md](execution.md) from the creation of an
  instance (EXEC-008). Its states are abstracted: of the state of an instance it keeps the marking up to token ids and
  timestamps, the values of the control variables (SOUND-004), and for every open outbox entry its request and its
  places. It leaves out all other data, the ids of accepted messages, versions, attempts and leases. Its moves are the
  firings of transitions with a binding (EXEC-004) and the moves of the environment (SOUND-003). Two moves that lead to
  the same abstract state are one edge of the explored graph. The abstraction enables a superset of what the stepper
  enables: enabling depends on the marking and the guard (EXEC-003), not on timestamps or ids, and a data function that
  reads an unset control variable fails as in the stepper (EXEC-003, DATA-003); but the check does not see a failure on
  other data, and it does not keep the ids of accepted messages (EXEC-006).
- **SOUND-003** The moves of the environment are the answer steps and message steps of execution.md (EXEC-005,
  EXEC-006). The assumptions are: every open effect entry may be answered with a result; every open timer entry may
  expire, in any order of the open timers (the check computes with no durations); a message may arrive for every message
  place that holds no token, as long as the instance is not complete (EXEC-006; the check does not track message ids, so
  it lets a message of a name arrive again after it was consumed). A message entry has no place (NET-012); the check
  takes it up with the messages between instances, as a move of the environment that closes the entry as delivered or
  undeliverable (EXEC-009), at any time; until then the extension point is open. A failure of an effect is a move of the
  environment for a task whose failure place some transition consumes, which is a task with a catcher (TRANS-021): its
  open effect entry may be answered with its failure in addition to its result, and the failure path is explored like
  any other. For every other task a failure is not a move: it leaves the task waiting for ever, and the instance stuck
  unless a boundary event at the task or the cancel of an enclosing scope takes it (TRANS-010). That is the same for
  every such task and no property of the model's control flow, so the check assumes that the effect gives a result and
  reports a hint for each such task (`I-SOUND-FAILURE`); a run in which such an effect fails and a cancel takes the task
  is explored as the run in which the effect has not answered yet. The cancel of a scope is no move of the environment
  but the firing of a boundary event, an error end or a handler (EXEC-004); since the moves of the environment and the
  firings interleave freely, a race between an answer and a cancel is explored in both orders (CONC-011). The
  assumptions are part of the report.
- **SOUND-004** Variables marked `control` are exact in the abstract state, including that they are unset. At the
  creation of an instance, each control variable is unset or holds any value of its domain, since the start data may set
  it (DATA-007); each combination is an initial state. A configuration may name control variables that the start data
  of every instance set (SOUND-009): none of them is unset in an initial state, and the report lists the assumption
  (SOUND-012). Nothing checks the starts against it, so the verdicts then hold for the instances whose start data do
  set them; a model that reads its start data, such as the number of copies of a multi-instance node (LANG-019), is
  otherwise found stuck in the run that starts without them. A name that is not a control variable of the process is
  an error of the input, not a finding. The values of all other variables are not kept. A guard is
  evaluated on three values, true, false and unknown: a comparison or other operator is unknown when it reads a variable
  that is not a control variable, and `and`, `or` and `not` follow the usual three-valued rules. A guard that reads an
  unset control variable is not enabled (DATA-005), as in the stepper. A transition is possibly enabled if it is enabled
  in the net and its guard is true or unknown; a move fires it in both cases. The rule of TRANS-003 (a condition holds
  and no earlier condition holds) is applied to the three values, so a branch behind an unknown condition and the
  default branch are both possible. Where a data function or an effect result or message writes a control variable from
  values that are not known, the environment chooses any value of its domain, and each choice is a move; it may also
  choose unset where a run can produce that: a copy of a variable that may be unset (DATA-003), and an effect result
  that does not write the variable and so leaves it as it was (FIRE-011). The abstraction is an over-approximation:
  every run of the transition system, with the environment of SOUND-003, is a run of the abstract one. The number of
  copies of a multi-instance node is a control variable and so exact: the check explores every number in the range of
  the count variable, each as an initial state, as it does for every control variable, and the copy `m.count`
  (DATA-008) keeps that number for the guards of the copies (TRANS-030). The check therefore needs no abstraction of
  the count.

## Properties

A property is a named evaluation on the explored graph. Each reports one verdict (SOUND-008).

- **SOUND-005** `P-COMPLETE` (option to complete): from every reachable state a complete state (EXEC-007, in which no
  transition is possibly enabled) is reachable. A reachable state from which none is reachable is a *stuck state*; the
  counterexample is the shortest run to a stuck state in which the instance hangs, one that no step but the arrival of
  a message can move, and the diagnosis names the node at which it waits (`E-SOUND-STUCK`). The report also gives the
  length of the shortest run to any stuck state, the point from which completion is lost; where the whole model is
  doomed that is the creation, and a run to it would show nothing. Where no state hangs, because steps remain
  possible but none leads to completion (a loop without an exit), the counterexample is the shortest run to a stuck
  state, the diagnosis names the nodes that take part in the loop, and the run may be the creation alone.
- **SOUND-006** `P-SAFE`: in no reachable state does a place other than a message place hold more tokens than its
  capacity, which the description gives for every place (EXEC-010) and which is 1 unless a scheme of the translation
  says otherwise: the counters of the partial and inclusive joins hold as many tokens as the join has branches
  (TRANS-032), every other place one (a message place holds at most one by EXEC-006). The capacity is not a parameter
  of the check but a statement of the translation, so that the check knows what it should find: a counter that holds
  one token more than its branches can bring means that a branch has delivered twice, as an `xor` merge in front of a
  join does. More tokens than the capacity make the schemes of the translation unsound (TRANS-014, TRANS-015,
  TRANS-031) and may make the state space infinite, so the check reports them as a finding of their own. A state that
  violates a capacity is not explored further; if it exists, the verdicts of the other properties are *violated* if
  they found a flaw of their own and *unknown* otherwise (SOUND-008). The counterexample is the shortest run to such a
  state and names the place (`E-SOUND-UNSAFE`).
- **SOUND-007** `P-LIVE` (no dead transitions): every transition of the net is fired by some move of the explored graph.
  The finding names each transition that is never fired, with its node (`W-SOUND-DEAD`). It has no counterexample run.
  Because the explored graph over-approximates the runs (SOUND-004), a transition that is dead there is dead in every
  run; one that is live there may still be dead for lack of data that the model check does not track.

What a verdict says about real runs depends on how exact the abstraction is. With control data only and the assumptions
of SOUND-003, it says what happens. Otherwise `P-SAFE` and `P-LIVE` are reliable in one direction (a place that cannot
hold more than its capacity in the abstraction cannot in reality; a transition dead in the abstraction is dead in reality), and
`P-COMPLETE` is a statement about the model under free choice of the conditions that are not control data: a stuck state
may be unreachable for the real data, or an order of timers may be fixed by their durations. The counterexample shows
the choices it relies on, so that a person can judge it.

One consequence deserves a note. An effect result may leave a result variable unset (FIRE-011), and a guard that reads
an unset control variable enables nothing (DATA-005). A task that writes a control variable, followed by a branch on
it, therefore has a run in which the instance hangs in front of the branch, however reliably the handler writes the
variable in practice. The check reports that run as a stuck state. It is a finding about an assumption the model
makes, that the handler returns the variable, and the check neither changes the description nor asks the store for
more; a person reads the counterexample, whose answer step shows the result that writes nothing, and decides.

## Verdicts, budget and profiles

- **SOUND-008** Each property has one verdict: *holds*, *violated* (with a counterexample, or for `P-LIVE` with the dead
  transitions), *unknown* or *not checked*. The exploration has a budget, the highest number of abstract states it
  creates. A property that is checked holds only if the exploration ended with every reachable state explored, and none
  was left out under SOUND-006. An exploration that creates exactly as many states as the budget allows and leaves none
  unexplored has ended. A violation found before the end stands, also when the exploration then runs out of budget: a
  state that holds too many tokens, or a state with no move that is not complete, is a finding on its own (a message
  place that holds no token always gives a move, so such a state has every message place full). All that
  needs the whole graph (a run that goes on but never reaches completion, a transition that never fires) is *unknown*
  when the budget is reached. A property that is not checked under its policy (SOUND-010) has the verdict *not checked*.
  A verdict never reads *holds* because the budget ran out.
- **SOUND-009** A configuration names a profile, which sets the budget, and may override the budget. The profiles are
  `quick`, `standard` and `thorough`, with the budgets 20 000, 200 000 and 2 000 000 states, which the measurement of
  the explorer ([benchmark.md](../benchmark.md)) confirmed: `quick` ends every example model with a verdict, and the
  states of a plain parallel part grow by a factor of 4 for every branch, so that the profiles end about 6, 8 and 10
  branches. The budget counts states and does not bound time or memory: the moves of a user task that writes several
  control variables multiply the edges, and the memory per state grows with the size of the net. `quick` is the default.
  A configuration may also name the control variables that the start data set (SOUND-004); by default it names none.
  A configuration also names a mode of exploration. The only mode is the exhaustive search; the parameter keeps room for
  others (SOUND-014).
- **SOUND-010** A configuration gives each property a policy: `enforce`, `warn` or `skip`. The policy says what the
  caller does with a finding, not what the check computes, except that a property under `skip` is not evaluated and has
  the verdict *not checked*. Under `enforce`, a verdict other than *holds* makes the caller reject the model: *violated*
  because it is wrong, *unknown* because it is not shown to be right. Under `warn`, the caller accepts the model and
  reports what the check found; *unknown* is a note, not a defect. The default of the engine and of the command-line
  tool is `warn` for every property with the profile `quick`. If every property is `skip`, the component is not called.

## Report and counterexample

- **SOUND-011** A counterexample is a shortest run, found by breadth-first search, from the creation to the end of the
  finding. It is a list of steps; each names the node id (from TRANS-001, with file and line) it belongs to and its
  kind: the firing of a node, the answer of a task, the expiry of a timer, the arrival of a message, or the choice of a
  value or of a branch that the model leaves open. The report adds the end state: where tokens lie (edges and nodes),
  which entries are open, and what is missing (for a join, the incoming edge without a token). Before the report leaves
  the component, every counterexample is replayed through the reference stepper, which takes the outcome of a guard from
  the run where the run records a choice (SOUND-004) and evaluates every other guard itself; a run that does not replay
  is an error of the check, not a finding about the model. The replay confirms the steps of the net and the description
  under those choices; it does not show that real data can make them.
- **SOUND-012** The report is a data structure, with a text form for people. It holds the configuration with the budget,
  the number of states and edges explored and whether the search ended; the assumptions of SOUND-003 and SOUND-004 that
  the verdicts rest on, with the control variables that the start data are assumed to set; for each property its
  verdict, its maturity and cost class (SOUND-014), and the findings with counterexamples; and the hints. Findings carry
  the diagnostic codes below (LANG-007). Running the same check again gives the same report, including the same shortest
  run (SOUND-001): the order of exploration is fixed.

## Calling the check

- **SOUND-013** There are three ways to call the component, none of them a fixed part of a deployment. (a) The
  command-line tool checks models after the structural checks and runs the model check unless told not to. (b) The
  engine calls it when a bundle is deployed, per process of the bundle, under the policy of its configuration; under
  `enforce` a finding rejects the whole bundle (TRANS-002), and the rejection carries the counterexample. The shell
  reaches the component through an interface, so that an embedding that does not check does not link it. (c) The engine
  runs it afterwards on a stored process version, apart from its operation. The report is returned to the caller and is
  not stored with the version.
- **SOUND-014** A property has a maturity, `stable` or `experimental`, and a cost class, `cheap` (the explored graph is
  enough) or `expensive` (it needs an abstraction of its own or a further search). An experimental property is off
  unless asked for, never makes a caller reject a model, also not under `enforce`, and is marked as experimental in the
  report. It becomes stable when it passes the catalogue of known flaws and the cross-check of the explorer. The
  properties of this page are all stable and cheap. Further modes of exploration (a bound on the depth, random runs)
  would find flaws at lower cost and prove nothing; they are not part of this specification.

## Diagnostic codes

The codes of the model check are listed in [notation.md](notation.md). The first letter says what the finding is: `E` a
defect of the model, `W` something to look at that is sometimes intended, `I` information. The policy decides what the
caller does with it (SOUND-010).

| Code | Finding | Property |
|---|---|---|
| `E-SOUND-STUCK` | a reachable state from which completion is not reachable, with the shortest run | `P-COMPLETE` |
| `E-SOUND-UNSAFE` | a reachable state in which a place holds more tokens than its capacity, with the shortest run | `P-SAFE` |
| `W-SOUND-DEAD` | a transition that no run fires, with its node | `P-LIVE` |
| `I-SOUND-UNKNOWN` | the budget was reached before the property was decided, with the number of states | any |
| `I-SOUND-FAILURE` | a task without a catcher, whose failure leaves the instance stuck unless a cancel takes the task (TRANS-010) | (assumption of SOUND-003) |

## Scope

The model check covers every construct that the compiler translates (the constructs of [constructs.md](../constructs.md)
marked core with a translation scheme). Cancel scopes, boundary events and error events add no step to the reference
stepper: a cancel is a firing with a reset (EXEC-004), and a failure is an answer step (EXEC-005) that the environment
takes where a catcher exists (SOUND-003). They enter the check with their translation, together with flawed models in
the catalogue. There is no property for what is left in a scope: after a firing with a reset, the places of the scope
are empty (NET-011), and a place that the translation forgot in the place set of a scope (TRANS-005) shows up in the
check of the whole instance as a token that blocks completion (`P-COMPLETE`) or as too many tokens (`P-SAFE`), and in
the test of the place sets that every construct has. The failure place of a task without a catcher is the exception:
since its failure is not a move (SOUND-003), a token forgotten there shows only in the test of the place sets.
Multi-instance nodes, partial joins and inclusive gateways add no step to the stepper: their schemes are ordinary
firings with guards, data functions and counter places (TRANS-025 to TRANS-031), and the capacity of a counter is the
bound that the check holds it to (SOUND-006). They enter the check with their translation, together with flawed models
in the catalogue: a partial join whose branch can fail to deliver, a branch that delivers twice (a place over its
capacity, the edge into the join or its counter), a multi-instance node whose body waits for ever after a rejection (a
copy that ends is counted by the join, whatever its result). Structural flaws that the compiler rejects first (a partial
join in a cycle, an inclusive block that is not closed) never reach the check. Constructs of later milestones that need
a new step add it to the stepper. The explorer takes its steps only from the stepper, so a new step enters the check
there, together with the flawed models that show its findings and, where it adds a property, with that property marked
experimental (SOUND-014). What the check does not do: it takes no user-written properties (temporal formulas), only
these; it does not check data flow (a variable that is read before it is written); and it computes no durations.
