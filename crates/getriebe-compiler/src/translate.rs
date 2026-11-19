//! The translation of the process graphs of a bundle into deployed processes (TRANS-001, TRANS-003, TRANS-008 to
//! TRANS-016, LANG-009; boundary events, TRANS-017 to TRANS-019, in `boundary`; scopes and their cancel, TRANS-005,
//! TRANS-006, TRANS-020, TRANS-021, in `scope`; partial joins,
//! TRANS-031 to TRANS-033, in `partial_join`; inclusive gateways, TRANS-004, TRANS-025 to TRANS-027, in `inclusive`;
//! multi-instance nodes, TRANS-028 to TRANS-030, DATA-008, in `multi`): per process a net with its
//! initial counts, its capacities and its description (EXEC-001), the kind of every inbox place, and the origin of every
//! place and transition. The result is a bundle of the store
//! (`getriebe_store::deploy::Bundle`), which a store deploys as it is (STORE-013).
//!
//! The translation works on graphs that pass the checks; it relies on them (one start node per block, no edge into a
//! start node or a boundary event or out of an end node, known nodes, call targets in the bundle, no cycle of calls,
//! boundary events only at hosts that take them, a catcher for every error end, constructs of later milestones
//! rejected). It reports only what shows after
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
//! | end `e`, also with `terminate` or `error` | | `e` |
//! | sub-process `b` | `b.active` (with boundary events) | `b.entry` |
//! | call `c` | `c.exit`, `c.active` (with boundary events), and every name of the called process under `c.` | `c.entry`, `c.return` |
//! | `[loop while=…]` on `n` | `n.ran`, `n.back` | `n.again`, `n.leave` |
//! | boundary event `b` at task `t` | `b.timer`, `b.armed`, `b.done` | `b`, `b.<ids>`, `t.done.<ids>` |
//! | boundary event `b` at sub-process or call | `b.timer`, `b.armed`, `b.done` | `b` (timer and message only) |
//! | task `t` whose failure a catch-all further out catches | | `t.caught` |
//! | inclusive split `x` | `a->b.skip` per edge in a branch that can be left empty | `x.<targets>` per set of edges (`x.a+b`), `x.default`, `x.skip`; `n.skip` per node in such a branch |
//! | inclusive join `j` | `j.real`, `j.skip` | `j.<source>`, `j.<source>.skip`, `j.fire.<a>`, `j.none` |
//! | `[multi=parallel …]` on `m` | `m.k.in`, `m.k.out` (not behind a partial join), the places of copy `k` under `m.k.` | `m.split`, `m.join` (not behind a partial join), the transitions of copy `k` under `m.k.`, `m.k.skip` (count from a variable) |
//! | `[multi=sequential …]` on `m` | `m.k.in` for `k` = 1, `m.k.out` for `k` < *K*, the places of copy `k` under `m.k.` | `m.entry`, the transitions of copy `k` under `m.k.`, `m.k.skip` (count from a variable) |
//!
//! A transition that exists once per input (an incoming edge, the loop of the node, or the event-based gateway before
//! a catch) gets the id of the node the input comes from as a last part when there are several inputs, `loop` for the
//! input of its loop, for example `m.a` and `m.b`, or `check.start.s` and `check.start.loop`. The places and
//! transitions of a called process carry the id of the call as a first part, and so does the name of its messages
//! (TRANS-016); their origin keeps the node id as the file of the called process has it. The places and transitions
//! of a copy of a multi-instance node carry `m.k` in front of what the body would be named, and so do its variables
//! (DATA-008); their origin is `m`, or the node of the block of a sub-process body. A name that would be given
//! twice (two edges between the same nodes, say) gets `#2`, `#3` and so on; the names of a call itself (`c.entry`,
//! `c.exit`, `c.return`) are given before those of the called process.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod boundary;
mod inclusive;
mod multi;
mod partial_join;
mod scope;

use getriebe_core::net::{Request, Transition};
use getriebe_store::EffectSpec;
use getriebe_store::data::{DataSchema, Type as DataType, Value as DataValue, Variable};
use getriebe_store::deploy::{self, Bundle, InboxKind, NetParts, Origin};
use getriebe_store::driver::{Description, TransitionSpec};
use getriebe_store::expr::{self as store_expr, Assignment};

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

/// A copy of a multi-instance node around the nodes being translated (DATA-008): the prefix of its names (`m.k.`), the
/// name of the count of the node (`m.count`) and the body variables of the node.
#[derive(Clone)]
struct CopyOf {
    prefix: String,
    count: String,
    body: BTreeSet<String>,
    /// What conditions in the copy see besides the data of the process, as the checks do (`multi::view`): `index`
    /// (no control data), `count` (control, *K*..*K*) and the variables of copies nested in the body under their
    /// relative names.
    implicit: Vec<DataDecl>,
}

/// A process being translated, or a called process being inlined into it, or a copy of a multi-instance node in one of
/// them: its graph, the prefix of the names of its places and transitions (empty, or the ids of the calls and copies
/// followed by `.`), the prefix of the variables of its process (the ids of the calls and of the copies they lie in),
/// the prefix of their aliases (the same without the copies, DATA-009), and the copies around it, innermost last.
#[derive(Clone)]
struct Scope<'a> {
    process: &'a Process,
    prefix: String,
    vars: String,
    alias: String,
    copies: Vec<CopyOf>,
    /// The full names of all variables of the process: its declared ones and those of its copies.
    known: BTreeSet<String>,
}

impl<'a> Scope<'a> {
    /// The scope of process `p`, with `prefix` for its names and variables and `alias` for its aliases.
    fn new(p: &'a Process, prefix: String, alias: String) -> Scope<'a> {
        let mut known: BTreeSet<String> = p
            .data
            .iter()
            .map(|d| format!("{prefix}{}", d.name))
            .collect();
        known.extend(
            multi::copy_vars(p)
                .into_iter()
                .map(|d| format!("{prefix}{}", d.name)),
        );
        Scope {
            process: p,
            vars: prefix.clone(),
            prefix,
            alias,
            copies: Vec::new(),
            known,
        }
    }

    fn name(&self, local: &str) -> String {
        format!("{}{local}", self.prefix)
    }

    /// The variable that `v`, as written in the model, means here (DATA-008): inside a copy, `index`, `count` and the
    /// body variables are those of the innermost copy, and a variable of a copy nested in it is named under it.
    fn var(&self, v: &str) -> String {
        self.resolve(v)
            .unwrap_or_else(|| format!("{}{v}", self.vars))
    }

    /// The variable of a copy around this scope that `v` means, if any.
    fn resolve(&self, v: &str) -> Option<String> {
        for c in self.copies.iter().rev() {
            match v {
                "index" => return Some(format!("{}index", c.prefix)),
                "count" => return Some(c.count.clone()),
                _ if c.body.contains(v) => return Some(format!("{}{v}", c.prefix)),
                _ => {}
            }
            let nested = format!("{}{v}", c.prefix);
            if self.known.contains(&nested) {
                return Some(nested);
            }
        }
        None
    }

    /// The alias of `v` (DATA-009): the name written in the model, under the ids of the calls outside the copies.
    fn alias(&self, v: &str) -> String {
        match self.resolve(v) {
            Some(_) => v.to_string(),
            None => format!("{}{v}", self.alias),
        }
    }

    /// The data that conditions here are evaluated over when the translation enumerates them (TRANS-025): that of
    /// the innermost copy, the declared data of the process and the variables of its copies.
    fn data(&self) -> Vec<DataDecl> {
        let mut out = self
            .copies
            .last()
            .map(|c| c.implicit.clone())
            .unwrap_or_default();
        out.extend(self.process.data.iter().cloned());
        out.extend(multi::copy_vars(self.process));
        out
    }

    /// Whether `n` names a variable here, rather than a value of an enum (DATA-006).
    fn is_var(&self, n: &str) -> bool {
        self.resolve(n).is_some() || self.known.contains(&self.var(n))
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
    /// The scopes being translated, the process first (TRANS-005).
    frames: Vec<scope::Frame>,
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
            frames: Vec::new(),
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

    /// Declares the variables of the process of `sc` and of its copies (DATA-008) under the prefix of its variables.
    /// A variable that means one of the copy around the scope (the `count` of a called body is `m.count`) is not
    /// declared again.
    fn declare(&mut self, sc: &Scope) {
        for d in &sc.process.data {
            let name = format!("{}{}", sc.vars, d.name);
            if sc.var(&d.name) == name {
                self.declare_one(&name, d);
            }
        }
        for d in &multi::copy_vars(sc.process) {
            self.declare_one(&format!("{}{}", sc.vars, d.name), d);
        }
    }

    fn declare_one(&mut self, name: &str, d: &DataDecl) {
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
        self.variables.insert(name.to_string(), v);
    }

    fn process(&mut self, p: &'a Process) {
        let sc = Scope::new(p, String::new(), String::new());
        self.declare(&sc);
        self.open(&sc, None, scope::ScopeKind::Process);
        let layout = self.layout(&sc, &p.body);
        for &s in &layout.start {
            self.places[s].count += 1;
        }
        self.nodes(&sc, &p.body, &layout, &[]);
        self.close();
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
            // TRANS-008: the edge from a parallel multi-instance node to the partial join behind it has no place; the
            // copies deliver to the counters of the join (TRANS-031).
            if b.nodes[t].kind == Kind::And
                && let Some(w) = crate::check::partial_join::wait(&b.nodes[t])
                && let Some(crate::check::partial_join::Shape::Copies {
                    node,
                    copies: Some((k, _)),
                }) = crate::check::partial_join::shape(sc.process, b, t)
                && node == f
                && w < k
            {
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
            // TRANS-028, TRANS-029: the node is a split or chain of copies of its body.
            if let Some(m) = multi::multi(n, &sc.process.data) {
                let join = multi::Behind {
                    gate: joins.gate(i),
                    counters: joins.after(i).copied(),
                };
                self.multi(sc, n, &m, join, &ins, &outs);
                continue;
            }
            match n.kind {
                Kind::Start => {}
                // TRANS-008, TRANS-015, TRANS-016, TRANS-018, and terminate and error ends, TRANS-020, TRANS-006
                Kind::End => self.end(sc, n, &ins, exit),
                // TRANS-009, TRANS-010, LANG-009, with its boundary events TRANS-017
                k if k.is_handler_task() => {
                    self.task(sc, n, (&b.nodes, layout, &attached[i]), &[], &ins, &outs)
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
                // TRANS-015, with its boundary events TRANS-018
                Kind::Subprocess => {
                    let host = (&b.nodes[..], layout, &attached[i][..]);
                    self.subprocess(sc, sc, n, host, &[], &ins, &outs)
                }
                // TRANS-016, with its boundary events TRANS-018
                Kind::Call => {
                    let alias = format!("{}{}.", sc.alias, n.id);
                    let host = (&b.nodes[..], layout, &attached[i][..]);
                    self.call(sc, n, alias, None, host, &[], &ins, &outs);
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

    /// The scheme of task `n` with its boundary events (TRANS-009, TRANS-017), given as the nodes and layout of its
    /// block and their indices: a start transition per input, which also writes `entry`, and a completion that produces
    /// a token on every place of `outs`.
    fn task(
        &mut self,
        sc: &Scope,
        n: &Node,
        (nodes, layout, attached): (&[Node], &Layout, &[usize]),
        entry: &[Assignment],
        ins: &[Input],
        outs: &[usize],
    ) {
        let many = ins.len() > 1;
        let busy = self.node_place(sc, n, "busy", None);
        let result = self.node_place(sc, n, "result", Some(InboxKind::Result));
        let failure = self.node_place(sc, n, "failure", Some(InboxKind::Failure));
        let host = &self.host(sc, nodes, layout, attached);
        let spec = self.effect(sc, n);
        for input in ins {
            let mut post = vec![busy];
            post.extend(host.armed());
            let from = if many { input.from.as_str() } else { "" };
            let t = self.transition(sc, n, &["start", from], vec![input.place], post);
            t.requests = vec![Request::Effect { result, failure }];
            t.requests.extend(host.requests());
            t.spec.effects = vec![spec.clone()];
            t.spec.data = entry.to_vec();
        }
        for s in host.settles() {
            let mut pre = vec![busy, result];
            pre.extend(&s.pre);
            let t = self.transition(sc, n, &s.name(&["done"]), pre, outs.to_vec());
            t.withdraw = s.withdraw;
        }
        let task = boundary::Task {
            busy,
            result,
            failure,
        };
        self.task_boundaries(sc, host, &task);
        // TRANS-021: without a catch-all at the task, the nearest one further out catches its failure.
        if host.catch_all().is_none() {
            self.failure(sc, n, failure);
        }
    }

    /// The scheme of sub-process `n` (TRANS-015) with its boundary events (TRANS-018), given as the nodes and layout
    /// of its block and their indices: its entry transitions are named in `sc` and write `entry`, the nodes of its
    /// block are named in `inner`, and its end nodes produce a token on every place of `outs`. Its block is a scope
    /// (TRANS-005).
    #[allow(clippy::too_many_arguments)]
    fn subprocess(
        &mut self,
        sc: &Scope,
        inner: &Scope,
        n: &Node,
        (nodes, layout, attached): (&[Node], &Layout, &[usize]),
        entry: &[Assignment],
        ins: &[Input],
        outs: &[usize],
    ) {
        let many = ins.len() > 1;
        let block = n.block.as_ref().expect("a sub-process has a block");
        let host = self.host(sc, nodes, layout, attached);
        let kind = scope::ScopeKind::Subprocess {
            ends: outs.to_vec(),
        };
        let active = self.open(sc, Some((n, &host)), kind);
        let inner_layout = self.layout(inner, block);
        for input in ins {
            let from = if many { input.from.as_str() } else { "" };
            let mut post = inner_layout.start.clone();
            post.extend(active);
            post.extend(host.armed());
            let t = self.transition(sc, n, &["entry", from], vec![input.place], post);
            t.requests = host.requests();
            t.spec.data = entry.to_vec();
        }
        self.nodes(inner, block, &inner_layout, outs);
        let set = self.close();
        if let Some(active) = active {
            self.scope_boundaries(sc, &host, active, &set);
        }
    }

    /// The scheme of call activity `n` (TRANS-016), with the called process named under `<n>.`, its aliases under
    /// `alias`, and as the body of a copy of a multi-instance node with the copy `copy` around it, so that its `index`
    /// and `count` are those of the copy (DATA-008), and with its boundary events (TRANS-018) given as for a
    /// sub-process. The entry also writes `extra`, after the rest. Copies between a variable and itself are left out,
    /// and a variable of the copy that is not the called process's own is not unset. The called process is a scope
    /// (TRANS-005) that holds the exit place.
    #[allow(clippy::too_many_arguments)]
    fn call(
        &mut self,
        sc: &Scope,
        n: &Node,
        alias: String,
        layer: Option<CopyOf>,
        (nodes, layout, attached): (&[Node], &Layout, &[usize]),
        extra: &[Assignment],
        ins: &[Input],
        outs: &[usize],
    ) {
        let many = ins.len() > 1;
        let target = self.by_id[n.words("process")[0].as_str()];
        let mut callee = Scope::new(target, sc.name(&format!("{}.", n.id)), alias);
        callee.copies.extend(layer);
        self.declare(&callee);
        let host = self.host(sc, nodes, layout, attached);
        let kind = scope::ScopeKind::Call {
            ends: outs.to_vec(),
        };
        let active = self.open(sc, Some((n, &host)), kind);
        let exit_place = self.node_place(sc, n, "exit", None);
        let inner_layout = self.layout(&callee, &target.body);
        let mut entry: Vec<Assignment> = target
            .data
            .iter()
            .map(|d| callee.var(&d.name))
            .filter(|v| v.starts_with(&callee.vars))
            .map(|v| Assignment::unset(&v))
            .collect();
        let copy = |to: String, from: String| (to != from).then(|| Assignment::copy(&to, &from));
        entry.extend(
            n.words("in")
                .iter()
                .filter_map(|v| copy(callee.var(v), sc.var(v))),
        );
        entry.extend(extra.iter().cloned());
        for input in ins {
            let from = if many { input.from.as_str() } else { "" };
            let mut post = inner_layout.start.clone();
            post.extend(active);
            post.extend(host.armed());
            let t = self.transition(sc, n, &["entry", from], vec![input.place], post);
            t.requests = host.requests();
            t.spec.data = entry.clone();
        }
        // the return before the nodes of the called process, so that it keeps its name; it is the ordinary end of the
        // scope (TRANS-018)
        let (more, settle) = self.ordinary_end();
        let mut pre = vec![exit_place];
        pre.extend(more);
        let t = self.transition(sc, n, &["return"], pre, outs.to_vec());
        t.withdraw = settle;
        t.spec.data = n
            .words("out")
            .iter()
            .filter_map(|v| copy(sc.var(v), callee.var(v)))
            .collect();
        self.nodes(&callee, &target.body, &inner_layout, &[exit_place]);
        let set = self.close();
        if let Some(active) = active {
            self.scope_boundaries(sc, &host, active, &set);
        }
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
    fn effect(&mut self, sc: &Scope, n: &Node) -> EffectSpec {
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
        // DATA-009: the handler sees a variable under the name written in the model, which in a copy of a
        // multi-instance node is the plain name.
        let pairs = |key: &str| -> Vec<(String, String)> {
            n.words(key)
                .iter()
                .map(|v| (sc.var(v), sc.alias(v)))
                .collect()
        };
        let (ins, outs) = (pairs("in"), pairs("out"));
        // DATA-009: the aliases of one request differ, and a variable has one alias. Inside a copy, two names in the
        // model can mean one variable (`v` and `m.1.v`, `count` and `m.count`).
        let mut alias_of: BTreeMap<&str, &str> = BTreeMap::new();
        let mut var_of: BTreeMap<&str, &str> = BTreeMap::new();
        let clash = ins.iter().chain(&outs).any(|(v, a)| {
            *alias_of.entry(v).or_insert(a) != a.as_str()
                || *var_of.entry(a).or_insert(v) != v.as_str()
        });
        if clash {
            let message = format!(
                "Two names in `in=` or `out=` of `{}` mean one variable of its copy, or give two variables one name.",
                // a copy names its body `m.k`; the model names it `m`
                n.id.split('.').next().unwrap_or(&n.id)
            );
            self.diagnostics.push(Diagnostic {
                code: Code::Attr,
                file: sc.process.file.clone(),
                line: n.line,
                message,
                hint: "Inside a multi-instance node, write `index`, `count` and the results by their plain names, \
                       not by the names of the copy."
                    .to_string(),
            });
        }
        let (inputs, results) = (ins.into_iter().collect(), outs.into_iter().collect());
        EffectSpec {
            handler,
            attempt_limit: setting("attempts")
                .and_then(|w| w.parse().ok())
                .unwrap_or(DEFAULT_ATTEMPTS),
            lease_duration: setting("lease")
                .and_then(|w| duration_millis(&w))
                .unwrap_or(DEFAULT_LEASE),
            inputs,
            results,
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
        let writes: BTreeSet<String> = n.words("out").iter().map(|v| sc.var(v)).collect();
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

    /// The expression `e` of scope `sc` as the store evaluates it: a name of a variable is the variable it means in the
    /// scope (DATA-008), any other name a value of an enum (DATA-006).
    fn expr(&self, sc: &Scope, e: &Expr) -> store_expr::Expr {
        match e {
            Expr::Bool(b) => store_expr::Expr::Lit(DataValue::Bool(*b)),
            Expr::Int(i) => store_expr::Expr::Lit(DataValue::Int(*i)),
            Expr::Text(t) => store_expr::Expr::Lit(DataValue::Text(t.clone())),
            Expr::Name(n) if sc.is_var(n) => store_expr::Expr::Var(sc.var(n)),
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
