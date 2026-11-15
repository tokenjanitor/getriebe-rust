//! Inclusive gateways (LANG-021, TRANS-004): the blocks that `or` splits and joins form, the rules for what stands in
//! their branches (`E-OR-BLOCK`), their width (`E-OR-WIDE`) and cycles (`E-OR-CYCLE`), and the sets of conditions of a
//! split that can hold together (TRANS-025).
//!
//! The analysis of a block ([`analyse`]) is shared with the translation, which builds the dead-path elimination from
//! it and relies on the checks having passed.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::{Checker, MAX_COMBINATIONS};
use crate::diag::Code;
use crate::expr::{self, Expr, Val};
use crate::graph::{Block, DataDecl, Kind, Node, Process, Type};

/// The most outgoing edges an inclusive split may have (LANG-021): its transitions grow as 2 to the width.
pub(crate) const MAX_WIDTH: usize = 5;

/// One inclusive block of a graph block (TRANS-004), with node and edge indexes into the graph block.
pub(crate) struct OrBlock {
    pub split: usize,
    pub join: usize,
    /// The edges of each branch, in the order of the outgoing edges of the split, at any depth: from the edge that
    /// leaves the split to the one that enters the join, with those inside nested `and` and `or` blocks (TRANS-026).
    pub branches: Vec<Vec<usize>>,
    /// Every node that lies in a branch, at any depth, nested gateways included.
    pub nodes: Vec<usize>,
    /// Whether the block lies in a branch of another inclusive block.
    pub nested: bool,
}

/// What breaks an inclusive block: the node it shows at, and a sentence about it.
pub(crate) struct Fault {
    pub node: usize,
    pub message: String,
}

/// The inclusive blocks of a graph block and what breaks the others, with the edges of every node.
pub(crate) struct Analysis {
    pub blocks: Vec<OrBlock>,
    pub faults: Vec<Fault>,
    /// The incoming and outgoing edges of every node, as indexes into the edges of the block, in file order. Edges
    /// that name an unknown node are left out.
    pub ins: Vec<Vec<usize>>,
    pub outs: Vec<Vec<usize>>,
}

/// The nodes and edges of the branches walked so far.
#[derive(Default)]
struct Walk {
    edges: Vec<usize>,
    nodes: Vec<usize>,
    /// The inclusive splits met inside the branches: they are nested.
    splits: Vec<usize>,
}

struct Graph<'b> {
    b: &'b Block,
    ins: Vec<Vec<usize>>,
    outs: Vec<Vec<usize>>,
    target: Vec<usize>,
    hosts: Vec<bool>,
}

/// Whether node `n` carries `loop` or multi-instance attributes.
fn repeats(n: &Node) -> bool {
    ["loop", "while", "multi", "count", "over"]
        .iter()
        .any(|k| n.attr(k).is_some())
}

impl Graph<'_> {
    fn node(&self, i: usize) -> &Node {
        &self.b.nodes[i]
    }

    /// The single outgoing edge of `i`, if it has exactly one.
    fn single_out(&self, i: usize) -> Option<usize> {
        match self.outs[i].as_slice() {
            [e] => Some(*e),
            _ => None,
        }
    }

    /// Walks the branches of the split `s`, which a join of kind `closer` closes, and returns the join.
    fn block(
        &self,
        s: usize,
        closer: Kind,
        w: &mut Walk,
        seen: &mut HashSet<usize>,
        reached: &mut HashSet<usize>,
    ) -> Result<(usize, Vec<Vec<usize>>), Fault> {
        let split = &self.node(s).id;
        let mut join: Option<usize> = None;
        let mut branches = Vec::new();
        for &e in &self.outs[s] {
            let first = w.edges.len();
            let j = self.branch(e, s, closer, w, seen, reached)?;
            branches.push(w.edges[first..].to_vec());
            match join {
                None => join = Some(j),
                Some(first) if first != j => {
                    let message = format!(
                        "The branches of `{split}` end at `{}` and at `{}`, not at one join.",
                        self.node(first).id,
                        self.node(j).id
                    );
                    return Err(Fault { node: j, message });
                }
                Some(_) => {}
            }
        }
        let j = join.expect("a split has outgoing edges");
        if self.ins[j].len() != self.outs[s].len() {
            let message = format!(
                "`{}` joins {} edges, but `{split}` opens {} branches: an edge enters the block from outside.",
                self.node(j).id,
                self.ins[j].len(),
                self.outs[s].len()
            );
            return Err(Fault { node: j, message });
        }
        Ok((j, branches))
    }

    /// Walks the branch that starts with edge `e` of split `s` up to the join of kind `closer` that ends it.
    fn branch(
        &self,
        mut e: usize,
        s: usize,
        closer: Kind,
        w: &mut Walk,
        seen: &mut HashSet<usize>,
        reached: &mut HashSet<usize>,
    ) -> Result<usize, Fault> {
        let split = &self.node(s).id;
        loop {
            w.edges.push(e);
            let y = self.target[e];
            let n = self.node(y);
            let (ins, outs) = (self.ins[y].len(), self.outs[y].len());
            let fault = |why: &str| Fault {
                node: y,
                message: format!("`{}` in a branch of `{split}` {why}.", n.id),
            };
            if matches!(n.kind, Kind::Or | Kind::And) && ins >= 2 {
                if n.kind == Kind::Or {
                    reached.insert(y);
                }
                if n.kind != closer {
                    let what = if closer == Kind::Or {
                        "is a join that closes no block in the branch"
                    } else {
                        "is an inclusive join inside an `and` block"
                    };
                    return Err(fault(what));
                }
                if n.attr("wait").is_some() {
                    return Err(fault("is a partial join"));
                }
                return Ok(y);
            }
            if !seen.insert(y) {
                return Err(fault("is reached twice"));
            }
            if ins != 1 {
                return Err(fault("has another incoming edge from outside the branch"));
            }
            let next = match n.kind {
                Kind::Or | Kind::And if outs >= 2 => {
                    if n.kind == Kind::Or {
                        w.splits.push(y);
                    }
                    w.nodes.push(y);
                    let (j, _) = self.block(y, n.kind, w, seen, reached)?;
                    w.nodes.push(j);
                    seen.insert(j);
                    match self.single_out(j) {
                        Some(e) => e,
                        None => {
                            return Err(Fault {
                                node: j,
                                message: format!(
                                    "`{}` in a branch of `{split}` has no single outgoing edge.",
                                    self.node(j).id
                                ),
                            });
                        }
                    }
                }
                k if k.is_handler_task() || k == Kind::Receive => {
                    if self.hosts[y] {
                        return Err(fault("has boundary events"));
                    }
                    if repeats(n) {
                        return Err(fault("loops or has multiple instances"));
                    }
                    w.nodes.push(y);
                    match self.single_out(y) {
                        Some(e) => e,
                        None => return Err(fault("has more than one outgoing edge")),
                    }
                }
                _ => {
                    let what = match n.kind {
                        Kind::Xor => "an exclusive gateway",
                        Kind::EventGw => "an event-based gateway",
                        Kind::Call => "a call activity",
                        Kind::Subprocess | Kind::EventSubprocess => "a sub-process",
                        Kind::End => "an end node",
                        Kind::And | Kind::Or => "a gateway with one outgoing edge",
                        _ => "an event",
                    };
                    return Err(fault(&format!(
                        "is {what}, which an inclusive block does not take"
                    )));
                }
            };
            e = next;
        }
    }
}

/// The inclusive blocks of graph block `b` (TRANS-004), outer blocks before those nested in their branches. Every `or` split is walked: its branches must consist of
/// tasks without boundary events, loops and multiple instances, `and` blocks without `wait` and nested `or` blocks,
/// and end at one `or` join that has no other incoming edge. A split that fails gives a fault, and so does an `or` join
/// that no split reaches and an `or` gateway that neither splits nor joins.
pub(crate) fn analyse(b: &Block) -> Analysis {
    let mut local: HashMap<&str, usize> = HashMap::new();
    for (i, n) in b.nodes.iter().enumerate() {
        local.entry(n.id.as_str()).or_insert(i);
    }
    let mut g = Graph {
        b,
        ins: vec![Vec::new(); b.nodes.len()],
        outs: vec![Vec::new(); b.nodes.len()],
        target: vec![usize::MAX; b.edges.len()],
        hosts: vec![false; b.nodes.len()],
    };
    for (k, e) in b.edges.iter().enumerate() {
        if let (Some(&f), Some(&t)) = (local.get(e.from.as_str()), local.get(e.to.as_str())) {
            g.outs[f].push(k);
            g.ins[t].push(k);
            g.target[k] = t;
        }
    }
    for n in &b.nodes {
        if let Some(&h) = n.host.as_deref().and_then(|h| local.get(h)) {
            g.hosts[h] = true;
        }
    }

    let mut blocks = Vec::new();
    let mut faults = Vec::new();
    let mut nested = HashSet::new();
    let mut reached = HashSet::new();
    for (s, n) in b.nodes.iter().enumerate() {
        if n.kind != Kind::Or || g.outs[s].len() < 2 || g.ins[s].len() >= 2 {
            continue;
        }
        let mut w = Walk::default();
        let mut seen = HashSet::from([s]);
        match g.block(s, Kind::Or, &mut w, &mut seen, &mut reached) {
            Ok((join, branches)) => {
                nested.extend(w.splits.iter().copied());
                blocks.push(OrBlock {
                    split: s,
                    join,
                    branches,
                    nodes: w.nodes,
                    nested: false,
                });
            }
            Err(f) => {
                faults.push(f);
                // The joins after a split that breaks are no orphans: the fault of the split says what is wrong.
                let mut stack = vec![s];
                let mut after = HashSet::new();
                while let Some(i) = stack.pop() {
                    for &k in &g.outs[i] {
                        if after.insert(g.target[k]) {
                            stack.push(g.target[k]);
                        }
                    }
                }
                reached.extend(after.into_iter().filter(|&i| b.nodes[i].kind == Kind::Or));
            }
        }
    }
    for blk in &mut blocks {
        blk.nested = nested.contains(&blk.split);
    }
    // outer blocks before the blocks nested in their branches
    let depth: Vec<usize> = blocks
        .iter()
        .map(|blk| {
            blocks
                .iter()
                .filter(|a| a.nodes.contains(&blk.split))
                .count()
        })
        .collect();
    let mut keyed: Vec<(usize, OrBlock)> = depth.into_iter().zip(blocks).collect();
    keyed.sort_by_key(|(d, _)| *d);
    let blocks: Vec<OrBlock> = keyed.into_iter().map(|(_, blk)| blk).collect();
    for (i, n) in b.nodes.iter().enumerate() {
        if n.kind != Kind::Or {
            continue;
        }
        let (ins, outs) = (g.ins[i].len(), g.outs[i].len());
        let message = if ins >= 2 && outs < 2 && !reached.contains(&i) {
            format!(
                "Inclusive join `{}` closes the block of no `or` split.",
                n.id
            )
        } else if ins < 2 && outs < 2 && !faults.iter().any(|f| f.node == i) {
            format!("Inclusive gateway `{}` neither splits nor joins.", n.id)
        } else {
            continue;
        };
        faults.push(Fault { node: i, message });
    }
    Analysis {
        blocks,
        faults,
        ins: g.ins,
        outs: g.outs,
    }
}

/// Whether each node of block `b` lies on a cycle of the block (LANG-020): a path of edges leads from it back to it,
/// also through the boundary events of a node, or it has `loop`.
fn cyclic(b: &Block) -> Vec<bool> {
    let local: HashMap<&str, usize> = b
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .rev()
        .collect();
    let mut next: Vec<Vec<usize>> = vec![Vec::new(); b.nodes.len()];
    for e in &b.edges {
        if let (Some(&f), Some(&t)) = (local.get(e.from.as_str()), local.get(e.to.as_str())) {
            next[f].push(t);
        }
    }
    for (j, n) in b.nodes.iter().enumerate() {
        if let Some(&h) = n.host.as_deref().and_then(|h| local.get(h)) {
            next[h].push(j);
        }
    }
    (0..b.nodes.len())
        .map(|i| {
            if b.nodes[i].attr("loop").is_some() {
                return true;
            }
            let mut seen = vec![false; b.nodes.len()];
            let mut stack = next[i].clone();
            while let Some(j) = stack.pop() {
                if j == i {
                    return true;
                }
                if !std::mem::replace(&mut seen[j], true) {
                    stack.extend(&next[j]);
                }
            }
            false
        })
        .collect()
}

/// Why the nodes of a block lie on a cycle as a whole: the sub-process that holds it does, or a call of its process
/// does; `None` if neither.
type Context = Option<String>;

/// The values of a control variable that the enumeration of LANG-005 tries; `None` for any other variable.
fn domain(d: &DataDecl) -> Option<Vec<Val>> {
    if !d.control {
        return None;
    }
    match &d.ty {
        Type::Bool => Some(vec![Val::Bool(false), Val::Bool(true)]),
        Type::Int(Some((lo, hi)))
            if lo <= hi && i128::from(*hi) - i128::from(*lo) < MAX_COMBINATIONS as i128 =>
        {
            Some((*lo..=*hi).map(Val::Int).collect())
        }
        Type::Enum(values) => Some(values.iter().cloned().map(Val::Text).collect()),
        _ => None,
    }
}

/// The sets of the conditions of an inclusive split over the data `data` that can hold together (TRANS-025), as bit masks
/// over `conditions` in order (bit *i* for condition *i*); 0 is the case in which none holds. Conditions that read
/// only control data are evaluated for every combination of the values of the variables they read, as LANG-005 does;
/// a condition that reads other data, and every condition above `MAX_COMBINATIONS` combinations, can hold or not in
/// any case.
pub(crate) fn sets(data: &[DataDecl], conditions: &[&Expr]) -> BTreeSet<u32> {
    let mut controlled = Vec::new();
    let mut free = 0u32;
    let mut vars: Vec<(&str, Vec<Val>)> = Vec::new();
    for (i, c) in conditions.iter().enumerate() {
        let read = expr::variables(c, data);
        let domains: Option<Vec<(&str, Vec<Val>)>> = read
            .iter()
            .map(|v| {
                data.iter()
                    .find(|d| d.name == *v)
                    .and_then(domain)
                    .map(|d| (*v, d))
            })
            .collect();
        match domains {
            Some(ds) => {
                controlled.push(i);
                for (v, d) in ds {
                    if !vars.iter().any(|(w, _)| *w == v) {
                        vars.push((v, d));
                    }
                }
            }
            None => free |= 1 << i,
        }
    }
    let size = vars
        .iter()
        .fold(1u128, |s, (_, d)| s.saturating_mul(d.len() as u128));
    if size > MAX_COMBINATIONS {
        controlled.clear();
        vars.clear();
        free = (1 << conditions.len()) - 1;
    }
    let mut masks = BTreeSet::new();
    let mut index = vec![0usize; vars.len()];
    loop {
        let env: Vec<(&str, Val)> = vars
            .iter()
            .zip(&index)
            .map(|((v, d), &k)| (*v, d[k].clone()))
            .collect();
        let fixed = controlled
            .iter()
            .filter(|&&i| expr::eval(conditions[i], &env) == Val::Bool(true))
            .fold(0u32, |m, &i| m | 1 << i);
        // every subset of the free conditions
        let mut sub = free;
        loop {
            masks.insert(fixed | sub);
            if sub == 0 {
                break;
            }
            sub = (sub - 1) & free;
        }
        let mut k = 0;
        loop {
            if k == index.len() {
                return masks;
            }
            index[k] += 1;
            if index[k] < vars[k].1.len() {
                break;
            }
            index[k] = 0;
            k += 1;
        }
    }
}

impl<'a> Checker<'a> {
    /// LANG-021, TRANS-004: the inclusive blocks of every process of the bundle, with the width of their splits and
    /// whether they lie on a cycle, also through an enclosing sub-process or a call (LANG-020).
    pub(super) fn inclusive(&mut self, processes: &'a [Process]) {
        // The processes that a call on a cycle runs, with the reason.
        let mut called: HashMap<&str, String> = HashMap::new();
        loop {
            let before = called.len();
            for p in processes {
                let context = called.get(p.id.as_str()).cloned();
                let mut calls = Vec::new();
                calls_on_cycles(p, &p.body, &context, &mut calls);
                for (target, why) in calls {
                    called.entry(target).or_insert(why);
                }
            }
            if called.len() == before {
                break;
            }
        }
        for p in processes {
            let context = called.get(p.id.as_str()).cloned();
            self.inclusive_block(p, &p.body, &context);
        }
    }

    fn inclusive_block(&mut self, p: &Process, b: &Block, context: &Context) {
        let analysis = analyse(b);
        let on_cycle = cyclic(b);
        let mut reported = HashSet::new();
        for f in &analysis.faults {
            if reported.insert((f.node, f.message.clone())) {
                let hint = "The branches of an inclusive block hold tasks without boundary events and loops, \
                            `and` blocks without `wait` and nested `or` blocks, and end at one `or` join.";
                self.report(
                    p,
                    b.nodes[f.node].line,
                    Code::OrBlock,
                    f.message.clone(),
                    hint,
                );
            }
        }
        for (i, n) in b.nodes.iter().enumerate() {
            if n.kind != Kind::Or {
                continue;
            }
            if analysis.outs[i].len() > MAX_WIDTH && analysis.ins[i].len() < 2 {
                let message = format!(
                    "Inclusive split `{}` has {} outgoing edges, more than {MAX_WIDTH}.",
                    n.id,
                    analysis.outs[i].len()
                );
                let hint = "Use fewer branches, or nest an `or` block in a branch.";
                self.report(p, n.line, Code::OrWide, message, hint);
            }
            let why = if on_cycle[i] {
                Some(format!("Inclusive gateway `{}` lies on a cycle.", n.id))
            } else {
                context
                    .as_ref()
                    .map(|c| format!("Inclusive gateway `{}` lies on a cycle, since {c}.", n.id))
            };
            if let Some(message) = why {
                let hint = "An inclusive block is translated by dead-path elimination, which works only outside \
                            cycles; move the block out of the cycle, or use `xor` gateways.";
                self.report(p, n.line, Code::OrCycle, message, hint);
            }
        }
        // a node that breaks a block and lies on a cycle itself
        for f in &analysis.faults {
            let n = &b.nodes[f.node];
            if on_cycle[f.node] && n.kind != Kind::Or && context.is_none() {
                let message = format!("`{}` in an inclusive block lies on a cycle.", n.id);
                let hint = "An inclusive block is translated by dead-path elimination, which works only outside \
                            cycles; move the block out of the cycle, or use `xor` gateways.";
                if reported.insert((f.node, message.clone())) {
                    self.report(p, n.line, Code::OrCycle, message, hint);
                }
            }
        }
        for (i, n) in b.nodes.iter().enumerate() {
            if let Some(inner) = &n.block {
                let inner_context = match context {
                    Some(c) => Some(c.clone()),
                    None if on_cycle[i] => Some(format!(
                        "sub-process `{}`, which holds it, lies on one",
                        n.id
                    )),
                    None => None,
                };
                self.inclusive_block(p, inner, &inner_context);
            }
        }
    }
}

/// The call activities of block `b` of process `p`, at any depth, that run on a cycle, with their target and why.
fn calls_on_cycles<'p>(
    p: &'p Process,
    b: &'p Block,
    context: &Context,
    out: &mut Vec<(&'p str, String)>,
) {
    let on_cycle = cyclic(b);
    for (i, n) in b.nodes.iter().enumerate() {
        let here = match (context, on_cycle[i], n.kind) {
            (Some(c), _, _) => Some(c.clone()),
            (None, true, Kind::Call) => Some(format!(
                "call `{}` of process `{}`, which runs this process, lies on one",
                n.id, p.id
            )),
            (None, true, _) => Some(format!(
                "sub-process `{}`, which holds it, lies on one",
                n.id
            )),
            (None, false, _) => None,
        };
        if let (Kind::Call, Some(why), [target]) = (n.kind, &here, n.words("process")) {
            out.push((target.as_str(), why.clone()));
        }
        if let Some(inner) = &n.block {
            calls_on_cycles(p, inner, &here, out);
        }
    }
}
