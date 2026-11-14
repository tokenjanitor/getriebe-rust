# Petri-net core with a BPMN 2.0 workflow layer

The engine has two layers. The core is a Petri-net engine in which everything is provable; non-pure extensions are
allowed where they stay verifiable, and no artificial module split is imposed. On top sits a workflow layer whose
semantics and terminology follow BPMN 2.0 wherever BPMN has a clear, verifiable interpretation. The workflow layer is
compiled into a net at deployment, and names in the net stay traceable to the model.

We rejected an activity-graph core in which tokens live on edges and every edge has exactly one consumer. It cannot
express shared state (deferred choice, milestones, mutual exclusion) without helper nodes, and it hides the net that
the verification works on. YAWL serves only as an implementation aid, not as an external view of the engine.

## Consequences

- External events and time enter as tokens in inbox places.
- One firing is one transaction.
- A process instance is complete when no token is left, nothing is running and no transition can fire. The firing (or
  the creation) that leaves it so records its completion in the same transaction, so no separate completion process
  is needed, provided firings of one process instance are serialized or version-checked.
- Verification has two stages: the engine core, and each process model.
