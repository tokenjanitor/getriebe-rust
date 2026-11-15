# Scope of supported constructs

The core supports the BPMN 2.0 constructs that translate into a net whose behaviour can be checked, and defers or
drops the rest. Rarely used features may be deferred to later work rather than carried in the core.

**Core:** the basic control flow (sequence, parallel and exclusive split and merge, multi-choice, multi-merge, deferred
choice, cycles, loops); all task kinds; embedded and called sub-processes (no recursion); scope cancel; event
sub-processes (interrupting and non-interrupting); multi-instance (sequential, fixed count, count known at run time up
to a bound of 16 copies); inclusive split, and inclusive join in acyclic blocks only (via dead-path elimination, a
compile error otherwise); partial join in acyclic blocks; message, timer and error events, with the catching scope of an error resolved statically at compile
time.

**Deferred:**

| Construct | Reason |
|---|---|
| Arbitrary cancellation regions | Reset arcs make soundness undecidable in general |
| Exact (non-local) inclusive join | Needs look-ahead or a reachability question |
| Completion condition of multi-instance | Rare; needs cancellation of the remaining instances |
| Compensation, transaction sub-process | Rare; needs a journal of completed steps |
| Signal, escalation, multiple and link events | Rare |
| Data, resource and exception patterns beyond BPMN | Beyond the BPMN scope; rare |
| Model syntax for milestone, interleaved routing and critical section | Rare, and BPMN has no construct for them |

**Dropped:** the complex gateway with a free activation condition (only its n-out-of-m case is well defined, and that
is the partial join) and recursion (needs dynamic instantiation of nets).

Milestone, interleaved routing and critical section have no BPMN construct and are rarely used. The net can express them
(a lock place, a state place with a read arc), so only their model syntax is deferred.

## Consequences

- The net core has one reset, the cancel of a scope (NET-010): a firing empties a set of places that its transition
  names, which the translation computes from the properly nested block of a sub-process, call activity or event
  sub-process. A reset of inbox places only is a withdraw, which takes back timers and effects that are no longer
  awaited ([ADR 0008](0008-workflow-layer-compiled-to-net-and-description.md)). A reset never adds a token, and the
  places it empties are fixed at translation time, so it is not an arbitrary cancellation region. Soundness of models
  that use it is checked per model over the state space and is not decided in general. The model check exists before
  scope cancel does ([ADR 0011](0011-model-check-by-explicit-state-exploration.md)): it explores the reference stepper,
  so scope cancel becomes checkable as part of its firing step, together with its flaws in the catalogue. The check is
  available, not enforced: the semantics of a model that is not sound is defined (the instance stays stuck and
  visible), and whether a deployment requires soundness is the policy of the caller.
- A cancel does not recall external work: the entries of the cancelled requests are closed and a late answer is
  rejected, but a running effect may have happened (FIRE-012). Compensation stays deferred.
- Multi-instance with a run-time count is bounded, not unbounded. The count is a `control` variable with a range, and
  the translation unfolds the body as many times as the upper bound of the range, at most 16, and skips the copies above
  the number that runs (TRANS-030). The count is therefore known exactly to the model check, which needs neither an
  abstraction of it nor a step of its own; the net grows with the bound times the size of the body. No instance has
  data of its own and the collection of a BPMN multi-instance is missing: a copy knows its number, and the application
  finds its element. An unbounded number of copies, lists, and data per instance are left to a later project, since
  they need tokens or instances that carry an identity (ADR 0008).
- The counters of partial and inclusive joins are places with more than one token, so the bound of one token per place
  of the model check becomes a capacity per place that the translation sets (EXEC-010, SOUND-006).
- A partial join does not cancel the branches that arrive late; stopping them is the completion condition of
  multi-instance, which stays deferred. Neither join is allowed in a cycle: late tokens of a partial join would be
  counted in the next round, and dead-path elimination is defined for a block that runs once.
