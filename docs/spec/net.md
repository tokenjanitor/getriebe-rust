# Net layer

A marking holds, for each place, a set of token ids; for each token a timestamp; the start time of the process instance;
and the lowest id not issued yet. A binding names, for each place, the tokens a firing consumes. A binding enables a
transition if it names, for each place, exactly as many distinct tokens of that place as the arc weight requires; a
transition is enabled if such a binding exists. Firing removes the bound tokens and issues the ids of the produced
tokens as one consecutive block, starting at the lowest unused id and going place by place. Besides the new marking, a
firing hands the requests of its transition to the shell (effects and timers, NET-007). A transition may also withdraw
inbox places: its firing empties them (NET-010). The other change of a marking is a token written into an inbox place
from outside (NET-009). The journal records both kinds of change; replaying it from the initial marking repeats them.
The formal definitions are in [spec.rs](../../crates/statur-core/src/spec.rs), the statements in
[proofs.rs](../../crates/statur-core/src/proofs.rs), and the executable net core in
[net.rs](../../crates/statur-core/src/net.rs) is proven against the definitions.

- **NET-001** A net consists of places, transitions and weighted arcs. A marking assigns to every place the tokens it
  holds. Every token has an identity.
- **NET-002** A transition is enabled in a marking if every input place holds at least as many tokens as the arc weight
  requires.
- **NET-003** Firing is defined only for an enabled transition. It removes the required tokens from the input places and
  adds the produced tokens to the output places.
- **NET-004** Firing is deterministic given the marking, the transition and its binding.
- **NET-005** A firing gives every token it produces an id that no token of the process instance has had before, so no
  two tokens of an instance ever share an id.
- **NET-006** A net names some of its places as inbox places. No transition has an arc into an inbox place: only the
  environment writes tokens into them (results and failures of effects, expired timers, and later messages).
- **NET-007** A transition may carry an ordered list of requests. An effect request names an inbox place for its result
  and a different one for its failure; a timer request names an inbox place and a duration. A firing hands over one
  output per request of its transition, in the order of the list, and the outputs are determined by the marking, the
  transition and its binding.
- **NET-008** Every token carries a timestamp. The time of a firing is the latest timestamp among the tokens it
  consumes, or the start time of the instance if it consumes none. The tokens a firing produces carry the time of the
  firing, the tokens of the initial marking carry the start time, and the deadline of a timer request is the time of
  the firing plus the duration of the request. The net core reads no clock.
- **NET-009** Writing a token into an inbox place adds one token with a fresh id (as in NET-005) and a given timestamp
  to that place and changes nothing else. Its journal record names the place and the timestamp.
- **NET-010** A transition may name inbox places that it withdraws. Firing it removes, besides the tokens of its
  binding, every token of those places, with their timestamps; it adds no token there (NET-006) and changes nothing
  else: the time of the firing, its outputs and the ids it issues are those of NET-007, NET-008 and NET-005. The store
  closes the open outbox entries that answer into those places in the same transaction (FIRE-012). The journal record
  of the firing is unchanged; replay empties the places again.

## Where the statements are proven

All statements are proven in [proofs.rs](../../crates/statur-core/src/proofs.rs) about the definitions in
[spec.rs](../../crates/statur-core/src/spec.rs); [status.md](status.md) lists the evidence per id.

- Inbox places (NET-006): `well_formed` forbids arcs into inbox places, and `lemma_fire_spares_inbox` shows that a
  firing adds no token to them. `Net::new` checks `well_formed`.
- Requests (NET-007): `outputs` gives one output per request, and `lemma_outputs` shows that the outputs do not
  depend on the order of the binding and name inbox places only, with different result and failure places.
- Timestamps (NET-008): `firing_time` is the latest timestamp a firing consumes, or the start time. `lemma_fire_times`
  shows what a firing does to timestamps, and `lemma_initial_is_marking` that the initial tokens carry the start time.
- Inbox tokens (NET-009): `write_inbox` adds one token, `lemma_write_inbox` shows its effect, and
  `lemma_ids_never_reused` covers the ids that inbox entries issue together with those of firings (NET-005).
- Withdraw (NET-010): `SpecTransition.withdraw` lists the withdrawn places, and `well_formed` requires inbox places,
  each listed once, none of them a place that a request of the same transition answers into (`answers_into`), so a
  firing does not take back what it asks for. `fire_withdraw` is `fire` followed by `withdraw`, which empties those
  places and drops their timestamps. `lemma_fire_without_withdraw` shows that a transition without withdrawn
  places fires exactly as `fire`, and `lemma_fire_withdraw` relates the result to `fire` for the others, so the
  statements about `fire` (NET-003 to NET-008) carry over. `step`, and so replay, fires with `fire_withdraw`, and so
  does the executable `Marking::fire`; `Net::new` checks the conditions. `Firing::withdrawn` reports the removed
  tokens in id order with their timestamps: for each withdrawn place, the tokens it held before the firing that the
  binding does not consume, so that the store can delete them without a scan.
- Replay (FIRE-004): a journal entry is a firing or an inbox token, `step` applies either, and `lemma_replay_extends`
  and `lemma_replay_extends_inbox` show that the journal extended by an entry replays to the new live marking.

The net-core part of FIRE-007 and FIRE-009 needs no statement of its own: an outbox entry's id is the pair of a
journal position and a request index, which is unique by construction, and by NET-007 and FIRE-004 the outputs at a
journal position are determined by the replayed prefix, so the shell derives every outbox entry with its id from the
journal and gets the same id after a restart.

A timer deadline above the range of `u64` is an error at run time (`FireError::DeadlineOverflow`), not a precondition;
timestamps of tokens cannot overflow, since a firing only takes the latest of the timestamps it consumes.
