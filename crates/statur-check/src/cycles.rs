//! Transitions on cycles of a reachable state graph, for loop diagnostics (SOUND-005).
use std::collections::BTreeSet;

pub(crate) type Edges = Vec<Vec<(usize, Option<usize>)>>;

/// Kosaraju's two iterative depth-first searches; recursion would overflow on a long process.
pub(crate) fn transitions(edges: &Edges) -> Vec<usize> {
    let mut seen = vec![false; edges.len()];
    let mut order = Vec::new();
    let mut reverse = vec![Vec::new(); edges.len()];
    for (from, row) in edges.iter().enumerate() {
        for &(to, _) in row {
            reverse[to].push(from);
        }
    }
    for root in 0..edges.len() {
        if seen[root] {
            continue;
        }
        seen[root] = true;
        let mut stack = vec![(root, 0)];
        while let Some((at, slot)) = stack.pop() {
            if slot == edges[at].len() {
                order.push(at);
            } else {
                stack.push((at, slot + 1));
                let next = edges[at][slot].0;
                if !seen[next] {
                    seen[next] = true;
                    stack.push((next, 0));
                }
            }
        }
    }
    let mut component = vec![usize::MAX; edges.len()];
    for root in order.into_iter().rev() {
        if component[root] != usize::MAX {
            continue;
        }
        component[root] = root;
        let mut stack = vec![root];
        while let Some(at) = stack.pop() {
            for &next in &reverse[at] {
                if component[next] == usize::MAX {
                    component[next] = root;
                    stack.push(next);
                }
            }
        }
    }
    let mut transitions = BTreeSet::new();
    for (from, row) in edges.iter().enumerate() {
        for &(to, transition) in row {
            if component[from] == component[to]
                && let Some(t) = transition
            {
                transitions.insert(t);
            }
        }
    }
    transitions.into_iter().collect()
}
