//! The checks of messages between instances: the correlation variable (LANG-016), the nodes that send a message to
//! another instance (LANG-017) and the message start (LANG-018). The checks of a sending node and of the name of a
//! message start read the whole bundle, since the receiving process, or a process it calls, is one of it.
//!
//! The names a process receives are those of its catch nodes, receive tasks, message boundary events and message
//! starts of event sub-processes, its own message start, and the names that the processes it calls receive, under the
//! id of the call node (TRANS-016); so are the variables those write. Inside a call the message start of the called
//! process is ignored (TRANS-024). The names a process sends are those of the receiver, also in a called process.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use super::{Checker, allowed, blocks_of, declared, nodes_of};
use crate::diag::Code;
use crate::graph::{DataDecl, Event, Kind, Node, Process, Type};

/// The ways a process receives one message name: the nodes that take it, each with the prefix of the call it lies in
/// (empty in the process itself), and the variables of the instance (named as the instance holds them) that a message
/// of the name writes, with their types.
#[derive(Clone, Default)]
struct Receiver<'a> {
    nodes: Vec<(String, &'a Node)>,
    writes: BTreeMap<String, &'a Type>,
    /// Whether a called process receives the name.
    called: bool,
}

/// The names a process receives, and the prefixes (`c.`, `c.d.`) under which the walk could not look: a call whose
/// `process` has the wrong form, whose target is not in the bundle, or that closes a cycle of calls. Each of these is
/// reported where it is (`E-ATTR`, `E-CALL-MISSING`, `E-CALL-CYCLE`), so a name under such a prefix is not reported
/// again.
#[derive(Clone, Default)]
struct Received<'a> {
    names: HashMap<String, Receiver<'a>>,
    unknown: Vec<String>,
}

impl Received<'_> {
    fn hidden(&self, name: &str) -> bool {
        self.unknown.iter().any(|u| name.starts_with(u.as_str()))
    }
}

/// The walk over the calls of a bundle. Each process is walked once: what it receives as a called process is kept
/// (`inner`), and a process that is being walked when a call reaches it again closes a cycle.
struct Walk<'a> {
    by_id: HashMap<&'a str, &'a Process>,
    inner: HashMap<&'a str, Rc<Received<'a>>>,
    walking: HashSet<&'a str>,
    outer: HashMap<&'a str, Rc<Received<'a>>>,
}

fn add<'a>(r: &mut Received<'a>, p: &'a Process, name: &str, n: &'a Node) {
    let rec = r.names.entry(name.to_string()).or_default();
    rec.nodes.push((String::new(), n));
    for v in n.words("out") {
        if let Some(d) = declared(p, v) {
            rec.writes.insert(v.clone(), &d.ty);
        }
    }
}

impl<'a> Walk<'a> {
    /// What process `p` receives as a called process, without its message start; `None` if `p` is being walked.
    fn inner(&mut self, p: &'a Process) -> Option<Rc<Received<'a>>> {
        if let Some(r) = self.inner.get(p.id.as_str()) {
            return Some(r.clone());
        }
        if !self.walking.insert(&p.id) {
            return None;
        }
        let mut r = Received::default();
        for (b, owner) in blocks_of(&p.body) {
            let in_event_sub = owner.is_some_and(|o| o.kind == Kind::EventSubprocess);
            for n in &b.nodes {
                if let Some(Event::Message(name)) = &n.event
                    && (matches!(n.kind, Kind::Catch | Kind::Receive | Kind::Boundary)
                        || (n.kind == Kind::Start && in_event_sub))
                {
                    add(&mut r, p, name, n);
                }
            }
        }
        for n in nodes_of(&p.body)
            .into_iter()
            .filter(|n| n.kind == Kind::Call)
        {
            let prefix = format!("{}.", n.id);
            let callee = match n.words("process") {
                [target] => self.by_id.get(target.as_str()).copied(),
                _ => None,
            };
            let Some(inner) = callee.and_then(|q| self.inner(q)) else {
                r.unknown.push(prefix);
                continue;
            };
            for (name, theirs) in &inner.names {
                let rec = r.names.entry(format!("{prefix}{name}")).or_default();
                rec.called = true;
                for (at, node) in &theirs.nodes {
                    rec.nodes.push((format!("{prefix}{at}"), node));
                }
                for (v, ty) in &theirs.writes {
                    rec.writes.insert(format!("{prefix}{v}"), ty);
                }
            }
            r.unknown
                .extend(inner.unknown.iter().map(|u| format!("{prefix}{u}")));
        }
        self.walking.remove(p.id.as_str());
        let r = Rc::new(r);
        self.inner.insert(&p.id, r.clone());
        Some(r)
    }

    /// What process `p` receives as the target of a message: what it receives as a called process, and its message
    /// start.
    fn outer(&mut self, p: &'a Process) -> Rc<Received<'a>> {
        if let Some(r) = self.outer.get(p.id.as_str()) {
            return r.clone();
        }
        let mut r = self
            .inner(p)
            .map_or_else(Received::default, |r| (*r).clone());
        if let Some((name, start)) = message_start(p) {
            add(&mut r, p, name, start);
        }
        let r = Rc::new(r);
        self.outer.insert(&p.id, r.clone());
        r
    }
}

/// Whether `n` sends a message to another instance (LANG-017).
fn sends(n: &Node) -> bool {
    matches!(n.kind, Kind::Throw | Kind::End | Kind::Send)
        && matches!(n.event, Some(Event::Message(_)))
}

/// The message start of `p` and its name (LANG-018).
fn message_start(p: &Process) -> Option<(&str, &Node)> {
    p.body.nodes.iter().find_map(|n| match (&n.kind, &n.event) {
        (Kind::Start, Some(Event::Message(name))) => Some((name.as_str(), n)),
        _ => None,
    })
}

/// The correlation variable of `p`, the first one if it declares several.
fn correlation(p: &Process) -> Option<&DataDecl> {
    p.data.iter().find(|d| d.correlation)
}

/// Whether `ty` is a type a key can have (LANG-016).
fn key_type(ty: &Type) -> bool {
    matches!(ty, Type::Text | Type::Int(_))
}

/// Whether node `n` takes an `out` list; on another node `out` is `E-ATTR` already.
fn takes_out(n: &Node) -> bool {
    let timer_catch = n.kind == Kind::Catch && matches!(n.event, Some(Event::Timer(_)));
    !timer_catch && allowed(n.kind, &n.event).contains(&"out")
}

impl<'a> Checker<'a> {
    /// LANG-016 and LANG-018 within one process: the correlation variable, the variables that `out` lists write, the
    /// correlation variable of a process with a message start, and the type of the key of every sending node.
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
            let written: HashSet<&String> = if takes_out(n) {
                n.words("out").iter().collect()
            } else {
                HashSet::new()
            };
            for d in declared_corr.iter().filter(|d| written.contains(&d.name)) {
                let message = format!(
                    "`{}` writes the correlation variable `{}` with `out=`.",
                    n.id, d.name
                );
                let hint = "The key is set when the instance is created and never written after; read it, or \
                            write another variable.";
                self.report(p, n.line, Code::CorrWrite, message, hint);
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
        if let Some((_, start)) = message_start(p)
            && declared_corr.is_empty()
        {
            let message = format!(
                "Process `{}` has a message start but no correlation variable.",
                p.id
            );
            let hint = "Declare the key as `data <name>: text correlation` (or `int`); the key of the message \
                        sets it.";
            self.report(p, start.line, Code::CorrMissing, message, hint);
        }
    }

    /// LANG-017 and LANG-018 across the bundle. No other node of a process, also none of a process it calls, receives
    /// the name of its message start (`E-ATTR`). Every sending node names a process of the bundle that receives the
    /// name (`E-MSG-TARGET`), with a correlation variable of the type of `key` (`E-MSG-KEY`), and every variable of
    /// `in` is declared there with its type and written by the message (`E-MSG-DATA`). `complete` says that every file
    /// could be read; otherwise a missing target is not reported, since it may be in a file with a syntax error.
    pub(super) fn between_instances(&mut self, processes: &'a [Process], complete: bool) {
        let mut walk = Walk {
            by_id: self.by_id.clone(),
            inner: HashMap::new(),
            walking: HashSet::new(),
            outer: HashMap::new(),
        };
        for p in processes {
            self.start_name(p, &mut walk);
            for n in nodes_of(&p.body).into_iter().filter(|n| sends(n)) {
                self.send(p, n, &mut walk, complete);
            }
        }
    }

    fn start_name(&mut self, p: &'a Process, walk: &mut Walk<'a>) {
        let Some((name, start)) = message_start(p) else {
            return;
        };
        // An empty name is `E-ATTR` already.
        if name.is_empty() {
            return;
        }
        let received = walk.outer(p);
        let Some((at, other)) = received
            .names
            .get(name)
            .and_then(|r| r.nodes.iter().find(|(_, n)| !std::ptr::eq(*n, start)))
        else {
            return;
        };
        let message = format!(
            "Message `{name}` starts process `{}`, but `{at}{}` receives it too.",
            p.id, other.id
        );
        let hint = "Give the message start a name of its own; otherwise a second start message could not be told \
                    from a message to a running instance.";
        self.report(p, start.line, Code::Attr, message, hint);
    }

    fn send(&mut self, p: &'a Process, n: &'a Node, walk: &mut Walk<'a>, complete: bool) {
        let (Some(Event::Message(name)), [target]) = (&n.event, n.words("to")) else {
            return;
        };
        let Some(&q) = self.by_id.get(target.as_str()) else {
            if complete {
                let message = format!(
                    "`{}` sends message `{name}` to process `{target}`, which is not in the deployment.",
                    n.id
                );
                let hint = format!("Check the file of process `{target}` together with this one.");
                self.report(p, n.line, Code::MsgTarget, message, hint);
            }
            return;
        };
        let received = walk.outer(q);
        let hidden = received.hidden(name);
        let Some(r) = received.names.get(name.as_str()) else {
            if !hidden {
                let message = format!(
                    "`{}` sends message `{name}` to process `{target}`, which receives no message of that name.",
                    n.id
                );
                let hint = format!(
                    "Process `{target}` receives a name at its message start, a catch, a receive task, a message \
                     boundary event or the start of an event sub-process; a called process receives it under the \
                     id of its call node."
                );
                self.report(p, n.line, Code::MsgTarget, message, hint);
            }
            return;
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
            // A correlation variable of the wrong type is `E-CORR-TYPE` in the target.
            (Some(k), Some(c)) if key_type(&c.ty) && !c.control && k.ty != c.ty => {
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
        let mut checked = HashSet::new();
        for v in n.words("in") {
            let Some(mine) = declared(p, v) else { continue };
            if !checked.insert(v) {
                continue;
            }
            let other_type = |theirs: &Type| {
                format!(
                    "`{v}` is {} here but {theirs} in process `{target}`.",
                    mine.ty
                )
            };
            let message = match r.writes.get(v.as_str()) {
                Some(&theirs) if *theirs == mine.ty => continue,
                Some(&theirs) => other_type(theirs),
                None if hidden => continue,
                None if r.called => format!(
                    "`{v}` in `in=` of `{}` is not written by message `{name}`: a called process receives it, and \
                     its variables are named under the id of the call node.",
                    n.id
                ),
                None => match declared(q, v) {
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
                "A message carries the variables of `in` into the variables of the same name and type that the `out` \
                 lists of the nodes receiving `{name}` in process `{target}` name."
            );
            self.report(p, n.line, Code::MsgData, message, hint);
        }
    }
}
