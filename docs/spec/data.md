# Instance data

Each process instance has instance data: named variables that the workflow layer reads and writes. The net core does
not see them; they belong to the shell and the store, and their properties are tested, not proven. Control data that
the net core needs for conditions on transitions comes with the gateways of the workflow layer.

- **DATA-001** The net version declares the variables of its instances, each with a name and a type: `bool`, `int`
  (64-bit signed), `text` (UTF-8) or `bytes` (opaque to the engine). A variable is unset until it is first written;
  there are no default values. Structured values are stored by the application as `bytes`.
- **DATA-002** Every write is checked: the name is declared, the value has the declared type and is at most 64 KiB, and
  the data of the instance stay at most 1 MiB in total (both limits are configurable per net version). A `bool` counts
  1 byte, an `int` 8 bytes, a `text` and `bytes` their length in bytes; names do not count. The total is checked in
  every transaction that writes values. A write that fails the check fails its transaction, and nothing changes.
- **DATA-003** Instance data change only in two kinds of transaction: a firing (FIRE-002) and the acceptance of an
  effect result (FIRE-011). The writes of a firing are computed by the data function of its transition, outside the
  net core, deterministically from the instance data at the version that the firing checks (STORE-003), and without a
  clock or input and output. If the data function fails or its writes fail the check, the firing does not take place,
  the shell reports the error, and it does not try that firing again until the instance changes or the engine
  restarts.
- **DATA-004** The journal record of a firing or of an accepted result holds the values it wrote. Replaying the journal
  of an instance yields its live instance data together with its marking (FIRE-004); replay applies the recorded writes
  and never calls a data function.
