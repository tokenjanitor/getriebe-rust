//! The checks of boundary events (LANG-013) and of error catchers (LANG-015): the host is a task, a sub-process or a
//! call activity of the same block (`E-BOUNDARY-HOST`), the trigger fits the host and the event (`E-ATTR`), no two
//! catchers of the host catch the same (`E-ERROR-AMBIGUOUS`), and every error end finds a catcher (`E-ERROR-NOCATCH`).
//! A non-interrupting boundary event stands at the top level of a process that no call activity calls (`E-NOT-YET`
//! elsewhere), its branch meets no other path of the process and its host lies on no cycle (`E-NONINT-BRANCH`).
//! Parallel branches into a host (`E-HOST-PARALLEL`, LANG-012) are checked with the other branches, and an edge into a
//! boundary event with the other edges (`E-FLOW-START-END`).

use std::collections::{HashMap, HashSet};

use super::Checker;
use super::partial_join::Edges;
use crate::diag::Code;
use crate::graph::{Block, Event, Kind, Node, Process};

/// Whether a node can hold a boundary event as a task (TRANS-017): a task with a handler.
fn task_host(n: &Node) -> bool {
    n.kind.is_handler_task()
        && !(n.kind == Kind::Send && matches!(n.event, Some(Event::Message(_))))
}

impl Checker<'_> {
    /// The boundary events of block `b`; `owner_of` holds every node of the process, so that a host in another block
    /// is told apart from an unknown one, which `node` reports. `nested` says that `b` is the block of a sub-process
    /// or event sub-process, or the top level of a process that a call activity calls.
    pub(super) fn boundaries(
        &mut self,
        p: &Process,
        b: &Block,
        owner_of: &HashMap<&str, usize>,
        nested: bool,
    ) {
        let edges = b
            .nodes
            .iter()
            .any(|n| n.attr("nonint").is_some())
            .then(|| Edges::of(b));
        let mut local: HashMap<&str, &Node> = HashMap::new();
        for n in &b.nodes {
            local.entry(n.id.as_str()).or_insert(n);
        }
        // The catchers of each host: its error codes and whether it has a catch-all.
        let mut codes: HashSet<(&str, &str)> = HashSet::new();
        let mut catch_all: HashSet<&str> = HashSet::new();
        for n in b.nodes.iter().filter(|n| n.kind == Kind::Boundary) {
            let message_event = matches!(n.event, Some(Event::Message(_)));
            if n.attr("out").is_some() && !message_event {
                let message = format!(
                    "`out` belongs to a boundary event with a message, not to `{}`.",
                    n.id
                );
                self.report(p, n.line, Code::Attr, message, "Remove the attribute.");
            }
            if matches!(n.event, Some(Event::Error(_))) && n.attr("nonint").is_some() {
                let message = format!(
                    "Error boundary event `{}` cannot be non-interrupting.",
                    n.id
                );
                let hint = "An error always interrupts its host; remove `nonint`.";
                self.report(p, n.line, Code::Attr, message, hint);
            }
            let Some(h) = n.host.as_deref() else { continue };
            if !owner_of.contains_key(h) {
                continue;
            }
            let Some(host) = local.get(h) else {
                let message = format!(
                    "Boundary event `{}` is attached to `{h}`, which lies in another block.",
                    n.id
                );
                let hint = "Put the boundary event in the block of its host.";
                self.report(p, n.line, Code::BoundaryHost, message, hint);
                continue;
            };
            let scope = matches!(host.kind, Kind::Subprocess | Kind::Call);
            if !(task_host(host) || scope) || host.attr("multi").is_some() {
                let what = if host.attr("multi").is_some() {
                    "a multi-instance node".to_string()
                } else {
                    format!("a `{}` node", host.kind.keyword())
                };
                let message = format!("Boundary event `{}` is attached to `{h}`, {what}.", n.id);
                let hint = "Attach boundary events to a task with a handler, a sub-process or a call activity, \
                            none with `multi`.";
                self.report(p, n.line, Code::BoundaryHost, message, hint);
                continue;
            }
            let nonint = n.attr("nonint").is_some()
                && matches!(n.event, Some(Event::Timer(_) | Event::Message(_)));
            if nonint && nested {
                self.not_yet(
                    p,
                    n.line,
                    "A non-interrupting boundary event in a sub-process, an event sub-process or a called process",
                );
            } else if nonint && let Some(edges) = &edges {
                self.nonint_branch(p, b, edges, n);
            }
            let Some(Event::Error(code)) = &n.event else {
                continue;
            };
            match code {
                Some(c) if host.kind != Kind::Subprocess => {
                    let what = if host.kind == Kind::Call {
                        "call activity"
                    } else {
                        "task"
                    };
                    let message = format!(
                        "Boundary event `{}` catches the error `{c}` at {what} `{h}`, which raises no error with a \
                         code.",
                        n.id
                    );
                    let hint = "Write `boundary <id> error on <host>` without a code: it catches the failure of a \
                                task, also of one in a called process. An error does not leave the process that \
                                throws it.";
                    self.report(p, n.line, Code::Attr, message, hint);
                }
                Some(c) if !codes.insert((h, c.as_str())) => {
                    let message = format!("`{h}` has two boundary events for the error `{c}`.");
                    let hint = "Keep one catcher per code and host.";
                    self.report(p, n.line, Code::ErrorAmbiguous, message, hint);
                }
                None if !catch_all.insert(h) => {
                    let message = format!("`{h}` has two boundary events for every error.");
                    let hint = "Keep one boundary event `error` without a code per host.";
                    self.report(p, n.line, Code::ErrorAmbiguous, message, hint);
                }
                _ => {}
            }
        }
    }

    /// LANG-015: every error end node of block `b` finds a catcher by the walk of TRANS-006, inside the process that
    /// throws it. `hosts` holds the sub-processes around `b`, innermost last, each with the block it lies in, where its
    /// boundary events are. The walk stops at the top level of the process: every process of a bundle is also
    /// translated on its own, where no call activity is around it, so an error that leaves its process would have no
    /// catcher there. Event sub-processes are not translated yet (`E-NOT-YET`); their blocks are left out.
    pub(super) fn error_ends<'b>(
        &mut self,
        p: &Process,
        b: &'b Block,
        hosts: &mut Vec<(&'b Node, &'b Block)>,
    ) {
        for n in &b.nodes {
            if let Some(inner) = &n.block
                && n.kind == Kind::Subprocess
            {
                hosts.push((n, b));
                self.error_ends(p, inner, hosts);
                hosts.pop();
            }
            let (Kind::End, Some(Event::Error(code))) = (n.kind, &n.event) else {
                continue;
            };
            let caught = hosts.iter().rev().any(|&(host, block)| {
                block.nodes.iter().any(|m| {
                    m.kind == Kind::Boundary
                        && m.host.as_deref() == Some(host.id.as_str())
                        && matches!(&m.event, Some(Event::Error(c)) if c.is_none() || c == code)
                })
            });
            if !caught {
                let thrown = match code {
                    Some(c) => format!("the error `{c}`"),
                    None => "an error".to_string(),
                };
                let message = format!(
                    "Error end `{}` throws {thrown}, but no enclosing sub-process catches it.",
                    n.id
                );
                let hint = "Attach `boundary <id> error \"<code>\" on <sub-process>` (or `error` without a code) to a \
                            sub-process around the end node. An error does not leave the process that throws it, \
                            since every process of a deployment can also run on its own.";
                self.report(p, n.line, Code::ErrorNocatch, message, hint);
            }
        }
    }

    /// LANG-013: the branch of the non-interrupting boundary event `n` at the top level of a process, the nodes that its
    /// outgoing edges lead to, meets no node that the start node reaches other than through the event, and its host lies
    /// on no cycle and has no `loop`, so that the branch carries one token at most and nothing waits for it.
    fn nonint_branch(&mut self, p: &Process, b: &Block, edges: &Edges, n: &Node) {
        let index = |id: &str| b.nodes.iter().position(|m| m.id == id);
        let (Some(event), Some(host)) = (index(&n.id), n.host.as_deref().and_then(index)) else {
            return;
        };
        // The nodes reached from `from`, along every edge and every boundary event except `event`.
        let reach = |from: Vec<usize>| {
            let mut seen = vec![false; b.nodes.len()];
            let mut stack = from;
            while let Some(j) = stack.pop() {
                if std::mem::replace(&mut seen[j], true) {
                    continue;
                }
                stack.extend(
                    std::iter::once(j)
                        .chain(edges.attached[j].iter().copied().filter(|&k| k != event))
                        .flat_map(|k| edges.succ[k].iter().copied()),
                );
            }
            seen
        };
        let starts: Vec<usize> = (0..b.nodes.len())
            .filter(|&j| b.nodes[j].kind == Kind::Start)
            .collect();
        let main = reach(starts);
        let branch = reach(edges.succ[event].clone());
        if let Some(j) = (0..b.nodes.len()).find(|&j| main[j] && branch[j]) {
            let message = format!(
                "The branch of non-interrupting boundary event `{}` reaches `{}`, which the process reaches without \
                 the event too.",
                n.id, b.nodes[j].id
            );
            let hint = "The branch of a non-interrupting boundary event may never start: let it end at end nodes of \
                        its own, without joining or merging with the rest of the process.";
            self.report(p, n.line, Code::NonintBranch, message, hint);
            return;
        }
        // A branch that leads back to the host is reported above.
        let h = &b.nodes[host];
        if edges.on_cycle(host) || h.attr("loop").is_some() {
            let message = format!(
                "`{}` has the non-interrupting boundary event `{}` and lies on a cycle.",
                h.id, n.id
            );
            let hint = "A host that runs again could start the branch of the event while it still runs; take the \
                        host out of the cycle, or make the event interrupting.";
            self.report(p, n.line, Code::NonintBranch, message, hint);
        }
    }
}
