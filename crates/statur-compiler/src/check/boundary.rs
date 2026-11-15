//! The checks of boundary events (LANG-013) and of the error catchers at one host (LANG-015): the host is a task, a
//! sub-process or a call activity of the same block (`E-BOUNDARY-HOST`), the trigger fits the host and the event
//! (`E-ATTR`), and no two catchers of the host catch the same (`E-ERROR-AMBIGUOUS`). Boundary events at sub-processes
//! and call activities are not translated yet (`E-NOT-YET`). Parallel branches into a host (`E-HOST-PARALLEL`,
//! LANG-012) are checked with the other branches, and an edge into a boundary event with the other edges
//! (`E-FLOW-START-END`).

use std::collections::{HashMap, HashSet};

use super::Checker;
use crate::diag::Code;
use crate::graph::{Block, Event, Kind, Node, Process};

/// Whether a node can hold a boundary event as a task (TRANS-017): a task with a handler.
fn task_host(n: &Node) -> bool {
    n.kind.is_handler_task()
        && !(n.kind == Kind::Send && matches!(n.event, Some(Event::Message(_))))
}

impl Checker<'_> {
    /// The boundary events of block `b`; `owner_of` holds every node of the process, so that a host in another block
    /// is told apart from an unknown one, which `node` reports.
    pub(super) fn boundaries(&mut self, p: &Process, b: &Block, owner_of: &HashMap<&str, usize>) {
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
            if scope {
                self.not_yet(
                    p,
                    n.line,
                    "The boundary event at a sub-process or call activity",
                );
            }
            let Some(Event::Error(code)) = &n.event else {
                continue;
            };
            match code {
                Some(c) if !scope => {
                    let message = format!(
                        "Boundary event `{}` catches the error `{c}` at task `{h}`, which raises no error with a code.",
                        n.id
                    );
                    let hint = "At a task, write `boundary <id> error on <task>` without a code: it catches the \
                                failure of the task.";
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
}
