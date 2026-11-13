//! Executable net core over machine integers, proven against `spec.rs`.
//!
//! The shell calls these functions as plain Rust, where `requires` clauses are not checked. Therefore no public
//! function has a `requires`: nets and markings can only be built through checked constructors (their fields are
//! private and a type invariant holds), and everything else is checked at run time and reported as an error.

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
        SpecNet {
            places: self.places as nat,
            transitions: self.transitions@.map_values(|t: Transition| t@),
        }
    }
}

impl View for Marking {
    type V = SpecMarking;

    closed spec fn view(&self) -> SpecMarking {
        SpecMarking {
            tokens: Seq::new(
                self.places as nat,
                |p: int| ids(self.tokens@.filter(|k: Token| k.place == p).map_values(|k: Token| k.id)).to_set(),
            ),
            next: self.next as nat,
        }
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
}

impl Marking {
    #[verifier::type_invariant]
    closed spec fn inv(&self) -> bool {
        &&& forall|i: int, k: int| 0 <= i < k < self.tokens@.len() ==> self.tokens@[i].id < self.tokens@[k].id
        &&& forall|i: int| 0 <= i < self.tokens@.len() ==> self.tokens@[i].id < self.next
        &&& forall|i: int| 0 <= i < self.tokens@.len() ==> self.tokens@[i].place < self.places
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
            r is Err <==> !well_formed(SpecNet {
                places: places as nat,
                transitions: transitions@.map_values(|t: Transition| t@),
            }),
    {
        let mut i: usize = 0;
        while i < transitions.len()
            decreases transitions.len() - i,
        {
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
                Ok(m) => counts@.len() == net@.places && m@ == initial(weights(counts@)),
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
            Some((tokens, next)) => Ok(Marking { places: net.places, tokens, next }),
        }
    }

    /// A marking loaded from the store, checked against the invariant.
    pub fn from_parts(net: &Net, tokens: Vec<Token>, next: Id) -> (r: Result<Marking, MarkingError>)
        ensures
            r matches Ok(m) ==> m.tokens() == tokens@ && m@.next == next && is_marking(net@, m@),
    {
        let mut i: usize = 0;
        while i < tokens.len()
            decreases tokens.len() - i,
        {
            if tokens[i].id >= next || tokens[i].place >= net.places {
                return Err(MarkingError::Malformed);
            }
            if i > 0 && tokens[i - 1].id >= tokens[i].id {
                return Err(MarkingError::Malformed);
            }
            i += 1;
        }
        Ok(Marking { places: net.places, tokens, next })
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
        if self.places != net.places || t >= net.transitions.len() {
            return false;
        }
        let pre = &net.transitions[t].pre;
        let mut p: usize = 0;
        while p < self.places
            decreases self.places - p,
        {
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
        if self.places != net.places || t >= net.transitions.len() {
            return None;
        }
        let pre = &net.transitions[t].pre;
        let mut consumed: Vec<Vec<Id>> = Vec::new();
        let mut p: usize = 0;
        while p < self.places
            decreases self.places - p,
        {
            let ids = self.lowest(p, pre[p]);
            if ids.len() < pre[p] {
                return None;
            }
            consumed.push(ids);
            p += 1;
        }
        Some(Binding { consumed })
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
            Ok(produced) => Ok(Firing { entry: JournalEntry { transition: t, binding: b }, produced }),
            Err(e) => Err(e),
        }
    }

    /// Number of tokens in place `p`.
    fn count(&self, p: usize) -> (r: usize) {
        let mut n: usize = 0;
        let mut i: usize = 0;
        while i < self.tokens.len()
            decreases self.tokens.len() - i,
        {
            if self.tokens[i].place == p {
                n += 1;
            }
            i += 1;
        }
        n
    }

    /// The ids of the at most `k` tokens with the lowest ids in place `p`, in increasing order.
    fn lowest(&self, p: usize, k: usize) -> (r: Vec<Id>) {
        let mut ids: Vec<Id> = Vec::new();
        let mut i: usize = 0;
        while i < self.tokens.len() && ids.len() < k
            decreases self.tokens.len() - i,
        {
            if self.tokens[i].place == p {
                ids.push(self.tokens[i].id);
            }
            i += 1;
        }
        ids
    }

    /// Whether place `p` holds the token `id`.
    fn holds(&self, p: usize, id: Id) -> (r: bool) {
        let mut i: usize = 0;
        while i < self.tokens.len()
            decreases self.tokens.len() - i,
        {
            if self.tokens[i].id == id {
                return self.tokens[i].place == p;
            }
            i += 1;
        }
        false
    }

    /// Whether `b` enables `t` in this marking.
    fn enabled_by(&self, net: &Net, t: usize, b: &Binding) -> (r: bool) {
        if self.places != net.places || t >= net.transitions.len() || b.consumed.len() != net.places {
            return false;
        }
        let pre = &net.transitions[t].pre;
        let mut p: usize = 0;
        while p < self.places
            decreases self.places - p,
        {
            let ids = &b.consumed[p];
            if ids.len() != pre[p] {
                return false;
            }
            let mut i: usize = 0;
            while i < ids.len()
                decreases ids.len() - i,
            {
                if !self.holds(p, ids[i]) {
                    return false;
                }
                let mut k: usize = 0;
                while k < i
                    decreases i - k,
                {
                    if ids[k] == ids[i] {
                        return false;
                    }
                    k += 1;
                }
                i += 1;
            }
            p += 1;
        }
        true
    }

    /// Fires `t` with binding `b` and returns the produced tokens; see `fire`.
    fn fire_ref(&mut self, net: &Net, t: usize, b: &Binding) -> (r: Result<Vec<Token>, FireError>) {
        if !self.enabled_by(net, t, b) {
            return Err(FireError::NotEnabled);
        }
        let (produced, next) = match issue(net.transitions[t].post.as_slice(), self.next) {
            None => return Err(FireError::IdsExhausted),
            Some(r) => r,
        };
        let mut tokens: Vec<Token> = Vec::new();
        let mut i: usize = 0;
        while i < self.tokens.len()
            decreases self.tokens.len() - i,
        {
            let k = self.tokens[i];
            if !contains(b.consumed[k.place].as_slice(), k.id) {
                tokens.push(k);
            }
            i += 1;
        }
        let mut i: usize = 0;
        while i < produced.len()
            decreases produced.len() - i,
        {
            tokens.push(produced[i]);
            i += 1;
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
        let mut i: usize = 0;
        while i < j.len()
            decreases j.len() - i,
        {
            match m.fire_ref(net, j[i].transition, &j[i].binding) {
                Ok(_) => {},
                Err(FireError::NotEnabled) => return Err(ReplayError::NotEnabled { index: i }),
                Err(FireError::IdsExhausted) => return Err(ReplayError::IdsExhausted { index: i }),
            }
            i += 1;
        }
        Ok(m)
    }
}

/// Issues `w[p]` new tokens in each place `p`, with consecutive ids from `next`, place by place. Returns the tokens
/// and the next unused id, or `None` if the ids do not fit into `Id`.
fn issue(w: &[usize], next: Id) -> (r: Option<(Vec<Token>, Id)>) {
    let mut tokens: Vec<Token> = Vec::new();
    let mut next = next;
    let mut p: usize = 0;
    while p < w.len()
        decreases w.len() - p,
    {
        let n = w[p];
        let mut k: usize = 0;
        while k < n
            decreases n - k,
        {
            if next == Id::MAX {
                return None;
            }
            tokens.push(Token { id: next, place: p });
            next += 1;
            k += 1;
        }
        p += 1;
    }
    Some((tokens, next))
}

fn contains(v: &[Id], id: Id) -> (r: bool) {
    let mut i: usize = 0;
    while i < v.len()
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
pub proof fn lemma_marking_canonical(m1: &Marking, m2: &Marking)
    requires
        m1@ == m2@,
    ensures
        m1.tokens() == m2.tokens(),
{
}

} // verus!
