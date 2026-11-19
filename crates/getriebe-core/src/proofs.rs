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

// ---- Unions, consumed ids and the latest timestamp ----

/// An id lies in `union_all(s)` exactly when it lies in some `s[p]`.
pub proof fn lemma_union_all(s: Seq<Set<TokenId>>)
    ensures
        forall|id: TokenId| #[trigger]
            union_all(s).contains(id) <==> exists|p: int| 0 <= p < s.len() && #[trigger] s[p].contains(id),
    decreases s.len(),
{
    if s.len() > 0 {
        let d = s.drop_last();
        lemma_union_all(d);
        assert forall|id: TokenId| #[trigger]
            union_all(s).contains(id) <==> exists|p: int| 0 <= p < s.len() && #[trigger] s[p].contains(id) by {
            if exists|p: int| 0 <= p < s.len() && #[trigger] s[p].contains(id) {
                let p = choose|p: int| 0 <= p < s.len() && #[trigger] s[p].contains(id);
                if p < s.len() - 1 {
                    assert(d[p] == s[p]);
                }
            }
            if union_all(d).contains(id) {
                let p = choose|p: int| 0 <= p < d.len() && #[trigger] d[p].contains(id);
                assert(s[p] == d[p]);
            }
        }
    }
}

/// An id lies in `consumed(b)` exactly when the binding names it for some place, and `consumed(b)` is empty exactly
/// when the binding names no id.
pub proof fn lemma_consumed(b: SpecBinding)
    ensures
        forall|id: TokenId| #[trigger]
            consumed(b).contains(id) <==> exists|p: int, i: int|
                0 <= p < b.len() && 0 <= i < b[p].len() && #[trigger] b[p][i] == id,
        consumed(b).len() == 0 <==> forall|p: int| 0 <= p < b.len() ==> (#[trigger] b[p]).len() == 0,
    decreases b.len(),
{
    if b.len() > 0 {
        let d = b.drop_last();
        let l = b.last();
        let cd = consumed(d);
        lemma_consumed(d);
        assert(consumed(b) == cd + l);
        assert forall|id: TokenId| #[trigger]
            consumed(b).contains(id) <==> exists|p: int, i: int|
                0 <= p < b.len() && 0 <= i < b[p].len() && #[trigger] b[p][i] == id by {
            let c = cd + l;
            if c.contains(id) {
                let k = choose|k: int| 0 <= k < c.len() && c[k] == id;
                if k < cd.len() {
                    assert(cd[k] == id);
                    assert(cd.contains(id));
                    let (p, i) = choose|p: int, i: int|
                        0 <= p < d.len() && 0 <= i < d[p].len() && #[trigger] d[p][i] == id;
                    assert(b[p] == d[p]);
                    assert(b[p][i] == id);
                } else {
                    let i = k - cd.len();
                    assert(b[b.len() - 1][i] == id);
                }
            }
            if exists|p: int, i: int| 0 <= p < b.len() && 0 <= i < b[p].len() && #[trigger] b[p][i] == id {
                let (p, i) = choose|p: int, i: int| 0 <= p < b.len() && 0 <= i < b[p].len() && #[trigger] b[p][i] == id;
                if p < b.len() - 1 {
                    assert(d[p] == b[p]);
                    assert(d[p][i] == id);
                    assert(cd.contains(id));
                    let k = choose|k: int| 0 <= k < cd.len() && cd[k] == id;
                    assert(c[k] == id);
                } else {
                    assert(c[cd.len() + i] == id);
                }
            }
        }
        if consumed(b).len() == 0 {
            assert forall|p: int| 0 <= p < b.len() implies (#[trigger] b[p]).len() == 0 by {
                if p < b.len() - 1 {
                    assert(d[p] == b[p]);
                }
            }
        }
        if forall|p: int| 0 <= p < b.len() ==> (#[trigger] b[p]).len() == 0 {
            assert forall|p: int| 0 <= p < d.len() implies (#[trigger] d[p]).len() == 0 by {
                assert(d[p] == b[p]);
            }
            assert(b[b.len() - 1].len() == 0);
        }
    }
}

/// `latest` is an upper bound of the timestamps of `ids`, attained by one of them, or `none` for no ids.
pub proof fn lemma_latest(time: Map<TokenId, Time>, ids: Seq<TokenId>, none: Time)
    ensures
        forall|i: int| 0 <= i < ids.len() ==> time[#[trigger] ids[i]] <= latest(time, ids, none),
        ids.len() == 0 ==> latest(time, ids, none) == none,
        ids.len() > 0 ==> exists|i: int| 0 <= i < ids.len() && latest(time, ids, none) == time[#[trigger] ids[i]],
    decreases ids.len(),
{
    if ids.len() > 0 {
        let d = ids.drop_last();
        lemma_latest(time, d, none);
        let l = latest(time, ids, none);
        assert forall|i: int| 0 <= i < ids.len() implies time[#[trigger] ids[i]] <= l by {
            if i < ids.len() - 1 {
                assert(ids[i] == d[i]);
            }
        }
        if ids.len() == 1 || latest(time, d, none) < time[ids.last()] {
            assert(l == time[ids[ids.len() - 1]]);
        } else {
            let i = choose|i: int| 0 <= i < d.len() && latest(time, d, none) == time[#[trigger] d[i]];
            assert(ids[i] == d[i]);
        }
    }
}

/// `latest` depends only on the set of ids, not on their order or repetitions.
pub proof fn lemma_latest_same(time: Map<TokenId, Time>, a: Seq<TokenId>, c: Seq<TokenId>, none: Time)
    requires
        forall|id: TokenId| a.contains(id) <==> c.contains(id),
    ensures
        latest(time, a, none) == latest(time, c, none),
{
    lemma_latest(time, a, none);
    lemma_latest(time, c, none);
    if a.len() > 0 {
        assert(c.contains(a[0]));
        let i = choose|i: int| 0 <= i < a.len() && latest(time, a, none) == time[#[trigger] a[i]];
        let k = choose|k: int| 0 <= k < c.len() && latest(time, c, none) == time[#[trigger] c[k]];
        assert(c.contains(a[i]));
        let ki = choose|x: int| 0 <= x < c.len() && c[x] == a[i];
        assert(time[c[ki]] <= latest(time, c, none));
        assert(a.contains(c[k]));
        let ik = choose|x: int| 0 <= x < a.len() && a[x] == c[k];
        assert(time[a[ik]] <= latest(time, a, none));
    } else if c.len() > 0 {
        assert(a.contains(c[0]));
    }
}

/// The time of a firing in terms of the binding: an upper bound of the consumed timestamps, attained by one of them,
/// or the start time if the binding names no token.
proof fn lemma_firing_time(m: SpecMarking, b: SpecBinding)
    ensures
        forall|p: int, i: int|
            0 <= p < b.len() && 0 <= i < b[p].len() ==> m.time[#[trigger] b[p][i]] <= firing_time(m, b),
        (forall|p: int| 0 <= p < b.len() ==> (#[trigger] b[p]).len() == 0) ==> firing_time(m, b) == m.start,
        (exists|p: int| 0 <= p < b.len() && (#[trigger] b[p]).len() > 0) ==> exists|p: int, i: int|
            0 <= p < b.len() && 0 <= i < b[p].len() && firing_time(m, b) == m.time[#[trigger] b[p][i]],
{
    let c = consumed(b);
    lemma_consumed(b);
    lemma_latest(m.time, c, m.start);
    assert forall|p: int, i: int| 0 <= p < b.len() && 0 <= i < b[p].len() implies m.time[#[trigger] b[p][i]]
        <= firing_time(m, b) by {
        assert(c.contains(b[p][i]));
        let k = choose|k: int| 0 <= k < c.len() && c[k] == b[p][i];
        assert(m.time[c[k]] <= latest(m.time, c, m.start));
    }
    if exists|p: int| 0 <= p < b.len() && (#[trigger] b[p]).len() > 0 {
        let k = choose|k: int| 0 <= k < c.len() && latest(m.time, c, m.start) == m.time[#[trigger] c[k]];
        assert(c.contains(c[k]));
        let (p, i) = choose|p: int, i: int| 0 <= p < b.len() && 0 <= i < b[p].len() && #[trigger] b[p][i] == c[k];
        assert(firing_time(m, b) == m.time[b[p][i]]);
    }
}

/// Two bindings with the same set of tokens for every place have the same firing time.
proof fn lemma_firing_time_same(m: SpecMarking, b1: SpecBinding, b2: SpecBinding)
    requires
        b1.len() == b2.len(),
        forall|p: int| 0 <= p < b1.len() ==> (#[trigger] b1[p]).to_set() == b2[p].to_set(),
    ensures
        firing_time(m, b1) == firing_time(m, b2),
{
    lemma_consumed(b1);
    lemma_consumed(b2);
    assert forall|id: TokenId| consumed(b1).contains(id) <==> consumed(b2).contains(id) by {
        if consumed(b1).contains(id) {
            let (p, i) = choose|p: int, i: int| 0 <= p < b1.len() && 0 <= i < b1[p].len() && #[trigger] b1[p][i] == id;
            b1[p].to_set_ensures();
            b2[p].to_set_ensures();
            assert(b1[p].to_set().contains(id));
            assert(b2[p].contains(id));
            let k = choose|k: int| 0 <= k < b2[p].len() && b2[p][k] == id;
            assert(b2[p][k] == id);
        }
        if consumed(b2).contains(id) {
            let (p, i) = choose|p: int, i: int| 0 <= p < b2.len() && 0 <= i < b2[p].len() && #[trigger] b2[p][i] == id;
            b1[p].to_set_ensures();
            b2[p].to_set_ensures();
            assert(b2[p].to_set().contains(id));
            assert(b1[p].contains(id));
            let k = choose|k: int| 0 <= k < b1[p].len() && b1[p][k] == id;
            assert(b1[p][k] == id);
        }
    }
    lemma_latest_same(m.time, consumed(b1), consumed(b2), m.start);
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
    lemma_firing_time_same(m, b1, b2);
    assert(fire(net, m, t, b1).tokens =~= fire(net, m, t, b2).tokens);
    assert(fire(net, m, t, b1).time =~= fire(net, m, t, b2).time);
}

// ---- NET-001, NET-005 ----

/// NET-001, NET-005, NET-008: the initial marking is a marking, and every token carries the start time.
pub proof fn lemma_initial_is_marking(net: SpecNet, counts: Seq<nat>, start: Time)
    requires
        counts.len() == net.places,
    ensures
        is_marking(net, initial(counts, start)),
        initial(counts, start).start == start,
        forall|p: int, id: TokenId| 0 <= p < net.places && #[trigger] initial(counts, start).tokens[p].contains(id)
            ==> initial(counts, start).time[id] == start,
{
    let m = initial(counts, start);
    lemma_fresh(counts, 0);
    lemma_union_all(m.tokens);
    assert forall|p: int, id: TokenId| 0 <= p < net.places && #[trigger] m.tokens[p].contains(id) implies m.time[id]
        == start by {
        assert(union_all(m.tokens).contains(id));
    }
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

// ---- NET-006 to NET-009 ----

/// NET-006: a firing never adds a token to an inbox place.
pub proof fn lemma_fire_spares_inbox(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        forall|p: int| 0 <= p < net.places && net.inbox.contains(p as nat) ==> #[trigger] fire(net, m, t, b).tokens[p]
            <= m.tokens[p],
{
    let post = net.transitions[t as int].post;
    lemma_fresh(post, m.next);
    assert forall|p: int| 0 <= p < net.places && net.inbox.contains(p as nat) implies #[trigger] fire(
        net,
        m,
        t,
        b,
    ).tokens[p] <= m.tokens[p] by {
        assert(post[p] == 0);
        assert forall|id: TokenId| #[trigger] fire(net, m, t, b).tokens[p].contains(id) implies m.tokens[p].contains(
            id,
        ) by {
            assert(!fresh(post, m.next, p).contains(id));
        }
    }
}

/// NET-007: the outputs depend only on the tokens of the binding, not on the order in which it lists them, and
/// they name inbox places, the result and failure places of an effect being different.
pub proof fn lemma_outputs(net: SpecNet, m: SpecMarking, t: nat, b1: SpecBinding, b2: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b1),
        b2.len() == net.places,
        forall|p: int| 0 <= p < net.places ==> (#[trigger] b1[p]).to_set() == b2[p].to_set(),
    ensures
        firing_time(m, b1) == firing_time(m, b2),
        outputs(net, m, t, b1) == outputs(net, m, t, b2),
        forall|i: int|
            0 <= i < outputs(net, m, t, b1).len() ==> match #[trigger] outputs(net, m, t, b1)[i] {
                SpecOutput::Effect { result, failure, .. } => net.inbox.contains(result) && net.inbox.contains(failure)
                    && result != failure,
                SpecOutput::Timer { place, .. } => net.inbox.contains(place),
            },
{
    lemma_firing_time_same(m, b1, b2);
    assert(outputs(net, m, t, b1) =~= outputs(net, m, t, b2));
    let rs = net.transitions[t as int].requests;
    assert forall|i: int| 0 <= i < outputs(net, m, t, b1).len() implies match #[trigger] outputs(net, m, t, b1)[i] {
        SpecOutput::Effect { result, failure, .. } => net.inbox.contains(result) && net.inbox.contains(failure)
            && result != failure,
        SpecOutput::Timer { place, .. } => net.inbox.contains(place),
    } by {
        assert(request_ok(net, rs[i]));
    }
}

/// NET-008: the time of a firing is the latest timestamp it consumes (or the start time if it consumes nothing); the
/// produced tokens carry it, the other tokens keep their timestamps, and the start time is kept. That consumed tokens
/// lose their timestamp follows from `is_marking` of the result (`lemma_fire_fresh`).
pub proof fn lemma_fire_times(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        fire(net, m, t, b).start == m.start,
        forall|p: int, i: int| 0 <= p < net.places && 0 <= i < b[p].len() ==> m.time[#[trigger] b[p][i]] <= firing_time(
            m,
            b,
        ),
        (forall|p: int| 0 <= p < net.places ==> (#[trigger] b[p]).len() == 0) ==> firing_time(m, b) == m.start,
        (exists|p: int| 0 <= p < net.places && (#[trigger] b[p]).len() > 0) ==> exists|p: int, i: int|
            0 <= p < net.places && 0 <= i < b[p].len() && firing_time(m, b) == m.time[#[trigger] b[p][i]],
        forall|p: int, id: TokenId|
            0 <= p < net.places && #[trigger] fresh(net.transitions[t as int].post, m.next, p).contains(id) ==> fire(
                net,
                m,
                t,
                b,
            ).time[id] == firing_time(m, b),
        forall|p: int, id: TokenId|
            0 <= p < net.places && #[trigger] fire(net, m, t, b).tokens[p].contains(id) && id < m.next ==> fire(
                net,
                m,
                t,
                b,
            ).time[id] == m.time[id],
{
    let post = net.transitions[t as int].post;
    let m2 = fire(net, m, t, b);
    lemma_firing_time(m, b);
    lemma_fresh(post, m.next);
    lemma_union_all(m2.tokens);
    assert forall|p: int, id: TokenId|
        0 <= p < net.places && #[trigger] fresh(post, m.next, p).contains(id) implies m2.time[id] == firing_time(
        m,
        b,
    ) by {
        assert(m2.tokens[p].contains(id));
        assert(union_all(m2.tokens).contains(id));
    }
    assert forall|p: int, id: TokenId|
        0 <= p < net.places && #[trigger] m2.tokens[p].contains(id) && id < m.next implies m2.time[id]
            == m.time[id] by {
        assert(union_all(m2.tokens).contains(id));
    }
}

/// NET-009, NET-005: writing into an inbox place adds exactly the token `m.next` with timestamp `time` to place `p`.
pub proof fn lemma_write_inbox(net: SpecNet, m: SpecMarking, p: nat, time: Time)
    requires
        well_formed(net),
        is_marking(net, m),
        p < net.places,
        net.inbox.contains(p),
    ensures
        is_marking(net, write_inbox(net, m, p, time)),
        write_inbox(net, m, p, time).next == m.next + 1,
        write_inbox(net, m, p, time).start == m.start,
        write_inbox(net, m, p, time).tokens[p as int] == m.tokens[p as int].insert(m.next),
        forall|q: int|
            0 <= q < net.places && q != p ==> #[trigger] write_inbox(net, m, p, time).tokens[q] == m.tokens[q],
        write_inbox(net, m, p, time).time[m.next] == time,
        forall|q: int, id: TokenId| 0 <= q < net.places && #[trigger] m.tokens[q].contains(id) ==> write_inbox(
            net,
            m,
            p,
            time,
        ).time[id] == m.time[id],
{
    let m2 = write_inbox(net, m, p, time);
    assert forall|q: int, id: TokenId|
        0 <= q < m2.tokens.len() && #[trigger] m2.tokens[q].contains(id) implies id < m2.next by {
        if q != p || id != m.next {
            assert(m.tokens[q].contains(id));
        }
    }
    assert forall|q: int, r: int|
        0 <= q < m2.tokens.len() && 0 <= r < m2.tokens.len() && q != r implies #[trigger] m2.tokens[q].disjoint(
        #[trigger] m2.tokens[r],
    ) by {
        assert(m.tokens[q].disjoint(m.tokens[r]));
        assert forall|id: TokenId| m2.tokens[q].contains(id) implies !m2.tokens[r].contains(id) by {
            if m.tokens[q].contains(id) {
                assert(id < m.next);
            } else if m.tokens[r].contains(id) {
                assert(id < m.next);
            }
        }
    }
    lemma_union_all(m.tokens);
    lemma_union_all(m2.tokens);
    assert(m2.time.dom() =~= union_all(m2.tokens)) by {
        assert forall|id: TokenId| m2.time.dom().contains(id) <==> union_all(m2.tokens).contains(id) by {
            if union_all(m2.tokens).contains(id) {
                let q = choose|q: int| 0 <= q < m2.tokens.len() && #[trigger] m2.tokens[q].contains(id);
                if id != m.next {
                    assert(m.tokens[q].contains(id));
                }
            }
            if m2.time.dom().contains(id) {
                if id == m.next {
                    assert(m2.tokens[p as int].contains(id));
                } else {
                    let q = choose|q: int| 0 <= q < m.tokens.len() && #[trigger] m.tokens[q].contains(id);
                    assert(m2.tokens[q].contains(id));
                }
            }
        }
    }
    assert forall|q: int, id: TokenId| 0 <= q < net.places && #[trigger] m.tokens[q].contains(id) implies m2.time[id]
        == m.time[id] by {
        assert(id < m.next);
    }
}

// ---- NET-010, NET-011 ----

/// NET-010: resetting the places `ws` of a marking yields a marking in which those places are empty, the others keep
/// their tokens and the remaining tokens keep their timestamps.
pub proof fn lemma_reset_marking(net: SpecNet, m: SpecMarking, ws: Set<nat>)
    requires
        is_marking(net, m),
    ensures
        is_marking(net, reset_marking(m, ws)),
        forall|p: int| 0 <= p < net.places ==> #[trigger] reset_marking(m, ws).tokens[p] == if ws.contains(p as nat) {
            Set::<TokenId>::empty()
        } else {
            m.tokens[p]
        },
        forall|id: TokenId|
            #[trigger] reset_marking(m, ws).time.contains_key(id) ==> reset_marking(m, ws).time[id] == m.time[id],
        reset_marking(m, ws).start == m.start,
        reset_marking(m, ws).next == m.next,
{
    let w = reset_marking(m, ws);
    lemma_union_all(m.tokens);
    lemma_union_all(w.tokens);
    assert forall|p: int, q: int|
        0 <= p < w.tokens.len() && 0 <= q < w.tokens.len() && p != q implies #[trigger] w.tokens[p].disjoint(
        #[trigger] w.tokens[q],
    ) by {
        assert(m.tokens[p].disjoint(m.tokens[q]));
    }
    assert(w.time.dom() =~= union_all(w.tokens)) by {
        assert forall|id: TokenId| #[trigger] union_all(w.tokens).contains(id) implies m.time.dom().contains(id) by {
            let p = choose|p: int| 0 <= p < w.tokens.len() && #[trigger] w.tokens[p].contains(id);
            assert(m.tokens[p].contains(id));
        }
    }
}

/// NET-003, NET-010: a firing with reset places yields a marking; the reset places are empty, the others hold what
/// `fire` puts there, the remaining tokens keep the timestamps of `fire`, and the start time and the next id are those
/// of `fire`.
pub proof fn lemma_fire_reset(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        is_marking(net, fire_reset(net, m, t, b)),
        forall|p: int| 0 <= p < net.places ==> #[trigger] fire_reset(net, m, t, b).tokens[p] == if net.transitions[
            t as int].reset.contains(p as nat) {
            Set::<TokenId>::empty()
        } else {
            fire(net, m, t, b).tokens[p]
        },
        forall|id: TokenId| #[trigger] fire_reset(net, m, t, b).time.contains_key(id) ==> fire_reset(
            net, m, t, b).time[id] == fire(net, m, t, b).time[id],
        fire_reset(net, m, t, b).start == m.start,
        fire_reset(net, m, t, b).next == fire(net, m, t, b).next,
{
    let ws = net.transitions[t as int].reset;
    lemma_fire_fresh(net, m, t, b);
    lemma_reset_marking(net, fire(net, m, t, b), ws.to_set());
    ws.to_set_ensures();
}

/// NET-010, NET-011: a transition without reset places fires exactly as `fire`.
pub proof fn lemma_fire_without_reset(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
        net.transitions[t as int].reset.len() == 0,
    ensures
        fire_reset(net, m, t, b) == fire(net, m, t, b),
{
    let f = fire(net, m, t, b);
    let g = fire_reset(net, m, t, b);
    lemma_fire_fresh(net, m, t, b);
    lemma_fire_reset(net, m, t, b);
    assert(g.tokens =~= f.tokens);
    assert(g.time =~= f.time);
}

/// NET-010: a firing adds no token to a place that its transition has no arc into.
pub proof fn lemma_fire_spares_unfed(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        forall|p: int|
            0 <= p < net.places && net.transitions[t as int].post[p] == 0 ==> #[trigger] fire(net, m, t, b).tokens[p]
                == m.tokens[p].difference(b[p].to_set()),
{
    let post = net.transitions[t as int].post;
    lemma_fresh(post, m.next);
    assert forall|p: int| 0 <= p < net.places && post[p] == 0 implies #[trigger] fire(net, m, t, b).tokens[p]
        == m.tokens[p].difference(b[p].to_set()) by {
        assert(fresh(post, m.next, p) =~= Set::<TokenId>::empty());
        assert(fire(net, m, t, b).tokens[p] =~= m.tokens[p].difference(b[p].to_set()));
    }
}

/// NET-010, NET-011: the reset places are empty after a firing, the other places hold what `fire` puts there, and a
/// place that the transition does not touch is unchanged.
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
{
    lemma_fire_reset(net, m, t, b);
    lemma_fire_spares_unfed(net, m, t, b);
    assert forall|p: int|
        0 <= p < net.places && !net.transitions[t as int].reset.contains(p as nat)
            && net.transitions[t as int].pre[p] == 0 && net.transitions[t as int].post[p]
            == 0 implies #[trigger] fire_reset(net, m, t, b).tokens[p] == m.tokens[p] by {
        assert(b[p].len() == 0);
        assert(b[p].to_set() =~= Set::<TokenId>::empty());
        assert(m.tokens[p].difference(b[p].to_set()) =~= m.tokens[p]);
    }
}

/// NET-011: a reset never adds a token.
pub proof fn lemma_reset_shrinks(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        token_count(fire_reset(net, m, t, b)) <= token_count(fire(net, m, t, b)),
        token_count(fire_reset(net, m, t, b)) <= token_count(m) + total(net.transitions[t as int].post),
{
    broadcast use range_set_properties;

    let post = net.transitions[t as int].post;
    let f = fire(net, m, t, b);
    let g = fire_reset(net, m, t, b);
    lemma_fire_reset(net, m, t, b);
    lemma_fresh(post, m.next);
    lemma_union_all(m.tokens);
    lemma_union_all(f.tokens);
    lemma_union_all(g.tokens);
    let fresh_ids = Set::range(m.next, m.next + total(post));
    let bound = union_all(m.tokens).union(fresh_ids);
    assert(union_all(g.tokens).subset_of(union_all(f.tokens))) by {
        assert forall|id: TokenId| union_all(g.tokens).contains(id) implies #[trigger] union_all(f.tokens).contains(
            id,
        ) by {
            let q = choose|q: int| 0 <= q < g.tokens.len() && #[trigger] g.tokens[q].contains(id);
            assert(f.tokens[q].contains(id));
        }
    }
    assert(union_all(f.tokens).subset_of(bound)) by {
        assert forall|id: TokenId| union_all(f.tokens).contains(id) implies #[trigger] bound.contains(id) by {
            let q = choose|q: int| 0 <= q < f.tokens.len() && #[trigger] f.tokens[q].contains(id);
            if m.tokens[q].contains(id) {
                assert(union_all(m.tokens).contains(id));
            } else {
                assert(fresh(post, m.next, q).contains(id));
            }
        }
    }
    lemma_len_subset(union_all(g.tokens), union_all(f.tokens));
    lemma_len_subset(union_all(f.tokens), bound);
    lemma_len_union(union_all(m.tokens), fresh_ids);
}

/// NET-005, NET-011: a reset issues no id and frees none: the next id is that of `fire`, and every token that is left
/// is an old one or one that the firing issued.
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
{
    let post = net.transitions[t as int].post;
    let f = fire(net, m, t, b);
    let g = fire_reset(net, m, t, b);
    lemma_fire_reset(net, m, t, b);
    lemma_union_all(m.tokens);
    lemma_union_all(g.tokens);
    let s = Seq::new(net.places, |q: int| fresh(post, m.next, q));
    lemma_union_all(s);
    assert forall|id: TokenId| union_all(g.tokens).contains(id) implies union_all(m.tokens).contains(id)
        || #[trigger] issued(net, m, SpecEntry::Fire { transition: t, binding: b }).contains(id) by {
        let q = choose|q: int| 0 <= q < g.tokens.len() && #[trigger] g.tokens[q].contains(id);
        assert(f.tokens[q].contains(id));
        if !m.tokens[q].contains(id) {
            assert(fresh(post, m.next, q).contains(id));
            assert(s[q].contains(id));
        }
    }
}

// ---- FIRE-004 ----

/// FIRE-004, NET-010: if the journal of an instance replays to its live marking `m`, then after a firing (with its
/// reset places emptied) the journal extended by the entry of that firing replays to the new live marking. With
/// `replay(net, counts, start, [])` equal to `Some(initial(counts, start))`, every live marking reached by firings and
/// inbox writes is the replay of its journal.
pub proof fn lemma_replay_extends(
    net: SpecNet,
    counts: Seq<nat>,
    start: Time,
    j: Seq<SpecEntry>,
    m: SpecMarking,
    t: nat,
    b: SpecBinding,
)
    requires
        replay(net, counts, start, j) == Some(m),
        enabled_by(net, m, t, b),
    ensures
        replay(net, counts, start, j.push(SpecEntry::Fire { transition: t, binding: b })) == Some(
            fire_reset(net, m, t, b),
        ),
{
    let j2 = j.push(SpecEntry::Fire { transition: t, binding: b });
    assert(j2.drop_last() =~= j);
}

/// FIRE-004: ... and by a token written into an inbox place.
pub proof fn lemma_replay_extends_inbox(
    net: SpecNet,
    counts: Seq<nat>,
    start: Time,
    j: Seq<SpecEntry>,
    m: SpecMarking,
    p: nat,
    time: Time,
)
    requires
        replay(net, counts, start, j) == Some(m),
        p < net.places,
        net.inbox.contains(p),
    ensures
        replay(net, counts, start, j.push(SpecEntry::Inbox { place: p, time })) == Some(write_inbox(net, m, p, time)),
{
    let j2 = j.push(SpecEntry::Inbox { place: p, time });
    assert(j2.drop_last() =~= j);
}

/// One step yields a marking with the same start time, and `next` never decreases.
proof fn lemma_step_is_marking(net: SpecNet, m: SpecMarking, e: SpecEntry)
    requires
        well_formed(net),
        is_marking(net, m),
    ensures
        step(net, m, e) matches Some(m2) ==> is_marking(net, m2) && m.next <= m2.next && m2.start == m.start,
{
    match e {
        SpecEntry::Fire { transition, binding } => {
            if enabled_by(net, m, transition, binding) {
                lemma_fire_fresh(net, m, transition, binding);
                lemma_fire_reset(net, m, transition, binding);
            }
        },
        SpecEntry::Inbox { place, time } => {
            if place < net.places && net.inbox.contains(place) {
                lemma_write_inbox(net, m, place, time);
            }
        },
    }
}

/// Replay from a marking yields a marking with the same start time, and `next` never decreases.
proof fn lemma_replay_from_is_marking(net: SpecNet, m: SpecMarking, j: Seq<SpecEntry>)
    requires
        well_formed(net),
        is_marking(net, m),
    ensures
        replay_from(net, Some(m), j) matches Some(m2) ==> is_marking(net, m2) && m.next <= m2.next && m2.start
            == m.start,
    decreases j.len(),
{
    if j.len() > 0 {
        lemma_replay_from_is_marking(net, m, j.drop_last());
        let s = replay_from(net, Some(m), j.drop_last());
        if s is Some {
            lemma_step_is_marking(net, s.unwrap(), j.last());
        }
    }
}

/// FIRE-004, NET-005: whatever a journal replays to is a marking with the start time of the instance, and its `next`
/// never falls below the start.
pub proof fn lemma_replay_is_marking(net: SpecNet, counts: Seq<nat>, start: Time, j: Seq<SpecEntry>)
    requires
        well_formed(net),
        counts.len() == net.places,
    ensures
        replay(net, counts, start, j) matches Some(m) ==> is_marking(net, m) && total(counts) <= m.next && m.start
            == start,
{
    lemma_initial_is_marking(net, counts, start);
    lemma_replay_from_is_marking(net, initial(counts, start), j);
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

/// One step of a replayed prefix: the shorter prefix replays too, and entry `i` is a step from it.
pub proof fn lemma_prefix_step(net: SpecNet, counts: Seq<nat>, start: Time, j: Seq<SpecEntry>, i: int)
    requires
        0 <= i < j.len(),
        replay(net, counts, start, j.subrange(0, i + 1)) is Some,
    ensures
        replay(net, counts, start, j.subrange(0, i)) is Some,
        step(net, replay(net, counts, start, j.subrange(0, i)).unwrap(), j[i]) == replay(
            net,
            counts,
            start,
            j.subrange(0, i + 1),
        ),
{
    assert(j.subrange(0, i + 1).drop_last() =~= j.subrange(0, i));
    assert(j.subrange(0, i + 1).last() == j[i]);
}

/// Along a replayed journal, `next` never decreases.
pub proof fn lemma_next_mono(
    net: SpecNet,
    counts: Seq<nat>,
    start: Time,
    j: Seq<SpecEntry>,
    i: int,
    k: int,
)
    requires
        well_formed(net),
        counts.len() == net.places,
        0 <= i <= k <= j.len(),
        replay(net, counts, start, j.subrange(0, k)) is Some,
    ensures
        replay(net, counts, start, j.subrange(0, i)) is Some,
        replay(net, counts, start, j.subrange(0, i)).unwrap().next <= replay(
            net,
            counts,
            start,
            j.subrange(0, k),
        ).unwrap().next,
    decreases k - i,
{
    if i < k {
        lemma_prefix_step(net, counts, start, j, k - 1);
        let m = replay(net, counts, start, j.subrange(0, k - 1)).unwrap();
        lemma_replay_is_marking(net, counts, start, j.subrange(0, k - 1));
        lemma_step_is_marking(net, m, j[k - 1]);
        lemma_next_mono(net, counts, start, j, i, k - 1);
    }
}

/// NET-005, NET-009: the ids that entry `k` of a journal issues, by a firing or by an inbox entry, were never held by
/// a token of the instance before: not in the initial marking and not in the marking after any prefix `0..i` with
/// `i <= k`. Consumed tokens are covered too, since every token lies in some earlier marking.
pub proof fn lemma_ids_never_reused(
    net: SpecNet,
    counts: Seq<nat>,
    start: Time,
    j: Seq<SpecEntry>,
    i: int,
    k: int,
    p: int,
    id: TokenId,
)
    requires
        well_formed(net),
        counts.len() == net.places,
        replay(net, counts, start, j) is Some,
        0 <= i <= k < j.len(),
        0 <= p < net.places,
        replay(net, counts, start, j.subrange(0, i)) is Some,
        replay(net, counts, start, j.subrange(0, i)).unwrap().tokens[p].contains(id),
    ensures
        replay(net, counts, start, j.subrange(0, k)) is Some,
        !issued(net, replay(net, counts, start, j.subrange(0, k)).unwrap(), j[k]).contains(id),
{
    if replay(net, counts, start, j.subrange(0, k + 1)) is None {
        lemma_replay_prefix_none(net, Some(initial(counts, start)), j, k + 1);
    }
    lemma_prefix_step(net, counts, start, j, k);
    lemma_next_mono(net, counts, start, j, i, k);
    lemma_replay_is_marking(net, counts, start, j.subrange(0, i));
    let mk = replay(net, counts, start, j.subrange(0, k)).unwrap();
    match j[k] {
        SpecEntry::Fire { transition, binding } => {
            let post = net.transitions[transition as int].post;
            assert(post.len() == net.places);
            lemma_fresh(post, mk.next);
            let s = Seq::new(net.places, |q: int| fresh(post, mk.next, q));
            lemma_union_all(s);
            if union_all(s).contains(id) {
                let q = choose|q: int| 0 <= q < s.len() && #[trigger] s[q].contains(id);
                assert(fresh(post, mk.next, q).contains(id));
            }
        },
        SpecEntry::Inbox { .. } => {},
    }
}

} // verus!
