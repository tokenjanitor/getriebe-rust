//! The explorer: the abstract states of a process, the moves between them and the breadth-first search with a budget
//! (SOUND-002, SOUND-003, SOUND-004, SOUND-008).
//!
//! The explorer does not step a net of its own. A state is a state of the reference stepper (`getriebe_store::exec`),
//! and every move is a step of it: a firing through `State::fire`, an answer through `State::answer`, a message
//! through `State::message`. The cancel of a scope, terminate and an error end are firings with a reset (EXEC-004):
//! the stepper empties the places and closes the entries that answer into them, and the explorer adds nothing. A
//! failure is an answer, and a move only for a task whose failure place some transition consumes (SOUND-003). What the
//! abstraction adds is around the stepper: which moves exist (the three-valued guards and the choices of the
//! environment), which states are the same (the key of a state), and the completeness of a state, which the stepper
//! cannot decide on the data it does not keep. The stepper's own completion flag is therefore not used; the explorer
//! clears it after every step (a state is complete when it has no token outside the message places and no move but the
//! arrival of a message, EXEC-007).
//!
//! Two states are one when they agree on the number of tokens in every place, on the control variables and on the
//! requests of the open entries (SOUND-002). The explorer keeps one concrete state per abstract state, the one it was
//! first reached with, and drops what the abstraction forgets: closed entries, and the time of every token.

use crate::config::Configuration;
use crate::guard::{Abstract, Tri, Write};
use crate::report::{EndState, OpenRequest, Step, StepKind, Waiting};
use getriebe_core::net::{Net, NetError, Request};
use getriebe_store::deploy::{InboxKind, Process};
use getriebe_store::exec::{Kind, Refusal, Reply, State};
use getriebe_store::store::Message;
use getriebe_store::{Data, Domain, EntryState, Type, Value, Variable, Writes};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;

/// The start time of every explored instance; the check reads no clock and keeps no time.
const START: u64 = 0;

/// The most alternatives of the environment that one move builds at once.
const MAX_ALTERNATIVES: usize = 1 << 16;

/// The largest domain of a control variable the explorer enumerates.
const MAX_DOMAIN: u64 = 1 << 16;

/// Why a check could not be made. These are errors of the input or of the explorer, not findings about the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckError {
    /// The net is not well formed (NET-001, NET-006, NET-007, NET-010).
    Net(NetError),
    /// The description does not fit its schema, or has a control variable without a finite domain (DATA-001).
    Description(String),
    /// The initial marking does not fit the net (TRANS-008).
    Initial(Refusal),
    /// The process uses something the explorer does not cover yet.
    Unsupported(&'static str),
    /// A control variable has a domain that is too large to enumerate.
    Domain(String),
    /// One move would have more alternatives of the environment than the explorer builds at once.
    TooManyChoices,
    /// The reference stepper refused a move that the explorer found possible: the description does not fit the net, or
    /// the explorer is wrong.
    Refused { what: String, refusal: Refusal },
    /// The explorer contradicts itself.
    Internal(String),
    /// The configuration names a variable as set by the start data that is not a control variable of the process.
    StartData(String),
}

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheckError::Net(e) => write!(f, "the net is not well formed: {e:?}"),
            CheckError::Description(e) => write!(f, "the description does not fit: {e}"),
            CheckError::Initial(r) => write!(f, "the initial marking does not fit: {r}"),
            CheckError::Unsupported(what) => write!(f, "not supported by the model check: {what}"),
            CheckError::Domain(name) => {
                write!(f, "the domain of control variable {name:?} is too large")
            }
            CheckError::TooManyChoices => write!(
                f,
                "a move leaves the environment too many choices of control variables"
            ),
            CheckError::Refused { what, refusal } => {
                write!(f, "the stepper refused {what}: {refusal}")
            }
            CheckError::Internal(what) => write!(f, "internal error of the model check: {what}"),
            CheckError::StartData(name) => write!(
                f,
                "the configuration assumes the start sets {name:?}, which is not a control variable of the process"
            ),
        }
    }
}

impl std::error::Error for CheckError {}

/// A control variable with the values of its domain, in the order of the choices of the environment.
struct Control {
    name: String,
    domain: Vec<Value>,
    /// Whether the configuration assumes that the start data set it, so that no initial state leaves it unset.
    set_at_start: bool,
}

/// The domain of a control variable: `false`, `true`; the values of a range in ascending order; the allowed values of
/// an enum in text order (DATA-001).
fn domain_of(name: &str, v: &Variable) -> Result<Vec<Value>, CheckError> {
    match (&v.ty, &v.domain) {
        (Type::Bool, Domain::Any) => Ok(vec![Value::Bool(false), Value::Bool(true)]),
        (Type::Int, Domain::Range { lo, hi }) => {
            let size = i128::from(*hi) - i128::from(*lo) + 1;
            if size > i128::from(MAX_DOMAIN) {
                return Err(CheckError::Domain(name.to_string()));
            }
            Ok((*lo..=*hi).map(Value::Int).collect())
        }
        (Type::Text, Domain::Values(values)) => {
            if values.len() as u64 > MAX_DOMAIN {
                return Err(CheckError::Domain(name.to_string()));
            }
            Ok(values.iter().cloned().map(Value::Text).collect())
        }
        _ => Err(CheckError::Description(format!(
            "the control variable {name:?} has no finite domain"
        ))),
    }
}

/// The writes of one choice of the environment, and the choices in it that the model leaves open.
type Alternative = (Writes, Vec<Chosen>);

/// What the environment chooses for a control variable that a move writes.
enum Choice {
    /// A value that the model determines.
    Fixed(Option<Value>),
    /// Any value of the domain.
    Values,
    /// Any value of the domain, or unset.
    ValuesOrUnset,
    /// Any value of the domain, or none: an effect result may leave a result variable as it is (FIRE-011).
    ValuesOrLeave,
}

/// A choice the model leaves open: a variable and its value, or none.
type Chosen = (String, Option<Value>);

/// A move of the environment on an outbox entry: its kind, the reply and the choices it leaves open.
type Answer = (StepKind, Reply, Vec<Chosen>);

/// The moves from a state, and whether the instance is complete there (EXEC-007).
pub(crate) struct Expansion {
    pub moves: Vec<Move>,
    pub complete: bool,
    /// Whether nothing but the arrival of a message can move the instance, and it is not complete: it hangs unless a
    /// message helps.
    pub quiet: bool,
}

/// A move from a state: its step in the terms of a counterexample, and the state it leads to.
pub(crate) struct Move {
    pub step: Step,
    pub next: State,
}

/// What the explorer knows about a node of the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NodeKind {
    /// Created, not explored yet: the search ended before.
    Pending,
    /// Explored, with at least one move.
    Expanded,
    /// Explored, no token outside the message places and no move (EXEC-007): the instance is complete.
    Complete,
    /// Explored, no move at all (every message place is full), and not complete: the instance hangs.
    DeadEnd,
    /// A place holds more tokens than its capacity; not explored further (SOUND-006).
    Unsafe,
}

pub(crate) const NO_PARENT: u32 = u32::MAX;

/// A node of the explored graph: a pointer to the node it was first reached from, the number of the move in the
/// enumeration of that node (so that a run can be replayed), and its distance from the initial state.
pub(crate) struct Node {
    pub parent: u32,
    pub slot: u32,
    pub depth: u32,
    pub kind: NodeKind,
    /// Whether the state hangs unless a message arrives (see `Expansion::quiet`); set when it is explored.
    pub quiet: bool,
}

/// The explored graph (SOUND-002): nodes in the order of their creation, which is breadth-first order, and edges with
/// one edge for moves that lead to the same state.
pub(crate) struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<(u32, u32)>,
    /// Whether some move fires transition `t`.
    pub fired: Vec<bool>,
    /// The number of initial states; they are the first nodes.
    pub roots: usize,
    pub budget_reached: bool,
    /// The first node over the bound with the place and its token count, and the number of such nodes.
    pub first_unsafe: Option<(u32, usize, usize)>,
    pub unsafe_nodes: usize,
}

impl Graph {
    /// Whether every reachable state was explored (SOUND-008).
    pub fn exhaustive(&self) -> bool {
        !self.budget_reached && self.unsafe_nodes == 0
    }
}

/// A run from an initial state to a node: the start data that set control variables, the steps, the end state.
pub(crate) struct Run {
    pub start: Vec<(String, Value)>,
    pub steps: Vec<Step>,
    pub end: EndState,
}

pub(crate) struct Explorer<'a> {
    process: &'a Process,
    net: Net,
    controls: Vec<Control>,
    budget: usize,
    /// Whether a place is a message place.
    message_places: Vec<bool>,
    /// For every place, the first transition that takes a token from it.
    consumers: Vec<Option<usize>>,
    /// For an effect request: its transition and the index of the request, by result and failure place.
    effects: BTreeMap<(usize, usize), (usize, usize)>,
    /// For a timer request: its transition and the index of the request, by place.
    timers: BTreeMap<usize, (usize, usize)>,
    /// For every transition, the places it takes tokens from and how many (the nonzero weights of its `pre`). A
    /// transition with fewer tokens in one of them is not enabled; `expand` tests this before it asks the net.
    needs: Vec<Vec<(usize, usize)>>,
}

impl<'a> Explorer<'a> {
    pub fn new(
        process: &'a Process,
        configuration: &Configuration,
    ) -> Result<Explorer<'a>, CheckError> {
        let description = &process.description;
        description.validate().map_err(CheckError::Description)?;
        let net = process.net.build().map_err(CheckError::Net)?;
        let places = process.net.places;
        if !process
            .inbox
            .keys()
            .copied()
            .eq(process.net.inbox.iter().copied())
        {
            return Err(CheckError::Description(
                "the inbox kinds are not those of the inbox places".to_string(),
            ));
        }
        if process.capacities.len() != places || process.capacities.contains(&0) {
            return Err(CheckError::Description(
                "the capacities are not one number of at least 1 per place".to_string(),
            ));
        }
        // Two requests that share an inbox place would not be told apart by the abstract state.
        let mut answers = vec![0usize; places];
        for request in process.net.transitions.iter().flat_map(|t| &t.requests) {
            match *request {
                Request::Effect { result, failure } => {
                    answers[result] += 1;
                    answers[failure] += 1;
                }
                Request::Timer { place, .. } => answers[place] += 1,
            }
        }
        if answers.iter().any(|n| *n > 1) {
            return Err(CheckError::Unsupported(
                "an inbox place that several requests answer into",
            ));
        }
        let mut message_places = vec![false; places];
        let mut message_names = BTreeSet::new();
        for (&p, kind) in &process.inbox {
            if let InboxKind::Message { name, .. } = kind {
                if !message_names.insert(name.as_str()) {
                    return Err(CheckError::Description(format!(
                        "the message name {name:?} has two places"
                    )));
                }
                if answers[p] > 0 {
                    return Err(CheckError::Description(format!(
                        "the message place of {name:?} is also answered by a request"
                    )));
                }
                message_places[p] = true;
            }
        }
        let mut consumers = vec![None; places];
        for (t, transition) in process.net.transitions.iter().enumerate() {
            for (p, weight) in transition.pre.iter().enumerate() {
                if *weight > 0 && consumers[p].is_none() {
                    consumers[p] = Some(t);
                }
            }
        }
        let mut controls = Vec::new();
        for (name, v) in &description.schema.variables {
            if v.control {
                controls.push(Control {
                    name: name.clone(),
                    domain: domain_of(name, v)?,
                    set_at_start: configuration.start_set().contains(name),
                });
            }
        }
        // The description has no empty domain (checked above), so every variable the start sets has a value to take.
        if let Some(name) = configuration
            .start_set()
            .iter()
            .find(|name| !controls.iter().any(|c| &c.name == *name))
        {
            return Err(CheckError::StartData(name.clone()));
        }
        let mut effects = BTreeMap::new();
        let mut timers = BTreeMap::new();
        for (t, transition) in process.net.transitions.iter().enumerate() {
            for (i, request) in transition.requests.iter().enumerate() {
                match *request {
                    Request::Effect { result, failure } => {
                        effects.entry((result, failure)).or_insert((t, i));
                    }
                    Request::Timer { place, .. } => {
                        timers.entry(place).or_insert((t, i));
                    }
                }
            }
        }
        let needs = process
            .net
            .transitions
            .iter()
            .map(|t| {
                t.pre
                    .iter()
                    .copied()
                    .enumerate()
                    .filter(|&(_, weight)| weight > 0)
                    .collect()
            })
            .collect();
        let explorer = Explorer {
            process,
            net,
            controls,
            budget: configuration.budget(),
            message_places,
            consumers,
            effects,
            timers,
            needs,
        };
        // The first initial state tells whether the initial marking fits the net.
        explorer.initial_state(0)?;
        Ok(explorer)
    }

    /// The number of initial states (SOUND-004): every control variable is unset or holds a value of its domain, and
    /// each combination is one; a variable that the configuration assumes set by the start data is never unset.
    /// Saturates.
    fn initial_states(&self) -> usize {
        self.controls
            .iter()
            .fold(1usize, |n, c| n.saturating_mul(Self::starts(c)))
    }

    /// The number of values control variable `c` can have at the start: its domain, and unset unless the start sets it.
    fn starts(c: &Control) -> usize {
        c.domain.len() + usize::from(!c.set_at_start)
    }

    /// Initial state number `n`, from the creation of an instance with the start data that set the control variables
    /// of that combination (EXEC-008, DATA-007). The combinations are counted with the last control variable
    /// changing fastest, unset first.
    fn initial_state(&self, n: usize) -> Result<State, CheckError> {
        let mut rest = n;
        let mut values: Vec<(String, Value)> = Vec::new();
        for c in self.controls.iter().rev() {
            let radix = Self::starts(c);
            let digit = rest % radix;
            rest /= radix;
            let unset = usize::from(!c.set_at_start);
            if digit >= unset {
                values.push((c.name.clone(), c.domain[digit - unset].clone()));
            }
        }
        let data: Data = values.into_iter().collect();
        let mut state = State::create(
            &self.net,
            &self.process.description,
            &self.process.inbox,
            0,
            &self.process.counts,
            START,
            &data,
        )
        .map_err(CheckError::Initial)?;
        self.normalize(&mut state);
        Ok(state)
    }

    /// Drops what the abstraction forgets and clears the completion flag of the stepper.
    fn normalize(&self, s: &mut State) {
        s.complete = false;
        // The check keeps no message ids: a message of a name may arrive again (SOUND-003).
        s.messages.clear();
        s.entries.retain(|_, e| e.state == EntryState::Open);
        for token in &mut s.tokens {
            token.time = s.start;
        }
    }

    /// The number of tokens in every place.
    fn counts(&self, s: &State) -> Vec<usize> {
        let mut counts = vec![0; self.process.net.places];
        for t in &s.tokens {
            counts[t.place] += 1;
        }
        counts
    }

    /// The key of the abstract state of `s` (SOUND-002).
    fn key(&self, s: &State) -> Vec<u32> {
        let mut key: Vec<u32> = self.counts(s).into_iter().map(|n| n as u32).collect();
        for c in &self.controls {
            key.push(match s.data.get(&c.name) {
                None => 0,
                Some(v) => c
                    .domain
                    .iter()
                    .position(|d| d == v)
                    .map_or(u32::MAX, |i| i as u32 + 1),
            });
        }
        let mut open: Vec<[u32; 3]> = s
            .entries
            .values()
            .filter(|e| e.state == EntryState::Open)
            .map(|e| match &e.kind {
                Kind::Effect(f) => [1, f.result_place as u32, f.failure_place as u32],
                Kind::Timer { place, .. } => [2, *place as u32, 0],
            })
            .collect();
        open.sort_unstable();
        key.extend(open.into_iter().flatten());
        key
    }

    /// The most tokens place `p` may hold (EXEC-010): its capacity in the description, 1 unless the translation gives
    /// it more (TRANS-032). A message place is exempt (EXEC-006).
    fn capacity(&self, p: usize) -> Option<usize> {
        (!self.message_places[p]).then(|| self.process.capacities[p])
    }

    /// The first place that holds more tokens than its capacity, with its token count (SOUND-006).
    fn over_capacity(&self, s: &State) -> Option<(usize, usize)> {
        self.counts(s)
            .into_iter()
            .enumerate()
            .find(|(p, n)| self.capacity(*p).is_some_and(|c| *n > c))
    }

    /// What the environment may choose for the control variables `targets`: the product of the options of every
    /// target, the first target varying slowest. Returns the writes of every choice, and the choices that the model
    /// leaves open, for the counterexample.
    fn choices(&self, targets: &[(&str, Choice)]) -> Result<Vec<Alternative>, CheckError> {
        let mut out: Vec<Alternative> = vec![(Writes::new(), Vec::new())];
        for (name, choice) in targets {
            let domain = self
                .controls
                .iter()
                .find(|c| c.name == *name)
                .map_or(&[][..], |c| c.domain.as_slice());
            // Every option, with whether the model leaves it open.
            let mut options: Vec<(Option<Value>, bool)> = match choice {
                Choice::Fixed(v) => vec![(v.clone(), false)],
                _ => domain.iter().map(|v| (Some(v.clone()), true)).collect(),
            };
            match choice {
                Choice::ValuesOrUnset => options.push((None, true)),
                // The result writes nothing: the variable keeps its value; recorded as no value.
                Choice::ValuesOrLeave => options.push((None, true)),
                _ => {}
            }
            if out.len().saturating_mul(options.len()) > MAX_ALTERNATIVES {
                return Err(CheckError::TooManyChoices);
            }
            let mut next = Vec::with_capacity(out.len() * options.len());
            for (writes, chosen) in &out {
                for (value, open) in &options {
                    let mut w = writes.clone();
                    w.insert((*name).to_string(), value.clone());
                    let mut c = chosen.clone();
                    if *open {
                        c.push(((*name).to_string(), value.clone()));
                    }
                    next.push((w, c));
                }
            }
            out = next;
        }
        Ok(out)
    }

    /// Every move from `s`, in a fixed order: the firings by transition, the moves of the environment on outbox
    /// entries (answers, failures, timers) by entry, then the arrivals of messages by place (SOUND-003, SOUND-004). A
    /// move that leads to the same state as an earlier one stays in the list; the graph merges them. The instance is
    /// complete when it has no token outside the message places and no move but messages (EXEC-007); a complete
    /// instance has no move at all.
    pub fn expand(&self, s: &State) -> Result<Expansion, CheckError> {
        let description = &self.process.description;
        let inbox = &self.process.inbox;
        let marking = s
            .marking(&self.net)
            .map_err(|refusal| CheckError::Refused {
                what: "the marking of a state".to_string(),
                refusal,
            })?;
        let abs = Abstract {
            schema: &description.schema,
            data: &s.data,
        };
        let mut moves = Vec::new();
        // The net finds the lowest binding by a scan over all places; most transitions lack a token in an input
        // place, which the counts show at once. The cost of a state is then the places a transition needs, not all.
        let counts = self.counts(s);
        for t in 0..self.net.transition_count() {
            if self.needs[t]
                .iter()
                .any(|&(place, weight)| counts[place] < weight)
            {
                continue;
            }
            let Some(binding) = marking.lowest_binding(&self.net, t) else {
                continue;
            };
            let spec = description.transitions.get(t);
            let tri = match spec.and_then(|s| s.guard.as_ref()) {
                Some(g) => match abs.guard(g) {
                    Ok(tri) => tri,
                    // A guard that reads an unset control variable enables nothing (DATA-005).
                    Err(_) => continue,
                },
                None => Tri::True,
            };
            if !tri.possible() {
                continue;
            }
            let Ok(writes) = abs.writes(spec.map_or(&[], |s| s.data.as_slice())) else {
                continue;
            };
            let targets: Vec<(&str, Choice)> = writes
                .iter()
                .map(|(n, w)| {
                    let choice = match w {
                        Write::Known(v) => Choice::Fixed(v.clone()),
                        Write::Any => Choice::Values,
                        Write::AnyOrUnset => Choice::ValuesOrUnset,
                    };
                    (n.as_str(), choice)
                })
                .collect();
            for (writes, chosen) in self.choices(&targets)? {
                let mut next = s.clone();
                match next.fire(
                    &self.net,
                    description,
                    inbox,
                    t,
                    binding.clone(),
                    description.effects(t),
                    &writes,
                ) {
                    Ok(_) => {}
                    // The writes fail the check of the schema: the firing is not enabled (EXEC-003).
                    Err(Refusal::Data(_)) => continue,
                    Err(refusal) => {
                        return Err(CheckError::Refused {
                            what: format!("a firing of transition {t}"),
                            refusal,
                        });
                    }
                }
                self.normalize(&mut next);
                moves.push(Move {
                    step: Step {
                        kind: StepKind::Fire,
                        transition: t,
                        request: None,
                        message: None,
                        open_guard: tri == Tri::Unknown,
                        choices: chosen,
                    },
                    next,
                });
            }
        }
        for (id, entry) in &s.entries {
            if entry.state != EntryState::Open {
                continue;
            }
            // The kind of every move on this entry, with its reply and the choices it leaves open.
            let (origin, replies): ((usize, usize), Vec<Answer>) = match &entry.kind {
                Kind::Timer { place, .. } => (
                    self.timers.get(place).copied().unwrap_or_default(),
                    vec![(StepKind::Expire, Reply::Timer, Vec::new())],
                ),
                Kind::Effect(e) => {
                    // The environment chooses values of the result variables; the reply carries each under the
                    // alias of its variable (DATA-009).
                    let aliases: BTreeMap<&str, &str> = e
                        .results
                        .iter()
                        .map(|(a, v)| (v.as_str(), a.as_str()))
                        .collect();
                    let names: Vec<&str> = aliases
                        .keys()
                        .copied()
                        .filter(|n| self.controls.iter().any(|c| c.name == *n))
                        .collect();
                    let targets: Vec<(&str, Choice)> = names
                        .into_iter()
                        .map(|n| (n, Choice::ValuesOrLeave))
                        .collect();
                    let mut replies: Vec<Answer> = self
                        .choices(&targets)?
                        .into_iter()
                        .map(|(writes, chosen)| {
                            let values: Data = writes
                                .into_iter()
                                .filter_map(|(n, v)| {
                                    let alias = aliases
                                        .get(n.as_str())
                                        .map_or(n.clone(), |a| a.to_string());
                                    v.map(|v| (alias, v))
                                })
                                .collect();
                            let reply = Reply::Result {
                                time: s.start,
                                values,
                            };
                            (StepKind::Answer, reply, chosen)
                        })
                        .collect();
                    // The failure of a task with a catcher is a move too (SOUND-003).
                    if self.consumers[e.failure_place].is_some() {
                        let failure = Reply::Failure { time: s.start };
                        replies.push((StepKind::Fail, failure, Vec::new()));
                    }
                    (
                        self.effects
                            .get(&(e.result_place, e.failure_place))
                            .copied()
                            .unwrap_or_default(),
                        replies,
                    )
                }
            };
            for (kind, reply, chosen) in replies {
                let mut next = s.clone();
                next.answer(&self.net, description, *id, &reply)
                    .map_err(|refusal| CheckError::Refused {
                        what: format!("an answer to outbox entry {id}"),
                        refusal,
                    })?;
                self.normalize(&mut next);
                moves.push(Move {
                    step: Step {
                        kind,
                        transition: origin.0,
                        request: Some(origin.1),
                        message: None,
                        open_guard: false,
                        choices: chosen,
                    },
                    next,
                });
            }
        }
        let outside = s.tokens.iter().any(|t| !self.message_places[t.place]);
        let complete = moves.is_empty() && !outside;
        let quiet = moves.is_empty() && !complete;
        if !complete {
            self.messages(s, &mut moves)?;
        }
        Ok(Expansion {
            moves,
            complete,
            quiet,
        })
    }

    /// The arrivals of messages: one for every message place that holds no token (EXEC-006), with the values the
    /// environment chooses for the control variables the message may write (SOUND-003, SOUND-004).
    fn messages(&self, s: &State, moves: &mut Vec<Move>) -> Result<(), CheckError> {
        let description = &self.process.description;
        for (&place, kind) in &self.process.inbox {
            let InboxKind::Message { name, writes } = kind else {
                continue;
            };
            if s.tokens.iter().any(|t| t.place == place) {
                continue;
            }
            let targets: Vec<(&str, Choice)> = writes
                .iter()
                .filter(|n| self.controls.iter().any(|c| &c.name == *n))
                .map(|n| (n.as_str(), Choice::ValuesOrLeave))
                .collect();
            for (writes, chosen) in self.choices(&targets)? {
                let values: Data = writes
                    .into_iter()
                    .filter_map(|(n, v)| v.map(|v| (n, v)))
                    .collect();
                let message = Message {
                    name: name.clone(),
                    id: "message".to_string(),
                    time: s.start,
                    values,
                };
                let mut next = s.clone();
                next.message(&self.net, description, &self.process.inbox, &message)
                    .map_err(|refusal| CheckError::Refused {
                        what: format!("the arrival of message {name:?}"),
                        refusal,
                    })?;
                self.normalize(&mut next);
                moves.push(Move {
                    step: Step {
                        kind: StepKind::Message,
                        transition: self.consumers[place].unwrap_or_default(),
                        request: None,
                        message: Some(name.clone()),
                        open_guard: false,
                        choices: chosen,
                    },
                    next,
                });
            }
        }
        Ok(())
    }

    /// The breadth-first search from the initial states with the budget (SOUND-008): at most `budget` states are
    /// created. A state that holds too many tokens is a node but is not explored further (SOUND-006).
    pub fn explore(&self) -> Result<Graph, CheckError> {
        let mut graph = Graph {
            nodes: Vec::new(),
            edges: Vec::new(),
            fired: vec![false; self.net.transition_count()],
            roots: 0,
            budget_reached: false,
            first_unsafe: None,
            unsafe_nodes: 0,
        };
        let mut visited: HashMap<Vec<u32>, u32> = HashMap::new();
        let mut queue: VecDeque<(u32, State)> = VecDeque::new();
        for n in 0..self.initial_states() {
            if graph.nodes.len() >= self.budget {
                graph.budget_reached = true;
                break;
            }
            let state = self.initial_state(n)?;
            let j = graph.nodes.len() as u32;
            visited.insert(self.key(&state), j);
            let mut kind = NodeKind::Pending;
            if let Some((place, tokens)) = self.over_capacity(&state) {
                kind = NodeKind::Unsafe;
                graph.unsafe_nodes += 1;
                graph.first_unsafe.get_or_insert((j, place, tokens));
            } else {
                queue.push_back((j, state));
            }
            graph.nodes.push(Node {
                parent: NO_PARENT,
                slot: 0,
                depth: 0,
                kind,
                quiet: false,
            });
            graph.roots += 1;
        }
        'search: while let Some((i, s)) = queue.pop_front() {
            let Expansion {
                moves,
                complete,
                quiet,
            } = self.expand(&s)?;
            let count = moves.len();
            let mut targets = Vec::with_capacity(count);
            for (slot, m) in moves.into_iter().enumerate() {
                if m.step.kind == StepKind::Fire {
                    graph.fired[m.step.transition] = true;
                }
                let key = self.key(&m.next);
                let j = match visited.get(&key) {
                    Some(&j) => j,
                    None => {
                        if graph.nodes.len() >= self.budget {
                            graph.budget_reached = true;
                            break 'search;
                        }
                        let j = graph.nodes.len() as u32;
                        let depth = graph.nodes[i as usize].depth + 1;
                        let mut kind = NodeKind::Pending;
                        if let Some((place, tokens)) = self.over_capacity(&m.next) {
                            kind = NodeKind::Unsafe;
                            graph.unsafe_nodes += 1;
                            graph.first_unsafe.get_or_insert((j, place, tokens));
                        } else {
                            queue.push_back((j, m.next));
                        }
                        graph.nodes.push(Node {
                            parent: i,
                            slot: slot as u32,
                            depth,
                            kind,
                            quiet: false,
                        });
                        visited.insert(key, j);
                        j
                    }
                };
                targets.push(j);
            }
            targets.sort_unstable();
            targets.dedup();
            graph.edges.extend(targets.into_iter().map(|j| (i, j)));
            graph.nodes[i as usize].quiet = quiet;
            graph.nodes[i as usize].kind = if complete {
                NodeKind::Complete
            } else if count > 0 {
                NodeKind::Expanded
            } else {
                NodeKind::DeadEnd
            };
        }
        Ok(graph)
    }

    /// The run to `node`, found by replaying the moves of its path from its initial state, and the end state
    /// (SOUND-011).
    pub fn run_to(&self, graph: &Graph, node: u32) -> Result<Run, CheckError> {
        let mut slots = Vec::new();
        let mut at = node;
        while graph.nodes[at as usize].parent != NO_PARENT {
            slots.push(graph.nodes[at as usize].slot as usize);
            at = graph.nodes[at as usize].parent;
        }
        slots.reverse();
        // The initial states are the first nodes, in the order of their numbers.
        let mut state = self.initial_state(at as usize)?;
        let start = self
            .controls
            .iter()
            .filter_map(|c| state.data.get(&c.name).map(|v| (c.name.clone(), v.clone())))
            .collect();
        let mut steps = Vec::with_capacity(slots.len());
        for slot in slots {
            let m = self
                .expand(&state)?
                .moves
                .into_iter()
                .nth(slot)
                .ok_or_else(|| CheckError::Internal("a path does not replay".to_string()))?;
            steps.push(m.step);
            state = m.next;
        }
        if steps.len() != graph.nodes[node as usize].depth as usize {
            return Err(CheckError::Internal(
                "a path has not the length of its depth".to_string(),
            ));
        }
        let consistent = match graph.nodes[node as usize].kind {
            NodeKind::DeadEnd => {
                let e = self.expand(&state)?;
                e.moves.is_empty() && !e.complete
            }
            NodeKind::Complete => self.expand(&state)?.complete,
            NodeKind::Expanded => self.expand(&state)?.quiet == graph.nodes[node as usize].quiet,
            NodeKind::Unsafe => self.over_capacity(&state).is_some(),
            NodeKind::Pending => true,
        };
        if !consistent {
            return Err(CheckError::Internal(
                "the end of a replayed path is not the node it replays".to_string(),
            ));
        }
        Ok(Run {
            start,
            steps,
            end: self.end_state(&state),
        })
    }

    /// Replays the actual report, by step identity rather than the graph's parent slots (SOUND-011).
    /// `expand` takes each move through the reference stepper and checks the guard and writes under SOUND-004:
    /// exact control data, recorded open guards, and only the recorded legal choices of the environment.
    pub fn replay(&self, run: &crate::Counterexample) -> Result<(), CheckError> {
        self.replay_state(run).map(|_| ())
    }

    fn replay_state(&self, run: &crate::Counterexample) -> Result<State, CheckError> {
        let invalid =
            |what: &str| CheckError::Internal(format!("counterexample does not replay: {what}"));
        let data: Data = run.start.iter().cloned().collect();
        if data.len() != run.start.len()
            || data.iter().any(|(name, value)| {
                !self
                    .controls
                    .iter()
                    .any(|c| c.name == *name && c.domain.contains(value))
            })
            || self
                .controls
                .iter()
                .any(|c| c.set_at_start && !data.contains_key(&c.name))
        {
            return Err(invalid("invalid start data"));
        }
        let mut state = State::create(
            &self.net,
            &self.process.description,
            &self.process.inbox,
            0,
            &self.process.counts,
            START,
            &data,
        )
        .map_err(|_| invalid("creation refused"))?;
        self.normalize(&mut state);
        for (i, step) in run.steps.iter().enumerate() {
            if step.kind == StepKind::Fire {
                self.reference_guard(&state, step)?;
            }
            let next = self
                .expand(&state)?
                .moves
                .into_iter()
                .find(|m| m.step == *step)
                .ok_or_else(|| {
                    invalid(&format!(
                        "step {} is not enabled with its recorded choices",
                        i + 1
                    ))
                })?;
            state = next.next;
        }
        if self.end_state(&state) != run.end {
            return Err(invalid("end state differs"));
        }
        Ok(state)
    }

    /// Independently ask the reference stepper to enable the firing. Only an explicitly recorded open guard
    /// takes its outcome from the run. Exact guard leaves remain expressions evaluated by the reference stepper.
    fn reference_guard(&self, state: &State, step: &Step) -> Result<(), CheckError> {
        let mut description = self.process.description.clone();
        let t = step.transition;
        if t >= self.net.transition_count() {
            return Err(CheckError::Internal(
                "replayed transition is out of range".into(),
            ));
        }
        if let Some(spec) = description.transitions.get_mut(t) {
            if let Some(guard) = &spec.guard {
                let abs = Abstract {
                    schema: &description.schema,
                    data: &state.data,
                };
                spec.guard = Some(if step.open_guard {
                    getriebe_store::expr::boolean(true)
                } else {
                    abs.replay_guard(guard).map_err(|e| {
                        CheckError::Internal(format!("replayed guard cannot be evaluated: {e:?}"))
                    })?
                });
            }
            // Abstract writes and their recorded choices are checked separately; do not evaluate discarded data.
            spec.data.clear();
        }
        state
            .enabled(&self.net, &description, t)
            .map_err(|refusal| CheckError::Refused {
                what: format!("the reference guard of replayed transition {t}"),
                refusal,
            })?;
        Ok(())
    }

    /// The blocked consumers of a quiet stuck state, including false or unevaluable guards (SOUND-005).
    /// If moves remain, reconstructs the reachable graph to identify the transitions on nonterminating cycles.
    pub(crate) fn stuck_transitions(
        &self,
        run: &crate::Counterexample,
    ) -> Result<Vec<usize>, CheckError> {
        let state = self.replay_state(run)?;
        if self.expand(&state)?.quiet {
            let counts = self.counts(&state);
            // Quiet means no firing is possible. Every consumer holding an input token is blocked, whether
            // it lacks another token or its guard or data function cannot proceed. The place's origin may
            // name its producer, so it cannot identify the waiting node.
            return Ok(self
                .needs
                .iter()
                .enumerate()
                .filter(|(_, inputs)| inputs.iter().any(|&(place, _)| counts[place] > 0))
                .map(|(transition, _)| transition)
                .collect());
        }
        let mut visited = HashMap::from([(self.key(&state), 0usize)]);
        let mut queue = VecDeque::from([(0usize, state)]);
        let mut edges: crate::cycles::Edges = vec![Vec::new()];
        while let Some((from, state)) = queue.pop_front() {
            for m in self.expand(&state)?.moves {
                let key = self.key(&m.next);
                let to = if let Some(&to) = visited.get(&key) {
                    to
                } else {
                    if visited.len() >= self.budget {
                        return Err(CheckError::Internal(
                            "loop diagnostic exceeded the explored budget".into(),
                        ));
                    }
                    let to = edges.len();
                    visited.insert(key, to);
                    edges.push(Vec::new());
                    queue.push_back((to, m.next));
                    to
                };
                edges[from].push((
                    to,
                    (m.step.kind == StepKind::Fire).then_some(m.step.transition),
                ));
            }
            edges[from].sort_unstable();
            edges[from].dedup();
        }
        Ok(crate::cycles::transitions(&edges))
    }

    /// The end state of a counterexample (SOUND-011).
    fn end_state(&self, s: &State) -> EndState {
        let counts = self.counts(s);
        let tokens = counts
            .iter()
            .enumerate()
            .filter(|(_, n)| **n > 0)
            .map(|(p, n)| (p, *n))
            .collect();
        let open = s
            .entries
            .values()
            .filter(|e| e.state == EntryState::Open)
            .map(|e| match &e.kind {
                Kind::Effect(f) => {
                    let (transition, request) = self
                        .effects
                        .get(&(f.result_place, f.failure_place))
                        .copied()
                        .unwrap_or_default();
                    OpenRequest {
                        kind: StepKind::Answer,
                        transition,
                        request,
                    }
                }
                Kind::Timer { place, .. } => {
                    let (transition, request) = self.timers.get(place).copied().unwrap_or_default();
                    OpenRequest {
                        kind: StepKind::Expire,
                        transition,
                        request,
                    }
                }
            })
            .collect();
        let control = self
            .controls
            .iter()
            .map(|c| (c.name.clone(), s.data.get(&c.name).cloned()))
            .collect();
        let waiting = self
            .process
            .net
            .transitions
            .iter()
            .enumerate()
            .filter_map(|(transition, t)| {
                let holds_some = t
                    .pre
                    .iter()
                    .zip(&counts)
                    .any(|(need, have)| *need > 0 && *have > 0);
                let missing: Vec<usize> = t
                    .pre
                    .iter()
                    .zip(&counts)
                    .enumerate()
                    .filter(|(_, (need, have))| need > have)
                    .map(|(p, _)| p)
                    .collect();
                (holds_some && !missing.is_empty()).then_some(Waiting {
                    transition,
                    missing,
                })
            })
            .collect();
        EndState {
            tokens,
            open,
            control,
            waiting,
        }
    }
}

#[cfg(test)]
mod replay_tests {
    use super::*;
    use getriebe_core::net::Transition;
    use getriebe_store::driver::{Description, TransitionSpec};
    use getriebe_store::expr::{boolean, or, var};
    use getriebe_store::{DataSchema, Variable};

    // SOUND-004, SOUND-011: even if the explorer admitted a false exact guard, the reference stepper rejects
    // that admission independently. A known-true mixed guard keeps exact leaves and abstracts discarded ones.
    #[test]
    fn reference_guard_rejects_a_false_exact_guard_independently() {
        let net = Net::new(
            1,
            vec![],
            vec![Transition {
                pre: vec![1],
                post: vec![1],
                requests: vec![],
                withdraw: vec![],
            }],
        )
        .unwrap();
        let description = Description {
            schema: DataSchema::new([("raw".into(), Variable::new(Type::Bool))]),
            transitions: vec![TransitionSpec {
                guard: Some(boolean(false)),
                ..Default::default()
            }],
        };
        let mut p = Process::from_net("guard", &net, &[1], description);
        let step = Step {
            kind: StepKind::Fire,
            transition: 0,
            request: None,
            message: None,
            open_guard: false,
            choices: vec![],
        };
        let explorer = Explorer::new(&p, &Configuration::default()).unwrap();
        let state = explorer.initial_state(0).unwrap();
        assert!(matches!(
            explorer.reference_guard(&state, &step),
            Err(CheckError::Refused {
                refusal: Refusal::Guard,
                ..
            })
        ));
        p.description.transitions[0].guard = Some(or(var("raw"), boolean(true)));
        let explorer = Explorer::new(&p, &Configuration::default()).unwrap();
        explorer.reference_guard(&state, &step).unwrap();
    }
}
