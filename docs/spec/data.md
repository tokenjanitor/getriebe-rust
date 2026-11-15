# Instance data

Each process instance has instance data: named variables that the workflow layer reads and writes. The net core does
not see them; they belong to the shell and the store, and their properties are tested, not proven. Conditions of the
workflow layer become guards on transitions, which are evaluated on the instance data outside the net core
(DATA-005).

- **DATA-001** The process version declares the variables of its instances, each with a name, a type and optionally a
  domain: `bool`, `int` (64-bit signed, optionally with a range `lo..hi`, both included), `text` (UTF-8, optionally with
  a finite set of allowed values, written `enum(a, b, c)` in the notation) or `bytes` (opaque to the engine). A variable
  is unset until it is first written and becomes unset again only by an unset write; there are no default values.
  Structured values are stored by the application as `bytes`. A variable marked `control` has a finite domain (`bool`,
  an `int` with a range, or an `enum`).
- **DATA-002** Every write is checked: the name is declared, the value has the declared type, lies in the declared
  domain and is at most 64 KiB, and the data of the instance stay at most 1 MiB in total (both limits are configurable
  per process version). A `bool` counts 1 byte, an `int` 8 bytes, a `text` and `bytes` their length in bytes; names do
  not count. An unset write passes the check if the name is declared. The total is checked in every transaction that
  writes values. A write that fails the check fails its transaction, and nothing changes.
- **DATA-003** Instance data change only in four kinds of transaction: a firing (FIRE-002), the acceptance of an effect
  result (FIRE-011), the acceptance of a message (STORE-012) and the creation of an instance with its start data
  (TRANS-002). The writes of a firing are computed by the data function of its transition, outside the net core,
  deterministically from the instance data at the version that the firing checks (STORE-003), and without a clock or
  input and output. A data function is a list of assignments, each setting a variable to the value of an expression
  (DATA-006), copying another variable (a copy of an unset variable unsets the target) or unsetting it; all expressions
  are evaluated on the data before the firing, and the assignments apply in order. If the data function fails (an
  expression reads an unset variable) or its writes fail the check, the firing does not take place, the shell reports
  the error, and it does not try that firing again until the instance changes or the engine restarts.
- **DATA-004** The journal record of a firing, of an accepted result or of an accepted message, and the creation of an
  instance, hold the values they wrote, unset writes included; that of a message start also the id of the message.
  Replaying the journal of an instance yields its live instance data together with its marking (FIRE-004); replay
  applies the recorded writes and never calls a data function or evaluates a guard.
- **DATA-005** A transition may carry a guard, an expression of type `bool` (DATA-006) over the instance data. It is
  evaluated on the data at the version that the firing checks, like a data function. A guard that reads an unset
  variable cannot be evaluated: the transition is not enabled (EXEC-003), the shell reports the error, and it does
  not evaluate that guard again until the instance changes or the engine restarts.
- **DATA-006** Expressions are pure and total over set variables: literals (`true`, `false`, integers, text in quotes,
  and the values of an `enum`), variables, comparisons (`=` and `!=` for every type except `bytes`; `<`, `<=`, `>`, `>=`
  for `int`), `and`, `or`, `not` and parentheses. There is no arithmetic, no call and no loop. Expressions are type
  checked at compile time (LANG-002), so evaluation fails only when it reads an unset variable; `and` and `or`
  evaluate both sides, so the outcome does not depend on the order of the operands.
- **DATA-007** A message and the start of an instance may carry values. A message writes only the variables that its
  message name declares (the `out=` list of the catch nodes, message boundary events and message starts of that name,
  which must agree), the start only declared variables; both are checked like any write (DATA-002). A message from
  another instance carries a copy of the variables of the sender's `in` list, taken after the writes of the firing
  (FIRE-010); a variable that the receiver does not declare with that type fails the check. A message start writes,
  besides its values, the correlation variable of the new instance from the key of the message (LANG-016). A message
  or a start whose values fail the check is rejected with the reason, and nothing changes.
- **DATA-008** A multi-instance node *m* (LANG-019) has variables of its own, which the translation declares in the data
  schema as it does for the variables of a called process (TRANS-016). `m.count` has the type and range of the count
  variable (an `int` with the range *n*..*n* for a number) and is `control` as that variable is (always, for a number);
  the split or entry transition writes it as a copy of the variable (TRANS-030) and nothing writes it again. For every
  copy *k*, `m.k.index` is an `int` with the range *k*..*k*, written with the number *k* by the entry of the copy. The
  *body variables* of *m* are the variables that its body writes: the `out` variables of a task or a call activity (a
  call writes them back under the names of the copy, TRANS-016) and, for a sub-process, the variables named in the `out`
  lists of the nodes of its block at any depth, except inside a nested multi-instance node, whose copies write their
  own. Every copy has its own variable `m.k.v` for each body variable *v*, declared like *v* and unset when the split or
  entry transition fires, so that a body that reads *v* before it has written it reads an unset value; inside copy *k*,
  `v` means `m.k.v`, `index` means `m.k.index` and `count` means `m.count`. The plain *v* stays declared with its type,
  and *m* never writes it. A skipped copy leaves its variables unset, and a guard that reads one is not enabled
  (DATA-005). For a call activity as the body, the called process is named `m.k` (TRANS-016), so its variables are the
  variables of the copy: `in` copies a variable of the caller into `m.k.a`, an `out` variable is `m.k.v` already and is
  not copied back, and the `index` and `count` of the called process are `m.k.index` and `m.count`, passed as `in` or
  not. Outside the body the variables of copies are read by their full names, in conditions and `in` lists (`m.2.v`); a
  read of the plain *v* outside the body, where no node outside the body writes *v*, is `E-MULTI-OUT`. A nested
  multi-instance node adds its own parts to the names (`m.2.n.3.v`).
- **DATA-009** The description of an effect request gives each of its input variables and each of its result variables
  (FIRE-010, FIRE-011) an *alias*: the name under which the handler gets the input and answers with the result. The
  store hands an input out under its alias, and writes a result that comes back under an alias into the variable
  behind it; a result under a name that is no alias of the request names no declared variable, fails the check of
  DATA-002 and is dropped as FIRE-011 says.
  The alias of a variable is the name written in the model, so it is the name of the variable except in a copy of a
  multi-instance node, where the alias of `m.k.v` is `v`, that of `m.k.index` is `index` and that of `m.count` is
  `count`. A handler thus sees the same names in every copy and learns which copy it serves by `index`. The aliases of
  one request differ.
