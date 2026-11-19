//! The nets of the cross-check: a plain description of places and transitions that both checkers read, the second
//! checker directly and the explorer through a deployed process built from it.

use crate::common::Model;
use getriebe_check::Process;

/// What a place is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceKind {
    /// An ordinary place with its capacity (EXEC-010).
    Plain { capacity: usize },
    /// An inbox place that one request answers into: the result or failure of an effect, or a timer (NET-006).
    Answer,
    /// A message place for the message of this name (EXEC-006).
    Message(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub kind: PlaceKind,
    /// Its tokens in the initial marking.
    pub initial: usize,
}

/// A request of a transition (NET-007).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Effect { result: usize, failure: usize },
    Timer { place: usize },
}

impl Request {
    /// The inbox places the request answers into.
    pub fn places(self) -> Vec<usize> {
        match self {
            Request::Effect { result, failure } => vec![result, failure],
            Request::Timer { place } => vec![place],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    /// The places it takes a token from; a place listed twice has weight 2.
    pub pre: Vec<usize>,
    /// The places it puts a token into; ordinary places only.
    pub post: Vec<usize>,
    pub requests: Vec<Request>,
    /// The places its firing empties (NET-010).
    pub reset: Vec<usize>,
}

/// A net without data: no variables, no guards, no data functions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Net {
    pub places: Vec<Place>,
    pub transitions: Vec<Transition>,
}

impl Net {
    pub fn place(&mut self, kind: PlaceKind, initial: usize) -> usize {
        self.places.push(Place { kind, initial });
        self.places.len() - 1
    }

    pub fn plain(&mut self, initial: usize) -> usize {
        self.place(PlaceKind::Plain { capacity: 1 }, initial)
    }

    pub fn transition(&mut self, pre: Vec<usize>, post: Vec<usize>) -> usize {
        self.transitions.push(Transition {
            pre,
            post,
            requests: Vec::new(),
            reset: Vec::new(),
        });
        self.transitions.len() - 1
    }

    /// The weight of the arc from place `p` to transition `t`.
    pub fn weight(&self, t: usize, p: usize) -> usize {
        self.transitions[t].pre.iter().filter(|q| **q == p).count()
    }

    /// Whether some transition takes tokens from place `p`.
    pub fn consumed(&self, p: usize) -> bool {
        self.transitions.iter().any(|t| t.pre.contains(&p))
    }

    /// Whether place `p` is an inbox place (NET-006).
    pub fn is_inbox(&self, p: usize) -> bool {
        !matches!(self.places[p].kind, PlaceKind::Plain { .. })
    }

    pub fn is_message(&self, p: usize) -> bool {
        matches!(self.places[p].kind, PlaceKind::Message(_))
    }

    /// The capacity of an ordinary or answer place; a message place has none (EXEC-006).
    pub fn capacity(&self, p: usize) -> Option<usize> {
        match self.places[p].kind {
            PlaceKind::Plain { capacity } => Some(capacity),
            PlaceKind::Answer => Some(1),
            PlaceKind::Message(_) => None,
        }
    }

    /// The message place of the message `name`.
    pub fn message_place(&self, name: &str) -> Option<usize> {
        self.places
            .iter()
            .position(|p| matches!(&p.kind, PlaceKind::Message(m) if m == name))
    }

    /// The deployed process of the net, for the explorer.
    pub fn process(&self) -> Process {
        let mut m = Model::new();
        for (p, place) in self.places.iter().enumerate() {
            let name = format!("p{p}");
            let q = match &place.kind {
                PlaceKind::Plain { capacity } => {
                    let q = m.place(&name, place.initial);
                    if *capacity != 1 {
                        m.capacity(q, *capacity);
                    }
                    q
                }
                PlaceKind::Answer => m.inbox(&name),
                PlaceKind::Message(message) => m.message_place(&name, message, &[]),
            };
            assert_eq!(
                q, p,
                "the places of the model are numbered as those of the net"
            );
        }
        for (t, transition) in self.transitions.iter().enumerate() {
            let u = m.transition(&format!("t{t}"), &transition.pre, &transition.post);
            assert_eq!(u, t);
            for request in &transition.requests {
                match *request {
                    Request::Effect { result, failure } => m.effect(t, result, failure, &[]),
                    Request::Timer { place } => m.timer(t, place, 10),
                }
            }
            for &p in &transition.reset {
                m.withdraw(t, p);
            }
        }
        m.build()
    }
}
