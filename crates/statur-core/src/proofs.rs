//! Statements about the abstract semantics in `spec.rs`, with their proofs.

#[cfg(verus_only)]
use crate::spec::*;
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::set_lib::*;

verus! {

// ---- Offsets and fresh ids ----

/// `offset` grows with the place index.
pub proof fn lemma_offset_mono(w: Seq<nat>, p: int, q: int)
    requires
        0 <= p <= q,
    ensures
        offset(w, p) <= offset(w, q),
    decreases q - p,
{
    if p < q {
        lemma_offset_mono(w, p, q - 1);
    }
}

/// The ids issued for place `p` are the range `next + offset(w, p) .. next + offset(w, p + 1)`. They lie in
/// `next .. next + total(w)`, there are `w[p]` of them, and the ranges of two places do not overlap.
pub proof fn lemma_fresh(w: Seq<nat>, next: TokenId)
    ensures
        forall|p: int, id: TokenId|
            0 <= p < w.len() ==> (#[trigger] fresh(w, next, p).contains(id) <==> next + offset(w, p) <= id < next
                + offset(w, p) + w[p]),
        forall|p: int| 0 <= p < w.len() ==> (#[trigger] fresh(w, next, p)).len() == w[p],
        forall|p: int, id: TokenId|
            0 <= p < w.len() && #[trigger] fresh(w, next, p).contains(id) ==> next <= id < next + total(w),
        forall|p: int, q: int|
            0 <= p < w.len() && 0 <= q < w.len() && p != q ==> #[trigger] fresh(w, next, p).disjoint(
                #[trigger] fresh(w, next, q),
            ),
{
    broadcast use range_set_properties;

    assert forall|p: int| 0 <= p < w.len() implies offset(w, p) + w[p] <= total(w) by {
        lemma_offset_mono(w, p + 1, w.len() as int);
    }
    assert forall|p: int, q: int|
        0 <= p < w.len() && 0 <= q < w.len() && p != q implies #[trigger] fresh(w, next, p).disjoint(
        #[trigger] fresh(w, next, q),
    ) by {
        if p < q {
            lemma_offset_mono(w, p + 1, q);
        } else {
            lemma_offset_mono(w, q + 1, p);
        }
    }
}

// ---- Set facts about a binding ----

/// The bound tokens of place `p` form a subset of the place with exactly `pre[p]` elements.
proof fn lemma_bound_set(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding, p: int)
    requires
        enabled_by(net, m, t, b),
        0 <= p < net.places,
    ensures
        b[p].to_set().subset_of(m.tokens[p]),
        b[p].to_set().len() == net.transitions[t as int].pre[p],
        m.tokens[p].difference(b[p].to_set()).len() + net.transitions[t as int].pre[p] == m.tokens[p].len(),
{
    let s = b[p].to_set();
    b[p].unique_seq_to_set();
    assert(s.subset_of(m.tokens[p])) by {
        assert forall|id: TokenId| #[trigger] s.contains(id) implies m.tokens[p].contains(id) by {
            let i = choose|i: int| 0 <= i < b[p].len() && b[p][i] == id;
        }
    }
    assert(m.tokens[p].intersect(s) =~= s);
    lemma_set_difference_len(m.tokens[p], s);
}

// ---- NET-002 ----

/// NET-002: a transition is enabled by counting exactly when some binding enables it.
pub proof fn lemma_enabled_iff_binding(net: SpecNet, m: SpecMarking, t: nat)
    requires
        well_formed(net),
        is_marking(net, m),
    ensures
        enabled(net, m, t) <==> exists|b: SpecBinding| enabled_by(net, m, t, b),
{
    if exists|b: SpecBinding| enabled_by(net, m, t, b) {
        let b = choose|b: SpecBinding| enabled_by(net, m, t, b);
        assert forall|p: int| 0 <= p < net.places implies net.transitions[t as int].pre[p]
            <= #[trigger] m.tokens[p].len() by {
            lemma_bound_set(net, m, t, b, p);
            lemma_len_subset(b[p].to_set(), m.tokens[p]);
        }
    }
    if enabled(net, m, t) {
        let pre = net.transitions[t as int].pre;
        let b = Seq::new(net.places, |p: int| m.tokens[p].to_seq().take(pre[p] as int));
        assert forall|p: int| 0 <= p < net.places implies {
            &&& (#[trigger] b[p]).len() == pre[p]
            &&& b[p].no_duplicates()
            &&& forall|i: int| 0 <= i < b[p].len() ==> m.tokens[p].contains(#[trigger] b[p][i])
        } by {
            let s = m.tokens[p].to_seq();
            m.tokens[p].lemma_to_seq_len();
            m.tokens[p].lemma_to_seq_no_duplicates();
            m.tokens[p].lemma_to_seq_to_set_id();
            assert forall|i: int| 0 <= i < b[p].len() implies m.tokens[p].contains(#[trigger] b[p][i]) by {
                assert(b[p][i] == s[i]);
                s.to_set_ensures();
            }
            assert forall|i: int, k: int| 0 <= i < b[p].len() && 0 <= k < b[p].len() && i != k implies b[p][i]
                != b[p][k] by {
                assert(b[p][i] == s[i]);
                assert(b[p][k] == s[k]);
            }
        }
        assert(enabled_by(net, m, t, b));
    }
}

// ---- NET-003 ----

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
    let post = net.transitions[t as int].post;
    lemma_fresh(post, m.next);
    assert forall|p: int| 0 <= p < net.places implies {
        &&& (#[trigger] fire(net, m, t, b).tokens[p]).len() == m.tokens[p].len()
            - net.transitions[t as int].pre[p] + net.transitions[t as int].post[p]
        &&& forall|i: int| 0 <= i < b[p].len() ==> !fire(net, m, t, b).tokens[p].contains(#[trigger] b[p][i])
        &&& fresh(net.transitions[t as int].post, m.next, p) <= fire(net, m, t, b).tokens[p]
    } by {
        let rest = m.tokens[p].difference(b[p].to_set());
        let f = fresh(post, m.next, p);
        lemma_bound_set(net, m, t, b, p);
        assert(rest.disjoint(f));
        lemma_set_disjoint_lens(rest, f);
        assert forall|i: int| 0 <= i < b[p].len() implies !fire(net, m, t, b).tokens[p].contains(
            #[trigger] b[p][i],
        ) by {
            b[p].to_set_ensures();
        }
    }
}

// ---- NET-004 ----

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
    assert(fire(net, m, t, b1).tokens =~= fire(net, m, t, b2).tokens);
}

// ---- NET-001, NET-005 ----

/// NET-001, NET-005: the initial marking is a marking: ids `0..total(counts)`, each token in one place.
pub proof fn lemma_initial_is_marking(net: SpecNet, counts: Seq<nat>)
    requires
        counts.len() == net.places,
    ensures
        is_marking(net, initial(counts)),
{
    lemma_fresh(counts, 0);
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
    let post = net.transitions[t as int].post;
    let m2 = fire(net, m, t, b);
    lemma_fresh(post, m.next);
    assert forall|p: int, id: TokenId|
        0 <= p < m2.tokens.len() && #[trigger] m2.tokens[p].contains(id) implies id < m2.next by {
        if m.tokens[p].contains(id) {
        } else {
            assert(fresh(post, m.next, p).contains(id));
        }
    }
    assert forall|p: int, q: int|
        0 <= p < m2.tokens.len() && 0 <= q < m2.tokens.len() && p != q implies #[trigger] m2.tokens[p].disjoint(
        #[trigger] m2.tokens[q],
    ) by {
        assert(m.tokens[p].disjoint(m.tokens[q]));
        assert(fresh(post, m.next, p).disjoint(fresh(post, m.next, q)));
        assert forall|id: TokenId| m2.tokens[p].contains(id) implies !m2.tokens[q].contains(id) by {
            if m.tokens[p].contains(id) {
                assert(id < m.next);
            } else {
                assert(fresh(post, m.next, p).contains(id));
                if m.tokens[q].contains(id) {
                    assert(id < m.next);
                }
            }
        }
    }
}

// ---- FIRE-004 ----

/// FIRE-004: if the journal of an instance replays to its live marking `m`, then after a firing the journal extended
/// by the entry of that firing replays to the new live marking. With `replay(net, counts, [])` equal to
/// `Some(initial(counts))`, every live marking reached by firings is the replay of its journal.
pub proof fn lemma_replay_extends(
    net: SpecNet,
    counts: Seq<nat>,
    j: Seq<SpecEntry>,
    m: SpecMarking,
    t: nat,
    b: SpecBinding,
)
    requires
        replay(net, counts, j) == Some(m),
        enabled_by(net, m, t, b),
    ensures
        replay(net, counts, j.push(SpecEntry { transition: t, binding: b })) == Some(fire(net, m, t, b)),
{
    let j2 = j.push(SpecEntry { transition: t, binding: b });
    assert(j2.drop_last() =~= j);
}

/// Replay from a marking yields a marking, and `next` never decreases.
proof fn lemma_replay_from_is_marking(net: SpecNet, m: SpecMarking, j: Seq<SpecEntry>)
    requires
        well_formed(net),
        is_marking(net, m),
    ensures
        replay_from(net, Some(m), j) matches Some(m2) ==> is_marking(net, m2) && m.next <= m2.next,
    decreases j.len(),
{
    if j.len() > 0 {
        lemma_replay_from_is_marking(net, m, j.drop_last());
        let s = replay_from(net, Some(m), j.drop_last());
        if s is Some && enabled_by(net, s.unwrap(), j.last().transition, j.last().binding) {
            lemma_fire_fresh(net, s.unwrap(), j.last().transition, j.last().binding);
        }
    }
}

/// FIRE-004, NET-005: whatever a journal replays to is a marking, and its `next` never falls below the start.
pub proof fn lemma_replay_is_marking(net: SpecNet, counts: Seq<nat>, j: Seq<SpecEntry>)
    requires
        well_formed(net),
        counts.len() == net.places,
    ensures
        replay(net, counts, j) matches Some(m) ==> is_marking(net, m) && total(counts) <= m.next,
{
    lemma_initial_is_marking(net, counts);
    lemma_replay_from_is_marking(net, initial(counts), j);
}


/// If a prefix of a journal does not replay, the whole journal does not.
pub proof fn lemma_replay_prefix_none(net: SpecNet, s: Option<SpecMarking>, j: Seq<SpecEntry>, i: int)
    requires
        0 <= i <= j.len(),
        replay_from(net, s, j.subrange(0, i)) is None,
    ensures
        replay_from(net, s, j) is None,
    decreases j.len() - i,
{
    if i == j.len() {
        assert(j.subrange(0, i) =~= j);
    } else {
        assert(j.drop_last().subrange(0, i) =~= j.subrange(0, i));
        lemma_replay_prefix_none(net, s, j.drop_last(), i);
    }
}

// ---- NET-005 over a whole journal ----

/// One step of a replayed prefix: the shorter prefix replays too, and its next entry is enabled and fired.
pub proof fn lemma_prefix_step(net: SpecNet, counts: Seq<nat>, j: Seq<SpecEntry>, i: int)
    requires
        0 <= i < j.len(),
        replay(net, counts, j.subrange(0, i + 1)) is Some,
    ensures
        replay(net, counts, j.subrange(0, i)) is Some,
        enabled_by(net, replay(net, counts, j.subrange(0, i)).unwrap(), j[i].transition, j[i].binding),
        replay(net, counts, j.subrange(0, i + 1)) == Some(
            fire(net, replay(net, counts, j.subrange(0, i)).unwrap(), j[i].transition, j[i].binding),
        ),
{
    assert(j.subrange(0, i + 1).drop_last() =~= j.subrange(0, i));
    assert(j.subrange(0, i + 1).last() == j[i]);
}

/// Along a replayed journal, `next` never decreases.
pub proof fn lemma_next_mono(net: SpecNet, counts: Seq<nat>, j: Seq<SpecEntry>, i: int, k: int)
    requires
        well_formed(net),
        counts.len() == net.places,
        0 <= i <= k <= j.len(),
        replay(net, counts, j.subrange(0, k)) is Some,
    ensures
        replay(net, counts, j.subrange(0, i)) is Some,
        replay(net, counts, j.subrange(0, i)).unwrap().next <= replay(net, counts, j.subrange(0, k)).unwrap().next,
    decreases k - i,
{
    if i < k {
        lemma_prefix_step(net, counts, j, k - 1);
        let m = replay(net, counts, j.subrange(0, k - 1)).unwrap();
        lemma_replay_is_marking(net, counts, j.subrange(0, k - 1));
        lemma_fire_fresh(net, m, j[k - 1].transition, j[k - 1].binding);
        lemma_next_mono(net, counts, j, i, k - 1);
    }
}

/// NET-005: the ids that entry `k` of a journal issues were never held by a token of the instance before: not in the
/// initial marking and not in the marking after any prefix `0..i` with `i <= k`. Consumed tokens are covered too,
/// since every token lies in some earlier marking.
pub proof fn lemma_ids_never_reused(
    net: SpecNet,
    counts: Seq<nat>,
    j: Seq<SpecEntry>,
    i: int,
    k: int,
    p: int,
    q: int,
    id: TokenId,
)
    requires
        well_formed(net),
        counts.len() == net.places,
        replay(net, counts, j) is Some,
        0 <= i <= k < j.len(),
        0 <= p < net.places,
        0 <= q < net.places,
        replay(net, counts, j.subrange(0, i)) is Some,
        replay(net, counts, j.subrange(0, i)).unwrap().tokens[p].contains(id),
    ensures
        replay(net, counts, j.subrange(0, k)) is Some,
        !fresh(
            net.transitions[j[k].transition as int].post,
            replay(net, counts, j.subrange(0, k)).unwrap().next,
            q,
        ).contains(id),
{
    if replay(net, counts, j.subrange(0, k + 1)) is None {
        lemma_replay_prefix_none(net, Some(initial(counts)), j, k + 1);
    }
    lemma_prefix_step(net, counts, j, k);
    lemma_next_mono(net, counts, j, i, k);
    lemma_replay_is_marking(net, counts, j.subrange(0, i));
    let mk = replay(net, counts, j.subrange(0, k)).unwrap();
    assert(net.transitions[j[k].transition as int].post.len() == net.places);
    lemma_fresh(net.transitions[j[k].transition as int].post, mk.next);
}

} // verus!
