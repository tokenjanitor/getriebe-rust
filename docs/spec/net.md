# Net layer

A marking holds, for each place, a set of token ids; for each token a timestamp; the start time of the process
instance; and the lowest id not issued yet. A binding names, for each place, the tokens a firing consumes. A binding
enables a transition if it names, for each place, exactly as many distinct tokens of that place as the arc weight
requires; a transition is enabled if such a binding exists. Firing removes the bound tokens and issues the ids of the
produced tokens as one consecutive block, starting at the lowest unused id and going place by place. Besides the new
marking, a firing hands the requests of its transition to the shell (effects and timers, NET-007). The other change of a
marking is a token written into an inbox place from outside (NET-009). The journal records both kinds of change;
replaying it from the initial marking repeats them. The formal definitions are in
[spec.rs](../../crates/statur-core/src/spec.rs), the statements in [proofs.rs](../../crates/statur-core/src/proofs.rs).
For inbox places, requests and timestamps (NET-006 to NET-009) the statements are given at the end of this page first;
the formal definitions follow with their proofs.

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
  and one for its failure; a timer request names an inbox place and a duration. A firing hands over one output per
  request of its transition, in the order of the list, and the outputs are determined by the marking, the transition and
  its binding.
- **NET-008** Every token carries a timestamp. The time of a firing is the latest timestamp among the tokens it
  consumes, or the start time of the instance if it consumes none. The tokens a firing produces carry the time of the
  firing, the tokens of the initial marking carry the start time, and the deadline of a timer request is the time of
  the firing plus the duration of the request. The net core reads no clock.
- **NET-009** Writing a token into an inbox place adds one token with a fresh id (as in NET-005) and a given timestamp
  to that place and changes nothing else. Its journal record names the place and the timestamp.

## Statements for inbox places, requests and time

The statements that the proofs of NET-006 to NET-009 and of the extended FIRE-004 establish, as Verus signatures. The
proofs replace this section by references into [proofs.rs](../../crates/statur-core/src/proofs.rs).

Changed and new definitions in `spec.rs` (bodies left out where the comment gives them):

```rust
/// Time of the injected clock in milliseconds; the net core only compares and adds.
pub type Time = nat;

pub enum SpecRequest {
    /// An effect: its result enters place `result`, its failure place `failure`.
    Effect { result: nat, failure: nat },
    /// A timer: its token enters place `place` at the deadline.
    Timer { place: nat, duration: nat },
}

pub struct SpecTransition { pub pre: Seq<nat>, pub post: Seq<nat>, pub requests: Seq<SpecRequest> }

/// `inbox` holds the inbox places. NET-006
pub struct SpecNet { pub places: nat, pub inbox: Set<nat>, pub transitions: Seq<SpecTransition> }

/// `time` gives the timestamp of every token, `start` the start time of the instance. NET-008
pub struct SpecMarking { pub tokens: Seq<Set<TokenId>>, pub time: Map<TokenId, Time>, pub start: Time, pub next: TokenId }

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

/// In addition to M1: every inbox place is a place, no transition has `post[p] > 0` for an inbox place `p`, and every
/// request names inbox places only. NET-006
pub open spec fn well_formed(net: SpecNet) -> bool;

/// In addition to M1: every token of the marking has a timestamp (`m.time.contains_key(id)`).
pub open spec fn is_marking(net: SpecNet, m: SpecMarking) -> bool;

/// The latest `m.time[id]` over the ids of `b`, or `m.start` if `b` names none. NET-008
pub open spec fn firing_time(m: SpecMarking, b: SpecBinding) -> Time;

/// As in M1; in addition every fresh id gets the timestamp `firing_time(m, b)`, and `start` is kept.
pub open spec fn fire(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding) -> SpecMarking;

/// One output per request of `t`, in order; a timer's deadline is `firing_time(m, b) + duration`. NET-007
pub open spec fn outputs(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding) -> Seq<SpecOutput>;

/// Adds the token `m.next` with timestamp `time` to place `p`; `next` grows by one. NET-009
pub open spec fn write_inbox(net: SpecNet, m: SpecMarking, p: nat, time: Time) -> SpecMarking;

/// As in M1, with every token stamped `start`.
pub open spec fn initial(counts: Seq<nat>, start: Time) -> SpecMarking;

/// As in M1, over both kinds of entry: an `Inbox` entry replays as `write_inbox` if `place` is an inbox place, and
/// otherwise the journal does not fit the net.
pub open spec fn replay(net: SpecNet, counts: Seq<nat>, start: Time, j: Seq<SpecEntry>) -> Option<SpecMarking>;
```

The statements of M1 stay and are proven again over the changed definitions; `initial` and `replay` take the start
time, `lemma_initial_is_marking` also ensures that every token of the initial marking carries `start`, and
`lemma_ids_never_reused` covers the id an inbox entry issues as well as the block of a firing. New statements:

```rust
/// NET-006: a firing never adds a token to an inbox place.
pub proof fn lemma_fire_spares_inbox(net: SpecNet, m: SpecMarking, t: nat, b: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b),
    ensures
        forall|p: int| 0 <= p < net.places && net.inbox.contains(p as nat) ==> #[trigger] fire(net, m, t, b).tokens[p]
            <= m.tokens[p];

/// NET-007: one output per request, in order, naming inbox places; a timer's deadline is the time of the firing plus
/// its duration. The outputs depend only on the tokens of the binding, not on the order in which it lists them.
pub proof fn lemma_outputs(net: SpecNet, m: SpecMarking, t: nat, b1: SpecBinding, b2: SpecBinding)
    requires
        well_formed(net),
        is_marking(net, m),
        enabled_by(net, m, t, b1),
        b2.len() == net.places,
        forall|p: int| 0 <= p < net.places ==> (#[trigger] b1[p]).to_set() == b2[p].to_set(),
    ensures
        outputs(net, m, t, b1) == outputs(net, m, t, b2),
        outputs(net, m, t, b1).len() == net.transitions[t as int].requests.len(),
        forall|i: int|
            0 <= i < outputs(net, m, t, b1).len() ==> match (net.transitions[t as int].requests[i], #[trigger] outputs(
                net,
                m,
                t,
                b1,
            )[i]) {
                (SpecRequest::Effect { result, failure }, SpecOutput::Effect { index, result: r, failure: f }) => index
                    == i && r == result && f == failure && net.inbox.contains(r) && net.inbox.contains(f),
                (SpecRequest::Timer { place, duration }, SpecOutput::Timer { index, place: q, deadline }) => index == i
                    && q == place && deadline == firing_time(m, b1) + duration && net.inbox.contains(q),
                _ => false,
            };

/// NET-008: the time of a firing is the latest timestamp it consumes (or the start time if it consumes nothing); the
/// produced tokens carry it, the other tokens keep their timestamps, and the start time is kept.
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
            ).time[id] == m.time[id];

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
        forall|q: int| 0 <= q < net.places && q != p ==> #[trigger] write_inbox(net, m, p, time).tokens[q] == m.tokens[q],
        write_inbox(net, m, p, time).time[m.next] == time,
        forall|q: int, id: TokenId| 0 <= q < net.places && #[trigger] m.tokens[q].contains(id) ==> write_inbox(
            net,
            m,
            p,
            time,
        ).time[id] == m.time[id];

/// FIRE-004: replay extends by a firing ...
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
        replay(net, counts, start, j.push(SpecEntry::Fire { transition: t, binding: b })) == Some(fire(net, m, t, b));

/// ... and by a token written into an inbox place.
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
        replay(net, counts, start, j.push(SpecEntry::Inbox { place: p, time })) == Some(write_inbox(net, m, p, time));
```

The net-core part of FIRE-009 needs no statement of its own: by NET-007 and FIRE-004 the outputs at a journal position
are determined by the replayed prefix, so the shell can derive every outbox entry with its id from the journal. The
executable functions (`Marking::fire`, a new `Marking::write_inbox`, `Marking::replay`) are proven against these
definitions as in M1; a timestamp or deadline above the range of `u64` is an error at run time, not a precondition.
