# Examples

Example process models live here as files in the text notation (see [the notation spec](../docs/spec/notation.md)).
They are compiled, and verified where possible, in CI. The documentation shows excerpts of these files and diagrams
generated from them. A few reference models in BPMN 2.0 XML check conformance.

The introductory examples in `intro/` pass the checks of the compiler (`staturc check examples/intro/*.statur`,
and a test in every gate); they cannot run yet, since the translation into nets is still missing.

Planned: three small introductory examples (approval, parallel work, waiting) and four main examples (crash and
recovery, timeout and cancel, multi-instance approval, a flawed model), all in an order-handling setting.

## Diagrams

The diagrams below are drawn from the files by `staturc diagram <file>` and written into this page by
`scripts/diagrams.sh`; do not edit them by hand. After changing an example, run the script; the nightly stage S2
reports diagrams that are out of date ([docs/ci.md](../docs/ci.md)).

They are Mermaid flowcharts of the process graph and follow BPMN where Mermaid has a fitting form: a task is a
rounded box with its kind in parentheses, a call activity a box with double sides, a gateway a diamond with the
marker `×` (`xor`), `+` (`and`) or `○` (`or`), an event-based gateway a hexagon. A start event is a circle, an end
event a circle with a thick border, an intermediate event a double circle; events show their trigger in parentheses.
A sub-process is a frame around its block. A conditional edge carries its condition, a default edge is thick and
says `default`.

### Approval

[intro/approval.statur](intro/approval.statur): a user checks the order, an exclusive gateway books or rejects it.

<!-- diagram: intro/approval.statur -->
```mermaid
flowchart LR
    s(("Order received"))
    check("Check order (user)")
    decide{"× Approved?"}
    book("Book order (service)")
    reject("Notify rejection (service)")
    done_ok(("Booked"))
    done_no(("Rejected"))
    s --> check
    check --> decide
    decide -->|"approved"| book
    decide ==>|"default"| reject
    book --> done_ok
    reject --> done_no
    classDef end_event stroke-width:4px
    class done_ok,done_no end_event
```
<!-- end diagram -->

### Parallel work

[intro/parallel.statur](intro/parallel.statur): packing (an embedded sub-process) and invoicing (a call activity)
run in parallel.

<!-- diagram: intro/parallel.statur -->
```mermaid
flowchart LR
    s(("Order paid"))
    split{"#43; Start work"}
    subgraph pack ["Pack"]
        direction LR
        ps((" "))
        pick("Pick items (service)")
        box("Box items (service)")
        pe((" "))
        ps --> pick
        pick --> box
        box --> pe
    end
    invoice[["Write invoice (call invoicing)"]]
    join{"#43; Both done"}
    e(("Ready to ship"))
    s --> split
    split --> pack
    pack --> join
    split --> invoice
    invoice --> join
    join --> e
    classDef end_event stroke-width:4px
    class pe,e end_event
```
<!-- end diagram -->

[intro/invoicing.statur](intro/invoicing.statur): the process the call activity starts.

<!-- diagram: intro/invoicing.statur -->
```mermaid
flowchart LR
    s((" "))
    write("Write invoice (service)")
    e((" "))
    s --> write
    write --> e
    classDef end_event stroke-width:4px
    class e end_event
```
<!-- end diagram -->

### Waiting

[intro/waiting.statur](intro/waiting.statur): an event-based gateway waits for the payment or a deadline; after the
deadline a reminder goes out, at most three times.

<!-- diagram: intro/waiting.statur -->
```mermaid
flowchart LR
    s(("Invoice sent"))
    retry{"× Wait again"}
    wait{{"Payment or deadline"}}
    paid((("message payment")))
    late((("timer P7D")))
    remind("Send reminder (service)")
    again{"× Reminders left?"}
    ok(("Paid"))
    cancelled(("Cancelled"))
    s --> retry
    retry --> wait
    wait --> paid
    paid --> ok
    wait --> late
    late --> remind
    remind --> again
    again -->|"reminders #lt; 3"| retry
    again ==>|"default"| cancelled
    classDef end_event stroke-width:4px
    class ok,cancelled end_event
```
<!-- end diagram -->
