//! Inclusive gateways by dead-path elimination (TRANS-004, TRANS-025 to TRANS-027, TRANS-032, TRANS-033).
//!
//! The blocks come from the analysis of the checks ([`crate::check::inclusive::analyse`]); the translation relies on
//! the checks having passed. The nodes of a branch keep the schemes of their kinds, which carry the real token. This
//! module adds, for one graph block, after its nodes:
//!
//! - a *skip edge* (`a->b.skip`, [`Builder::skip_edge`]) next to every edge in a branch, which carries the empty token;
//! - a *skip transition* for every task and `and` gateway in a branch ([`Builder::skip_transition`]): it consumes the
//!   empty token of its incoming edges and produces one on its outgoing edges, with no guard, no data function and no
//!   request;
//! - per split, a transition for every set of conditions that can hold together (`x.a+b`), the default (`x.default`)
//!   and, in a branch of another block, the empty case (`x.skip`);
//! - per join, the counters `j.real` and `j.skip` with their capacities ([`Builder::counter`]), an arrival per incoming
//!   edge and kind of token (`j.a`, `j.a.skip`), a transition per number of real arrivals the split can produce
//!   (`j.fire.1`) and, in a branch of another block, the empty case (`j.none`).
//!
//! Skip edges, skip transitions and counters are the parts that other constructs which let a branch deliver an empty
//! token build on.

use std::collections::{BTreeSet, HashMap};

use statur_store::deploy::Origin;
use statur_store::expr as store_expr;

use super::{Builder, Layout, Scope};
use crate::check::inclusive::{self, Analysis, OrBlock};
use crate::expr::Expr;
use crate::graph::{Block, Cond, Kind, Node};

impl Builder<'_> {
    /// The skip edge of the place of edge `place`: a place named after it with `.skip`, with its origin.
    pub(super) fn skip_edge(&mut self, place: usize) -> usize {
        let edge = &self.places[place].origin;
        let origin = Origin {
            name: format!("{}.skip", edge.name),
            ..edge.clone()
        };
        self.place(origin, None)
    }

    /// A skip transition of node `n` (TRANS-026): it consumes the empty tokens of `pre` and produces those of `post`,
    /// and has no guard, no data function and no request.
    pub(super) fn skip_transition(
        &mut self,
        sc: &Scope,
        n: &Node,
        parts: &[&str],
        pre: Vec<usize>,
        post: Vec<usize>,
    ) {
        self.transition(sc, n, parts, pre, post);
    }

    /// A counter place `<n>.<role>` of node `n` with the given capacity (TRANS-032).
    pub(super) fn counter(&mut self, sc: &Scope, n: &Node, role: &str, capacity: usize) -> usize {
        let place = self.node_place(sc, n, role, None);
        self.places[place].capacity = capacity;
        place
    }

    /// The dead-path elimination of the inclusive blocks of graph block `b`, whose edges have the places of
    /// `layout`. Only an edge that can carry an empty token gets a skip edge, and only a node whose incoming edges
    /// can gets a skip transition (TRANS-033): a branch that the split takes in every case has neither.
    pub(super) fn inclusive(&mut self, sc: &Scope, b: &Block, layout: &Layout) {
        let analysis = inclusive::analyse(b);
        if analysis.blocks.is_empty() {
            return;
        }
        let mut edge = vec![usize::MAX; b.edges.len()];
        for outs in &layout.outs {
            for &(place, k) in outs {
                edge[k] = place;
            }
        }
        // Which edges in a branch can carry an empty token: those of a branch that a transition of its split leaves
        // empty. The blocks come outer first, so a nested split knows whether its own input can be empty, and its
        // branches overwrite what the outer branch said about them.
        let mut empty: HashMap<usize, bool> = HashMap::new();
        let mut plans = Vec::new();
        for blk in &analysis.blocks {
            let input = analysis.ins[blk.split][0];
            let skipped = blk.nested && empty.get(&input).copied().unwrap_or(false);
            let plan = self.plan(sc, b, &analysis, blk, skipped);
            for (branch, first) in blk.branches.iter().zip(&analysis.outs[blk.split]) {
                let can = plan.empties.contains(first);
                for &k in branch {
                    empty.insert(k, can);
                }
            }
            plans.push(plan);
        }
        let mut skip: HashMap<usize, usize> = HashMap::new();
        let mut edges: Vec<usize> = empty.iter().filter(|(_, c)| **c).map(|(k, _)| *k).collect();
        edges.sort_unstable();
        for k in edges {
            let place = self.skip_edge(edge[k]);
            skip.insert(k, place);
        }
        let mut done = BTreeSet::new();
        for blk in &analysis.blocks {
            for &i in &blk.nodes {
                let n = &b.nodes[i];
                if n.kind != Kind::Or && skip.contains_key(&analysis.ins[i][0]) && done.insert(i) {
                    let pre = analysis.ins[i].iter().map(|k| skip[k]).collect();
                    let post = analysis.outs[i].iter().map(|k| skip[k]).collect();
                    self.skip_transition(sc, n, &["skip"], pre, post);
                }
            }
        }
        for (blk, plan) in analysis.blocks.iter().zip(&plans) {
            self.split(sc, b, &analysis, blk, plan, &edge, &skip);
            self.join(sc, b, &analysis, blk, plan, &edge, &skip);
        }
    }

    /// What the split of `blk` does (TRANS-025): its sets of conditions, its default, its empty case if its input
    /// can be empty (`skipped`), and what follows from them.
    fn plan(
        &self,
        sc: &Scope,
        b: &Block,
        analysis: &Analysis,
        blk: &OrBlock,
        skipped: bool,
    ) -> Plan {
        let outs = &analysis.outs[blk.split];
        let conditional: Vec<usize> = outs
            .iter()
            .copied()
            .filter(|&k| matches!(b.edges[k].cond, Cond::When(_)))
            .collect();
        let conditions: Vec<&Expr> = conditional
            .iter()
            .map(|&k| match &b.edges[k].cond {
                Cond::When(c) => c,
                _ => unreachable!("filtered"),
            })
            .collect();
        let default = outs
            .iter()
            .copied()
            .find(|&k| b.edges[k].cond == Cond::Default);
        let masks: Vec<u32> = inclusive::sets(sc.process, &conditions)
            .into_iter()
            .filter(|&m| m != 0)
            .collect();
        let mut empties = BTreeSet::new();
        let mut arrivals = BTreeSet::new();
        for &m in &masks {
            for (i, &k) in conditional.iter().enumerate() {
                if m & (1 << i) == 0 {
                    empties.insert(k);
                }
            }
            empties.extend(default);
            arrivals.insert(m.count_ones() as usize);
        }
        if default.is_some() {
            empties.extend(&conditional);
            arrivals.insert(1);
        }
        if skipped {
            empties.extend(outs);
        }
        Plan {
            conditional,
            default,
            masks,
            skipped,
            empties,
            arrivals,
        }
    }

    /// The transitions of the split of `blk` (TRANS-025).
    #[allow(clippy::too_many_arguments)]
    fn split(
        &mut self,
        sc: &Scope,
        b: &Block,
        analysis: &Analysis,
        blk: &OrBlock,
        plan: &Plan,
        edge: &[usize],
        skip: &HashMap<usize, usize>,
    ) {
        let n = &b.nodes[blk.split];
        let input = analysis.ins[blk.split][0];
        let outs = &analysis.outs[blk.split];
        let guards: Vec<store_expr::Expr> = plan
            .conditional
            .iter()
            .map(|&k| match &b.edges[k].cond {
                Cond::When(c) => self.expr(sc, c),
                _ => unreachable!("conditional"),
            })
            .collect();
        for &mask in &plan.masks {
            let chosen: Vec<usize> = (0..plan.conditional.len())
                .filter(|i| mask & (1 << i) != 0)
                .map(|i| plan.conditional[i])
                .collect();
            let guard = (0..guards.len())
                .map(|i| {
                    if mask & (1 << i) != 0 {
                        guards[i].clone()
                    } else {
                        store_expr::not(guards[i].clone())
                    }
                })
                .reduce(store_expr::and);
            let post = outs
                .iter()
                .map(|k| {
                    if chosen.contains(k) {
                        edge[*k]
                    } else {
                        skip[k]
                    }
                })
                .collect();
            let name = chosen
                .iter()
                .map(|&k| b.edges[k].to.as_str())
                .collect::<Vec<_>>()
                .join("+");
            let t = self.transition(sc, n, &[&name], vec![edge[input]], post);
            t.spec.guard = guard;
        }
        if let Some(d) = plan.default {
            let guard = guards
                .iter()
                .cloned()
                .map(store_expr::not)
                .reduce(store_expr::and);
            let post = outs
                .iter()
                .map(|&k| if k == d { edge[k] } else { skip[&k] })
                .collect();
            let t = self.transition(sc, n, &["default"], vec![edge[input]], post);
            t.spec.guard = guard;
        }
        if plan.skipped {
            let post = outs.iter().map(|k| skip[k]).collect();
            self.skip_transition(sc, n, &["skip"], vec![skip[&input]], post);
        }
    }

    /// The counters and transitions of the join of `blk` (TRANS-027), for the numbers of real arrivals the split can
    /// produce.
    #[allow(clippy::too_many_arguments)]
    fn join(
        &mut self,
        sc: &Scope,
        b: &Block,
        analysis: &Analysis,
        blk: &OrBlock,
        plan: &Plan,
        edge: &[usize],
        skip: &HashMap<usize, usize>,
    ) {
        let n = &b.nodes[blk.join];
        let ins = &analysis.ins[blk.join];
        let width = ins.len();
        let most = plan.arrivals.last().copied().unwrap_or(1);
        let real = self.counter(sc, n, "real", most);
        let empty = if ins.iter().any(|k| skip.contains_key(k)) {
            let capacity = if blk.nested { width } else { width - 1 };
            Some(self.counter(sc, n, "skip", capacity))
        } else {
            None
        };
        for &k in ins {
            let from = b.edges[k].from.as_str();
            self.transition(sc, n, &[from], vec![edge[k]], vec![real]);
            if let (Some(&s), Some(empty)) = (skip.get(&k), empty) {
                self.transition(sc, n, &[from, "skip"], vec![s], vec![empty]);
            }
        }
        let outs = &analysis.outs[blk.join];
        for &a in &plan.arrivals {
            let mut pre = vec![real; a];
            if let Some(empty) = empty {
                pre.extend(std::iter::repeat_n(empty, width - a));
            }
            let post = outs.iter().map(|&k| edge[k]).collect();
            self.transition(sc, n, &["fire", &a.to_string()], pre, post);
        }
        if let (true, Some(empty)) = (plan.skipped, empty) {
            let post = outs.iter().map(|k| skip[k]).collect();
            self.skip_transition(sc, n, &["none"], vec![empty; width], post);
        }
    }
}

/// What the split of one block does and what follows from it for the join.
struct Plan {
    /// The conditional outgoing edges of the split, in file order, and its default edge.
    conditional: Vec<usize>,
    default: Option<usize>,
    /// The non-empty sets of conditions that can hold together, as bit masks over `conditional`.
    masks: Vec<u32>,
    /// Whether the input of the split can carry an empty token: the block lies in a branch that can be skipped.
    skipped: bool,
    /// The outgoing edges of the split that some transition of it leaves empty.
    empties: BTreeSet<usize>,
    /// The numbers of real arrivals at the join that the split can produce.
    arrivals: BTreeSet<usize>,
}
