//! Token rows: the executable representation of a marking as a sequence of tokens sorted by id, its view as a
//! `SpecMarking`, and the lemmas that connect the two.

#[cfg(verus_only)]
use crate::net::Token;
#[cfg(verus_only)]
use crate::proofs::{lemma_fresh, lemma_offset_mono};
#[cfg(verus_only)]
use crate::spec::*;
use vstd::prelude::*;

verus! {

/// The ids of the tokens in place `p` among the rows `s`.
pub open spec fn ids_in(s: Seq<Token>, p: int) -> Set<TokenId>
    decreases s.len(),
{
    if s.len() == 0 {
        Set::empty()
    } else if s.last().place as int == p {
        ids_in(s.drop_last(), p).insert(s.last().id as nat)
    } else {
        ids_in(s.drop_last(), p)
    }
}

/// The ids of the rows strictly increase.
pub open spec fn sorted(s: Seq<Token>) -> bool {
    forall|a: int, c: int| 0 <= a < c < s.len() ==> #[trigger] s[a].id < #[trigger] s[c].id
}

/// Rows of a marking with `places` places and `next` as the lowest unused id.
pub open spec fn rows_ok(places: usize, s: Seq<Token>, next: u64) -> bool {
    &&& sorted(s)
    &&& forall|i: int| 0 <= i < s.len() ==> (#[trigger] s[i]).id < next && s[i].place < places
}

/// The timestamp of the last row of `s` with id `id` (0 if there is none).
pub open spec fn time_of(s: Seq<Token>, id: TokenId) -> Time
    decreases s.len(),
{
    if s.len() == 0 {
        0
    } else if s.last().id as nat == id {
        s.last().time as nat
    } else {
        time_of(s.drop_last(), id)
    }
}

/// The marking the rows stand for, with the start time `start`.
pub open spec fn rows_view(places: nat, s: Seq<Token>, start: nat, next: nat) -> SpecMarking {
    let tokens = Seq::new(places, |p: int| ids_in(s, p));
    SpecMarking { tokens, time: Map::new(union_all(tokens), |id: TokenId| time_of(s, id)), start, next }
}

/// In sorted rows, the timestamp of an id is that of its row.
pub proof fn lemma_time_of_sorted(s: Seq<Token>, i: int)
    requires
        sorted(s),
        0 <= i < s.len(),
    ensures
        time_of(s, s[i].id as nat) == s[i].time,
    decreases s.len(),
{
    if i < s.len() - 1 {
        assert(s[i].id < s[s.len() - 1].id);
        let d = s.drop_last();
        assert(d[i] == s[i]);
        assert(sorted(d)) by {
            assert forall|a: int, c: int| 0 <= a < c < d.len() implies #[trigger] d[a].id < #[trigger] d[c].id by {
                assert(d[a] == s[a] && d[c] == s[c]);
            }
        }
        lemma_time_of_sorted(d, i);
    }
}

/// Appending a row with id `k.id` sets the timestamp of that id and keeps the others.
pub proof fn lemma_time_of_push(s: Seq<Token>, k: Token, id: TokenId)
    ensures
        time_of(s.push(k), id) == if k.id as nat == id {
            k.time as nat
        } else {
            time_of(s, id)
        },
{
    assert(s.push(k).drop_last() =~= s);
}

/// `time_of` of two concatenated row sequences, for an id without a row in the second.
pub proof fn lemma_time_of_concat(s1: Seq<Token>, s2: Seq<Token>, id: TokenId)
    requires
        forall|i: int| 0 <= i < s2.len() ==> (#[trigger] s2[i]).id as nat != id,
    ensures
        time_of(s1 + s2, id) == time_of(s1, id),
    decreases s2.len(),
{
    if s2.len() == 0 {
        assert(s1 + s2 =~= s1);
    } else {
        let d2 = s2.drop_last();
        assert((s1 + s2).drop_last() =~= s1 + d2);
        assert((s1 + s2).last() == s2[s2.len() - 1]);
        assert forall|i: int| 0 <= i < d2.len() implies (#[trigger] d2[i]).id as nat != id by {
            assert(d2[i] == s2[i]);
        }
        lemma_time_of_concat(s1, d2, id);
    }
}

/// Membership in `ids_in`: an id is there exactly when some row of place `p` carries it.
pub proof fn lemma_ids_in(s: Seq<Token>, p: int)
    ensures
        forall|id: TokenId| #[trigger]
            ids_in(s, p).contains(id) <==> exists|i: int|
                #![trigger s[i]] 0 <= i < s.len() && s[i].place as int == p && s[i].id as nat == id,
    decreases s.len(),
{
    if s.len() > 0 {
        let d = s.drop_last();
        lemma_ids_in(d, p);
        assert forall|id: TokenId| #[trigger]
            ids_in(s, p).contains(id) <==> exists|i: int|
                #![trigger s[i]] 0 <= i < s.len() && s[i].place as int == p && s[i].id as nat == id by {
            if ids_in(s, p).contains(id) {
                if s.last().place as int == p && s.last().id as nat == id {
                    let i = s.len() - 1;
                    assert(s[i] == s.last());
                    assert(0 <= i < s.len() && s[i].place as int == p && s[i].id as nat == id);
                } else {
                    assert(ids_in(d, p).contains(id));
                    let i = choose|i: int| #![trigger d[i]] 0 <= i < d.len() && d[i].place as int == p && d[i].id as nat == id;
                    assert(s[i] == d[i]);
                    assert(0 <= i < s.len() && s[i].place as int == p && s[i].id as nat == id);
                }
            }
            if exists|i: int| #![trigger s[i]] 0 <= i < s.len() && s[i].place as int == p && s[i].id as nat == id {
                let i = choose|i: int| #![trigger s[i]] 0 <= i < s.len() && s[i].place as int == p && s[i].id as nat == id;
                if i < s.len() - 1 {
                    assert(s[i] == d[i]);
                    assert(0 <= i < d.len() && d[i].place as int == p && d[i].id as nat == id);
                    assert(ids_in(d, p).contains(id));
                } else {
                    assert(s[i] == s.last());
                }
            }
        }
    }
}

/// A row of place `p` puts its id into `ids_in(s, p)`.
pub proof fn lemma_ids_in_has(s: Seq<Token>, p: int, i: int)
    requires
        0 <= i < s.len(),
        s[i].place as int == p,
    ensures
        ids_in(s, p).contains(s[i].id as nat),
{
    lemma_ids_in(s, p);
}

/// The row that puts `id` into `ids_in(s, p)`.
pub proof fn lemma_ids_in_index(s: Seq<Token>, p: int, id: TokenId) -> (i: int)
    requires
        ids_in(s, p).contains(id),
    ensures
        0 <= i < s.len(),
        s[i].place as int == p,
        s[i].id as nat == id,
{
    lemma_ids_in(s, p);
    choose|i: int| #![trigger s[i]] 0 <= i < s.len() && s[i].place as int == p && s[i].id as nat == id
}

/// Appending a row adds its id to its place.
pub proof fn lemma_ids_in_push(s: Seq<Token>, k: Token, p: int)
    ensures
        ids_in(s.push(k), p) == if k.place as int == p {
            ids_in(s, p).insert(k.id as nat)
        } else {
            ids_in(s, p)
        },
{
    assert(s.push(k).drop_last() =~= s);
}

/// `ids_in` of the first `i + 1` rows from `ids_in` of the first `i`.
pub proof fn lemma_ids_in_prefix(s: Seq<Token>, i: int, p: int)
    requires
        0 <= i < s.len(),
    ensures
        ids_in(s.subrange(0, i + 1), p) == if s[i].place as int == p {
            ids_in(s.subrange(0, i), p).insert(s[i].id as nat)
        } else {
            ids_in(s.subrange(0, i), p)
        },
{
    assert(s.subrange(0, i + 1) =~= s.subrange(0, i).push(s[i]));
    lemma_ids_in_push(s.subrange(0, i), s[i], p);
}

/// `ids_in` of two concatenated row sequences.
pub proof fn lemma_ids_in_concat(s1: Seq<Token>, s2: Seq<Token>, p: int)
    ensures
        ids_in(s1 + s2, p) == ids_in(s1, p).union(ids_in(s2, p)),
    decreases s2.len(),
{
    if s2.len() == 0 {
        assert(s1 + s2 =~= s1);
        assert(ids_in(s1, p).union(ids_in(s2, p)) =~= ids_in(s1, p));
    } else {
        lemma_ids_in_concat(s1, s2.drop_last(), p);
        assert((s1 + s2).drop_last() =~= s1 + s2.drop_last());
        assert((s1 + s2).last() == s2.last());
        assert(ids_in(s1 + s2, p) =~= ids_in(s1, p).union(ids_in(s2, p)));
    }
}

/// Well-formed rows stand for a marking.
pub proof fn lemma_rows_marking(net: SpecNet, places: usize, s: Seq<Token>, start: nat, next: u64)
    requires
        rows_ok(places, s, next),
        net.places == places as nat,
    ensures
        is_marking(net, rows_view(places as nat, s, start, next as nat)),
{
    let m = rows_view(places as nat, s, start, next as nat);
    assert forall|p: int, id: TokenId| 0 <= p < m.tokens.len() && #[trigger] m.tokens[p].contains(id) implies id
        < m.next by {
        let i = lemma_ids_in_index(s, p, id);
        assert(s[i].id < next);
    }
    assert forall|p: int, q: int|
        0 <= p < m.tokens.len() && 0 <= q < m.tokens.len() && p != q implies #[trigger] m.tokens[p].disjoint(
        #[trigger] m.tokens[q],
    ) by {
        assert forall|id: TokenId| m.tokens[p].contains(id) implies !m.tokens[q].contains(id) by {
            let i = lemma_ids_in_index(s, p, id);
            if m.tokens[q].contains(id) {
                let k = lemma_ids_in_index(s, q, id);
                if i < k {
                    assert(s[i].id < s[k].id);
                } else if k < i {
                    assert(s[k].id < s[i].id);
                }
            }
        }
    }
}

/// Two sorted row sequences with the same rows are equal.
pub proof fn lemma_sorted_eq(s1: Seq<Token>, s2: Seq<Token>)
    requires
        sorted(s1),
        sorted(s2),
        forall|k: Token| s1.contains(k) <==> s2.contains(k),
    ensures
        s1 == s2,
    decreases s1.len() + s2.len(),
{
    if s1.len() == 0 && s2.len() == 0 {
        assert(s1 =~= s2);
    } else if s1.len() == 0 {
        assert(s2.contains(s2[0]));
    } else if s2.len() == 0 {
        assert(s1.contains(s1[0]));
    } else {
        let l1 = s1.last();
        let l2 = s2.last();
        assert(s1.contains(l1));
        assert(s2.contains(l2));
        let i = choose|i: int| 0 <= i < s2.len() && s2[i] == l1;
        let j = choose|j: int| 0 <= j < s1.len() && s1[j] == l2;
        if i < s2.len() - 1 {
            assert(s2[i].id < s2[s2.len() - 1].id);
            if j < s1.len() - 1 {
                assert(s1[j].id < s1[s1.len() - 1].id);
            }
        }
        if j < s1.len() - 1 {
            assert(s1[j].id < s1[s1.len() - 1].id);
        }
        assert(l1 == l2);
        let d1 = s1.drop_last();
        let d2 = s2.drop_last();
        assert forall|k: Token| d1.contains(k) <==> d2.contains(k) by {
            if d1.contains(k) {
                let a = choose|a: int| 0 <= a < d1.len() && d1[a] == k;
                assert(s1[a] == k);
                assert(s1[a].id < s1[s1.len() - 1].id);
                assert(s2.contains(k));
                let c = choose|c: int| 0 <= c < s2.len() && s2[c] == k;
                assert(c != s2.len() - 1);
                assert(d2[c] == k);
            }
            if d2.contains(k) {
                let a = choose|a: int| 0 <= a < d2.len() && d2[a] == k;
                assert(s2[a] == k);
                assert(s2[a].id < s2[s2.len() - 1].id);
                assert(s1.contains(k));
                let c = choose|c: int| 0 <= c < s1.len() && s1[c] == k;
                assert(c != s1.len() - 1);
                assert(d1[c] == k);
            }
        }
        lemma_sorted_eq(d1, d2);
        assert(s1 =~= d1.push(l1));
        assert(s2 =~= d2.push(l2));
    }
}


/// Row `i` of `s` is the `i`-th id issued from `next`, in the place whose block of `w` contains `i`, stamped `time`.
pub open spec fn issued_at(s: Seq<Token>, w: Seq<nat>, next: nat, time: nat, i: int) -> bool {
    &&& s[i].id == next + i
    &&& s[i].place < w.len()
    &&& s[i].time == time
    &&& offset(w, s[i].place as int) <= i < offset(w, s[i].place as int) + w[s[i].place as int]
}

/// The rows issued for weights `w` from `next`, stamped `time`.
pub open spec fn issued_rows(s: Seq<Token>, w: Seq<nat>, next: nat, time: nat) -> bool {
    &&& s.len() == total(w)
    &&& forall|i: int| 0 <= i < s.len() ==> issued_at(s, w, next, time, i)
}

/// Issued rows are sorted, lie in `next .. next + total(w)`, carry `time`, and hold exactly the fresh ids of each
/// place.
pub proof fn lemma_issued(s: Seq<Token>, w: Seq<nat>, next: nat, time: nat)
    requires
        issued_rows(s, w, next, time),
    ensures
        sorted(s),
        forall|i: int| 0 <= i < s.len() ==> next <= (#[trigger] s[i]).id < next + total(w) && s[i].place < w.len()
            && s[i].time == time,
        forall|p: int| 0 <= p < w.len() ==> #[trigger] ids_in(s, p) == fresh(w, next, p),
{
    lemma_fresh(w, next);
    assert forall|a: int, c: int| 0 <= a < c < s.len() implies #[trigger] s[a].id < #[trigger] s[c].id by {
        assert(issued_at(s, w, next, time, a) && issued_at(s, w, next, time, c));
    }
    assert forall|i: int| 0 <= i < s.len() implies next <= (#[trigger] s[i]).id < next + total(w) && s[i].place
        < w.len() && s[i].time == time by {
        assert(issued_at(s, w, next, time, i));
    }
    assert forall|p: int| 0 <= p < w.len() implies #[trigger] ids_in(s, p) == fresh(w, next, p) by {
        assert forall|id: TokenId| #[trigger] ids_in(s, p).contains(id) <==> fresh(w, next, p).contains(id) by {
            if ids_in(s, p).contains(id) {
                let i = lemma_ids_in_index(s, p, id);
                assert(issued_at(s, w, next, time, i));
            }
            if fresh(w, next, p).contains(id) {
                let i = id - next;
                lemma_offset_mono(w, p + 1, w.len() as int);
                assert(issued_at(s, w, next, time, i));
                let q = s[i].place as int;
                if q < p {
                    lemma_offset_mono(w, q + 1, p);
                } else if q > p {
                    lemma_offset_mono(w, p + 1, q);
                }
                lemma_ids_in_has(s, p, i);
            }
        }
        assert(ids_in(s, p) =~= fresh(w, next, p));
    }
}

} // verus!
