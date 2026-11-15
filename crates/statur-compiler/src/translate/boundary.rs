//! Boundary events (TRANS-017 to TRANS-019, TRANS-021): what the boundary events of a host add to its places and
//! transitions, and the transitions of the events themselves.
//!
//! A host is built in two steps. [`Builder::host`] creates the places of its boundary events: a timer place per timer
//! event, and an armed and a done place per non-interrupting event. The scheme of the host then adds the timer
//! requests and the armed tokens ([`Host::requests`], [`Host::armed`]) to the transition that starts a run, and builds
//! every transition that ends a run once per [`Settle`] of [`Host::settles`], so that it settles the host. The
//! transitions of the boundary events depend on what holds the host: [`Builder::task_boundaries`] builds them for a
//! task, whose run is its busy token (TRANS-017), and [`Builder::scope_boundaries`] for a sub-process or call activity,
//! whose run is the token in its active place (TRANS-018). The error catchers of a sub-process or call activity have
//! no transition of their own: the error ends and failures inside are their triggers (`scope`).
//!
//! Settling a task withdraws the timer places of its boundary events and takes away the armed or the done token of
//! each non-interrupting one by consuming it (TRANS-017), so a task with *k* non-interrupting boundary events has
//! 2^*k* variants of every transition that ends its run. A sub-process or call activity resets those places instead
//! (TRANS-018) and needs no variants. The variant in which none has fired keeps the name of the
//! transition; the others add the ids of the events that have fired, in file order (`t.done.remind`). A message is
//! never withdrawn (TRANS-023), and a failure is no request.

use statur_core::net::Request;
use statur_store::deploy::InboxKind;

use super::{Builder, Layout, Scope};
use crate::graph::{Event, Node, duration_millis};

/// What sets a boundary event off.
#[derive(Clone)]
enum Trigger {
    /// A token of its own timer place, requested for the given milliseconds when the run of the host starts.
    Timer(usize, u64),
    /// A token of the message place of its name.
    Message(usize),
    /// An error without a code: at a task, the failure token of its effect (TRANS-021); at a sub-process or call
    /// activity, also every error thrown inside that no nearer catcher takes (TRANS-006).
    CatchAll,
    /// An error with a code, thrown by an error end inside a sub-process or call activity (TRANS-006).
    Code(String),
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
    /// Whether the host has no boundary events.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Whether the host has a catch-all.
    pub fn has_catch_all(&self) -> bool {
        self.events
            .iter()
            .any(|e| matches!(e.trigger, Trigger::CatchAll))
    }

    /// The outgoing edges of the catch-all, if there is one.
    pub fn catch_all(&self) -> Option<Vec<usize>> {
        self.events
            .iter()
            .find(|e| matches!(e.trigger, Trigger::CatchAll))
            .map(|e| e.outs.clone())
    }

    /// The error catchers with a code, with their outgoing edges.
    pub fn codes(&self) -> Vec<(String, Vec<usize>)> {
        self.events
            .iter()
            .filter_map(|e| match &e.trigger {
                Trigger::Code(c) => Some((c.clone(), e.outs.clone())),
                _ => None,
            })
            .collect()
    }

    /// The places that settling a sub-process or call activity resets (TRANS-018): the timer places, and the armed
    /// and done places of the non-interrupting events.
    pub fn settle_places(&self) -> Vec<usize> {
        let mut out = self.timers();
        for e in &self.events {
            out.extend(e.nonint.iter().flat_map(|&(armed, done)| [armed, done]));
        }
        out
    }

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

    /// The variants of a transition that ends a run of the host: each withdraws every timer place, and consumes, for
    /// every non-interrupting event, its armed token if it has not fired and its done token if it has.
    pub fn settles(&self) -> Vec<Settle> {
        let withdraw = self.timers();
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
                Some(Event::Error(Some(c))) => Trigger::Code(c.clone()),
                _ => unreachable!("a boundary event has a timer, a message or an error"),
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
            let trigger = match e.trigger {
                Trigger::Timer(place, _) | Trigger::Message(place) => place,
                Trigger::CatchAll => task.failure,
                Trigger::Code(_) => {
                    unreachable!("the checks reject an error with a code at a task")
                }
            };
            if let Some((armed, done)) = e.nonint {
                let mut post = vec![task.busy, done];
                post.extend(&e.outs);
                self.transition(sc, e.node, &[], vec![task.busy, armed, trigger], post);
                continue;
            }
            // A reset place may also be consumed (NET-010): the timer or failure token of the trigger.
            for s in host.settles() {
                let mut pre = vec![task.busy, trigger];
                pre.extend(&s.pre);
                let mut withdraw = vec![task.result, task.failure];
                withdraw.extend(&s.withdraw);
                let t = self.transition(sc, e.node, &s.name(&[]), pre, e.outs.clone());
                t.withdraw = withdraw;
            }
        }
    }

    /// The transitions of the timer and message events of sub-process or call activity `host`, whose scope has the
    /// active place `active` and the place set `set` (TRANS-018). An interrupting event consumes the active token and
    /// its trigger, cancels the scope (resets `set`), settles the host and produces a token on its outgoing edges. A
    /// non-interrupting event consumes the active token, its armed token and its trigger, and produces the active token
    /// again, its done token and a token on its outgoing edges.
    pub(super) fn scope_boundaries(
        &mut self,
        sc: &Scope,
        host: &Host,
        active: usize,
        set: &[usize],
    ) {
        let settle = host.settle_places();
        for e in &host.events {
            let trigger = match e.trigger {
                Trigger::Timer(place, _) | Trigger::Message(place) => place,
                Trigger::CatchAll | Trigger::Code(_) => continue,
            };
            if let Some((armed, done)) = e.nonint {
                let mut post = vec![active, done];
                post.extend(&e.outs);
                self.transition(sc, e.node, &[], vec![active, armed, trigger], post);
                continue;
            }
            // The active place and the place of the trigger are reset places that the event also consumes (NET-010).
            let mut withdraw = set.to_vec();
            withdraw.extend(&settle);
            let t = self.transition(sc, e.node, &[], vec![active, trigger], e.outs.clone());
            t.withdraw = withdraw;
        }
    }
}
