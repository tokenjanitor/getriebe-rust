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
- Replay (FIRE-004): a journal entry is a firing or an inbox token, `step` applies either, and `lemma_replay_extends`
  and `lemma_replay_extends_inbox` show that the journal extended by an entry replays to the new live marking.

The net-core part of FIRE-007 and FIRE-009 needs no statement of its own: an outbox entry's id is the pair of a
journal position and a request index, which is unique by construction, and by NET-007 and FIRE-004 the outputs at a
journal position are determined by the replayed prefix, so the shell derives every outbox entry with its id from the
journal and gets the same id after a restart.

A timer deadline above the range of `u64` is an error at run time (`FireError::DeadlineOverflow`), not a precondition;
timestamps of tokens cannot overflow, since a firing only takes the latest of the timestamps it consumes.

## Statements for withdraw

These are the statements for NET-010, as signatures and `ensures` without proofs, to be moved into `spec.rs` and
`proofs.rs` and replaced here by references. The lemmas about the spec function `fire` keep their wording. Three things
move from `fire` to `fire_withdraw`: `step` (and so replay), the `ensures` of the executable `Marking::fire` (evidence
of NET-003), and the `ensures` of `lemma_replay_extends` (FIRE-004). A transition without withdrawn places fires exactly
as before (`lemma_fire_without_withdraw`), so the proofs of NET-001 to NET-009 and FIRE-004 carry over for such
transitions, and for the others through `lemma_fire_withdraw`.

```rust
pub struct SpecTransition {
    pub pre: Seq<nat>,
    pub post: Seq<nat>,
    pub requests: Seq<SpecRequest>,
    /// The inbox places that a firing empties. NET-010
    pub withdraw: Seq<nat>,
}

// added to well_formed, for every transition t:
//     &&& forall|i: int| 0 <= i < net.transitions[t].withdraw.len()
//             ==> net.inbox.contains(#[trigger] net.transitions[t].withdraw[i])
//     &&& net.transitions[t].withdraw.no_duplicates()
//     &&& no request of t names a place in net.transitions[t].withdraw (a firing does not take back what it asks for)

/// `m` without the tokens of the places in `ws`, and without their timestamps. NET-010
pub open spec fn withdraw(m: SpecMarking, ws: Set<nat>) -> SpecMarking {
    let tokens = Seq::new(m.tokens.len(), |p: int| if ws.contains(p as nat) { Set::empty() } else { m.tokens[p] });
    SpecMarking { tokens, time: m.time.restrict(union_all(tokens)), start: m.start, next: m.next }
}

/// A firing with its withdrawn places emptied. NET-003, NET-010
pub open spec fn fire_withdraw(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding) -> SpecMarking {
    withdraw(fire(net, m, t, b), net.transitions[t as int].withdraw.to_set())
}

pub proof fn lemma_fire_withdraw(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        is_marking(net, fire_withdraw(net, m, t, b)),
        forall|p: int| 0 <= p < net.places ==> #[trigger] fire_withdraw(net, m, t, b).tokens[p] == if net.transitions[
            t as int].withdraw.contains(p as nat) {
            Set::<TokenId>::empty()
        } else {
            fire(net, m, t, b).tokens[p]
        },
        forall|id: TokenId| #[trigger] fire_withdraw(net, m, t, b).time.contains_key(id) ==> fire_withdraw(
            net, m, t, b).time[id] == fire(net, m, t, b).time[id],
        fire_withdraw(net, m, t, b).start == m.start,
        fire_withdraw(net, m, t, b).next == fire(net, m, t, b).next;

pub proof fn lemma_fire_without_withdraw(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
        net.transitions[t as int].withdraw.len() == 0,
    ensures
        fire_withdraw(net, m, t, b) == fire(net, m, t, b);
```

The executable firing reports the removed tokens (`Firing::withdrawn`, in id order), so that the store deletes them
without a scan; its `ensures` relate them to `m.tokens[p]` for the withdrawn places `p`. `outputs` and
`firing_time` do not depend on the withdrawn places, so `lemma_outputs` and `lemma_fire_times` need no change.
