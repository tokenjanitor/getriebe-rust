//! The example net: a split, a choice between two branches, a merge and a join.
//!
//! Places: 0 `start`, 1 `a`, 2 `b`, 3 `c`, 4 `d`, 5 `done`. Transitions:
//!
//! | Transition | Consumes | Produces |
//! |---|---|---|
//! | 0 `split` | `start` | `a`, `b` |
//! | 1 `work` | `a` | `c` |
//! | 2 `divide` | `a` | 2 `d` |
//! | 3 `merge` | 2 `d` | `c` |
//! | 4 `join` | `b`, `c` | `done` |
//!
//! From one token in `start`, every maximal run ends with one token in `done`. The net has no inbox places and no
//! requests.

#[cfg(verus_only)]
use crate::net::places_of;
use crate::net::{Net, Transition};
use vstd::prelude::*;

verus! {

/// Number of places of the example net.
pub const PLACES: usize = 6;

/// The place that holds the start token.
pub const START: usize = 0;

/// The place that holds the token at the end of a run.
pub const DONE: usize = 5;

// `vec!` is not supported inside `verus!`.
#[allow(clippy::vec_init_then_push)]
fn row(a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) -> (v: Vec<usize>)
    ensures
        v@ == seq![a, b, c, d, e, f],
{
    let mut v: Vec<usize> = Vec::new();
    v.push(a);
    v.push(b);
    v.push(c);
    v.push(d);
    v.push(e);
    v.push(f);
    assert(v@ =~= seq![a, b, c, d, e, f]);
    v
}

fn transition(pre: Vec<usize>, post: Vec<usize>) -> (t: Transition)
    ensures
        t.pre == pre,
        t.post == post,
        t.requests@.len() == 0,
        t.withdraw@.len() == 0,
{
    Transition { pre, post, requests: Vec::new(), withdraw: Vec::new() }
}

/// The transitions of the example net.
#[allow(clippy::vec_init_then_push)]
pub fn transitions() -> (r: Vec<Transition>)
    ensures
        r@.len() == 5,
        forall|t: int|
            0 <= t < 5 ==> (#[trigger] r@[t]).pre@.len() == PLACES && r@[t].post@.len() == PLACES
                && r@[t].requests@.len() == 0 && r@[t].withdraw@.len() == 0,
{
    let mut r: Vec<Transition> = Vec::new();
    r.push(transition(row(1, 0, 0, 0, 0, 0), row(0, 1, 1, 0, 0, 0)));  // split
    r.push(transition(row(0, 1, 0, 0, 0, 0), row(0, 0, 0, 1, 0, 0)));  // work
    r.push(transition(row(0, 1, 0, 0, 0, 0), row(0, 0, 0, 0, 2, 0)));  // divide
    r.push(transition(row(0, 0, 0, 0, 2, 0), row(0, 0, 0, 1, 0, 0)));  // merge
    r.push(transition(row(0, 0, 1, 1, 0, 0), row(0, 0, 0, 0, 0, 1)));  // join
    r
}

/// The example net. It has no inbox places and no requests.
pub fn net() -> (n: Net) {
    let inbox: Vec<usize> = Vec::new();
    proof {
        let s = places_of(inbox@);
        assert(s =~= Seq::<nat>::empty());
        s.to_set_ensures();
    }
    match Net::new(PLACES, inbox, transitions()) {
        Ok(n) => n,
        // `transitions` has one weight per place, no requests and no withdrawn places, and there are no inbox
        // places, so `Net::new` accepts it.
        Err(_) => vstd::pervasive::unreached(),
    }
}

/// The initial counts: one token in `start`.
pub fn initial_counts() -> (r: Vec<usize>)
    ensures
        r@ == seq![1usize, 0, 0, 0, 0, 0],
{
    row(1, 0, 0, 0, 0, 0)
}

} // verus!
