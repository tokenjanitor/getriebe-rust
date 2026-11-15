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
  (TRANS-014) and the edge from a parallel multi-instance node to the partial join that follows it, whose places are
  the counters of the join (TRANS-031). A process and every block have exactly one start node, which no edge enters; the initial marking holds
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
  with the busy token. The task then waits for ever: the instance does not complete unless an interrupting boundary
  event at the task (TRANS-017) or the cancel of an enclosing scope (TRANS-005) takes both tokens, and while the token
  lies there the engine reports the instance as stuck on a failed effect.
- **TRANS-003** An exclusive split is one transition per outgoing edge, all consuming the token of the incoming edge.
  The transition of the `i`-th conditional edge in file order has the guard "condition `i` holds and no earlier
  condition holds"; the default edge has the guard "no condition holds". So the conditions are evaluated in order
  when the split fires, and the default applies if none matches. If none matches and there is no default, no
  transition is enabled, the token stays and the instance does not end silently: it stays incomplete. An exclusive
  merge is one transition per incoming edge, each moving the token to the outgoing edge.
- **TRANS-011** A parallel split is one transition that consumes the token of the incoming edge and produces one token
  on every outgoing edge. A parallel join is one transition that consumes one token of every incoming edge and
  produces a token on the outgoing edge. A join with `wait` smaller than its number of branches is a partial join
  (TRANS-031).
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
LANG-012 and LANG-013 reject a host that could hold two.

- **TRANS-005** A scope is the block of an embedded sub-process, of an event sub-process or of the called process of a
  call activity (TRANS-015, TRANS-016, TRANS-022), or the process itself. The *place set* of a scope holds every place
  that the translation creates for the nodes and edges inside its block: edge, busy, result, failure, timer, waiting
  (TRANS-013), gateway, exit, active, armed and done places, the places of copies, counters, gates and skip edges
  (TRANS-025 to TRANS-031), with those of nested scopes, with the inbox places among them, and with the scope's own
  active place. It holds no message place (TRANS-023), no place of an edge that enters or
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
  stays where it is (a message in its place, TRANS-023). The branch of a non-interrupting boundary event runs next to
  the rest of the process to end nodes of its own, and nothing waits for it but the completion of the instance; it
  exists only at the top level of a process that no call activity calls (LANG-013).
- **TRANS-020** A terminate end node is one transition per incoming edge. It consumes the token of its incoming edge and
  cancels the nearest enclosing scope (TRANS-005): it resets the place set of that scope, and the scope then ends as
  through an ordinary end, that is, the transition settles the node of the scope and produces a token on its outgoing
  edge. In an event sub-process it ends the handler as the end of the handler does (TRANS-022). In a called process it
  ends the scope of the call activity and, like a cancel, copies no `out` variables (TRANS-018). At the top level of a
  process the scope is the whole process: the transition resets every place of the process except the message places and
  produces nothing, and the instance completes (FIRE-008), since the reset closes the open requests. Terminate recalls
  nothing that has left the instance: an effect that runs is not stopped (FIRE-012).
- **TRANS-006** An error is thrown by an error end node (`end … error "code"`), which names a code (LANG-015). Its
  catcher is resolved statically, by walking outward from the node through *levels*, innermost first: the event
  sub-processes of the scope that holds the node (one level), then the boundary events of the node of that scope, if it
  has one (the next level), then the event sub-processes of the next scope, and so on up to the process that throws the
  error. The walk does not go on from a called process to the boundary events of its call activity: every process of a
  bundle is also translated on its own (TRANS-002), where nothing would catch the error, so an error never leaves the
  process that throws it. At a level the catcher is the error catcher with exactly the thrown code; if there is none,
  the catch-all of that level, an error catcher without code. The first level that has a catcher decides, and
  translation fails if no level has one (`E-ERROR-NOCATCH`). When the walk leaves the block of an event sub-process, it
  skips the event sub-processes of the scope that holds it (those are siblings of the handler), and goes on with the
  boundary events of the node of that scope, if it has one, and then with the enclosing scope. The error end node is one
  transition per incoming edge. Each consumes the token of its edge and acts as the trigger of its catcher: for a
  boundary event it cancels the scope of the host (TRANS-018), for an event sub-process it behaves as its trigger does
  (TRANS-022), and in both cases it produces the first token of the catcher.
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

## Multi-instance, partial join and inclusive gateway

The three constructs share one idea: a count in a place. Each branch puts one token into a counter place, and one
transition with a weighted arc (NET-001) consumes the right number of them at once, so the net core needs nothing new;
the schemes are ordinary transitions with guards and data functions (EXEC-003). Where a branch does not run, an *empty
token* takes its place, so that a join sees one arrival from every branch (*dead-path elimination*). A *block* is a
split *S* of kind `and` or `or`, a join *J* and the branches between them: every outgoing edge of *S* starts a branch
that ends at an incoming edge of *J*, so that *J* has as many incoming edges as *S* has outgoing edges (the *width* of
the block), every node on a path from *S* to *J* lies in exactly one branch, and no edge enters or leaves a branch from
outside. The places of these schemes belong to the place set of the enclosing scope (TRANS-005), so that a scope
cancel leaves no counter or gate token behind. The constructs are not in the model check's way: it explores their
transitions like any other (SOUND-002), with the capacities of TRANS-032 as its bound (SOUND-006).

- **TRANS-004** An inclusive split and join are translated as a block, by dead-path elimination (TRANS-025 to
  TRANS-027), and only if the block lies on no cycle and meets the rules of LANG-021; otherwise translation fails
  (`E-OR-CYCLE`, `E-OR-WIDE`, `E-OR-BLOCK`). The join is local: it waits for one arrival from each branch of its own
  split, real or empty, and for nothing that comes from elsewhere. The exact, non-local join that waits for every token
  that can still arrive is not part of the translation (ADR 0002).
- **TRANS-025** An inclusive split is one transition for every set of its conditional edges that can hold together,
  and one for the default edge, if it has one. Each consumes the real token of the incoming edge. The transition for a
  non-empty set *C* has the guard "the conditions of the edges in *C* hold and those
  of the other conditional edges do not"; the transition of the default edge has the guard "no condition holds". It
  produces a real token on every edge of *C* (on the default edge alone, for the default) and an empty token on every
  other outgoing edge. So all conditions are evaluated in one firing on the same data (DATA-005), exactly one
  transition is enabled, and no transition has an effect of its own. Conditions that read only control data are
  evaluated for every combination of values as LANG-005 does, and a set that no combination satisfies gets no
  transition (TRANS-033); above the 4096 combinations of LANG-005, every set gets one. A split with *n* conditional
  edges has at most 2^*n* − 1 transitions for sets plus the default. A split in a branch of another inclusive block
  has one more transition, the *empty case*: it consumes the empty token of its incoming edge (TRANS-026), has no guard
  and produces an empty token on every outgoing skip edge.
- **TRANS-026** Every edge that lies in a branch of an inclusive block that can be left empty, at any depth and also
  inside an `and` block in the branch, has a twin place, its *skip edge* (`a->b.skip`), which holds the empty token of
  the edge; a branch that has no node is one edge from *S* to *J*. A branch can be left empty if a transition of its
  split (TRANS-025) produces an empty token on its first edge; a branch that the split takes in every case has no skip
  edges (TRANS-033). Every node in a branch with skip edges has, for each incoming edge, a *skip transition*: it
  consumes the empty token of the incoming edge and produces an empty token on every outgoing edge of the node. For a
  task that is one place to the next; for an `and` split one empty token on each branch; for an `and` join the
  transition consumes the empty tokens of all incoming edges; for a nested inclusive split the empty case of
  TRANS-025, and for a nested inclusive join the empty case of TRANS-027. A skip transition has no guard, no data
  function and no request: nothing is written, requested or run. A branch that was not chosen is thus emptied node by
  node and still gives the join its arrival. An `and` block in a branch is entirely real or entirely empty.
- **TRANS-027** An inclusive join of width *b* has two counter places, `real` and `skip`, and an arrival transition
  for every incoming edge and each of its two kinds of token, which consumes the token of the edge, or of its skip
  edge, and produces a token in `real`, or in `skip`; an edge without a skip edge (TRANS-026) has only the first, and
  a join none of whose edges has one has no `skip` counter. For every number *a* of real arrivals that the split can
  produce (from 1 to *b*, and at most *b* − 1 if the split has a default edge, since the default is taken alone) a
  transition consumes *a* tokens of `real` and *b* − *a* of `skip` with weighted arcs and produces a real token on the
  outgoing edge. If the block lies in a branch of another inclusive block, one more transition consumes *b* tokens of
  `skip` and produces an empty token on the outgoing skip edge. Since the *b* arrivals fix *a*, exactly one of these
  transitions is enabled once every branch has arrived, and none before. Afterwards both counters are empty again, and
  they never hold more than their capacity (TRANS-032).
- **TRANS-028** A node *m* with `multi=parallel` (LANG-019) is translated into a *split*, *K* copies of its body and a
  *join*, with *K* at most 16 (`E-MULTI-SIZE`; the limit keeps the net and the state space of the model check in bounds,
  and is a constant of the translation). Copy *k* is the scheme of the body (TRANS-009 for a task, TRANS-016 for a call
  activity, TRANS-015 for a sub-process) with all its places, transitions and variables named under `m.k.` (for example
  `m.2.busy`, TRANS-001, DATA-008). The call activity of a copy is named `m.k`, so the variables of the called process
  are the variables of the copy: its `out` variables need no copy back, and `index` and `count`, which the call may pass
  as `in`, are `m.k.index` and `m.count` (DATA-008). The incoming edge of a copy is a place `m.k.in` and its outgoing
  edge a place `m.k.out`, and every copy has the origin of the node, except that the nodes in the block of a sub-process
  body keep their own, as in TRANS-015. The split is one transition per incoming edge: it consumes the incoming token,
  produces a token in every `m.k.in`, writes `m.count` and unsets the variables of all copies (DATA-008). The entry of
  copy *k* (the start transition of a task, the entry transition of a call activity or sub-process) writes `m.k.index`
  (DATA-008). The effect request of a task copy has the handler, attempt limit and lease of the node and gives the
  handler its inputs and results under the aliases of DATA-009. With a count that is a number all *K* copies run,
  without guards. The join is one transition that consumes a token of every `m.k.out` and produces a token on the
  outgoing edge of the node; if a partial join follows, there is no such transition and the copies deliver to the join
  instead (TRANS-031).
- **TRANS-029** A node with `multi=sequential` is a chain of *K* copies of the body, named as in TRANS-028: the outgoing
  edge `m.k.out` of copy *k* is the incoming edge of copy *k* + 1, and the outgoing edge of copy *K* is the outgoing
  edge of the node. The node has an entry transition per incoming edge that consumes the incoming token, produces a
  token in `m.1.in`, writes `m.count` and unsets the variables of all copies. The entry of copy *k* writes `m.k.index`.
  There is no join and no counter: a copy starts when the one before it has ended, so a sequential multi-instance
  holds one token at a time.
- **TRANS-030** A node whose `count` names a variable *v* with the range `lo..K` (LANG-019) is built as TRANS-028 or
  TRANS-029 say, with *K* copies, and decides when it starts how many of them run. Its split or entry transition
  copies *v* into `m.count` (DATA-008); that copy never changes, so every copy decides on the same *n* even if *v* is
  written meanwhile. Copies 1 to *lo* run in any case. For *k* > *lo*, every transition that starts copy *k* has the
  guard `m.count >= k`, and a transition `m.k.skip` with the guard `m.count < k` consumes `m.k.in` and produces
  what the end of the copy would produce: a token in `m.k.out`, or, in a parallel node followed by a partial join, a
  token in the `skip` counter of the join (TRANS-031). The variables of a skipped copy stay unset. The join of a
  parallel node thus gets one arrival from each of the *K* copies, *n* real ones and *K* − *n* skipped ones, and for
  *n* = 0 (possible if *lo* = 0) it fires at once. A copy with *k* ≤ *lo* has no guard and no skip transition
  (TRANS-033).
- **TRANS-031** A partial join *q* with `wait=w` (LANG-020) of width *m* has the places `q.gate` (capacity 1), `q.real`
  (*m*), `q.late` (*m* − *w*) and, if copies can be skipped, `q.skip` (*m* − *lo*). The transition that opens the block,
  the split of the `and` block or of the multi-instance node, puts a token in `q.gate`. Each branch puts one token in
  `q.real` when it ends: for a branch of an `and` block, an arrival transition per incoming edge of the join, which
  consumes the token of the edge; for a copy of a multi-instance node, the last transition of the copy (the completion
  of the task, the exit of the call activity, an end of the sub-process), which produces it there instead of in
  `m.k.out`. A skipped copy puts its token in `q.skip` (TRANS-030). The join *q* consumes the gate token and *w* tokens
  of `q.real` with one weighted arc and produces a token on the outgoing edge and *m* − *w* tokens in `q.late`: it
  fires once *w* branches have arrived, and the gate token makes it fire once, however many tokens arrive afterwards.
  Every later arrival is consumed without effect, with one `late` token: a transition `q.drop.real` consumes a token
  of `q.real` and one of `q.late`, and `q.drop.skip` one of `q.skip` and one of `q.late`. `q.late` is empty until the
  join has fired, so no arrival is consumed before. After exactly *m* arrivals every counter is empty and no token
  remains. A later branch is not cancelled: it runs on, writes its results, and the instance completes only after its
  token has been consumed. A join with `wait` equal to *m* is a parallel join (TRANS-011) without any of these places.
- **TRANS-032** The translation gives every place a capacity (EXEC-010). It is 1 for every place of the other schemes
  and for the gate, copy and skip-edge places of these. The counters of an inclusive join have the most that the
  scheme can put there: `real` the largest number of real arrivals that the split can produce (TRANS-027), and `skip`
  one less than the width *b* of the block (at least one arrival is real), or *b* if its split has an empty case
  (TRANS-025), where all of them can be empty. The counters of a partial join of width *m* have *m* for `real`, *m* −
  *lo* for `skip` (only with copies that can be skipped; *lo* is the lower bound of the count, or 0 if it is negative,
  LANG-019) and *m* − *w* for `late`.
- **TRANS-033** The translation produces no transition that is dead by its own construction: no guard and no skip
  transition for a copy with *k* ≤ *lo*, no `skip` counter and no skip transition where no copy can be skipped, no
  `late` counter and no `q.drop` transitions for *w* = *m*, no transition of an inclusive split for a set of edges that
  no combination of control values allows (TRANS-025), none of an inclusive join for a number of arrivals the split
  cannot produce (TRANS-027), no skip edge and no skip transition in a branch that its split takes in every case
  (TRANS-026), and no empty case of a split or join outside a branch. What the model check reports as dead
  (`W-SOUND-DEAD`) in a model that uses these constructs is therefore dead because of the model, with one exception: the
  copies of a multi-instance node with a count from a variable have the same body, and copy *k* runs only with `count`
  at least *k* (TRANS-030), so a gateway in the body whose condition reads `count` can have a transition that never
  fires in some copies and does in others; the translation does not specialize the body per copy.

`over` and `item`, the multi-instance over a list, are rejected by the compiler for now (LANG-011).
