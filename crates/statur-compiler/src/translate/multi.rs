//! Multi-instance nodes (TRANS-028 to TRANS-030, DATA-008, DATA-009): *K* copies of the body, each the scheme of a
//! task (TRANS-009), call activity (TRANS-016) or sub-process (TRANS-015) under its own names.
//!
//! Copy *k* of node `m` names its places, transitions and variables under `m.k.`: a task copy has `m.k.busy`,
//! `m.k.start` and so on, a call copy `m.k.entry`, `m.k.exit`, `m.k.return` and the called process under `m.k.`, a
//! sub-process copy `m.k.entry` and the nodes and edges of its block under `m.k.`. Its incoming edge is the place
//! `m.k.in`, its outgoing edge `m.k.out`, and every place and transition of the copy that the node itself names keeps
//! `m` as its origin. Inside the copy, `index`, `count` and the body variables are `m.k.index`, `m.count` and `m.k.v`;
//! the handler sees them under the plain names (DATA-009).
//!
//! - **Parallel** (TRANS-028): the split `m.split` (one per incoming edge, with the id of the source as last part when
//!   there are several) consumes the incoming token, produces a token in every `m.k.in`, writes `m.count` and unsets
//!   the variables of all copies; the join `m.join` consumes a token of every `m.k.out` and produces the outgoing token.
//! - **Sequential** (TRANS-029): the entry `m.entry` does what the split does, with a token in `m.1.in` only; the
//!   outgoing edge `m.k.out` of copy *k* is the incoming edge of copy *k* + 1, and copy *K* produces the outgoing token
//!   of the node. There is no join.
//!
//! The entry of copy *k* (the start of a task, the entry of a call or sub-process) also writes `m.k.index`.
//!
//! - **Count from a variable** (TRANS-030): *K* is the upper bound of the range of the variable *v*, and the split or
//!   entry copies *v* into `m.count`, so that a later write of *v* changes nothing. A copy *k* above the lower bound
//!   *lo* starts only under the guard `m.count >= k`; otherwise `m.k.skip` (guard `m.count < k`) takes its incoming
//!   token and produces what the end of the copy would: a token in `m.k.out`, the outgoing token of the node for the
//!   last copy of a chain, or a token in the `skip` counter of a partial join behind the node. Copies up to *lo* have
//!   neither (TRANS-033). In copy *k*, `count` is at least *k*, and the sets of an inclusive split in the copy are
//!   counted over that (TRANS-025).

use std::collections::HashMap;

pub(super) use crate::check::multi::{Multi, Order, copy_vars, multi};
use crate::check::multi::{body_vars, implicit, node_copy_vars};
use statur_store::data::Value as DataValue;
use statur_store::expr::{self as store_expr, Assignment};

use super::partial_join::Counters;
use super::{Builder, CopyOf, Input, Layout, Scope};
use crate::graph::{Attr, Kind, Node, Value};

/// What a parallel multi-instance node delivers to when a partial join follows it (TRANS-031): the gate that its split
/// fills and the counters that its copies end in.
pub(super) struct Behind {
    pub gate: Option<usize>,
    pub counters: Option<Counters>,
}

impl Builder<'_> {
    /// The scheme of multi-instance node `n` with its inputs `ins`; the outgoing token goes to every place of `outs`,
    /// or, with a partial join behind the node (`join`), each copy ends in the counter `real` of the join, the split
    /// fills its gate, and there is no join of the node (TRANS-028, TRANS-031).
    pub(super) fn multi(
        &mut self,
        sc: &Scope,
        n: &Node,
        m: &Multi,
        join: Behind,
        ins: &[Input],
        outs: &[usize],
    ) {
        let many = ins.len() > 1;
        let count = sc.name(&format!("{}.count", n.id));
        // The split or entry writes the count and unsets every variable of the copies, nested ones too (DATA-008).
        let mut own = Vec::new();
        node_copy_vars(n, &sc.process.data, &sc.prefix, &mut own);
        // TRANS-030: a count from a variable is copied, so that every copy decides on the same *n*.
        let mut data = vec![match &m.var {
            Some(v) => Assignment::copy(&count, &sc.var(&v.name)),
            None => Assignment::set(
                &count,
                store_expr::Expr::Lit(DataValue::Int(i64::from(m.copies))),
            ),
        }];
        data.extend(
            own.iter()
                .filter(|d| d.name != count)
                .map(|d| Assignment::unset(&d.name)),
        );
        let ins_of: Vec<usize> = match m.order {
            Order::Parallel => (1..=m.copies)
                .map(|k| self.node_place(sc, n, &format!("{k}.in"), None))
                .collect(),
            Order::Sequential => vec![self.node_place(sc, n, "1.in", None)],
        };
        let opening = match m.order {
            Order::Parallel => "split",
            Order::Sequential => "entry",
        };
        let mut opened = ins_of.clone();
        opened.extend(join.gate);
        for input in ins {
            let from = if many { input.from.as_str() } else { "" };
            let t = self.transition(sc, n, &[opening, from], vec![input.place], opened.clone());
            t.spec.data = data.clone();
        }
        let body = body_vars(n);
        let mut ends = Vec::new();
        let mut entry = ins_of[0];
        for k in 1..=m.copies {
            let input = match m.order {
                Order::Parallel => ins_of[k as usize - 1],
                Order::Sequential => entry,
            };
            let exit = match (m.order, join.counters) {
                (Order::Sequential, _) if k == m.copies => outs.to_vec(),
                (Order::Parallel, Some(c)) => vec![c.real],
                _ => vec![self.node_place(sc, n, &format!("{k}.out"), None)],
            };
            // In copy k, `count` is at least k (TRANS-030), which the sets of an inclusive split in it are counted over.
            let mut implicit = implicit(sc.process, n);
            if let Some(c) = implicit.iter_mut().find(|d| d.name == "count") {
                c.ty = m.count_in(k);
            }
            let copy = CopyOf {
                prefix: sc.name(&format!("{}.{k}.", n.id)),
                count: count.clone(),
                body: body.clone(),
                implicit,
            };
            // TRANS-030, TRANS-033: a copy above the lower bound runs while `m.count >= k`, and is skipped otherwise;
            // the skip comes before the body, so that it keeps its name.
            let skipped = k > m.lo;
            if skipped {
                let to =
                    match (m.order, join.counters) {
                        (Order::Parallel, Some(c)) => {
                            vec![c.skip.expect(
                                "a partial join behind skippable copies has a skip counter",
                            )]
                        }
                        _ => exit.clone(),
                    };
                let t = self.transition(sc, n, &[&k.to_string(), "skip"], vec![input], to);
                t.spec.guard = Some(compare(store_expr::Op::Lt, &count, k));
            }
            let first = self.transitions.len();
            self.copy(sc, n, k, copy, input, &exit);
            if skipped {
                let guard = compare(store_expr::Op::Ge, &count, k);
                for t in &mut self.transitions[first..] {
                    if t.pre.contains(&input) {
                        t.spec.guard = Some(match t.spec.guard.take() {
                            Some(g) => store_expr::and(guard.clone(), g),
                            None => guard.clone(),
                        });
                    }
                }
            }
            if m.order == Order::Sequential {
                entry = exit[0];
            }
            ends.extend(exit);
        }
        if m.order == Order::Parallel && join.counters.is_none() {
            self.transition(sc, n, &["join"], ends, outs.to_vec());
        }
    }
}

/// The guard `count <op> k`.
fn compare(op: store_expr::Op, count: &str, k: u32) -> store_expr::Expr {
    store_expr::Expr::Binary(
        op,
        Box::new(store_expr::Expr::Var(count.to_string())),
        Box::new(store_expr::Expr::Lit(DataValue::Int(i64::from(k)))),
    )
}

impl Builder<'_> {
    /// Copy `k` of the body of node `n`, from place `input` to the places `exit`.
    fn copy(&mut self, sc: &Scope, n: &Node, k: u32, copy: CopyOf, input: usize, exit: &[usize]) {
        let (places, transitions) = (self.places.len(), self.transitions.len());
        let index = format!("{}index", copy.prefix);
        // The entry of the copy writes its index, after everything else it writes.
        let entry = [Assignment::set(
            &index,
            store_expr::Expr::Lit(DataValue::Int(i64::from(k))),
        )];
        let mut inner = sc.clone();
        inner.copies.push(copy.clone());
        // The body under the name `m.k`, with the handler of the node.
        let mut body = n.clone();
        body.id = format!("{}.{k}", n.id);
        body.attrs
            .retain(|a| !["multi", "count"].contains(&a.key.as_str()));
        if n.kind.is_handler_task() && n.attr("handler").is_none() {
            body.attrs.push(Attr {
                key: "handler".to_string(),
                value: Value::Words(vec![n.id.clone()]),
                line: n.line,
            });
        }
        let ins = [Input {
            from: String::new(),
            place: input,
            gateway: None,
        }];
        match n.kind {
            Kind::Call => {
                // The called process is named `m.k` and sees `index` and `count` of the copy (DATA-008); its aliases
                // are the plain names (DATA-009).
                // Only `index` and `count`: the nested copies of the caller are not in the called process.
                let layer = CopyOf {
                    body: Default::default(),
                    implicit: copy.implicit.iter().take(2).cloned().collect(),
                    ..copy
                };
                let alias = inner.alias.clone();
                self.call(&inner, &body, alias, Some(layer), &entry, &ins, exit);
                // The called process may declare `index` itself; in the copy it is the index of the copy.
                let decl = crate::graph::DataDecl {
                    name: index.clone(),
                    ty: crate::graph::Type::Int(Some((i64::from(k), i64::from(k)))),
                    control: false,
                    correlation: false,
                    line: n.line,
                };
                self.declare_one(&index, &decl);
            }
            Kind::Subprocess => {
                let mut block = inner.clone();
                block.prefix = format!("{}.", inner.name(&body.id));
                self.subprocess(&inner, &block, &body, &entry, &ins, exit);
            }
            _ => {
                let empty = Layout {
                    ins: Vec::new(),
                    outs: Vec::new(),
                    gateways: HashMap::new(),
                    start: Vec::new(),
                };
                self.task(&inner, &body, (&[], &empty, &[]), &entry, &ins, exit);
            }
        }
        for p in &mut self.places[places..] {
            if p.origin.node == body.id {
                p.origin.node = n.id.clone();
            }
        }
        for t in &mut self.transitions[transitions..] {
            if t.origin.node == body.id {
                t.origin.node = n.id.clone();
            }
        }
    }
}
