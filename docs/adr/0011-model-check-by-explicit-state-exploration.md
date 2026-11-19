# Model check by explicit-state exploration on the reference stepper

The soundness of a process model (every run can still complete, no place holds more tokens than its capacity, no
transition is dead) is checked by a component of its own, the crate `getriebe-check`: a pure function from a deployed
process and a configuration to a report ([soundness.md](../spec/soundness.md)). It builds the graph of the abstract
states that the reference stepper reaches ([execution.md](../spec/execution.md)), with the answers of effects, timers
and messages as moves of the environment, control variables exact and all other data left out, by breadth-first search
with parent pointers and a budget on the number of states. The properties are named evaluations on that graph; a search
that ends within its budget may say *holds*, one that does not says *unknown*; a finding comes with a shortest run,
which is replayed through the stepper before it is reported.

We chose this because there is then one semantics. The explorer calls the stepper that already serves as the oracle of
the stores, so a new step of a later milestone enters the check by entering the stepper, and a counterexample is
replayed through the stepper and not through a model of it. Constructs that need no step of their own, such as scope
cancel (a firing with a reset) and the multi-instance node, the partial join and the inclusive gateway (counters are
places with a capacity), enter with their translation. The replay
takes the outcome of a guard on data that the check does not track from the run, so it confirms the steps of the net
and the description, not that real data can make those choices. The check stays small
and readable, needs no tool beyond the Rust toolchain and adds no dependency, and it is deterministic: the same process
gives the same report and the same shortest run. The caller decides when it runs and what a finding means (a policy per
property), because the cost of the check on real models is not known yet and many users will accept a model that is not
sound.

## Considered options

- **Translation to Quint or TLA+ with Apalache or TLC:** mature checkers, symbolic or with their own state-space
  tricks, but a second semantics of the process next to the stepper, a JVM at the user's side, a larger trusted base,
  and counterexamples that must be translated back to node ids. The protocol model of the shell already uses these
  tools ([ADR 0005](0005-verification-approach.md)); it describes the shell, not each model of a user.
- **A proof of the explorer in Verus:** a "holds" would then rest on a theorem instead of on tests. It costs a lot of
  effort for a component that changes with every later milestone; it is a possible later step, not a reason to delay
  the check.
- **A symbolic procedure or partial-order reduction:** smaller state spaces for models with many parallel branches, but
  complex and not needed before the cost is measured on real models. The explorer keeps the graph apart from the
  properties, so a reduction can be added behind the same interface.
- **Failures of effects as moves of the environment:** rejected for tasks without a catcher, since every model with a
  task would be unsound: a failure without a catcher leaves the instance stuck (TRANS-010). These tasks keep the
  assumption that their effect gives a result, with a hint per task. Adopted for a task with a catcher once error
  catchers exist: its failure is then a move of the environment and the failure path is explored, at the price of a
  larger state space.
- **Timers computed with their durations:** fewer false alarms where a deadline fixes an order, but a larger space and
  little gain. The check lets timers expire in every order and says so in the report.
- **All data in the state, or all conditions free:** the first has an infinite space, the second loses the control data
  that the notation provides for exactly this check. Control variables are exact and the rest is a free choice, with
  guards evaluated on three values.
- **The check as a fixed part of every deployment, or `enforce` as the default:** it would take the choice from the
  caller, and in practice unsound models are deployed. The default is `warn` with the profile `quick`.
- **Soundness as one verdict:** simpler to read, but a dead transition (often meant, such as a default branch that
  never applies) would reject a model that completes always. Each property has its own verdict and policy.

## Consequences

- A *holds* verdict rests on the explorer being complete. The explorer is Rust that Verus does not see; it is tested
  and joins the trusted base ([ADR 0005](0005-verification-approach.md)). Its tests are the replay of every
  counterexample through the stepper, a cross-check against an independent reachability checker on small nets, and a
  catalogue of known flaws with the expected finding.
- The verdict is relative to the abstraction: with data that are not control data, a stuck state can be one that the
  real data never reach, and an order of timers can be fixed by their durations. The report names the assumptions and
  the counterexample shows its choices. A later check with durations or with data flow can narrow this.
- Limits are explicit: a budget, a capacity per place that the description gives (one token unless the translation
  says otherwise, as for the counters of a join), and profiles. Whether a second mode of exploration (depth
  bound, random runs) is needed follows from measurements on real models.
- The component does not store its reports. Storing a report with a process version, so that a stuck instance can show
  the counterexample that was known when the model was deployed, changes the store contract and is a separate decision.
- The stepper and the description of a deployed process live in the store crate today, which links SQLite. An embedding
  or a tool that checks but does not store should not have to link it; moving them into a crate of their own is the
  way out, and it is decided when the check is built.
- Later milestones extend the check by extending the stepper where they need a new step, and add their flaws to the
  catalogue. The count of a multi-instance node is a control variable and so exact; with up to 16 copies the state space
  grows with the interleavings of the copies, which the budget and the profiles bound.
