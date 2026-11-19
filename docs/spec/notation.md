# Notation

Process models are written in a small text notation. It is line based: one node per line, edges as arrows,
sub-processes as indented blocks. Files end in `.getriebe`, are UTF-8, and describe one process each. The parser turns a
file into a process graph (LANG-010); every check and the translation work on the graph.

## Syntax

```
process order_approval                     // first line: the process id

data total: int                            // data declarations
data approved: bool control                // 'control': finite domain, known exactly to the verifier
effects attempts=3 lease=PT1M              // defaults for the effects of this process

user    check  "Check order" [in=total out=approved]   // kind id "label" [attributes]
xor     decide "Approved?"

s -> check -> decide                       // edges: chains allowed
decide -[approved]-> book                  // conditional edge
decide ==> reject                          // default edge
```

- **Nodes.** `kind id ["label"] [key=value ...]`. Ids are `snake_case` and unique in the process (sub-process blocks
  have their own scope for start and end nodes, but ids stay unique per file). Kinds: tasks `user`, `service`,
  `script`, `send`, `receive`, `manual`, `rule`; gateways `xor`, `and`, `or`, `eventgw`; `start`, `end`,
  `subprocess`, `call`; events `catch`, `throw`, `boundary`.
- **Tasks.** Every task except `receive` is carried out by a handler outside the engine (TRANS-009). Attributes:
  `handler=name` (default: the node id), `in=a,b` (input variables), `out=c,d` (result variables), `attempts=n` and
  `lease=duration`. A `receive` task waits for a message like `catch … message` and takes `out=` only. A `send` task
  with a message (`send id message "name" [to=… key=…]`) sends a message to another instance and is carried out by no
  handler (TRANS-007); without a message it is a task like the others.
- **Gateways.** One node per gateway. Split or join follows from the edges, as in BPMN. A gateway with several
  incoming and several outgoing edges is rejected.
- **Edges.** `a -> b`, `a -[expr]-> b`, `a ==> b` (default). Edges are evaluated in file order. Conditions and
  defaults belong to the outgoing edges of an `xor` (or `or`) gateway; at a split, every edge has a condition except
  at most one default. A split with conditional edges needs a default edge unless the conditions are exhaustive over
  control data. At an `xor` the first condition that holds decides; at an `or` every condition that holds does
  (TRANS-025).
- **Sub-processes.** `subprocess id "label"` followed by an indented block with its own `start` and `end`. Edges must
  not cross the block boundary. The block is the scope for scope cancel, event sub-processes and error catching
  (TRANS-005). An event sub-process is written `subprocess id event` inside the block of the sub-process it handles; its
  `start` node names its trigger (`start s timer "PT1H"`, `start s message "stop"`, `start s error "code"`) and `nonint`
  on it makes it non-interrupting.
- **Events.** `catch id timer "PT7D"`, `catch id message "payment" [out=amount]`, `receive id "label" message
  "payment" [out=amount]`, `throw id message "invoice" [to=billing key=order_id in=total]`; `start s message "order"
  [out=total]`; `end e terminate`, `end e error "code"`, `end e message "name" [to=… key=…]`; `boundary id timer
  "PT30M" on host_id [nonint]` (interrupting unless `nonint`), whose outgoing edge is a normal edge; the other
  triggers are `boundary id message "stop" on host_id [out=a]` and `boundary id error "code" on host_id`, and an
  `error` without a text catches every error thrown inside its host and every failure of a task in it (TRANS-006,
  TRANS-021); at a call activity, where no error comes out, only failures. The outgoing edges of
  an `eventgw` must lead to `catch` nodes or `receive` tasks, which have no other incoming edge. A message that goes
  to another instance (`throw`, `send` or `end` with a message) names the receiving process with `to`, the variable
  that holds the key of the receiving instance with `key`, and the variables it carries with `in` (LANG-017). A
  `start` with a message at the top level of a process is its message start (LANG-018).
- **Durations.** A subset of ISO 8601: `PnW`, or `PnDTnHnMnS` with any of the parts left out, in whole numbers (for
  example `P7D`, `PT30M`, `P1DT12H`). Years and months are not allowed, since their length depends on the calendar.
  A duration is at most 2^63 - 1 milliseconds, the range of the store.
- **Loops and multi-instance.** `[loop while=(expr)]` (compiled to a cycle, TRANS-012; explicit cycles through an
  `xor` remain allowed). `[multi=parallel count=3]`, `[multi=sequential count=3]` and `[multi=parallel count=reviewers]`
  run a task, a call activity or a sub-process once per copy; `count` is a whole number or a `control` variable with a
  range (LANG-019). Inside the node `index` is the number of the copy, from 1, and `count` the number of copies that
  run; from outside they are `node.k.index` and `node.count`, and the results of copy `k` are `node.k.name`
  (DATA-008). `[multi=parallel over=collection]` and `item` are not supported yet. An expression as an attribute value
  is written in parentheses.
- **Partial join.** `and approvals "2 of 3" [wait=2]` fires when `wait` branches have arrived. The later ones are
  not cancelled; they run on, and their tokens are consumed so that the instance can complete (TRANS-031). The join
  closes the block of an `and` split, or follows a parallel multi-instance node, whose copies are its branches
  (LANG-020).
- **Inclusive gateway.** `or` splits and joins like `xor`, but a split takes every edge whose condition holds, and the
  join waits for the branches the split took. Only in an acyclic block (LANG-021).
- **Call activity.** `call id "label" [process=other_id in=a,b out=c]`. Data is mapped explicitly: each `in` variable
  is copied into the variable of the same name of the called process, each `out` variable back; both must be declared
  on both sides with the same type. The called process is in the same deployment. A cycle of calls is an error. An
  embedded sub-process sees the data of its parent directly.
- **Data.** `data name: type` at the top level of the process; sub-process blocks see the data of their process. One
  variable of type `text` or `int` can be marked `correlation`: its value picks the instance of the process for messages
  from other instances (LANG-016), as in `data order_id: text correlation`.
- **Expressions.** Small, pure and total (DATA-006): comparisons, `and`, `or`, `not`, literals (bool, number, text,
  enum values); no arithmetic, calls or loops. Types: `bool`, `int` (optionally `int[lo..hi]`), `text`, `bytes`,
  `enum(a, b, c)`, `list(type)`. Enum values are written as names, not as texts: a name that is not a declared
  variable is a value of the enum it is compared with. `true`, `false`, `and`, `or` and `not` cannot name a variable.
  Variables marked `control` have a finite domain and are known exactly to the verifier; conditions over other data
  are treated as a free choice. A name may have dotted parts for the variables of copies (`review.2.approved`,
  `review.count`, DATA-008).
- **Deployment unit.** A set of `.getriebe` files compiled together, versioned as a whole (TRANS-002).

## Grammar

The notation is read line by line. A `//` outside a text starts a comment that runs to the end of the line; empty
lines and comments are ignored. Lines are indented with spaces. The lines after a `subprocess` line that are indented
deeper, all by the same amount, form its block; the block ends at the first line indented less. Only expressions are
nested within a line. A line whose first word is followed by an edge operator is an edge line; any other line starts
with a keyword.

```
file         <- process_line (data_line / effects_line / node_line / edge_line)*
process_line <- "process" id
data_line    <- "data" id ":" type ("control" / "correlation")?  // top level only
effects_line <- "effects" attr*                               // top level only
node_line    <- kind id text? event? ("on" id)? "event"? ("[" attr* "]")?
edge_line    <- id (edge_op id)+
edge_op      <- "->" / "-[" expr "]->" / "==>"
kind         <- "user" / "service" / "script" / "send" / "receive" / "manual" / "rule" / "xor" / "and" / "or"
              / "eventgw" / "start" / "end" / "subprocess" / "call" / "catch" / "throw" / "boundary"
event        <- "timer" text / "message" text / "error" text? / "terminate"
type         <- "bool" / "int" ("[" integer ".." integer "]")? / "text" / "bytes"
              / "enum" "(" id ("," id)* ")" / "list" "(" type ")"
attr         <- id ("=" value)?                               // no space around "="
value        <- "(" expr ")" / word ("," word)*                // spaces may follow a ","
expr         <- conj ("or" conj)*
conj         <- neg ("and" neg)*
neg          <- "not" neg / cmp
cmp          <- atom (("=" / "!=" / "<=" / "<" / ">=" / ">") atom)?
atom         <- "true" / "false" / integer / text / name / "(" expr ")"
name         <- id ("." (id / [0-9]+))*                      // dotted: the variables of copies (DATA-008)
id           <- [a-z_] [a-z0-9_]*
integer      <- "-"? [0-9]+
text         <- '"' [^"]* '"'                                 // no escapes
word         <- [^ ,\[\]()="]+
```

`event` after the label or id is the trigger of the node; the word `event` at the end marks an event sub-process and
follows only `subprocess`. The grammar says what is read; which kinds take which event and which attributes is checked
on the process graph (`E-ATTR`, `E-NOT-YET`):

| Attribute | Value | Allowed on |
|---|---|---|
| `handler` | a name of letters, digits, `_`, `.` and `-` | handler tasks: tasks except `receive` and `send … message` |
| `in` | variables | handler tasks, `call`, `throw`, `send … message`, `end … message` |
| `out` | variables | tasks except `send … message`, `call`, `catch … message`, `start … message`, `boundary … message` |
| `attempts` | a whole number of at least 1 | handler tasks, `effects`, `throw`, `send … message`, `end … message` |
| `lease` | a duration | handler tasks, `effects` |
| `to` | a process id (required) | `throw`, `send … message`, `end … message` |
| `key` | a variable (required) | `throw`, `send … message`, `end … message` |
| `retry` | a duration | `throw`, `send … message`, `end … message` |
| `loop`, `while` | no value, a condition; only together | tasks except `send … message`, `call`, `subprocess`; not with `multi` |
| `process` | a process id (required) | `call` |
| `multi`, `count` | `parallel` or `sequential`; a whole number of at least 1 (`E-MULTI-SIZE` above 16), or a variable; only together | handler tasks, `call`, `subprocess` (LANG-019) |
| `over` | a variable | none yet (`E-NOT-YET`) |
| `wait` | a whole number of at least 1 | `and` (LANG-020) |
| `nonint` | no value | `boundary` and `start` of an event sub-process, with a `timer` or `message` |

## Requirements

- **LANG-001** The notation compiles to the same internal process graph as the BPMN 2.0 XML reader, so the two formats
  can be cross-checked on reference examples.
- **LANG-002** Conditions are expressions in a small, pure and total language over declared data (DATA-006), type
  checked at compile time. Variables marked `control` have a finite domain and are known exactly to the verifier.
- **LANG-003** Diagrams in the documentation are generated from the example files (Mermaid first).
- **LANG-004** A gateway with several incoming and several outgoing edges is rejected.
- **LANG-005** A split with conditional edges has a default edge, unless its conditions are exhaustive over control
  data. The compiler decides exhaustiveness by trying every combination of values of the control variables the
  conditions read; above 4096 combinations it requires a default edge. This holds for an `or` split as for an `xor`
  split, and the same enumeration tells the translation which sets of edges of an `or` split can occur (TRANS-025).
- **LANG-006** Edges do not cross a sub-process boundary.
- **LANG-007** Every compiler diagnostic has a stable code, the file and line, a plain sentence and a hint.
- **LANG-008** A cycle of call activities is rejected.
- **LANG-009** Every effect request gets its attempt limit and lease duration from the attributes of its task, else from
  the `effects` declaration of its process, else from the defaults of the compiler: 3 attempts and a lease of one
  minute. The compiler writes the values into every request; a change of the defaults affects only later deployments.
  The engine rejects a deployment with a lease that is not longer than its margin of CONC-010.
- **LANG-010** The parser produces a process graph that does not depend on the syntax: nodes with their kind, id,
  label, attributes and source position, edges with their condition, the blocks of sub-processes, and the declared
  data. Checks, translation and diagrams use only the graph, so another input format needs only a reader that
  produces it.
- **LANG-011** The parser reads the whole grammar. A construct that the compiler does not translate yet is rejected
  with the code `E-NOT-YET`, which names the construct.
- **LANG-012** Independently of the model check, which a caller may skip, the compiler approximates on the graph that
  tokens do not multiply where the translation needs one token (TRANS-014, TRANS-015, TRANS-017 to TRANS-019). A node
  with several outgoing edges that is not an `xor`, `or` or event-based gateway (an `and` split, a start node, a task,
  any other node) produces a token on each of them and opens parallel branches. Every path from such a node to an end
  node of a sub-process block or a called process passes through an `and` join, and no path from it reaches an
  event-based gateway, a node with a boundary event, or a sub-process or call activity that contains one of these or an
  event sub-process, without passing an `and` join first. The paths of a node with boundary events go on along their
  edges. The branch of a non-interrupting boundary event must not be joined: it follows LANG-013. Further: a process and
  every block have exactly one start node, every node except an end node and an event sub-process has an outgoing edge,
  a start node and a boundary event have no incoming edge and an end node no outgoing edge, every node except a start
  node, a boundary event and an event sub-process has an incoming edge, and a node with `loop` or `multi` has exactly
  one outgoing edge. A multi-instance node counts as one token in and one token out: its copies join inside it, or at
  the partial join that follows (LANG-019, LANG-020).
- **LANG-013** A `boundary` node is attached with `on` to a host in the same block: a task other than a `receive` task
  and a `send` task with a message, a sub-process that is not an event sub-process, or a call activity, none of them
  with `multi` (`E-BOUNDARY-HOST` otherwise). It names one trigger, `timer`, `message` or `error`. `nonint` makes it
  non-interrupting, which an `error` trigger cannot be (`E-ATTR`). An `error` trigger with a code is rejected at a task
  and at a call activity (`E-ATTR`), since neither raises an error with a code: a task reports a failure (TRANS-021),
  and an error does not leave a called process (TRANS-006). A host may have several boundary events. A non-interrupting
  boundary event stands at the top level of a process that no call activity calls; in the block of a sub-process or of
  an event sub-process and in a called process it is not translated yet (`E-NOT-YET`), since the end of the block would
  have to wait for its branch. Its *branch*, the nodes that its outgoing edges lead to, runs next to the rest of the
  process to end nodes of its own: no node of the branch is reached from the start node of the process other than
  through the event, and the host lies on no cycle (as LANG-020 defines it, also through the edges of its boundary
  events) and has no `loop` (`E-NONINT-BRANCH` otherwise). So the branch carries one token at most, and nothing waits
  for it but the completion of the instance (TRANS-019). A join behind the event would wait for ever when the event does
  not fire.
- **LANG-014** An event sub-process (`subprocess id event`) stands in the block of a sub-process or of another event
  sub-process and has no incoming and no outgoing edge (`E-EVENTSUB-EDGE`). Its start node names `timer`, `message` or
  `error` as its trigger; `nonint` is allowed for `timer` and `message`, not for `error` (`E-ATTR`). At the top level of
  a process, also of one that other processes call, an event sub-process is not translated yet and is rejected with
  `E-NOT-YET`.
- **LANG-015** An `end` node with `error` names the code of its error (`E-ATTR` otherwise) and needs a catcher that the
  walk of TRANS-006 finds inside its own process (`E-ERROR-NOCATCH`). If two catchers of one level of that walk have the
  same code, or two have none, the catcher is ambiguous (`E-ERROR-AMBIGUOUS`). A code is a text, compared exactly.

- **LANG-016** A variable declared `data name: type correlation` is the *correlation variable* of its process: its
  value, the correlation key, picks one instance of the process for messages from other instances (TRANS-007). A
  process has at most one (`E-CORR-MANY`). Its type is `text` or `int` and it is not `control` (`E-CORR-TYPE`). It is
  set when the instance is created, by the start data or by the key of a message start (STORE-014), and written never
  after: no `out` list of any node names it (`E-CORR-WRITE`). Reading it is allowed everywhere, and a call may copy a
  value into the correlation variable of the called process with `in`, which is the start of that process (TRANS-016).
  A text key is at most 1 KiB (DATA-002 and the limit of the process version apply on top).
- **LANG-017** A `throw`, an `end` and a `send` node with a message carry `to` (the id of a process of the same
  deployment) and `key` (a variable of the sending process; `E-ATTR` if one is missing, `E-DATA-UNKNOWN` if it is not
  declared, `E-MSG-KEY` if its type is not `text` or `int`), and may carry `in` (the variables the message carries),
  `attempts` and `retry` (the attempt limit, and the delay for the case that no instance has the key yet, STORE-016;
  defaults 5 and PT10S; the `effects` declaration does not apply to them). `send` without a message is a handler task;
  with a message it takes none of `handler`, `out`, `lease`, `loop`, `multi`, `over` and `count` (`E-ATTR`). Since the
  whole deployment is known, the compiler checks: the target process exists and receives a message of that name, as
  its message start or at a catch, a receive task, a message boundary event or the message start of an event
  sub-process (`E-MSG-TARGET`); it declares a correlation variable of the type of `key` (`E-MSG-KEY`); and every
  variable of `in` is declared in the target with the same type and is written by the message there, that is, named in
  the `out` lists of the nodes of that name (`E-MSG-DATA`). A variable of that `out` list that `in` leaves out keeps
  its value. The names a called process sends are those of the receiver; the names it receives follow TRANS-016: in the
  calling process they are named under the id of the call node (`c.reminder`), and so are the variables their messages
  write (`c.amount`). No `in` list can name such a variable, so a message to a name of a called process carries no
  values (`E-MSG-DATA` otherwise). Inside a call the message start of the called process receives nothing (TRANS-024).
- **LANG-018** A `start` node at the top level of a process with a message trigger is its message start: one per
  process (LANG-012), with `out` naming the variables that the message writes, and not the correlation variable, which
  the key of the message sets (`E-CORR-WRITE`). A process with a message start declares a correlation variable
  (`E-CORR-MISSING`), and no other node of the process receives the name of the start (`E-ATTR`): no catch, receive
  task, message boundary event or message start of an event sub-process, and no such node of a called process under
  the name of TRANS-016. In the block of an event sub-process a start with a message is the trigger of the handler
  (LANG-014), not a message start.

- **LANG-019** A node with `multi` (`parallel` or `sequential`) and `count` runs its body once per copy. The body is a
  handler task, a call activity or an embedded sub-process (`E-ATTR` for any other kind, for `multi` without `count` or
  `count` without `multi`, and for `loop` on the same node). A block or called process that is a body does not wait for
  a message (message catch, `receive` task, message boundary event, message start of an event sub-process): the copies
  would share the message place (`E-NOT-YET`). `count` is a whole number of at least 1, or the name of a variable of
  type `int` with a range that is marked `control` (`E-MULTI-UNBOUNDED` for another variable, `E-DATA-UNKNOWN` if it is
  not declared); inside the body of another multi-instance node, also in a called process that is the body, it is not
  `index` or `count` of the copy around it (`E-MULTI-UNBOUNDED`). *K*, the number of copies the translation builds, is
  the number, or the upper bound of the range; it is at least 1 and at most 16 (`E-MULTI-SIZE`, a limit of the
  translation, TRANS-028). *n*, the number of copies that run, is the number, or the value of the variable when the node
  starts; it lies between the lower bound *lo* of the range, taken as 0 if it is negative, and *K* (for a number, *lo* =
  *n* = *K*). If the variable is unset when the node starts, `m.count` is unset and the guards of the copies above *lo*
  cannot be evaluated (DATA-005): copies 1 to *lo* run, but the others neither start nor are skipped, so the instance
  never completes, which the model check shows (SOUND-004); the start data should set it, and a model check that assumes
  they do names the variable in its configuration. The node has exactly one outgoing edge (`E-LOOP-OUT`, LANG-012) and
  is no host of a boundary event (`E-BOUNDARY-HOST`). Inside the body, `index` is the number of the copy, from 1, and
  `count` is *n*; both are implicit, hide a declared variable of the same name there and are not written (`E-ATTR` for
  an `out` that names them, also in a called process that is the body, and for two names of one variable of the copy in
  the `in` and `out` of a task, such as `count` and `m.count`, DATA-009). A called process that is the body shares them
  with the copy, and a call in the body gets them as `in` (DATA-008): the called process declares those it gets, and a
  body all it declares of the two, as an `int` whose range holds the values they take while a copy runs: 1 to *K* for
  `index`, and for `count` *n* from the larger of 1 and *lo* to *K* (`E-CALL-DATA`). The variables that the body writes
  are the copy's own (DATA-008): a plain read of such a variable outside the body, where no node outside the body writes
  it, is `E-MULTI-OUT` (also as the count of the node itself, which its split reads before any copy runs), since the
  copies write no plain variable. A parallel node joins its copies itself or at a partial join behind it (TRANS-028,
  LANG-020); a sequential node needs no join (TRANS-029).
- **LANG-020** An `and` node with `wait=w` is a partial join. It closes a *block* (TRANS-004): either an `and` split
  and the branches that end in the join, or a parallel multi-instance node, when the join has the node as its only
  predecessor; the copies are then the branches. A join that closes no block, and follows no multi-instance node, is
  `E-JOIN-BLOCK`; behind a sequential multi-instance node, which has one token only, it is `E-JOIN-WAIT`. Let *m* be the
  number of branches: the number of incoming edges of the join, or *K* of the multi-instance node. `wait` is at least 1
  (`E-ATTR`) and at most *m* and, behind a multi-instance node with a count from a variable, at most the lower bound
  *lo* of its range; otherwise `E-JOIN-WAIT`. A `wait` equal to *m* is a parallel join. A partial join is not allowed on
  a cycle (`E-JOIN-CYCLE`); a node is on a cycle if a path of edges leads from it back to it in its block, or if the
  node of an enclosing sub-process or call activity is on a cycle, or if it has `loop`. A partial join stands at the top
  level of a process that no call activity calls, not in the block of a sub-process or event sub-process: the late
  branches run on after the join, and a scope would end, copy its results or settle its boundary events before they
  have finished (`E-JOIN-BLOCK`). A partial join in a branch of an inclusive block is `E-OR-BLOCK`.
- **LANG-021** An `or` gateway with several outgoing edges is an inclusive split, one with several incoming edges an
  inclusive join. A join closes the block of one split (TRANS-004) and a split is closed by one join (`E-OR-BLOCK`
  if not). A split has at most 5 outgoing edges (`E-OR-WIDE`). The branches of the block consist of sequences of
  nodes that each have one incoming and one outgoing edge: tasks that are no hosts of boundary events, have no `loop`
  and no `multi`, `and` blocks without `wait`, and nested `or` blocks; anything else in a branch (`xor`, an
  event-based gateway, a call activity, a sub-process, an event, a loop, a partial join, a multi-instance node, an end
  node) is `E-OR-BLOCK`. A split, a join or a branch node on a cycle is `E-OR-CYCLE` (the definition of a cycle is
  that of LANG-020).

## Diagnostic codes

| Code | Rule | Requirement |
|---|---|---|
| `E-SYNTAX` | line that does not follow the grammar | LANG-010 |
| `E-NODE-UNKNOWN` | edge or boundary event names a node that does not exist | LANG-010 |
| `E-EDGE-COND` | condition or default on an edge that does not leave an `xor` or `or` gateway; an edge of a split with neither; a second default; a default without conditional edges | LANG-005, TRANS-003 |
| `E-GW-MIXED` | gateway with several incoming and outgoing edges | LANG-004 |
| `E-XOR-NODEFAULT` | conditional split without default and not exhaustive | LANG-005, TRANS-003 |
| `E-OR-CYCLE` | inclusive split, join or branch node on a cycle | LANG-021, TRANS-004 |
| `E-OR-WIDE` | inclusive split with more than 5 outgoing edges | LANG-021, TRANS-004 |
| `E-OR-BLOCK` | `or` gateway that closes no block of its own, or a node in a branch that the translation does not support (`xor`, event-based gateway, call, sub-process, event, loop, partial join, multi-instance node, end node) | LANG-021, TRANS-004 |
| `E-FLOW-CROSS-SCOPE` | edge crosses a sub-process boundary | LANG-006 |
| `E-EVENTGW-TARGET` | event-based gateway leads to a node other than `catch` or `receive`, or to one with another incoming edge | LANG-001, TRANS-014 |
| `E-ERROR-NOCATCH` | error end without a catcher in an enclosing level | TRANS-006, LANG-015 |
| `E-ERROR-AMBIGUOUS` | two catchers of one level with the same code, or two catch-alls | LANG-015 |
| `E-CALL-CYCLE` | cycle of call activities | LANG-008 |
| `E-CALL-MISSING` | called process not in the deployment | TRANS-016 |
| `E-CALL-DATA` | `in` or `out` variable not declared on both sides with the same type | TRANS-016 |
| `E-JOIN-WAIT` | `wait` larger than the number of branches of the join, or than the lower bound of the count of the multi-instance node before it; `wait` behind a sequential multi-instance node | LANG-020 |
| `E-JOIN-BLOCK` | `wait` at an `and` join that closes no block of an `and` split and follows no multi-instance node, or that stands in a sub-process or in a process that a call activity calls | LANG-020 |
| `E-JOIN-CYCLE` | partial join on a cycle | LANG-020 |
| `E-MULTI-OUT` | read, outside the body of a multi-instance node, of a variable that only the copies write, under its plain name | LANG-019, DATA-008 |
| `E-MULTI-SIZE` | multi-instance node with fewer than 1 or more than 16 copies (the number, or the upper bound of the range) | LANG-019, TRANS-028 |
| `E-MULTI-UNBOUNDED` | `count` names a variable that is not an `int` with a range marked `control`, or `index` or `count` of the copy around the node | LANG-019 |
| `E-ID-DUP` | duplicate id | LANG-001 |
| `E-EXPR-TYPE` | type error in an expression | LANG-002 |
| `E-DATA-UNKNOWN` | variable not declared (in an expression, `in`, `out`, `key`) | DATA-001 |
| `E-DATA-TYPE` | `control` on a type without a finite domain, an empty range, an enum value listed twice | DATA-001 |
| `E-MSG-OUT` | catch nodes, message boundary events and message starts of one message name (after the naming of TRANS-016) declare different `out` variables | DATA-007 |
| `E-ATTR` | unknown attribute, a value of the wrong form, a missing required attribute, or an event the kind does not take; the name of a message start that another node of the process receives | LANG-001, LANG-018 |
| `E-DURATION` | duration outside the allowed subset of ISO 8601, or longer than 2^63 - 1 milliseconds | LANG-009 |
| `E-BOUNDARY-HOST` | boundary event attached to something other than a task (not `receive`, not `send` with a message), sub-process or call activity | LANG-013 |
| `E-EVENTSUB-EDGE` | edge into or out of an event sub-process | LANG-014 |
| `E-CORR-TYPE` | correlation variable that is not `text` or `int`, or is `control` | LANG-016 |
| `E-CORR-MANY` | more than one correlation variable in a process | LANG-016 |
| `E-CORR-WRITE` | the correlation variable in an `out` list | LANG-016, LANG-018 |
| `E-CORR-MISSING` | message start in a process without a correlation variable | LANG-018 |
| `E-MSG-TARGET` | `to` names no process of the deployment, or the target receives no message of that name | LANG-017 |
| `E-MSG-KEY` | `key` of a type other than `text` or `int`; target without a correlation variable, or one whose type is not that of `key` | LANG-017 |
| `E-MSG-DATA` | variable of `in` not declared in the target with the same type, or not written by the message there | LANG-017, DATA-007 |
| `E-START-MISSING` | process or block without a start node | LANG-001 |
| `E-NOT-YET` | construct not translated yet | LANG-011 |
| `E-BLOCK-SPLIT` | parallel branches inside a block or called process reach an end node without a join | LANG-012 |
| `E-EVENTGW-PARALLEL` | parallel branches reach an event-based gateway without a join | LANG-012 |
| `E-HOST-PARALLEL` | parallel branches reach a node with boundary events, or a scope with an event sub-process, without a join | LANG-012 |
| `E-NONINT-BRANCH` | the branch of a non-interrupting boundary event reaches a node that the process reaches without the event too, or its host lies on a cycle or has `loop` | LANG-013 |
| `E-START-MANY` | process or block with more than one start node | LANG-012 |
| `E-FLOW-DANGLING` | node other than an end node without an outgoing edge | LANG-012 |
| `E-FLOW-START-END` | edge into a start node or a boundary event, or out of an end node | LANG-012 |
| `E-FLOW-ORPHAN` | node other than a start node, boundary event or event sub-process without an incoming edge | LANG-012 |
| `E-LOOP-OUT` | node with `loop` or `multi` and more than one outgoing edge | LANG-012 |
| `E-SOUND-STUCK` | model check: a reachable state from which completion is not reachable, with a shortest run | SOUND-005 |
| `E-SOUND-UNSAFE` | model check: a reachable state in which a place holds more tokens than its capacity, with a shortest run | SOUND-006 |
| `W-SOUND-DEAD` | model check: a transition that no run fires | SOUND-007 |
| `I-SOUND-UNKNOWN` | model check: the budget was reached before a property was decided | SOUND-008 |
| `I-SOUND-FAILURE` | model check: a task without a catcher, whose failure leaves the instance stuck unless a cancel takes the task | SOUND-003 |

`E-OR-…` and `E-JOIN-…` belong to inclusive gateways and partial joins, `E-MULTI-…` to multi-instance nodes;
`E-ERROR-NOCATCH`, `E-ERROR-AMBIGUOUS`, `E-BOUNDARY-HOST`, `E-EVENTSUB-EDGE`, `E-HOST-PARALLEL` and `E-NONINT-BRANCH`
belong to boundary events, event sub-processes and error ends; `E-CORR-…` and `E-MSG-TARGET`, `E-MSG-KEY` and
`E-MSG-DATA` belong to messages between instances. They are reported once those constructs are translated; until then
the construct itself gives `E-NOT-YET`. Boundary events and error ends are translated, so their codes are reported;
`E-EVENTSUB-EDGE` comes with event sub-processes. Codes are reported already, next to the `E-NOT-YET` of the construct,
for messages between instances, next to the `E-NOT-YET` of the correlation variable, of the nodes that send and of the
message start.
A model may produce several diagnostics in one run.

The codes `E-SOUND-…`, `W-SOUND-…` and `I-SOUND-…` come from the model check ([soundness.md](soundness.md)), not from
the compiler's structural checks. The first letter says what the finding is (a defect, something to look at, or
information); the policy of the caller decides what happens with it (SOUND-010). A counterexample of the model check is
a trace of node ids in this notation, each with its file and line (SOUND-011).
