//! Executable net core over machine integers, proven against `spec.rs`.
//!
//! The shell calls these functions as plain Rust, where `requires` clauses are not checked. Therefore no public
//! function has a `requires`: nets and markings can only be built through checked constructors (their fields are
//! private and a type invariant holds), and everything else is checked at run time and reported as an error.

#[cfg(verus_only)]
use crate::proofs::lemma_union_all;
#[cfg(verus_only)]
use crate::rows::*;
use crate::spec::*;
use vstd::prelude::*;

verus! {

/// Identity of a token.
pub type Id = u64;

/// A timestamp of the injected clock, in milliseconds. NET-008
pub type Timestamp = u64;

/// A request of a transition: an effect with its result and failure place, or a timer with its place and duration.
/// The places are inbox places of the net. NET-007
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Effect { result: usize, failure: usize },
    Timer { place: usize, duration: u64 },
}

/// A transition: one input and one output weight per place, the requests a firing hands to the shell, and the inbox
/// places a firing empties.
// `Clone` serves the shell; verified code does not clone, so the derived impl needs no specification.
#[verifier::allow(autoderive_clone_without_spec)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    pub pre: Vec<usize>,
    pub post: Vec<usize>,
    pub requests: Vec<Request>,
    /// The inbox places that a firing empties, each once. NET-010
    pub withdraw: Vec<usize>,
}

/// A well-formed net. Built by `Net::new`.
#[derive(Debug)]
pub struct Net {
    places: usize,
    inbox: Vec<usize>,
    transitions: Vec<Transition>,
}

/// A token of a marking: its id, the place it lies in and its timestamp. This is also the row the store keeps per
/// token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub id: Id,
    pub place: usize,
    pub time: Timestamp,
}

/// A marking: the tokens sorted by strictly increasing id, the start time of the instance, and the lowest unused id.
/// Built by `Marking::initial`, `Marking::from_parts` or `replay`, changed only by `fire` and `write_inbox`.
#[derive(Debug, PartialEq, Eq)]
pub struct Marking {
    places: usize,
    tokens: Vec<Token>,
    start: Timestamp,
    next: Id,
}

/// For each place, the ids of the tokens a firing consumes from it.
// `Clone` serves the shell; verified code does not clone, so the derived impl needs no specification.
#[verifier::allow(autoderive_clone_without_spec)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub consumed: Vec<Vec<Id>>,
}

/// A journal entry: a firing, or a token written into an inbox place. FIRE-004, NET-009
// `Clone` serves the shell; verified code does not clone, so the derived impl needs no specification.
#[verifier::allow(autoderive_clone_without_spec)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JournalEntry {
    Fire { transition: usize, binding: Binding },
    Inbox { place: usize, time: Timestamp },
}

/// What a firing hands to the shell for request `index` of its transition. NET-007
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Effect { index: usize, result: usize, failure: usize },
    Timer { index: usize, place: usize, deadline: Timestamp },
}

/// What a firing changed: its journal entry (with the consumed tokens), the produced tokens in id order, one output
/// per request of the transition, in order, and the tokens it removed from withdrawn places, in id order (NET-010).
#[derive(Debug, PartialEq, Eq)]
pub struct Firing {
    pub entry: JournalEntry,
    pub produced: Vec<Token>,
    pub outputs: Vec<Output>,
    pub withdrawn: Vec<Token>,
}

/// What writing into an inbox place changed: its journal entry and the new token.
#[derive(Debug, PartialEq, Eq)]
pub struct InboxWrite {
    pub entry: JournalEntry,
    pub token: Token,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetError {
    /// Inbox place number `index` is not a place of the net. NET-006
    InboxPlace { index: usize },
    /// A transition does not have exactly one weight per place.
    WeightCount { transition: usize },
    /// A transition has an arc into an inbox place. NET-006
    ArcIntoInbox { transition: usize, place: usize },
    /// Request `index` of a transition names a place that is not an inbox place, or an effect has the same result and
    /// failure place. NET-007
    Request { transition: usize, index: usize },
    /// Withdrawn place number `index` of a transition is not an inbox place, is listed twice, or is a place that a
    /// request of the same transition answers into. NET-010
    Withdraw { transition: usize, index: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkingError {
    /// The marking or the counts do not have the place count of the net.
    WrongNet,
    /// The token ids are not strictly increasing, not below `next`, or a place index is out of range.
    Malformed,
    /// The initial marking needs more ids than `Id` holds.
    IdsExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FireError {
    /// The transition does not exist, or the binding does not enable it in this marking. NET-003
    NotEnabled,
    /// The firing would issue an id above `Id::MAX`.
    IdsExhausted,
    /// The deadline of a timer request would lie above `Timestamp::MAX`. NET-008
    DeadlineOverflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboxError {
    /// The place is not an inbox place of the net, or the marking does not belong to the net. NET-009
    NotInbox,
    /// The token would need an id above `Id::MAX`.
    IdsExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// The counts do not have the place count of the net.
    WrongNet,
    /// The initial marking needs more ids than `Id` holds.
    InitialIdsExhausted,
    /// Entry `index` does not fit the marking replayed so far: a firing that is not enabled, or a token for a place
    /// that is not an inbox place. The journal does not fit the net.
    DoesNotFit { index: usize },
    /// Entry `index` would issue an id above `Id::MAX`.
    IdsExhausted { index: usize },
}

// ---- Views ----

pub open spec fn weights(v: Seq<usize>) -> Seq<nat> {
    v.map_values(|x: usize| x as nat)
}

/// The places of the list `v`.
pub open spec fn places_of(v: Seq<usize>) -> Seq<nat> {
    v.map_values(|p: usize| p as nat)
}

pub open spec fn ids(v: Seq<Id>) -> Seq<TokenId> {
    v.map_values(|x: Id| x as nat)
}

/// The places of the list `v`, as a set.
pub open spec fn place_set(v: Seq<usize>) -> Set<nat> {
    places_of(v).to_set()
}

impl View for Request {
    type V = SpecRequest;

    open spec fn view(&self) -> SpecRequest {
        match *self {
            Request::Effect { result, failure } => SpecRequest::Effect {
                result: result as nat,
                failure: failure as nat,
            },
            Request::Timer { place, duration } => SpecRequest::Timer { place: place as nat, duration: duration as nat },
        }
    }
}

impl View for Transition {
    type V = SpecTransition;

    open spec fn view(&self) -> SpecTransition {
        SpecTransition {
            pre: weights(self.pre@),
            post: weights(self.post@),
            requests: self.requests@.map_values(|r: Request| r@),
            withdraw: places_of(self.withdraw@),
        }
    }
}

/// The net with these parts.
pub open spec fn spec_net(places: usize, inbox: Seq<usize>, transitions: Seq<Transition>) -> SpecNet {
    SpecNet {
        places: places as nat,
        inbox: place_set(inbox),
        transitions: transitions.map_values(|t: Transition| t@),
    }
}

impl View for Net {
    type V = SpecNet;

    closed spec fn view(&self) -> SpecNet {
        spec_net(self.places, self.inbox@, self.transitions@)
    }
}

impl View for Marking {
    type V = SpecMarking;

    closed spec fn view(&self) -> SpecMarking {
        rows_view(self.places as nat, self.tokens@, self.start as nat, self.next as nat)
    }
}

impl View for Binding {
    type V = SpecBinding;

    open spec fn view(&self) -> SpecBinding {
        self.consumed@.map_values(|v: Vec<Id>| ids(v@))
    }
}

impl View for JournalEntry {
    type V = SpecEntry;

    open spec fn view(&self) -> SpecEntry {
        match *self {
            JournalEntry::Fire { transition, binding } => SpecEntry::Fire {
                transition: transition as nat,
                binding: binding@,
            },
            JournalEntry::Inbox { place, time } => SpecEntry::Inbox { place: place as nat, time: time as nat },
        }
    }
}

impl View for Output {
    type V = SpecOutput;

    open spec fn view(&self) -> SpecOutput {
        match *self {
            Output::Effect { index, result, failure } => SpecOutput::Effect {
                index: index as nat,
                result: result as nat,
                failure: failure as nat,
            },
            Output::Timer { index, place, deadline } => SpecOutput::Timer {
                index: index as nat,
                place: place as nat,
                deadline: deadline as nat,
            },
        }
    }
}

pub open spec fn output_views(v: Seq<Output>) -> Seq<SpecOutput> {
    v.map_values(|o: Output| o@)
}

/// The output is a timer whose deadline lies above `Timestamp::MAX`.
pub open spec fn overflows(o: SpecOutput) -> bool {
    match o {
        SpecOutput::Timer { deadline, .. } => deadline > Timestamp::MAX,
        SpecOutput::Effect { .. } => false,
    }
}

/// Membership in `place_set`.
proof fn lemma_place_set(v: Seq<usize>)
    ensures
        forall|x: nat| #[trigger]
            place_set(v).contains(x) <==> exists|k: int| 0 <= k < v.len() && #[trigger] v[k] as nat == x,
{
    let s = places_of(v);
    s.to_set_ensures();
    assert forall|x: nat| #[trigger]
        place_set(v).contains(x) <==> exists|k: int| 0 <= k < v.len() && #[trigger] v[k] as nat == x by {
        if s.contains(x) {
            let k = choose|k: int| 0 <= k < s.len() && s[k] == x;
            assert(v[k] as nat == x);
        }
        if exists|k: int| 0 <= k < v.len() && #[trigger] v[k] as nat == x {
            let k = choose|k: int| 0 <= k < v.len() && #[trigger] v[k] as nat == x;
            assert(s[k] == x);
        }
    }
}

// ---- Invariants ----

/// The part of `well_formed` about one transition. NET-006, NET-007, NET-010
pub open spec fn transition_ok(net: SpecNet, tr: SpecTransition) -> bool {
    &&& tr.pre.len() == net.places
    &&& tr.post.len() == net.places
    &&& forall|p: int| 0 <= p < net.places && net.inbox.contains(p as nat) ==> #[trigger] tr.post[p] == 0
    &&& forall|i: int| 0 <= i < tr.requests.len() ==> request_ok(net, #[trigger] tr.requests[i])
    &&& withdraw_ok(net, tr)
}

/// The part of `well_formed` about the withdrawn places of one transition. NET-010
pub open spec fn withdraw_ok(net: SpecNet, tr: SpecTransition) -> bool {
    &&& forall|k: int| 0 <= k < tr.withdraw.len() ==> net.inbox.contains(#[trigger] tr.withdraw[k])
    &&& tr.withdraw.no_duplicates()
    &&& forall|i: int, k: int|
        0 <= i < tr.requests.len() && 0 <= k < tr.withdraw.len() ==> !answers_into(
            #[trigger] tr.requests[i],
            #[trigger] tr.withdraw[k],
        )
}

impl Net {
    #[verifier::type_invariant]
    closed spec fn inv(&self) -> bool {
        well_formed(self@)
    }

    proof fn lemma_view(&self, t: int)
        requires
            0 <= t < self.transitions@.len(),
        ensures
            self@.transitions[t] == self.transitions@[t]@,
            self@.transitions[t].pre.len() == self.transitions@[t].pre@.len(),
            self@.transitions[t].post.len() == self.transitions@[t].post@.len(),
            self@.transitions[t].requests.len() == self.transitions@[t].requests@.len(),
            self@.transitions[t].withdraw.to_set() == place_set(self.transitions@[t].withdraw@),
            self@.inbox == place_set(self.inbox@),
            self@.places == self.places,
    {
    }
}

impl Marking {
    #[verifier::type_invariant]
    closed spec fn inv(&self) -> bool {
        rows_ok(self.places, self.tokens@, self.next)
    }

    /// Number of places of the marking.
    pub closed spec fn places_spec(&self) -> nat {
        self.places as nat
    }

    proof fn lemma_marking(&self, net: SpecNet)
        requires
            self.inv(),
        ensures
            self@.tokens.len() == self.places,
            self@.start == self.start,
            self@.next == self.next,
            net.places == self.places ==> is_marking(net, self@),
            is_marking(net, self@) ==> net.places == self.places,
    {
        if net.places == self.places {
            lemma_rows_marking(net, self.places, self.tokens@, self.start as nat, self.next);
        }
    }

    /// The timestamp of a live token is that of its row.
    proof fn lemma_time(&self, id: TokenId)
        requires
            self.inv(),
            union_all(self@.tokens).contains(id),
        ensures
            self@.time[id] == time_of(self.tokens@, id),
            exists|i: int|
                0 <= i < self.tokens@.len() && #[trigger] self.tokens@[i].id == id && self.tokens@[i].time
                    == time_of(self.tokens@, id),
    {
        lemma_union_all(self@.tokens);
        let p = choose|p: int| 0 <= p < self@.tokens.len() && #[trigger] self@.tokens[p].contains(id);
        let i = lemma_ids_in_index(self.tokens@, p, id);
        lemma_time_of_sorted(self.tokens@, i);
    }
}

// ---- Construction ----

impl Net {
    /// A net with `places` places, the inbox places `inbox` and the transitions `transitions`, if it is well formed.
    /// NET-001, NET-006, NET-007, NET-010
    pub fn new(places: usize, inbox: Vec<usize>, transitions: Vec<Transition>) -> (r: Result<Net, NetError>)
        ensures
            r matches Ok(n) ==> n@ == spec_net(places, inbox@, transitions@),
            r is Err <==> !well_formed(spec_net(places, inbox@, transitions@)),
    {
        let ghost n = spec_net(places, inbox@, transitions@);
        proof {
            lemma_place_set(inbox@);
        }
        let mut k: usize = 0;
        while k < inbox.len()
            invariant
                n == spec_net(places, inbox@, transitions@),
                k <= inbox@.len(),
                forall|a: int| 0 <= a < k ==> #[trigger] inbox@[a] < places,
            decreases inbox.len() - k,
        {
            if inbox[k] >= places {
                proof {
                    lemma_place_set(inbox@);
                    assert(n.inbox.contains(inbox@[k as int] as nat));
                }
                return Err(NetError::InboxPlace { index: k });
            }
            k += 1;
        }
        assert(forall|p: nat| #[trigger] n.inbox.contains(p) ==> p < n.places) by {
            lemma_place_set(inbox@);
            assert forall|p: nat| #[trigger] n.inbox.contains(p) implies p < n.places by {
                let a = choose|a: int| 0 <= a < inbox@.len() && #[trigger] inbox@[a] as nat == p;
            }
        }
        let mut i: usize = 0;
        while i < transitions.len()
            invariant
                n == spec_net(places, inbox@, transitions@),
                forall|a: int| 0 <= a < inbox@.len() ==> #[trigger] inbox@[a] < places,
                forall|p: nat| #[trigger] n.inbox.contains(p) ==> p < n.places,
                i <= transitions@.len(),
                forall|a: int| 0 <= a < i ==> transition_ok(n, #[trigger] n.transitions[a]),
            decreases transitions.len() - i,
        {
            assert(n.transitions[i as int] == transitions@[i as int]@);
            match check_transition(places, &inbox, &transitions[i], i, Ghost(n)) {
                Ok(()) => {},
                Err(e) => {
                    return Err(e);
                },
            }
            i += 1;
        }
        Ok(Net { places, inbox, transitions })
    }

    pub fn places(&self) -> (r: usize)
        ensures
            r == self@.places,
    {
        self.places
    }

    pub fn transition_count(&self) -> (r: usize)
        ensures
            r == self@.transitions.len(),
    {
        self.transitions.len()
    }

    /// Whether `p` is an inbox place. NET-006
    pub fn is_inbox(&self, p: usize) -> (r: bool)
        ensures
            r == self@.inbox.contains(p as nat),
    {
        contains_place(self.inbox.as_slice(), p)
    }

    /// The inbox places, in the order given to `Net::new`. The store keeps a net in these parts.
    pub fn inbox_places(&self) -> &[usize] {
        self.inbox.as_slice()
    }

    /// The transitions, in the order given to `Net::new`. The store keeps a net in these parts.
    pub fn transitions(&self) -> &[Transition] {
        self.transitions.as_slice()
    }
}

/// Checks transition `tr`, number `index`, of the net `n` with `places` places and the inbox places `inbox`.
fn check_transition(
    places: usize,
    inbox: &Vec<usize>,
    tr: &Transition,
    index: usize,
    Ghost(n): Ghost<SpecNet>,
) -> (r: Result<(), NetError>)
    requires
        n.places == places,
        n.inbox == place_set(inbox@),
        forall|a: int| 0 <= a < inbox@.len() ==> #[trigger] inbox@[a] < places,
    ensures
        r is Ok <==> transition_ok(n, tr@),
{
    proof {
        lemma_place_set(inbox@);
    }
    if tr.pre.len() != places || tr.post.len() != places {
        return Err(NetError::WeightCount { transition: index });
    }
    let mut k: usize = 0;
    while k < inbox.len()
        invariant
            n.places == places,
            n.inbox == place_set(inbox@),
            forall|a: int| 0 <= a < inbox@.len() ==> #[trigger] inbox@[a] < places,
            tr.post@.len() == places,
            k <= inbox@.len(),
            forall|a: int| 0 <= a < k ==> tr.post@[#[trigger] inbox@[a] as int] == 0,
        decreases inbox.len() - k,
    {
        if tr.post[inbox[k]] != 0 {
            proof {
                lemma_place_set(inbox@);
                assert(n.inbox.contains(inbox@[k as int] as nat));
                assert(tr@.post[inbox@[k as int] as int] != 0);
            }
            return Err(NetError::ArcIntoInbox { transition: index, place: inbox[k] });
        }
        k += 1;
    }
    assert forall|p: int| 0 <= p < n.places && n.inbox.contains(p as nat) implies #[trigger] tr@.post[p] == 0 by {
        let a = choose|a: int| 0 <= a < inbox@.len() && #[trigger] inbox@[a] as nat == p as nat;
        assert(tr.post@[inbox@[a] as int] == 0);
    }
    let mut i: usize = 0;
    while i < tr.requests.len()
        invariant
            n.inbox == place_set(inbox@),
            i <= tr.requests@.len(),
            forall|a: int| 0 <= a < i ==> request_ok(n, #[trigger] tr@.requests[a]),
        decreases tr.requests.len() - i,
    {
        assert(tr@.requests[i as int] == tr.requests@[i as int]@);
        let ok = match tr.requests[i] {
            Request::Effect { result, failure } => contains_place(inbox.as_slice(), result) && contains_place(
                inbox.as_slice(),
                failure,
            ) && result != failure,
            Request::Timer { place, .. } => contains_place(inbox.as_slice(), place),
        };
        if !ok {
            return Err(NetError::Request { transition: index, index: i });
        }
        i += 1;
    }
    check_withdraw(inbox, tr, index, Ghost(n))
}

/// Checks the withdrawn places of transition `tr`, number `index`, of the net `n` with the inbox places `inbox`: each
/// is an inbox place, listed once, and no request of `tr` answers into it. NET-010
fn check_withdraw(
    inbox: &Vec<usize>,
    tr: &Transition,
    index: usize,
    Ghost(n): Ghost<SpecNet>,
) -> (r: Result<(), NetError>)
    requires
        n.inbox == place_set(inbox@),
    ensures
        r is Ok <==> withdraw_ok(n, tr@),
{
    let ghost w = tr@.withdraw;
    let ghost rs = tr@.requests;
    let mut k: usize = 0;
    while k < tr.withdraw.len()
        invariant
            n.inbox == place_set(inbox@),
            w == tr@.withdraw,
            rs == tr@.requests,
            w.len() == tr.withdraw@.len(),
            rs.len() == tr.requests@.len(),
            k <= w.len(),
            forall|a: int| 0 <= a < k ==> n.inbox.contains(#[trigger] w[a]),
            forall|a: int, c: int| 0 <= a < k && 0 <= c < k && a != c ==> w[a] != w[c],
            forall|i: int, a: int| 0 <= i < rs.len() && 0 <= a < k ==> !answers_into(#[trigger] rs[i], #[trigger] w[a]),
        decreases tr.withdraw.len() - k,
    {
        let p = tr.withdraw[k];
        assert(w[k as int] == p as nat);
        if !contains_place(inbox.as_slice(), p) {
            return Err(NetError::Withdraw { transition: index, index: k });
        }
        let mut c: usize = 0;
        while c < k
            invariant
                w == tr@.withdraw,
                w.len() == tr.withdraw@.len(),
                k < w.len(),
                p == tr.withdraw@[k as int],
                c <= k,
                forall|a: int| 0 <= a < c ==> w[a] != w[k as int],
            decreases k - c,
        {
            if tr.withdraw[c] == p {
                assert(w[c as int] == w[k as int]);
                return Err(NetError::Withdraw { transition: index, index: k });
            }
            c += 1;
        }
        let mut i: usize = 0;
        while i < tr.requests.len()
            invariant
                w == tr@.withdraw,
                rs == tr@.requests,
                rs.len() == tr.requests@.len(),
                k < w.len(),
                p as nat == w[k as int],
                i <= rs.len(),
                forall|a: int| 0 <= a < i ==> !answers_into(#[trigger] rs[a], w[k as int]),
            decreases tr.requests.len() - i,
        {
            assert(rs[i as int] == tr.requests@[i as int]@);
            let hit = match tr.requests[i] {
                Request::Effect { result, failure } => result == p || failure == p,
                Request::Timer { place, .. } => place == p,
            };
            if hit {
                return Err(NetError::Withdraw { transition: index, index: k });
            }
            i += 1;
        }
        k += 1;
    }
    Ok(())
}

impl Marking {
    /// The initial marking of an instance that starts at `start`, with `counts[p]` tokens in place `p`. NET-005,
    /// NET-008
    pub fn initial(net: &Net, counts: &[usize], start: Timestamp) -> (r: Result<Marking, MarkingError>)
        ensures
            match r {
                Ok(m) => counts@.len() == net@.places && m@ == initial(weights(counts@), start as nat)
                    && m.places_spec() == net@.places,
                Err(MarkingError::WrongNet) => counts@.len() != net@.places,
                Err(MarkingError::IdsExhausted) => counts@.len() == net@.places && total(weights(counts@))
                    > Id::MAX,
                Err(MarkingError::Malformed) => false,
            },
    {
        if counts.len() != net.places {
            return Err(MarkingError::WrongNet);
        }
        match issue(counts, 0, start) {
            None => Err(MarkingError::IdsExhausted),
            Some((tokens, next)) => {
                let ghost w = weights(counts@);
                proof {
                    lemma_issued(tokens@, w, 0, start as nat);
                    let v = rows_view(net.places as nat, tokens@, start as nat, next as nat);
                    let i0 = initial(w, start as nat);
                    assert(v.tokens =~= i0.tokens);
                    lemma_union_all(v.tokens);
                    assert forall|id: TokenId| #[trigger] union_all(v.tokens).contains(id) implies time_of(tokens@, id)
                        == start as nat by {
                        let p = choose|p: int| 0 <= p < v.tokens.len() && #[trigger] v.tokens[p].contains(id);
                        let i = lemma_ids_in_index(tokens@, p, id);
                        lemma_time_of_sorted(tokens@, i);
                    }
                    assert(v.time =~= i0.time);
                }
                Ok(Marking { places: net.places, tokens, start, next })
            },
        }
    }

    /// A marking loaded from the store, checked against the invariant.
    pub fn from_parts(net: &Net, tokens: Vec<Token>, start: Timestamp, next: Id) -> (r: Result<Marking, MarkingError>)
        ensures
            r matches Ok(m) ==> m.tokens() == tokens@ && m@.start == start && m@.next == next && is_marking(net@, m@),
    {
        let mut i: usize = 0;
        while i < tokens.len()
            invariant
                i <= tokens@.len(),
                rows_ok(net.places, tokens@.subrange(0, i as int), next),
            decreases tokens.len() - i,
        {
            if tokens[i].id >= next || tokens[i].place >= net.places {
                return Err(MarkingError::Malformed);
            }
            if i > 0 && tokens[i - 1].id >= tokens[i].id {
                return Err(MarkingError::Malformed);
            }
            proof {
                let s0 = tokens@.subrange(0, i as int);
                let s1 = tokens@.subrange(0, i + 1);
                assert forall|a: int, c: int| 0 <= a < c < s1.len() implies #[trigger] s1[a].id
                    < #[trigger] s1[c].id by {
                    if c < i {
                        assert(s1[a] == s0[a] && s1[c] == s0[c]);
                    } else if a < i - 1 {
                        assert(s1[a] == s0[a] && s0[i - 1] == s1[i - 1]);
                        assert(s0[a].id < s0[i - 1].id);
                    }
                }
                assert forall|k: int| 0 <= k < s1.len() implies (#[trigger] s1[k]).id < next && s1[k].place
                    < net.places by {
                    if k < i {
                        assert(s1[k] == s0[k]);
                    }
                }
            }
            i += 1;
        }
        assert(tokens@.subrange(0, tokens@.len() as int) =~= tokens@);
        let m = Marking { places: net.places, tokens, start, next };
        proof {
            m.lemma_marking(net@);
        }
        Ok(m)
    }

    /// The tokens in id order.
    pub closed spec fn tokens(&self) -> Seq<Token> {
        self.tokens@
    }

    pub fn token_slice(&self) -> (r: &[Token])
        ensures
            r@ == self.tokens(),
    {
        self.tokens.as_slice()
    }

    /// The lowest id not issued yet.
    pub fn next_id(&self) -> (r: Id)
        ensures
            r == self@.next,
    {
        self.next
    }

    /// The start time of the instance. NET-008
    pub fn start_time(&self) -> (r: Timestamp)
        ensures
            r == self@.start,
    {
        self.start
    }
}

// ---- Enabling, firing, inbox, replay ----

pub open spec fn journal(j: Seq<JournalEntry>) -> Seq<SpecEntry> {
    j.map_values(|e: JournalEntry| e@)
}

/// The number of ids that entry `e` issues.
pub open spec fn issues(net: SpecNet, e: SpecEntry) -> nat {
    match e {
        SpecEntry::Fire { transition, .. } => total(net.transitions[transition as int].post),
        SpecEntry::Inbox { .. } => 1,
    }
}

/// Replay reaches entry `i` of `j` in a marking that the entry fits, but the entry would issue an id above `Id::MAX`.
pub open spec fn exhausted_at(net: SpecNet, counts: Seq<nat>, start: Time, j: Seq<SpecEntry>, i: int) -> bool {
    let s = replay(net, counts, start, j.subrange(0, i));
    &&& 0 <= i < j.len()
    &&& s is Some
    &&& step(net, s.unwrap(), j[i]) is Some
    &&& s.unwrap().next + issues(net, j[i]) > Id::MAX
}

impl Marking {
    /// NET-002: `t` is enabled by counting.
    pub fn is_enabled(&self, net: &Net, t: usize) -> (r: bool)
        ensures
            r == (is_marking(net@, self@) && enabled(net@, self@, t as nat)),
    {
        proof {
            use_type_invariant(self);
            use_type_invariant(net);
            self.lemma_marking(net@);
        }
        if self.places != net.places || t >= net.transitions.len() {
            return false;
        }
        proof {
            net.lemma_view(t as int);
        }
        let pre = &net.transitions[t].pre;
        let mut p: usize = 0;
        while p < self.places
            invariant
                self.inv(),
                self.places == net.places,
                t < net.transitions@.len(),
                pre@ == net.transitions@[t as int].pre@,
                net@.transitions[t as int] == net.transitions@[t as int]@,
                pre@.len() == self.places,
                is_marking(net@, self@),
                p <= self.places,
                forall|q: int| 0 <= q < p ==> net@.transitions[t as int].pre[q] <= #[trigger] self@.tokens[q].len(),
            decreases self.places - p,
        {
            assert(self@.tokens[p as int] == ids_in(self.tokens@, p as int));
            assert(net@.transitions[t as int].pre[p as int] == pre@[p as int] as nat);
            if self.count(p) < pre[p] {
                return false;
            }
            p += 1;
        }
        true
    }

    /// NET-002: the binding that takes the tokens with the lowest ids from each input place, if `t` is enabled. The
    /// driver uses it for a deterministic choice (CONC-004).
    pub fn lowest_binding(&self, net: &Net, t: usize) -> (r: Option<Binding>)
        ensures
            match r {
                Some(b) => enabled_by(net@, self@, t as nat, b@),
                None => !(is_marking(net@, self@) && enabled(net@, self@, t as nat)),
            },
    {
        proof {
            use_type_invariant(self);
            use_type_invariant(net);
            self.lemma_marking(net@);
        }
        if self.places != net.places || t >= net.transitions.len() {
            return None;
        }
        proof {
            net.lemma_view(t as int);
        }
        let pre = &net.transitions[t].pre;
        let mut consumed: Vec<Vec<Id>> = Vec::new();
        let mut p: usize = 0;
        while p < self.places
            invariant
                self.inv(),
                self.places == net.places,
                t < net.transitions@.len(),
                pre@ == net.transitions@[t as int].pre@,
                net@.transitions[t as int] == net.transitions@[t as int]@,
                pre@.len() == self.places,
                is_marking(net@, self@),
                p <= self.places,
                consumed@.len() == p,
                forall|q: int|
                    0 <= q < p ==> {
                        let v = ids((#[trigger] consumed@[q])@);
                        &&& v.len() == net@.transitions[t as int].pre[q]
                        &&& v.no_duplicates()
                        &&& forall|i: int| 0 <= i < v.len() ==> self@.tokens[q].contains(#[trigger] v[i])
                    },
            decreases self.places - p,
        {
            assert(self@.tokens[p as int] == ids_in(self.tokens@, p as int));
            assert(net@.transitions[t as int].pre[p as int] == pre@[p as int] as nat);
            let ids = self.lowest(p, pre[p]);
            if ids.len() < pre[p] {
                return None;
            }
            let ghost before = consumed@;
            consumed.push(ids);
            proof {
                assert forall|q: int| 0 <= q < p implies #[trigger] consumed@[q] == before[q] by {}
            }
            p += 1;
        }
        let b = Binding { consumed };
        proof {
            assert(b@.len() == net@.places);
            assert forall|q: int| 0 <= q < net@.places implies {
                &&& (#[trigger] b@[q]).len() == net@.transitions[t as int].pre[q]
                &&& b@[q].no_duplicates()
                &&& forall|i: int| 0 <= i < b@[q].len() ==> self@.tokens[q].contains(#[trigger] b@[q][i])
            } by {
                assert(b@[q] == ids(b.consumed@[q]@));
            }
        }
        Some(b)
    }

    /// NET-003, NET-004, NET-005, NET-007, NET-008, NET-010, FIRE-004: fires `t` with binding `b` in place. On
    /// success the marking is the abstract `fire_withdraw`, the entry is a step from the old marking to the new one,
    /// the produced tokens are exactly the fresh ones and carry the time of the firing, the outputs are those of the
    /// requests of `t`, and the withdrawn tokens are exactly those of the withdrawn places that the binding does not
    /// consume, in id order and with their timestamps. On an error the marking is unchanged.
    pub fn fire(&mut self, net: &Net, t: usize, b: Binding) -> (r: Result<Firing, FireError>)
        ensures
            match r {
                Ok(f) => {
                    &&& is_marking(net@, old(self)@)
                    &&& enabled_by(net@, old(self)@, t as nat, b@)
                    &&& final(self)@ == fire_withdraw(net@, old(self)@, t as nat, b@)
                    &&& f.entry@ == (SpecEntry::Fire { transition: t as nat, binding: b@ })
                    &&& step(net@, old(self)@, f.entry@) == Some(final(self)@)
                    &&& output_views(f.outputs@) == outputs(net@, old(self)@, t as nat, b@)
                    &&& forall|p: int, id: TokenId|
                        0 <= p < net@.places ==> (fresh(net@.transitions[t as int].post, old(self)@.next, p).contains(
                            id,
                        ) <==> exists|i: int|
                            #![trigger f.produced@[i]]
                            0 <= i < f.produced@.len() && f.produced@[i].id == id && f.produced@[i].place == p)
                    &&& forall|i: int|
                        0 <= i < f.produced@.len() ==> (#[trigger] f.produced@[i]).time == firing_time(
                            old(self)@,
                            b@,
                        )
                    &&& sorted(f.withdrawn@)
                    &&& forall|p: int|
                        0 <= p < net@.places ==> #[trigger] ids_in(f.withdrawn@, p) == if net@.transitions[
                            t as int].withdraw.contains(p as nat) {
                            old(self)@.tokens[p].difference(b@[p].to_set())
                        } else {
                            Set::<TokenId>::empty()
                        }
                    &&& forall|i: int|
                        0 <= i < f.withdrawn@.len() ==> (#[trigger] f.withdrawn@[i]).place < net@.places
                            && f.withdrawn@[i].time == old(self)@.time[f.withdrawn@[i].id as nat]
                },
                Err(FireError::NotEnabled) => {
                    &&& *final(self) == *old(self)
                    &&& !(is_marking(net@, old(self)@) && enabled_by(net@, old(self)@, t as nat, b@))
                },
                Err(FireError::IdsExhausted) => {
                    &&& *final(self) == *old(self)
                    &&& is_marking(net@, old(self)@)
                    &&& enabled_by(net@, old(self)@, t as nat, b@)
                    &&& old(self)@.next + total(net@.transitions[t as int].post) > Id::MAX
                },
                Err(FireError::DeadlineOverflow) => {
                    &&& *final(self) == *old(self)
                    &&& is_marking(net@, old(self)@)
                    &&& enabled_by(net@, old(self)@, t as nat, b@)
                    &&& exists|i: int|
                        0 <= i < outputs(net@, old(self)@, t as nat, b@).len() && overflows(
                            #[trigger] outputs(net@, old(self)@, t as nat, b@)[i],
                        )
                },
            },
    {
        proof {
            use_type_invariant(&*self);
            use_type_invariant(net);
            self.lemma_marking(net@);
        }
        if !self.enabled_by(net, t, &b) {
            return Err(FireError::NotEnabled);
        }
        proof {
            net.lemma_view(t as int);
        }
        let ghost m0 = self@;
        let now = self.firing_time(&b);
        let ghost rs = net@.transitions[t as int].requests;
        let outs = match outputs_at(net.transitions[t].requests.as_slice(), now) {
            None => {
                proof {
                    let i = choose|i: int|
                        0 <= i < net.transitions@[t as int].requests@.len() && overflows(
                            output_for(#[trigger] net.transitions@[t as int].requests@[i]@, i as nat, now as nat),
                        );
                    assert(rs[i] == net.transitions@[t as int].requests@[i]@);
                    assert(outputs(net@, m0, t as nat, b@)[i] == output_for(rs[i], i as nat, now as nat));
                }
                return Err(FireError::DeadlineOverflow);
            },
            Some(o) => o,
        };
        proof {
            assert forall|i: int| 0 <= i < rs.len() implies #[trigger] rs[i]
                == net.transitions@[t as int].requests@[i]@ by {
            }
            assert(output_views(outs@) =~= outputs(net@, m0, t as nat, b@));
        }
        match self.apply_firing(net, t, &b, now) {
            Ok(produced) => {
                let ghost m1 = self@;
                let withdrawn = self.apply_withdraw(net.transitions[t].withdraw.as_slice());
                proof {
                    Marking::lemma_withdrawn(net@, m0, t as nat, b@, m1, withdrawn@);
                }
                let f = Firing {
                    entry: JournalEntry::Fire { transition: t, binding: b },
                    produced,
                    outputs: outs,
                    withdrawn,
                };
                proof {
                    let post = net@.transitions[t as int].post;
                    let s = f.produced@;
                    assert forall|p: int, id: TokenId| 0 <= p < net@.places implies (fresh(
                        post,
                        old(self)@.next,
                        p,
                    ).contains(id) <==> exists|i: int|
                        #![trigger s[i]]
                        0 <= i < s.len() && s[i].id == id && s[i].place == p) by {
                        lemma_ids_in(s, p);
                        assert(ids_in(s, p).contains(id) == fresh(post, old(self)@.next, p).contains(id));
                        if exists|i: int| #![trigger s[i]] 0 <= i < s.len() && s[i].id == id && s[i].place == p {
                            let i = choose|i: int|
                                #![trigger s[i]]
                                0 <= i < s.len() && s[i].id == id && s[i].place == p;
                            assert(s[i].place as int == p && s[i].id as nat == id);
                        }
                        if ids_in(s, p).contains(id) {
                            let i = lemma_ids_in_index(s, p, id);
                            assert(s[i].id == id && s[i].place == p);
                        }
                    }
                    assert(step(net@, old(self)@, f.entry@) == Some(self@));
                }
                Ok(f)
            },
            Err(()) => Err(FireError::IdsExhausted),
        }
    }

    /// NET-009, FIRE-004: writes a token with timestamp `time` into the inbox place `p`. On success the marking is
    /// the abstract `write_inbox`, the entry is a step from the old marking to the new one, and the new token has the
    /// id `next`. On an error the marking is unchanged.
    pub fn write_inbox(&mut self, net: &Net, p: usize, time: Timestamp) -> (r: Result<InboxWrite, InboxError>)
        ensures
            match r {
                Ok(w) => {
                    &&& is_marking(net@, old(self)@)
                    &&& p < net@.places
                    &&& net@.inbox.contains(p as nat)
                    &&& final(self)@ == write_inbox(net@, old(self)@, p as nat, time as nat)
                    &&& w.entry@ == (SpecEntry::Inbox { place: p as nat, time: time as nat })
                    &&& step(net@, old(self)@, w.entry@) == Some(final(self)@)
                    &&& w.token.id as nat == old(self)@.next
                    &&& w.token.place == p
                    &&& w.token.time == time
                },
                Err(InboxError::NotInbox) => {
                    &&& *final(self) == *old(self)
                    &&& !(is_marking(net@, old(self)@) && p < net@.places && net@.inbox.contains(p as nat))
                },
                Err(InboxError::IdsExhausted) => {
                    &&& *final(self) == *old(self)
                    &&& is_marking(net@, old(self)@)
                    &&& p < net@.places
                    &&& net@.inbox.contains(p as nat)
                    &&& old(self)@.next == Id::MAX
                },
            },
    {
        proof {
            use_type_invariant(&*self);
            use_type_invariant(net);
            self.lemma_marking(net@);
        }
        if self.places != net.places || p >= net.places || !contains_place(net.inbox.as_slice(), p) {
            return Err(InboxError::NotInbox);
        }
        match self.apply_inbox(Ghost(net@), p, time) {
            Ok(token) => Ok(InboxWrite { entry: JournalEntry::Inbox { place: p, time }, token }),
            Err(()) => Err(InboxError::IdsExhausted),
        }
    }

    /// The timestamp of the row with id `id` (see `time_of`).
    fn time_of(&self, id: Id) -> (r: Timestamp)
        ensures
            r as nat == time_of(self.tokens@, id as nat),
    {
        let ghost s = self.tokens@;
        let mut i = self.tokens.len();
        assert(s.subrange(0, i as int) =~= s);
        while i > 0
            invariant
                s == self.tokens@,
                i <= s.len(),
                time_of(s, id as nat) == time_of(s.subrange(0, i as int), id as nat),
            decreases i,
        {
            proof {
                let si = s.subrange(0, i as int);
                assert(si.last() == s[i - 1]);
                assert(si.drop_last() =~= s.subrange(0, i - 1));
            }
            if self.tokens[i - 1].id == id {
                return self.tokens[i - 1].time;
            }
            i -= 1;
        }
        0
    }

    /// The time of a firing with binding `b`: the latest timestamp among its tokens, or the start time. NET-008
    fn firing_time(&self, b: &Binding) -> (r: Timestamp)
        requires
            self.inv(),
            b@.len() == self@.tokens.len(),
            forall|q: int, k: int|
                0 <= q < b@.len() && 0 <= k < b@[q].len() ==> self@.tokens[q].contains(#[trigger] b@[q][k]),
        ensures
            r as nat == firing_time(self@, b@),
    {
        let ghost m = self@;
        let mut cur: Timestamp = self.start;
        let mut any = false;
        let mut p: usize = 0;
        proof {
            self.lemma_marking(arbitrary());
            assert(b@.subrange(0, 0) =~= Seq::<Seq<TokenId>>::empty());
        }
        while p < b.consumed.len()
            invariant
                self.inv(),
                m == self@,
                m.start == self.start,
                b@.len() == m.tokens.len(),
                b@.len() == b.consumed@.len(),
                forall|q: int, k: int|
                    0 <= q < b@.len() && 0 <= k < b@[q].len() ==> m.tokens[q].contains(#[trigger] b@[q][k]),
                p <= b@.len(),
                cur as nat == latest(m.time, consumed(b@.subrange(0, p as int)), m.start),
                any == (consumed(b@.subrange(0, p as int)).len() > 0),
            decreases b.consumed.len() - p,
        {
            let v = &b.consumed[p];
            let ghost pre = consumed(b@.subrange(0, p as int));
            assert(b@[p as int] == ids(v@));
            assert(b@[p as int].subrange(0, 0) =~= Seq::<TokenId>::empty());
            assert(pre + b@[p as int].subrange(0, 0) =~= pre);
            let mut i: usize = 0;
            while i < v.len()
                invariant
                    self.inv(),
                    m == self@,
                    p < b@.len(),
                    b@[p as int] == ids(v@),
                    b@.len() == m.tokens.len(),
                    forall|q: int, k: int|
                        0 <= q < b@.len() && 0 <= k < b@[q].len() ==> m.tokens[q].contains(#[trigger] b@[q][k]),
                    pre == consumed(b@.subrange(0, p as int)),
                    i <= v@.len(),
                    cur as nat == latest(m.time, pre + b@[p as int].subrange(0, i as int), m.start),
                    any == ((pre + b@[p as int].subrange(0, i as int)).len() > 0),
                decreases v.len() - i,
            {
                let x = v[i];
                let tx = self.time_of(x);
                proof {
                    assert(b@[p as int][i as int] == x as nat);
                    assert(m.tokens[p as int].contains(x as nat));
                    lemma_union_all(m.tokens);
                    assert(union_all(m.tokens).contains(x as nat));
                    self.lemma_time(x as nat);
                    let s0 = pre + b@[p as int].subrange(0, i as int);
                    let s1 = pre + b@[p as int].subrange(0, i + 1);
                    assert(s1.drop_last() =~= s0);
                    assert(s1.last() == x as nat);
                }
                if !any || cur < tx {
                    cur = tx;
                }
                any = true;
                i += 1;
            }
            proof {
                assert(b@[p as int].subrange(0, v@.len() as int) =~= b@[p as int]);
                let sp = b@.subrange(0, p + 1);
                assert(sp.drop_last() =~= b@.subrange(0, p as int));
                assert(sp.last() == b@[p as int]);
            }
            p += 1;
        }
        assert(b@.subrange(0, b@.len() as int) =~= b@);
        cur
    }

    /// Number of tokens in place `p`.
    fn count(&self, p: usize) -> (r: usize)
        requires
            self.inv(),
        ensures
            r == ids_in(self.tokens@, p as int).len(),
    {
        let ghost s = self.tokens@;
        let mut n: usize = 0;
        let mut i: usize = 0;
        while i < self.tokens.len()
            invariant
                self.inv(),
                s == self.tokens@,
                i <= s.len(),
                n == ids_in(s.subrange(0, i as int), p as int).len(),
                n <= i,
            decreases self.tokens.len() - i,
        {
            proof {
                lemma_ids_in_prefix(s, i as int, p as int);
                if s[i as int].place == p {
                    if ids_in(s.subrange(0, i as int), p as int).contains(s[i as int].id as nat) {
                        let k = lemma_ids_in_index(s.subrange(0, i as int), p as int, s[i as int].id as nat);
                        assert(s.subrange(0, i as int)[k] == s[k]);
                        assert(s[k].id < s[i as int].id);
                    }
                }
            }
            if self.tokens[i].place == p {
                n += 1;
            }
            i += 1;
        }
        assert(s.subrange(0, s.len() as int) =~= s);
        n
    }

    /// The ids of the at most `k` tokens with the lowest ids in place `p`, in increasing order.
    fn lowest(&self, p: usize, k: usize) -> (r: Vec<Id>)
        requires
            self.inv(),
        ensures
            r@.len() <= k,
            r@.len() < k ==> r@.len() == ids_in(self.tokens@, p as int).len(),
            ids(r@).no_duplicates(),
            forall|i: int| 0 <= i < r@.len() ==> ids_in(self.tokens@, p as int).contains(#[trigger] ids(r@)[i]),
    {
        let ghost s = self.tokens@;
        let mut ids: Vec<Id> = Vec::new();
        let mut i: usize = 0;
        while i < self.tokens.len() && ids.len() < k
            invariant
                self.inv(),
                s == self.tokens@,
                i <= s.len(),
                ids@.len() <= k,
                ids@.len() == ids_in(s.subrange(0, i as int), p as int).len(),
                forall|a: int, c: int| 0 <= a < c < ids@.len() ==> #[trigger] ids@[a] < #[trigger] ids@[c],
                forall|a: int|
                    0 <= a < ids@.len() ==> ids_in(s.subrange(0, i as int), p as int).contains(
                        #[trigger] ids@[a] as nat,
                    ),
            decreases self.tokens.len() - i,
        {
            proof {
                let s0 = s.subrange(0, i as int);
                lemma_ids_in_prefix(s, i as int, p as int);
                if s[i as int].place == p {
                    if ids_in(s0, p as int).contains(s[i as int].id as nat) {
                        let c = lemma_ids_in_index(s0, p as int, s[i as int].id as nat);
                        assert(s0[c] == s[c]);
                        assert(s[c].id < s[i as int].id);
                    }
                    assert forall|a: int| 0 <= a < ids@.len() implies ids@[a] < s[i as int].id by {
                        let c = lemma_ids_in_index(s0, p as int, ids@[a] as nat);
                        assert(s0[c] == s[c]);
                        assert(s[c].id < s[i as int].id);
                    }
                }
            }
            if self.tokens[i].place == p {
                ids.push(self.tokens[i].id);
            }
            i += 1;
        }
        proof {
            if ids@.len() < k {
                assert(s.subrange(0, s.len() as int) =~= s);
            }
            let s0 = s.subrange(0, i as int);
            assert forall|a: int| 0 <= a < ids@.len() implies ids_in(s, p as int).contains(
                #[trigger] crate::net::ids(ids@)[a],
            ) by {
                let c = lemma_ids_in_index(s0, p as int, ids@[a] as nat);
                assert(s0[c] == s[c]);
                lemma_ids_in_has(s, p as int, c);
            }
            assert forall|a: int, c: int|
                0 <= a < ids@.len() && 0 <= c < ids@.len() && a != c implies crate::net::ids(ids@)[a]
                != crate::net::ids(ids@)[c] by {
                if a < c {
                    assert(ids@[a] < ids@[c]);
                } else {
                    assert(ids@[c] < ids@[a]);
                }
            }
        }
        ids
    }

    /// Whether place `p` holds the token `id`.
    fn holds(&self, p: usize, id: Id) -> (r: bool)
        requires
            self.inv(),
        ensures
            r == ids_in(self.tokens@, p as int).contains(id as nat),
    {
        let ghost s = self.tokens@;
        let mut i: usize = 0;
        while i < self.tokens.len()
            invariant
                self.inv(),
                s == self.tokens@,
                i <= s.len(),
                forall|c: int| 0 <= c < i ==> (#[trigger] s[c]).id != id,
            decreases self.tokens.len() - i,
        {
            if self.tokens[i].id == id {
                proof {
                    if ids_in(s, p as int).contains(id as nat) {
                        let c = lemma_ids_in_index(s, p as int, id as nat);
                        if c < i {
                        } else if c > i {
                            assert(s[i as int].id < s[c].id);
                        }
                    } else if s[i as int].place == p {
                        lemma_ids_in_has(s, p as int, i as int);
                    }
                }
                return self.tokens[i].place == p;
            }
            i += 1;
        }
        proof {
            if ids_in(s, p as int).contains(id as nat) {
                let c = lemma_ids_in_index(s, p as int, id as nat);
            }
        }
        false
    }

    /// Whether `b` enables `t` in this marking.
    fn enabled_by(&self, net: &Net, t: usize, b: &Binding) -> (r: bool)
        requires
            self.inv(),
            net.inv(),
        ensures
            r == (self.places == net.places && enabled_by(net@, self@, t as nat, b@)),
            r ==> b.consumed@.len() == self.places,
    {
        if self.places != net.places || t >= net.transitions.len() || b.consumed.len() != net.places {
            return false;
        }
        proof {
            net.lemma_view(t as int);
        }
        let pre = &net.transitions[t].pre;
        let mut p: usize = 0;
        while p < self.places
            invariant
                self.inv(),
                self.places == net.places,
                t < net.transitions@.len(),
                pre@ == net.transitions@[t as int].pre@,
                net@.transitions[t as int] == net.transitions@[t as int]@,
                pre@.len() == self.places,
                b.consumed@.len() == self.places,
                b@.len() == self.places,
                p <= self.places,
                forall|q: int|
                    0 <= q < p ==> {
                        &&& (#[trigger] b@[q]).len() == net@.transitions[t as int].pre[q]
                        &&& b@[q].no_duplicates()
                        &&& forall|i: int| 0 <= i < b@[q].len() ==> self@.tokens[q].contains(#[trigger] b@[q][i])
                    },
            decreases self.places - p,
        {
            let ids = &b.consumed[p];
            assert(b@[p as int] == crate::net::ids(ids@));
            assert(self@.tokens[p as int] == ids_in(self.tokens@, p as int));
            assert(net@.transitions[t as int].pre[p as int] == pre@[p as int] as nat);
            if ids.len() != pre[p] {
                return false;
            }
            let mut i: usize = 0;
            while i < ids.len()
                invariant
                    self.inv(),
                    p < self.places,
                    b@.len() == self.places,
                    b@[p as int] == crate::net::ids(ids@),
                    self@.tokens[p as int] == ids_in(self.tokens@, p as int),
                    i <= ids@.len(),
                    forall|a: int| 0 <= a < i ==> self@.tokens[p as int].contains(#[trigger] b@[p as int][a]),
                    forall|a: int, c: int|
                        0 <= a < i && 0 <= c < i && a != c ==> #[trigger] ids@[a] != #[trigger] ids@[c],
                decreases ids.len() - i,
            {
                assert(b@[p as int][i as int] == ids@[i as int] as nat);
                if !self.holds(p, ids[i]) {
                    return false;
                }
                let mut k: usize = 0;
                while k < i
                    invariant
                        i < ids@.len(),
                        b@.len() == self.places,
                        p < self.places,
                        b@[p as int] == crate::net::ids(ids@),
                        k <= i,
                        forall|a: int| 0 <= a < k ==> #[trigger] ids@[a] != ids@[i as int],
                    decreases i - k,
                {
                    if ids[k] == ids[i] {
                        proof {
                            assert(b@[p as int][k as int] == b@[p as int][i as int]);
                        }
                        return false;
                    }
                    k += 1;
                }
                i += 1;
            }
            proof {
                assert forall|a: int, c: int|
                    0 <= a < b@[p as int].len() && 0 <= c < b@[p as int].len() && a != c implies b@[p as int][a]
                    != b@[p as int][c] by {
                    assert(ids@[a] != ids@[c]);
                }
            }
            p += 1;
        }
        true
    }

    /// Fires `t` with binding `b`, which enables it, at the firing time `now`, and returns the produced tokens; see
    /// `fire`.
    fn apply_firing(&mut self, net: &Net, t: usize, b: &Binding, now: Timestamp) -> (r: Result<Vec<Token>, ()>)
        requires
            old(self).places_spec() == net@.places,
            enabled_by(net@, old(self)@, t as nat, b@),
            now as nat == firing_time(old(self)@, b@),
        ensures
            final(self).places_spec() == old(self).places_spec(),
            match r {
                Ok(produced) => {
                    &&& final(self)@ == fire(net@, old(self)@, t as nat, b@)
                    &&& forall|p: int|
                        0 <= p < net@.places ==> #[trigger] ids_in(produced@, p) == fresh(
                            net@.transitions[t as int].post,
                            old(self)@.next,
                            p,
                        )
                    &&& forall|i: int| 0 <= i < produced@.len() ==> (#[trigger] produced@[i]).time == now
                },
                Err(()) => {
                    &&& *final(self) == *old(self)
                    &&& old(self)@.next + total(net@.transitions[t as int].post) > Id::MAX
                },
            },
    {
        proof {
            use_type_invariant(&*self);
            use_type_invariant(net);
            self.lemma_marking(net@);
            net.lemma_view(t as int);
            assert(b.consumed@.len() == b@.len());
        }
        let ghost w = net@.transitions[t as int].post;
        let ghost m0 = self@;
        let ghost old_rows = self.tokens@;
        let (produced, next) = match issue(net.transitions[t].post.as_slice(), self.next, now) {
            None => return Err(()),
            Some(r) => r,
        };
        proof {
            lemma_issued(produced@, w, self.next as nat, now as nat);
        }
        // Keep the tokens that the binding does not consume.
        let mut tokens: Vec<Token> = Vec::new();
        let mut i: usize = 0;
        while i < self.tokens.len()
            invariant
                self.inv(),
                old_rows == self.tokens@,
                m0 == self@,
                b.consumed@.len() == self.places,
                i <= old_rows.len(),
                sorted(tokens@),
                forall|a: int|
                    0 <= a < tokens@.len() ==> (#[trigger] tokens@[a]).id < self.next && tokens@[a].place
                        < self.places,
                forall|a: int| 0 <= a < tokens@.len() ==> old_rows.contains(#[trigger] tokens@[a]),
                i < old_rows.len() ==> forall|a: int|
                    0 <= a < tokens@.len() ==> (#[trigger] tokens@[a]).id < old_rows[i as int].id,
                forall|q: int|
                    0 <= q < self.places ==> #[trigger] ids_in(tokens@, q) == ids_in(
                        old_rows.subrange(0, i as int),
                        q,
                    ).difference(b@[q].to_set()),
            decreases self.tokens.len() - i,
        {
            let k = self.tokens[i];
            let keep = !contains(b.consumed[k.place].as_slice(), k.id);
            let ghost before = tokens@;
            if keep {
                tokens.push(k);
            }
            proof {
                assert(old_rows[i as int] == k);
                assert forall|a: int| 0 <= a < tokens@.len() implies old_rows.contains(#[trigger] tokens@[a]) by {
                    if a < before.len() {
                        assert(tokens@[a] == before[a]);
                    }
                }
                assert(b@[k.place as int] == ids(b.consumed@[k.place as int]@));
                b@[k.place as int].to_set_ensures();
                assert(keep == !b@[k.place as int].to_set().contains(k.id as nat)) by {
                    if b@[k.place as int].contains(k.id as nat) {
                        let a = choose|a: int|
                            0 <= a < b@[k.place as int].len() && b@[k.place as int][a] == k.id as nat;
                        assert(b.consumed@[k.place as int]@[a] == k.id);
                    }
                    if b.consumed@[k.place as int]@.contains(k.id) {
                        let a = choose|a: int|
                            0 <= a < b.consumed@[k.place as int]@.len() && b.consumed@[k.place as int]@[a]
                                == k.id;
                        assert(b@[k.place as int][a] == k.id as nat);
                    }
                }
                assert forall|q: int| 0 <= q < self.places implies #[trigger] ids_in(tokens@, q) == ids_in(
                    old_rows.subrange(0, i + 1),
                    q,
                ).difference(b@[q].to_set()) by {
                    lemma_ids_in_prefix(old_rows, i as int, q);
                    if keep {
                        lemma_ids_in_push(before, k, q);
                        assert(tokens@ == before.push(k));
                    }
                    assert(ids_in(tokens@, q) =~= ids_in(old_rows.subrange(0, i + 1), q).difference(
                        b@[q].to_set(),
                    ));
                }
                if i + 1 < old_rows.len() {
                    assert(old_rows[i as int].id < old_rows[i + 1].id);
                }
            }
            i += 1;
        }
        assert(old_rows.subrange(0, old_rows.len() as int) =~= old_rows);
        // Append the produced tokens; their ids are above every kept id.
        let ghost kept = tokens@;
        proof {
            assert(w.len() == self.places);
            assert forall|c: int| 0 <= c < produced@.len() implies (#[trigger] produced@[c]).id == self.next as int + c
                && produced@[c].place < self.places by {
                assert(issued_at(produced@, w, self.next as nat, now as nat, c));
            }
        }
        let mut i: usize = 0;
        while i < produced.len()
            invariant
                kept.len() + i == tokens@.len(),
                tokens@ =~= kept + produced@.subrange(0, i as int),
                i <= produced@.len(),
                produced@.len() == total(w),
                next as int == self.next as int + total(w),
                forall|c: int| 0 <= c < produced@.len() ==> (#[trigger] produced@[c]).id == self.next as int + c,
                forall|c: int| 0 <= c < produced@.len() ==> (#[trigger] produced@[c]).place < self.places,
                sorted(tokens@),
                forall|a: int| 0 <= a < tokens@.len() ==> (#[trigger] tokens@[a]).id < self.next as int + i,
                forall|a: int| 0 <= a < tokens@.len() ==> (#[trigger] tokens@[a]).place < self.places,
            decreases produced.len() - i,
        {
            tokens.push(produced[i]);
            i += 1;
        }
        proof {
            let s2 = tokens@;
            let f = fire(net@, m0, t as nat, b@);
            assert(produced@.subrange(0, produced@.len() as int) =~= produced@);
            assert(s2 == kept + produced@);
            assert forall|q: int| 0 <= q < self.places implies #[trigger] ids_in(s2, q) == f.tokens[q] by {
                lemma_ids_in_concat(kept, produced@, q);
            }
            let v = rows_view(self.places as nat, s2, self.start as nat, next as nat);
            assert(v.tokens =~= f.tokens);
            lemma_union_all(v.tokens);
            lemma_union_all(m0.tokens);
            assert forall|id: TokenId| #[trigger] union_all(v.tokens).contains(id) implies time_of(s2, id) == (if id
                < m0.next {
                m0.time[id]
            } else {
                firing_time(m0, b@)
            }) by {
                let q = choose|q: int| 0 <= q < v.tokens.len() && #[trigger] v.tokens[q].contains(id);
                let c = lemma_ids_in_index(s2, q, id);
                lemma_time_of_sorted(s2, c);
                if c < kept.len() {
                    assert(s2[c] == kept[c]);
                    assert(old_rows.contains(kept[c]));
                    let d = choose|d: int| 0 <= d < old_rows.len() && old_rows[d] == kept[c];
                    lemma_time_of_sorted(old_rows, d);
                    lemma_ids_in_has(old_rows, old_rows[d].place as int, d);
                    assert(m0.tokens[old_rows[d].place as int].contains(id));
                    assert(union_all(m0.tokens).contains(id));
                    assert(id < m0.next);
                } else {
                    assert(s2[c] == produced@[c - kept.len()]);
                    assert(issued_at(produced@, w, self.next as nat, now as nat, c - kept.len()));
                }
            }
            assert(v.time =~= f.time);
            assert forall|c: int| 0 <= c < produced@.len() implies (#[trigger] produced@[c]).time == now by {
                assert(issued_at(produced@, w, self.next as nat, now as nat, c));
            }
        }
        *self = Marking { places: self.places, tokens, start: self.start, next };
        Ok(produced)
    }

    /// Removes the tokens of the places `ws` and returns them in id order; see `fire`. NET-010
    fn apply_withdraw(&mut self, ws: &[usize]) -> (r: Vec<Token>)
        ensures
            final(self).places_spec() == old(self).places_spec(),
            final(self)@ == withdraw(old(self)@, place_set(ws@)),
            sorted(r@),
            forall|p: int|
                0 <= p < old(self).places_spec() ==> #[trigger] ids_in(r@, p) == if place_set(ws@).contains(
                    p as nat,
                ) {
                    old(self)@.tokens[p]
                } else {
                    Set::<TokenId>::empty()
                },
            forall|i: int|
                0 <= i < r@.len() ==> (#[trigger] r@[i]).place < old(self).places_spec() && r@[i].time
                    == old(self)@.time[r@[i].id as nat],
    {
        proof {
            use_type_invariant(&*self);
        }
        let ghost old_rows = self.tokens@;
        let ghost m0 = self@;
        let ghost ps = place_set(ws@);
        let mut removed: Vec<Token> = Vec::new();
        // Without withdrawn places the marking stays as it is; this spares a copy of the rows on every firing.
        if ws.is_empty() {
            proof {
                places_of(ws@).to_set_ensures();
                assert(ps =~= Set::empty());
                let v = withdraw(m0, ps);
                assert(v.tokens =~= m0.tokens);
                assert(v.time =~= m0.time);
                assert forall|p: int| 0 <= p < self.places implies #[trigger] ids_in(removed@, p) == Set::<
                    TokenId,
                >::empty() by {
                    assert(ids_in(removed@, p) =~= Set::<TokenId>::empty());
                }
            }
            return removed;
        }
        let mut tokens: Vec<Token> = Vec::new();
        let mut i: usize = 0;
        while i < self.tokens.len()
            invariant
                self.inv(),
                old_rows == self.tokens@,
                m0 == self@,
                ps == place_set(ws@),
                i <= old_rows.len(),
                sorted(tokens@),
                sorted(removed@),
                forall|a: int|
                    0 <= a < tokens@.len() ==> (#[trigger] tokens@[a]).id < self.next && tokens@[a].place
                        < self.places,
                forall|a: int| 0 <= a < tokens@.len() ==> old_rows.contains(#[trigger] tokens@[a]),
                forall|a: int| 0 <= a < removed@.len() ==> old_rows.contains(#[trigger] removed@[a]),
                forall|a: int| 0 <= a < removed@.len() ==> (#[trigger] removed@[a]).place < self.places,
                i < old_rows.len() ==> forall|a: int|
                    0 <= a < tokens@.len() ==> (#[trigger] tokens@[a]).id < old_rows[i as int].id,
                i < old_rows.len() ==> forall|a: int|
                    0 <= a < removed@.len() ==> (#[trigger] removed@[a]).id < old_rows[i as int].id,
                forall|q: int|
                    0 <= q < self.places ==> #[trigger] ids_in(tokens@, q) == if ps.contains(q as nat) {
                        Set::<TokenId>::empty()
                    } else {
                        ids_in(old_rows.subrange(0, i as int), q)
                    },
                forall|q: int|
                    0 <= q < self.places ==> #[trigger] ids_in(removed@, q) == if ps.contains(q as nat) {
                        ids_in(old_rows.subrange(0, i as int), q)
                    } else {
                        Set::<TokenId>::empty()
                    },
            decreases self.tokens.len() - i,
        {
            let k = self.tokens[i];
            let gone = contains_place(ws, k.place);
            let ghost before = tokens@;
            let ghost before_removed = removed@;
            if gone {
                removed.push(k);
            } else {
                tokens.push(k);
            }
            proof {
                assert(old_rows[i as int] == k);
                assert forall|a: int| 0 <= a < tokens@.len() implies old_rows.contains(#[trigger] tokens@[a]) by {
                    if a < before.len() {
                        assert(tokens@[a] == before[a]);
                    }
                }
                assert forall|a: int| 0 <= a < removed@.len() implies old_rows.contains(#[trigger] removed@[a]) by {
                    if a < before_removed.len() {
                        assert(removed@[a] == before_removed[a]);
                    }
                }
                assert forall|q: int| 0 <= q < self.places implies #[trigger] ids_in(tokens@, q) == if ps.contains(
                    q as nat,
                ) {
                    Set::<TokenId>::empty()
                } else {
                    ids_in(old_rows.subrange(0, i + 1), q)
                } by {
                    lemma_ids_in_prefix(old_rows, i as int, q);
                    if !gone {
                        lemma_ids_in_push(before, k, q);
                    }
                }
                assert forall|q: int| 0 <= q < self.places implies #[trigger] ids_in(removed@, q) == if ps.contains(
                    q as nat,
                ) {
                    ids_in(old_rows.subrange(0, i + 1), q)
                } else {
                    Set::<TokenId>::empty()
                } by {
                    lemma_ids_in_prefix(old_rows, i as int, q);
                    if gone {
                        lemma_ids_in_push(before_removed, k, q);
                    }
                }
                if i + 1 < old_rows.len() {
                    assert(old_rows[i as int].id < old_rows[i + 1].id);
                }
            }
            i += 1;
        }
        proof {
            assert(old_rows.subrange(0, old_rows.len() as int) =~= old_rows);
            lemma_withdraw_rows(self.places, old_rows, tokens@, self.start as nat, self.next, ps);
            assert forall|a: int| 0 <= a < removed@.len() implies (#[trigger] removed@[a]).place < self.places
                && removed@[a].time == m0.time[removed@[a].id as nat] by {
                lemma_row(self.places, old_rows, self.start as nat, self.next, removed@[a]);
            }
        }
        *self = Marking { places: self.places, tokens, start: self.start, next: self.next };
        removed
    }

    /// NET-010: the withdrawn tokens of a firing in terms of the marking `m0` before it; see `fire`. `m1` is the
    /// marking after `fire`, and `r` the tokens that `apply_withdraw` returned from it.
    proof fn lemma_withdrawn(
        net: SpecNet,
        m0: SpecMarking,
        t: nat,
        b: SpecBinding,
        m1: SpecMarking,
        r: Seq<Token>,
    )
        requires
            well_formed(net),
            is_marking(net, m0),
            enabled_by(net, m0, t, b),
            m1 == fire(net, m0, t, b),
            sorted(r),
            forall|p: int|
                0 <= p < net.places ==> #[trigger] ids_in(r, p) == if net.transitions[
                    t as int].withdraw.to_set().contains(p as nat) {
                    m1.tokens[p]
                } else {
                    Set::<TokenId>::empty()
                },
            forall|i: int|
                0 <= i < r.len() ==> (#[trigger] r[i]).place < net.places && r[i].time == m1.time[r[i].id as nat],
        ensures
            forall|p: int|
                0 <= p < net.places ==> #[trigger] ids_in(r, p) == if net.transitions[t as int].withdraw.contains(
                    p as nat,
                ) {
                    m0.tokens[p].difference(b[p].to_set())
                } else {
                    Set::<TokenId>::empty()
                },
            forall|i: int|
                0 <= i < r.len() ==> (#[trigger] r[i]).place < net.places && r[i].time == m0.time[r[i].id as nat],
    {
        let ws = net.transitions[t as int].withdraw;
        ws.to_set_ensures();
        crate::proofs::lemma_fire_spares_inbox(net, m0, t, b);
        crate::proofs::lemma_fire_effect(net, m0, t, b);
        crate::proofs::lemma_fire_times(net, m0, t, b);
        assert forall|p: int| 0 <= p < net.places && #[trigger] ws.contains(p as nat) implies net.inbox.contains(
            p as nat,
        ) && m1.tokens[p] == m0.tokens[p].difference(b[p].to_set()) by {
            let k = choose|k: int| 0 <= k < ws.len() && ws[k] == p as nat;
            assert(net.inbox.contains(ws[k]));
            b[p].to_set_ensures();
            assert(m1.tokens[p] <= m0.tokens[p]);
            assert forall|id: TokenId| m1.tokens[p].contains(id) <==> #[trigger] m0.tokens[p].difference(
                b[p].to_set(),
            ).contains(id) by {
                if m1.tokens[p].contains(id) {
                    assert(m0.tokens[p].contains(id));
                    if b[p].contains(id) {
                        let a = choose|a: int| 0 <= a < b[p].len() && b[p][a] == id;
                        assert(!m1.tokens[p].contains(b[p][a]));
                    }
                }
                if m0.tokens[p].difference(b[p].to_set()).contains(id) {
                    assert(m1.tokens[p] == m0.tokens[p].difference(b[p].to_set()).union(
                        fresh(net.transitions[t as int].post, m0.next, p),
                    ));
                }
            }
            assert(m1.tokens[p] =~= m0.tokens[p].difference(b[p].to_set()));
        }
        assert forall|p: int| 0 <= p < net.places implies #[trigger] ids_in(r, p) == if ws.contains(p as nat) {
            m0.tokens[p].difference(b[p].to_set())
        } else {
            Set::<TokenId>::empty()
        } by {
            if ws.contains(p as nat) {
                assert(m1.tokens[p] == m0.tokens[p].difference(b[p].to_set()));
            }
        }
        assert forall|i: int| 0 <= i < r.len() implies (#[trigger] r[i]).place < net.places && r[i].time
            == m0.time[r[i].id as nat] by {
            let p = r[i].place as int;
            let id = r[i].id as nat;
            lemma_ids_in_has(r, p, i);
            assert(ids_in(r, p).contains(id));
            if !ws.contains(p as nat) {
                assert(ids_in(r, p) == Set::<TokenId>::empty());
            }
            assert(m1.tokens[p] == m0.tokens[p].difference(b[p].to_set()));
            assert(m0.tokens[p].contains(id));
            assert(id < m0.next);
            assert(m1.tokens[p].contains(id));
        }
    }

    /// Writes a token with timestamp `time` into the inbox place `p` and returns it; see `write_inbox`.
    fn apply_inbox(&mut self, Ghost(net): Ghost<SpecNet>, p: usize, time: Timestamp) -> (r: Result<Token, ()>)
        requires
            well_formed(net),
            old(self).places_spec() == net.places,
            p < net.places,
            net.inbox.contains(p as nat),
        ensures
            final(self).places_spec() == old(self).places_spec(),
            match r {
                Ok(k) => {
                    &&& final(self)@ == write_inbox(net, old(self)@, p as nat, time as nat)
                    &&& k.id as nat == old(self)@.next
                    &&& k.place == p
                    &&& k.time == time
                },
                Err(()) => *final(self) == *old(self) && old(self)@.next == Id::MAX,
            },
    {
        proof {
            use_type_invariant(&*self);
            self.lemma_marking(net);
        }
        if self.next == Id::MAX {
            return Err(());
        }
        let k = Token { id: self.next, place: p, time };
        let ghost old_rows = self.tokens@;
        let ghost m0 = self@;
        let mut tokens: Vec<Token> = Vec::new();
        let mut i: usize = 0;
        while i < self.tokens.len()
            invariant
                old_rows == self.tokens@,
                i <= old_rows.len(),
                tokens@ == old_rows.subrange(0, i as int),
            decreases self.tokens.len() - i,
        {
            tokens.push(self.tokens[i]);
            proof {
                assert(tokens@ =~= old_rows.subrange(0, i + 1));
            }
            i += 1;
        }
        tokens.push(k);
        proof {
            let s = tokens@;
            assert(s =~= old_rows.push(k));
            assert forall|a: int, c: int| 0 <= a < c < s.len() implies #[trigger] s[a].id < #[trigger] s[c].id by {
                if c < old_rows.len() {
                    assert(s[a] == old_rows[a] && s[c] == old_rows[c]);
                } else {
                    assert(s[a] == old_rows[a]);
                }
            }
            assert forall|a: int| 0 <= a < s.len() implies (#[trigger] s[a]).id < self.next + 1 && s[a].place
                < self.places by {
                if a < old_rows.len() {
                    assert(s[a] == old_rows[a]);
                }
            }
            let v = rows_view(self.places as nat, s, self.start as nat, (self.next + 1) as nat);
            let wr = write_inbox(net, m0, p as nat, time as nat);
            crate::proofs::lemma_write_inbox(net, m0, p as nat, time as nat);
            assert forall|q: int| 0 <= q < self.places implies #[trigger] v.tokens[q] == wr.tokens[q] by {
                lemma_ids_in_push(old_rows, k, q);
            }
            assert(v.tokens =~= wr.tokens);
            lemma_union_all(m0.tokens);
            lemma_union_all(wr.tokens);
            assert forall|id: TokenId| #[trigger] union_all(v.tokens).contains(id) implies time_of(s, id)
                == wr.time[id] by {
                lemma_time_of_push(old_rows, k, id);
                if id != m0.next {
                    let q = choose|q: int| 0 <= q < wr.tokens.len() && #[trigger] wr.tokens[q].contains(id);
                    assert(m0.tokens[q].contains(id));
                    assert(union_all(m0.tokens).contains(id));
                }
            }
            assert(v.time =~= wr.time);
        }
        *self = Marking { places: self.places, tokens, start: self.start, next: self.next + 1 };
        Ok(k)
    }

    /// FIRE-004, NET-010: replays journal `j` from the initial marking with `counts[p]` tokens in place `p` and the
    /// start time `start`; every firing empties its withdrawn places.
    pub fn replay(
        net: &Net,
        counts: &[usize],
        start: Timestamp,
        j: &[JournalEntry],
    ) -> (r: Result<Marking, ReplayError>)
        ensures
            match r {
                Ok(m) => replay(net@, weights(counts@), start as nat, journal(j@)) == Some(m@),
                Err(ReplayError::WrongNet) => counts@.len() != net@.places,
                Err(ReplayError::InitialIdsExhausted) => counts@.len() == net@.places && total(weights(counts@))
                    > Id::MAX,
                Err(ReplayError::DoesNotFit { index }) => {
                    &&& replay(net@, weights(counts@), start as nat, journal(j@)) is None
                    &&& index < j@.len()
                    &&& replay(net@, weights(counts@), start as nat, journal(j@).subrange(0, index as int))
                        matches Some(m) && step(net@, m, journal(j@)[index as int]) is None
                },
                Err(ReplayError::IdsExhausted { index }) => exhausted_at(
                    net@,
                    weights(counts@),
                    start as nat,
                    journal(j@),
                    index as int,
                ),
            },
    {
        let mut m = match Marking::initial(net, counts, start) {
            Ok(m) => m,
            Err(MarkingError::IdsExhausted) => return Err(ReplayError::InitialIdsExhausted),
            Err(_) => return Err(ReplayError::WrongNet),
        };
        let ghost w = weights(counts@);
        let ghost jj = journal(j@);
        let mut i: usize = 0;
        while i < j.len()
            invariant
                jj == journal(j@),
                w == weights(counts@),
                i <= j@.len(),
                m.places_spec() == net@.places,
                replay(net@, w, start as nat, jj.subrange(0, i as int)) == Some(m@),
            decreases j.len() - i,
        {
            let ghost before = m@;
            proof {
                use_type_invariant(&m);
                use_type_invariant(net);
                m.lemma_marking(net@);
                assert(jj.subrange(0, i + 1).drop_last() =~= jj.subrange(0, i as int));
                assert(jj.subrange(0, i + 1).last() == j@[i as int]@);
                assert(jj[i as int] == j@[i as int]@);
            }
            match &j[i] {
                JournalEntry::Fire { transition, binding } => {
                    if !m.enabled_by(net, *transition, binding) {
                        proof {
                            assert(step(net@, before, jj[i as int]) is None);
                            assert(replay(net@, w, start as nat, jj.subrange(0, i + 1)) is None);
                            crate::proofs::lemma_replay_prefix_none(
                                net@,
                                Some(initial(w, start as nat)),
                                jj,
                                i + 1,
                            );
                        }
                        return Err(ReplayError::DoesNotFit { index: i });
                    }
                    let now = m.firing_time(binding);
                    match m.apply_firing(net, *transition, binding, now) {
                        Ok(_) => {
                            proof {
                                net.lemma_view(*transition as int);
                            }
                            m.apply_withdraw(net.transitions[*transition].withdraw.as_slice());
                        },
                        Err(()) => {
                            proof {
                                assert(exhausted_at(net@, w, start as nat, jj, i as int));
                            }
                            return Err(ReplayError::IdsExhausted { index: i });
                        },
                    }
                },
                JournalEntry::Inbox { place, time } => {
                    if *place >= net.places || !contains_place(net.inbox.as_slice(), *place) {
                        proof {
                            assert(step(net@, before, jj[i as int]) is None);
                            assert(replay(net@, w, start as nat, jj.subrange(0, i + 1)) is None);
                            crate::proofs::lemma_replay_prefix_none(
                                net@,
                                Some(initial(w, start as nat)),
                                jj,
                                i + 1,
                            );
                        }
                        return Err(ReplayError::DoesNotFit { index: i });
                    }
                    match m.apply_inbox(Ghost(net@), *place, *time) {
                        Ok(_) => {},
                        Err(()) => {
                            proof {
                                assert(exhausted_at(net@, w, start as nat, jj, i as int));
                            }
                            return Err(ReplayError::IdsExhausted { index: i });
                        },
                    }
                },
            }
            i += 1;
        }
        assert(jj.subrange(0, jj.len() as int) =~= jj);
        Ok(m)
    }
}

/// Rows kept from `s` when the places `ps` are withdrawn stand for `withdraw` of the marking of `s`. NET-010
proof fn lemma_withdraw_rows(places: usize, s: Seq<Token>, kept: Seq<Token>, start: nat, next: u64, ps: Set<nat>)
    requires
        rows_ok(places, s, next),
        sorted(kept),
        forall|a: int| 0 <= a < kept.len() ==> s.contains(#[trigger] kept[a]),
        forall|q: int|
            0 <= q < places ==> #[trigger] ids_in(kept, q) == if ps.contains(q as nat) {
                Set::<TokenId>::empty()
            } else {
                ids_in(s, q)
            },
    ensures
        rows_view(places as nat, kept, start, next as nat) == withdraw(
            rows_view(places as nat, s, start, next as nat),
            ps,
        ),
{
    let m0 = rows_view(places as nat, s, start, next as nat);
    let v = rows_view(places as nat, kept, start, next as nat);
    let wv = withdraw(m0, ps);
    assert(v.tokens =~= wv.tokens);
    lemma_union_all(v.tokens);
    lemma_union_all(m0.tokens);
    assert forall|id: TokenId| #[trigger] union_all(v.tokens).contains(id) implies m0.time.dom().contains(id)
        && time_of(kept, id) == m0.time[id] by {
        let q = choose|q: int| 0 <= q < v.tokens.len() && #[trigger] v.tokens[q].contains(id);
        let c = lemma_ids_in_index(kept, q, id);
        lemma_time_of_sorted(kept, c);
        let d = choose|d: int| 0 <= d < s.len() && s[d] == kept[c];
        lemma_time_of_sorted(s, d);
        lemma_ids_in_has(s, q, d);
        assert(m0.tokens[q].contains(id));
    }
    assert(v.time =~= wv.time);
}

/// A row of a marking: its id lies in its place and carries its timestamp.
proof fn lemma_row(places: usize, s: Seq<Token>, start: nat, next: u64, k: Token)
    requires
        rows_ok(places, s, next),
        s.contains(k),
    ensures
        k.place < places,
        rows_view(places as nat, s, start, next as nat).tokens[k.place as int].contains(k.id as nat),
        rows_view(places as nat, s, start, next as nat).time.contains_key(k.id as nat),
        rows_view(places as nat, s, start, next as nat).time[k.id as nat] == k.time,
{
    let m = rows_view(places as nat, s, start, next as nat);
    let d = choose|d: int| 0 <= d < s.len() && s[d] == k;
    lemma_time_of_sorted(s, d);
    lemma_ids_in_has(s, k.place as int, d);
    lemma_union_all(m.tokens);
    assert(m.tokens[k.place as int].contains(k.id as nat));
}

/// Issues `w[p]` new tokens in each place `p`, with consecutive ids from `next`, place by place, all stamped `time`.
/// Returns the tokens and the next unused id, or `None` if the ids do not fit into `Id`.
fn issue(w: &[usize], next: Id, time: Timestamp) -> (r: Option<(Vec<Token>, Id)>)
    ensures
        match r {
            Some((tokens, n)) => issued_rows(tokens@, weights(w@), next as nat, time as nat) && n as int == next
                + total(weights(w@)),
            None => next + total(weights(w@)) > Id::MAX,
        },
{
    let ghost ww = weights(w@);
    let mut tokens: Vec<Token> = Vec::new();
    let mut cur = next;
    let mut p: usize = 0;
    while p < w.len()
        invariant
            ww == weights(w@),
            p <= w@.len(),
            tokens@.len() == offset(ww, p as int),
            cur as int == next + tokens@.len(),
            forall|i: int| 0 <= i < tokens@.len() ==> issued_at(tokens@, ww, next as nat, time as nat, i),
        decreases w.len() - p,
    {
        let n = w[p];
        let mut k: usize = 0;
        while k < n
            invariant
                ww == weights(w@),
                p < w@.len(),
                n == w@[p as int],
                k <= n,
                tokens@.len() == offset(ww, p as int) + k,
                cur as int == next + tokens@.len(),
                forall|i: int| 0 <= i < tokens@.len() ==> issued_at(tokens@, ww, next as nat, time as nat, i),
            decreases n - k,
        {
            if cur == Id::MAX {
                proof {
                    crate::proofs::lemma_offset_mono(ww, p as int + 1, ww.len() as int);
                }
                return None;
            }
            let ghost before = tokens@;
            tokens.push(Token { id: cur, place: p, time });
            proof {
                assert(tokens@[before.len() as int] == Token { id: cur, place: p, time });
                assert(ww[p as int] == n as nat);
                assert forall|i: int| 0 <= i < tokens@.len() implies issued_at(
                    tokens@,
                    ww,
                    next as nat,
                    time as nat,
                    i,
                ) by {
                    if i < before.len() {
                        assert(issued_at(before, ww, next as nat, time as nat, i));
                        assert(tokens@[i] == before[i]);
                    }
                }
            }
            cur += 1;
            k += 1;
        }
        p += 1;
    }
    Some((tokens, cur))
}

/// One output per request, in order, for a firing at time `now`, or `None` if a deadline lies above
/// `Timestamp::MAX`. NET-007, NET-008
fn outputs_at(requests: &[Request], now: Timestamp) -> (r: Option<Vec<Output>>)
    ensures
        match r {
            Some(v) => output_views(v@) == Seq::new(
                requests@.len(),
                |i: int| output_for(requests@[i]@, i as nat, now as nat),
            ),
            None => exists|i: int|
                0 <= i < requests@.len() && overflows(output_for(#[trigger] requests@[i]@, i as nat, now as nat)),
        },
{
    let mut v: Vec<Output> = Vec::new();
    let mut i: usize = 0;
    while i < requests.len()
        invariant
            i <= requests@.len(),
            v@.len() == i,
            forall|a: int| 0 <= a < i ==> (#[trigger] v@[a])@ == output_for(requests@[a]@, a as nat, now as nat),
        decreases requests.len() - i,
    {
        let o = match requests[i] {
            Request::Effect { result, failure } => Output::Effect { index: i, result, failure },
            Request::Timer { place, duration } => {
                if duration > Timestamp::MAX - now {
                    proof {
                        assert(overflows(output_for(requests@[i as int]@, i as nat, now as nat)));
                    }
                    return None;
                }
                Output::Timer { index: i, place, deadline: now + duration }
            },
        };
        v.push(o);
        i += 1;
    }
    assert(output_views(v@) =~= Seq::new(
        requests@.len(),
        |i: int| output_for(requests@[i]@, i as nat, now as nat),
    ));
    Some(v)
}

/// Whether `p` is one of the places `v` (the inbox places of a net, or the withdrawn places of a transition).
fn contains_place(v: &[usize], p: usize) -> (r: bool)
    ensures
        r == place_set(v@).contains(p as nat),
{
    proof {
        lemma_place_set(v@);
    }
    let mut i: usize = 0;
    while i < v.len()
        invariant
            i <= v@.len(),
            forall|k: int| 0 <= k < i ==> v@[k] != p,
        decreases v.len() - i,
    {
        if v[i] == p {
            proof {
                lemma_place_set(v@);
                assert(v@[i as int] as nat == p as nat);
            }
            return true;
        }
        i += 1;
    }
    false
}

fn contains(v: &[Id], id: Id) -> (r: bool)
    ensures
        r == v@.contains(id),
{
    let mut i: usize = 0;
    while i < v.len()
        invariant
            i <= v@.len(),
            forall|c: int| 0 <= c < i ==> v@[c] != id,
        decreases v.len() - i,
    {
        if v[i] == id {
            return true;
        }
        i += 1;
    }
    false
}

/// NET-004: the executable marking is canonical. Two markings with the same view hold the same token rows, so
/// equal inputs to `fire` give equal rows in the store.
pub proof fn lemma_marking_canonical(tracked m1: &Marking, tracked m2: &Marking)
    requires
        m1@ == m2@,
    ensures
        m1.tokens() == m2.tokens(),
{
    use_type_invariant(m1);
    use_type_invariant(m2);
    let s1 = m1.tokens();
    let s2 = m2.tokens();
    assert(m1@.tokens.len() == m1.places && m2@.tokens.len() == m2.places);
    lemma_union_all(m1@.tokens);
    assert forall|k: Token| s1.contains(k) <==> s2.contains(k) by {
        if s1.contains(k) {
            let i = choose|i: int| 0 <= i < s1.len() && s1[i] == k;
            lemma_ids_in_has(s1, k.place as int, i);
            assert(m1@.tokens[k.place as int] == ids_in(s1, k.place as int));
            assert(m2@.tokens[k.place as int] == ids_in(s2, k.place as int));
            let c = lemma_ids_in_index(s2, k.place as int, k.id as nat);
            assert(union_all(m1@.tokens).contains(k.id as nat));
            lemma_time_of_sorted(s1, i);
            lemma_time_of_sorted(s2, c);
            assert(m1@.time[k.id as nat] == time_of(s1, k.id as nat));
            assert(m2@.time[k.id as nat] == time_of(s2, k.id as nat));
            assert(s2[c].id == k.id && s2[c].place == k.place && s2[c].time == k.time);
            assert(s2[c] == k);
        }
        if s2.contains(k) {
            let i = choose|i: int| 0 <= i < s2.len() && s2[i] == k;
            lemma_ids_in_has(s2, k.place as int, i);
            assert(m1@.tokens[k.place as int] == ids_in(s1, k.place as int));
            assert(m2@.tokens[k.place as int] == ids_in(s2, k.place as int));
            let c = lemma_ids_in_index(s1, k.place as int, k.id as nat);
            assert(union_all(m1@.tokens).contains(k.id as nat));
            lemma_time_of_sorted(s1, c);
            lemma_time_of_sorted(s2, i);
            assert(m1@.time[k.id as nat] == time_of(s1, k.id as nat));
            assert(m2@.time[k.id as nat] == time_of(s2, k.id as nat));
            assert(s1[c].id == k.id && s1[c].place == k.place && s1[c].time == k.time);
            assert(s1[c] == k);
        }
    }
    lemma_sorted_eq(s1, s2);
}

} // verus!
