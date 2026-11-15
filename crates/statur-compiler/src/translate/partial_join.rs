//! Partial joins (TRANS-031, TRANS-032, TRANS-033): an `and` join with `wait=w` smaller than its width *m*.
//!
//! A block is translated in two steps. [`Builder::partial_joins`] runs before the nodes of a block and creates the
//! counter places of every partial join in it: `q.gate` (capacity 1), `q.real` (*m*), `q.late` (*m* − *w*), and
//! `q.skip` (*m* − *lo*) if copies of a multi-instance node can be skipped. The node that opens what the join closes,
//! the `and` split of its block or the multi-instance node before it, then puts a token in `q.gate` when it fires
//! ([`Joins::gate`]); the join itself is built by [`Builder::partial_join`].
//!
//! For a block of an `and` split, each incoming edge of the join has an arrival transition `q.<source>` that moves
//! its token into `q.real`. For the copies of a parallel multi-instance node, the copies put their tokens into
//! `q.real` themselves, and a skipped copy into `q.skip` (TRANS-030): the scheme of the node reads the counters with
//! [`Joins::after`], and the edge from the node to the join has no place (TRANS-008), so the join has no arrival.
//!
//! The join `q` consumes the gate token and *w* tokens of `q.real` with one weighted arc, produces the outgoing token
//! and *m* − *w* tokens in `q.late`. `q.drop.real` and `q.drop.skip` consume a late arrival with a `late` token. The
//! gate makes the join fire once, `q.late` is empty until it has, so nothing is dropped before, and after *m*
//! arrivals every counter is empty. A join with *w* = *m* is a parallel join without any of these places (TRANS-011).

use std::collections::HashMap;

use super::{Builder, Input, Scope};
use crate::check::partial_join::{Shape, shape, wait};
use crate::graph::{Block, Kind, Node};

/// The counter places of one partial join (TRANS-031) with its width *m* and its `wait`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Counters {
    pub gate: usize,
    pub real: usize,
    pub late: usize,
    /// Only if copies can be skipped (TRANS-033).
    pub skip: Option<usize>,
    /// Whether the branches arrive along incoming edges of the join (the block of an `and` split), each with an
    /// arrival transition; the copies of a multi-instance node put their tokens in the counters themselves.
    pub edges: bool,
    pub width: usize,
    pub wait: usize,
}

/// The partial joins of one block, by node index.
#[derive(Default)]
pub(super) struct Joins {
    /// The counters of each partial join.
    counters: HashMap<usize, Counters>,
    /// The join of each node that opens what a partial join closes.
    opened: HashMap<usize, usize>,
}

impl Joins {
    /// The counters of the partial join at node `join`, if it is one with `wait` below its width.
    pub fn of(&self, join: usize) -> Option<&Counters> {
        self.counters.get(&join)
    }

    /// The gate place that the transition of node `opener` produces a token in, if the node opens the block or the
    /// copies of a partial join: the `and` split, or the split of a parallel multi-instance node.
    pub fn gate(&self, opener: usize) -> Option<usize> {
        self.opened.get(&opener).map(|j| self.counters[j].gate)
    }

    /// The counters of the partial join right behind the parallel multi-instance node `node`: the end of each copy
    /// produces in `real`, a skipped copy in `skip`, instead of in `m.k.out` (TRANS-028, TRANS-030, TRANS-031).
    #[allow(dead_code)] // the scheme of the multi-instance node reads it
    pub fn after(&self, node: usize) -> Option<&Counters> {
        self.opened.get(&node).map(|j| &self.counters[j])
    }
}

impl Builder<'_> {
    /// The counter places of the partial joins of block `b` (TRANS-031) with their capacities (TRANS-032). A join
    /// whose `wait` equals its width gets none (TRANS-033).
    pub(super) fn partial_joins(&mut self, sc: &Scope, b: &Block) -> Joins {
        let mut joins = Joins::default();
        for (j, n) in b.nodes.iter().enumerate() {
            if n.kind != Kind::And {
                continue;
            }
            let Some(w) = wait(n) else { continue };
            let Some(shape) = shape(sc.process, b, j) else {
                continue;
            };
            let (width, lo) = match shape {
                Shape::Block { width, .. } => (width, width),
                Shape::Copies {
                    copies: Some((k, lo)),
                    ..
                } => (k, lo),
                // rejected by the checks (LANG-019, LANG-020)
                Shape::Copies { copies: None, .. } | Shape::Sequential { .. } => continue,
            };
            if w >= width {
                continue;
            }
            let gate = self.counter(sc, n, "gate", 1);
            let real = self.counter(sc, n, "real", width);
            let late = self.counter(sc, n, "late", width - w);
            let skip = (lo < width).then(|| self.counter(sc, n, "skip", width - lo));
            joins.counters.insert(
                j,
                Counters {
                    gate,
                    real,
                    late,
                    skip,
                    edges: matches!(shape, Shape::Block { .. }),
                    width,
                    wait: w,
                },
            );
            joins.opened.insert(shape.opener(), j);
        }
        joins
    }

    fn counter(&mut self, sc: &Scope, n: &Node, role: &str, capacity: usize) -> usize {
        let place = self.node_place(sc, n, role, None);
        self.places[place].capacity = capacity;
        place
    }

    /// The transitions of the partial join `n` with counters `c` (TRANS-031): in the block of an `and` split an
    /// arrival `q.<source>` per incoming edge in `ins`, then the join `q`, which produces on every place of `outs`, and
    /// the drops of late arrivals. Behind a multi-instance node `ins` is not read: the edge from the node has no place
    /// (TRANS-008).
    pub(super) fn partial_join(
        &mut self,
        sc: &Scope,
        n: &Node,
        ins: &[Input],
        c: &Counters,
        outs: Vec<usize>,
    ) {
        if c.edges {
            for input in ins {
                self.transition(sc, n, &[&input.from], vec![input.place], vec![c.real]);
            }
        }
        let mut pre = vec![c.gate];
        pre.extend(std::iter::repeat_n(c.real, c.wait));
        let mut post = outs;
        post.extend(std::iter::repeat_n(c.late, c.width - c.wait));
        self.transition(sc, n, &[], pre, post);
        self.transition(sc, n, &["drop", "real"], vec![c.real, c.late], Vec::new());
        if let Some(skip) = c.skip {
            self.transition(sc, n, &["drop", "skip"], vec![skip, c.late], Vec::new());
        }
    }
}
