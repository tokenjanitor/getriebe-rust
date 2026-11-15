//! The properties as evaluations on the explored graph (SOUND-005 to SOUND-008, SOUND-014).
//!
//! A verdict never reads `Holds` unless the search ended with every reachable state explored and none left out under
//! `P-SAFE`. A violation that is certain without the rest of the graph stands: a state over its capacity, and a state
//! without any move that is not complete.

use crate::config::{Configuration, Policy, Property};
use crate::explore::{CheckError, Explorer, Graph, NodeKind};
use crate::report::{Counterexample, Finding, PropertyReport, Reason, Verdict};

/// The report of every property, in the order of `Property::ALL`.
pub(crate) fn evaluate(
    explorer: &Explorer,
    graph: &Graph,
    configuration: &Configuration,
) -> Result<Vec<PropertyReport>, CheckError> {
    Property::ALL
        .iter()
        .map(|&property| {
            let policy = configuration.policy(property);
            let (verdict, findings) = if policy == Policy::Skip {
                (Verdict::NotChecked, Vec::new())
            } else {
                match property {
                    Property::Complete => complete(explorer, graph)?,
                    Property::Safe => safe(explorer, graph)?,
                    Property::Live => live(graph),
                }
            };
            Ok(PropertyReport {
                property,
                maturity: property.maturity(),
                cost: property.cost(),
                policy,
                verdict,
                findings,
            })
        })
        .collect()
}

fn counterexample(
    explorer: &Explorer,
    graph: &Graph,
    node: u32,
) -> Result<Counterexample, CheckError> {
    let run = explorer.run_to(graph, node)?;
    Ok(Counterexample {
        start: run.start,
        steps: run.steps,
        end: run.end,
    })
}

/// The finding for a property that the search left undecided.
fn unknown(graph: &Graph) -> (Verdict, Vec<Finding>) {
    let reason = if graph.budget_reached {
        Reason::Budget
    } else {
        Reason::Unsafe
    };
    (
        Verdict::Unknown,
        vec![Finding::Unknown {
            reason,
            states: graph.nodes.len(),
        }],
    )
}

/// The nodes from which a complete node is reachable: a search backwards along the edges from the complete nodes.
fn reaches_completion(graph: &Graph) -> Vec<bool> {
    let n = graph.nodes.len();
    let mut start = vec![0usize; n + 1];
    for &(_, to) in &graph.edges {
        start[to as usize + 1] += 1;
    }
    for i in 0..n {
        start[i + 1] += start[i];
    }
    let mut fill = start.clone();
    let mut preds = vec![0u32; graph.edges.len()];
    for &(from, to) in &graph.edges {
        preds[fill[to as usize]] = from;
        fill[to as usize] += 1;
    }
    let mut reached = vec![false; n];
    let mut stack: Vec<u32> = Vec::new();
    for (i, node) in graph.nodes.iter().enumerate() {
        if node.kind == NodeKind::Complete {
            reached[i] = true;
            stack.push(i as u32);
        }
    }
    while let Some(i) = stack.pop() {
        for &p in &preds[start[i as usize]..start[i as usize + 1]] {
            if !reached[p as usize] {
                reached[p as usize] = true;
                stack.push(p);
            }
        }
    }
    reached
}

/// `P-COMPLETE` (SOUND-005): from every reachable state a complete state is reachable.
///
/// With the whole graph, the stuck states are those the backward search does not reach. The counterexample is the
/// shortest run to a stuck state in which nothing but a message can move the instance, where it hangs; if there is
/// none (a loop that cannot be left), the shortest run to a stuck state. Without the whole graph only the states
/// without any move are certain.
fn complete(explorer: &Explorer, graph: &Graph) -> Result<(Verdict, Vec<Finding>), CheckError> {
    let is_dead_end = |i: usize| graph.nodes[i].kind == NodeKind::DeadEnd;
    let stuck: Vec<usize> = if graph.exhaustive() {
        let reached = reaches_completion(graph);
        (0..graph.nodes.len()).filter(|&i| !reached[i]).collect()
    } else {
        (0..graph.nodes.len()).filter(|&i| is_dead_end(i)).collect()
    };
    let Some(&first) = stuck.first() else {
        return Ok(if graph.exhaustive() {
            (Verdict::Holds, Vec::new())
        } else {
            unknown(graph)
        });
    };
    // Node numbers are in breadth-first order, so the first of a kind is the shortest.
    let target = stuck
        .iter()
        .copied()
        .find(|&i| graph.nodes[i].quiet)
        .unwrap_or(first);
    let finding = Finding::Stuck {
        counterexample: counterexample(explorer, graph, target as u32)?,
        stuck_states: stuck.len(),
        first_stuck: graph
            .exhaustive()
            .then_some(graph.nodes[first].depth as usize),
    };
    Ok((Verdict::Violated, vec![finding]))
}

/// `P-SAFE` (SOUND-006): no place holds more tokens than its capacity.
fn safe(explorer: &Explorer, graph: &Graph) -> Result<(Verdict, Vec<Finding>), CheckError> {
    if let Some((node, place, tokens)) = graph.first_unsafe {
        let finding = Finding::Unsafe {
            place,
            tokens,
            counterexample: counterexample(explorer, graph, node)?,
        };
        return Ok((Verdict::Violated, vec![finding]));
    }
    Ok(if graph.budget_reached {
        unknown(graph)
    } else {
        (Verdict::Holds, Vec::new())
    })
}

/// `P-LIVE` (SOUND-007): every transition is fired by some move. It needs the whole graph.
fn live(graph: &Graph) -> (Verdict, Vec<Finding>) {
    if !graph.exhaustive() {
        return unknown(graph);
    }
    let dead: Vec<Finding> = graph
        .fired
        .iter()
        .enumerate()
        .filter(|(_, fired)| !**fired)
        .map(|(transition, _)| Finding::Dead { transition })
        .collect();
    if dead.is_empty() {
        (Verdict::Holds, dead)
    } else {
        (Verdict::Violated, dead)
    }
}
