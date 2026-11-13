# Workflow layer and translation

- **TRANS-001** A process model is translated into a net at deployment. Names in the net stay traceable to the model.
- **TRANS-002** A deployed net is immutable and versioned. A running instance stays on its version.
- **TRANS-003** Conditions on outgoing flows are evaluated once, when the node fires, in order. A default flow applies if
  none matches. If none matches and there is no default, the instance reports an error instead of ending silently.
- **TRANS-004** An inclusive join is translated only in acyclic blocks, by dead-path elimination. Otherwise translation
  fails with a compile error.
- **TRANS-005** Scope cancel removes all tokens inside one scope. It is the only cancellation in the core.
- **TRANS-006** The catcher of an error is resolved statically. Translation fails if there is none.
- **TRANS-007** A message to an unknown process instance is rejected at the boundary. A message start event creates the
  instance. Message ids are kept at least until the instance ends.
