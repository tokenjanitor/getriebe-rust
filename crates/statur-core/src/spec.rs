//! Abstract semantics of the net core, over unbounded numbers and finite sets.
//!
//! This module is the specification: the executable code in `net.rs` is proven against these definitions, and the
//! statements in `proofs.rs` are about them. Everything here is `spec` and erased by a normal build.

use vstd::prelude::*;

verus! {

/// Identity of a token. Ids are issued in increasing order and never reused within a process instance.
pub type TokenId = nat;

/// A transition: `pre[p]` is the weight of the arc from place `p`, `post[p]` the weight of the arc to place `p`
/// (0 means no arc).
pub struct SpecTransition {
    pub pre: Seq<nat>,
    pub post: Seq<nat>,
}

/// A net with the places `0..places` and the transitions `0..transitions.len()`. NET-001
pub struct SpecNet {
    pub places: nat,
    pub transitions: Seq<SpecTransition>,
}

/// A marking: the set of tokens in each place, and the lowest id that has not been issued yet. NET-001
pub struct SpecMarking {
    pub tokens: Seq<Set<TokenId>>,
    pub next: TokenId,
}

/// A binding: for each place, the tokens a firing consumes from it.
pub type SpecBinding = Seq<Seq<TokenId>>;

/// A journal entry: the fired transition and its binding.
pub struct SpecEntry {
    pub transition: nat,
    pub binding: SpecBinding,
}

/// Every transition has one weight per place.
pub open spec fn well_formed(net: SpecNet) -> bool {
    forall|t: int|
        0 <= t < net.transitions.len() ==> {
            &&& (#[trigger] net.transitions[t]).pre.len() == net.places
            &&& net.transitions[t].post.len() == net.places
        }
}

/// A marking of `net`: one set per place, every token lies in exactly one place, and every id is below `next`.
pub open spec fn is_marking(net: SpecNet, m: SpecMarking) -> bool {
    &&& m.tokens.len() == net.places
    &&& forall|p: int, id: TokenId| 0 <= p < m.tokens.len() && #[trigger] m.tokens[p].contains(id) ==> id < m.next
    &&& forall|p: int, q: int|
        0 <= p < m.tokens.len() && 0 <= q < m.tokens.len() && p != q ==> #[trigger] m.tokens[p].disjoint(
            #[trigger] m.tokens[q],
        )
}

/// The classical enabling rule: every input place holds at least as many tokens as the arc weight. NET-002
pub open spec fn enabled(net: SpecNet, m: SpecMarking, t: nat) -> bool {
    &&& t < net.transitions.len()
    &&& forall|p: int| 0 <= p < net.places ==> net.transitions[t as int].pre[p] <= #[trigger] m.tokens[p].len()
}

/// Enabling with a binding: the binding names, for every place, exactly as many distinct tokens of that place as the
/// arc weight requires. NET-002, NET-003
pub open spec fn enabled_by(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding) -> bool {
    &&& t < net.transitions.len()
    &&& b.len() == net.places
    &&& forall|p: int|
        0 <= p < net.places ==> {
            &&& (#[trigger] b[p]).len() == net.transitions[t as int].pre[p]
            &&& b[p].no_duplicates()
            &&& forall|i: int| 0 <= i < b[p].len() ==> m.tokens[p].contains(#[trigger] b[p][i])
        }
}

/// Sum of `w[q]` for `q < p`: the position of place `p` in the block of ids a firing issues.
pub open spec fn offset(w: Seq<nat>, p: int) -> nat
    decreases p,
{
    if p <= 0 {
        0
    } else {
        offset(w, p - 1) + w[p - 1]
    }
}

/// Number of tokens a firing with output weights `w` produces.
pub open spec fn total(w: Seq<nat>) -> nat {
    offset(w, w.len() as int)
}

/// The ids issued for place `p` when `w[p]` tokens are produced in each place and `next` is the lowest unused id:
/// a block of consecutive ids, place by place.
pub open spec fn fresh(w: Seq<nat>, next: TokenId, p: int) -> Set<TokenId> {
    Set::range(next + offset(w, p), next + offset(w, p) + w[p])
}

/// Firing `t` with binding `b`: the bound tokens leave their places, and `post[p]` new tokens with fresh ids enter
/// each place `p`. Defined only for an enabled transition. NET-003, NET-004
pub open spec fn fire(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding) -> SpecMarking
    recommends
        enabled_by(net, m, t, b),
{
    let post = net.transitions[t as int].post;
    SpecMarking {
        tokens: Seq::new(
            net.places,
            |p: int| m.tokens[p].difference(b[p].to_set()).union(fresh(post, m.next, p)),
        ),
        next: m.next + total(post),
    }
}

/// The initial marking of an instance: `counts[p]` tokens in place `p`, with the ids `0..` issued place by place.
pub open spec fn initial(counts: Seq<nat>) -> SpecMarking {
    SpecMarking { tokens: Seq::new(counts.len(), |p: int| fresh(counts, 0, p)), next: total(counts) }
}

/// One step of replay: fire the entry if it is enabled, otherwise the journal does not fit the net.
pub open spec fn replay_step(net: SpecNet, m: Option<SpecMarking>, e: SpecEntry) -> Option<SpecMarking> {
    match m {
        None => None,
        Some(m) => if enabled_by(net, m, e.transition, e.binding) {
            Some(fire(net, m, e.transition, e.binding))
        } else {
            None
        },
    }
}

/// Replay of journal `j` from marking `m`, entry by entry.
pub open spec fn replay_from(net: SpecNet, m: Option<SpecMarking>, j: Seq<SpecEntry>) -> Option<SpecMarking>
    decreases j.len(),
{
    if j.len() == 0 {
        m
    } else {
        replay_step(net, replay_from(net, m, j.drop_last()), j.last())
    }
}

/// Replay of the journal of an instance from its initial marking. FIRE-004
pub open spec fn replay(net: SpecNet, counts: Seq<nat>, j: Seq<SpecEntry>) -> Option<SpecMarking> {
    replay_from(net, Some(initial(counts)), j)
}

} // verus!
