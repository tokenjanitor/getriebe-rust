//! The second checker of the cross-check: a reachability analysis of a net without data, written from the
//! specification (`net.md`, `execution.md`, `soundness.md`) and sharing no code with the explorer or the reference
//! stepper.
//!
//! A state is the number of tokens in every place and the multiset of open requests, each named by its transition and
//! its position in the list of requests; this is what the abstraction of SOUND-002 keeps of a state without control
//! variables. The moves are those of EXEC-004 to EXEC-006 with the environment of SOUND-003:
//!
//! - a firing of an enabled transition (NET-002): it takes its tokens, puts its tokens, empties its reset places
//!   (NET-010), closes the open requests that answer into a reset place (EXEC-004) and opens one request per request
//!   of the transition (NET-007);
//! - the answer of an open effect request with its result, or with its failure if some transition takes tokens from
//!   the failure place, and the expiry of an open timer request (EXEC-005): one token into its place;
//! - the arrival of a message at an empty message place, unless the state is complete (EXEC-006).
//!
//! A state is complete when no token lies outside the message places, no request is open and no transition is enabled
//! (EXEC-007). A state in which a place other than a message place holds more tokens than its capacity is not explored
//! further (SOUND-006).

use super::net::{Net, Request};
use getriebe_check::{Step, StepKind, Verdict};
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct State {
    pub tokens: Vec<usize>,
    /// The open requests as (transition, position), sorted.
    pub open: Vec<(usize, usize)>,
}

/// A move, in the terms of a step of a counterexample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Fire(usize),
    Answer(usize, usize),
    Fail(usize, usize),
    Expire(usize, usize),
    Message(usize),
}

/// A deliberate defect of the second checker, to show that the comparison finds a defect of this kind in either
/// checker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mutant {
    /// The checker as specified.
    None,
    /// A caught effect never fails.
    NoFailures,
    /// A reset leaves the requests that answer into it open.
    ResetKeepsRequests,
    /// No message arrives.
    NoMessages,
    /// Messages arrive also at a complete instance.
    MessagesWhenComplete,
}

/// What the second checker knows about a state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Unexplored,
    Complete,
    /// Not complete, and no move at all.
    DeadEnd,
    /// Some move.
    Moves,
    /// Over the capacity of a place; not explored.
    Unsafe,
}

pub struct Graph {
    pub states: Vec<State>,
    pub index: HashMap<State, usize>,
    pub depth: Vec<usize>,
    pub kind: Vec<Kind>,
    /// Whether nothing but a message can move the state, and it is not complete.
    pub quiet: Vec<bool>,
    /// The successors of every explored state, without repetitions.
    pub succ: Vec<Vec<usize>>,
    pub fired: Vec<bool>,
    pub budget_reached: bool,
    pub moves_seen: Moves,
}

/// Which kinds of move the exploration made, for the coverage of a run.
#[derive(Clone, Copy, Debug, Default)]
pub struct Moves {
    pub answer: bool,
    pub fail: bool,
    pub expire: bool,
    pub message: bool,
    /// A firing that closed an open request (a withdraw, EXEC-004).
    pub withdraw: bool,
    /// A firing that closed an open effect request.
    pub effect_withdrawn: bool,
    /// A firing that emptied an ordinary place beyond its binding (the cancel of a scope, NET-010).
    pub plain_reset: bool,
    /// An answer to a request that is not the first of its transition (NET-007).
    pub later_request: bool,
    /// A state in which a place of capacity 2 holds 2 tokens (EXEC-010).
    pub full_capacity: bool,
}

/// The verdicts and the numbers that the explorer must report as well.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expected {
    pub states: usize,
    pub edges: usize,
    pub exhaustive: bool,
    pub budget_reached: bool,
    pub unsafe_states: usize,
    pub complete: Verdict,
    pub safe: Verdict,
    pub live: Verdict,
    /// The transitions no move fires, when the whole graph was explored.
    pub dead: Vec<usize>,
    /// The number of stuck states (all of them with the whole graph, else those with no move).
    pub stuck_states: usize,
    /// The distance of the nearest stuck state, with the whole graph.
    pub first_stuck: Option<usize>,
    /// The length of the counterexample of `P-COMPLETE`: the distance of the nearest stuck state that is quiet, or of
    /// the nearest stuck state if none is.
    pub stuck_run: Option<usize>,
    /// Whether some stuck state is quiet.
    pub stuck_quiet: bool,
    /// The length of the counterexample of `P-SAFE`: the distance of the nearest state over a capacity.
    pub unsafe_run: Option<usize>,
    /// The effects whose failure place no transition consumes (`I-SOUND-FAILURE`), as (transition, position).
    pub uncaught: Vec<(usize, usize)>,
}

/// NET-002: a transition is enabled if every input place holds at least as many tokens as the arc weight requires.
fn enabled(net: &Net, s: &State, t: usize) -> bool {
    let pre = &net.transitions[t].pre;
    pre.iter().all(|&p| s.tokens[p] >= net.weight(t, p))
}

/// EXEC-004: a firing applies the net core, creates one outbox entry per request and closes every entry that was open
/// before the step and answers into a reset place.
fn fire(net: &Net, s: &State, t: usize, mutant: Mutant) -> State {
    let transition = &net.transitions[t];
    let mut next = s.clone();
    // NET-003: it removes the required tokens and adds the produced ones; NET-010: it empties the reset places.
    for &p in &transition.pre {
        next.tokens[p] -= 1;
    }
    for &p in &transition.post {
        next.tokens[p] += 1;
    }
    for &p in &transition.reset {
        next.tokens[p] = 0;
    }
    if mutant != Mutant::ResetKeepsRequests {
        next.open.retain(|&r| !closed_by(net, t, r));
    }
    // NET-007: one output per request of the transition, in the order of the list.
    for i in 0..transition.requests.len() {
        next.open.push((t, i));
    }
    next.open.sort_unstable();
    next
}

/// Whether a firing of `t` closes the open request `(u, i)`: it answers into a place that `t` resets (EXEC-004; an
/// effect answers into its result and its failure place, NET-007).
fn closed_by(net: &Net, t: usize, (u, i): (usize, usize)) -> bool {
    let reset = &net.transitions[t].reset;
    net.transitions[u].requests[i]
        .places()
        .iter()
        .any(|p| reset.contains(p))
}

/// EXEC-005: an answer writes one token into the place of the entry and closes it.
/// The state with one token more in place `p` and the open request at position `k` closed.
fn answer(s: &State, k: usize, p: usize) -> State {
    let mut next = s.clone();
    next.open.remove(k);
    next.tokens[p] += 1;
    next
}

/// Every move from `s` with its successor, whether `s` is complete, and whether it is quiet (SOUND-005: nothing but a
/// message can move it, and it is not complete).
pub fn moves(net: &Net, s: &State, mutant: Mutant) -> (Vec<(Move, State)>, bool, bool) {
    let mut out = Vec::new();
    for t in 0..net.transitions.len() {
        if enabled(net, s, t) {
            out.push((Move::Fire(t), fire(net, s, t, mutant)));
        }
    }
    // SOUND-003: every open effect may be answered with a result, and with its failure if some transition consumes
    // the failure place; every open timer may expire, in any order. Equal open requests give equal moves.
    for (k, &(t, i)) in s.open.iter().enumerate() {
        if k > 0 && s.open[k - 1] == (t, i) {
            continue;
        }
        match net.transitions[t].requests[i] {
            Request::Effect { result, failure } => {
                out.push((Move::Answer(t, i), answer(s, k, result)));
                if net.consumed(failure) && mutant != Mutant::NoFailures {
                    out.push((Move::Fail(t, i), answer(s, k, failure)));
                }
            }
            Request::Timer { place } => out.push((Move::Expire(t, i), answer(s, k, place))),
        }
    }
    // EXEC-007: complete when no token lies outside the message places, no entry is open and nothing is enabled; an
    // open entry always has a move, so no move at all means none is open.
    let outside = (0..net.places.len()).any(|p| s.tokens[p] > 0 && !net.is_message(p));
    let complete = out.is_empty() && !outside;
    let quiet = out.is_empty() && !complete;
    // EXEC-006, SOUND-003: a message may arrive at every message place that holds no token, unless complete.
    if (!complete || mutant == Mutant::MessagesWhenComplete) && mutant != Mutant::NoMessages {
        for p in 0..net.places.len() {
            if net.is_message(p) && s.tokens[p] == 0 {
                let mut next = s.clone();
                next.tokens[p] = 1;
                out.push((Move::Message(p), next));
            }
        }
    }
    (out, complete, quiet)
}

/// SOUND-006, EXEC-010: a place other than a message place holds more tokens than its capacity.
pub fn over_capacity(net: &Net, s: &State) -> bool {
    (0..net.places.len()).any(|p| net.capacity(p).is_some_and(|c| s.tokens[p] > c))
}

pub fn initial(net: &Net) -> State {
    State {
        tokens: net.places.iter().map(|p| p.initial).collect(),
        open: Vec::new(),
    }
}

/// The breadth-first search from the initial state (EXEC-008), creating at most `budget` states (SOUND-008). A state
/// over a capacity is a state of the graph but is not explored further (SOUND-006).
pub fn explore(net: &Net, budget: usize, mutant: Mutant) -> Graph {
    let mut g = Graph {
        states: Vec::new(),
        index: HashMap::new(),
        depth: Vec::new(),
        kind: Vec::new(),
        quiet: Vec::new(),
        succ: Vec::new(),
        fired: vec![false; net.transitions.len()],
        budget_reached: false,
        moves_seen: Moves::default(),
    };
    let add = |g: &mut Graph, s: State, depth: usize| -> usize {
        let i = g.states.len();
        if (0..net.places.len()).any(|p| net.capacity(p) == Some(2) && s.tokens[p] == 2) {
            g.moves_seen.full_capacity = true;
        }
        g.kind.push(if over_capacity(net, &s) {
            Kind::Unsafe
        } else {
            Kind::Unexplored
        });
        g.index.insert(s.clone(), i);
        g.states.push(s);
        g.depth.push(depth);
        g.quiet.push(false);
        g.succ.push(Vec::new());
        i
    };
    if budget == 0 {
        g.budget_reached = true;
        return g;
    }
    add(&mut g, initial(net), 0);
    let mut queue = VecDeque::from([0usize]);
    'search: while let Some(i) = queue.pop_front() {
        if g.kind[i] == Kind::Unsafe {
            continue;
        }
        let (out, complete, quiet) = moves(net, &g.states[i].clone(), mutant);
        let any = !out.is_empty();
        let mut succ = Vec::new();
        for (m, next) in out {
            match m {
                Move::Fire(t) => {
                    // SOUND-007: a transition is live if some move of the explored graph fires it.
                    g.fired[t] = true;
                    let s = &g.states[i];
                    for &(u, r) in &s.open {
                        if closed_by(net, t, (u, r)) {
                            g.moves_seen.withdraw = true;
                            if matches!(net.transitions[u].requests[r], Request::Effect { .. }) {
                                g.moves_seen.effect_withdrawn = true;
                            }
                        }
                    }
                    if net.transitions[t]
                        .reset
                        .iter()
                        .any(|&p| !net.is_inbox(p) && s.tokens[p] > net.weight(t, p))
                    {
                        g.moves_seen.plain_reset = true;
                    }
                }
                Move::Answer(_, r) | Move::Fail(_, r) | Move::Expire(_, r) if r > 0 => {
                    g.moves_seen.later_request = true;
                    match m {
                        Move::Answer(..) => g.moves_seen.answer = true,
                        Move::Fail(..) => g.moves_seen.fail = true,
                        _ => g.moves_seen.expire = true,
                    }
                }
                Move::Answer(..) => g.moves_seen.answer = true,
                Move::Fail(..) => g.moves_seen.fail = true,
                Move::Expire(..) => g.moves_seen.expire = true,
                Move::Message(_) => g.moves_seen.message = true,
            }
            let j = match g.index.get(&next) {
                Some(&j) => j,
                None => {
                    if g.states.len() >= budget {
                        g.budget_reached = true;
                        break 'search;
                    }
                    let depth = g.depth[i] + 1;
                    let j = add(&mut g, next, depth);
                    queue.push_back(j);
                    j
                }
            };
            if !succ.contains(&j) {
                succ.push(j);
            }
        }
        g.succ[i] = succ;
        g.quiet[i] = quiet;
        g.kind[i] = if complete {
            Kind::Complete
        } else if any {
            Kind::Moves
        } else {
            Kind::DeadEnd
        };
    }
    g
}

impl Graph {
    pub fn unsafe_states(&self) -> usize {
        self.kind.iter().filter(|k| **k == Kind::Unsafe).count()
    }

    pub fn exhaustive(&self) -> bool {
        !self.budget_reached && self.unsafe_states() == 0
    }

    /// The states from which a complete state is reachable: a search backwards from the complete states.
    pub fn reaches_completion(&self) -> Vec<bool> {
        let n = self.states.len();
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, succ) in self.succ.iter().enumerate() {
            for &j in succ {
                preds[j].push(i);
            }
        }
        let mut reached: Vec<bool> = self.kind.iter().map(|k| *k == Kind::Complete).collect();
        let mut stack: Vec<usize> = (0..n).filter(|&i| reached[i]).collect();
        while let Some(j) = stack.pop() {
            for &i in &preds[j] {
                if !reached[i] {
                    reached[i] = true;
                    stack.push(i);
                }
            }
        }
        reached
    }

    /// The stuck states (SOUND-005, SOUND-008): with the whole graph, those from which no complete state is
    /// reachable; otherwise the states without any move that are not complete, which are certain on their own.
    pub fn stuck(&self) -> Vec<usize> {
        if self.exhaustive() {
            let reached = self.reaches_completion();
            (0..self.states.len()).filter(|&i| !reached[i]).collect()
        } else {
            (0..self.states.len())
                .filter(|&i| self.kind[i] == Kind::DeadEnd)
                .collect()
        }
    }
}

/// What the explorer must report for `net` with `budget` (SOUND-005 to SOUND-008).
pub fn expect(net: &Net, g: &Graph) -> Expected {
    let exhaustive = g.exhaustive();
    let stuck = g.stuck();
    let nearest = |states: &mut dyn Iterator<Item = usize>| states.map(|i| g.depth[i]).min();
    let complete = if !stuck.is_empty() {
        Verdict::Violated
    } else if exhaustive {
        Verdict::Holds
    } else {
        Verdict::Unknown
    };
    let unsafe_run = nearest(&mut (0..g.states.len()).filter(|&i| g.kind[i] == Kind::Unsafe));
    let safe = if unsafe_run.is_some() {
        Verdict::Violated
    } else if g.budget_reached {
        Verdict::Unknown
    } else {
        Verdict::Holds
    };
    let dead: Vec<usize> = if exhaustive {
        (0..net.transitions.len())
            .filter(|&t| !g.fired[t])
            .collect()
    } else {
        Vec::new()
    };
    let live = if !exhaustive {
        Verdict::Unknown
    } else if dead.is_empty() {
        Verdict::Holds
    } else {
        Verdict::Violated
    };
    // SOUND-005: the counterexample is the shortest run to a stuck state in which nothing but a message can move the
    // instance, or, if there is none, the shortest run to a stuck state.
    let stuck_quiet = stuck.iter().any(|&i| g.quiet[i]);
    let stuck_run = nearest(&mut stuck.iter().copied().filter(|&i| g.quiet[i]))
        .or_else(|| nearest(&mut stuck.iter().copied()));
    let uncaught = net
        .transitions
        .iter()
        .enumerate()
        .flat_map(|(t, tr)| {
            tr.requests
                .iter()
                .enumerate()
                .filter_map(move |(i, r)| match r {
                    Request::Effect { failure, .. } if !net.consumed(*failure) => Some((t, i)),
                    _ => None,
                })
        })
        .collect();
    Expected {
        states: g.states.len(),
        edges: g.succ.iter().map(Vec::len).sum(),
        exhaustive,
        budget_reached: g.budget_reached,
        unsafe_states: g.unsafe_states(),
        complete,
        safe,
        live,
        dead,
        stuck_states: stuck.len(),
        first_stuck: if exhaustive {
            nearest(&mut stuck.iter().copied())
        } else {
            None
        },
        stuck_run,
        stuck_quiet,
        unsafe_run,
        uncaught,
    }
}

/// Replays the steps of a counterexample from the initial state: every step must be a move of the second checker.
/// Returns the state at the end.
pub fn replay(net: &Net, steps: &[Step]) -> Result<State, String> {
    let mut s = initial(net);
    for (n, step) in steps.iter().enumerate() {
        let wanted = match step.kind {
            StepKind::Fire => Move::Fire(step.transition),
            StepKind::Answer => Move::Answer(step.transition, step.request.unwrap_or(usize::MAX)),
            StepKind::Fail => Move::Fail(step.transition, step.request.unwrap_or(usize::MAX)),
            StepKind::Expire => Move::Expire(step.transition, step.request.unwrap_or(usize::MAX)),
            StepKind::Message => {
                let name = step.message.as_deref().unwrap_or_default();
                Move::Message(
                    net.message_place(name)
                        .ok_or_else(|| format!("step {n}: no message place for {name:?}"))?,
                )
            }
        };
        if over_capacity(net, &s) {
            return Err(format!("step {n} leaves a state over a capacity"));
        }
        let (out, _, _) = moves(net, &s, Mutant::None);
        s = out
            .into_iter()
            .find(|(m, _)| *m == wanted)
            .map(|(_, next)| next)
            .ok_or_else(|| format!("step {n} ({step:?}) is no move in {s:?}"))?;
    }
    Ok(s)
}
