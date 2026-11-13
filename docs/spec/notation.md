# Notation

Process models are written in a small text notation. It is line based: one node per line, edges as arrows,
sub-processes as indented blocks. Files end in `.statur`, are UTF-8, and describe one process each.

## Syntax

```
process order_approval                     // first line: the process id

data total: int                            // data declarations
data approved: bool control                // 'control': finite domain, known exactly to the verifier

user    check  "Check order"               // kind id "label" [attributes]
xor     decide "Approved?"

s -> check -> decide                       // edges: chains allowed
decide -[approved]-> book                  // conditional edge
decide ==> reject                          // default edge
```

- **Nodes.** `kind id ["label"] [key=value ...]`. Ids are `snake_case` and unique in the process (sub-process blocks
  have their own scope for start and end nodes, but ids stay unique per file). Kinds: tasks `user`, `service`,
  `script`, `send`, `receive`, `manual`, `rule`; gateways `xor`, `and`, `or`, `eventgw`; `start`, `end`,
  `subprocess`, `call`; events `catch`, `throw`, `boundary`.
- **Gateways.** One node per gateway. Split or join follows from the edges, as in BPMN. A gateway with several
  incoming and several outgoing edges is rejected.
- **Edges.** `a -> b`, `a -[expr]-> b`, `a ==> b` (default). Edges are evaluated in file order. A split with
  conditional edges needs a default edge unless the conditions are exhaustive over control data.
- **Sub-processes.** `subprocess id "label"` followed by an indented block with its own `start` and `end`. Edges must
  not cross the block boundary. The block is the scope for scope cancel, event sub-processes and error catching. An
  event sub-process is written `subprocess id event` inside the scope it handles.
- **Events.** `catch id timer "PT7D"`, `catch id message "payment"`, `throw id message "invoice"`;
  `start s [message "order"]`; `end e [terminate | error "code" | message "name"]`;
  `boundary id timer "PT30M" on task_id [nonint]` (interrupting by default), whose outgoing edge is a normal edge. The
  outgoing edges of an `eventgw` must lead to `catch` nodes or `receive` tasks.
- **Loops and multi-instance.** `[loop while=expr]` (compiled to a cycle; explicit cycles through an `xor` remain
  allowed); `[multi=parallel over=collection]`, `[multi=sequential over=collection]`, `[multi=parallel count=3]`.
  Inside the node the current element is `item`.
- **Partial join.** `and approvals "2 of 3" [wait=2]` fires when `wait` tokens have arrived. Later tokens are consumed
  and dropped so that the instance can complete. After a multi-instance the join counts the instances of one origin.
- **Call activity.** `call id "label" [process=other_id in=var out=var]`. Data is mapped explicitly. A cycle of calls is
  an error. An embedded sub-process sees the data of its parent directly.
- **Expressions.** Small, pure and total: comparisons, `and`, `or`, `not`, literals (bool, number, text); no loops,
  calls or division. Types: `bool`, `int` (optionally `int[lo..hi]`), `text`, `enum(a, b, c)`, `list(type)`. Variables
  marked `control` have a finite domain and are known exactly to the verifier; conditions over other data are treated as
  a free choice.
- **Deployment unit.** A set of `.statur` files compiled together, versioned as a whole.

## Grammar (draft, PEG-style)

```
file       <- process_decl (data_decl / node / edges / comment)*
process_decl <- "process" id
data_decl  <- "data" id ":" type "control"?
type       <- "bool" / "int" ("[" int ".." int "]")? / "text" / "enum" "(" id ("," id)* ")" / "list" "(" type ")"
node       <- kind id label? attrs? trigger?
attrs      <- "[" (key "=" value)+ "]"
trigger    <- ("timer" / "message" / "terminate" / "error") text?  ("on" id)? "nonint"?
edges      <- id (edge_op id)+
edge_op    <- "->" / "-[" expr "]->" / "==>"
block      <- "subprocess" id label? "event"? INDENT (data_decl / node / edges / comment)* DEDENT
```

The grammar is a draft; the parser and the final grammar come with the implementation.

## Requirements

- **LANG-001** The notation compiles to the same internal process graph as the BPMN 2.0 XML reader, so the two formats
  can be cross-checked on reference examples.
- **LANG-002** Conditions are expressions in a small, pure and total language over declared data. Variables marked
  `control` have a finite domain and are known exactly to the verifier.
- **LANG-003** Diagrams in the documentation are generated from the example files (Mermaid first).
- **LANG-004** A gateway with several incoming and several outgoing edges is rejected.
- **LANG-005** A split with conditional edges has a default edge, unless its conditions are exhaustive over control data.
- **LANG-006** Edges do not cross a sub-process boundary.
- **LANG-007** Every compiler diagnostic has a stable code, the file and line, a plain sentence and a hint.
- **LANG-008** A cycle of call activities is rejected.

## Diagnostic codes

| Code | Rule | Requirement |
|---|---|---|
| `E-GW-MIXED` | gateway with several incoming and outgoing edges | LANG-004 |
| `E-XOR-NODEFAULT` | conditional split without default and not exhaustive | LANG-005, TRANS-003 |
| `E-OR-CYCLE` | inclusive join inside a cycle | TRANS-004 |
| `E-FLOW-CROSS-SCOPE` | edge crosses a sub-process boundary | LANG-006 |
| `E-EVENTGW-TARGET` | event-based gateway leads to a node other than `catch` or `receive` | LANG-001 |
| `E-ERROR-NOCATCH` | error without a catcher in an enclosing scope | TRANS-006 |
| `E-CALL-CYCLE` | cycle of call activities | LANG-008 |
| `E-JOIN-WAIT` | `wait` larger than the number of incoming edges | LANG-001 |
| `E-ID-DUP` | duplicate id | LANG-001 |
| `E-EXPR-TYPE` | type error in an expression | LANG-002 |
| `E-BOUNDARY-HOST` | boundary event attached to something other than a task or sub-process | LANG-001 |
| `E-START-MISSING` | process or block without a start node | LANG-001 |

A verifier counterexample is a trace of node ids in this notation.
