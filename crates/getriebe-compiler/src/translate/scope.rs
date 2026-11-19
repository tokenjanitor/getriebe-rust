//! Scopes (TRANS-005): their place sets, their active places, and the transitions that cancel them: interrupting
//! boundary events at sub-processes and call activities (TRANS-018), terminate end nodes (TRANS-020), error end nodes
//! (TRANS-006) and failures that a catch-all further out catches (TRANS-021).
//!
//! The builder keeps a stack of the scopes being translated, the process itself at the bottom ([`Frame`]). A scope is
//! opened before the first place of its block is made and closed after the last; its place set is every place made
//! in between, except the message places (TRANS-023). The places of the edges into and out of the block and those of
//! the boundary events of its node are made before it opens, in the block around it, and so lie outside. The places of
//! nested scopes, of inlined calls and of copies of multi-instance nodes are made while it is open, and so lie inside.
//! The active place of a scope, which exists when its node has boundary events, is its first place.
//!
//! A transition that resets a scope is made while the scope is still open (a terminate or error end inside it, the
//! failure of a task inside it), before its place set is known; the scope keeps it and adds the place set to its
//! resets when it closes. The transitions of the boundary events of the node are made after the scope has closed.
//!
//! Settling the node of a scope (TRANS-018) resets the timer places of its boundary events and the armed and done
//! places of its non-interrupting ones, so a scope needs no variants of its ends.

use getriebe_store::deploy::InboxKind;

use super::boundary::Host;
use super::{Builder, Input, Scope};
use crate::graph::{Event, Node};

/// A scope being translated.
pub(super) struct Frame {
    /// The index of its first place.
    start: usize,
    /// The transitions that reset its place set, which it completes when it closes.
    pending: Vec<usize>,
    /// What its node has from its boundary events; none for a node without them and for the process.
    node: Option<NodeOf>,
    /// The places that an end of the scope produces into: the outgoing edges of a sub-process or call activity (for
    /// a call, behind its return, so that a terminate copies no `out` variables); none for the process.
    ends: Option<Vec<usize>>,
    /// Whether the end nodes of the block end the scope, as at a sub-process; at a call activity its return does.
    end_nodes: bool,
    /// Whether the scope is a process, the process translated or a called one: the walk of an error stops there.
    process: bool,
}

/// The parts of the node of a scope with boundary events.
struct NodeOf {
    active: usize,
    /// The places that settling the node resets.
    settle: Vec<usize>,
    /// The outgoing edges of its catch-all, if it has one.
    catch_all: Option<Vec<usize>>,
    /// The outgoing edges of its error catchers with a code.
    codes: Vec<(String, Vec<usize>)>,
}

/// The kind of scope to open.
pub(super) enum ScopeKind {
    /// The process: no node, nothing behind it.
    Process,
    /// The block of a sub-process, which goes on to `ends`.
    Subprocess { ends: Vec<usize> },
    /// The called process of a call activity, which goes on to `ends` behind its return.
    Call { ends: Vec<usize> },
}

impl<'a> Builder<'a> {
    /// Opens a scope of `kind` for a node of scope `sc` with its boundary events (none for the process), and makes its
    /// active place `<node>.active` if the node has boundary events. Returns the active place.
    pub(super) fn open(
        &mut self,
        sc: &Scope,
        host: Option<(&Node, &Host)>,
        kind: ScopeKind,
    ) -> Option<usize> {
        let process = !matches!(kind, ScopeKind::Subprocess { .. });
        let (ends, end_nodes) = match kind {
            ScopeKind::Process => (None, false),
            ScopeKind::Subprocess { ends } => (Some(ends), true),
            ScopeKind::Call { ends } => (Some(ends), false),
        };
        self.frames.push(Frame {
            start: self.places.len(),
            pending: Vec::new(),
            node: None,
            ends,
            end_nodes,
            process,
        });
        let (n, host) = host.filter(|(_, h)| !h.is_empty())?;
        let active = self.node_place(sc, n, "active", None);
        let frame = self.frames.last_mut().expect("just pushed");
        frame.node = Some(NodeOf {
            active,
            settle: host.settle_places(),
            catch_all: host.catch_all(),
            codes: host.codes(),
        });
        Some(active)
    }

    /// Closes the innermost scope and returns its place set: every place made since it opened but the message places.
    /// The transitions that reset it get the place set added to their resets.
    pub(super) fn close(&mut self) -> Vec<usize> {
        let frame = self.frames.pop().expect("a scope is open");
        let set: Vec<usize> = (frame.start..self.places.len())
            .filter(|&p| !matches!(self.places[p].inbox, Some(InboxKind::Message { .. })))
            .collect();
        for t in frame.pending {
            self.transitions[t].withdraw.extend(&set);
        }
        set
    }

    /// What an ordinary end of the innermost scope consumes and resets besides its input: the active token, and the
    /// places that settle its node (TRANS-018). Nothing for a scope whose node has no boundary events.
    pub(super) fn ordinary_end(&self) -> (Vec<usize>, Vec<usize>) {
        match self.frames.last().and_then(|f| f.node.as_ref()) {
            Some(node) => (vec![node.active], node.settle.clone()),
            None => (Vec::new(), Vec::new()),
        }
    }

    /// The transitions of end node `n` of the innermost scope, one per input: an ordinary end produces on `exit`
    /// (TRANS-008, TRANS-015, TRANS-016) and, where the end nodes end a scope with boundary events, consumes its active
    /// token and settles its node (TRANS-018); a terminate end cancels the scope (TRANS-020); an error end cancels the
    /// scope of its catcher (TRANS-006).
    pub(super) fn end(&mut self, sc: &Scope, n: &Node, ins: &[Input], exit: &[usize]) {
        let many = ins.len() > 1;
        for input in ins {
            let from = if many { input.from.as_str() } else { "" };
            match &n.event {
                Some(Event::Terminate) => self.terminate(sc, n, input.place, from),
                Some(Event::Error(Some(code))) => self.throw(sc, n, input.place, from, code),
                _ => {
                    let frame = self.frames.last().expect("a scope is open");
                    let (pre, withdraw) = if frame.end_nodes {
                        self.ordinary_end()
                    } else {
                        (Vec::new(), Vec::new())
                    };
                    let mut all = vec![input.place];
                    all.extend(pre);
                    let t = self.transition(sc, n, &[from], all, exit.to_vec());
                    t.withdraw = withdraw;
                }
            }
        }
    }

    /// TRANS-020: a terminate end node with input `place` cancels the innermost scope and produces what the end of the
    /// scope produces, after it has settled its node; at the top level of a process it resets every place but the
    /// message places and produces nothing.
    fn terminate(&mut self, sc: &Scope, n: &Node, place: usize, from: &str) {
        let index = self.transitions.len();
        let frame = self.frames.last().expect("a scope is open");
        let post = frame.ends.clone().unwrap_or_default();
        let settle = frame
            .node
            .as_ref()
            .map(|node| node.settle.clone())
            .unwrap_or_default();
        let t = self.transition(sc, n, &[from], vec![place], post);
        t.withdraw = settle;
        self.frames
            .last_mut()
            .expect("a scope is open")
            .pending
            .push(index);
    }

    /// The innermost scope, from the inside out, whose node has a catcher that `catches` picks, with the outgoing
    /// edges of that catcher.
    fn catcher(
        &self,
        catches: impl Fn(&NodeOf) -> Option<Vec<usize>>,
    ) -> Option<(usize, Vec<usize>)> {
        self.frames.iter().enumerate().rev().find_map(|(k, f)| {
            let node = f.node.as_ref()?;
            catches(node).map(|outs| (k, outs))
        })
    }

    /// A transition named after `n` and `parts` that consumes `place` and the active token of the scope `k`, cancels
    /// it, settles its node and produces on `outs`: the trigger of a catcher at the node of that scope (TRANS-018).
    fn cancel(
        &mut self,
        sc: &Scope,
        n: &Node,
        parts: &[&str],
        place: usize,
        k: usize,
        outs: Vec<usize>,
    ) {
        let index = self.transitions.len();
        let node = self.frames[k]
            .node
            .as_ref()
            .expect("the scope has a catcher");
        let (active, settle) = (node.active, node.settle.clone());
        let t = self.transition(sc, n, parts, vec![place, active], outs);
        t.withdraw = settle;
        self.frames[k].pending.push(index);
    }

    /// TRANS-006: an error end node with input `place` throws `code` to its catcher: at the first scope from the inside
    /// out whose node has a boundary event with that code, or else a catch-all. The walk stays inside the process
    /// that throws: it ends at the scope of the process, whose node, a call activity, lies in another process.
    fn throw(&mut self, sc: &Scope, n: &Node, place: usize, from: &str, code: &str) {
        let inner = self
            .frames
            .iter()
            .rposition(|f| f.process)
            .expect("the process is a scope");
        let (k, outs) = (inner + 1..self.frames.len())
            .rev()
            .find_map(|k| {
                let node = self.frames[k].node.as_ref()?;
                let exact = node.codes.iter().find(|(c, _)| c == code);
                let outs = exact
                    .map(|(_, outs)| outs.clone())
                    .or(node.catch_all.clone())?;
                Some((k, outs))
            })
            .expect("the checks find a catcher for every error end (LANG-015)");
        self.cancel(sc, n, &[from], place, k, outs);
    }

    /// TRANS-021: the failure of task `n`, with its failure place, for a task without a catch-all of its own. The
    /// nearest catch-all of an enclosing scope catches it, with one transition `<n>.caught`; without one, the failure
    /// token stays (TRANS-010).
    pub(super) fn failure(&mut self, sc: &Scope, n: &Node, failure: usize) {
        if let Some((k, outs)) = self.catcher(|node| node.catch_all.clone()) {
            self.cancel(sc, n, &["caught"], failure, k, outs);
        }
    }
}
