# Workflow layer and translation

A process model is translated into a deployed process: a net and its description (EXEC-001). The model means what this
translation does when it runs (see [execution.md](execution.md)). The compiler works on the process graph
(LANG-010), not on the text, so the rules below hold for every input format. Pictures of each scheme are in
[constructs.md](../constructs.md).

## Deployment

- **TRANS-001** A process model is translated into a net at deployment. Every place and transition of the net carries a
  name derived from the node ids of the model (for example `check.start`, `check.busy`), and the deployed process keeps
  the map from names to node ids, source files and lines.
- **TRANS-002** A deployment is a bundle of process models compiled together and stored as a whole (STORE-013). Every
  process of the bundle gets a new version, numbered from 1 per process; a deployed version is immutable. An instance
  is started from a process name, which picks the latest version at the time of the start, or from a given version,
  and stays on its version. The start data is checked like a write (DATA-002). What is stored is the compiled
  result; later changes of the compiler do not affect deployed versions.

## Schemes

- **TRANS-008** Every edge of the model is a place of the net. A process and every block have exactly one start node;
  the initial marking holds one token in the place of every edge that leaves the start node of the process, so
  several such edges start parallel branches. A none end node is one transition per incoming edge that consumes its
  token and produces nothing. Every node except an end node has an outgoing edge.
- **TRANS-009** A task is an effect. A start transition consumes the token of an incoming edge (one start transition per
  incoming edge, so several incoming edges merge), produces a token in a busy place and requests the effect, with a
  result place and a failure place of its own. A completion transition consumes the busy token and the result token
  and produces a token on every outgoing edge. The handler, input variables, result variables, attempt limit and lease
  duration come from the attributes of the task and the defaults of LANG-009.
- **TRANS-010** A failure token of a task stays in its failure place, together with the busy token, as long as no
  error catcher exists (planned with boundary events). The instance then does not complete, and the engine reports it
  as stuck on a failed effect.
- **TRANS-003** An exclusive split is one transition per outgoing edge, all consuming the token of the incoming edge.
  The transition of the `i`-th conditional edge in file order has the guard "condition `i` holds and no earlier
  condition holds"; the default edge has the guard "no condition holds". So the conditions are evaluated in order
  when the split fires, and the default applies if none matches. If none matches and there is no default, no
  transition is enabled, the token stays and the instance does not end silently: it stays incomplete. An exclusive
  merge is one transition per incoming edge, each moving the token to the outgoing edge.
- **TRANS-011** A parallel split is one transition that consumes the token of the incoming edge and produces one token
  on every outgoing edge. A parallel join is one transition that consumes one token of every incoming edge and
  produces a token on the outgoing edge.
- **TRANS-012** Cycles through exclusive gateways need no scheme of their own. A node with `[loop while=(condition)]`
  has exactly one outgoing edge; it runs, and then its token goes back to the node while the condition holds and to the
  outgoing edge otherwise, as an exclusive split after the node. The condition is tested after each run, as for a BPMN
  standard loop with `testBefore` false.
- **TRANS-013** An intermediate timer catch is a transition that consumes the incoming token, produces a token in a
  waiting place and requests a timer into a timer place of its own, and a transition that consumes the waiting token
  and the timer token. An intermediate message catch and a receive task are one transition that consumes the incoming
  token and a token of the message place. A process has one message place per message name.
- **TRANS-014** An event-based gateway is a transition that consumes the incoming token, produces a token in a gateway
  place and requests the timers of all timer catches that follow it. Each following catch is one transition that
  consumes the gateway token and a token of its own inbox place, produces the outgoing token of the catch and
  withdraws the timer places of all other timer catches of the gateway (NET-010). So the first event wins, and no
  timer of the other branches is left open or leaves a token behind. Messages are not withdrawn; they wait in their
  place (EXEC-006, EXEC-007). An event-based gateway holds at most one token at a time, since its timer places are
  shared by all tokens that reach it; LANG-012 rejects a gateway that could hold two.
- **TRANS-015** An embedded sub-process is translated in place: an entry transition consumes the token of its incoming
  edge and produces a token on every edge that leaves the start node of its block, and each end node of the block is a
  transition that consumes the token of its incoming edge and produces the token of the outgoing edge of the
  sub-process. A run of the block therefore reaches exactly one end node with exactly one token, which LANG-012
  checks. The sub-process reads and writes the instance data of its parent.
- **TRANS-016** A call activity is translated inline, like an embedded sub-process whose block is the called process
  from the same bundle: its places, transitions and variables are named under the id of the call node (for example
  `invoice.total`). The entry transition consumes the incoming token, unsets every variable of the called process,
  copies the `in` variables into it and starts the called net; each end node of the called process produces a token
  in an exit place, and the exit transition consumes it, copies the `out` variables back (DATA-003) and produces the
  outgoing token. Message names of the called process are named the same way (`invoice.reminder`), and a message to
  the instance uses that name; handler names are kept as they are.

## Later constructs

Constructs of later milestones (inclusive gateway, multi-instance with the `list` type, partial join, boundary
events, event sub-processes, terminate, error and message ends, throw events, message start) are rejected by the
compiler for now (LANG-011). The following apply when they arrive.

- **TRANS-004** An inclusive join is translated only in acyclic blocks, by dead-path elimination. Otherwise translation
  fails with a compile error.
- **TRANS-005** Scope cancel removes all tokens inside one scope. It is the only cancellation of a scope in the core;
  withdraw (NET-010) only takes back requests.
- **TRANS-006** The catcher of an error is resolved statically. Translation fails if there is none.
- **TRANS-007** A message to an unknown process instance is rejected at the boundary. A message start event creates the
  instance. Message ids are kept at least until the instance ends.
