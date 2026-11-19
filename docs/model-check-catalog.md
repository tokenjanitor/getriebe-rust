# Model-check catalogue

The baseline cases below are exercised by `known_flaws` in
[the compiler catalogue tests](../crates/getriebe-compiler/src/soundness_catalog.rs). Tests assert the three verdicts,
stable codes, source node ids in the shortest counterexample, and relevant tokens or missing inputs. Every returned
counterexample has already passed the checker's reference-stepper replay (SOUND-011). These are examples and regression
evidence for the existing [soundness specification](spec/soundness.md), not additional properties.

`F` means a firing, `A` an effect answer and `T` a timer expiry. Start creation is not a firing: the initial marking
already lies on the outgoing edges of the start node. Verdicts are in order `P-COMPLETE`, `P-SAFE`, `P-LIVE`:
`H` holds, `V` violated, `?` unknown. No row runs out of budget. The unsafe rows leave over-capacity states unexplored,
so the other properties are unknown rather than proved (SOUND-006, SOUND-008).

| Flaw | Verdicts | Expected code and node | Shortest run and end state |
|---|---|---|---|
| Exclusive split before parallel join | V H V | `E-SOUND-STUCK` at `join`; `W-SOUND-DEAD` for join and end | With `choice` set at start: F split, F b, A b, F b; token on `b->join`, missing `a->join`. Both values of the boolean are explored. |
| Parallel split before exclusive merge | ? V ? | `E-SOUND-UNSAFE` at `merge` | F split, F merge, F merge; two tokens on `merge->e`. |
| Loop without an exit | V H H | `E-SOUND-STUCK` at `spin` | Creation alone: completion is already impossible. The loop remains enabled, so this is no terminal hang. |
| Event-based gateway with a way out that cannot complete | V H H | `E-SOUND-STUCK` at `spin` | F wait, T wait, F bad; token on `bad->spin`, an exitless loop. |
| Exclusive split without default, non-exhaustive control condition | V H H | Structural `E-XOR-NODEFAULT`; counterfactual `E-SOUND-STUCK` at `route` | With `ok` set at start to false, creation alone hangs; the only edge requires true. The test bypasses this one structural rejection to check the resulting net, not the public compilation contract. |
| Block with two end tokens | ? V ? | Structural `E-BLOCK-SPLIT`; counterfactual `E-SOUND-UNSAFE` at `b` | F b, F split, F left, F right; two tokens on `b->e`. Again only the test bypasses the structural rejection. |

A *dead exit* (one that never fires) differs from an exit that fires and then cannot complete. The existing net-level
`a_gateway_with_a_dead_exit_is_reported` in
[model_check.rs](../crates/getriebe-check/tests/model_check.rs) covers the former: a gateway exit waits for a result that
no reachable request produces. `P-COMPLETE` and `P-SAFE` hold, `P-LIVE` is violated; `W-SOUND-DEAD` names `exit_c` and
the other dead transitions, with no counterexample trace, as SOUND-007 specifies. The notation builds gateway timers
and permits message arrivals as environment moves, so that particular missing-request net is tested directly.

## Structural approximations: false positives and replacement evidence

The full replacement of `E-BLOCK-SPLIT` and `E-EVENTGW-PARALLEL` has not been established; neither has its
impossibility. The codes remain in this patch because the catalogue does not yet establish coverage of every
unsound case they guard against or that the translation can safely accept the entire class of newly admitted graphs.
The two sound examples below do not justify retaining the approximations: they demonstrate false positives, the
precision problem that replacing the graph checks is intended to solve.

`structural_checks_have_sound_false_positives` verifies the public compiler's rejection, then deliberately uses the
internal translator without the structural check, only in the test:

- A parallel split has one branch ending independently and one entering a timer gateway. All three properties hold,
  but `E-EVENTGW-PARALLEL` rejects the graph: the approximation sees any parallel path to a gateway before a join,
  even when only one branch reaches it.
- A sub-process splits into two terminate ends. Either end cancels the other branch. All three properties hold, but
  `E-BLOCK-SPLIT` rejects it. This is a false positive relative to the three soundness properties, even though the
  current language excludes those parallel block ends.

These results show that the old rejection set differs from the model check's findings; they do not show that a more
precise check must reject every graph that the approximation rejects. A replacement may admit these sound models.
The unsafe two-ordinary-ends case above supplies one positive detection example, not exhaustive replacement evidence.
Further evidence must cover the remaining unsound cases and the translation assumptions for newly admitted graphs.
Budget exhaustion remains `unknown` under SOUND-008 and is not evidence that replacement is impossible.

The public compiler currently keeps both codes. `E-START-MANY`, `E-FLOW-DANGLING`, `E-LOOP-OUT` and the additional
current checks (start missing, edges into starts or out of ends, orphan nodes, hosts with boundary events, and
construct-specific checks) remain as well. No graph rejection is removed, no alternate unchecked compilation API is
exposed, and no soundness rule is weakened to make an example pass.

## Extensions and independent evidence

The same catalogue continues in [cancel.rs](../crates/getriebe-check/tests/cancel.rs): a boundary path joined with its
host, an error path with no completion, a place forgotten by cancel, and the sound neighbours that cancel or catch
without leaving work behind. [joins.rs](../crates/getriebe-check/tests/joins.rs) covers missing deliveries, repeated
deliveries, missing late or gate tokens, and missing empty tokens of inclusive branches. These tests remain the
owners of those cases; the baseline catalogue does not redefine their expected behaviour.

[The independent reachability cross-check](../crates/getriebe-check/tests/cross_check.rs) compares the explorer with a
second checker on nets without data and guards. It is ignored in S0/S1 and runs in S2. A green baseline catalogue is
not evidence of a new full S2 run. Likewise the
[deployment acceptance of main example 4](../crates/getriebe-shell/tests/check.rs) does not itself constitute a complete
milestone checkpoint. [Requirement status](spec/status.md) records evidence per requirement; remaining open rows are
not promoted by a successful example check.
