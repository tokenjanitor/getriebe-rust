//! Executable net core over machine integers, proven against `spec.rs`.
//!
//! The shell calls these functions as plain Rust, where `requires` clauses are not checked. Therefore no public
//! function has a `requires`: nets and markings can only be built through checked constructors (their fields are
//! private and a type invariant holds), and everything else is checked at run time and reported as an error.

#[cfg(verus_only)]
use crate::rows::*;
use crate::spec::*;
use vstd::prelude::*;

verus! {

/// Identity of a token.
pub type Id = u64;

/// A transition: one input and one output weight per place.
// `Clone` serves the shell; verified code does not clone, so the derived impl needs no specification.
#[verifier::allow(autoderive_clone_without_spec)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    pub pre: Vec<usize>,
    pub post: Vec<usize>,
}

/// A well-formed net. Built by `Net::new`.
#[derive(Debug)]
pub struct Net {
    places: usize,
    transitions: Vec<Transition>,
}

/// A token of a marking: its id and the place it lies in. This is also the row the store keeps per token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub id: Id,
    pub place: usize,
}

/// A marking: the tokens sorted by strictly increasing id, and the lowest unused id. Built by `Marking::initial`,
/// `Marking::from_parts` or `replay`, changed only by `fire`.
#[derive(Debug, PartialEq, Eq)]
pub struct Marking {
    places: usize,
    tokens: Vec<Token>,
    next: Id,
}

/// For each place, the ids of the tokens a firing consumes from it.
// `Clone` serves the shell; verified code does not clone, so the derived impl needs no specification.
#[verifier::allow(autoderive_clone_without_spec)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub consumed: Vec<Vec<Id>>,
}

/// The journal entry of one firing.
// `Clone` serves the shell; verified code does not clone, so the derived impl needs no specification.
#[verifier::allow(autoderive_clone_without_spec)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalEntry {
    pub transition: usize,
    pub binding: Binding,
}

/// What a firing changed: its journal entry (with the consumed tokens) and the produced tokens, in id order.
#[derive(Debug, PartialEq, Eq)]
pub struct Firing {
    pub entry: JournalEntry,
    pub produced: Vec<Token>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetError {
    /// A transition does not have exactly one weight per place.
    WeightCount { transition: usize },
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// The counts do not have the place count of the net.
    WrongNet,
    /// The initial marking needs more ids than `Id` holds.
    InitialIdsExhausted,
    /// Entry `index` is not enabled in the marking replayed so far: the journal does not fit the net.
    NotEnabled { index: usize },
    /// Entry `index` would issue an id above `Id::MAX`.
    IdsExhausted { index: usize },
}

// ---- Views ----

pub open spec fn weights(v: Seq<usize>) -> Seq<nat> {
    v.map_values(|x: usize| x as nat)
}

pub open spec fn ids(v: Seq<Id>) -> Seq<TokenId> {
    v.map_values(|x: Id| x as nat)
}

impl View for Transition {
    type V = SpecTransition;

    open spec fn view(&self) -> SpecTransition {
        SpecTransition { pre: weights(self.pre@), post: weights(self.post@) }
    }
}

impl View for Net {
    type V = SpecNet;

    closed spec fn view(&self) -> SpecNet {
        SpecNet { places: self.places as nat, transitions: self.transitions@.map_values(|t: Transition| t@) }
    }
}

impl View for Marking {
    type V = SpecMarking;

    closed spec fn view(&self) -> SpecMarking {
        rows_view(self.places as nat, self.tokens@, self.next as nat)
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
        SpecEntry { transition: self.transition as nat, binding: self.binding@ }
    }
}

// ---- Invariants ----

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
            net.places == self.places ==> is_marking(net, self@),
            is_marking(net, self@) ==> net.places == self.places,
    {
        if net.places == self.places {
            lemma_rows_marking(net, self.places, self.tokens@, self.next);
        }
    }
}

// ---- Construction ----

impl Net {
    pub fn new(places: usize, transitions: Vec<Transition>) -> (r: Result<Net, NetError>)
        ensures
            r matches Ok(n) ==> n@ == (SpecNet {
                places: places as nat,
                transitions: transitions@.map_values(|t: Transition| t@),
            }),
            r is Err <==> !well_formed(
                SpecNet { places: places as nat, transitions: transitions@.map_values(|t: Transition| t@) },
            ),
    {
        let ghost spec_net = SpecNet {
            places: places as nat,
            transitions: transitions@.map_values(|t: Transition| t@),
        };
        let mut i: usize = 0;
        while i < transitions.len()
            invariant
                spec_net == (SpecNet {
                    places: places as nat,
                    transitions: transitions@.map_values(|t: Transition| t@),
                }),
                i <= transitions@.len(),
                forall|k: int|
                    0 <= k < i ==> {
                        &&& (#[trigger] spec_net.transitions[k]).pre.len() == places
                        &&& spec_net.transitions[k].post.len() == places
                    },
            decreases transitions.len() - i,
        {
            assert(spec_net.transitions[i as int] == transitions@[i as int]@);
            if transitions[i].pre.len() != places || transitions[i].post.len() != places {
                return Err(NetError::WeightCount { transition: i });
            }
            i += 1;
        }
        Ok(Net { places, transitions })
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
}

impl Marking {
    /// The initial marking with `counts[p]` tokens in place `p`. NET-005
    pub fn initial(net: &Net, counts: &[usize]) -> (r: Result<Marking, MarkingError>)
        ensures
            match r {
                Ok(m) => counts@.len() == net@.places && m@ == initial(weights(counts@)) && m.places_spec()
                    == net@.places,
                Err(MarkingError::WrongNet) => counts@.len() != net@.places,
                Err(MarkingError::IdsExhausted) => counts@.len() == net@.places && total(weights(counts@))
                    > Id::MAX,
                Err(MarkingError::Malformed) => false,
            },
    {
        if counts.len() != net.places {
            return Err(MarkingError::WrongNet);
        }
        match issue(counts, 0) {
            None => Err(MarkingError::IdsExhausted),
            Some((tokens, next)) => {
                let ghost w = weights(counts@);
                proof {
                    lemma_issued(tokens@, w, 0);
                    assert(rows_view(net.places as nat, tokens@, next as nat).tokens =~= initial(w).tokens);
                }
                Ok(Marking { places: net.places, tokens, next })
            },
        }
    }

    /// A marking loaded from the store, checked against the invariant.
    pub fn from_parts(net: &Net, tokens: Vec<Token>, next: Id) -> (r: Result<Marking, MarkingError>)
        ensures
            r matches Ok(m) ==> m.tokens() == tokens@ && m@.next == next && is_marking(net@, m@),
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
        let m = Marking { places: net.places, tokens, next };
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

    pub fn next(&self) -> (r: Id)
        ensures
            r == self@.next,
    {
        self.next
    }
}

// ---- Enabling, firing, replay ----

pub open spec fn journal(j: Seq<JournalEntry>) -> Seq<SpecEntry> {
    j.map_values(|e: JournalEntry| e@)
}

/// Replay reaches entry `i` of `j` in a marking that enables it, but firing it would issue an id above `Id::MAX`.
pub open spec fn exhausted_at(net: SpecNet, counts: Seq<nat>, j: Seq<SpecEntry>, i: int) -> bool {
    let s = replay(net, counts, j.subrange(0, i));
    &&& 0 <= i < j.len()
    &&& s is Some
    &&& enabled_by(net, s.unwrap(), j[i].transition, j[i].binding)
    &&& s.unwrap().next + total(net.transitions[j[i].transition as int].post) > Id::MAX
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

    /// NET-003, NET-004, NET-005, FIRE-004: fires `t` with binding `b` in place. On success the marking is the
    /// abstract `fire`, the entry replays from the old marking to the new one, and the produced tokens are exactly the
    /// fresh ones. On an error the marking is unchanged.
    pub fn fire(&mut self, net: &Net, t: usize, b: Binding) -> (r: Result<Firing, FireError>)
        ensures
            match r {
                Ok(f) => {
                    &&& is_marking(net@, old(self)@)
                    &&& enabled_by(net@, old(self)@, t as nat, b@)
                    &&& final(self)@ == fire(net@, old(self)@, t as nat, b@)
                    &&& f.entry@ == (SpecEntry { transition: t as nat, binding: b@ })
                    &&& replay_step(net@, Some(old(self)@), f.entry@) == Some(final(self)@)
                    &&& forall|p: int, id: TokenId|
                        0 <= p < net@.places ==> (fresh(net@.transitions[t as int].post, old(self)@.next, p).contains(
                            id,
                        ) <==> exists|i: int|
                            #![trigger f.produced@[i]]
                            0 <= i < f.produced@.len() && f.produced@[i].id == id && f.produced@[i].place == p)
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
            },
    {
        match self.fire_ref(net, t, &b) {
            Ok(produced) => {
                let f = Firing { entry: JournalEntry { transition: t, binding: b }, produced };
                proof {
                    let post = net@.transitions[t as int].post;
                    let s = f.produced@;
                    assert forall|p: int, id: TokenId| 0 <= p < net@.places implies (fresh(
                        post,
                        old(self)@.next,
                        p,
                    ).contains(id) <==> exists|i: int| #![trigger s[i]] 0 <= i < s.len() && s[i].id == id && s[i].place == p) by {
                        lemma_ids_in(s, p);
                        assert(ids_in(s, p).contains(id) == fresh(post, old(self)@.next, p).contains(id));
                        if exists|i: int| #![trigger s[i]] 0 <= i < s.len() && s[i].id == id && s[i].place == p {
                            let i = choose|i: int| #![trigger s[i]] 0 <= i < s.len() && s[i].id == id && s[i].place == p;
                            assert(s[i].place as int == p && s[i].id as nat == id);
                        }
                        if ids_in(s, p).contains(id) {
                            let i = lemma_ids_in_index(s, p, id);
                            assert(s[i].id == id && s[i].place == p);
                        }
                    }
                    assert(replay_step(net@, Some(old(self)@), f.entry@) == Some(self@));
                }
                Ok(f)
            },
            Err(e) => Err(e),
        }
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

    /// Fires `t` with binding `b` and returns the produced tokens; see `fire`.
    fn fire_ref(&mut self, net: &Net, t: usize, b: &Binding) -> (r: Result<Vec<Token>, FireError>)
        ensures
            match r {
                Ok(produced) => {
                    &&& is_marking(net@, old(self)@)
                    &&& enabled_by(net@, old(self)@, t as nat, b@)
                    &&& final(self)@ == fire(net@, old(self)@, t as nat, b@)
                    &&& final(self).places_spec() == old(self).places_spec()
                    &&& forall|p: int|
                        0 <= p < net@.places ==> #[trigger] ids_in(produced@, p) == fresh(
                            net@.transitions[t as int].post,
                            old(self)@.next,
                            p,
                        )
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
            },
    {
        proof {
            use_type_invariant(&*self);
            use_type_invariant(net);
            self.lemma_marking(net@);
        }
        if !self.enabled_by(net, t, b) {
            return Err(FireError::NotEnabled);
        }
        proof {
            net.lemma_view(t as int);
        }
        let ghost w = net@.transitions[t as int].post;
        let ghost m0 = self@;
        let ghost old_rows = self.tokens@;
        let (produced, next) = match issue(net.transitions[t].post.as_slice(), self.next) {
            None => return Err(FireError::IdsExhausted),
            Some(r) => r,
        };
        proof {
            lemma_issued(produced@, w, self.next as nat);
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
                assert(b@[k.place as int] == ids(b.consumed@[k.place as int]@));
                b@[k.place as int].to_set_ensures();
                assert(keep == !b@[k.place as int].to_set().contains(k.id as nat)) by {
                    if b@[k.place as int].contains(k.id as nat) {
                        let a = choose|a: int| 0 <= a < b@[k.place as int].len() && b@[k.place as int][a] == k.id as nat;
                        assert(b.consumed@[k.place as int]@[a] == k.id);
                    }
                    if b.consumed@[k.place as int]@.contains(k.id) {
                        let a = choose|a: int| 0 <= a < b.consumed@[k.place as int]@.len() && b.consumed@[k.place as int]@[a] == k.id;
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
                assert(issued_at(produced@, w, self.next as nat, c));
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
            assert(produced@.subrange(0, produced@.len() as int) =~= produced@);
            assert forall|q: int| 0 <= q < self.places implies #[trigger] ids_in(tokens@, q) == fire(
                net@,
                m0,
                t as nat,
                b@,
            ).tokens[q] by {
                lemma_ids_in_concat(kept, produced@, q);
            }
            assert(rows_view(self.places as nat, tokens@, next as nat).tokens =~= fire(net@, m0, t as nat, b@).tokens);
        }
        *self = Marking { places: self.places, tokens, next };
        Ok(produced)
    }

    /// FIRE-004: replays journal `j` from the initial marking with `counts[p]` tokens in place `p`.
    pub fn replay(net: &Net, counts: &[usize], j: &[JournalEntry]) -> (r: Result<Marking, ReplayError>)
        ensures
            match r {
                Ok(m) => replay(net@, weights(counts@), journal(j@)) == Some(m@),
                Err(ReplayError::WrongNet) => counts@.len() != net@.places,
                Err(ReplayError::InitialIdsExhausted) => counts@.len() == net@.places && total(weights(counts@))
                    > Id::MAX,
                Err(ReplayError::NotEnabled { .. }) => replay(net@, weights(counts@), journal(j@)) is None,
                Err(ReplayError::IdsExhausted { index }) => exhausted_at(
                    net@,
                    weights(counts@),
                    journal(j@),
                    index as int,
                ),
            },
    {
        let mut m = match Marking::initial(net, counts) {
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
                replay(net@, w, jj.subrange(0, i as int)) == Some(m@),
            decreases j.len() - i,
        {
            let ghost before = m@;
            proof {
                use_type_invariant(&m);
                m.lemma_marking(net@);
                assert(jj.subrange(0, i + 1).drop_last() =~= jj.subrange(0, i as int));
                assert(jj.subrange(0, i + 1).last() == j@[i as int]@);
                assert(jj[i as int] == j@[i as int]@);
            }
            match m.fire_ref(net, j[i].transition, &j[i].binding) {
                Ok(_) => {},
                Err(FireError::NotEnabled) => {
                    proof {
                        assert(m@ == before);
                        assert(is_marking(net@, before));
                        assert(!enabled_by(net@, before, jj[i as int].transition, jj[i as int].binding));
                        assert(replay_step(net@, Some(before), jj[i as int]) is None);
                        assert(replay(net@, w, jj.subrange(0, i + 1)) is None);
                        lemma_replay_prefix_none(net@, Some(initial(w)), jj, i + 1);
                    }
                    return Err(ReplayError::NotEnabled { index: i });
                },
                Err(FireError::IdsExhausted) => {
                    proof {
                        assert(m@ == before);
                        assert(enabled_by(net@, before, jj[i as int].transition, jj[i as int].binding));
                        assert(exhausted_at(net@, w, jj, i as int));
                    }
                    return Err(ReplayError::IdsExhausted { index: i });
                },
            }
            i += 1;
        }
        assert(jj.subrange(0, jj.len() as int) =~= jj);
        Ok(m)
    }
}

/// If a prefix of a journal does not replay, the whole journal does not.
proof fn lemma_replay_prefix_none(net: SpecNet, s: Option<SpecMarking>, j: Seq<SpecEntry>, i: int)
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

/// Issues `w[p]` new tokens in each place `p`, with consecutive ids from `next`, place by place. Returns the tokens
/// and the next unused id, or `None` if the ids do not fit into `Id`.
fn issue(w: &[usize], next: Id) -> (r: Option<(Vec<Token>, Id)>)
    ensures
        match r {
            Some((tokens, n)) => issued(tokens@, weights(w@), next as nat) && n as int == next + total(weights(w@)),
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
            forall|i: int| 0 <= i < tokens@.len() ==> issued_at(tokens@, ww, next as nat, i),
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
                forall|i: int| 0 <= i < tokens@.len() ==> issued_at(tokens@, ww, next as nat, i),
            decreases n - k,
        {
            if cur == Id::MAX {
                proof {
                    crate::proofs::lemma_offset_mono(ww, p as int + 1, ww.len() as int);
                }
                return None;
            }
            let ghost before = tokens@;
            tokens.push(Token { id: cur, place: p });
            proof {
                assert(tokens@[before.len() as int] == Token { id: cur, place: p });
                assert(ww[p as int] == n as nat);
                assert forall|i: int| 0 <= i < tokens@.len() implies issued_at(tokens@, ww, next as nat, i) by {
                    if i < before.len() {
                        assert(issued_at(before, ww, next as nat, i));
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

/// Row `i` of `s` is the `i`-th id issued from `next`, in the place whose block of `w` contains `i`.
pub open spec fn issued_at(s: Seq<Token>, w: Seq<nat>, next: nat, i: int) -> bool {
    &&& s[i].id == next + i
    &&& s[i].place < w.len()
    &&& offset(w, s[i].place as int) <= i < offset(w, s[i].place as int) + w[s[i].place as int]
}

/// The rows issued for weights `w` from `next`.
pub open spec fn issued(s: Seq<Token>, w: Seq<nat>, next: nat) -> bool {
    &&& s.len() == total(w)
    &&& forall|i: int| 0 <= i < s.len() ==> issued_at(s, w, next, i)
}

/// Issued rows are sorted, lie in `next .. next + total(w)`, and hold exactly the fresh ids of each place.
proof fn lemma_issued(s: Seq<Token>, w: Seq<nat>, next: nat)
    requires
        issued(s, w, next),
    ensures
        sorted(s),
        forall|i: int| 0 <= i < s.len() ==> next <= (#[trigger] s[i]).id < next + total(w) && s[i].place < w.len(),
        forall|p: int| 0 <= p < w.len() ==> #[trigger] ids_in(s, p) == fresh(w, next, p),
{
    crate::proofs::lemma_fresh(w, next);
    assert forall|a: int, c: int| 0 <= a < c < s.len() implies #[trigger] s[a].id < #[trigger] s[c].id by {
        assert(issued_at(s, w, next, a) && issued_at(s, w, next, c));
    }
    assert forall|i: int| 0 <= i < s.len() implies next <= (#[trigger] s[i]).id < next + total(w) && s[i].place
        < w.len() by {
        assert(issued_at(s, w, next, i));
    }
    assert forall|p: int| 0 <= p < w.len() implies #[trigger] ids_in(s, p) == fresh(w, next, p) by {
        assert forall|id: TokenId| #[trigger] ids_in(s, p).contains(id) <==> fresh(w, next, p).contains(id) by {
            if ids_in(s, p).contains(id) {
                let i = lemma_ids_in_index(s, p, id);
                assert(issued_at(s, w, next, i));
            }
            if fresh(w, next, p).contains(id) {
                let i = id - next;
                crate::proofs::lemma_offset_mono(w, p + 1, w.len() as int);
                assert(issued_at(s, w, next, i));
                let q = s[i].place as int;
                if q < p {
                    crate::proofs::lemma_offset_mono(w, q + 1, p);
                } else if q > p {
                    crate::proofs::lemma_offset_mono(w, p + 1, q);
                }
                lemma_ids_in_has(s, p, i);
            }
        }
        assert(ids_in(s, p) =~= fresh(w, next, p));
    }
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
    assert forall|k: Token| s1.contains(k) <==> s2.contains(k) by {
        if s1.contains(k) {
            let i = choose|i: int| 0 <= i < s1.len() && s1[i] == k;
            lemma_ids_in_has(s1, k.place as int, i);
            assert(m1@.tokens[k.place as int] == ids_in(s1, k.place as int));
            assert(m2@.tokens[k.place as int] == ids_in(s2, k.place as int));
            let c = lemma_ids_in_index(s2, k.place as int, k.id as nat);
            assert(s2[c] == k);
        }
        if s2.contains(k) {
            let i = choose|i: int| 0 <= i < s2.len() && s2[i] == k;
            lemma_ids_in_has(s2, k.place as int, i);
            assert(m1@.tokens[k.place as int] == ids_in(s1, k.place as int));
            assert(m2@.tokens[k.place as int] == ids_in(s2, k.place as int));
            let c = lemma_ids_in_index(s1, k.place as int, k.id as nat);
            assert(s1[c] == k);
        }
    }
    lemma_sorted_eq(s1, s2);
}

} // verus!
