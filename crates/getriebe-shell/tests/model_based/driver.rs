//! The driver of the model-based tests: replays a run of the protocol model (`models/quint/protocol.qnt`), read from an
//! ITF trace, step by step against the state machine of the shell over a store, and compares the two after every
//! step.
//!
//! **The net.** The model's net core is abstract: an instance may request effects, set timers and begin catches up
//! to its budgets, consume the oldest token of an inbox place, withdraw the results or the timers, cancel a scope,
//! catch the oldest message of a message place, or complete once nothing is under way. [`Shape`] is a net with exactly these choices,
//! built from the budgets that the trace names in its metadata and the message names of its state: a finishing
//! transition is enabled exactly when the model's completion is, and its firing leaves the instance without a token
//! outside the message places, so the store completes it in the same transaction (FIRE-008): the model's `complete`
//! record corresponds to the firing of a finishing transition and the completion record after it. Every other firing
//! corresponds to one record.
//!
//! **The steps.** Traces of `quint test` carry no action names, so the driver infers the action of every step from
//! the change of state (the phase of a shell worker, the clock, the reports, the attempts of the outbox entries, ...)
//! and maps it onto the shell:
//!
//! | Model | Shell |
//! |---|---|
//! | `begin` | the pending read of the instance is answered with the firing the model chose (CONC-003: any choice) |
//! | `clearHint`, `recheck` | the pending read, answered by the shell's own choice, finds nothing to fire |
//! | `commit` | the pending firing is committed; with a store error the fault wrapper fails the commit, durable or lost |
//! | `reply` | the reply of the commit reaches the machine (it is given earlier if a later step needs its outbox entries) |
//! | `issue` | the effect worker's lease of the first attempt is written; the reply waits |
//! | `dispatch`, `holdBack` | the reply of the lease reaches the machine, at the time of the lease or at the current time |
//! | `expire` | the effect worker is told the time and writes the next lease or the failure token |
//! | `report` | the handler of the attempt reports, or after a crash an external worker answers through the store |
//! | `timerFire` | the timer service writes the timer token |
//! | `tick` | the clock moves by one tick, [`TICK`] milliseconds |
//! | `crash` | the machine and everything under way are dropped, the store is reopened and the machine starts again |
//! | `receiveMessage` | the store takes the message as `Engine::message` does, and an accepted message wakes the instance |
//!
//! The model lets the shell hand an attempt out at any time before it watches the expiry; the shell decides when the
//! machine takes the reply to the lease (CONC-010). The driver gives the reply as late as the model's step allows: a
//! `holdBack` and the `dispatch` of the last attempt at the current time, the `dispatch` of an earlier attempt at the
//! time of the lease (the machine took the reply at once, and the attempt reached its worker later). The shell must
//! then hand out or hold back as the model did. A firing that withdraws an entry keeps its reply for the model's
//! `reply`: from then on the shell must ask nothing for the entry (FIRE-012, CONC-010).
//!
//! **The comparison.** After every step the durable state of the store is projected onto the model's (versions,
//! journals with the accepted messages, inbox and message tokens, outbox entries with attempts, leases and outcomes,
//! completion) and must be equal. Of the volatile state the driver compares what the shell exposes: whether the
//! machine has stopped, the attempts handed out, the replies, the answers to senders of messages, the ready hints of
//! instances that no worker holds, the watched leases, and that the timer service writes no token and the effect
//! worker expires no lease before the model may. After the last step the clock passes every deadline and lease, and
//! the shell must still ask nothing for the entries it has seen withdrawn.

use super::itf::{Trace, Value};
use crate::common::transition;
use getriebe_core::net::{Net, Request, Timestamp, Transition};
use getriebe_shell::choice;
use getriebe_shell::effects::{self, Report};
use getriebe_shell::engine::{Delivery, Rejection};
use getriebe_shell::machine::{self, Command, Event, Last, Machine, Notice, Plan, Prepared};
use getriebe_shell::read::{self, View};
use getriebe_shell::{outbox, timers};
use getriebe_store::driver::{Description, TransitionSpec};
use getriebe_store::fault::{Durability, Kind};
use getriebe_store::{
    Answer, Attempt, Bundle, Commit, Data, Deployed, EffectSpec, EntryKind, EntryState, Fault,
    Faulty, FireArgs, InboxKind, Instance, InstanceId, Message, OutboxEntry, OutboxId, Outcome,
    Process, ProcessId, Record, Store, StoreError, Version,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

/// The length of a tick of the model's clock, in milliseconds.
pub const TICK: Timestamp = 1000;
/// The model's `LEASE` and `MAX_ATTEMPTS` of an effect; a trace with effects must have them (`Driver::replay`).
pub const LEASE_TICKS: u64 = 1;
pub const MAX_ATTEMPTS: Attempt = 2;

/// Places of the abstract net (see [`Shape`]); the message places follow from [`MESSAGES`] on, one per message name.
const E0: usize = 0;
const E1: usize = 1;
const ED: usize = 2;
const RES: usize = 3;
const FAIL: usize = 4;
const T0: usize = 5;
const T1: usize = 6;
const TD: usize = 7;
const TIM: usize = 8;
const C0: usize = 9;
const C1: usize = 10;
const CD: usize = 11;
const RUN: usize = 12;
const MESSAGES: usize = 13;

/// Transitions of the abstract net with a fixed index; the withdraws, catches and finishing transitions follow.
const REQUEST: usize = 0;
const SET_TIMER: usize = 1;
const TAKE_RESULT: usize = 2;
const TAKE_FAILURE: usize = 3;
const TAKE_TIMER: usize = 4;
const AWAIT: usize = 5;

/// The budgets of an instance in the model: how many effects it may request (`MAX_EFFECTS` if it is one of
/// `EFFECT_INSTANCES`, else none), timers it may set (`MAX_TIMERS`) and catches it may begin (`MAX_CATCHES` if there is
/// a message name, else none), and whether firings may withdraw the results and the timers (`WITHDRAW_PLACES`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Budgets {
    pub effects: usize,
    pub timers: usize,
    pub catches: usize,
    pub withdraw_results: bool,
    pub withdraw_timers: bool,
    pub cancel_results: bool,
    pub cancel_timers: bool,
}

/// What a transition of the abstract net stands for: the kind of the model's firing, its place (the place of a
/// consumption, a withdraw or a catch, else empty) and, for a withdraw, how many effects or timers under way it takes
/// back.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Fires {
    kind: &'static str,
    place: String,
    weight: usize,
}

/// The net of the model's abstract net core for one instance, with its initial counts and its message places.
///
/// The budget of each kind of request is a place with one token per request: `E0` for effects, `T0` for timers, `C0`
/// for catches. A token moves to `E1`, `T1` or `C1` while its effect, timer or catch is under way (requested, and not
/// yet answered and consumed, or withdrawn; begun and not yet caught), and on to `ED`, `TD` or `CD` once it is done.
/// The inbox places are `RES` and `FAIL` (the model's `results`), `TIM` (`timers`) and one message place per message
/// name. The transitions:
///
/// - `REQUEST`, `SET_TIMER`, `AWAIT`: from the budget to under way, with the request of an effect or a timer;
/// - `TAKE_RESULT`, `TAKE_FAILURE`, `TAKE_TIMER`: a token of the inbox place and one under way to done (the model's
///   consumption);
/// - one withdraw per place that firings may withdraw and number `j` of requests under way: `j` tokens from `E1` (or `T1`) to `ED` (or `TD`),
///   with a reset of `RES` and `FAIL` (or `TIM`); the driver takes the one for all that are under way, as the model's
///   withdraw takes back the place and every open entry that answers into it (NET-010, FIRE-012);
/// - cancel variants reset the ordinary places and inbox places of the scope; the trace chooses
///   the variant for the current number under way, as for withdraw; message places stay;
/// - one catch per message place: a token of the place and one of `C1` to `CD`;
/// - one finishing transition per way to split each budget between its budget place and its done place, which also
///   takes the token of `RUN`.
///
/// A finishing transition is enabled exactly when the model's completion is (no effect, timer or catch under way, so
/// no token in an inbox place outside the message places and no open entry), and its firing leaves the instance
/// without a token outside the message places, so the store completes it in the same transaction (FIRE-008, EXEC-007):
/// the model's `complete` record corresponds to the firing of a finishing transition and the completion record after
/// it. Every other firing of the model is enabled exactly when its transition is, and corresponds to one record.
pub struct Shape {
    pub net: Net,
    pub counts: Vec<usize>,
    /// The kinds of the message places, by place.
    pub inbox: BTreeMap<usize, InboxKind>,
    /// The message names, the name of place `MESSAGES + k` at `k`.
    names: Vec<String>,
    /// What each transition stands for.
    fires: Vec<Fires>,
}

impl Shape {
    /// The net for an instance with `budgets` and the message places `names`, with timers of `deadline` ticks.
    pub fn new(budgets: Budgets, names: &[String], deadline: u64) -> Shape {
        let places = MESSAGES + names.len();
        let mut transitions = Vec::new();
        let mut fires = Vec::new();
        let mut add = |kind: &'static str,
                       place: &str,
                       weight: usize,
                       pre: &[(usize, usize)],
                       post: &[(usize, usize)],
                       requests: Vec<Request>,
                       withdraw: Vec<usize>| {
            let pre: Vec<_> = pre.iter().copied().filter(|&(_, w)| w > 0).collect();
            let post: Vec<_> = post.iter().copied().filter(|&(_, w)| w > 0).collect();
            transitions.push(Transition {
                withdraw,
                ..transition(places, &pre, &post, requests)
            });
            fires.push(Fires {
                kind,
                place: place.to_string(),
                weight,
            });
        };
        let effect = Request::Effect {
            result: RES,
            failure: FAIL,
        };
        let timer = Request::Timer {
            place: TIM,
            duration: deadline * TICK,
        };
        add(
            "effect",
            "",
            0,
            &[(E0, 1)],
            &[(E1, 1)],
            vec![effect],
            vec![],
        );
        add("timer", "", 0, &[(T0, 1)], &[(T1, 1)], vec![timer], vec![]);
        add(
            "consume",
            "results",
            0,
            &[(RES, 1), (E1, 1)],
            &[(ED, 1)],
            vec![],
            vec![],
        );
        add(
            "consume",
            "results",
            0,
            &[(FAIL, 1), (E1, 1)],
            &[(ED, 1)],
            vec![],
            vec![],
        );
        add(
            "consume",
            "timers",
            0,
            &[(TIM, 1), (T1, 1)],
            &[(TD, 1)],
            vec![],
            vec![],
        );
        add("await", "", 0, &[(C0, 1)], &[(C1, 1)], vec![], vec![]);
        for j in (1..=budgets.effects).filter(|_| budgets.withdraw_results) {
            add(
                "withdraw",
                "results",
                j,
                &[(E1, j)],
                &[(ED, j)],
                vec![],
                vec![RES, FAIL],
            );
        }
        for j in (1..=budgets.timers).filter(|_| budgets.withdraw_timers) {
            add(
                "withdraw",
                "timers",
                j,
                &[(T1, j)],
                &[(TD, j)],
                vec![],
                vec![TIM],
            );
        }
        // NET-010, TRANS-005: choose the variant for the current number under way.
        // Reset the ordinary places as well as the inbox places; the done counters
        // live outside the scope. RUN keeps the instance alive until `complete`.
        // As for withdraw, the trace chooses the variant that takes everything.
        if budgets.cancel_results || budgets.cancel_timers {
            for e in 0..=if budgets.cancel_results {
                budgets.effects
            } else {
                0
            } {
                for t in 0..=if budgets.cancel_timers {
                    budgets.timers
                } else {
                    0
                } {
                    for c in 0..=budgets.catches {
                        if e + t + c == 0 {
                            continue;
                        }
                        let trigger = if e > 0 {
                            E1
                        } else if t > 0 {
                            T1
                        } else {
                            C1
                        };
                        let mut reset = vec![C1];
                        if budgets.cancel_results {
                            reset.extend([E1, RES, FAIL]);
                        }
                        if budgets.cancel_timers {
                            reset.extend([T1, TIM]);
                        }
                        add(
                            "cancel",
                            &format!("{e}/{t}/{c}"),
                            0,
                            &[(RUN, 1), (trigger, 1)],
                            &[(RUN, 1), (ED, e), (TD, t), (CD, c)],
                            vec![],
                            reset,
                        );
                    }
                }
            }
        }
        for (k, name) in names.iter().enumerate() {
            add(
                "catch",
                name,
                0,
                &[(C1, 1), (MESSAGES + k, 1)],
                &[(CD, 1)],
                vec![],
                vec![],
            );
        }
        for e in 0..=budgets.effects {
            for t in 0..=budgets.timers {
                for c in 0..=budgets.catches {
                    let pre = [
                        (RUN, 1),
                        (E0, e),
                        (ED, budgets.effects - e),
                        (T0, t),
                        (TD, budgets.timers - t),
                        (C0, c),
                        (CD, budgets.catches - c),
                    ];
                    add("complete", "", 0, &pre, &[], vec![], vec![]);
                }
            }
        }
        let mut inbox_places = vec![RES, FAIL, TIM];
        inbox_places.extend((0..names.len()).map(|k| MESSAGES + k));
        let net = Net::new(places, inbox_places, transitions).unwrap();
        let mut counts = vec![0; places];
        counts[E0] = budgets.effects;
        counts[T0] = budgets.timers;
        counts[C0] = budgets.catches;
        counts[RUN] = 1;
        let inbox = names
            .iter()
            .enumerate()
            .map(|(k, name)| {
                (
                    MESSAGES + k,
                    InboxKind::Message {
                        name: name.clone(),
                        writes: Default::default(),
                    },
                )
            })
            .collect();
        Shape {
            net,
            counts,
            inbox,
            names: names.to_vec(),
            fires,
        }
    }

    /// The message name of place `place`, if it is a message place.
    fn name_of(&self, place: usize) -> Option<&str> {
        place
            .checked_sub(MESSAGES)
            .and_then(|k| self.names.get(k))
            .map(String::as_str)
    }

    /// The transition that stands for a firing of `kind` in `place` that takes back `weight` requests.
    fn find(&self, kind: &str, place: &str, weight: usize) -> Option<usize> {
        self.fires
            .iter()
            .position(|f| f.kind == kind && f.place == place && f.weight == weight)
    }
}

/// The description of the abstract net: the effect has the model's attempt limit and lease (CONC-008).
pub fn description() -> Description {
    Description {
        schema: Default::default(),
        transitions: vec![TransitionSpec {
            effects: vec![EffectSpec {
                handler: "work".to_string(),
                attempt_limit: MAX_ATTEMPTS,
                lease_duration: LEASE_TICKS * TICK,
                inputs: Default::default(),
                results: Default::default(),
            }],
            guard: None,
            data: vec![],
        }],
    }
}

/// How a replay ended early.
#[derive(Debug)]
pub enum Divergence {
    /// The step is not one the shell can take by design (two shell workers on one instance, a message between
    /// instances).
    NotShellRun { step: usize, why: String },
    /// The driver cannot tell which action the step takes: the trace is of another model, or the model has an
    /// action the driver does not know.
    Unknown { step: usize, why: String },
    /// The shell could not take the step, or its state differs from the model's afterwards.
    Mismatch {
        step: usize,
        action: String,
        why: String,
    },
}

impl fmt::Display for Divergence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Divergence::NotShellRun { step, why } => {
                write!(f, "step {step} is not a run of the shell: {why}")
            }
            Divergence::Unknown { step, why } => {
                write!(f, "step {step}: the driver cannot tell the action: {why}")
            }
            Divergence::Mismatch { step, action, why } => {
                write!(f, "step {step} ({action}): {why}")
            }
        }
    }
}

/// What a replay did: the number of steps per kind of action.
#[derive(Debug, Default)]
pub struct Stats {
    pub steps: BTreeMap<String, usize>,
}

impl Stats {
    pub fn add(&mut self, other: &Stats) {
        for (k, n) in &other.steps {
            *self.steps.entry(k.clone()).or_default() += n;
        }
    }
}

/// A model id of an outbox entry: the owning instance and its counter.
type ModelId = (String, i64);

/// A model step, inferred from the change of state.
#[derive(Clone, Debug)]
enum Action {
    Begin {
        worker: i64,
        inst: String,
        firing: Value,
    },
    ClearHint {
        inst: String,
    },
    Recheck,
    Commit {
        inst: String,
        firing: Value,
        error: Option<Durability>,
    },
    Reply {
        inst: String,
    },
    Issue {
        id: ModelId,
    },
    Dispatch {
        id: ModelId,
        attempt: Attempt,
    },
    HoldBack {
        id: ModelId,
        attempt: Attempt,
    },
    Expire {
        id: ModelId,
    },
    Report {
        id: ModelId,
        attempt: Attempt,
    },
    TimerFire {
        id: ModelId,
    },
    Tick,
    Crash,
    /// A sender outside the engine sends a message.
    Receive {
        inst: String,
        name: String,
        mid: i64,
    },
    /// A step of message delivery between instances, which the shell does not have yet.
    Deliver,
    Stutter,
}

impl Action {
    /// The kind of the step for the statistics; commits by outcome, expiries and reports by what they lead to.
    fn kind(&self, next: &Value) -> String {
        match self {
            Action::Begin { .. } => "begin".into(),
            Action::ClearHint { .. } => "clearHint".into(),
            Action::Recheck => "recheck".into(),
            Action::Commit {
                error: None, inst, ..
            } => {
                let replying = next
                    .get("shell")
                    .get("workers")
                    .pairs()
                    .iter()
                    .any(|(_, w)| {
                        w.get("phase").str() == "replying" && w.get("inst").str() == inst
                    });
                if replying {
                    "commit".into()
                } else {
                    "commit-conflict".into()
                }
            }
            Action::Commit {
                error: Some(Durability::Durable),
                ..
            } => "commit-durable-error".into(),
            Action::Commit {
                error: Some(Durability::Lost),
                ..
            } => "commit-lost-error".into(),
            Action::Reply { .. } => "reply".into(),
            Action::Issue { .. } => "issue".into(),
            Action::Dispatch { .. } => "dispatch".into(),
            Action::HoldBack { .. } => "holdBack".into(),
            Action::Expire { id } => {
                if entry_of(next, id).get("open").bool() {
                    "expire-retry".into()
                } else {
                    "expire-fail".into()
                }
            }
            Action::Report { .. } => "report".into(),
            Action::TimerFire { .. } => "timerFire".into(),
            Action::Tick => "tick".into(),
            Action::Crash => "crash".into(),
            Action::Receive { .. } => "receiveMessage".into(),
            Action::Deliver => "deliver".into(),
            Action::Stutter => "stutter".into(),
        }
    }
}

impl Action {
    /// The action as the model names it, with the kind of a firing instead of the whole record.
    fn describe(&self) -> String {
        match self {
            Action::Begin {
                worker,
                inst,
                firing,
            } => format!(
                "begin({worker}, {inst}, {} {})",
                firing.get("kind").str(),
                firing.get("place").str()
            ),
            Action::ClearHint { inst } => format!("clearHint({inst})"),
            Action::Commit { inst, error, .. } => format!("commit({inst}, {error:?})"),
            Action::Receive { inst, name, mid } => format!("receiveMessage({inst}, {name}, {mid})"),
            Action::Reply { inst } => format!("reply({inst})"),
            other => format!("{other:?}"),
        }
    }
}

fn s(v: &str) -> Value {
    Value::Str(v.to_string())
}

fn model_id(v: &Value) -> ModelId {
    let t = v.items();
    (t[0].str().to_string(), t[1].int())
}

fn id_value(id: &ModelId) -> Value {
    Value::Tup(vec![s(&id.0), Value::Int(id.1)])
}

fn entry_of<'a>(state: &'a Value, id: &ModelId) -> &'a Value {
    state
        .get("db")
        .get("outbox")
        .at(&id_value(id))
        .unwrap_or_else(|| panic!("no outbox entry {id:?}"))
}

fn set_of(v: &Value) -> BTreeSet<Value> {
    v.items().iter().cloned().collect()
}

/// The action of the step from `prev` to `next`.
fn infer(prev: &Value, next: &Value) -> Result<Action, String> {
    let (ps, ns) = (prev.get("shell"), next.get("shell"));
    let (pg, ng) = (prev.get("ghost"), next.get("ghost"));
    let (pe, ne) = (prev.get("env"), next.get("env"));
    if ng.get("crashes").int() != pg.get("crashes").int()
        || (ps.get("halted").bool() && !ns.get("halted").bool())
    {
        return Ok(Action::Crash);
    }
    for (w, before) in ps.get("workers").pairs() {
        let after = ns.get("workers").at(w).expect("the worker");
        let (p, n) = (before.get("phase").str(), after.get("phase").str());
        if p == n {
            continue;
        }
        let inst = |x: &Value| x.get("inst").str().to_string();
        return Ok(match (p, n) {
            ("idle", "fired" | "replying") => Action::Begin {
                worker: w.int(),
                inst: inst(after),
                firing: after.get("firing").clone(),
            },
            ("idle", "checking") => Action::ClearHint { inst: inst(after) },
            ("checking", "idle") => Action::Recheck,
            ("fired", _) => Action::Commit {
                inst: inst(before),
                firing: before.get("firing").clone(),
                error: (ng.get("storeErrors").int() > pg.get("storeErrors").int()).then(|| {
                    if prev.get("db") != next.get("db") {
                        Durability::Durable
                    } else {
                        // A lost commit, or a durable one that failed the version check: both change nothing.
                        Durability::Lost
                    }
                }),
            },
            ("replying", "idle") => Action::Reply { inst: inst(before) },
            _ => return Err(format!("worker {w:?} goes from {p} to {n}")),
        });
    }
    if ne.get("now").int() != pe.get("now").int() {
        return Ok(Action::Tick);
    }
    for (k, n) in ne.get("sent").pairs() {
        if pe.get("sent").at(k) != Some(n) {
            let t = k.items();
            return Ok(Action::Receive {
                inst: t[0].str().to_string(),
                name: t[1].str().to_string(),
                mid: t[2].int(),
            });
        }
    }
    if ns.get("toClose") != ps.get("toClose") || ns.get("inFlight") != ps.get("inFlight") {
        return Ok(Action::Deliver);
    }
    for (k, n) in ne.get("reports").pairs() {
        if pe.get("reports").at(k) != Some(n) {
            let t = k.items();
            return Ok(Action::Report {
                id: model_id(&t[0]),
                attempt: t[1].int() as Attempt,
            });
        }
    }
    let (pd, nd) = (set_of(ps.get("toDispatch")), set_of(ns.get("toDispatch")));
    let (pi, ni) = (set_of(pe.get("issued")), set_of(ne.get("issued")));
    if let Some(k) = pd.difference(&nd).next() {
        let t = k.items();
        let (id, attempt) = (model_id(&t[0]), t[1].int() as Attempt);
        return Ok(if ni.contains(k) && !pi.contains(k) {
            Action::Dispatch { id, attempt }
        } else {
            Action::HoldBack { id, attempt }
        });
    }
    let (po, no) = (prev.get("db").get("outbox"), next.get("db").get("outbox"));
    for (k, after) in no.pairs() {
        let Some(before) = po.at(k) else { continue };
        if before == after {
            continue;
        }
        let id = model_id(k);
        match after.get("kind").str() {
            "effect" if before.get("attempt").int() == 0 => return Ok(Action::Issue { id }),
            "effect" => return Ok(Action::Expire { id }),
            "timer" => return Ok(Action::TimerFire { id }),
            "message" => return Ok(Action::Deliver),
            other => return Err(format!("an outbox entry of kind {other} changed")),
        }
    }
    if ni != pi {
        // An attempt handed out without a lease (the mutant dispatch_before_lease).
        let k = ni.difference(&pi).next().expect("a new attempt");
        return Ok(Action::Issue {
            id: model_id(&k.items()[0]),
        });
    }
    if prev == next {
        return Ok(Action::Stutter);
    }
    Err("the step changes nothing the driver knows".to_string())
}

/// Reads of committed state through the store interface, for the reads of the shell.
struct Reads<'a, S>(&'a mut S);

impl<S: Store> View for Reads<'_, S> {
    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        self.0.instances()
    }
    fn load(&mut self, id: InstanceId) -> Result<Instance, StoreError> {
        self.0.load(id)
    }
    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        self.0.journal(id)
    }
    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        self.0.open_entries()
    }
    fn process(&mut self, id: ProcessId) -> Result<Arc<Deployed>, StoreError> {
        self.0.process(id)
    }
}

/// The projection of durable state that both sides are compared on.
#[derive(Debug, PartialEq, Eq)]
struct Durable {
    instances: BTreeMap<String, Inst>,
    outbox: BTreeMap<ModelId, Entry>,
}

#[derive(Debug, PartialEq, Eq)]
struct Inst {
    version: i64,
    journal: Vec<Rec>,
    /// The tokens of the inbox places `results` and `timers` and of the message places, by place, in commit order.
    inbox: BTreeMap<String, Vec<Tok>>,
    done: bool,
    waiting: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rec {
    base: i64,
    kind: String,
    place: String,
    token: Option<Tok>,
    deadline: i64,
    entry: Option<ModelId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Tok {
    tid: i64,
    kind: String,
    src: ModelId,
    attempt: i64,
    deadline: i64,
    /// The id of a message from outside.
    mid: i64,
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    kind: String,
    owner: String,
    open: bool,
    outcome: String,
    attempt: i64,
    lease_until: i64,
    deadline: i64,
}

fn model_tok(t: &Value) -> Tok {
    let kind = t.get("kind").str().to_string();
    Tok {
        tid: t.get("tid").int(),
        attempt: if kind == "result" || kind == "failure" {
            t.get("attempt").int()
        } else {
            -1
        },
        deadline: if kind == "timer" {
            t.get("deadline").int()
        } else {
            -1
        },
        mid: if kind == "external" {
            t.get("mid").int()
        } else {
            -1
        },
        src: model_id(t.get("src")),
        kind,
    }
}

/// The durable state of the model.
fn model_durable(state: &Value) -> Durable {
    let db = state.get("db");
    let instances = db
        .get("store")
        .pairs()
        .iter()
        .map(|(name, inst)| {
            let journal = inst
                .get("journal")
                .items()
                .iter()
                .map(|r| {
                    let kind = r.get("kind").str().to_string();
                    Rec {
                        base: r.get("base").int(),
                        place: r.get("place").str().to_string(),
                        token: matches!(kind.as_str(), "consume" | "catch" | "inbox")
                            .then(|| model_tok(r.get("token"))),
                        deadline: if kind == "timer" {
                            r.get("deadline").int()
                        } else {
                            -1
                        },
                        entry: matches!(kind.as_str(), "effect" | "send" | "timer")
                            .then(|| model_id(r.get("entry"))),
                        kind,
                    }
                })
                .collect();
            let m = inst.get("m");
            let inbox = m
                .get("inbox")
                .pairs()
                .iter()
                .filter(|(p, _)| p.str() != "messages")
                .map(|(p, l)| {
                    (
                        p.str().to_string(),
                        l.items().iter().map(model_tok).collect(),
                    )
                })
                .collect();
            (
                name.str().to_string(),
                Inst {
                    version: inst.get("version").int(),
                    journal,
                    inbox,
                    done: m.get("done").bool(),
                    waiting: m.get("waiting").int() as usize,
                },
            )
        })
        .collect();
    let outbox = db
        .get("outbox")
        .pairs()
        .iter()
        .map(|(id, e)| {
            let kind = e.get("kind").str().to_string();
            (
                model_id(id),
                Entry {
                    owner: e.get("owner").str().to_string(),
                    open: e.get("open").bool(),
                    outcome: e.get("outcome").str().to_string(),
                    attempt: if kind == "effect" {
                        e.get("attempt").int()
                    } else {
                        -1
                    },
                    lease_until: if kind == "effect" {
                        e.get("leaseUntil").int()
                    } else {
                        -1
                    },
                    deadline: if kind == "timer" {
                        e.get("deadline").int()
                    } else {
                        -1
                    },
                    kind,
                },
            )
        })
        .collect();
    Durable { instances, outbox }
}

/// The ticks of a time of the shell.
fn ticks(t: Timestamp) -> i64 {
    (t / TICK) as i64
}

/// The model state after which a step is checked, and what the step was.
struct Step<'a> {
    index: usize,
    action: &'a Action,
}

/// The driver: the state machine of the shell over a store behind the fault wrapper, with the commands that are not
/// carried out yet.
pub struct Driver<S: Store> {
    store: Option<Faulty<S>>,
    reopen: Box<dyn Fn(S) -> S>,
    shape: Shape,
    description: Description,
    config: machine::Config,
    machine: Machine,
    /// Reads, firings, scans and timer tokens the machine asked for.
    pending: Vec<Command>,
    /// Writes of the effect worker: leases, results, failure tokens.
    writes: Vec<effects::Command>,
    /// Replies of leases that the machine has not taken yet, with the time of the lease.
    leases: BTreeMap<OutboxId, (Result<OutboxEntry, StoreError>, Timestamp)>,
    /// Replies of commits that the machine has not taken yet.
    fired: BTreeMap<InstanceId, Result<Commit, StoreError>>,
    /// The attempts handed out since the last start, and in all.
    handed: BTreeSet<(OutboxId, Attempt)>,
    issued: BTreeSet<(OutboxId, Attempt)>,
    /// The replies of the shell (`Notice::Fired`), and those it gave before the model's `reply`.
    replies: BTreeSet<(InstanceId, Version)>,
    early: BTreeSet<(InstanceId, Version)>,
    /// The notices of the current step.
    notices: Vec<Notice>,
    timer_wake: Option<Timestamp>,
    now: Timestamp,
    ids: BTreeMap<String, InstanceId>,
    /// The entries that the machine has been told a firing withdrew, and what the shell asked for them afterwards: a
    /// timer token, a lease or a hand-out (FIRE-012, CONC-010: nothing is carried out for them any more).
    seen_closed: BTreeSet<OutboxId>,
    after_closing: Vec<String>,
    /// The answers to the senders of messages from outside: instance, name, message id and outcome.
    answered: BTreeSet<(String, String, i64, String)>,
    /// The kind of the current step for the statistics, where it is not that of its action: a `clearHint` of an
    /// instance that the shell has already forgotten as complete, a message by its answer.
    kind: Option<String>,
}

impl<S: Store> Driver<S> {
    /// A driver whose store is `store`; `reopen` turns the store left by a crash into the store found at the restart.
    pub fn new(store: S, reopen: impl Fn(S) -> S + 'static) -> Driver<S> {
        let config = machine::Config::default();
        let (machine, commands) = Machine::start(config, Default::default());
        let mut d = Driver {
            store: Some(Faulty::new(store)),
            reopen: Box::new(reopen),
            shape: Shape::new(
                Budgets {
                    effects: 0,
                    timers: 0,
                    catches: 0,
                    withdraw_results: false,
                    withdraw_timers: false,
                    cancel_results: false,
                    cancel_timers: false,
                },
                &[],
                1,
            ),
            description: description(),
            config,
            machine,
            pending: Vec::new(),
            writes: Vec::new(),
            leases: BTreeMap::new(),
            fired: BTreeMap::new(),
            handed: BTreeSet::new(),
            issued: BTreeSet::new(),
            replies: BTreeSet::new(),
            early: BTreeSet::new(),
            notices: Vec::new(),
            timer_wake: None,
            now: 0,
            ids: BTreeMap::new(),
            seen_closed: BTreeSet::new(),
            after_closing: Vec::new(),
            answered: BTreeSet::new(),
            kind: None,
        };
        d.take(commands);
        d
    }

    fn store(&mut self) -> &mut Faulty<S> {
        self.store.as_mut().expect("the store")
    }

    /// Replays `trace`: creates its instances, then takes every step and compares after each.
    pub fn replay(mut self, trace: &Trace) -> Result<Stats, Divergence> {
        let first = trace.states.first().expect("a trace has a state");
        let deadlines: BTreeSet<i64> = trace
            .states
            .iter()
            .flat_map(|st| st.get("db").get("outbox").pairs().to_vec())
            .filter(|(_, e)| e.get("kind").str() == "timer")
            .map(|(_, e)| e.get("deadline").int())
            .collect();
        assert!(
            deadlines.len() <= 1,
            "one net serves one deadline: {deadlines:?}"
        );
        // The budgets and the message places of the instances, the same for all.
        let constants = trace.meta.get("constants");
        let list = |k: &str| -> BTreeSet<String> {
            constants
                .get(k)
                .items()
                .iter()
                .map(|v| v.str().to_string())
                .collect()
        };
        let number = |k: &str| constants.get(k).int() as usize;
        let (effect_instances, withdraw, names) = (
            list("EFFECT_INSTANCES"),
            list("WITHDRAW_PLACES"),
            list("MESSAGE_NAMES"),
        );
        let cancel = list("CANCEL_PLACES");
        let budgets: BTreeSet<Budgets> = first
            .get("db")
            .get("store")
            .pairs()
            .iter()
            .map(|(name, _)| Budgets {
                effects: if effect_instances.contains(name.str()) {
                    number("MAX_EFFECTS")
                } else {
                    0
                },
                timers: number("MAX_TIMERS"),
                catches: if names.is_empty() {
                    0
                } else {
                    number("MAX_CATCHES")
                },
                withdraw_results: withdraw.contains("results"),
                withdraw_timers: withdraw.contains("timers"),
                cancel_results: cancel.contains("results"),
                cancel_timers: cancel.contains("timers"),
            })
            .collect();
        assert!(
            budgets.len() == 1,
            "one net serves instances of the same budgets: {budgets:?}"
        );
        let budgets = budgets.into_iter().next().unwrap();
        if budgets.effects > 0 {
            assert_eq!(
                (number("MAX_ATTEMPTS"), number("LEASE")),
                (MAX_ATTEMPTS as usize, LEASE_TICKS as usize),
                "the description has the model's attempts and lease"
            );
        }
        for (_, inst) in first.get("db").get("store").pairs() {
            let places: BTreeSet<String> = inst
                .get("m")
                .get("inbox")
                .pairs()
                .iter()
                .map(|(p, _)| p.str().to_string())
                .filter(|p| !["results", "messages", "timers"].contains(&p.as_str()))
                .collect();
            assert_eq!(places, names, "the message places are the message names");
        }
        let names: Vec<String> = names.into_iter().collect();
        self.shape = Shape::new(budgets, &names, deadlines.first().map_or(1, |&d| d as u64));
        // The net of the run, as a process version of its own, with its message places.
        let mut process = Process::from_net(
            "test",
            &self.shape.net,
            &self.shape.counts,
            self.description.clone(),
        );
        process.inbox.extend(self.shape.inbox.clone());
        let process = self
            .store()
            .deploy(&Bundle::of(vec![process]))
            .unwrap()
            .processes[0]
            .id;
        for (name, inst) in first.get("db").get("store").pairs() {
            assert_eq!(
                inst.get("version").int(),
                0,
                "a run starts with new instances"
            );
            let id = self
                .store
                .as_mut()
                .unwrap()
                .create(process, 0, &Data::new())
                .unwrap();
            self.ids.insert(name.str().to_string(), id);
            self.event(Event::Created(id));
        }
        let mut stats = Stats::default();
        self.check(
            first,
            &Step {
                index: 0,
                action: &Action::Stutter,
            },
        )?;
        for (k, pair) in trace.states.windows(2).enumerate() {
            let (prev, next) = (&pair[0], &pair[1]);
            let index = k + 1;
            let action =
                infer(prev, next).map_err(|why| Divergence::Unknown { step: index, why })?;
            self.notices.clear();
            self.kind = None;
            let step = Step {
                index,
                action: &action,
            };
            self.apply(&action, prev, next, &step)?;
            let kind = self.kind.take().unwrap_or_else(|| action.kind(next));
            // A committed firing also counts by its kind and place, so that the coverage sees withdraws and catches.
            if let (Action::Commit { firing, .. }, "commit") = (&action, kind.as_str()) {
                let mut fired = format!("fired-{}", firing.get("kind").str());
                if firing.get("kind").str() == "withdraw" {
                    fired = format!("{fired}-{}", firing.get("place").str());
                }
                *stats.steps.entry(fired).or_default() += 1;
            }
            *stats.steps.entry(kind).or_default() += 1;
            self.poke_timers();
            self.refuse_closed_timers(&step)?;
            self.check(next, &step)?;
        }
        let last = trace.states.len() - 1;
        self.after_store_error(&trace.states[last], last)?;
        self.sweep(last)?;
        Ok(stats)
    }

    /// A run that ends after a store error leaves the store stopped, and the steps since the error have not compared
    /// the durable state. It is compared here, on the store opened again as a restart would find it: the model keeps
    /// what the failed commit made durable (STORE-005).
    fn after_store_error(&mut self, state: &Value, last: usize) -> Result<(), Divergence> {
        if !self.store().stopped() {
            return Ok(());
        }
        let store = self.store.take().expect("the store").into_inner();
        self.store = Some(Faulty::new((self.reopen)(store)));
        let model = model_durable(state);
        let mismatch = |why: String| Divergence::Mismatch {
            step: last,
            action: "the store is opened again after the store error".to_string(),
            why,
        };
        let real = self
            .durable()
            .map_err(|e| mismatch(format!("the store cannot be read: {e}")))?;
        if model != real {
            return Err(mismatch(format!(
                "durable state differs\nmodel: {model:#?}\nshell: {real:#?}"
            )));
        }
        Ok(())
    }

    /// After the last step the clock passes every deadline and lease: the shell must not ask for a timer token, a lease
    /// or a hand-out of an entry whose withdraw it has seen (FIRE-012, CONC-010). Within the run such a request may
    /// never come, since the clock moves only while something is pending in the model.
    fn sweep(&mut self, last: usize) -> Result<(), Divergence> {
        if self.machine.is_stopped() {
            return Ok(());
        }
        let later = self.now + 1000 * TICK;
        self.event(Event::Timers(timers::Event::Now(later)));
        self.event(Event::Effects(effects::Event::Now(later)));
        if self.after_closing.is_empty() {
            Ok(())
        } else {
            Err(Divergence::Mismatch {
                step: last,
                action: "the clock passes every deadline and lease".to_string(),
                why: format!(
                    "the shell asks for withdrawn entries after it has seen their closing: {:?}",
                    self.after_closing
                ),
            })
        }
    }

    fn mismatch(&self, step: &Step, why: impl Into<String>) -> Divergence {
        Divergence::Mismatch {
            step: step.index,
            action: step.action.describe(),
            why: why.into(),
        }
    }

    /// Hands `event` to the machine and keeps the commands it returns.
    fn event(&mut self, event: Event) {
        let commands = self.machine.handle(event);
        self.take(commands);
    }

    /// Gives the machine the reply of a commit of instance `id`.
    fn reply(&mut self, id: InstanceId, result: Result<Commit, StoreError>) {
        if let Ok(commit) = &result {
            self.seen_closed.extend(commit.withdrawn.iter().copied());
        }
        self.event(Event::Fired { id, result });
    }

    fn take(&mut self, commands: Vec<Command>) {
        let mut returned = Vec::new();
        for c in &commands {
            let asked = match c {
                Command::Outbox(outbox::Command::Timers(timers::Command::Answer(e))) => {
                    Some(("a timer token", *e))
                }
                Command::Outbox(outbox::Command::Effects(effects::Command::Lease {
                    entry,
                    ..
                })) => Some(("a lease", *entry)),
                Command::Outbox(outbox::Command::Effects(effects::Command::Fail {
                    entry, ..
                })) => Some(("a failure token", *entry)),
                Command::Outbox(outbox::Command::Effects(effects::Command::Result {
                    entry,
                    ..
                })) => Some(("a result", *entry)),
                Command::Outbox(outbox::Command::Effects(effects::Command::HandOut(call))) => {
                    Some(("a hand-out", call.entry))
                }
                _ => None,
            };
            if let Some((what, e)) = asked.filter(|(_, e)| self.seen_closed.contains(e)) {
                self.after_closing.push(format!("{what} of {e}"));
            }
        }
        for c in commands {
            match c {
                Command::Notify(n) => {
                    if let Notice::Fired { id, version, .. } = n {
                        self.replies.insert((id, version));
                    }
                    self.notices.push(n);
                }
                Command::Outbox(outbox::Command::Timers(timers::Command::WakeAt(at))) => {
                    self.timer_wake = Some(self.timer_wake.map_or(at, |w| w.min(at)));
                }
                Command::Outbox(outbox::Command::Effects(c)) => match c {
                    effects::Command::Notify(n) => self.notices.push(Notice::Effect(n)),
                    effects::Command::HandOut(call) => {
                        // The handler keeps its reply and returns at once; its report comes with `report`.
                        self.handed.insert((call.entry, call.attempt));
                        self.issued.insert((call.entry, call.attempt));
                        returned.push((call.entry, call.attempt));
                    }
                    write => self.writes.push(write),
                },
                other => self.pending.push(other),
            }
        }
        for (entry, attempt) in returned {
            self.event(Event::Effects(effects::Event::Returned { entry, attempt }));
        }
    }

    /// Tells the timer service the time if its deadline has come, as the engine does after every input.
    fn poke_timers(&mut self) {
        if self.timer_wake.is_some_and(|at| at <= self.now) {
            self.timer_wake = None;
            let now = self.now;
            self.event(Event::Timers(timers::Event::Now(now)));
        }
    }

    /// Gives the machine the replies of commits it has not taken yet that created outbox entries: a later step needs
    /// those entries. The model may take its `reply` later; the reply is then already given. A commit that created
    /// none, such as a withdraw, keeps its reply for the model's `reply`, so that the shell sees the closing of the
    /// entries it withdrew when the model does (CONC-010).
    fn flush(&mut self) {
        let creating: Vec<InstanceId> = self
            .fired
            .iter()
            .filter(|(_, r)| r.as_ref().is_ok_and(|c| !c.entries.is_empty()))
            .map(|(id, _)| *id)
            .collect();
        for id in creating {
            let result = self.fired.remove(&id).unwrap();
            if let Ok(commit) = &result {
                self.early.insert((id, commit.version));
            }
            self.reply(id, result);
        }
    }

    /// Carries out the timer tokens that the timer service asked for entries that are closed by now: a firing withdrew
    /// the timer before the machine took the reply of its commit. The store refuses each, and the machine is told;
    /// the model has no step for them (STORE-010).
    fn refuse_closed_timers(&mut self, step: &Step) -> Result<(), Divergence> {
        let asked: Vec<OutboxId> = self
            .pending
            .iter()
            .filter_map(|c| match c {
                Command::Outbox(outbox::Command::Timers(timers::Command::Answer(e))) => Some(*e),
                _ => None,
            })
            .collect();
        if self.store().stopped() {
            return Ok(());
        }
        for entry in asked {
            let entries = self
                .store()
                .outbox(entry.instance)
                .map_err(|e| self.mismatch(step, format!("the store cannot be read: {e}")))?;
            // Only a withdrawn timer: a request for an entry closed otherwise is left to the check of early answers.
            let withdrawn = entries
                .iter()
                .any(|e| e.id == entry && e.state == EntryState::Closed(Outcome::Withdrawn));
            if !withdrawn {
                continue;
            }
            self.take_pending(|c| matches!(c, Command::Outbox(outbox::Command::Timers(timers::Command::Answer(e))) if *e == entry));
            match self.store().answer(entry, Answer::Timer) {
                Err(error) => self.event(Event::AnswerRefused { entry, error }),
                Ok(_) => {
                    return Err(self.mismatch(
                        step,
                        format!("the store takes a timer token for the closed entry {entry}"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn inst(&self, name: &str) -> InstanceId {
        self.ids[name]
    }

    fn name(&self, id: InstanceId) -> String {
        self.ids
            .iter()
            .find(|(_, i)| **i == id)
            .map(|(n, _)| n.clone())
            .expect("a known instance")
    }

    /// The outbox entry of the shell for the model's entry `id`: the entries of an instance in the order of creation.
    fn entry(&mut self, id: &ModelId) -> Option<OutboxId> {
        let inst = self.inst(&id.0);
        let entries = self.store().outbox(inst).ok()?;
        entries.get(id.1 as usize).map(|e| e.id)
    }

    fn model_entry(&mut self, entry: OutboxId) -> ModelId {
        let entries = self.store().outbox(entry.instance).unwrap_or_default();
        let k = entries
            .iter()
            .position(|e| e.id == entry)
            .map_or(-1, |k| k as i64);
        (self.name(entry.instance), k)
    }

    fn take_pending(&mut self, pred: impl Fn(&Command) -> bool) -> Option<Command> {
        let k = self.pending.iter().position(pred)?;
        Some(self.pending.remove(k))
    }

    fn take_write(&mut self, pred: impl Fn(&effects::Command) -> bool) -> Option<effects::Command> {
        let k = self.writes.iter().position(pred)?;
        Some(self.writes.remove(k))
    }

    /// Writes the token `answer` for `entry` as the effect worker does, and tells the machine the outcome.
    fn answer_effect(&mut self, entry: OutboxId, answer: Answer) {
        let result = { self.store.as_mut().unwrap().answer(entry, answer) };
        let closed = result.is_ok();
        self.event(Event::Effects(effects::Event::Answered { entry, result }));
        if closed {
            self.event(Event::Closed(entry));
        }
    }

    fn apply(
        &mut self,
        action: &Action,
        prev: &Value,
        next: &Value,
        step: &Step,
    ) -> Result<(), Divergence> {
        match action {
            Action::Begin {
                worker,
                inst,
                firing,
            } => {
                let busy = prev
                    .get("shell")
                    .get("workers")
                    .pairs()
                    .iter()
                    .any(|(w, wk)| {
                        w.int() != *worker
                            && wk.get("phase").str() != "idle"
                            && wk.get("inst").str() == inst
                    });
                if busy {
                    return Err(Divergence::NotShellRun {
                        step: step.index,
                        why: format!("a second shell worker begins on {inst}"),
                    });
                }
                if firing.get("kind").str() == "send" {
                    return Err(Divergence::NotShellRun {
                        step: step.index,
                        why: "messages between instances are not part of the shell yet".into(),
                    });
                }
                let id = self.inst(inst);
                let Some(Command::Read { last, .. }) =
                    self.take_pending(|c| matches!(c, Command::Read { id: i, .. } if *i == id))
                else {
                    return Err(self.mismatch(step, format!("the shell does not read {inst}")));
                };
                let (instance, journal) = {
                    let store = self.store.as_mut().unwrap();
                    (store.load(id), store.journal(id))
                };
                let (Ok(instance), Ok(journal)) = (instance, journal) else {
                    return Err(self.mismatch(step, "the read fails"));
                };
                if instance.completed {
                    return Err(self.mismatch(step, format!("{inst} is complete in the store")));
                }
                let t = self
                    .transition_for(firing, &instance)
                    .map_err(|w| self.mismatch(step, w))?;
                let Some(binding) = instance.marking.lowest_binding(&self.shape.net, t) else {
                    return Err(self.mismatch(step, format!("transition {t} is not enabled")));
                };
                let last = match last {
                    Last::Known(t) => t,
                    Last::Unknown => choice::last_fired(&journal),
                };
                // The net has no guards and no data functions; the writes are those of `choice::prepare`.
                let writes = match self.description.evaluate(t, &instance.data) {
                    Ok(Some(writes)) => writes,
                    other => {
                        return Err(
                            self.mismatch(step, format!("transition {t} evaluates to {other:?}"))
                        );
                    }
                };
                let fire = FireArgs {
                    version: instance.version,
                    transition: t,
                    binding,
                    effects: self.description.effects(t).to_vec(),
                    writes,
                };
                self.event(Event::Prepared {
                    id,
                    result: Ok(Prepared {
                        version: instance.version,
                        last,
                        plan: Plan::Fire(fire),
                        failed: vec![],
                    }),
                });
            }
            Action::ClearHint { inst } => {
                let id = self.inst(inst);
                match self.take_pending(|c| matches!(c, Command::Read { id: i, .. } if *i == id)) {
                    Some(Command::Read { last, refused, .. }) => {
                        let result = {
                            let store = self.store.as_mut().unwrap();
                            read::prepare(&mut Reads(store), id, last, refused.as_ref())
                        };
                        if let Ok(Prepared {
                            plan: Plan::Fire(f),
                            ..
                        }) = &result
                        {
                            return Err(self.mismatch(
                                step,
                                format!("the shell fires transition {} where the model has nothing to fire", f.transition),
                            ));
                        }
                        self.event(Event::Prepared { id, result });
                    }
                    _ => {
                        // The machine forgets a complete instance; the model's hint of it stays until this step.
                        let complete = {
                            self.store
                                .as_mut()
                                .unwrap()
                                .load(id)
                                .is_ok_and(|i| i.completed)
                        };
                        if !complete {
                            return Err(
                                self.mismatch(step, format!("the shell does not read {inst}"))
                            );
                        }
                        self.kind = Some("clearHint-complete".to_string());
                    }
                }
            }
            Action::Recheck | Action::Stutter => {}
            Action::Deliver => {
                return Err(Divergence::NotShellRun {
                    step: step.index,
                    why: "messages between instances are not part of the shell yet".into(),
                });
            }
            Action::Commit { inst, error, .. } => {
                let id = self.inst(inst);
                let Some(Command::Fire { fire, .. }) =
                    self.take_pending(|c| matches!(c, Command::Fire { id: i, .. } if *i == id))
                else {
                    return Err(
                        self.mismatch(step, format!("the shell has no firing of {inst} to commit"))
                    );
                };
                if let Some(durability) = error {
                    self.store().fail_next(Fault {
                        kind: Kind::Commit,
                        durability: *durability,
                    });
                }
                let result = { self.store.as_mut().unwrap().fire(id, &fire) };
                match result {
                    // The machine takes the reply with the model's `reply`, or when a later step needs it.
                    Ok(commit) if error.is_none() => {
                        self.fired.insert(id, Ok(commit));
                    }
                    result => self.reply(id, result),
                }
            }
            Action::Reply { inst } => {
                let id = self.inst(inst);
                match self.fired.remove(&id) {
                    Some(result) => self.reply(id, result),
                    None if self.early.iter().any(|(i, _)| *i == id) => {}
                    None => {
                        return Err(
                            self.mismatch(step, format!("the shell has no reply for {inst}"))
                        );
                    }
                }
                // CONC-010: once the shell has seen that the firing closed entries, it hands out no attempt for them.
                // The leases of such attempts that wait for their reply leave the model's `toDispatch` with this step;
                // the machine takes their replies now and must not hand the attempts out.
                let (pd, nd) = (
                    set_of(prev.get("shell").get("toDispatch")),
                    set_of(next.get("shell").get("toDispatch")),
                );
                for k in pd.difference(&nd) {
                    let t = k.items();
                    let (id, attempt) = (model_id(&t[0]), t[1].int() as Attempt);
                    let entry = self.entry(&id);
                    let Some((result, _)) = entry.and_then(|e| self.leases.remove(&e)) else {
                        return Err(
                            self.mismatch(step, format!("no lease of {id:?} waits for its reply"))
                        );
                    };
                    let entry = entry.unwrap();
                    let now = self.now;
                    self.event(Event::Effects(effects::Event::Leased {
                        entry,
                        result,
                        now,
                    }));
                    if self.handed.contains(&(entry, attempt)) {
                        return Err(self.mismatch(
                            step,
                            format!(
                                "the shell hands out attempt {attempt} of the closed entry {entry}"
                            ),
                        ));
                    }
                }
            }
            Action::Issue { id } => {
                self.flush();
                let entry = self.entry(id);
                let Some(entry) = entry else {
                    return Err(self.mismatch(step, format!("no outbox entry for {id:?}")));
                };
                if self
                    .take_write(|c| matches!(c, effects::Command::Lease { entry: e, attempt: 0 } if *e == entry))
                    .is_none()
                {
                    return Err(self.mismatch(step, format!("the effect worker does not lease {entry}")));
                }
                let now = self.now;
                let result = self.store().lease(entry, 0, now);
                self.leases.insert(entry, (result, now));
            }
            Action::Dispatch { id, attempt } | Action::HoldBack { id, attempt } => {
                self.flush();
                let entry = self.entry(id);
                let Some((result, leased_at)) = entry.and_then(|e| self.leases.remove(&e)) else {
                    return Err(
                        self.mismatch(step, format!("no lease of {id:?} waits for its reply"))
                    );
                };
                let entry = entry.unwrap();
                let hand_out = matches!(action, Action::Dispatch { .. });
                // The machine takes the reply as late as the model allows: the last attempt goes out however late
                // (FIRE-006), an earlier one only while the clock has not moved since its lease (CONC-010).
                let now = if hand_out && *attempt < MAX_ATTEMPTS {
                    leased_at
                } else {
                    self.now
                };
                self.event(Event::Effects(effects::Event::Leased {
                    entry,
                    result,
                    now,
                }));
                let handed = self.handed.contains(&(entry, *attempt));
                if handed != hand_out {
                    return Err(self.mismatch(
                        step,
                        if hand_out {
                            format!("the shell does not hand out attempt {attempt} of {entry}")
                        } else {
                            format!("the shell hands out attempt {attempt} of {entry}")
                        },
                    ));
                }
            }
            Action::Expire { id } => {
                self.flush();
                let Some(entry) = self.entry(id) else {
                    return Err(self.mismatch(step, format!("no outbox entry for {id:?}")));
                };
                let now = self.now;
                if self
                    .machine
                    .outbox()
                    .effects
                    .wake_at()
                    .is_some_and(|at| at <= now)
                {
                    self.event(Event::Effects(effects::Event::Now(now)));
                }
                let attempt = entry_of(prev, id).get("attempt").int() as Attempt;
                match self.take_write(|c| match c {
                    effects::Command::Lease {
                        entry: e,
                        attempt: a,
                    }
                    | effects::Command::Fail {
                        entry: e,
                        attempt: a,
                    } => *e == entry && *a == attempt,
                    _ => false,
                }) {
                    Some(effects::Command::Lease { .. }) => {
                        let result = self.store().lease(entry, attempt, now);
                        self.leases.insert(entry, (result, now));
                    }
                    Some(effects::Command::Fail { .. }) => {
                        self.answer_effect(entry, Answer::Failure { attempt, time: now })
                    }
                    _ => {
                        return Err(self.mismatch(
                            step,
                            format!("the effect worker does not end attempt {attempt} of {entry}"),
                        ));
                    }
                }
            }
            Action::Report { id, attempt } => {
                self.flush();
                let Some(entry) = self.entry(id) else {
                    return Err(self.mismatch(step, format!("no outbox entry for {id:?}")));
                };
                let now = self.now;
                if self.handed.contains(&(entry, *attempt)) {
                    self.event(Event::Effects(effects::Event::Reported {
                        entry,
                        attempt: *attempt,
                        report: Report::Result(Data::new()),
                    }));
                    if let Some(effects::Command::Result { values, .. }) = self.take_write(
                        |c| matches!(c, effects::Command::Result { entry: e, attempt: a, .. } if *e == entry && a == attempt),
                    ) {
                        self.answer_effect(
                            entry,
                            Answer::Result {
                                attempt: *attempt,
                                time: now,
                                values,
                            },
                        );
                    }
                } else {
                    // Handed out before a crash: the worker outlived the engine and answers through the store, as
                    // `Engine::answer` does.
                    let result = {
                        self.store.as_mut().unwrap().answer(
                            entry,
                            Answer::Result {
                                attempt: *attempt,
                                time: now,
                                values: Data::new(),
                            },
                        )
                    };
                    if result.is_ok() {
                        self.event(Event::Closed(entry));
                    }
                }
            }
            Action::TimerFire { id } => {
                self.flush();
                self.poke_timers();
                let Some(entry) = self.entry(id) else {
                    return Err(self.mismatch(step, format!("no outbox entry for {id:?}")));
                };
                let is_answer = |c: &Command| matches!(c, Command::Outbox(outbox::Command::Timers(timers::Command::Answer(e))) if *e == entry);
                if self.take_pending(is_answer).is_none() {
                    return Err(
                        self.mismatch(step, format!("the timer service does not answer {entry}"))
                    );
                }
                let result = { self.store.as_mut().unwrap().answer(entry, Answer::Timer) };
                match result {
                    Ok(_) => self.event(Event::Closed(entry)),
                    Err(error) => self.event(Event::AnswerRefused { entry, error }),
                }
            }
            Action::Receive { inst, name, mid } => {
                // As `Engine::message` does: the store answers, the answer becomes a delivery, and an accepted message
                // wakes its instance (STORE-012, EXEC-006, CONC-009).
                let id = self.inst(inst);
                let message = Message {
                    name: name.clone(),
                    id: mid.to_string(),
                    time: self.now,
                    values: Data::new(),
                };
                let answer = { self.store.as_mut().unwrap().message(id, &message) };
                let delivery = Delivery::of(answer).map_err(|e| {
                    self.mismatch(step, format!("the store fails the message: {e}"))
                })?;
                let outcome = match delivery {
                    Delivery::Accepted(_) => {
                        self.event(Event::Messaged(id));
                        "accepted"
                    }
                    Delivery::AlreadyAccepted => "already",
                    Delivery::Rejected(Rejection::Waiting) => "busy",
                    Delivery::Rejected(Rejection::Complete) => "complete",
                    Delivery::Rejected(r) => {
                        return Err(self.mismatch(step, format!("the message is rejected: {r:?}")));
                    }
                };
                // The model's answer is the one the step adds; a sender that sends again may get the answer it got
                // before, which adds nothing. With at most two sends of a message (MAX_SENDS) there is one such
                // answer.
                let answers = |state: &Value| -> BTreeSet<String> {
                    state
                        .get("ghost")
                        .get("answered")
                        .items()
                        .iter()
                        .map(Value::items)
                        .filter(|a| a[0].str() == inst && a[1].str() == name && a[2].int() == *mid)
                        .map(|a| a[3].str().to_string())
                        .collect()
                };
                let (before, after) = (answers(prev), answers(next));
                let added: Vec<&String> = after.difference(&before).collect();
                let fits = match added.as_slice() {
                    [a] => a.as_str() == outcome,
                    [] => before.len() == 1 && before.contains(outcome),
                    _ => false,
                };
                if !fits {
                    return Err(self.mismatch(
                        step,
                        format!("the store answers {outcome}, the model {added:?} (given before: {before:?})"),
                    ));
                }
                self.answered
                    .insert((inst.clone(), name.clone(), *mid, outcome.to_string()));
                self.kind = Some(format!("receiveMessage-{outcome}"));
            }
            Action::Tick => self.now += TICK,
            Action::Crash => self.crash(),
        }
        Ok(())
    }

    /// A crash and a restart: the machine and everything under way are lost, the store is reopened, and a new machine
    /// starts from the scan at start (FIRE-006, CONC-009). The clock goes on.
    fn crash(&mut self) {
        let store = self.store.take().expect("the store").into_inner();
        let mut store = Faulty::new((self.reopen)(store));
        let scan = read::scan(&mut Reads(&mut store), true).expect("the scan at start");
        self.store = Some(store);
        let (machine, commands) = Machine::start(self.config, scan);
        self.machine = machine;
        self.pending.clear();
        self.writes.clear();
        self.leases.clear();
        self.fired.clear();
        self.handed.clear();
        self.timer_wake = None;
        self.take(commands);
    }

    /// The transition of the abstract net for the model's firing `f` on `instance`.
    fn transition_for(&self, f: &Value, instance: &Instance) -> Result<usize, String> {
        let kind = f.get("kind").str();
        let place = f.get("place").str();
        let under_way = |p: usize| {
            instance
                .marking
                .token_slice()
                .iter()
                .filter(|t| t.place == p)
                .count()
        };
        let enabled = |t: &usize| {
            instance
                .marking
                .lowest_binding(&self.shape.net, *t)
                .is_some()
        };
        let found = match kind {
            "effect" => Some(REQUEST),
            "timer" => Some(SET_TIMER),
            "await" => Some(AWAIT),
            "consume" => match (place, f.get("token").get("kind").str()) {
                ("results", "result") => Some(TAKE_RESULT),
                ("results", "failure") => Some(TAKE_FAILURE),
                ("timers", _) => Some(TAKE_TIMER),
                (p, k) => return Err(format!("a consumption of a {k} token from {p}")),
            },
            "catch" => self.shape.find("catch", place, 0),
            // All effects or timers under way are taken back.
            "withdraw" => match place {
                "results" => self.shape.find("withdraw", place, under_way(E1)),
                "timers" => self.shape.find("withdraw", place, under_way(T1)),
                p => return Err(format!("a withdraw of {p}")),
            },
            "cancel" => {
                let resets = |p| {
                    self.shape
                        .net
                        .transitions()
                        .iter()
                        .any(|t| t.withdraw.contains(&p))
                };
                let e = if resets(E1) { under_way(E1) } else { 0 };
                let t = if resets(T1) { under_way(T1) } else { 0 };
                self.shape
                    .find("cancel", &format!("{e}/{t}/{}", under_way(C1)), 0)
            }
            "complete" => (0..self.shape.fires.len())
                .filter(|&t| self.shape.fires[t].kind == "complete")
                .find(enabled),
            other => return Err(format!("a firing of kind {other}")),
        };
        found.ok_or_else(|| format!("no transition stands for the firing {kind} {place}"))
    }

    /// The durable state of the store, projected onto the model's. Three parts of a journal record are derived rather
    /// than read, as the model has them: its base is its position (the store numbers records by the version they
    /// produced), the token a consumption takes is the oldest in the place by the journal (the binding is not
    /// mapped back), and the attempt of a result or failure token is the attempt of its entry (the store accepts a
    /// token only for the current attempt and keeps it when it closes the entry). With at most one token per inbox
    /// place, as in the traces, the second is exact; a wrong token would show in the marking. A message token carries
    /// the message id as the model's `mid`, the ids are the model's written out; the accepted ids of an instance are
    /// those of its message records.
    fn durable(&mut self) -> Result<Durable, StoreError> {
        let mut instances = BTreeMap::new();
        let mut outbox = BTreeMap::new();
        for (name, id) in self.ids.clone() {
            let (instance, journal, entries) = {
                let store = self.store.as_mut().unwrap();
                (store.load(id)?, store.journal(id)?, store.outbox(id)?)
            };
            let index = |e: OutboxId| {
                entries
                    .iter()
                    .position(|x| x.id == e)
                    .map_or(-1, |k| k as i64)
            };
            let attempt_of = |e: OutboxId| match entries.iter().find(|x| x.id == e).map(|x| &x.kind)
            {
                Some(EntryKind::Effect(effect)) => effect.attempt as i64,
                _ => -1,
            };
            let mut recs = Vec::new();
            let mut tokens: BTreeMap<OutboxId, Tok> = BTreeMap::new();
            let mut messages: BTreeMap<String, Tok> = BTreeMap::new();
            let mut queues: BTreeMap<String, Vec<Tok>> = BTreeMap::new();
            let mut tid = 0;
            for (k, r) in journal.iter().enumerate() {
                let base = k as i64;
                let rec = |kind: &str,
                           place: &str,
                           token: Option<Tok>,
                           deadline: i64,
                           entry: Option<ModelId>| Rec {
                    base,
                    kind: kind.to_string(),
                    place: place.to_string(),
                    token,
                    deadline,
                    entry,
                };
                match r {
                    Record::Fire { transition, .. } => {
                        // The entry a firing creates has its journal position: the version it produced.
                        let created = entries.iter().find(|e| e.id.position == base as u64 + 1);
                        let entry = created.map(|e| (name.clone(), index(e.id)));
                        let fires = &self.shape.fires[*transition];
                        match fires.kind {
                            "effect" => recs.push(rec("effect", "", None, -1, entry)),
                            "timer" => {
                                let deadline = match created.map(|e| &e.kind) {
                                    Some(EntryKind::Timer { deadline, .. }) => ticks(*deadline),
                                    _ => -1,
                                };
                                recs.push(rec("timer", "", None, deadline, entry));
                            }
                            "consume" | "catch" => {
                                let queue = queues.entry(fires.place.clone()).or_default();
                                let token = (!queue.is_empty()).then(|| queue.remove(0));
                                recs.push(rec(fires.kind, &fires.place, token, -1, None));
                            }
                            "withdraw" => {
                                queues.remove(&fires.place);
                                recs.push(rec("withdraw", &fires.place, None, -1, None));
                            }
                            "cancel" => {
                                let tr = &self.shape.net.transitions()[*transition];
                                if tr.withdraw.contains(&RES) {
                                    queues.remove("results");
                                }
                                if tr.withdraw.contains(&TIM) {
                                    queues.remove("timers");
                                }
                                recs.push(rec("cancel", "", None, -1, None));
                            }
                            "await" => recs.push(rec("await", "", None, -1, None)),
                            "complete" => recs.push(rec("complete", "", None, -1, None)),
                            other => panic!("a transition of kind {other}"),
                        }
                    }
                    Record::Inbox {
                        place,
                        time,
                        answers,
                        ..
                    } => {
                        let (kind, group) = match *place {
                            RES => ("result", "results"),
                            FAIL => ("failure", "results"),
                            TIM => ("timer", "timers"),
                            p => panic!("inbox place {p}"),
                        };
                        let tok = Tok {
                            tid,
                            kind: kind.to_string(),
                            src: (name.clone(), index(*answers)),
                            attempt: if kind == "timer" {
                                -1
                            } else {
                                attempt_of(*answers)
                            },
                            deadline: if kind == "timer" { ticks(*time) } else { -1 },
                            mid: -1,
                        };
                        tid += 1;
                        tokens.insert(*answers, tok.clone());
                        queues
                            .entry(group.to_string())
                            .or_default()
                            .push(tok.clone());
                        recs.push(rec("inbox", group, Some(tok), -1, None));
                    }
                    Record::Complete => {}
                    Record::Message { place, message, .. } => {
                        let group = self
                            .shape
                            .name_of(*place)
                            .unwrap_or_else(|| panic!("a message in place {place}"));
                        let tok = Tok {
                            tid,
                            kind: "external".to_string(),
                            src: (String::new(), -1),
                            attempt: -1,
                            deadline: -1,
                            mid: message.parse().expect("a message id of the model"),
                        };
                        tid += 1;
                        messages.insert(message.clone(), tok.clone());
                        queues
                            .entry(group.to_string())
                            .or_default()
                            .push(tok.clone());
                        recs.push(rec("inbox", group, Some(tok), -1, None));
                    }
                }
            }
            // The inbox tokens of the marking, by the entries they answer or the messages that wrote them, in token
            // id order.
            let mut inbox: BTreeMap<String, Vec<Tok>> = ["results", "timers"]
                .into_iter()
                .chain(self.shape.names.iter().map(String::as_str))
                .map(|p| (p.to_string(), vec![]))
                .collect();
            for token in instance.marking.token_slice() {
                let (group, tok) = match token.place {
                    RES | FAIL | TIM => (
                        if token.place == TIM {
                            "timers"
                        } else {
                            "results"
                        },
                        instance
                            .answers
                            .iter()
                            .find(|(t, _)| *t == token.id)
                            .and_then(|(_, e)| tokens.get(e).cloned())
                            .expect("an inbox token answers an entry"),
                    ),
                    p => match self.shape.name_of(p) {
                        Some(name) => (
                            name,
                            instance
                                .messages
                                .iter()
                                .find(|(t, _)| *t == token.id)
                                .and_then(|(_, m)| messages.get(m).cloned())
                                .expect("a message token has its message"),
                        ),
                        None => continue,
                    },
                };
                inbox.get_mut(group).unwrap().push(tok);
            }
            for e in &entries {
                let (kind, attempt, lease_until, deadline) = match &e.kind {
                    EntryKind::Effect(effect) => (
                        "effect",
                        effect.attempt as i64,
                        effect.expiry.map_or(-1, ticks),
                        -1,
                    ),
                    EntryKind::Timer { deadline, .. } => ("timer", -1, -1, ticks(*deadline)),
                };
                let (open, outcome) = match e.state {
                    EntryState::Open => (true, ""),
                    EntryState::Closed(Outcome::Result) => (false, "result"),
                    EntryState::Closed(Outcome::Failed) => (false, "failed"),
                    EntryState::Closed(Outcome::Fired) => (false, "fired"),
                    EntryState::Closed(Outcome::Withdrawn) => (false, "withdrawn"),
                };
                outbox.insert(
                    (name.clone(), index(e.id)),
                    Entry {
                        kind: kind.to_string(),
                        owner: name.clone(),
                        open,
                        outcome: outcome.to_string(),
                        attempt,
                        lease_until,
                        deadline,
                    },
                );
            }
            instances.insert(
                name.clone(),
                Inst {
                    version: instance.version as i64 - i64::from(instance.completed),
                    journal: recs,
                    inbox,
                    done: instance.completed,
                    waiting: instance
                        .marking
                        .token_slice()
                        .iter()
                        .filter(|t| t.place == C1)
                        .count(),
                },
            );
        }
        Ok(Durable { instances, outbox })
    }

    /// Compares the shell with the model state `state` after step `step`.
    fn check(&mut self, state: &Value, step: &Step) -> Result<(), Divergence> {
        let shell = state.get("shell");
        let halted = shell.get("halted").bool();
        if halted != self.machine.is_stopped() {
            return Err(self.mismatch(
                step,
                format!(
                    "the model has halted: {halted}, the shell has stopped: {}",
                    self.machine.is_stopped()
                ),
            ));
        }
        let stopped = self.store().stopped();
        if !stopped {
            let model = model_durable(state);
            let real = self
                .durable()
                .map_err(|e| self.mismatch(step, format!("the store cannot be read: {e}")))?;
            if model != real {
                return Err(self.mismatch(
                    step,
                    format!("durable state differs\nmodel: {model:#?}\nshell: {real:#?}"),
                ));
            }
            // Attempts handed out.
            let model_issued: BTreeSet<(ModelId, i64)> = state
                .get("env")
                .get("issued")
                .items()
                .iter()
                .map(|k| (model_id(&k.items()[0]), k.items()[1].int()))
                .collect();
            let issued: Vec<(OutboxId, Attempt)> = self.issued.iter().copied().collect();
            let real_issued: BTreeSet<(ModelId, i64)> = issued
                .into_iter()
                .map(|(e, a)| (self.model_entry(e), a as i64))
                .collect();
            if model_issued != real_issued {
                return Err(self.mismatch(
                    step,
                    format!("attempts handed out: model {model_issued:?}, shell {real_issued:?}"),
                ));
            }
        }
        // Replies: every reply of the model is one of the shell, and the shell replies only to commits.
        let model_replies: BTreeSet<(InstanceId, Version)> = state
            .get("ghost")
            .get("replies")
            .items()
            .iter()
            .map(|r| (self.inst(r.items()[0].str()), r.items()[1].int() as Version))
            .collect();
        let allowed: BTreeSet<_> = model_replies.union(&self.early).copied().collect();
        if !model_replies.is_subset(&self.replies) || !self.replies.is_subset(&allowed) {
            return Err(self.mismatch(
                step,
                format!("replies: model {model_replies:?}, shell {:?}", self.replies),
            ));
        }
        // The answers to the senders of messages (STORE-012).
        let model_answered: BTreeSet<(String, String, i64, String)> = state
            .get("ghost")
            .get("answered")
            .items()
            .iter()
            .map(|a| {
                let a = a.items();
                (
                    a[0].str().to_string(),
                    a[1].str().to_string(),
                    a[2].int(),
                    a[3].str().to_string(),
                )
            })
            .collect();
        if model_answered != self.answered {
            return Err(self.mismatch(
                step,
                format!(
                    "answers to senders: model {model_answered:?}, shell {:?}",
                    self.answered
                ),
            ));
        }
        if !self.after_closing.is_empty() {
            return Err(self.mismatch(
                step,
                format!(
                    "the shell asks for withdrawn entries after it has seen their closing: {:?}",
                    self.after_closing
                ),
            ));
        }
        // FIRE-012: once the machine has seen the withdraw, neither the effect worker nor the timer service holds the
        // entry.
        let outbox = self.machine.outbox();
        let held: Vec<OutboxId> = self
            .seen_closed
            .iter()
            .copied()
            .filter(|e| outbox.effects.open().any(|(id, _)| id == e) || outbox.timers.holds(*e))
            .collect();
        if !held.is_empty() {
            return Err(self.mismatch(
                step,
                format!("the shell still holds the withdrawn entries {held:?} after it has seen their closing"),
            ));
        }
        if halted || stopped {
            return Ok(());
        }
        // Ready hints of the instances that no worker holds.
        let ready = set_of(shell.get("ready"));
        for (name, id) in self.ids.clone() {
            let held = shell
                .get("workers")
                .pairs()
                .iter()
                .any(|(_, w)| w.get("phase").str() != "idle" && w.get("inst").str() == name);
            let complete = {
                self.store
                    .as_mut()
                    .unwrap()
                    .load(id)
                    .is_ok_and(|i| i.completed)
            };
            if held || complete {
                continue;
            }
            let model = ready.contains(&s(&name));
            let real = self.machine.has_hint(id)
                || self
                    .pending
                    .iter()
                    .any(|c| matches!(c, Command::Read { id: i, .. } if *i == id));
            if model != real {
                return Err(self.mismatch(
                    step,
                    format!("ready hint of {name}: model {model}, shell {real}"),
                ));
            }
        }
        // Watched leases (FIRE-006): the effect worker holds every leased entry, or its lease waits for its reply. Only
        // open entries count: the model keeps watching an entry that a withdraw closed, the effect worker lets go of
        // it once the machine has seen the closing (FIRE-012), and neither leads to a step.
        let open = |id: &ModelId| entry_of(state, id).get("open").bool();
        let model_watched: BTreeSet<ModelId> = shell
            .get("watched")
            .items()
            .iter()
            .map(model_id)
            .filter(open)
            .collect();
        let held: Vec<OutboxId> = self
            .machine
            .outbox()
            .effects
            .open()
            .filter(|(_, e)| e.attempt >= 1)
            .map(|(id, _)| *id)
            .chain(self.leases.keys().copied())
            .collect();
        let real_watched: BTreeSet<ModelId> = held
            .into_iter()
            .map(|e| self.model_entry(e))
            .filter(open)
            .collect();
        if model_watched != real_watched {
            return Err(self.mismatch(
                step,
                format!("watched leases: model {model_watched:?}, shell {real_watched:?}"),
            ));
        }
        // Nothing early: a timer token only at its deadline, an expiry only after the lease (TIME-001, CONC-008).
        let now = ticks(self.now);
        let answers: Vec<OutboxId> = self
            .pending
            .iter()
            .filter_map(|c| match c {
                Command::Outbox(outbox::Command::Timers(timers::Command::Answer(e))) => Some(*e),
                _ => None,
            })
            .collect();
        for entry in answers {
            let id = self.model_entry(entry);
            let e = entry_of(state, &id);
            if !(e.get("open").bool() && now >= e.get("deadline").int()) {
                return Err(self.mismatch(step, format!("the timer service answers {entry} early")));
            }
        }
        if self
            .machine
            .outbox()
            .effects
            .wake_at()
            .is_some_and(|at| at <= self.now)
        {
            let expirable = state.get("db").get("outbox").pairs().iter().any(|(_, e)| {
                e.get("kind").str() == "effect"
                    && e.get("open").bool()
                    && e.get("attempt").int() >= 1
                    && now > e.get("leaseUntil").int()
            });
            // An entry that a withdraw has closed, held by the effect worker until the machine sees the closing: its
            // expiry leads to a lease that the store refuses (FIRE-012, CONC-010).
            let held: Vec<OutboxId> = self
                .machine
                .outbox()
                .effects
                .open()
                .map(|(id, _)| *id)
                .filter(|id| !self.seen_closed.contains(id))
                .collect();
            let withdrawn = held.into_iter().any(|e| {
                let id = self.model_entry(e);
                entry_of(state, &id).get("outcome").str() == "withdrawn"
            });
            if !expirable && !withdrawn {
                let at = self.machine.outbox().effects.wake_at();
                return Err(self.mismatch(
                    step,
                    format!("the effect worker would expire a lease early: it wakes at {at:?}, now is {}", self.now),
                ));
            }
        }
        Ok(())
    }
}
