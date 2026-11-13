//! Statements about the abstract semantics in `spec.rs`.
//!
//! The proofs are not written yet; `scripts/verify.sh` fails until they are.

#[cfg(verus_only)]
use crate::spec::*;
use vstd::prelude::*;

verus! {

/// NET-002: a transition is enabled by counting exactly when some binding enables it.
pub proof fn lemma_enabled_iff_binding(net: SpecNet, m: SpecMarking, t: nat)
    requires
        well_formed(net),
        is_marking(net, m),
    ensures
        enabled(net, m, t) <==> exists|b: SpecBinding| enabled_by(net, m, t, b),
{
}

/// NET-003: firing removes the bound tokens from their places and adds `post[p]` new tokens to each place `p`.
pub proof fn lemma_fire_effect(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        forall|p: int|
            0 <= p < net.places ==> {
                &&& (#[trigger] fire(net, m, t, b).tokens[p]).len() == m.tokens[p].len()
                    - net.transitions[t as int].pre[p] + net.transitions[t as int].post[p]
                &&& forall|i: int| 0 <= i < b[p].len() ==> !fire(net, m, t, b).tokens[p].contains(#[trigger] b[p][i])
                &&& fresh(net.transitions[t as int].post, m.next, p) <= fire(net, m, t, b).tokens[p]
            },
{
}

/// NET-004: the result depends only on the marking, the transition and the tokens of the binding, not on the order in
/// which the binding lists them.
pub proof fn lemma_fire_deterministic(net: SpecNet, m: SpecMarking, t: nat, b1: SpecBinding, b2: SpecBinding)
    requires
        b1.len() == net.places,
        b2.len() == net.places,
        forall|p: int| 0 <= p < net.places ==> (#[trigger] b1[p]).to_set() == b2[p].to_set(),
    ensures
        fire(net, m, t, b1) == fire(net, m, t, b2),
{
}

/// NET-001, NET-005: the initial marking is a marking: ids `0..total(counts)`, each token in one place.
pub proof fn lemma_initial_is_marking(net: SpecNet, counts: Seq<nat>)
    requires
        counts.len() == net.places,
    ensures
        is_marking(net, initial(counts)),
{
}

/// NET-001, NET-005: firing yields a marking again, and the ids it issues are new. They lie in
/// `m.next..fire(..).next`, so they differ from every id issued before (all below `m.next`), and the blocks of two
/// places do not overlap.
pub proof fn lemma_fire_fresh(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        is_marking(net, fire(net, m, t, b)),
        fire(net, m, t, b).next == m.next + total(net.transitions[t as int].post),
        forall|p: int, id: TokenId|
            0 <= p < net.places && #[trigger] fresh(net.transitions[t as int].post, m.next, p).contains(id) ==> m.next
                <= id < fire(net, m, t, b).next,
        forall|p: int, q: int|
            0 <= p < net.places && 0 <= q < net.places && p != q ==> #[trigger] fresh(
                net.transitions[t as int].post,
                m.next,
                p,
            ).disjoint(#[trigger] fresh(net.transitions[t as int].post, m.next, q)),
{
}

/// FIRE-004: if the journal of an instance replays to its live marking `m`, then after a firing the journal extended
/// by the entry of that firing replays to the new live marking. With `replay(net, counts, [])` equal to
/// `Some(initial(counts))`, every live marking reached by firings is the replay of its journal.
pub proof fn lemma_replay_extends(net: SpecNet, counts: Seq<nat>, j: Seq<SpecEntry>, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        replay(net, counts, j) == Some(m),
        enabled_by(net, m, t, b),
    ensures
        replay(net, counts, j.push(SpecEntry { transition: t, binding: b })) == Some(fire(net, m, t, b)),
{
}

/// FIRE-004, NET-005: whatever a journal replays to is a marking, and its `next` never falls below the start.
pub proof fn lemma_replay_is_marking(net: SpecNet, counts: Seq<nat>, j: Seq<SpecEntry>)
    requires
        well_formed(net),
        counts.len() == net.places,
    ensures
        replay(net, counts, j) matches Some(m) ==> is_marking(net, m) && total(counts) <= m.next,
{
}

} // verus!
