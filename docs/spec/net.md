# Net layer

A marking holds, for each place, a set of token ids; for each token a timestamp; the start time of the process instance;
and the lowest id not issued yet. A binding names, for each place, the tokens a firing consumes. A binding enables a
transition if it names, for each place, exactly as many distinct tokens of that place as the arc weight requires; a
transition is enabled if such a binding exists. Firing removes the bound tokens and issues the ids of the produced
tokens as one consecutive block, starting at the lowest unused id and going place by place. Besides the new marking, a
firing hands the requests of its transition to the shell (effects and timers, NET-007). A transition may also reset
places: its firing empties them (NET-010). The places may be inbox places (a *withdraw*, which takes back requests) or
ordinary places (the places of a *scope*, which the translation computes, TRANS-005). The other change of a marking is
a token written into an inbox place from outside (NET-009). The journal records both kinds of change; replaying it from
the initial marking repeats them.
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
- **NET-010** A transition may name places that it resets. Firing it removes, besides the tokens of its binding, every
  token of those places, with their timestamps; it adds no token there and changes nothing else: the time of the firing,
  its outputs and the ids it issues are those of NET-007, NET-008 and NET-005, and the instance data are not touched.
  The places may be inbox places, ordinary places or both; a reset of inbox places only is a *withdraw*. A reset place
  is a place of the net, is named once, has no arc from the transition into it (so the tokens a firing produces never
  fall into the places it resets), and is none that a request of the transition answers into (a firing does not take
  back what it asks for). The transition may consume tokens of a reset place with its binding. The store closes the open
  outbox entries that answer into the inbox places among them in the same transaction (FIRE-012). The journal record of
  the firing is unchanged; replay empties the places again.
- **NET-011** A reset only removes tokens. After a firing with a reset, every reset place is empty. Every other place
  holds what the same firing would put there without the reset, in particular a place that the transition neither
  consumes from, produces into nor resets is unchanged. The firing leaves no more tokens than the firing without the
  reset, and no more than the tokens before it plus those it produces. The ids of removed tokens stay used: the next
  fresh id, and so the ids of all later tokens, are those of the firing without the reset (NET-005). A transition
  without reset places fires as NET-003 says, and replay (FIRE-004) repeats a firing with its reset.

A *scope* is a set of places that the translation determines for a part of a process model (TRANS-005); to the net core
it is nothing but the set of places that a transition resets.

## Reset: statements to prove

The proofs of NET-001 to NET-009 stay as they are. NET-010 and NET-011 are stated below as definitions and proof
signatures; the proofs are still to be written, and until then both ids are open. The field `withdraw` of
`SpecTransition` becomes `reset`, `fire_withdraw` becomes `fire_reset`, and the condition that a withdrawn place is an
inbox place becomes the condition of NET-010, which an inbox place already satisfies (NET-006). The executable net
core and the checks of `Net::new` follow the definitions.

```rust
/// A transition's reset places: places of the net, named once, none with an arc from the transition, none answered
/// into by one of its requests. Replaces `withdraw_ok` (in `net.rs`) and the inbox condition on withdrawn places in
/// `well_formed`. NET-010
pub open spec fn reset_ok(net: SpecNet, tr: SpecTransition) -> bool {
    &&& forall|k: int| 0 <= k < tr.reset.len() ==> #[trigger] tr.reset[k] < net.places
    &&& forall|k: int|
        0 <= k < tr.reset.len() && tr.post.len() == net.places ==> tr.post[#[trigger] tr.reset[k] as int] == 0
    &&& tr.reset.no_duplicates()
    &&& forall|i: int, k: int|
        0 <= i < tr.requests.len() && 0 <= k < tr.reset.len() ==> !answers_into(
            #[trigger] tr.requests[i],
            #[trigger] tr.reset[k],
        )
}

/// The number of tokens of a marking. NET-011
pub open spec fn token_count(m: SpecMarking) -> nat {
    union_all(m.tokens).len()
}

/// NET-010, NET-011: the reset places are empty, the other places hold what `fire` puts there, and a place that
/// the transition does not touch is unchanged.
pub proof fn lemma_reset_places(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        is_marking(net, fire_reset(net, m, t, b)),
        forall|p: int|
            0 <= p < net.places && net.transitions[t as int].reset.contains(p as nat)
                ==> #[trigger] fire_reset(net, m, t, b).tokens[p] == Set::<TokenId>::empty(),
        forall|p: int|
            0 <= p < net.places && !net.transitions[t as int].reset.contains(p as nat)
                ==> #[trigger] fire_reset(net, m, t, b).tokens[p] == fire(net, m, t, b).tokens[p],
        forall|p: int|
            0 <= p < net.places && !net.transitions[t as int].reset.contains(p as nat)
                && net.transitions[t as int].pre[p] == 0 && net.transitions[t as int].post[p] == 0
                ==> #[trigger] fire_reset(net, m, t, b).tokens[p] == m.tokens[p],
;

/// NET-011: a reset never adds a token.
pub proof fn lemma_reset_shrinks(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        token_count(fire_reset(net, m, t, b)) <= token_count(fire(net, m, t, b)),
        token_count(fire_reset(net, m, t, b)) <= token_count(m) + total(net.transitions[t as int].post),
;

/// NET-005, NET-011: a reset issues no id and frees none: the next id is that of `fire`, and every token that is
/// left is an old one or one that the firing issued.
pub proof fn lemma_reset_ids(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        fire_reset(net, m, t, b).next == fire(net, m, t, b).next,
        forall|id: TokenId|
            union_all(fire_reset(net, m, t, b).tokens).contains(id) ==> union_all(m.tokens).contains(id)
                || #[trigger] issued(net, m, SpecEntry::Fire { transition: t, binding: b }).contains(id),
;

/// NET-011: a transition without reset places fires as `fire`.
pub proof fn lemma_fire_without_reset(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
        net.transitions[t as int].reset.len() == 0,
    ensures
        fire_reset(net, m, t, b) == fire(net, m, t, b),
;
```

The statements about the journal keep their form: `step` applies a firing as `fire_reset`, and `lemma_replay_extends`
and `lemma_replay_extends_inbox` (FIRE-004) and `lemma_ids_never_reused` (NET-005) are proven again for it.

## Where the statements are proven

All statements except NET-010 for ordinary places and NET-011 are proven in
[proofs.rs](../../crates/statur-core/src/proofs.rs) about the definitions in
[spec.rs](../../crates/statur-core/src/spec.rs); [status.md](status.md) lists the evidence per id.

- Inbox places (NET-006): `well_formed` forbids arcs into inbox places, and `lemma_fire_spares_inbox` shows that a
  firing adds no token to them. `Net::new` checks `well_formed`.
- Requests (NET-007): `outputs` gives one output per request, and `lemma_outputs` shows that the outputs do not
  depend on the order of the binding and name inbox places only, with different result and failure places.
- Timestamps (NET-008): `firing_time` is the latest timestamp a firing consumes, or the start time. `lemma_fire_times`
  shows what a firing does to timestamps, and `lemma_initial_is_marking` that the initial tokens carry the start time.
- Inbox tokens (NET-009): `write_inbox` adds one token, `lemma_write_inbox` shows its effect, and
  `lemma_ids_never_reused` covers the ids that inbox entries issue together with those of firings (NET-005).
- Withdraw (NET-010 for inbox places): `SpecTransition.withdraw` lists the withdrawn places, and `well_formed` requires
  inbox places, each listed once, none of them a place that a request of the same transition answers into
  (`answers_into`). `fire_withdraw` is `fire` followed by `withdraw`, which empties those places.
  `lemma_fire_without_withdraw` shows that a transition without withdrawn places fires exactly as `fire`, and
  `lemma_fire_withdraw` relates the result to `fire` for the others, so the proofs of NET-001 to NET-009 and FIRE-004
  carry over. `step`, and so replay, and the executable `Marking::fire` fire with `fire_withdraw`; `Net::new` checks the
  conditions. `Firing::withdrawn` holds the removed tokens in id order with their timestamps: per withdrawn place, its
  tokens before the firing that the binding does not consume.
- Replay (FIRE-004): a journal entry is a firing or an inbox token, `step` applies either, and `lemma_replay_extends`
  and `lemma_replay_extends_inbox` show that the journal extended by an entry replays to the new live marking.

The net-core part of FIRE-007 and FIRE-009 needs no statement of its own: an outbox entry's id is the pair of a
journal position and a request index, which is unique by construction, and by NET-007 and FIRE-004 the outputs at a
journal position are determined by the replayed prefix, so the shell derives every outbox entry with its id from the
journal and gets the same id after a restart.

A timer deadline above the range of `u64` is an error at run time (`FireError::DeadlineOverflow`), not a precondition;
timestamps of tokens cannot overflow, since a firing only takes the latest of the timestamps it consumes.
