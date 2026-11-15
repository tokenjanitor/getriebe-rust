//! Abstract semantics of the net core, over unbounded numbers and finite sets.
//!
//! This module is the specification: the executable code in `net.rs` is proven against these definitions, and the
//! statements in `proofs.rs` are about them. Everything here is `spec` and erased by a normal build.

use vstd::prelude::*;

verus! {

/// Identity of a token. Ids are issued in increasing order and never reused within a process instance.
pub type TokenId = nat;

/// Time of the injected clock in milliseconds; the net core only compares and adds. NET-008
pub type Time = nat;

/// A request of a transition, handed to the shell when the transition fires. NET-007
pub enum SpecRequest {
    /// An effect: its result enters place `result`, its failure place `failure`.
    Effect { result: nat, failure: nat },
    /// A timer: its token enters place `place` at the deadline.
    Timer { place: nat, duration: nat },
}

/// A transition: `pre[p]` is the weight of the arc from place `p`, `post[p]` the weight of the arc to place `p`
/// (0 means no arc), `requests` the requests a firing hands to the shell, in order, and `reset` the places that a
/// firing empties.
pub struct SpecTransition {
    pub pre: Seq<nat>,
    pub post: Seq<nat>,
    pub requests: Seq<SpecRequest>,
    /// The places that a firing empties: inbox places, ordinary places or both. NET-010
    pub reset: Seq<nat>,
}

/// A net with the places `0..places` and the transitions `0..transitions.len()`; `inbox` holds the inbox places.
/// NET-001, NET-006
pub struct SpecNet {
    pub places: nat,
    pub inbox: Set<nat>,
    pub transitions: Seq<SpecTransition>,
}

/// A marking: the set of tokens in each place, the timestamp of every token, the start time of the instance, and the
/// lowest id that has not been issued yet. NET-001, NET-008
pub struct SpecMarking {
    pub tokens: Seq<Set<TokenId>>,
    pub time: Map<TokenId, Time>,
    pub start: Time,
    pub next: TokenId,
}

/// A binding: for each place, the tokens a firing consumes from it.
pub type SpecBinding = Seq<Seq<TokenId>>;

/// What a firing hands to the shell for request `index` of its transition. NET-007
pub enum SpecOutput {
    Effect { index: nat, result: nat, failure: nat },
    Timer { index: nat, place: nat, deadline: Time },
}

/// A journal entry: a firing, or a token written into an inbox place. FIRE-004, NET-009
pub enum SpecEntry {
    Fire { transition: nat, binding: SpecBinding },
    Inbox { place: nat, time: Time },
}

/// A request names inbox places only, and the result and failure places of an effect differ. NET-007
pub open spec fn request_ok(net: SpecNet, r: SpecRequest) -> bool {
    match r {
        SpecRequest::Effect { result, failure } => net.inbox.contains(result) && net.inbox.contains(failure)
            && result != failure,
        SpecRequest::Timer { place, .. } => net.inbox.contains(place),
    }
}

/// Whether request `r` answers into place `p`: the result or failure place of an effect, the place of a timer.
/// NET-007, NET-010
pub open spec fn answers_into(r: SpecRequest, p: nat) -> bool {
    match r {
        SpecRequest::Effect { result, failure } => p == result || p == failure,
        SpecRequest::Timer { place, .. } => p == place,
    }
}

/// A transition's reset places: places of the net, named once, none with an arc from the transition, none answered
/// into by one of its requests. Inbox places satisfy the arc condition already (NET-006). NET-010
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

/// Every transition has one weight per place, every inbox place is a place, no transition has an arc into an inbox
/// place, and every request names inbox places only. The reset places of a transition satisfy `reset_ok`: they are
/// places of the net, named once, without an arc from the transition, and none that one of its own requests answers
/// into (a firing does not take back what it asks for). NET-006, NET-007, NET-010
pub open spec fn well_formed(net: SpecNet) -> bool {
    &&& forall|p: nat| #[trigger] net.inbox.contains(p) ==> p < net.places
    &&& forall|t: int|
        0 <= t < net.transitions.len() ==> {
            &&& (#[trigger] net.transitions[t]).pre.len() == net.places
            &&& net.transitions[t].post.len() == net.places
            &&& forall|p: int|
                0 <= p < net.places && net.inbox.contains(p as nat) ==> #[trigger] net.transitions[t].post[p] == 0
            &&& forall|i: int|
                0 <= i < net.transitions[t].requests.len() ==> request_ok(
                    net,
                    #[trigger] net.transitions[t].requests[i],
                )
            &&& reset_ok(net, net.transitions[t])
        }
}

/// The union of the sets `s[p]`.
pub open spec fn union_all(s: Seq<Set<TokenId>>) -> Set<TokenId>
    decreases s.len(),
{
    if s.len() == 0 {
        Set::empty()
    } else {
        union_all(s.drop_last()).union(s.last())
    }
}

/// A marking of `net`: one set per place, every token lies in exactly one place, every id is below `next`, and the
/// timestamps are those of the live tokens. NET-001, NET-008
pub open spec fn is_marking(net: SpecNet, m: SpecMarking) -> bool {
    &&& m.tokens.len() == net.places
    &&& forall|p: int, id: TokenId| 0 <= p < m.tokens.len() && #[trigger] m.tokens[p].contains(id) ==> id < m.next
    &&& forall|p: int, q: int|
        0 <= p < m.tokens.len() && 0 <= q < m.tokens.len() && p != q ==> #[trigger] m.tokens[p].disjoint(
            #[trigger] m.tokens[q],
        )
    &&& m.time.dom() == union_all(m.tokens)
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

/// The ids a binding names, place after place.
pub open spec fn consumed(b: SpecBinding) -> Seq<TokenId>
    decreases b.len(),
{
    if b.len() == 0 {
        Seq::empty()
    } else {
        consumed(b.drop_last()) + b.last()
    }
}

/// The latest `time[id]` over the ids `ids`, or `none` if there are none.
pub open spec fn latest(time: Map<TokenId, Time>, ids: Seq<TokenId>, none: Time) -> Time
    decreases ids.len(),
{
    if ids.len() == 0 {
        none
    } else {
        let before = latest(time, ids.drop_last(), none);
        if ids.len() == 1 || before < time[ids.last()] {
            time[ids.last()]
        } else {
            before
        }
    }
}

/// The time of a firing: the latest timestamp among the tokens of `b`, or `m.start` if `b` names none. NET-008
pub open spec fn firing_time(m: SpecMarking, b: SpecBinding) -> Time {
    latest(m.time, consumed(b), m.start)
}

/// Firing `t` with binding `b`: the bound tokens leave their places and lose their timestamps, `post[p]` new tokens
/// with fresh ids enter each place `p` and carry the time of the firing, and the start time is kept. Defined only for
/// an enabled transition. NET-003, NET-004, NET-008
pub open spec fn fire(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding) -> SpecMarking
    recommends
        enabled_by(net, m, t, b),
{
    let post = net.transitions[t as int].post;
    let tokens = Seq::new(
        net.places,
        |p: int| m.tokens[p].difference(b[p].to_set()).union(fresh(post, m.next, p)),
    );
    let now = firing_time(m, b);
    SpecMarking {
        tokens,
        time: Map::new(
            union_all(tokens),
            |id: TokenId|
                if id < m.next {
                    m.time[id]
                } else {
                    now
                },
        ),
        start: m.start,
        next: m.next + total(post),
    }
}

/// `m` without the tokens of the places in `ws`, and without their timestamps. NET-010
pub open spec fn reset_marking(m: SpecMarking, ws: Set<nat>) -> SpecMarking {
    let tokens = Seq::new(m.tokens.len(), |p: int| if ws.contains(p as nat) { Set::empty() } else { m.tokens[p] });
    SpecMarking { tokens, time: m.time.restrict(union_all(tokens)), start: m.start, next: m.next }
}

/// A firing with its reset places emptied. NET-003, NET-010
pub open spec fn fire_reset(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding) -> SpecMarking {
    reset_marking(fire(net, m, t, b), net.transitions[t as int].reset.to_set())
}

/// The number of tokens of a marking. NET-011
pub open spec fn token_count(m: SpecMarking) -> nat {
    union_all(m.tokens).len()
}

/// The output for request `r` at index `i` of a firing at time `now`. NET-007, NET-008
pub open spec fn output_for(r: SpecRequest, i: nat, now: Time) -> SpecOutput {
    match r {
        SpecRequest::Effect { result, failure } => SpecOutput::Effect { index: i, result, failure },
        SpecRequest::Timer { place, duration } => SpecOutput::Timer { index: i, place, deadline: now + duration },
    }
}

/// One output per request of `t`, in order. NET-007
pub open spec fn outputs(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding) -> Seq<SpecOutput> {
    let rs = net.transitions[t as int].requests;
    Seq::new(rs.len(), |i: int| output_for(rs[i], i as nat, firing_time(m, b)))
}

/// Writing a token into place `p`: the token `m.next` with timestamp `time` enters `p`, and `next` grows by one.
/// NET-009
pub open spec fn write_inbox(net: SpecNet, m: SpecMarking, p: nat, time: Time) -> SpecMarking {
    SpecMarking {
        tokens: m.tokens.update(p as int, m.tokens[p as int].insert(m.next)),
        time: m.time.insert(m.next, time),
        start: m.start,
        next: m.next + 1,
    }
}

/// The initial marking of an instance that starts at `start`: `counts[p]` tokens in place `p`, with the ids `0..`
/// issued place by place, every token stamped `start`. NET-008
pub open spec fn initial(counts: Seq<nat>, start: Time) -> SpecMarking {
    let tokens = Seq::new(counts.len(), |p: int| fresh(counts, 0, p));
    SpecMarking { tokens, time: Map::new(union_all(tokens), |id: TokenId| start), start, next: total(counts) }
}

/// One change of either kind: `fire_reset` for a `Fire` entry that is enabled, `write_inbox` for an `Inbox` entry
/// into an inbox place, otherwise `None` (the entry does not fit the net or the marking).
pub open spec fn step(net: SpecNet, m: SpecMarking, e: SpecEntry) -> Option<SpecMarking> {
    match e {
        SpecEntry::Fire { transition, binding } => if enabled_by(net, m, transition, binding) {
            Some(fire_reset(net, m, transition, binding))
        } else {
            None
        },
        SpecEntry::Inbox { place, time } => if place < net.places && net.inbox.contains(place) {
            Some(write_inbox(net, m, place, time))
        } else {
            None
        },
    }
}

/// The ids that entry `e` issues in `m`: the block of a firing (the union of `fresh(post, m.next, p)` over the
/// places), or `{m.next}` for an inbox entry. NET-005, NET-009
pub open spec fn issued(net: SpecNet, m: SpecMarking, e: SpecEntry) -> Set<TokenId> {
    match e {
        SpecEntry::Fire { transition, .. } => {
            let post = net.transitions[transition as int].post;
            union_all(Seq::new(net.places, |p: int| fresh(post, m.next, p)))
        },
        SpecEntry::Inbox { .. } => set![m.next],
    }
}

/// Replay of journal `j` from marking `m`, entry by entry.
pub open spec fn replay_from(net: SpecNet, m: Option<SpecMarking>, j: Seq<SpecEntry>) -> Option<SpecMarking>
    decreases j.len(),
{
    if j.len() == 0 {
        m
    } else {
        match replay_from(net, m, j.drop_last()) {
            None => None,
            Some(m2) => step(net, m2, j.last()),
        }
    }
}

/// Replay of the journal of an instance from its initial marking. FIRE-004
pub open spec fn replay(net: SpecNet, counts: Seq<nat>, start: Time, j: Seq<SpecEntry>) -> Option<SpecMarking> {
    replay_from(net, Some(initial(counts, start)), j)
}

} // verus!
