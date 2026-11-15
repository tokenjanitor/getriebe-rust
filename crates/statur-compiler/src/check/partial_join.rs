//! Partial joins (LANG-020): an `and` join with `wait`. The shape of what a partial join closes, which the translation
//! reads too (TRANS-031), and the checks of LANG-020: where the join may stand (`E-JOIN-BLOCK`), how large `wait` may
//! be (`E-JOIN-WAIT`) and that the join is on no cycle (`E-JOIN-CYCLE`).
//!
//! A *block* (TRANS-004, `translation.md`) is a split *S*, a join *J* and the branches between them: every outgoing
//! edge of *S* starts a branch that ends at one incoming edge of *J*, *J* has as many incoming edges as *S* has
//! outgoing ones, every node on a path from *S* to *J* lies in exactly one branch, and no edge enters or leaves a
//! branch from outside. A boundary event belongs to the branch of its host, and its edges are edges of that branch. A
//! branch holds no end node, and every node of a branch lies on a path to *J*: a path that ends elsewhere, or circles
//! without an exit, would leave the join waiting for its branch.

use std::collections::HashMap;

use super::Checker;
use crate::diag::Code;
use crate::graph::{Block, Kind, Node, Process, Type};

/// What a partial join closes (LANG-020).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    /// The block of the `and` split at node index `split`, with `width` branches.
    Block { split: usize, width: usize },
    /// The copies of the parallel multi-instance node at index `node`, the only predecessor of the join: `copies` is
    /// *K* and `lo` the lower bound of a count from a variable, taken as 0 if it is negative (`lo` = *K* for a fixed
    /// count). `None` if the count is not of a form LANG-019 allows; the checks of the node report that.
    Copies {
        node: usize,
        copies: Option<(usize, usize)>,
    },
    /// The sequential multi-instance node at index `node`, which has one token only (`E-JOIN-WAIT`).
    Sequential { node: usize },
}

impl Shape {
    /// The node that opens what the join closes: the split, or the multi-instance node.
    pub(crate) fn opener(self) -> usize {
        match self {
            Shape::Block { split, .. } => split,
            Shape::Copies { node, .. } | Shape::Sequential { node } => node,
        }
    }
}

/// The edges of a block by node index: the targets of the edges out of each node and of the boundary events attached
/// to it, and the sources of the edges into each node.
pub(super) struct Edges {
    pub(super) succ: Vec<Vec<usize>>,
    pred: Vec<Vec<usize>>,
    /// The boundary events attached to each node.
    pub(super) attached: Vec<Vec<usize>>,
}

impl Edges {
    pub(super) fn of(b: &Block) -> Edges {
        let mut local: HashMap<&str, usize> = HashMap::new();
        for (i, n) in b.nodes.iter().enumerate() {
            local.entry(n.id.as_str()).or_insert(i);
        }
        let count = b.nodes.len();
        let mut edges = Edges {
            succ: vec![Vec::new(); count],
            pred: vec![Vec::new(); count],
            attached: vec![Vec::new(); count],
        };
        for e in &b.edges {
            if let (Some(&f), Some(&t)) = (local.get(e.from.as_str()), local.get(e.to.as_str())) {
                edges.succ[f].push(t);
                edges.pred[t].push(f);
            }
        }
        for (j, n) in b.nodes.iter().enumerate() {
            if n.kind == Kind::Boundary
                && let Some(&h) = n.host.as_deref().and_then(|h| local.get(h))
            {
                edges.attached[h].push(j);
            }
        }
        edges
    }

    /// Whether a path of edges leads from node `n` back to it; the edges of the boundary events of a node leave it.
    pub(super) fn on_cycle(&self, n: usize) -> bool {
        let mut seen = vec![false; self.succ.len()];
        let mut stack = self.next(n);
        while let Some(j) = stack.pop() {
            if j == n {
                return true;
            }
            if !std::mem::replace(&mut seen[j], true) {
                stack.extend(self.next(j));
            }
        }
        false
    }

    /// The nodes that a token at node `n` can move to next: along its edges and those of its boundary events.
    fn next(&self, n: usize) -> Vec<usize> {
        std::iter::once(n)
            .chain(self.attached[n].iter().copied())
            .flat_map(|k| self.succ[k].iter().copied())
            .collect()
    }

    /// Whether the `and` split `s` and the join `j` form a block (see the module comment).
    fn closes(&self, b: &Block, s: usize, j: usize) -> bool {
        let width = self.succ[s].len();
        if width < 2 || self.pred[j].len() != width || s == j {
            return false;
        }
        let mut branch: Vec<Option<usize>> = vec![None; b.nodes.len()];
        for (k, &first) in self.succ[s].iter().enumerate() {
            let mut stack = vec![first];
            while let Some(x) = stack.pop() {
                if x == j {
                    continue;
                }
                match branch[x] {
                    Some(other) if other == k => continue,
                    Some(_) => return false,
                    None => {}
                }
                if x == s || b.nodes[x].kind == Kind::End {
                    return false;
                }
                branch[x] = Some(k);
                for &e in &self.attached[x] {
                    if branch[e].is_some_and(|o| o != k) {
                        return false;
                    }
                    branch[e] = Some(k);
                    stack.extend(self.succ[e].iter().copied());
                }
                stack.extend(self.succ[x].iter().copied());
            }
        }
        // No edge enters a branch from outside: every edge into a node of branch k comes from that branch, or from `s`.
        // An edge from `s` starts a branch of its own, so it enters only the first node of branch k; a second edge
        // from `s` into the same node made the search of its branch meet branch k above.
        let closed = (0..b.nodes.len()).all(|x| match branch[x] {
            None => true,
            Some(k) => self.pred[x].iter().all(|&p| p == s || branch[p] == Some(k)),
        });
        // No edge leaves a branch either: every node of a branch lies on a path to `j`. Walk back from `j` inside the
        // branches; a boundary event leads back to its host.
        let mut reaches = vec![false; b.nodes.len()];
        let mut stack: Vec<usize> = self.pred[j].iter().copied().filter(|&p| p != s).collect();
        while let Some(x) = stack.pop() {
            if branch[x].is_none() || std::mem::replace(&mut reaches[x], true) {
                continue;
            }
            stack.extend(self.pred[x].iter().copied());
            if let Some(h) = (0..b.nodes.len()).find(|&h| self.attached[h].contains(&x)) {
                stack.push(h);
            }
        }
        // Then each branch has an edge into `j`, and since `j` has `width` incoming edges, exactly one.
        closed && (0..b.nodes.len()).all(|x| branch[x].is_none() || reaches[x])
    }
}

/// The value of `wait` of node `n`, if it is a whole number of at least 1 (`E-ATTR` otherwise, from the attribute
/// check).
pub(crate) fn wait(n: &Node) -> Option<usize> {
    match n.words("wait") {
        [w] => w.parse().ok().filter(|&w| w >= 1),
        _ => None,
    }
}

/// *K* and the lower bound *lo* of the count of multi-instance node `n` (LANG-019), if the count is a whole number or
/// a declared `control` variable with a range.
fn copies(p: &Process, n: &Node) -> Option<(usize, usize)> {
    let [count] = n.words("count") else {
        return None;
    };
    if let Ok(k) = count.parse::<usize>() {
        return Some((k, k));
    }
    let d = p.data.iter().find(|d| &d.name == count)?;
    match (&d.ty, d.control) {
        (Type::Int(Some((lo, hi))), true) if lo <= hi && *hi >= 0 => {
            let k = usize::try_from(*hi).ok()?;
            let lo = usize::try_from((*lo).max(0)).ok()?;
            Some((k, lo))
        }
        _ => None,
    }
}

/// What the partial join at node index `j` of block `b` of process `p` closes, or `None` if it closes nothing that
/// LANG-020 allows.
pub(crate) fn shape(p: &Process, b: &Block, j: usize) -> Option<Shape> {
    let edges = Edges::of(b);
    if let [before] = edges.pred[j][..] {
        let m = &b.nodes[before];
        if m.attr("multi").is_some() {
            return Some(match m.words("multi") {
                [w] if w == "sequential" => Shape::Sequential { node: before },
                _ => Shape::Copies {
                    node: before,
                    copies: copies(p, m),
                },
            });
        }
    }
    (0..b.nodes.len())
        .filter(|&s| b.nodes[s].kind == Kind::And)
        .find(|&s| edges.closes(b, s, j))
        .map(|split| Shape::Block {
            split,
            width: edges.succ[split].len(),
        })
}

impl Checker<'_> {
    /// LANG-020 for every partial join of block `b` of process `p`; `nested` says that the block is that of a
    /// sub-process or event sub-process, or that a call activity calls `p`.
    pub(super) fn partial_joins(&mut self, p: &Process, b: &Block, nested: bool) {
        let edges = Edges::of(b);
        for (j, n) in b.nodes.iter().enumerate() {
            if n.kind != Kind::And || n.attr("wait").is_none() {
                continue;
            }
            if nested {
                let message = format!(
                    "Partial join `{}` stands in a sub-process or in a process that a call activity calls.",
                    n.id
                );
                let hint = "The late branches run on after a partial join, after the end of a scope: put the \
                            partial join at the top level of a process that no call activity calls.";
                self.report(p, n.line, Code::JoinBlock, message, hint);
                continue;
            }
            let Some(shape) = shape(p, b, j) else {
                let message = format!(
                    "Partial join `{}` closes no block of an `and` split and follows no multi-instance node.",
                    n.id
                );
                let hint = "Let one `and` split open the branches that end in the join, each branch with one edge \
                            into it and no edge into or out of it from elsewhere, or put the join right behind a \
                            parallel multi-instance node.";
                self.report(p, n.line, Code::JoinBlock, message, hint);
                continue;
            };
            if let Some(w) = wait(n) {
                self.join_wait(p, b, n, shape, w);
            }
            if edges.on_cycle(j) {
                let message = format!("Partial join `{}` lies on a cycle.", n.id);
                let hint = "Late branches of one round would be counted in the next: keep the partial join off \
                            cycles, or use a parallel join (no `wait`).";
                self.report(p, n.line, Code::JoinCycle, message, hint);
            }
        }
    }

    /// `E-JOIN-WAIT`: `wait` is at most the number of branches, and at most the lower bound of a count from a
    /// variable; a sequential multi-instance node has one branch only.
    fn join_wait(&mut self, p: &Process, b: &Block, n: &Node, shape: Shape, w: usize) {
        let opener = &b.nodes[shape.opener()].id;
        let (limit, why) = match shape {
            Shape::Sequential { .. } => {
                let message = format!(
                    "Partial join `{}` follows the sequential multi-instance node `{opener}`, which has one token only.",
                    n.id
                );
                let hint = "Remove `wait`, or make the node `multi=parallel`.";
                self.report(p, n.line, Code::JoinWait, message, hint);
                return;
            }
            Shape::Block { width, .. } => {
                (width, format!("the {width} branches of split `{opener}`"))
            }
            Shape::Copies {
                copies: Some((k, lo)),
                ..
            } if lo < k => (
                lo,
                format!(
                    "the lower bound {lo} of the count of `{opener}`, the least number of copies that run"
                ),
            ),
            Shape::Copies {
                copies: Some((k, _)),
                ..
            } => (k, format!("the {k} copies of `{opener}`")),
            Shape::Copies { copies: None, .. } => return,
        };
        if w > limit {
            let message = format!(
                "Partial join `{}` waits for {w} branches, more than {why}.",
                n.id
            );
            let hint = match shape {
                Shape::Copies { .. } => {
                    format!("Set `wait` to at most {limit}; a skipped copy does not count.")
                }
                _ => format!("Set `wait` to at most {limit}."),
            };
            self.report(p, n.line, Code::JoinWait, message, hint);
        }
    }
}
