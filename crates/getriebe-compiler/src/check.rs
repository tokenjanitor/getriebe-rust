//! The checks on the process graph of a bundle: data declarations, attributes, events, edges, gateways, types of the
//! conditions (LANG-002), exhaustiveness over control data (LANG-005), the approximation of LANG-012, calls between
//! the processes of the bundle (LANG-008), messages between instances (LANG-016 to LANG-018, in `messages`),
//! multi-instance nodes (LANG-019, DATA-008, in `multi`), partial joins (LANG-020, in `partial_join`), inclusive blocks
//! (LANG-021, in `inclusive`) and the constructs of later milestones (LANG-011). Every check reads only the graph, never
//! the text.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::diag::{Code, Diagnostic};
use crate::expr::{self, Expr, Val};
use crate::graph::{
    Attr, Block, Cond, DataDecl, Edge, Event, Kind, Node, Process, Type, Value, duration_millis,
};
use crate::parse::is_id;

mod boundary;
pub(crate) mod inclusive;
mod messages;
pub(crate) mod multi;
pub(crate) mod partial_join;

/// Above this number of value combinations, a split with conditions needs a default edge (LANG-005).
pub const MAX_COMBINATIONS: u128 = 4096;

const DURATION_HINT: &str = "Write a duration as `PnW` or `PnDTnHnMnS` in whole numbers, for example `P7D` or \
                             `PT30M`; years and months are not allowed.";

#[derive(Clone, Copy)]
enum Form {
    Flag,
    Id,
    Ids,
    /// Variable names, dotted ones for the variables of copies too (DATA-008).
    Names,
    Count,
    /// A whole number, or the name of a variable (`count` of a multi-instance node, LANG-019).
    CountOrVariable,
    Duration,
    Condition,
    Handler,
    OneOf(&'static [&'static str]),
}

impl Form {
    fn of(key: &str) -> Option<Form> {
        Some(match key {
            "handler" => Form::Handler,
            "in" => Form::Names,
            "out" => Form::Ids,
            "attempts" | "wait" => Form::Count,
            "count" => Form::CountOrVariable,
            "lease" | "retry" => Form::Duration,
            "loop" | "nonint" => Form::Flag,
            "while" => Form::Condition,
            "process" | "over" | "to" | "key" => Form::Id,
            "multi" => Form::OneOf(&["parallel", "sequential"]),
            _ => return None,
        })
    }

    fn describe(self) -> String {
        match self {
            Form::Flag => "no value".into(),
            Form::Id => "one snake_case id".into(),
            Form::Ids => "a comma-separated list of variable names".into(),
            Form::Names => "a comma-separated list of variable names, `m.2.v` for a copy".into(),
            Form::Count => "a whole number of at least 1".into(),
            Form::CountOrVariable => "a whole number of at least 1, or a variable".into(),
            Form::Duration => "one duration, for example `PT1M`".into(),
            Form::Condition => "a condition in parentheses, for example `(x < 3)`".into(),
            Form::Handler => "one name of letters, digits, `_`, `.` and `-`".into(),
            Form::OneOf(values) => format!("one of {}", values.join(", ")),
        }
    }
}

const LOOP_ATTRS: [&str; 5] = ["loop", "while", "multi", "over", "count"];

/// The attributes of a node. A node that sends a message to another instance (LANG-017) takes other ones than the
/// same kind without a message.
fn allowed(kind: Kind, event: &Option<Event>) -> Vec<&'static str> {
    if matches!(kind, Kind::Throw | Kind::End | Kind::Send)
        && matches!(event, Some(Event::Message(_)))
    {
        return vec!["in", "to", "key", "attempts", "retry"];
    }
    let with_loop = |attrs: &[&'static str]| [attrs, &LOOP_ATTRS].concat();
    match kind {
        k if k.is_handler_task() => with_loop(&["handler", "in", "out", "attempts", "lease"]),
        Kind::Receive => with_loop(&["out"]),
        Kind::Call => with_loop(&["process", "in", "out"]),
        Kind::Subprocess => with_loop(&[]),
        Kind::Catch => vec!["out"],
        Kind::And => vec!["wait"],
        Kind::Start | Kind::Boundary => vec!["out", "nonint"],
        Kind::End | Kind::Throw => vec!["in"],
        _ => Vec::new(),
    }
}

fn is_handler(s: &str) -> bool {
    s.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn nodes_of(b: &Block) -> Vec<&Node> {
    let mut out = Vec::new();
    for n in &b.nodes {
        out.push(n);
        if let Some(inner) = &n.block {
            out.extend(nodes_of(inner));
        }
    }
    out
}

/// Every block of a process with the node that owns it (`None` for the top level), outer blocks first.
fn blocks_of(b: &Block) -> Vec<(&Block, Option<&Node>)> {
    let mut out = vec![(b, None)];
    for n in &b.nodes {
        if let Some(inner) = &n.block {
            out.extend(
                blocks_of(inner)
                    .into_iter()
                    .map(|(b, o)| (b, o.or(Some(n)))),
            );
        }
    }
    out
}

fn declared<'a>(p: &'a Process, name: &str) -> Option<&'a DataDecl> {
    p.data.iter().find(|d| d.name == name)
}

/// A variable name: an id, or an id with dotted parts for the variables of copies (`review.2.approved`, DATA-008).
fn is_name(s: &str) -> bool {
    let mut parts = s.split('.');
    parts.next().is_some_and(is_id)
        && parts.all(|part| {
            is_id(part) || (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
}

struct Checker<'a> {
    by_id: HashMap<&'a str, &'a Process>,
    /// The processes that some call activity of the bundle calls.
    called: HashSet<&'a str>,
    diagnostics: Vec<Diagnostic>,
    /// For the process being checked: the data that each body of a multi-instance node sees, by the id of the node,
    /// and under "" the data outside every body (`multi::view`).
    views: HashMap<String, Rc<Vec<DataDecl>>>,
    /// For the process being checked: the innermost multi-instance node around each node, by id.
    inner: HashMap<String, String>,
}

/// Checks the processes of one bundle. `complete` says that every file of the bundle could be read; otherwise a call
/// of a missing process is not reported, since it may be in a file with a syntax error.
pub fn check(processes: &[Process], complete: bool) -> Vec<Diagnostic> {
    let mut ck = Checker {
        by_id: HashMap::new(),
        called: HashSet::new(),
        diagnostics: Vec::new(),
        views: HashMap::new(),
        inner: HashMap::new(),
    };
    for p in processes {
        if let Some(first) = ck.by_id.get(p.id.as_str()) {
            let message = format!("Process `{}` is already defined in {}.", p.id, first.file);
            ck.report(
                p,
                p.line,
                Code::IdDup,
                message,
                "Give every process of a deployment its own id.",
            );
        } else {
            ck.by_id.insert(&p.id, p);
        }
        for n in nodes_of(&p.body) {
            if let (Kind::Call, [target]) = (n.kind, n.words("process")) {
                ck.called.insert(target);
            }
        }
    }
    for p in processes {
        ck.process(p);
    }
    ck.calls(processes, complete);
    ck.inclusive(processes);
    ck.between_instances(processes, complete);
    ck.diagnostics
        .sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    ck.diagnostics
}

impl<'a> Checker<'a> {
    fn report(
        &mut self,
        p: &Process,
        line: u32,
        code: Code,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) {
        let (file, message, hint) = (p.file.clone(), message.into(), hint.into());
        self.diagnostics.push(Diagnostic {
            code,
            file,
            line,
            message,
            hint,
        });
    }

    fn not_yet(&mut self, p: &Process, line: u32, construct: &str) {
        let message = format!("{construct} is not supported yet.");
        self.report(
            p,
            line,
            Code::NotYet,
            message,
            "The construct comes with a later milestone; see docs/roadmap.md.",
        );
    }

    /// The data that node `id` sees, or the block of node `id` when it is a sub-process (DATA-008).
    fn data(&self, id: Option<&str>) -> Rc<Vec<DataDecl>> {
        let key = id
            .and_then(|id| self.inner.get(id))
            .map_or("", String::as_str);
        self.views[key].clone()
    }

    fn process(&mut self, p: &'a Process) {
        self.views = HashMap::from([(String::new(), Rc::new(multi::view(p, None)))]);
        self.inner = HashMap::new();
        for (n, m) in multi::bodies(p) {
            self.inner.insert(n.id.clone(), m.id.clone());
            self.views
                .entry(m.id.clone())
                .or_insert_with(|| Rc::new(multi::view(p, Some(m))));
        }
        let mut names = HashSet::new();
        for d in &p.data {
            if !names.insert(d.name.as_str()) {
                let message = format!("Variable `{}` is declared twice.", d.name);
                self.report(
                    p,
                    d.line,
                    Code::IdDup,
                    message,
                    "Remove one declaration or rename the variable.",
                );
            }
            self.data_decl(p, d);
        }
        self.attrs(
            p,
            &p.effects,
            &["attempts", "lease"],
            "the `effects` declaration",
            &p.data,
        );

        let blocks = blocks_of(&p.body);
        let mut owner_of: HashMap<&str, usize> = HashMap::new();
        for (bi, (b, _)) in blocks.iter().enumerate() {
            for n in &b.nodes {
                if owner_of.contains_key(n.id.as_str()) {
                    let message =
                        format!("Node id `{}` is used twice in process `{}`.", n.id, p.id);
                    self.report(
                        p,
                        n.line,
                        Code::IdDup,
                        message,
                        "Node ids are unique in a file, across blocks too.",
                    );
                } else {
                    owner_of.insert(&n.id, bi);
                }
            }
        }
        for &(b, owner) in &blocks {
            self.block(p, b, owner, &owner_of);
        }
        self.messages(p, &blocks);
        self.error_ends(p, &p.body, &mut Vec::new());
        self.correlation(p);
        self.copy_writes(p);
        self.body_calls(p);
        self.multi_out(p);
    }

    fn data_decl(&mut self, p: &Process, d: &DataDecl) {
        match &d.ty {
            Type::Int(Some((lo, hi))) if lo > hi => {
                let message = format!("The range {lo}..{hi} of `{}` is empty.", d.name);
                self.report(
                    p,
                    d.line,
                    Code::DataType,
                    message,
                    "Write the lower bound first; both bounds are included.",
                );
            }
            Type::Enum(values) => {
                for (i, v) in values.iter().enumerate() {
                    if values[..i].contains(v) {
                        let message = format!("The enum of `{}` lists `{v}` twice.", d.name);
                        self.report(p, d.line, Code::DataType, message, "List every value once.");
                    }
                }
            }
            Type::List(_) => self.not_yet(p, d.line, "The list type"),
            _ => {}
        }
        if d.correlation {
            self.not_yet(p, d.line, "The correlation variable");
        }
        if d.control && !matches!(d.ty, Type::Bool | Type::Int(Some(_)) | Type::Enum(_)) {
            let message = format!(
                "`{}` is marked control, but its type {} has no finite domain.",
                d.name, d.ty
            );
            self.report(
                p,
                d.line,
                Code::DataType,
                message,
                "Control variables are bool, int[lo..hi] or enum(...).",
            );
        }
    }

    /// The form of every attribute (`E-ATTR`, `E-DURATION`) and the type of conditions in attributes.
    fn attrs(
        &mut self,
        p: &Process,
        attrs: &[Attr],
        allowed: &[&str],
        what: &str,
        data: &[DataDecl],
    ) {
        let mut seen = HashSet::new();
        for a in attrs {
            let key = a.key.as_str();
            if !seen.insert(key) {
                self.report(
                    p,
                    a.line,
                    Code::Attr,
                    format!("Attribute `{key}` is given twice."),
                    "Give it once.",
                );
                continue;
            }
            let form = match Form::of(key) {
                Some(form) if allowed.contains(&key) => form,
                _ => {
                    let hint = if allowed.is_empty() {
                        format!("{what} takes no attributes.")
                    } else {
                        format!("Allowed here: {}.", allowed.join(", "))
                    };
                    self.report(
                        p,
                        a.line,
                        Code::Attr,
                        format!("`{key}` is not an attribute of {what}."),
                        hint,
                    );
                    continue;
                }
            };
            let fits = match (form, &a.value) {
                (Form::Flag, Value::Flag) => true,
                (Form::Condition, Value::Expr(e)) => {
                    if let Err(t) = expr::check_condition(e, data) {
                        self.report(p, a.line, t.code, t.message, t.hint);
                    }
                    true
                }
                (Form::Duration, Value::Words(w)) if w.len() == 1 => {
                    if duration_millis(&w[0]).is_none() {
                        let message = format!("`{}` is not a duration of the allowed form.", w[0]);
                        self.report(p, a.line, Code::Duration, message, DURATION_HINT);
                    }
                    true
                }
                (Form::Id, Value::Words(w)) => w.len() == 1 && is_id(&w[0]),
                (Form::Ids, Value::Words(w)) => w.iter().all(|x| is_id(x)),
                (Form::Names, Value::Words(w)) => w.iter().all(|x| is_name(x)),
                (Form::Count, Value::Words(w)) => {
                    w.len() == 1
                        && w[0].bytes().all(|b| b.is_ascii_digit())
                        && w[0].parse::<u32>().is_ok_and(|n| n >= 1)
                }
                (Form::CountOrVariable, Value::Words(w)) => {
                    w.len() == 1
                        && (is_id(&w[0])
                            || (w[0].bytes().all(|b| b.is_ascii_digit())
                                && w[0].parse::<u32>().is_ok_and(|n| n >= 1)))
                }
                (Form::Handler, Value::Words(w)) => w.len() == 1 && is_handler(&w[0]),
                (Form::OneOf(values), Value::Words(w)) => {
                    w.len() == 1 && values.contains(&w[0].as_str())
                }
                _ => false,
            };
            if !fits {
                let message = format!("The value of `{key}` has the wrong form.");
                self.report(
                    p,
                    a.line,
                    Code::Attr,
                    message,
                    format!("`{key}` takes {}.", form.describe()),
                );
            }
        }
    }

    fn block(
        &mut self,
        p: &Process,
        b: &Block,
        owner: Option<&Node>,
        owner_of: &HashMap<&str, usize>,
    ) {
        let mut local: HashMap<&str, usize> = HashMap::new();
        for (i, n) in b.nodes.iter().enumerate() {
            local.entry(n.id.as_str()).or_insert(i);
        }
        let mut outs: Vec<Vec<&Edge>> = vec![Vec::new(); b.nodes.len()];
        let mut ins = vec![0usize; b.nodes.len()];
        // Whether a node has an outgoing edge at all, also one that is reported as unknown or crossing.
        let mut leaves = vec![false; b.nodes.len()];
        // Likewise, whether a node has an incoming edge at all, and whether an edge names an unknown target, which may
        // be the node meant.
        let mut enters = vec![false; b.nodes.len()];
        let mut lost = false;
        for e in &b.edges {
            if let Some(&f) = local.get(e.from.as_str()) {
                leaves[f] = true;
            }
            match local.get(e.to.as_str()) {
                Some(&t) => enters[t] = true,
                None => lost = true,
            }
            match (local.get(e.from.as_str()), local.get(e.to.as_str())) {
                (Some(&f), Some(&t)) => {
                    outs[f].push(e);
                    ins[t] += 1;
                }
                (from, _) => {
                    let end = if from.is_none() { &e.from } else { &e.to };
                    if owner_of.contains_key(end.as_str()) {
                        let message = format!(
                            "Edge `{} -> {}` leaves its block: `{end}` is in another block.",
                            e.from, e.to
                        );
                        let hint = "Edges connect nodes of the same block; connect the sub-process node instead.";
                        self.report(p, e.line, Code::FlowCrossScope, message, hint);
                    } else {
                        let message = format!(
                            "Edge `{} -> {}` names `{end}`, which is no node of `{}`.",
                            e.from, e.to, p.id
                        );
                        self.report(
                            p,
                            e.line,
                            Code::NodeUnknown,
                            message,
                            "Declare the node, or check the spelling.",
                        );
                    }
                }
            }
        }

        let (what, line) = match owner {
            Some(o) => (format!("Sub-process `{}`", o.id), o.line),
            None => (format!("Process `{}`", p.id), p.line),
        };
        let starts: Vec<&Node> = b.nodes.iter().filter(|n| n.kind == Kind::Start).collect();
        if starts.is_empty() {
            let hint = "Add a node `start <id>`; a sub-process has it in its indented block.";
            self.report(
                p,
                line,
                Code::StartMissing,
                format!("{what} has no start node."),
                hint,
            );
        }
        for extra in starts.iter().skip(1) {
            let hint = "Keep one start node and split after it with an `and` gateway.";
            self.report(
                p,
                extra.line,
                Code::StartMany,
                format!("{what} has more than one start node."),
                hint,
            );
        }

        let in_event_sub = owner.is_some_and(|o| o.kind == Kind::EventSubprocess);
        let data = self.data(owner.map(|o| o.id.as_str()));
        for (i, n) in b.nodes.iter().enumerate() {
            self.node(p, n, in_event_sub, owner_of);
            self.flow(p, n, &outs[i], ins[i], leaves[i], &data, |id| {
                local.get(id).map(|&j| &b.nodes[j])
            });
        }
        let counted = owner.is_some() || self.called.contains(p.id.as_str());
        self.boundaries(p, b, owner_of, counted);
        self.ends(p, b, &outs, &ins, &enters, lost, &local);
        self.parallel(p, b, counted, &what, &outs, &ins, &local);
        self.partial_joins(p, b, counted);
    }

    /// Kind, event and attributes of one node.
    fn node(&mut self, p: &Process, n: &Node, in_event_sub: bool, owner_of: &HashMap<&str, usize>) {
        let later = match n.kind {
            Kind::Throw => Some("The throw event"),
            Kind::EventSubprocess => Some("The event sub-process"),
            _ => None,
        };
        if let Some(construct) = later {
            self.not_yet(p, n.line, construct);
        }
        let kind = n.kind.keyword();
        match (n.kind, &n.event) {
            (Kind::Catch, Some(Event::Timer(_) | Event::Message(_)))
            | (Kind::Receive | Kind::Throw, Some(Event::Message(_)))
            | (Kind::Boundary, Some(Event::Timer(_) | Event::Message(_) | Event::Error(_)))
            // TRANS-020, TRANS-006: the catcher of an error is resolved in `boundary` (LANG-015).
            | (Kind::End, None | Some(Event::Terminate | Event::Error(Some(_))))
            | (Kind::Start, None) => {}
            (Kind::End, Some(Event::Error(None))) => {
                let message = format!("Error end `{}` names no code.", n.id);
                let hint = "Write `end <id> error \"<code>\"`; a catcher without a code catches every code.";
                self.report(p, n.line, Code::Attr, message, hint);
            }
            (Kind::Start, Some(Event::Timer(_) | Event::Message(_) | Event::Error(_))) => {
                if !in_event_sub {
                    self.not_yet(p, n.line, "The start event with a trigger (message start)");
                }
            }
            (Kind::End, Some(Event::Message(_))) => {
                self.not_yet(p, n.line, "The message end event")
            }
            (Kind::Send, Some(Event::Message(_))) => {
                self.not_yet(p, n.line, "The send task with a message")
            }
            (_, Some(e)) => {
                let message = format!("A `{kind}` node cannot have the event `{e}`.");
                let hint = "Events belong to catch, receive, throw, start, end and boundary nodes.";
                self.report(p, n.line, Code::Attr, message, hint);
            }
            (Kind::Catch, None) => {
                let hint = "Write `catch <id> timer \"P7D\"` or `catch <id> message \"name\"`.";
                self.report(
                    p,
                    n.line,
                    Code::Attr,
                    "A `catch` node needs a timer or a message.",
                    hint,
                );
            }
            (Kind::Receive | Kind::Throw, None) => {
                let message = format!("A `{kind}` node needs a message.");
                self.report(
                    p,
                    n.line,
                    Code::Attr,
                    message,
                    format!("Write `{kind} <id> message \"name\"`."),
                );
            }
            (Kind::Boundary, None) => {
                let hint = "Write for example `boundary <id> timer \"PT1H\" on <task>`.";
                self.report(
                    p,
                    n.line,
                    Code::Attr,
                    "A boundary event needs a timer, a message or an error.",
                    hint,
                );
            }
            _ => {}
        }
        if let Some(Event::Message(m)) = &n.event
            && m.is_empty()
        {
            let message = format!("The message name of `{}` is empty.", n.id);
            self.report(
                p,
                n.line,
                Code::Attr,
                message,
                "Name the message, for example `message \"payment\"`.",
            );
        }
        if let Some(Event::Timer(d)) = &n.event
            && duration_millis(d).is_none()
        {
            self.report(
                p,
                n.line,
                Code::Duration,
                format!("`{d}` is not a duration of the allowed form."),
                DURATION_HINT,
            );
        }
        match (n.kind, &n.host) {
            (Kind::Boundary, None) => {
                let hint = "Write `on <node>` after the event.";
                self.report(
                    p,
                    n.line,
                    Code::Attr,
                    "A boundary event names the node it is attached to.",
                    hint,
                );
            }
            (Kind::Boundary, Some(h)) if !owner_of.contains_key(h.as_str()) => {
                let message = format!(
                    "Boundary event `{}` is attached to `{h}`, which is no node of `{}`.",
                    n.id, p.id
                );
                self.report(
                    p,
                    n.line,
                    Code::NodeUnknown,
                    message,
                    "Check the id after `on`.",
                );
            }
            (Kind::Boundary, _) | (_, None) => {}
            (_, Some(_)) => {
                let message =
                    format!("Only a boundary event is attached with `on`, not a `{kind}` node.");
                self.report(p, n.line, Code::Attr, message, "Remove `on <node>`.");
            }
        }

        let timer_catch = n.kind == Kind::Catch && matches!(n.event, Some(Event::Timer(_)));
        let allowed = if timer_catch {
            Vec::new()
        } else {
            allowed(n.kind, &n.event)
        };
        let what = format!(
            "a `{kind}` node{}",
            if timer_catch { " with a timer" } else { "" }
        );
        let data = self.data(Some(&n.id));
        self.attrs(p, &n.attrs, &allowed, &what, &data);
        for key in ["in", "out", "key"] {
            for v in n.words(key) {
                // `index` and `count` are implicit in the body of a multi-instance node, and the variables of copies
                // are read by their dotted names (LANG-019, DATA-008); they are in `data`.
                let known = data.iter().any(|d| d.name == *v);
                if is_name(v) && !known {
                    let message = format!(
                        "`{v}` in `{key}=` of `{}` is not a declared variable.",
                        n.id
                    );
                    self.report(
                        p,
                        n.line,
                        Code::DataUnknown,
                        message,
                        format!("Declare it with `data {v}: <type>`."),
                    );
                }
            }
        }
        let message_event = matches!(n.event, Some(Event::Message(_)));
        let pointless = match n.kind {
            Kind::Start if !in_event_sub && n.attr("nonint").is_some() => {
                Some("`nonint` belongs to the start event of an event sub-process.")
            }
            Kind::Start if !message_event && n.attr("out").is_some() => {
                Some("`out` belongs to a start event with a message.")
            }
            Kind::End if !message_event && n.attr("in").is_some() => {
                Some("`in` belongs to an end event with a message.")
            }
            _ => None,
        };
        if let Some(message) = pointless {
            self.report(p, n.line, Code::Attr, message, "Remove the attribute.");
        }
        if matches!(n.kind, Kind::Throw | Kind::End | Kind::Send) && message_event {
            for (key, hint) in [
                (
                    "to",
                    "Write `to=<process id>`: the process that receives the message.",
                ),
                (
                    "key",
                    "Write `key=<variable>`: the variable that holds the key of the receiver.",
                ),
            ] {
                if n.attr(key).is_none() {
                    let message = format!("A message to another instance needs `{key}`.");
                    self.report(p, n.line, Code::Attr, message, hint);
                }
            }
        }
        if n.kind == Kind::Call && n.attr("process").is_none() {
            let hint = "Write `[process=<id>]`.";
            self.report(
                p,
                n.line,
                Code::Attr,
                "A call activity names the process it calls.",
                hint,
            );
        }
        if n.attr("loop").is_some() != n.attr("while").is_some() {
            let hint = "Write `[loop while=(condition)]`.";
            self.report(
                p,
                n.line,
                Code::Attr,
                "The attributes `loop` and `while` go together.",
                hint,
            );
        }
        self.multi_node(p, n);
    }

    /// The edges of one node: gateways, conditions, defaults and the edge rules of LANG-012; `data` is what the
    /// conditions see (DATA-008).
    #[allow(clippy::too_many_arguments)]
    fn flow<'b>(
        &mut self,
        p: &Process,
        n: &Node,
        outs: &[&Edge],
        ins: usize,
        leaves: bool,
        data: &[DataDecl],
        lookup: impl Fn(&str) -> Option<&'b Node>,
    ) {
        if n.kind.is_gateway() && ins > 1 && outs.len() > 1 {
            let message = format!(
                "Gateway `{}` has several incoming and several outgoing edges.",
                n.id
            );
            self.report(
                p,
                n.line,
                Code::GwMixed,
                message,
                "Use one gateway to merge and another one to split.",
            );
        }
        let splits = matches!(n.kind, Kind::Xor | Kind::Or);
        let mut well_formed = true;
        let edge = |e: &Edge| {
            let op = match e.cond {
                Cond::Always => "->".to_string(),
                Cond::When(ref c) => format!("-[{c}]->"),
                Cond::Default => "==>".to_string(),
            };
            format!("`{} {op} {}`", e.from, e.to)
        };
        for e in outs.iter().filter(|e| e.cond != Cond::Always) {
            if !splits {
                let message = format!(
                    "Edge {} has a condition or is a default, but `{}` is no `xor` or `or` gateway.",
                    edge(e),
                    n.id
                );
                let hint = "Conditions and defaults belong to the outgoing edges of an `xor` or `or` gateway.";
                self.report(p, e.line, Code::EdgeCond, message, hint);
                well_formed = false;
            }
        }
        if splits {
            let conditions = outs
                .iter()
                .filter(|e| matches!(e.cond, Cond::When(_)))
                .count();
            let defaults: Vec<&&Edge> = outs.iter().filter(|e| e.cond == Cond::Default).collect();
            if outs.len() > 1 {
                for e in outs.iter().filter(|e| e.cond == Cond::Always) {
                    let message = format!(
                        "Edge {} of split `{}` is neither conditional nor the default edge.",
                        edge(e),
                        n.id
                    );
                    let hint = "Give it a condition `-[...]->`, or make it the default edge `==>`.";
                    self.report(p, e.line, Code::EdgeCond, message, hint);
                    well_formed = false;
                }
            }
            for e in defaults.iter().skip(1) {
                let message = format!("Gateway `{}` has more than one default edge.", n.id);
                self.report(p, e.line, Code::EdgeCond, message, "Keep one default edge.");
                well_formed = false;
            }
            if let Some(e) = defaults.first()
                && conditions == 0
            {
                let message = format!(
                    "The default edge {} has no conditional edge beside it.",
                    edge(e)
                );
                self.report(
                    p,
                    e.line,
                    Code::EdgeCond,
                    message,
                    "Use a plain edge `->`, or add conditional edges.",
                );
                well_formed = false;
            }
        }
        let mut typed = true;
        for e in outs {
            if let Cond::When(c) = &e.cond
                && let Err(t) = expr::check_condition(c, data)
            {
                self.report(p, e.line, t.code, t.message, t.hint);
                typed = false;
            }
        }
        let conditions: Vec<&Expr> = outs
            .iter()
            .filter_map(|e| {
                if let Cond::When(c) = &e.cond {
                    Some(c)
                } else {
                    None
                }
            })
            .collect();
        let has_default = outs.iter().any(|e| e.cond == Cond::Default);
        if matches!(n.kind, Kind::Xor | Kind::Or)
            && well_formed
            && typed
            && !conditions.is_empty()
            && !has_default
        {
            self.exhaustive(p, n, &conditions, data);
        }
        if n.kind == Kind::EventGw {
            for e in outs {
                if let Some(t) = lookup(&e.to)
                    && !matches!(t.kind, Kind::Catch | Kind::Receive)
                {
                    let message = format!(
                        "Event-based gateway `{}` leads to `{}`, which is no catch or receive.",
                        n.id, t.id
                    );
                    let hint =
                        "After an event-based gateway, each branch waits for a timer or a message.";
                    self.report(p, e.line, Code::EventGwTarget, message, hint);
                }
            }
        }
        if !leaves && !matches!(n.kind, Kind::End | Kind::EventSubprocess) {
            let message = format!("`{}` has no outgoing edge.", n.id);
            let hint = "Connect it to the next node, or end the path with an end node.";
            self.report(p, n.line, Code::FlowDangling, message, hint);
        }
        if n.attr("loop").is_some() && outs.len() > 1 {
            let message = format!("`{}` loops and has several outgoing edges.", n.id);
            let hint =
                "A node with `loop` has exactly one outgoing edge; split after it with a gateway.";
            self.report(p, n.line, Code::LoopOut, message, hint);
        } else if n.attr("multi").is_some() && outs.len() > 1 {
            let message = format!("Multi-instance node `{}` has several outgoing edges.", n.id);
            let hint = "A multi-instance node has exactly one outgoing edge; split after it with a gateway.";
            self.report(p, n.line, Code::LoopOut, message, hint);
        }
    }

    /// LANG-012: a start node has no incoming edge, an end node no outgoing edge, and every other node an incoming
    /// edge, except the nodes that are not reached by edges (boundary events and event sub-processes). The targets of
    /// an event-based gateway have no other incoming edge (TRANS-014).
    #[allow(clippy::too_many_arguments)]
    fn ends(
        &mut self,
        p: &Process,
        b: &Block,
        outs: &[Vec<&Edge>],
        ins: &[usize],
        enters: &[bool],
        lost: bool,
        local: &HashMap<&str, usize>,
    ) {
        // Without a start node (`E-START-MISSING`) nothing is reached, a duplicated node (`E-ID-DUP`) gets no edges,
        // and an edge to an unknown node (`E-NODE-UNKNOWN`) may have meant the node; none is reported again.
        let started = b.nodes.iter().any(|n| n.kind == Kind::Start) && !lost;
        for (i, n) in b.nodes.iter().enumerate() {
            match n.kind {
                Kind::Start if ins[i] > 0 => {
                    let message = format!("Start node `{}` has an incoming edge.", n.id);
                    let hint =
                        "A start node begins its process or block; lead the edge to another node.";
                    self.report(p, n.line, Code::FlowStartEnd, message, hint);
                }
                Kind::Boundary if ins[i] > 0 => {
                    let message = format!("Boundary event `{}` has an incoming edge.", n.id);
                    let hint = "A boundary event starts its path when its trigger comes; lead the edge to its \
                                host instead.";
                    self.report(p, n.line, Code::FlowStartEnd, message, hint);
                }
                Kind::End if !outs[i].is_empty() => {
                    let message = format!("End node `{}` has an outgoing edge.", n.id);
                    let hint = "An end node ends its path; let the edge leave the node before it.";
                    self.report(p, n.line, Code::FlowStartEnd, message, hint);
                }
                Kind::Start | Kind::Boundary | Kind::EventSubprocess => {}
                _ if !enters[i] && started && local[n.id.as_str()] == i => {
                    let message =
                        format!("`{}` has no incoming edge, so no path reaches it.", n.id);
                    let hint = "Connect it from the node before it, or remove it.";
                    self.report(p, n.line, Code::FlowOrphan, message, hint);
                }
                _ => {}
            }
            if n.kind != Kind::EventGw {
                continue;
            }
            let mut reported = HashSet::new();
            for e in &outs[i] {
                let t = local[e.to.as_str()];
                if matches!(b.nodes[t].kind, Kind::Catch | Kind::Receive)
                    && ins[t] > 1
                    && reported.insert(t)
                {
                    let message = format!(
                        "`{}` follows event-based gateway `{}` and has another incoming edge.",
                        e.to, n.id
                    );
                    let hint = "The events after an event-based gateway are reached only from it; put a merge \
                                before the gateway instead.";
                    self.report(p, e.line, Code::EventGwTarget, message, hint);
                }
            }
        }
    }

    /// LANG-005: without a default edge, the conditions of a split cover every value combination of the control
    /// variables they read, of which there are at most `MAX_COMBINATIONS`.
    fn exhaustive(&mut self, p: &Process, n: &Node, conditions: &[&Expr], data: &[DataDecl]) {
        let no_default = "and it has no default edge";
        let mut vars: Vec<&str> = Vec::new();
        for c in conditions {
            for v in expr::variables(c, data) {
                if !vars.contains(&v) {
                    vars.push(v);
                }
            }
        }
        let mut domains: Vec<(&str, Vec<Val>)> = Vec::new();
        let mut size: u128 = 1;
        for v in vars {
            let d = data
                .iter()
                .find(|d| d.name == v)
                .expect("a variable of a typed condition is declared");
            let count = match (&d.ty, d.control) {
                (Type::Bool, true) => 2,
                (Type::Int(Some((lo, hi))), true) if lo <= hi => {
                    u128::try_from(i128::from(*hi) - i128::from(*lo) + 1).unwrap_or(u128::MAX)
                }
                (Type::Enum(values), true) => values.len() as u128,
                // A declaration with an error (E-DATA-TYPE) leaves exhaustiveness undecided.
                (_, true) => return,
                _ => {
                    let message = format!(
                        "The conditions of `{}` read `{v}`, which is not control data, {no_default}.",
                        n.id
                    );
                    // `index` of a copy is implicit and is no control data (DATA-008).
                    let hint = if v == "index" && data.first().is_some_and(|d| d.name == "index") {
                        "Add a default edge `==>`; `index` of a copy is no control data."
                            .to_string()
                    } else {
                        format!(
                            "Add a default edge `==>`, or declare `{v}` as control data with a finite domain."
                        )
                    };
                    self.report(p, n.line, Code::XorNoDefault, message, hint);
                    return;
                }
            };
            size = size.saturating_mul(count);
            if size <= MAX_COMBINATIONS {
                let values = match &d.ty {
                    Type::Bool => vec![Val::Bool(false), Val::Bool(true)],
                    Type::Int(Some((lo, hi))) => (*lo..=*hi).map(Val::Int).collect(),
                    Type::Enum(values) => values.iter().cloned().map(Val::Text).collect(),
                    _ => Vec::new(),
                };
                domains.push((v, values));
            }
        }
        if size > MAX_COMBINATIONS {
            let message = format!(
                "The conditions of `{}` range over {size} value combinations, more than {MAX_COMBINATIONS}, {no_default}.",
                n.id
            );
            self.report(
                p,
                n.line,
                Code::XorNoDefault,
                message,
                "Add a default edge `==>`.",
            );
            return;
        }
        let mut index = vec![0usize; domains.len()];
        loop {
            let env: Vec<(&str, Val)> = domains
                .iter()
                .zip(&index)
                .map(|((v, vals), &i)| (*v, vals[i].clone()))
                .collect();
            if !conditions
                .iter()
                .any(|c| expr::eval(c, &env) == Val::Bool(true))
            {
                let case = env
                    .iter()
                    .map(|(v, x)| format!("{v} = {x}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let case = if case.is_empty() {
                    "any data".to_string()
                } else {
                    case
                };
                let message = format!("No condition of `{}` holds for {case}, {no_default}.", n.id);
                let hint = "Add a default edge `==>`, or a condition for this case.";
                self.report(p, n.line, Code::XorNoDefault, message, hint);
                return;
            }
            let mut k = 0;
            loop {
                if k == index.len() {
                    return;
                }
                index[k] += 1;
                if index[k] < domains[k].1.len() {
                    break;
                }
                index[k] = 0;
                k += 1;
            }
        }
    }

    /// LANG-012: parallel branches from a node that produces several tokens (a node with several outgoing edges that is
    /// no `xor`, `or` or event-based gateway) meet in an `and` join before they reach an end node of a block or called
    /// process, an event-based gateway or a node with boundary events (also one inside a sub-process or called
    /// process). The paths of a host go on along the edges of its boundary events. The branch of a non-interrupting
    /// boundary event is checked on its own (LANG-013, in `boundary`). Scopes with an event sub-process come with their
    /// translation.
    #[allow(clippy::too_many_arguments)]
    fn parallel(
        &mut self,
        p: &Process,
        b: &Block,
        counted: bool,
        what: &str,
        outs: &[Vec<&Edge>],
        ins: &[usize],
        local: &HashMap<&str, usize>,
    ) {
        // The boundary events of each node of the block.
        let mut attached: Vec<Vec<usize>> = vec![Vec::new(); b.nodes.len()];
        for (j, m) in b.nodes.iter().enumerate() {
            if m.kind == Kind::Boundary
                && let Some(&k) = m.host.as_deref().and_then(|h| local.get(h))
            {
                attached[k].push(j);
            }
        }
        let next = |j: usize| -> Vec<usize> {
            std::iter::once(j)
                .chain(attached[j].iter().copied())
                .flat_map(|k| outs[k].iter().map(|e| local[e.to.as_str()]))
                .collect()
        };
        for (i, n) in b.nodes.iter().enumerate() {
            if outs[i].len() < 2 || matches!(n.kind, Kind::Xor | Kind::Or | Kind::EventGw) {
                continue;
            }
            let mut seen = vec![false; b.nodes.len()];
            // The tokens of a split leave along its own edges; a boundary event of the node is an alternative to
            // them (interrupting) or a branch of its own (LANG-013), not one of them.
            let mut stack: Vec<usize> = outs[i].iter().map(|e| local[e.to.as_str()]).collect();
            let (mut end, mut gateway, mut host) = (false, false, false);
            while let Some(j) = stack.pop() {
                if std::mem::replace(&mut seen[j], true) {
                    continue;
                }
                let m = &b.nodes[j];
                if m.kind == Kind::And && ins[j] > 1 {
                    continue;
                }
                end |= m.kind == Kind::End;
                gateway |= self.holds(m, &|k| k.kind == Kind::EventGw, &mut HashSet::new());
                host |= !attached[j].is_empty()
                    || (m.kind != Kind::Boundary
                        && self.holds(m, &|k| k.kind == Kind::Boundary, &mut HashSet::new()));
                stack.extend(next(j));
            }
            if end && counted {
                let message = format!(
                    "Parallel branches from `{}` reach an end node without an `and` join.",
                    n.id
                );
                let hint = format!(
                    "{what} must end with one token: join the branches with an `and` gateway first."
                );
                self.report(p, n.line, Code::BlockSplit, message, hint);
            }
            if gateway {
                let message = format!(
                    "Parallel branches from `{}` reach an event-based gateway without an `and` join.",
                    n.id
                );
                let hint = "An event-based gateway holds one token at a time: join the branches with an `and` gateway first.";
                self.report(p, n.line, Code::EventGwParallel, message, hint);
            }
            if host {
                let message = format!(
                    "Parallel branches from `{}` reach a node with boundary events without an `and` join.",
                    n.id
                );
                let hint = "A node with boundary events holds one token at a time: join the branches with an \
                            `and` gateway first.";
                self.report(p, n.line, Code::HostParallel, message, hint);
            }
        }
    }

    /// Whether `hit` holds for node `n` or for a node inside it: in the block of a sub-process or in a called process,
    /// at any depth.
    fn holds(&self, n: &Node, hit: &dyn Fn(&Node) -> bool, seen: &mut HashSet<String>) -> bool {
        if hit(n) {
            return true;
        }
        match n.kind {
            Kind::Subprocess => n
                .block
                .as_ref()
                .is_some_and(|b| b.nodes.iter().any(|m| self.holds(m, hit, seen))),
            Kind::Call => match n.words("process") {
                [target] => match self.by_id.get(target.as_str()) {
                    Some(q) if seen.insert(target.clone()) => {
                        q.body.nodes.iter().any(|m| self.holds(m, hit, seen))
                    }
                    _ => false,
                },
                _ => false,
            },
            _ => false,
        }
    }

    /// DATA-007: the catch nodes and message boundary events of one message name declare the same `out` variables.
    fn messages(&mut self, p: &Process, blocks: &[(&Block, Option<&Node>)]) {
        let mut first: HashMap<&str, (Vec<&str>, &str)> = HashMap::new();
        for (b, _) in blocks {
            for n in &b.nodes {
                let Some(Event::Message(name)) = &n.event else {
                    continue;
                };
                if !matches!(n.kind, Kind::Catch | Kind::Receive | Kind::Boundary) {
                    continue;
                }
                let mut out: Vec<&str> = n.words("out").iter().map(String::as_str).collect();
                out.sort_unstable();
                out.dedup();
                match first.get(name.as_str()) {
                    None => {
                        first.insert(name, (out, &n.id));
                    }
                    Some((other, at)) if *other != out => {
                        let message = format!(
                            "`{}` takes out={} from message `{name}`, but `{at}` takes out={}.",
                            n.id,
                            out.join(","),
                            other.join(",")
                        );
                        let hint = "All catch nodes and message boundary events of one message name declare the \
                                    same `out` variables.";
                        self.report(p, n.line, Code::MsgOut, message, hint);
                    }
                    Some(_) => {}
                }
            }
        }
    }

    /// Calls between the processes of the bundle: the target exists (`E-CALL-MISSING`), the copied variables agree
    /// (`E-CALL-DATA`) and the calls form no cycle (LANG-008).
    fn calls(&mut self, processes: &'a [Process], complete: bool) {
        let mut index: HashMap<&str, usize> = HashMap::new();
        for (i, p) in processes.iter().enumerate() {
            index.entry(p.id.as_str()).or_insert(i);
        }
        let mut graph: Vec<Vec<(usize, &Node)>> = vec![Vec::new(); processes.len()];
        let in_bodies: Vec<HashSet<&str>> = processes
            .iter()
            .map(|p| {
                multi::bodies(p)
                    .into_iter()
                    .map(|(n, _)| n.id.as_str())
                    .collect()
            })
            .collect();
        let copies_of: Vec<Vec<DataDecl>> = processes.iter().map(multi::copy_vars).collect();
        for (i, p) in processes.iter().enumerate() {
            for n in nodes_of(&p.body)
                .into_iter()
                .filter(|n| n.kind == Kind::Call)
            {
                let [target] = n.words("process") else {
                    continue;
                };
                let Some(&j) = index.get(target.as_str()) else {
                    if complete {
                        let message = format!(
                            "Call `{}` calls process `{target}`, which is not in the deployment.",
                            n.id
                        );
                        let hint =
                            format!("Check the file of process `{target}` together with this one.");
                        self.report(p, n.line, Code::CallMissing, message, hint);
                    }
                    continue;
                };
                graph[i].push((j, n));
                let q = &processes[j];
                let copies = &copies_of[i];
                // In a body, `index` and `count` are those of the copy (`multi::body_calls` checks them).
                let in_body = in_bodies[i].contains(n.id.as_str());
                for key in ["in", "out"] {
                    for v in n.words(key) {
                        if in_body && (v == "index" || v == "count") {
                            continue;
                        }
                        let mine = declared(p, v).or_else(|| copies.iter().find(|d| d.name == *v));
                        let Some(mine) = mine else { continue };
                        let message = match declared(q, v) {
                            None => format!(
                                "`{v}` in `{key}=` of `{}` is not declared in process `{target}`.",
                                n.id
                            ),
                            Some(theirs) if theirs.ty != mine.ty => {
                                format!(
                                    "`{v}` is {} here but {} in process `{target}`.",
                                    mine.ty, theirs.ty
                                )
                            }
                            Some(_) => continue,
                        };
                        self.report(
                            p,
                            n.line,
                            Code::CallData,
                            message,
                            "Declare the variable with the same type on both sides.",
                        );
                    }
                }
            }
        }
        let mut color = vec![0u8; processes.len()];
        for i in 0..processes.len() {
            if color[i] == 0 {
                self.visit(i, processes, &graph, &mut color, &mut Vec::new());
            }
        }
    }

    fn visit(
        &mut self,
        i: usize,
        processes: &[Process],
        graph: &[Vec<(usize, &Node)>],
        color: &mut [u8],
        path: &mut Vec<usize>,
    ) {
        color[i] = 1;
        path.push(i);
        for &(j, call) in &graph[i] {
            match color[j] {
                0 => self.visit(j, processes, graph, color, path),
                1 => {
                    let start = path.iter().position(|&k| k == j).unwrap_or(0);
                    let cycle: Vec<&str> = path[start..]
                        .iter()
                        .chain([&j])
                        .map(|&k| processes[k].id.as_str())
                        .collect();
                    let message = format!(
                        "Call `{}` closes a cycle of calls: {}.",
                        call.id,
                        cycle.join(" -> ")
                    );
                    let hint = "Calls are inlined at deployment, so they cannot form a cycle; remove one of the calls.";
                    self.report(&processes[i], call.line, Code::CallCycle, message, hint);
                }
                _ => {}
            }
        }
        path.pop();
        color[i] = 2;
    }
}
