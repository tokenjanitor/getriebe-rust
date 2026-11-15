//! The translation of the process graphs of a bundle into deployed processes (TRANS-001, TRANS-003, TRANS-008 to
//! TRANS-016, LANG-009; boundary events at tasks, TRANS-017, TRANS-019, TRANS-021, in `boundary`; partial joins,
//! TRANS-031 to TRANS-033, in `partial_join`; inclusive gateways, TRANS-004, TRANS-025 to TRANS-027, in `inclusive`):
//! per process a net with its initial counts, its capacities and its description (EXEC-001), the kind of every inbox
//! place, and the origin of every place and transition. The result is a bundle of the store
//! (`statur_store::deploy::Bundle`), which a store deploys as it is (STORE-013).
//!
//! The translation works on graphs that pass the checks; it relies on them (one start node per block, no edge into a
//! start node or a boundary event or out of an end node, known nodes, call targets in the bundle, no cycle of calls,
//! boundary events only at task hosts, constructs of later milestones rejected). It reports only what shows after
//! inlining: two catch nodes or message boundary events of one message name that declare different variables
//! (`E-MSG-OUT`).
//!
//! # Names (TRANS-001)
//!
//! Every place and transition is named after the node it belongs to, and keeps the node, the file and the line:
//!
//! | Construct | Places | Transitions |
//! |---|---|---|
//! | edge `a -> b` | `a->b` | |
//! | task `t` | `t.busy`, `t.result`, `t.failure` | `t.start`, `t.done` |
//! | timer catch `c` | `c.waiting`, `c.timer` | `c.start`, `c.done`; `c` after an event-based gateway |
//! | message catch or receive `c` | `message "<name>"`, one per message name | `c` |
//! | exclusive gateway `x` | | `x` for a merge with one input, `x.<target>` for each edge of a split |
//! | parallel gateway `a` | | `a` |
//! | partial join `q` | `q.gate`, `q.real`, `q.late`, `q.skip` | `q`, `q.drop.real`, `q.drop.skip`, `q.<source>` per input |
//! | event-based gateway `g` | `g.waiting`, and `c.timer` for every timer catch `c` after it | `g` |
//! | end `e` | | `e` |
//! | sub-process `b` | | `b.entry` |
//! | call `c` | `c.exit`, and every name of the called process under `c.` | `c.entry`, `c.return` |
//! | `[loop while=…]` on `n` | `n.ran`, `n.back` | `n.again`, `n.leave` |
//! | boundary event `b` at task `t` | `b.timer`, `b.armed`, `b.done` | `b`, `b.<ids>`, `t.done.<ids>` |
//! | inclusive split `x` | `a->b.skip` per edge in a branch that can be left empty | `x.<targets>` per set of edges (`x.a+b`), `x.default`, `x.skip`; `n.skip` per node in such a branch |
//! | inclusive join `j` | `j.real`, `j.skip` | `j.<source>`, `j.<source>.skip`, `j.fire.<a>`, `j.none` |
//!
//! A transition that exists once per input (an incoming edge, the loop of the node, or the event-based gateway before
//! a catch) gets the id of the node the input comes from as a last part when there are several inputs, `loop` for the
//! input of its loop, for example `m.a` and `m.b`, or `check.start.s` and `check.start.loop`. The places and
//! transitions of a called process carry the id of the call as a first part, and so does the name of its messages
//! (TRANS-016); their origin keeps the node id as the file of the called process has it. A name that would be given
//! twice (two edges between the same nodes, say) gets `#2`, `#3` and so on; the names of a call itself (`c.entry`,
//! `c.exit`, `c.return`) are given before those of the called process.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod boundary;
mod inclusive;
mod partial_join;

use statur_core::net::{Request, Transition};
use statur_store::EffectSpec;
use statur_store::data::{DataSchema, Type as DataType, Value as DataValue, Variable};
use statur_store::deploy::{self, Bundle, InboxKind, NetParts, Origin};
use statur_store::driver::{Description, TransitionSpec};
use statur_store::expr::{self as store_expr, Assignment};

use crate::Source;
use crate::diag::{Code, Diagnostic};
use crate::expr::{Expr, Op};
use crate::graph::{
    Block, Cond, DataDecl, Event, Kind, Node, Process, Type, Value, duration_millis,
};

/// The attempt limit of an effect whose task and process name none (LANG-009).
pub const DEFAULT_ATTEMPTS: u32 = 3;

/// The lease duration of an effect whose task and process name none, in milliseconds (LANG-009).
pub const DEFAULT_LEASE: u64 = 60_000;

/// Translates process graphs that pass the checks into a bundle, with `sources` as its source files; a file that a
/// graph names and `sources` lack is added with an empty text. Runs the checks first and returns their diagnostics if
/// there are any; otherwise every process of `processes` becomes one compiled process of the bundle, in order.
pub fn translate(processes: &[Process], sources: &[Source<'_>]) -> Result<Bundle, Vec<Diagnostic>> {
    let diagnostics = crate::check_graphs(processes);
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    bundle(processes, sources)
}

/// `translate` for graphs that have passed the checks.
pub(crate) fn bundle(
    processes: &[Process],
    sources: &[Source<'_>],
) -> Result<Bundle, Vec<Diagnostic>> {
    let by_id: HashMap<&str, &Process> = processes.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut compiled = Vec::new();
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    for p in processes {
        let mut b = Builder::new(&by_id);
        b.process(p);
        if b.diagnostics.is_empty() {
            compiled.push(b.finish(p));
        } else {
            for d in b.diagnostics {
                if !diagnostics.contains(&d) {
                    diagnostics.push(d);
                }
            }
        }
    }
    if !diagnostics.is_empty() {
        diagnostics.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
        return Err(diagnostics);
    }
    let mut files: Vec<deploy::Source> = sources
        .iter()
        .map(|s| deploy::Source {
            path: s.file.to_string(),
            text: s.text.to_string(),
        })
        .collect();
    for p in processes {
        if !files.iter().any(|f| f.path == p.file) {
            files.push(deploy::Source {
                path: p.file.clone(),
                text: String::new(),
            });
        }
    }
    Ok(Bundle {
        sources: files,
        processes: compiled,
    })
}

struct PlaceDef {
    origin: Origin,
    inbox: Option<InboxKind>,
    count: usize,
    /// The capacity (EXEC-010, TRANS-032): 1, except for the counters of a partial join or an inclusive join.
    capacity: usize,
}

struct TransitionDef {
    origin: Origin,
    pre: Vec<usize>,
    post: Vec<usize>,
    requests: Vec<Request>,
    withdraw: Vec<usize>,
    spec: TransitionSpec,
}

/// A process being translated, or a called process being inlined into it: its graph and the prefix of its names
/// (empty, or the ids of the calls followed by `.`).
struct Scope<'a> {
    process: &'a Process,
    prefix: String,
}

impl Scope<'_> {
    fn name(&self, local: &str) -> String {
        format!("{}{local}", self.prefix)
    }

    fn declared(&self, name: &str) -> Option<&DataDecl> {
        self.process.data.iter().find(|d| d.name == name)
    }

    fn origin(&self, name: String, node: &str, line: u32) -> Origin {
        Origin {
            name,
            node: node.to_string(),
            file: self.process.file.clone(),
            line,
        }
    }
}

/// An input of a node: a place it consumes from, with the id of the node it comes from. For a catch after an
/// event-based gateway, the input is the gateway place, and `gateway` the index of the gateway node.
#[derive(Clone)]
struct Input {
    from: String,
    place: usize,
    gateway: Option<usize>,
}

/// The places of an event-based gateway: the gateway place and, per timer catch after it, its node index, its timer
/// place and its duration in milliseconds.
struct Gateway {
    place: usize,
    timers: Vec<(usize, usize, u64)>,
}

/// The places of the edges of one block and what each node consumes and produces.
struct Layout {
    ins: Vec<Vec<Input>>,
    /// The places of the outgoing edges of each node, in file order, with the index of the edge in the block.
    outs: Vec<Vec<(usize, usize)>>,
    gateways: HashMap<usize, Gateway>,
    /// The places of the edges that leave the start node.
    start: Vec<usize>,
}

struct Builder<'a> {
    by_id: &'a HashMap<&'a str, &'a Process>,
    places: Vec<PlaceDef>,
    transitions: Vec<TransitionDef>,
    names: HashSet<String>,
    /// The message place of every message name, with the variables it writes.
    messages: HashMap<String, (usize, BTreeSet<String>, String)>,
    variables: BTreeMap<String, Variable>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Builder<'a> {
    fn new(by_id: &'a HashMap<&'a str, &'a Process>) -> Builder<'a> {
        Builder {
            by_id,
            places: Vec::new(),
            transitions: Vec::new(),
            names: HashSet::new(),
            messages: HashMap::new(),
            variables: BTreeMap::new(),
            diagnostics: Vec::new(),
        }
    }

    /// `name`, or `name#2`, `name#3` and so on if it is taken.
    fn unique(&mut self, name: String) -> String {
        if self.names.insert(name.clone()) {
            return name;
        }
        (2..)
            .map(|k| format!("{name}#{k}"))
            .find(|n| self.names.insert(n.clone()))
            .expect("some suffix is free")
    }

    fn place(&mut self, origin: Origin, inbox: Option<InboxKind>) -> usize {
        let origin = Origin {
            name: self.unique(origin.name.clone()),
            ..origin
        };
        self.places.push(PlaceDef {
            origin,
            inbox,
            count: 0,
            capacity: 1,
        });
        self.places.len() - 1
    }

    /// A place of node `n`, named `<n>.<role>`.
    fn node_place(&mut self, sc: &Scope, n: &Node, role: &str, inbox: Option<InboxKind>) -> usize {
        let origin = sc.origin(sc.name(&format!("{}.{role}", n.id)), &n.id, n.line);
        self.place(origin, inbox)
    }

    /// A counter place `<n>.<role>` of node `n` with the given capacity (TRANS-032).
    fn counter(&mut self, sc: &Scope, n: &Node, role: &str, capacity: usize) -> usize {
        let place = self.node_place(sc, n, role, None);
        self.places[place].capacity = capacity;
        place
    }

    /// A transition of node `n`, named `<n>` followed by `parts` (empty parts left out), consuming one token of every
    /// place of `pre` and producing one on every place of `post`.
    fn transition(
        &mut self,
        sc: &Scope,
        n: &Node,
        parts: &[&str],
        pre: Vec<usize>,
        post: Vec<usize>,
    ) -> &mut TransitionDef {
        let mut name = n.id.clone();
        for part in parts.iter().filter(|p| !p.is_empty()) {
            name.push('.');
            name.push_str(part);
        }
        let origin = sc.origin(sc.name(&name), &n.id, n.line);
        let origin = Origin {
            name: self.unique(origin.name.clone()),
            ..origin
        };
        self.transitions.push(TransitionDef {
            origin,
            pre,
            post,
            requests: Vec::new(),
            withdraw: Vec::new(),
            spec: TransitionSpec::default(),
        });
        self.transitions.last_mut().expect("just pushed")
    }

    fn declare(&mut self, sc: &Scope) {
        for d in &sc.process.data {
            let v = match &d.ty {
                Type::Bool => Variable::new(DataType::Bool),
                Type::Int(None) => Variable::new(DataType::Int),
                Type::Int(Some((lo, hi))) => Variable::range(*lo, *hi),
                Type::Text => Variable::new(DataType::Text),
                Type::Enum(values) => Variable::values(values.iter().cloned()),
                // `list` is rejected by the checks (`E-NOT-YET`); bytes would be its stored form.
                Type::Bytes | Type::List(_) => Variable::new(DataType::Bytes),
            };
            let v = if d.control { v.control() } else { v };
            self.variables.insert(sc.name(&d.name), v);
        }
    }

    fn process(&mut self, p: &'a Process) {
        let sc = Scope {
            process: p,
            prefix: String::new(),
        };
        self.declare(&sc);
        let layout = self.layout(&sc, &p.body);
        for &s in &layout.start {
            self.places[s].count += 1;
        }
        self.nodes(&sc, &p.body, &layout, &[]);
    }

    /// The places of the edges of block `b` and of its event-based gateways (TRANS-008, TRANS-014). The edges that
    /// leave an event-based gateway get no place: the gateway place stands for them.
    fn layout(&mut self, sc: &Scope, b: &Block) -> Layout {
        let mut local: HashMap<&str, usize> = HashMap::new();
        for (i, n) in b.nodes.iter().enumerate() {
            local.entry(n.id.as_str()).or_insert(i);
        }
        let mut layout = Layout {
            ins: vec![Vec::new(); b.nodes.len()],
            outs: vec![Vec::new(); b.nodes.len()],
            gateways: HashMap::new(),
            start: Vec::new(),
        };
        for (i, g) in b.nodes.iter().enumerate() {
            if g.kind != Kind::EventGw {
                continue;
            }
            let place = self.node_place(sc, g, "waiting", None);
            layout.gateways.insert(
                i,
                Gateway {
                    place,
                    timers: Vec::new(),
                },
            );
        }
        for (k, e) in b.edges.iter().enumerate() {
            let (f, t) = (local[e.from.as_str()], local[e.to.as_str()]);
            if let Some(gw) = layout.gateways.get(&f) {
                let place = gw.place;
                let to = &b.nodes[t];
                if let Some(Event::Timer(d)) = &to.event {
                    let ms = duration_millis(d).expect("durations pass the checks");
                    let timer = self.node_place(sc, to, "timer", Some(InboxKind::Timer));
                    let gw = layout.gateways.get_mut(&f).expect("present");
                    gw.timers.push((t, timer, ms));
                }
                layout.ins[t].push(Input {
                    from: e.from.clone(),
                    place,
                    gateway: Some(f),
                });
                continue;
            }
            let name = format!("{}->{}", sc.name(&e.from), sc.name(&e.to));
            let place = self.place(sc.origin(name, &e.from, e.line), None);
            layout.ins[t].push(Input {
                from: e.from.clone(),
                place,
                gateway: None,
            });
            layout.outs[f].push((place, k));
            if b.nodes[f].kind == Kind::Start {
                layout.start.push(place);
            }
        }
        layout
    }

    /// The transitions of the nodes of block `b`; its end nodes produce a token on every place of `exit` (none at the
    /// top level of a process).
    fn nodes(&mut self, sc: &Scope, b: &Block, layout: &Layout, exit: &[usize]) {
        // The counters of the partial joins, which their openers produce into (TRANS-031).
        let joins = self.partial_joins(sc, b);
        // The boundary events of each host, which the scheme of the host builds (TRANS-017).
        let mut attached: Vec<Vec<usize>> = vec![Vec::new(); b.nodes.len()];
        for (j, n) in b.nodes.iter().enumerate() {
            if let Some(h) = &n.host
                && let Some(k) = b.nodes.iter().position(|m| &m.id == h)
            {
                attached[k].push(j);
            }
        }
        for (i, n) in b.nodes.iter().enumerate() {
            let mut ins = layout.ins[i].clone();
            let edges: Vec<usize> = layout.outs[i].iter().map(|&(p, _)| p).collect();
            let looping = match n.attr("while") {
                Some(Value::Expr(c)) => Some(c),
                _ => None,
            };
            // TRANS-012: the node runs into `ran`; from there, back to its input `back` while the condition holds.
            let mut outs = edges.clone();
            let mut back = None;
            if looping.is_some() {
                let again = self.node_place(sc, n, "back", None);
                let ran = self.node_place(sc, n, "ran", None);
                ins.push(Input {
                    from: "loop".to_string(),
                    place: again,
                    gateway: None,
                });
                outs = vec![ran];
                back = Some((ran, again));
            }
            let many = ins.len() > 1;
            let from = |input: &Input| {
                if many {
                    input.from.clone()
                } else {
                    String::new()
                }
            };
            match n.kind {
                Kind::Start => {}
                // TRANS-008, TRANS-015, TRANS-016
                Kind::End => {
                    for input in &ins {
                        self.transition(sc, n, &[&from(input)], vec![input.place], exit.to_vec());
                    }
                }
                // TRANS-009, TRANS-010, LANG-009, with its boundary events TRANS-017
                k if k.is_handler_task() => {
                    let busy = self.node_place(sc, n, "busy", None);
                    let result = self.node_place(sc, n, "result", Some(InboxKind::Result));
                    let failure = self.node_place(sc, n, "failure", Some(InboxKind::Failure));
                    let host = self.host(sc, &b.nodes, layout, &attached[i]);
                    let spec = self.effect(sc, n);
                    for input in &ins {
                        let mut post = vec![busy];
                        post.extend(host.armed());
                        let t = self.transition(
                            sc,
                            n,
                            &["start", &from(input)],
                            vec![input.place],
                            post,
                        );
                        t.requests = vec![Request::Effect { result, failure }];
                        t.requests.extend(host.requests());
                        t.spec.effects = vec![spec.clone()];
                    }
                    for s in host.settles() {
                        let mut pre = vec![busy, result];
                        pre.extend(&s.pre);
                        let t = self.transition(sc, n, &s.name(&["done"]), pre, outs.clone());
                        t.withdraw = s.withdraw;
                    }
                    let task = boundary::Task {
                        busy,
                        result,
                        failure,
                    };
                    self.task_boundaries(sc, &host, &task);
                }
                // TRANS-013, TRANS-014
                Kind::Catch | Kind::Receive => match &n.event {
                    Some(Event::Timer(d)) => {
                        let normal: Vec<&Input> =
                            ins.iter().filter(|i| i.gateway.is_none()).collect();
                        if !normal.is_empty() {
                            let ms = duration_millis(d).expect("durations pass the checks");
                            let waiting = self.node_place(sc, n, "waiting", None);
                            let timer = self.node_place(sc, n, "timer", Some(InboxKind::Timer));
                            for input in normal {
                                let t = self.transition(
                                    sc,
                                    n,
                                    &["start", &from(input)],
                                    vec![input.place],
                                    vec![waiting],
                                );
                                t.requests = vec![Request::Timer {
                                    place: timer,
                                    duration: ms,
                                }];
                            }
                            self.transition(sc, n, &["done"], vec![waiting, timer], outs.clone());
                        }
                        for input in ins.iter().filter(|i| i.gateway.is_some()) {
                            let gw = &layout.gateways[&input.gateway.expect("filtered")];
                            let own = gw
                                .timers
                                .iter()
                                .find(|&&(c, _, _)| c == i)
                                .map(|&(_, p, _)| p);
                            let others = self.withdrawn(gw, i);
                            let own = own.expect("a timer catch after a gateway has a timer place");
                            let t = self.transition(
                                sc,
                                n,
                                &[&from(input)],
                                vec![input.place, own],
                                outs.clone(),
                            );
                            t.withdraw = others;
                        }
                    }
                    _ => {
                        let message = self.message(sc, n);
                        for input in &ins {
                            let withdraw = match input.gateway {
                                Some(g) => self.withdrawn(&layout.gateways[&g], i),
                                None => Vec::new(),
                            };
                            let t = self.transition(
                                sc,
                                n,
                                &[&from(input)],
                                vec![input.place, message],
                                outs.clone(),
                            );
                            t.withdraw = withdraw;
                        }
                    }
                },
                // TRANS-003
                Kind::Xor => {
                    let out_edges: Vec<(usize, &crate::graph::Edge)> = layout.outs[i]
                        .iter()
                        .map(|&(p, k)| (p, &b.edges[k]))
                        .collect();
                    let conditions: Vec<store_expr::Expr> = out_edges
                        .iter()
                        .filter_map(|(_, e)| match &e.cond {
                            Cond::When(c) => Some(self.expr(sc, c)),
                            _ => None,
                        })
                        .collect();
                    let split = out_edges.len() > 1;
                    for input in &ins {
                        let mut earlier = 0;
                        for &(place, e) in &out_edges {
                            let guard = match &e.cond {
                                Cond::Always => None,
                                Cond::When(_) => {
                                    let g = conditions[..earlier]
                                        .iter()
                                        .fold(conditions[earlier].clone(), |g, c| {
                                            store_expr::and(g, store_expr::not(c.clone()))
                                        });
                                    earlier += 1;
                                    Some(g)
                                }
                                Cond::Default => conditions
                                    .iter()
                                    .map(|c| store_expr::not(c.clone()))
                                    .reduce(store_expr::and),
                            };
                            let target = if split { e.to.as_str() } else { "" };
                            let t = self.transition(
                                sc,
                                n,
                                &[target, &from(input)],
                                vec![input.place],
                                vec![place],
                            );
                            t.spec.guard = guard;
                        }
                    }
                }
                // TRANS-011, and the partial join of TRANS-031
                Kind::And => match joins.of(i) {
                    Some(c) => self.partial_join(sc, n, &ins, c, outs.clone()),
                    None => {
                        let pre = ins.iter().map(|i| i.place).collect();
                        let mut post = outs.clone();
                        post.extend(joins.gate(i));
                        self.transition(sc, n, &[], pre, post);
                    }
                },
                // TRANS-014
                Kind::EventGw => {
                    let gw = &layout.gateways[&i];
                    let (place, timers) = (gw.place, gw.timers.clone());
                    for input in &ins {
                        let t =
                            self.transition(sc, n, &[&from(input)], vec![input.place], vec![place]);
                        t.requests = timers
                            .iter()
                            .map(|&(_, place, duration)| Request::Timer { place, duration })
                            .collect();
                    }
                }
                // TRANS-015
                Kind::Subprocess => {
                    let inner = n.block.as_ref().expect("a sub-process has a block");
                    let inner_layout = self.layout(sc, inner);
                    for input in &ins {
                        self.transition(
                            sc,
                            n,
                            &["entry", &from(input)],
                            vec![input.place],
                            inner_layout.start.clone(),
                        );
                    }
                    self.nodes(sc, inner, &inner_layout, &outs);
                }
                // TRANS-016
                Kind::Call => {
                    let target = self.by_id[n.words("process")[0].as_str()];
                    let callee = Scope {
                        process: target,
                        prefix: sc.name(&format!("{}.", n.id)),
                    };
                    self.declare(&callee);
                    let exit_place = self.node_place(sc, n, "exit", None);
                    let inner_layout = self.layout(&callee, &target.body);
                    let mut entry: Vec<Assignment> = target
                        .data
                        .iter()
                        .map(|d| Assignment::unset(&callee.name(&d.name)))
                        .collect();
                    entry.extend(
                        n.words("in")
                            .iter()
                            .map(|v| Assignment::copy(&callee.name(v), &sc.name(v))),
                    );
                    for input in &ins {
                        let t = self.transition(
                            sc,
                            n,
                            &["entry", &from(input)],
                            vec![input.place],
                            inner_layout.start.clone(),
                        );
                        t.spec.data = entry.clone();
                    }
                    // the return before the nodes of the called process, so that it keeps its name
                    let t = self.transition(sc, n, &["return"], vec![exit_place], outs.clone());
                    t.spec.data = n
                        .words("out")
                        .iter()
                        .map(|v| Assignment::copy(&sc.name(v), &callee.name(v)))
                        .collect();
                    self.nodes(&callee, &target.body, &inner_layout, &[exit_place]);
                }
                // Built with its host.
                Kind::Boundary => {}
                // Built with its block, after the other nodes (TRANS-025 to TRANS-027).
                Kind::Or => {}
                // Rejected by the checks (`E-NOT-YET`): throw and event sub-process.
                _ => {}
            }
            if let (Some(c), Some((ran, again))) = (looping, back) {
                let c = self.expr(sc, c);
                let t = self.transition(sc, n, &["again"], vec![ran], vec![again]);
                t.spec.guard = Some(c.clone());
                let t = self.transition(sc, n, &["leave"], vec![ran], edges);
                t.spec.guard = Some(store_expr::not(c));
            }
        }
        self.inclusive(sc, b, layout);
    }

    /// The timer places of the gateway `gw` that a catch at node `catch` withdraws: those of every other timer catch.
    fn withdrawn(&self, gw: &Gateway, catch: usize) -> Vec<usize> {
        gw.timers
            .iter()
            .filter(|&&(c, _, _)| c != catch)
            .map(|&(_, p, _)| p)
            .collect()
    }

    /// The effect spec of task `n` (TRANS-009, LANG-009): handler, input and result variables, and the attempt limit
    /// and lease duration of the task, else of the `effects` declaration of its process, else the defaults.
    fn effect(&self, sc: &Scope, n: &Node) -> EffectSpec {
        let setting = |key: &str| -> Option<String> {
            match n.words(key) {
                [w] => Some(w.clone()),
                _ => sc
                    .process
                    .effects
                    .iter()
                    .find(|a| a.key == key)
                    .and_then(|a| match &a.value {
                        Value::Words(w) if w.len() == 1 => Some(w[0].clone()),
                        _ => None,
                    }),
            }
        };
        let handler = match n.words("handler") {
            [h] => h.clone(),
            _ => n.id.clone(),
        };
        // DATA-009: outside a copy of a multi-instance node, the handler sees a variable under its own name.
        let vars = |key: &str| {
            n.words(key)
                .iter()
                .map(|v| (sc.name(v), sc.name(v)))
                .collect::<BTreeMap<_, _>>()
        };
        EffectSpec {
            handler,
            attempt_limit: setting("attempts")
                .and_then(|w| w.parse().ok())
                .unwrap_or(DEFAULT_ATTEMPTS),
            lease_duration: setting("lease")
                .and_then(|w| duration_millis(&w))
                .unwrap_or(DEFAULT_LEASE),
            inputs: vars("in"),
            results: vars("out"),
        }
    }

    /// The message place of the message name of catch, receive or message boundary node `n` (TRANS-013, TRANS-017),
    /// named under the prefix of its scope (TRANS-016), with the `out` variables of `n` as the variables a message
    /// writes (DATA-007).
    fn message(&mut self, sc: &Scope, n: &Node) -> usize {
        let Some(Event::Message(local)) = &n.event else {
            unreachable!("a catch without a timer and a message boundary event have a message");
        };
        let name = sc.name(local);
        let writes: BTreeSet<String> = n.words("out").iter().map(|v| sc.name(v)).collect();
        if let Some((place, theirs, first)) = self.messages.get(&name) {
            if *theirs != writes {
                let message = format!(
                    "`{}` takes out={} from message `{name}`, but `{first}` takes out={}.",
                    sc.name(&n.id),
                    writes.iter().cloned().collect::<Vec<_>>().join(","),
                    theirs.iter().cloned().collect::<Vec<_>>().join(",")
                );
                self.diagnostics.push(Diagnostic {
                    code: Code::MsgOut,
                    file: sc.process.file.clone(),
                    line: n.line,
                    message,
                    hint: "All catch nodes and message boundary events of one message name declare the same `out` \
                           variables; the messages of a called process are named under the id of the call."
                        .to_string(),
                });
            }
            return *place;
        }
        let origin = sc.origin(format!("message \"{name}\""), &n.id, n.line);
        let place = self.place(
            origin,
            Some(InboxKind::Message {
                name: name.clone(),
                writes: writes.clone(),
            }),
        );
        self.messages.insert(name, (place, writes, sc.name(&n.id)));
        place
    }

    /// The expression `e` of scope `sc` as the store evaluates it: a declared name is a variable under the prefix of
    /// the scope, any other name a value of an enum (DATA-006).
    fn expr(&self, sc: &Scope, e: &Expr) -> store_expr::Expr {
        match e {
            Expr::Bool(b) => store_expr::Expr::Lit(DataValue::Bool(*b)),
            Expr::Int(i) => store_expr::Expr::Lit(DataValue::Int(*i)),
            Expr::Text(t) => store_expr::Expr::Lit(DataValue::Text(t.clone())),
            Expr::Name(n) if sc.declared(n).is_some() => store_expr::Expr::Var(sc.name(n)),
            Expr::Name(n) => store_expr::Expr::Lit(DataValue::Text(n.clone())),
            Expr::Not(x) => store_expr::not(self.expr(sc, x)),
            Expr::Binary(op, l, r) => {
                let op = match op {
                    Op::Eq => store_expr::Op::Eq,
                    Op::Ne => store_expr::Op::Ne,
                    Op::Lt => store_expr::Op::Lt,
                    Op::Le => store_expr::Op::Le,
                    Op::Gt => store_expr::Op::Gt,
                    Op::Ge => store_expr::Op::Ge,
                    Op::And => store_expr::Op::And,
                    Op::Or => store_expr::Op::Or,
                };
                store_expr::Expr::Binary(op, Box::new(self.expr(sc, l)), Box::new(self.expr(sc, r)))
            }
        }
    }

    fn finish(self, p: &Process) -> deploy::Process {
        let places = self.places.len();
        let row = |ps: &[usize]| {
            let mut v = vec![0; places];
            for &q in ps {
                v[q] += 1;
            }
            v
        };
        let inbox: BTreeMap<usize, InboxKind> = self
            .places
            .iter()
            .enumerate()
            .filter_map(|(i, d)| d.inbox.clone().map(|k| (i, k)))
            .collect();
        let transitions = self
            .transitions
            .iter()
            .map(|t| Transition {
                pre: row(&t.pre),
                post: row(&t.post),
                requests: t.requests.clone(),
                withdraw: t.withdraw.clone(),
            })
            .collect();
        deploy::Process {
            name: p.id.clone(),
            source: p.file.clone(),
            net: NetParts {
                places,
                inbox: inbox.keys().copied().collect(),
                transitions,
            },
            counts: self.places.iter().map(|d| d.count).collect(),
            capacities: self.places.iter().map(|d| d.capacity).collect(),
            description: Description {
                schema: DataSchema {
                    variables: self.variables,
                    limits: Default::default(),
                },
                transitions: self.transitions.iter().map(|t| t.spec.clone()).collect(),
            },
            inbox,
            places: self.places.into_iter().map(|d| d.origin).collect(),
            transitions: self.transitions.into_iter().map(|t| t.origin).collect(),
        }
    }
}
