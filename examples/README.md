# Examples

Example process models live here as files in the text notation (see [the notation spec](../docs/spec/notation.md)).
They are compiled, and verified where possible, in CI. The documentation shows excerpts of these files and diagrams
generated from them. A few reference models in BPMN 2.0 XML check conformance.

The introductory examples in `intro/` pass the checks of the compiler (`staturc check examples/intro/*.statur`,
and a test in every gate); they cannot run yet, since the translation into nets is still missing.

Planned: four main examples (crash and recovery, timeout and cancel, multi-instance approval, a flawed model), in the
same order-handling setting as the introductory ones.

## Diagrams

The diagrams below are drawn from the files by `staturc diagram <file>` and written into this page by
`scripts/diagrams.sh`; do not edit them by hand. After changing an example, run the script; the nightly stage S2
reports diagrams that are out of date ([docs/ci.md](../docs/ci.md)).

They are Mermaid flowcharts of the process graph and follow BPMN where Mermaid has a fitting form: a task is a
rounded box with its kind in parentheses, a call activity a box with double sides, a gateway a diamond with the
marker `×` (`xor`), `+` (`and`) or `○` (`or`), an event-based gateway a hexagon. A start event is a circle, an end
event a circle with a thick border, an intermediate event a double circle; an event shows its trigger, in parentheses
after the label if it has one.
A sub-process is a frame around its block. A conditional edge carries its condition, a default edge is thick and
says `default`.

### Approval

[intro/approval.statur](intro/approval.statur): a user checks the order, an exclusive gateway books or rejects it.

<!-- diagram: intro/approval.statur -->
```mermaid
flowchart LR
    n_s(("Order received"))
    n_check("Check order (user)")
    n_decide{"× Approved?"}
    n_book("Book order (service)")
    n_reject("Notify rejection (service)")
    n_done_ok(("Booked"))
    n_done_no(("Rejected"))
    n_s --> n_check
    n_check --> n_decide
    n_decide -->|"approved"| n_book
    n_decide ==>|"default"| n_reject
    n_book --> n_done_ok
    n_reject --> n_done_no
    classDef end_event stroke-width:4px
    class n_done_ok,n_done_no end_event
```
<!-- end diagram -->

### Parallel work

[intro/parallel.statur](intro/parallel.statur): packing (an embedded sub-process) and invoicing (a call activity)
run in parallel.

<!-- diagram: intro/parallel.statur -->
```mermaid
flowchart LR
    n_s(("Order paid"))
    n_split{"#43; Start work"}
    subgraph n_pack ["Pack"]
        direction LR
        n_ps((" "))
        n_pick("Pick items (service)")
        n_box("Box items (service)")
        n_pe((" "))
        n_ps --> n_pick
        n_pick --> n_box
        n_box --> n_pe
    end
    n_invoice[["Write invoice (call invoicing)"]]
    n_join{"#43; Both done"}
    n_e(("Ready to ship"))
    n_s --> n_split
    n_split --> n_pack
    n_pack --> n_join
    n_split --> n_invoice
    n_invoice --> n_join
    n_join --> n_e
    classDef end_event stroke-width:4px
    class n_pe,n_e end_event
```
<!-- end diagram -->

[intro/invoicing.statur](intro/invoicing.statur): the process the call activity starts.

<!-- diagram: intro/invoicing.statur -->
```mermaid
flowchart LR
    n_s((" "))
    n_write("Write invoice (service)")
    n_e((" "))
    n_s --> n_write
    n_write --> n_e
    classDef end_event stroke-width:4px
    class n_e end_event
```
<!-- end diagram -->

### Waiting

[intro/waiting.statur](intro/waiting.statur): an event-based gateway waits for the payment or a deadline; after the
deadline a reminder goes out, at most three times.

<!-- diagram: intro/waiting.statur -->
```mermaid
flowchart LR
    n_s(("Invoice sent"))
    n_retry{"× Wait again"}
    n_wait{{"Payment or deadline"}}
    n_paid((("message payment")))
    n_late((("timer P7D")))
    n_remind("Send reminder (service)")
    n_again{"× Reminders left?"}
    n_ok(("Paid"))
    n_cancelled(("Cancelled"))
    n_s --> n_retry
    n_retry --> n_wait
    n_wait --> n_paid
    n_paid --> n_ok
    n_wait --> n_late
    n_late --> n_remind
    n_remind --> n_again
    n_again -->|"reminders #lt; 3"| n_retry
    n_again ==>|"default"| n_cancelled
    classDef end_event stroke-width:4px
    class n_ok,n_cancelled end_event
```
<!-- end diagram -->
