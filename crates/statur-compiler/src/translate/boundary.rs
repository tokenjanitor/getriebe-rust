//! Boundary events (TRANS-017, TRANS-019, TRANS-021): what the boundary events of a host add to its places and
//! transitions, and the transitions of the events themselves.
//!
//! A host is built in two steps. [`Builder::host`] creates the places of its boundary events: a timer place per timer
//! event, and an armed and a done place per non-interrupting event. The scheme of the host then adds the timer
//! requests and the armed tokens ([`Host::requests`], [`Host::armed`]) to the transition that starts a run, and builds
//! every transition that ends a run once per [`Settle`] of [`Host::settles`], so that it settles the host. The
//! transitions of the boundary events depend on what holds the host: [`Builder::task_boundaries`] builds them for a
//! task, whose run is its busy token (TRANS-017).
//!
//! Settling a host withdraws the timer places of its boundary events and takes away the armed or the done token of
//! each non-interrupting one by consuming it (TRANS-017), so a host with *k* non-interrupting boundary events has
//! 2^*k* variants of every transition that ends its run. The variant in which none has fired keeps the name of the
//! transition; the others add the ids of the events that have fired, in file order (`t.done.remind`). A message is
//! never withdrawn (TRANS-023), and a failure is no request.

use statur_core::net::Request;
use statur_store::deploy::InboxKind;

use super::{Builder, Layout, Scope};
use crate::graph::{Event, Node, duration_millis};

/// What sets a boundary event off.
#[derive(Clone, Copy)]
enum Trigger {
    /// A token of its own timer place, requested for the given milliseconds when the run of the host starts.
    Timer(usize, u64),
    /// A token of the message place of its name.
    Message(usize),
    /// An error without a code: at a task, the failure token of its effect (TRANS-021).
    CatchAll,
}

/// One boundary event of a host.
struct Boundary<'g> {
    node: &'g Node,
    trigger: Trigger,
    /// The armed and the done place of a non-interrupting event (TRANS-019).
    nonint: Option<(usize, usize)>,
    /// The places of its outgoing edges.
    outs: Vec<usize>,
}

/// The boundary events of one host, in file order, with their places.
pub(super) struct Host<'g> {
    events: Vec<Boundary<'g>>,
}

/// One way to settle a host: what the transition consumes besides its own inputs, what it withdraws, and the ids of
/// the non-interrupting events that have fired, which name the variant.
pub(super) struct Settle {
    pub fired: Vec<String>,
    pub pre: Vec<usize>,
    pub withdraw: Vec<usize>,
}

impl Settle {
    /// The parts of the name of the variant of a transition named by `parts`.
    pub fn name<'s>(&'s self, parts: &[&'s str]) -> Vec<&'s str> {
        let mut out = parts.to_vec();
        out.extend(self.fired.iter().map(String::as_str));
        out
    }
}

/// The places of a task that its boundary events touch (TRANS-009).
pub(super) struct Task {
    pub busy: usize,
    pub result: usize,
    pub failure: usize,
}

impl Host<'_> {
    /// The timer requests of the start of a run, one per timer event.
    pub fn requests(&self) -> Vec<Request> {
        self.events
            .iter()
            .filter_map(|e| match e.trigger {
                Trigger::Timer(place, duration) => Some(Request::Timer { place, duration }),
                _ => None,
            })
            .collect()
    }

    /// The armed places, which the start of a run fills (TRANS-019).
    pub fn armed(&self) -> Vec<usize> {
        self.events
            .iter()
            .filter_map(|e| e.nonint.map(|(armed, _)| armed))
            .collect()
    }

    /// The timer places of the events.
    fn timers(&self) -> Vec<usize> {
        self.events
            .iter()
            .filter_map(|e| match e.trigger {
                Trigger::Timer(place, _) => Some(place),
                _ => None,
            })
            .collect()
    }

    /// The variants of a transition that ends a run of the host and consumes the places of `consumed` already: each
    /// withdraws every timer place except those of `consumed`, and consumes, for every non-interrupting event, its
    /// armed token if it has not fired and its done token if it has.
    pub fn settles(&self, consumed: &[usize]) -> Vec<Settle> {
        let withdraw: Vec<usize> = self
            .timers()
            .into_iter()
            .filter(|p| !consumed.contains(p))
            .collect();
        let nonint: Vec<(&Node, usize, usize)> = self
            .events
            .iter()
            .filter_map(|e| e.nonint.map(|(armed, done)| (e.node, armed, done)))
            .collect();
        (0..1usize << nonint.len())
            .map(|mask| {
                let mut s = Settle {
                    fired: Vec::new(),
                    pre: Vec::new(),
                    withdraw: withdraw.clone(),
                };
                for (j, &(node, armed, done)) in nonint.iter().enumerate() {
                    if mask & (1 << j) == 0 {
                        s.pre.push(armed);
                    } else {
                        s.pre.push(done);
                        s.fired.push(node.id.clone());
                    }
                }
                s
            })
            .collect()
    }
}

impl<'a> Builder<'a> {
    /// The boundary events `attached` (indices of block nodes, whose outgoing edges `layout` has) of a host, with their
    /// places: `b.timer` for a timer event, the message place of its name for a message event, and `b.armed` and
    /// `b.done` for a non-interrupting event. The checks admit only triggers that the host supports.
    pub(super) fn host<'g>(
        &mut self,
        sc: &Scope,
        nodes: &'g [Node],
        layout: &Layout,
        attached: &[usize],
    ) -> Host<'g> {
        let mut events = Vec::new();
        for &j in attached {
            let node = &nodes[j];
            let trigger = match &node.event {
                Some(Event::Timer(d)) => {
                    let ms = duration_millis(d).expect("durations pass the checks");
                    let place = self.node_place(sc, node, "timer", Some(InboxKind::Timer));
                    Trigger::Timer(place, ms)
                }
                Some(Event::Message(_)) => Trigger::Message(self.message(sc, node)),
                Some(Event::Error(None)) => Trigger::CatchAll,
                _ => unreachable!("the checks admit timer, message and catch-all events at tasks"),
            };
            let nonint = node.attr("nonint").is_some().then(|| {
                let armed = self.node_place(sc, node, "armed", None);
                let done = self.node_place(sc, node, "done", None);
                (armed, done)
            });
            events.push(Boundary {
                node,
                trigger,
                nonint,
                outs: layout.outs[j].iter().map(|&(p, _)| p).collect(),
            });
        }
        Host { events }
    }

    /// The transitions of the boundary events of task `task` (TRANS-017). An interrupting event consumes the busy token
    /// and its trigger, withdraws the result and the failure place (FIRE-012 closes the open effect entry), settles the
    /// task and produces a token on its outgoing edges. A non-interrupting event consumes the busy token, its armed
    /// token and its trigger, and produces the busy token again, its done token and a token on its outgoing edges.
    pub(super) fn task_boundaries(&mut self, sc: &Scope, host: &Host, task: &Task) {
        for e in &host.events {
            let (trigger, own_timer) = match e.trigger {
                Trigger::Timer(place, _) => (place, Some(place)),
                Trigger::Message(place) => (place, None),
                Trigger::CatchAll => (task.failure, None),
            };
            if let Some((armed, done)) = e.nonint {
                let mut post = vec![task.busy, done];
                post.extend(&e.outs);
                self.transition(sc, e.node, &[], vec![task.busy, armed, trigger], post);
                continue;
            }
            // The failure place is consumed by a catch-all and needs no withdraw.
            let taken: Vec<usize> = [task.result, task.failure]
                .into_iter()
                .filter(|&p| p != trigger)
                .collect();
            let consumed: Vec<usize> = own_timer.into_iter().collect();
            for s in host.settles(&consumed) {
                let mut pre = vec![task.busy, trigger];
                pre.extend(&s.pre);
                let mut withdraw = taken.clone();
                withdraw.extend(&s.withdraw);
                let t = self.transition(sc, e.node, &s.name(&[]), pre, e.outs.clone());
                t.withdraw = withdraw;
            }
        }
    }
}
