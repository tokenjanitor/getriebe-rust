//! The checks of messages between instances: the correlation variable (LANG-016), the nodes that send a message to
//! another instance (LANG-017) and the message start (LANG-018). The checks of a sending node read the whole bundle,
//! since the receiving process is one of it.
//!
//! The names a process receives are those of its catch nodes, receive tasks, message boundary events and message
//! starts of event sub-processes, its own message start, and the names that the processes it calls receive, under the
//! id of the call node (TRANS-016); so are the variables those write. Inside a call the message start of the called
//! process is ignored (TRANS-024). The names a process sends are those of the receiver, also in a called process.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::{Checker, blocks_of, declared, nodes_of};
use crate::diag::Code;
use crate::graph::{DataDecl, Event, Kind, Node, Process, Type};

/// The ways a process receives one message name: the nodes that take it, and the variables of the instance (named as
/// the instance holds them) that a message of the name writes, with their types.
#[derive(Default)]
struct Receiver<'a> {
    nodes: Vec<&'a Node>,
    writes: BTreeMap<String, &'a Type>,
    /// Whether a called process receives the name.
    called: bool,
}

/// Whether `n` sends a message to another instance (LANG-017).
fn sends(n: &Node) -> bool {
    matches!(n.kind, Kind::Throw | Kind::End | Kind::Send)
        && matches!(n.event, Some(Event::Message(_)))
}

/// The correlation variable of `p`, the first one if it declares several.
fn correlation(p: &Process) -> Option<&DataDecl> {
    p.data.iter().find(|d| d.correlation)
}

/// Whether `ty` is a type a key can have (LANG-016).
fn key_type(ty: &Type) -> bool {
    matches!(ty, Type::Text | Type::Int(_))
}

impl<'a> Checker<'a> {
    /// The names that process `p` receives, with the ways it receives them, named under `prefix` (empty for the
    /// process itself, `<call>.` and so on for a called one). `seen` holds the processes on the current path of calls,
    /// so that a cycle (`E-CALL-CYCLE`) ends the walk.
    fn receivers(
        &self,
        p: &'a Process,
        prefix: &str,
        seen: &mut HashSet<&'a str>,
        out: &mut HashMap<String, Receiver<'a>>,
    ) {
        if !seen.insert(&p.id) {
            return;
        }
        let mut add = |name: &str, n: &'a Node| {
            let r = out.entry(format!("{prefix}{name}")).or_default();
            r.nodes.push(n);
            r.called |= !prefix.is_empty();
            for v in n.words("out") {
                if let Some(d) = declared(p, v) {
                    r.writes.insert(format!("{prefix}{v}"), &d.ty);
                }
            }
        };
        for (b, owner) in blocks_of(&p.body) {
            let in_event_sub = owner.is_some_and(|o| o.kind == Kind::EventSubprocess);
            for n in &b.nodes {
                let Some(Event::Message(name)) = &n.event else {
                    continue;
                };
                let receives = match n.kind {
                    Kind::Catch | Kind::Receive | Kind::Boundary => true,
                    // The message start of the process counts only for the process itself (TRANS-024).
                    Kind::Start => in_event_sub || (owner.is_none() && prefix.is_empty()),
                    _ => false,
                };
                if receives {
                    add(name, n);
                }
            }
        }
        for n in nodes_of(&p.body) {
            if let (Kind::Call, [target]) = (n.kind, n.words("process"))
                && let Some(&q) = self.by_id.get(target.as_str())
            {
                self.receivers(q, &format!("{prefix}{}.", n.id), seen, out);
            }
        }
        seen.remove(p.id.as_str());
    }

    /// LANG-016 and LANG-018 within one process: the correlation variable, the variables that `out` lists write, the
    /// message start and the key of every sending node.
    pub(super) fn correlation(&mut self, p: &'a Process) {
        let declared_corr: Vec<&DataDecl> = p.data.iter().filter(|d| d.correlation).collect();
        for d in &declared_corr {
            if !key_type(&d.ty) || d.control {
                let message = format!(
                    "Correlation variable `{}` is {}{}, but a key is text or int.",
                    d.name,
                    d.ty,
                    if d.control { " control" } else { "" }
                );
                self.report(
                    p,
                    d.line,
                    Code::CorrType,
                    message,
                    "Declare the key as `text` or `int`, without `control`.",
                );
            }
        }
        for d in declared_corr.iter().skip(1) {
            let message = format!(
                "`{}` is a second correlation variable of process `{}`, after `{}`.",
                d.name, p.id, declared_corr[0].name
            );
            self.report(
                p,
                d.line,
                Code::CorrMany,
                message,
                "A process has one correlation variable; remove `correlation` from the others.",
            );
        }
        for n in nodes_of(&p.body) {
            for v in n.words("out") {
                if declared_corr.iter().any(|d| d.name == *v) {
                    let message = format!(
                        "`{}` writes the correlation variable `{v}` with `out=`.",
                        n.id
                    );
                    let hint = "The key is set when the instance is created and never written after; read it, or \
                                write another variable.";
                    self.report(p, n.line, Code::CorrWrite, message, hint);
                }
            }
            if sends(n)
                && let [key] = n.words("key")
                && let Some(d) = declared(p, key)
                && !key_type(&d.ty)
            {
                let message = format!(
                    "The key `{key}` of `{}` is {}, but a key is text or int.",
                    n.id, d.ty
                );
                self.report(
                    p,
                    n.line,
                    Code::MsgKey,
                    message,
                    "Name a variable of type `text` or `int` as `key`.",
                );
            }
        }
        let Some(start) = p
            .body
            .nodes
            .iter()
            .find(|n| n.kind == Kind::Start && matches!(n.event, Some(Event::Message(_))))
        else {
            return;
        };
        let Some(Event::Message(name)) = &start.event else {
            return;
        };
        if declared_corr.is_empty() {
            let message = format!(
                "Process `{}` has a message start but no correlation variable.",
                p.id
            );
            let hint = "Declare the key as `data <name>: text correlation` (or `int`); the key of the message \
                        sets it.";
            self.report(p, start.line, Code::CorrMissing, message, hint);
        }
        let mut received = HashMap::new();
        self.receivers(p, "", &mut HashSet::new(), &mut received);
        if let Some(r) = received.get(name.as_str())
            && let Some(other) = r.nodes.iter().find(|n| !std::ptr::eq(**n, start))
        {
            let message = format!(
                "Message `{name}` starts process `{}`, but `{}` receives it too.",
                p.id, other.id
            );
            let hint = "Give the message start a name of its own; otherwise a second start message could not be \
                        told from a message to a running instance.";
            self.report(p, start.line, Code::Attr, message, hint);
        }
    }

    /// LANG-017 across the bundle: every sending node names a process of the bundle that receives the name
    /// (`E-MSG-TARGET`), with a correlation variable of the type of `key` (`E-MSG-KEY`), and every variable of `in` is
    /// declared there with its type and written by the message (`E-MSG-DATA`). `complete` says that every file could be
    /// read; otherwise a missing target is not reported, since it may be in a file with a syntax error.
    pub(super) fn sends(&mut self, processes: &'a [Process], complete: bool) {
        let mut received: HashMap<&str, HashMap<String, Receiver<'a>>> = HashMap::new();
        for p in processes {
            for n in nodes_of(&p.body).into_iter().filter(|n| sends(n)) {
                let (Some(Event::Message(name)), [target]) = (&n.event, n.words("to")) else {
                    continue;
                };
                let Some(&q) = self.by_id.get(target.as_str()) else {
                    if complete {
                        let message = format!(
                            "`{}` sends message `{name}` to process `{target}`, which is not in the deployment.",
                            n.id
                        );
                        let hint =
                            format!("Check the file of process `{target}` together with this one.");
                        self.report(p, n.line, Code::MsgTarget, message, hint);
                    }
                    continue;
                };
                if !received.contains_key(q.id.as_str()) {
                    let mut r = HashMap::new();
                    self.receivers(q, "", &mut HashSet::new(), &mut r);
                    received.insert(&q.id, r);
                }
                let Some(r) = received[q.id.as_str()].get(name.as_str()) else {
                    let message = format!(
                        "`{}` sends message `{name}` to process `{target}`, which receives no message of that name.",
                        n.id
                    );
                    let hint = format!(
                        "Process `{target}` receives a name at its message start, a catch, a receive task, a message \
                         boundary event or the start of an event sub-process; a called process receives it under \
                         the id of its call node."
                    );
                    self.report(p, n.line, Code::MsgTarget, message, hint);
                    continue;
                };
                let key = n
                    .words("key")
                    .first()
                    .and_then(|k| declared(p, k))
                    .filter(|d| key_type(&d.ty));
                match (key, correlation(q)) {
                    (_, None) => {
                        let message = format!(
                            "`{}` sends to process `{target}`, which declares no correlation variable.",
                            n.id
                        );
                        let hint = format!(
                            "Declare the key in process `{target}` as `data <name>: text correlation` (or `int`)."
                        );
                        self.report(p, n.line, Code::MsgKey, message, hint);
                    }
                    (Some(k), Some(c)) if k.ty != c.ty => {
                        let message = format!(
                            "The key `{}` of `{}` is {}, but the correlation variable `{}` of process `{target}` is {}.",
                            k.name, n.id, k.ty, c.name, c.ty
                        );
                        self.report(
                            p,
                            n.line,
                            Code::MsgKey,
                            message,
                            "Give the key the type of the correlation variable of the receiver.",
                        );
                    }
                    _ => {}
                }
                for v in n.words("in") {
                    let Some(mine) = declared(p, v) else { continue };
                    let other_type = |theirs: &Type| {
                        format!(
                            "`{v}` is {} here but {theirs} in process `{target}`.",
                            mine.ty
                        )
                    };
                    let message = match r.writes.get(v.as_str()) {
                        Some(&theirs) if *theirs == mine.ty => continue,
                        Some(&theirs) => other_type(theirs),
                        None => match declared(q, v) {
                            _ if r.called => format!(
                                "`{v}` in `in=` of `{}` is not written by message `{name}`: a called process \
                                 receives it, and its variables are named under the id of the call node.",
                                n.id
                            ),
                            Some(d) if d.ty != mine.ty => other_type(&d.ty),
                            Some(_) => format!(
                                "`{v}` in `in=` of `{}` is not written by message `{name}` in process `{target}`.",
                                n.id
                            ),
                            None => format!(
                                "`{v}` in `in=` of `{}` is not declared in process `{target}`.",
                                n.id
                            ),
                        },
                    };
                    let hint = format!(
                        "A message carries the variables of `in` into the variables of the same name and type that \
                         the `out` lists of the nodes receiving `{name}` in process `{target}` name."
                    );
                    self.report(p, n.line, Code::MsgData, message, hint);
                }
            }
        }
    }
}
