# Examples

Example process models live here as files in the text notation (see [the notation spec](../docs/spec/notation.md)).
They are compiled, and verified where possible, in CI. The documentation shows excerpts of these files and diagrams
generated from them. A few reference models in BPMN 2.0 XML check conformance.

The example files pass the checks of the compiler (`getriebec check` on their files, and a test in every gate), except
the drafts whose constructs it does not translate yet; for them a test shows that `E-NOT-YET` is all it has against
them. The introductory examples (approval, parallel work, waiting) and the first three main examples are compiled from
their files and run on the engine; the fourth main example tests the deployment policies through the engine and the real model check. The
only files the compiler does not translate yet are the collaboration of an order and its payment in
`intro/`, which needs messages between instances and has two files, `ordering.getriebe` and `payment.getriebe`.

Three introductory examples show the basic constructs: approval, parallel work and waiting. Four main
examples (crash and recovery, timeout and cancel, multi-instance approval, a flawed model), in the same order-handling
setting. Each has tests for its claim.

## Introductory examples

Each introductory example claims that it ends in every case it is run in and leaves no token behind, except where an
effect fails after its last attempt or a message comes too late, as its claim says. A test compiles the files, deploys
them on the engine over the SQLite store and runs every case with fake handlers, a test clock and messages from outside.
After each run the instance is complete, no token is left outside its message places, every outbox entry is closed, and
its journal replays through the reference stepper with every firing checked against the stored description
(`driver::check`).

| Example | Claim | Evidence | Status |
|---|---|---|---|
| [Approval](intro/approval.getriebe) | An order ends as booked if the check approves it and as rejected otherwise, with no token left. A task whose effect fails after its last attempt leaves the order stuck on that task, and the engine lists it as stuck. | [intro.rs](../crates/getriebe-shell/tests/intro.rs) | tested |
| [Parallel work](intro/parallel.getriebe), [invoicing](intro/invoicing.getriebe) | Packing and invoicing run in parallel, and the order is ready to ship only when both are done, whichever ends first. The invoice that the called process writes comes back into the order. No token is left. | [intro.rs](../crates/getriebe-shell/tests/intro.rs) | tested |
| [Waiting](intro/waiting.getriebe) | A payment ends the wait as paid, whether it comes before the first deadline or after a reminder, and takes the deadline back; three deadlines without a payment send three reminders and end it as cancelled. A payment that comes with a deadline is not lost. No token is left, except a payment that arrives during the last reminder, which stays in its place; a payment after the end is rejected. | [intro.rs](../crates/getriebe-shell/tests/intro.rs) | tested |

**Approval.** The user task `check` gets the total and answers `approved`, a `control` variable; the exclusive gateway
books the order if it is true and takes the default edge to the rejection otherwise. The test runs an order that the
fake check approves and one it rejects, and checks which handler got the order and at which end it ended. In a third run
booking fails on every attempt (three, the default of the compiler): its failure token stays in the failure place of
`book`, which no transition takes from, so the order does not complete, and `Engine::stuck` lists it with the task and
the failed effect; a rejected order next to it ends as usual. The example has no catcher for the failure (an error
boundary event at the task), so such an order stays stuck.

**Parallel work.** The parallel split starts the embedded sub-process `pack` (pick, then box) and the call of
`invoicing`, which the compiler puts in place: the variables of the called process are named under the call node, the
entry copies `order` into `invoice.order` and the exit copies `invoice.invoice` back into `invoice`. The test holds the
boxing and the writing of the invoice back and lets them report in both orders; after the first report the join has not
fired, after the second the order completes with the invoice from the call.

**Waiting.** The event-based gateway requests a timer of seven days and waits for it or for the message `payment`,
which writes `amount`. A payment withdraws the timer in the same firing (its entry is closed as `withdrawn`); a
deadline sends a reminder, which counts `reminders` up, and the instance waits again with a new timer, until the third
reminder ends it as cancelled. The test pays before the first deadline and after two reminders, lets three deadlines
pass, and runs the race of the payment against the deadline: with the deadline first, the payment arrives while the
reminder is out, waits in its place and is taken right after the reminder; at the same instant either may win, and the
order ends as paid either way. A payment during the third reminder is accepted but taken by no catch: the instance ends
as cancelled and the message stays in its place, which does not keep it from completing (EXEC-007). After the end a
payment is rejected as complete, and the same payment sent again is told as accepted before.

## Main examples

Each main example makes a claim that a test checks.

| Example | Claim | Evidence | Status |
|---|---|---|---|
| [Crash and recovery](main/crash-recovery.getriebe) | Wherever the process crashes, the result is the same as without the crash, and no effect is lost. | [crash_recovery.rs](../crates/getriebe-shell/tests/crash_recovery.rs) | tested |
| [Timeout and cancel](main/timeout-cancel.getriebe) | When the deadline expires before the payment arrives, the payment part of the order is cancelled as a whole: the payment request, the reminder timer and the wait for the payment, whichever is open, are taken back, no token and no open entry is left, and the order ends as cancelled; a payment that arrives after the cancel is taken by nothing and rejected once the order is complete. When the payment arrives first, the deadline timer is taken back. Either outcome of the race is allowed; as a rule the earlier event wins. Wherever the process crashes around the cancel, the order ends as without the crash. The model check finds the model sound. | [timeout_cancel.rs](../crates/getriebe-shell/tests/timeout_cancel.rs), [timeout_cancel_crash.rs](../crates/getriebe-shell/tests/timeout_cancel_crash.rs), [cancel.rs](../crates/getriebe-check/tests/cancel.rs) | tested |
| [Multi-approval](main/multi-approval.getriebe) | With three reviewers two approvals are enough, whichever two come first: the third review is still carried out, its token is consumed and the order is complete only after it; no token is left behind. With two reviewers both approvals are needed. The number of reviewers is known only when the order starts (two to five). A range that starts below the two approvals that the join waits for is rejected when the model is compiled. Wherever the process crashes around the join, the order ends as without the crash. The model check finds the model sound, for orders whose start data set the number of reviewers. | [multi_approval.rs](../crates/getriebe-shell/tests/multi_approval.rs), [multi_approval_crash.rs](../crates/getriebe-shell/tests/multi_approval_crash.rs), [joins.rs](../crates/getriebe-check/tests/joins.rs) | tested |
| [A flawed model](main/flawed-release.getriebe), [corrected](main/corrected-release.getriebe) | Under the policy `enforce`, the engine rejects the flawed model with a run that shows where it gets stuck; under `warn` it accepts the model and returns the same report. With start data setting `large`, the corrected model holds for all three properties. The introductory examples and first main example also hold under the assumptions below. | [check.rs](../crates/getriebe-shell/tests/check.rs)::main_example_four_rejects_the_flaw_and_accepts_the_correction, [examples.rs](../crates/getriebe-check/tests/examples.rs)::examples_have_explicit_verdicts_and_start_assumptions | tested |

**Crash and recovery.** A parallel split requests a payment (an effect) in one branch and starts a payment deadline
(a timer) in the other; once the payment has come back and the deadline has passed, the join lets the order ship (a
second effect). The order starts with its item and total as start data; the payment writes its reference, the shipment
its parcel number. The test compiles the file, deploys it through the engine on the SQLite store and starts the order
by the name of the process. The effects go to fake handlers that stand for a receiver outside the process: its state
lives in a synced file of its own that outlives every kill, it records every call and carries out each effect id once.
A run without a crash is the reference and passes 36 crash points: before and after each of the 16 commits (the
deployment, the creation, the nine firings of the translated net, two leases, two results and the timer token), and
before and after the receiver records each of the two hand-overs. Then a child process is killed with SIGKILL at each
crash point, and a new child recovers and finishes the order; for a double crash, the recovering child is killed at
each of its own crash points too, and a third child finishes. After every run the order is complete with the
reference's marking, instance data and journal (up to the times and attempt numbers a crash shifts), every effect has
reached the receiver under its effect id, and the receiver has carried out each effect exactly once. The crash points
are complete because every commit of the engine and every hand-over passes through the hooks that count them (only the
schema is created before, when the store is first opened), and stable because every killed run passes the same crash
points as the run it repeats up to the kill. For that, the receiver takes a call and the time moves only when the
engine has nothing else under way, the engine hands out one attempt at a time, and the test runs the store thread
without group commit (by default it commits several writes together). Otherwise the two branches of the order would
race each other: the lease of the payment and the firing that starts the deadline would land in one transaction or in
two, and the hand-over or the next attempt of the payment would race that firing. With group commit a kill leaves the
state before or after a group, which is one of the states tested here; that a group is all or nothing is tested with the store. The gates run a short selection on
the dev profile (`an_order_ends_as_without_a_crash`: six single crashes, one of them followed by a second crash); every
crash point and every pair (36 single and 676 double crashes) runs on the durable profile with
`cargo test -p getriebe-shell --test crash_recovery -- --ignored`.

The effects have an attempt limit of 3: a crash after the lease of an attempt costs that attempt, and a run crashes at
most twice. An effect whose attempts all expire ends with its failure token, the defined outcome of CONC-008, not a
lost effect; the example has no catcher for it (an error boundary event at the task), so the order then stays stuck
on the failed effect.

**Timeout and cancel.** An order asks for its payment inside a sub-process, which waits for the payment message and
sends a reminder every three days. A timer of 14 days is attached to the sub-process as an interrupting boundary event.
If it expires first, one firing resets every place of the sub-process (TRANS-018): the token that waits at the
event-based gateway or the busy token of the payment request or of a reminder, with the entries of the open reminder
timer or of the open effect closed as `withdrawn`; the order continues with the cancellation and ends as cancelled. The
payment message is not part of the sub-process: a payment that arrives after the cancel is accepted while the
cancellation is under way, waits in its place, taken by nothing, and does not keep the order from completing; once the
order is complete, a payment is rejected (TRANS-023). If the payment arrives first, the sub-process ends through its
end node, which takes back the timer of the boundary event. The engine does not recall an effect that is under way
(FIRE-012): the payment handler may have charged a payment that the cancel then closed, and its report is dropped.

The tests compile the file and run the order on the engine over the SQLite store, with fake handlers and a test clock
([timeout_cancel.rs](../crates/getriebe-shell/tests/timeout_cancel.rs)). Without a payment, four reminders go out and the
deadline cancels the wait. The deadline also cancels a payment request and a reminder that are with their handlers:
their entries are closed, and the reports of both attempts that were handed out (the second after the lease of the
first ran out) are dropped. A payment after a reminder and one a millisecond before the deadline end the order as
paid, with the deadline and the reminder timer withdrawn; one after the deadline stays in its place. In the race, the
clock reaches the deadline and the payment arrives at once, at the same instant or a millisecond later; either outcome
is accepted, and nothing of the loser is left. As a rule the earlier event wins, which the scheduler decides when it
finds both waiting (CONC-004): a test stops the engine, writes the payment and the timer token of the deadline to the
store, as after a crash before the engine took either, and starts a new engine, which ends the order as paid for a
payment from before the deadline and as cancelled for one from after it. The catch of the payment and the cancel do
not compete for a token, since the cancel resets the gateway, but the end of the sub-process and the cancel compete for
its active token, and the firing time of the end is that of the payment. So a payment that comes after the deadline,
in the same round of the scheduler, can be taken at the gateway and still be cancelled with the sub-process.

The crash test ([timeout_cancel_crash.rs](../crates/getriebe-shell/tests/timeout_cancel_crash.rs)) uses the harness of
the first main example: an order without a payment passes 108 crash points (48 commits: the deployment, the creation,
29 firings, six leases, six results and five timer tokens; and six hand-overs), and a child process is killed at each
of them and recovered; for every crash point from the timer token of the deadline on, the recovering child is killed
again at each of its own crash points. Every run ends as the reference, up to the times and attempts a crash shifts:
cancelled at the deadline, with the reminder timer withdrawn and each effect carried out once by the receiver. A crash
after a lease delays the answer of that effect until the lease has expired, and with it the reminders that follow, so
their deadlines are among the shifted times; the deadline of the order is not. The gates run one single crash right after the cancel
and one double crash, in the hand-over of the cancellation during the recovery, on the dev profile (`a_cancelled_order_ends_as_without_a_crash`); the long run is
`cargo test -p getriebe-shell --test timeout_cancel_crash -- --ignored`. The model check finds the model sound
(`main_example_2_is_sound` in [cancel.rs](../crates/getriebe-check/tests/cancel.rs)).

**Multi-approval.** A large order is released after two approvals. The reviewers are a multi-instance user task: the
number of copies is the variable `reviewers`, a `control` variable with the range 2..5 that the start data set, so the
translation builds five copies of the task and skips those above the number of reviewers (TRANS-030). Each copy is
handed `total` and its own `index`, by which the application finds the reviewer, and writes its answer under its own
name (`review.2.approved`, DATA-008, DATA-009). The partial join behind the node, `wait=2`, takes the real arrivals of
the copies, fires with the second one, and leaves the other branches running: their tokens are consumed with the `late`
tokens (TRANS-031), and the order completes after the last review. The lower bound of the range is 2 because a join that
waits for two approvals must get two (`E-JOIN-WAIT`, LANG-020). The model has no reviewer who rejects: a copy that ends
arrives at the join whatever its review says, so a rejection would count as an approval, and a rejection that waits
instead never lets the order complete, which is a case of the catalogue of the model check and not part of this example.

The tests compile the file and run the order on the engine over the SQLite store, with fake handlers
([multi_approval.rs](../crates/getriebe-shell/tests/multi_approval.rs)). The fake reviewers hold their reviews, and the
test lets them approve one at a time. With three reviewers, in each of the six orders of arrival, the first approval
releases nothing; the second fires the join, and the release goes out while the third review is still with its
reviewer, its copy busy and one `late` token waiting for it; the third approval takes that token and the order
completes, with no token and no open entry left. Each reviewer gets the total and its own index, under the names of the
model (`index`, not `review.2.index`), and each answer lands under the name of its copy. The same runs for two to five
reviewers, with the approvals in rising and in falling order, show that the copies above the number of reviewers are
skipped and get no call, that their empty tokens take the `late` tokens the join leaves for them, and that with two
reviewers the order completes with the second approval. That a skipped copy cannot start at all is the guard of its
start (TRANS-030), tested with the compiler; on the engine the scheduler takes the skip first anyway. A range of
`reviewers` from 0 or 1 is rejected with `E-JOIN-WAIT`. The crash test
([multi_approval_crash.rs](../crates/getriebe-shell/tests/multi_approval_crash.rs)) uses the harness of the first main
example on an order with three reviewers: it passes 60 crash points (26 commits: the deployment, the creation, 16
firings, four leases and four results; and four hand-overs). The harness hands out one attempt at a time, so in the run
without a crash the receiver approves the reviews in the order of their entries, the third arrives late, and the
release goes out after it. A crash after the lease of a review keeps that review until its lease has expired: the
others go first, the join fires without it, the release may go out before it, and that copy arrives late instead. The
journal then holds the same records in another order, which the comparison with the reference allows, and replays
through the reference stepper as it is. The gates run a crash right before and right after the commit of the join, one
right after the late arrival took the last `late` token, and a second crash in the hand-over of the third review after
the first crash at the join, on the dev profile (`an_approved_order_ends_as_without_a_crash`); the long run, every crash
point and, from the result of the second review on, every pair (60 single and 568 double crashes), is
`cargo test -p getriebe-shell --test multi_approval_crash -- --ignored`. The model check finds the model sound
(`main_example_3_is_sound` in [joins.rs](../crates/getriebe-check/tests/joins.rs)) under the assumption, stated in its
configuration, that the start data set `reviewers`; an order started without it would hang at the copies above the
lower bound, and nothing in the engine refuses such a start yet.

**A flawed model.** An order is released before it is packed: a large order by an approval, any other order
automatically. The author meant "both done" and used a parallel join, but the exclusive split sends the token down one
branch only. With `large` assumed set by the start data, the shortest counterexample fires `check`, answers it,
finishes it, takes `route` to `release`, starts and answers `release`, and finishes it. The report gives those seven
steps as node ids `check, check, check, route, release, release, release`, with their kinds and source positions.
The end state has one token on `release->join`, no open request, and `join` waiting for `approve->join`:
`E-SOUND-STUCK` at `join`. The equally short approval branch also hangs. The join and all nodes after it are dead
(`W-SOUND-DEAD`). The tests assert codes, node ids and the end state, rather than diagnostic wording.

[The engine acceptance test](../crates/getriebe-shell/tests/check.rs) compiles the actual files and deploys them through
the engine over SQLite. `enforce` rejects the flawed bundle before storing any version or consuming a deployment id;
`warn` stores it and returns the same findings, counterexample, exploration and assumptions (configuration and severity
reflect the different policy). Replacing the join with `xor` makes every property hold under `enforce`, with only
`I-SOUND-FAILURE` hints for tasks without catchers. The CLI acceptance test in
[soundness.rs](../crates/getriebe-compiler/tests/soundness.rs) checks the same files and assumption:

```sh
cargo run -p getriebe-compiler --bin getriebec -- check --policy enforce --start-set large examples/main/flawed-release.getriebe
# exit 1: E-SOUND-STUCK at join
cargo run -p getriebe-compiler --bin getriebec -- check --policy enforce --start-set large examples/main/corrected-release.getriebe
# exit 0: every property holds
```

**Model-check assumptions.** A successful invocation with the default `warn` policy is no soundness proof. The
[example verdict test](../crates/getriebe-check/tests/examples.rs)::`examples_have_explicit_verdicts_and_start_assumptions`
checks all translated files with `quick` and `enforce`, requires an exhaustive search, and checks every verdict.
All positive examples hold; the flawed release has `P-COMPLETE` and `P-LIVE` violated and `P-SAFE` holds. The two
collaboration drafts remain structural `E-NOT-YET` cases. The explicit start assumptions are:

| Process | Start data assumed set |
|---|---|
| `order_approval` | `approved` (for example `false`, before the check may overwrite it) |
| `payment_wait` | `reminders` (the runtime example starts with `0`; the check covers every value of 0..3) |
| `order_release`, `order_release_corrected` | `large` (either boolean value, before the check may overwrite it) |
| `order_multi_approval` | `reviewers` (every value of 2..5) |
| All other translated examples, including crash and recovery | none |

Without these assumptions each named process has a real `P-COMPLETE` finding. In particular the corrected release
and the approval can hang before their gateway when the task result omits the control variable. An omitted effect
result preserves the previous value, so setting it at the start suffices in these models; that is not a guarantee for
models with a later data function that explicitly unsets or copies an unset value. The engine does not enforce start
assumptions. They restrict the instances covered by the report. Uncaught effect failures remain excluded as stated in
[soundness.md](../docs/spec/soundness.md); the existing runtime failure tests remain relevant.

The [known-flaw catalogue](../docs/model-check-catalog.md) records the baseline cases, the extensions for cancel and
joins, and the false positives and open replacement assessment of the structural approximations.

## Diagrams

The diagrams below are drawn from the files by `getriebec diagram <file>` and written into this page by
`scripts/diagrams.sh`; do not edit them by hand. After changing an example, run the script; the nightly stage S2
reports diagrams that are out of date ([docs/ci.md](../docs/ci.md)).

They are Mermaid flowcharts of the process graph and follow BPMN where Mermaid has a fitting form: a task is a
rounded box with its kind in parentheses, a call activity a box with double sides, a gateway a diamond with the
marker `×` (`xor`), `+` (`and`) or `○` (`or`), an event-based gateway a hexagon. A multi-instance node carries the
BPMN marker after its label, `|||` for parallel and `≡` for sequential copies; a partial join shows its `wait`. A
start event is a circle, an end event a circle with a thick border, an intermediate event a double circle; an event
shows its trigger, in parentheses after the label if it has one.
A sub-process is a frame around its block. A boundary event is an intermediate event joined to its host by a dotted
line. A conditional edge carries its condition, a default edge is thick and says `default`.

### Approval

[intro/approval.getriebe](intro/approval.getriebe): a user checks the order, an exclusive gateway books or rejects it.

<!-- diagram: intro/approval.getriebe -->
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

[intro/parallel.getriebe](intro/parallel.getriebe): packing (an embedded sub-process) and invoicing (a call activity)
run in parallel.

<!-- diagram: intro/parallel.getriebe -->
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

[intro/invoicing.getriebe](intro/invoicing.getriebe): the process the call activity starts.

<!-- diagram: intro/invoicing.getriebe -->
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

[intro/waiting.getriebe](intro/waiting.getriebe): an event-based gateway waits for the payment or a deadline; after the
deadline a reminder goes out, at most three times.

<!-- diagram: intro/waiting.getriebe -->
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

### Collaboration

[intro/ordering.getriebe](intro/ordering.getriebe) and [intro/payment.getriebe](intro/payment.getriebe): an order asks the
process `payment` to charge it, and waits up to 14 days for the answer. The order number is the correlation key of both
processes. The request, a message with the key, starts an instance of the payment process (a message start); the payment
answers with a message to the order that has the same key. The order sends and goes on, and it ends as dropped if the
deadline comes first; an answer that arrives after the order has completed stays as an undeliverable message, visible
in its entry. A draft: the claim, the test and the status come with the example.

<!-- diagram: intro/ordering.getriebe -->
```mermaid
flowchart LR
    n_placed(("Order placed"))
    n_ask("Ask for payment (send message payment_request)")
    n_wait{{"Payment or deadline"}}
    n_paid((("Payment done (message payment_done)")))
    n_late((("Deadline (timer P14D)")))
    n_ship("Ship order (service)")
    n_shipped(("Order shipped"))
    n_dropped(("Order dropped"))
    n_placed --> n_ask
    n_ask --> n_wait
    n_wait --> n_paid
    n_paid --> n_ship
    n_ship --> n_shipped
    n_wait --> n_late
    n_late --> n_dropped
    classDef end_event stroke-width:4px
    class n_shipped,n_dropped end_event
```
<!-- end diagram -->

<!-- diagram: intro/payment.getriebe -->
```mermaid
flowchart LR
    n_requested(("Payment requested (message payment_request)"))
    n_charge("Charge the order (service)")
    n_done(("Payment done (message payment_done)"))
    n_requested --> n_charge
    n_charge --> n_done
    classDef end_event stroke-width:4px
    class n_done end_event
```
<!-- end diagram -->

### Crash and recovery

[main/crash-recovery.getriebe](main/crash-recovery.getriebe): the payment and the payment deadline run in parallel; once
both have ended, the order ships.

<!-- diagram: main/crash-recovery.getriebe -->
```mermaid
flowchart LR
    n_placed(("Order placed"))
    n_split{"#43; Pay by the deadline"}
    n_charge("Request payment (service)")
    n_deadline((("timer P7D")))
    n_settle{"#43; Settle at the deadline"}
    n_ship("Ship order (service)")
    n_delivered(("Delivered"))
    n_placed --> n_split
    n_split --> n_charge
    n_charge --> n_settle
    n_split --> n_deadline
    n_deadline --> n_settle
    n_settle --> n_ship
    n_ship --> n_delivered
    classDef end_event stroke-width:4px
    class n_delivered end_event
```
<!-- end diagram -->

### Timeout and cancel

[main/timeout-cancel.getriebe](main/timeout-cancel.getriebe): the payment with its reminders runs in a sub-process; the
deadline at the sub-process cancels it, and the order is cancelled.

<!-- diagram: main/timeout-cancel.getriebe -->
```mermaid
flowchart LR
    n_placed(("Order placed"))
    subgraph n_pay ["Payment with reminders"]
        direction LR
        n_ps(("Payment due"))
        n_charge("Request payment (service)")
        n_again{"× Wait again"}
        n_wait{{"Paid or reminder"}}
        n_paid((("message payment")))
        n_nudge((("timer P3D")))
        n_remind("Send reminder (service)")
        n_pe(("Paid"))
        n_ps --> n_charge
        n_charge --> n_again
        n_again --> n_wait
        n_wait --> n_paid
        n_paid --> n_pe
        n_wait --> n_nudge
        n_nudge --> n_remind
        n_remind --> n_again
    end
    n_expired((("timer P14D")))
    n_pay -.- n_expired
    n_abandon("Cancel order (service)")
    n_shipped(("Order paid"))
    n_dropped(("Order cancelled"))
    n_placed --> n_pay
    n_pay --> n_shipped
    n_expired --> n_abandon
    n_abandon --> n_dropped
    classDef end_event stroke-width:4px
    class n_pe,n_shipped,n_dropped end_event
```
<!-- end diagram -->

### Multi-approval

[main/multi-approval.getriebe](main/multi-approval.getriebe): the review is a multi-instance user task with one copy per
reviewer; the partial join lets the order go on after two approvals.

<!-- diagram: main/multi-approval.getriebe -->
```mermaid
flowchart LR
    n_placed(("Large order placed"))
    n_review("Review order ||| (user)")
    n_quorum{"#43; 2 approvals (wait 2)"}
    n_release("Release order (service)")
    n_released(("Order released"))
    n_placed --> n_review
    n_review --> n_quorum
    n_quorum --> n_release
    n_release --> n_released
    classDef end_event stroke-width:4px
    class n_released end_event
```
<!-- end diagram -->


### Flawed release and correction

The parallel join waits for both exclusive alternatives. The corrected model changes only that join to `xor`.
Both model checks use the explicit start assumption for `large` described above.

<!-- diagram: main/flawed-release.getriebe -->
```mermaid
flowchart LR
    n_placed(("Order placed"))
    n_check("Check order (user)")
    n_route{"× Large order?"}
    n_approve("Approve large order (user)")
    n_release("Release small order (service)")
    n_join{"#43; Both done"}
    n_pack("Pack order (service)")
    n_ship("Ship order (service)")
    n_shipped(("Shipped"))
    n_placed --> n_check
    n_check --> n_route
    n_route -->|"large"| n_approve
    n_route ==>|"default"| n_release
    n_approve --> n_join
    n_release --> n_join
    n_join --> n_pack
    n_pack --> n_ship
    n_ship --> n_shipped
    classDef end_event stroke-width:4px
    class n_shipped end_event
```
<!-- end diagram -->

<!-- diagram: main/corrected-release.getriebe -->
```mermaid
flowchart LR
    n_placed(("Order placed"))
    n_check("Check order (user)")
    n_route{"× Large order?"}
    n_approve("Approve large order (user)")
    n_release("Release small order (service)")
    n_join{"× Either done"}
    n_pack("Pack order (service)")
    n_ship("Ship order (service)")
    n_shipped(("Shipped"))
    n_placed --> n_check
    n_check --> n_route
    n_route -->|"large"| n_approve
    n_route ==>|"default"| n_release
    n_approve --> n_join
    n_release --> n_join
    n_join --> n_pack
    n_pack --> n_ship
    n_ship --> n_shipped
    classDef end_event stroke-width:4px
    class n_shipped end_event
```
<!-- end diagram -->
