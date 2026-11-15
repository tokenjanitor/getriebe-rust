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

- **TRANS-008** Every edge of the model is a place of the net, except an edge that leaves an event-based gateway
  (TRANS-014). A process and every block have exactly one start node, which no edge enters; the initial marking holds
  one token in the place of every edge that leaves the start node of the process, so several such edges start parallel
  branches. A none end node is one transition per incoming edge that consumes its token and produces nothing. Every node
  has incoming and outgoing edges, with the exceptions that LANG-012 states (start and end nodes among them). Where a
  scheme below produces the outgoing token of a node, it produces a token on every outgoing edge, so several outgoing
  edges split in parallel, as for a task.
- **TRANS-009** A task other than a `receive` task and a `send` task with a message (TRANS-007) is an effect. A start
  transition consumes the token of an incoming edge (one start transition per incoming edge, so several incoming edges
  merge), produces a token in a busy place and requests the effect, with a result place and a failure place of its
  own. A completion transition consumes the busy token and the result token and produces a token on every outgoing
  edge. The handler, input variables, result variables, attempt limit and lease duration come from the attributes of
  the task and the defaults of LANG-009. A task with boundary events does more at its start and at its completion
  (TRANS-017).
- **TRANS-010** A failure token of a task for which no catcher exists (TRANS-021) stays in its failure place, together
  with the busy token. The instance then does not complete, and the engine reports it as stuck on a failed effect.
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
- **TRANS-013** An intermediate timer catch is a transition per incoming edge that consumes the incoming token, produces
  a token in a waiting place and requests a timer into a timer place of its own, and a transition that consumes the
  waiting token and the timer token and produces the outgoing token. An intermediate message catch and a receive task
  are a transition per incoming edge that consumes the incoming token and a token of the message place and produces the
  outgoing token. A process has one message place per message name that some catch uses.
- **TRANS-014** An event-based gateway is a transition per incoming edge that consumes the incoming token, produces a
  token in a gateway place and requests the timers of all timer catches that follow it. The gateway place stands for the
  edges from the gateway to its catches, and no other edge enters such a catch. Each following catch is one transition
  that consumes the gateway token and a token of its own inbox place, produces the outgoing token of the catch and
  withdraws the timer places of all other timer catches of the gateway (NET-010). So the first event wins, and no timer
  of the other branches is left open or leaves a token behind. Messages are not withdrawn; they wait in their place
  (EXEC-006, EXEC-007). An event-based gateway holds at most one token at a time, since its timer places are shared by
  all tokens that reach it; LANG-012 rejects a gateway that could hold two.
- **TRANS-015** An embedded sub-process is translated in place: an entry transition per incoming edge consumes its token
  and produces a token on every edge that leaves the start node of its block, and each end node of the block is a
  transition per incoming edge that consumes its token and produces the outgoing token of the sub-process. A run of the
  block therefore reaches exactly one end node with exactly one token, which LANG-012 checks. The sub-process reads and
  writes the instance data of its parent. A sub-process is a scope (TRANS-005); with boundary events or event
  sub-processes its entry and its ends do more (TRANS-018, TRANS-022).
- **TRANS-016** A call activity is translated inline, like an embedded sub-process whose block is the called process
  from the same bundle: its places, transitions and variables are named under the id of the call node (for example
  `invoice.total`). The entry transition (one per incoming edge) consumes the incoming token, unsets every variable of
  the called process, copies the `in` variables into it and starts the called net; each end node of the called process
  produces a token in an exit place, and the exit transition consumes it, copies the `out` variables back (DATA-003) and
  produces the outgoing token. Message names of the called process are named the same way (`invoice.reminder`), and a
  message to the instance uses that name; handler names are kept as they are. A call activity is a scope like a
  sub-process (TRANS-005), and its exit place belongs to its place set.

## Cancellation, boundary events and errors

A *host* is the task, sub-process or call activity that a boundary event is attached to. It is *alive* while one token
lies in its busy place (a task) or in its active place (a sub-process or call activity, TRANS-005). A *trigger* is what
sets a boundary event, an event sub-process or an error catcher off: a timer token, a token of a message place, or an
error or a failure. A non-interrupting boundary event keeps two places of its own at its host, *armed* and *done*
(TRANS-019). To *settle* a host is to withdraw the timer places of all its boundary events and to take away the armed or
done token of each of its non-interrupting boundary events: at a task by consuming it, so that a boundary event at a
task needs no reset of ordinary places, and at a sub-process or call activity by resetting those places. Every
transition that ends a run of the host settles it. A host holds at most one token at a time, since its timer places and
its armed, done and active places are shared by all tokens that reach it (as for an event-based gateway, TRANS-014);
LANG-012 rejects a host that could hold two.

- **TRANS-005** A scope is the block of an embedded sub-process, of an event sub-process or of the called process of a
  call activity (TRANS-015, TRANS-016, TRANS-022), or the process itself. The *place set* of a scope holds every place
  that the translation creates for the nodes and edges inside its block: edge, busy, result, failure, timer, waiting
  (TRANS-013), gateway, exit, active, armed and done places, with those of nested scopes, with the inbox places among
  them, and with the scope's own active place. It holds no message place (TRANS-023), no place of an edge that enters or
  leaves the block, and no timer, armed or done place of a boundary event of the node of the scope, which lie outside.
  The compiler computes the place set from the nodes of the block when it translates the scope, so a construct that adds
  places inside a block adds them to the place sets of all enclosing scopes. A scope has an *active place* if its node
  has a boundary event or its block has an event sub-process: it holds one token while the scope runs, which the entry
  puts there and every ordinary end takes away, and a transition that reacts to something from outside the block
  consumes it, so that it fires only while the scope runs. *Scope cancel* is a transition that resets the place set of
  one scope (NET-010): in one firing it removes every token in the scope, the active token included, closes the open
  requests of the scope (FIRE-012) and leaves everything outside untouched, the instance data included. It is the only
  way in which the core cancels a scope; the withdraw of single requests (TRANS-014) stays for gateways, tasks and the
  settling of hosts.
- **TRANS-017** A boundary event at a task needs no reset of ordinary places. The start transition of the task
  (TRANS-009) additionally requests a timer, into a timer place of its own, for every timer boundary event, and puts a
  token in the armed place of every non-interrupting boundary event (TRANS-019); the completion transition additionally
  settles the task. An interrupting boundary event is one transition that consumes the busy token and its trigger,
  resets the result place and the failure place of the task, settles the task and produces a token on the outgoing edge
  of the event. The trigger is a token of its timer place (timer), a token of the message place of its name (message;
  the `out` variables are written as for a catch, DATA-007), or the failure token of the task (error without code,
  TRANS-021). A non-interrupting boundary event consumes the busy token, its armed token and its trigger, and produces
  the busy token again, its done token and a token on its outgoing edge; the task goes on. When an interrupting boundary
  event takes the task, an open effect entry of the task is closed with the outcome `withdrawn` (FIRE-012): a result
  that arrives after it is rejected (STORE-010), and the task's effect may have happened all the same. The completion
  and an interrupting boundary event compete for the busy token (CONC-011). A loop on the task, or a cycle back to it,
  starts every run with new timers: a deadline counts per run.
- **TRANS-018** A sub-process or call activity with boundary events has an active place (TRANS-005). Its entry
  transition (TRANS-015, TRANS-016) additionally puts a token in the active place, requests a timer for every timer
  boundary event of its node and puts a token in the armed place of every non-interrupting boundary event; every
  ordinary end of the scope (an end node of the block, for a call activity its exit transition) additionally consumes
  the active token and settles the node. An interrupting boundary event is one transition that consumes the active token
  and its trigger (as in TRANS-017), cancels the scope of its host (TRANS-005), settles the host and produces a token on
  the outgoing edge of the event. A non-interrupting boundary event consumes the active token, its armed token and its
  trigger, and produces the active token again, its done token and a token on its outgoing edge; the scope goes on.
  After a cancel nothing of the block is left: no token, no open request, no timer of a nested boundary event, no
  running handler of an event sub-process. A cancelled call activity does not copy its `out` variables, and the
  variables of the called process keep the values they have (the instance data are not touched, NET-010).
- **TRANS-019** A non-interrupting trigger fires at most once per run of its host or scope. The start of the run puts a
  token in an armed place of its own, and the trigger consumes it. A non-interrupting boundary event then puts a token
  in its done place; an event sub-process puts it there when its handler has ended (TRANS-022). Every end of the run
  takes the armed or the done token of each such trigger away (settling, TRANS-017, TRANS-018), and for an event
  sub-process it needs one of the two, so that it waits for a handler that is running (TRANS-022). A trigger that must
  fire for every occurrence, as a timer cycle or a message after message does, is not supported; a later occurrence
  stays where it is (a message in its place, TRANS-023).
- **TRANS-020** A terminate end node is one transition per incoming edge. It consumes the token of its incoming edge and
  cancels the nearest enclosing scope (TRANS-005): it resets the place set of that scope, and the scope then ends as
  through an ordinary end, that is, the transition settles the node of the scope and produces a token on its outgoing
  edge. In an event sub-process it ends the handler as the end of the handler does (TRANS-022). In a called process it
  ends the scope of the call activity and, like a cancel, copies no `out` variables (TRANS-018). At the top level of a
  process the scope is the whole process: the transition resets every place of the process except the message places and
  produces nothing, and the instance completes (FIRE-008), since the reset closes the open requests. Terminate recalls
  nothing that has left the instance: an effect that runs is not stopped (FIRE-012).
- **TRANS-006** An error is thrown by an error end node (`end … error "code"`). Its catcher is resolved statically, by
  walking outward from the node through *levels*, innermost first: the event sub-processes of the scope that holds the
  node (one level), then the boundary events of the node of that scope, if it has one (the next level), then the event
  sub-processes of the next scope, and so on up to the process. At a level the catcher is the error catcher with exactly
  the thrown code; if there is none, the catch-all of that level, an error catcher without code. The first level that
  has a catcher decides, and translation fails if no level has one (`E-ERROR-NOCATCH`). When the walk leaves the block
  of an event sub-process, it skips the event sub-processes of the scope that holds it (those are siblings of the
  handler), and goes on with the boundary events of the node of that scope, if it has one, and then with the enclosing
  scope. The error end node is one transition. It consumes the token of its incoming edge and acts as the trigger of its
  catcher: for a boundary event it cancels the scope of the host (TRANS-018), for an event sub-process it behaves as its
  trigger does (TRANS-022), and in both cases it produces the first token of the catcher.
- **TRANS-021** When the last attempt of an effect has expired, a failure token enters the failure place of its task
  (CONC-008, FIRE-011). Its catcher is resolved as for an error (TRANS-006), starting at the task, whose boundary events
  come first, and then outward, but only a catch-all counts, since a failure has no code. If one exists, the failure
  token is its trigger: a boundary event at the task consumes it (TRANS-017); for a catcher further out, the translation
  adds one transition for the task that consumes the failure token and the active token of the scope, and acts as the
  trigger of the boundary event (TRANS-018) or of the event sub-process (TRANS-022). No model is rejected for a failure
  without a catcher: there the failure token stays (TRANS-010).
- **TRANS-022** An event sub-process is a block `subprocess id event` inside the block of an embedded sub-process or of
  another event sub-process S (not at the top level of a process, LANG-014). It has no incoming and no outgoing edge.
  Its block is a scope inside S (TRANS-005), and S has an active place. The start node of the block names its trigger: a
  timer, a message, or an error with or without a code. Two places of S, outside the block of the handler, hold its
  state: an *armed* token, which the entry of S puts there while the same transition requests the timer of a timer
  start, and, for a non-interrupting handler, a *done* token that the end of the handler produces. The trigger is one
  transition that consumes the armed token, the active token of S and its trigger token (as in TRANS-017), produces the
  active token again, and puts a token on the edge that leaves the start node of the block; it is also the entry of the
  block of the handler, which sets up that block's active place, armed tokens and timers as the entry of a sub-process
  does. The *end* of a scope S is what happens after its ordinary end or its cancel: for a sub-process, a token on its
  outgoing edge; for an event sub-process, the end of its handler as described here. An interrupting handler (the
  default, and the only kind for an error) resets the place set of S except the places of the block of the handler and
  the active place, so that the rest of S ends before the handler runs; its end consumes the active token of S, settles
  the node of S and ends S. A non-interrupting handler (`nonint`, for timer and message) resets nothing and runs next to
  S, at most once per run of S (TRANS-019); its end produces the done token. Every ordinary end of S settles its
  handlers: it resets the armed place of each interrupting handler and withdraws its timer place, and it consumes, for
  each non-interrupting handler, either its armed token (the handler never started; the end withdraws its timer place)
  or its done token, so that S ends only when every handler that started has ended. A scope with k non-interrupting
  handlers thus has an ordinary end for each of the 2^k combinations, or an equivalent chain. A cancel of S (a boundary
  event of its node, terminate, an error) resets the places of its handlers along with the rest of its place set.
- **TRANS-023** No reset names a message place, so no scope cancel touches one. A message that waits in its place stays
  for a later catch, inside the cancelled scope or outside it. A message that arrives after the cancel is accepted if
  its place is free (EXEC-006) and waits there; it never keeps the instance from completing (FIRE-008). A message
  boundary event and the message start of an event sub-process consume the token of the message place of their name, as
  a catch does (TRANS-013), while their host or scope is alive; a message that arrived before the host started triggers
  them as soon as it is alive.

## Messages between instances

A message is sent from one process instance to another that a *correlation key* picks: the receiver is a process, named
in the model of the sender, and a key value that identifies one instance of it (LANG-016, LANG-017). The sender does not
wait; the engine delivers the message in order per stream and tells the sender nothing (CONC-006, CONC-007).

- **TRANS-007** A message is sent by a `throw` event, by a `send` task with a message, or by a message end node. The
  three differ only in what the token does afterwards. Each is one transition (an end node one per incoming edge, as
  in TRANS-008) that consumes the token of the incoming edge, produces the token on the outgoing edge (an end node
  produces none) and carries one message request (NET-012). The description names for the request the target process
  (`to`), the key variable (`key`), the message name, the input variables (`in`), and the attempt limit and the retry
  delay, which the compiler takes from the attributes, else from its defaults of 5 attempts and PT10S (LANG-017). The
  firing creates the message entry (STORE-015) with the key value and the values read after the writes of the firing
  (FIRE-010); a variable of `key` or `in` that is unset makes the data function fail, and the firing does not take
  place (DATA-003). Sending takes no time and waits for nothing: the token goes on at once, and the model learns
  nothing about the message, whether it arrived or not. Only the completion of the instance waits until the entry is
  closed (FIRE-008). A message that has been sent is not recalled by a cancel (TRANS-005, FIRE-012). A reply is a
  message the other way round, which the first instance awaits with a catch, or with an event-based gateway that also
  has a timer (TRANS-014).

- **TRANS-024** A `start` node with a message trigger is the message start of its process. It is the ordinary start
  node (TRANS-008): the initial marking is the same and the node has no transition of its own. The trigger adds a way
  to start the process: a message from another instance to this process with the name of the start, whose key picks no
  instance, creates one (STORE-016) from the newest version of the process, if that has this message start, with the
  values of the message written into the variables of the `out` list of the start (DATA-007) and its key as the value
  of the correlation variable (EXEC-008). A message from outside is addressed to an instance and creates none; the
  outside way to start a process is the start with data (TRANS-002), which names the key too. A process with a message
  start declares a correlation variable (LANG-018). A key value is used once, and a second message with this name and
  a key that is used already finds the instance: if it has the id of the first message, it is a duplicate and is
  delivered; any other is rejected as undeliverable with the reason `key_used` (STORE-016), also after the instance
  has completed. The name of a message start is no name of a catch of the same process (LANG-018), so the start has no
  message place. A process that other processes call (TRANS-016) keeps its message start and its correlation variable
  for starts of its own; inside a call the trigger is ignored and the correlation variable is an ordinary variable
  under the name of the call node.

Names of messages that a called process sends (`message "name"` at a throw, send or end node) are those of the receiver
and stay as they are; names that a called process receives are named under its call node (TRANS-016).

## Later constructs

Constructs of later milestones (inclusive gateway, multi-instance with the `list` type, partial join) are rejected by
the compiler for now (LANG-011). The following applies when they arrive.

- **TRANS-004** An inclusive join is translated only in acyclic blocks, by dead-path elimination. Otherwise translation
  fails with a compile error.
