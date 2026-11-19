//! Differential tests: random sequences of store calls on random nets with random schemas run against the model store
//! and the SQLite store; after every call both return the same result and hold the same process versions (each as it
//! was deployed), instances, markings, instance data, journals and outbox entries. Runs aimed at messages take random
//! event-based gateways, runs aimed at the cancel of a scope random scopes with a boundary timer. A second test injects
//! a commit or sync error into one accepted write and checks both outcomes after a restart. The same sequences of
//! writes run through the store thread, with and without group commit, and with a commit or sync error in a full
//! group.

mod common;

use common::{Gate, Rng, Scratch, hold_first, kind, reply_text};
use getriebe_core::example;
use getriebe_core::net::{Binding, Marking, Net, Request, Transition};
use getriebe_store::Aliases;
use getriebe_store::driver;
use getriebe_store::driver::{Description, TransitionSpec};
use getriebe_store::expr::{self, Assignment, Expr};
use getriebe_store::fault::{self, Durability, Fault, Faulty};
use getriebe_store::{
    Answer, Bundle, Config, Data, DataSchema, DeploymentId, Domain, EffectSpec, EntryKind,
    EntryState, FireArgs, InboxKind, Instance, InstanceId, Limits, Message, ModelStore,
    OutboxEntry, OutboxId, Outcome, Process, ProcessId, Profile, SqliteStore, Store, StoreError,
    StoreThread, Type, Value, Variable, Write,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, mpsc};

/// Values at and above the range of the store, which both stores must reject alike.
const MAX_STORED: u64 = i64::MAX as u64;
const ABOVE: [u64; 3] = [MAX_STORED, MAX_STORED + 1, u64::MAX];

const TYPES: [Type; 4] = [Type::Bool, Type::Int, Type::Text, Type::Bytes];

/// Short texts for the allowed values of a `text` variable, of at most 4 bytes.
const WORDS: [&str; 5] = ["", "a", "zz", "ä", "aäz"];

/// A random schema: up to 4 variables of random types, with small limits so that writes reach them: a value of 4 to
/// 12 bytes, an instance of one to three such values. An `int` has a small range now and then, a `text` a few allowed
/// values, and a variable with a finite domain is marked `control` now and then (DATA-001).
fn random_schema(rng: &mut Rng) -> DataSchema {
    let value = 4 + rng.index(9);
    DataSchema {
        variables: (0..rng.index(5))
            .map(|i| {
                let ty = TYPES[rng.index(4)];
                let domain = match ty {
                    Type::Int if rng.chance(40) => {
                        let lo = rng.below(7) as i64 - 3;
                        Domain::Range {
                            lo,
                            hi: lo + rng.below(4) as i64,
                        }
                    }
                    Type::Text if rng.chance(40) => Domain::Values(
                        (0..1 + rng.index(3))
                            .map(|_| WORDS[rng.index(WORDS.len())].to_string())
                            .collect(),
                    ),
                    _ => Domain::Any,
                };
                let mut v = Variable {
                    ty,
                    domain,
                    control: false,
                };
                v.control = v.is_finite() && rng.chance(50);
                (format!("v{i}"), v)
            })
            .collect(),
        limits: Limits {
            value,
            instance: value + rng.index(2 * value + 1),
        },
    }
}

/// A random subset of the variables of `schema`.
fn some_names(rng: &mut Rng, schema: &DataSchema) -> BTreeSet<String> {
    schema
        .variables
        .keys()
        .filter(|_| rng.chance(40))
        .cloned()
        .collect()
}

/// Random input and result variables of an effect spec with their aliases (DATA-009): each declared variable is seen
/// under its own name or under the alias `<name>@`, the same for inputs and results.
fn some_aliases(rng: &mut Rng, schema: &DataSchema) -> (Aliases, Aliases) {
    let aliases: Aliases = schema
        .variables
        .keys()
        .map(|v| {
            let alias = if rng.chance(50) {
                format!("{v}@")
            } else {
                v.clone()
            };
            (v.clone(), alias)
        })
        .collect();
    let mut some = || -> Aliases {
        aliases
            .iter()
            .filter(|_| rng.chance(40))
            .map(|(v, a)| (v.clone(), a.clone()))
            .collect()
    };
    (some(), some())
}

/// Random values of an effect result under `results`, its aliases with the variable behind each: mostly under an
/// alias with a value for that variable, sometimes under a declared name, which may be no alias, or under an
/// undeclared one.
fn some_result(rng: &mut Rng, schema: &DataSchema, results: &BTreeMap<String, String>) -> Data {
    let declared: Vec<&String> = schema.variables.keys().collect();
    let aliases: Vec<(&String, &String)> = results.iter().collect();
    let mut values = Data::new();
    for _ in 0..rng.index(4) {
        let (name, variable) = if !aliases.is_empty() && rng.chance(90) {
            let (a, v) = aliases[rng.index(aliases.len())];
            (a.clone(), v.clone())
        } else if !declared.is_empty() && rng.chance(70) {
            let v = declared[rng.index(declared.len())].clone();
            (v.clone(), v)
        } else {
            ("undeclared".to_string(), "undeclared".to_string())
        };
        let value = match schema.variables.get(&variable) {
            Some(v) if rng.chance(92) => value_for(rng, v, schema.limits.value),
            _ => {
                let ty = TYPES[rng.index(4)];
                random_value(rng, ty, schema.limits.value)
            }
        };
        values.insert(name, value);
    }
    values
}

/// A random value of type `ty`; a text or bytes up to one byte above `limit`, often close to it.
fn random_value(rng: &mut Rng, ty: Type, limit: usize) -> Value {
    let len = if rng.chance(40) {
        limit - rng.index(2)
    } else {
        rng.index(limit + 2)
    };
    match ty {
        Type::Bool => Value::Bool(rng.chance(50)),
        Type::Int => Value::Int(match rng.index(4) {
            0 => i64::MIN,
            1 => i64::MAX,
            _ => rng.below(1000) as i64 - 500,
        }),
        // Text of one- and two-byte characters, now and then with a NUL.
        Type::Text => {
            let mut t = String::new();
            while t.len() < len {
                t.push(['a', 'ä', '\0', 'z'][rng.index(4)]);
            }
            Value::Text(t)
        }
        Type::Bytes => Value::Bytes((0..len).map(|_| rng.below(256) as u8).collect()),
    }
}

/// A random value for `variable`: mostly one of its domain, sometimes one of its type outside it.
fn value_for(rng: &mut Rng, variable: &Variable, limit: usize) -> Value {
    match &variable.domain {
        Domain::Range { lo, hi } if rng.chance(70) => {
            Value::Int(lo + rng.below((hi - lo) as u64 + 1) as i64)
        }
        Domain::Range { lo, hi } if rng.chance(50) => {
            Value::Int(if rng.chance(50) { lo - 1 } else { hi + 1 })
        }
        Domain::Values(values) if rng.chance(70) => {
            let values: Vec<&String> = values.iter().collect();
            Value::Text(values[rng.index(values.len())].clone())
        }
        _ => random_value(rng, variable.ty, limit),
    }
}

/// Random values: mostly of variables among `names` (all declared variables if `None`) with values of their type,
/// mostly in their domain, sometimes of other or undeclared variables, of the wrong type or outside the domain.
fn some_values(rng: &mut Rng, schema: &DataSchema, names: Option<&BTreeSet<String>>) -> Data {
    let declared: Vec<&String> = schema.variables.keys().collect();
    let wanted: Vec<&String> = match names {
        Some(n) => n.iter().collect(),
        None => declared.clone(),
    };
    let mut writes = Data::new();
    for _ in 0..rng.index(4) {
        let name = if !wanted.is_empty() && rng.chance(90) {
            wanted[rng.index(wanted.len())].clone()
        } else if !declared.is_empty() && rng.chance(70) {
            declared[rng.index(declared.len())].clone()
        } else {
            "undeclared".to_string()
        };
        let value = match schema.variables.get(&name) {
            Some(v) if rng.chance(92) => value_for(rng, v, schema.limits.value),
            _ => {
                let ty = TYPES[rng.index(4)];
                random_value(rng, ty, schema.limits.value)
            }
        };
        writes.insert(name, value);
    }
    writes
}

/// Random writes of a firing: random values (see `some_values`), now and then an unset write instead.
fn some_writes(rng: &mut Rng, schema: &DataSchema) -> getriebe_store::Writes {
    some_values(rng, schema, None)
        .into_iter()
        .map(|(n, v)| (n, if rng.chance(15) { None } else { Some(v) }))
        .collect()
}

/// A random literal of type `ty` for an expression: a value of `variable` if given, else of the type.
fn literal(rng: &mut Rng, ty: Type, variable: Option<&Variable>, limit: usize) -> Expr {
    let value = match variable {
        Some(v) => value_for(rng, v, limit),
        None => random_value(rng, ty, limit),
    };
    Expr::Lit(value)
}

/// A random well-typed `bool` expression over the variables of `schema` (DATA-006), of depth at most `depth`.
fn random_guard(rng: &mut Rng, schema: &DataSchema, depth: usize) -> Expr {
    let comparable: Vec<(&String, &Variable)> = schema
        .variables
        .iter()
        .filter(|(_, v)| v.ty != Type::Bytes)
        .collect();
    match rng.index(if depth == 0 { 3 } else { 6 }) {
        0 => expr::boolean(rng.chance(60)),
        1 | 2 if !comparable.is_empty() => {
            let (name, v) = comparable[rng.index(comparable.len())];
            let other = match comparable.iter().find(|(n, w)| w.ty == v.ty && *n != name) {
                Some((n, _)) if rng.chance(25) => expr::var(n),
                _ => literal(rng, v.ty, Some(v), schema.limits.value),
            };
            let (l, r) = if rng.chance(50) {
                (expr::var(name), other)
            } else {
                (other, expr::var(name))
            };
            match (v.ty, rng.index(6)) {
                (Type::Int, 0) => expr::lt(l, r),
                (Type::Int, 1) => expr::le(l, r),
                (Type::Int, 2) => expr::gt(l, r),
                (Type::Int, 3) => expr::ge(l, r),
                (Type::Bool, 0) => l,
                (_, 4) => expr::ne(l, r),
                _ => expr::eq(l, r),
            }
        }
        1 | 2 => expr::boolean(rng.chance(60)),
        3 => expr::not(random_guard(rng, schema, depth - 1)),
        4 => expr::and(
            random_guard(rng, schema, depth - 1),
            random_guard(rng, schema, depth - 1),
        ),
        _ => expr::or(
            random_guard(rng, schema, depth - 1),
            random_guard(rng, schema, depth - 1),
        ),
    }
}

/// A random data function (DATA-003): up to 3 assignments, each setting a variable to a literal, a variable or a guard
/// expression, copying a variable or unsetting one. It is well typed, as a deployment requires (`Bundle::validate`),
/// but a literal may lie outside the domain or above the limit of a value, so that its writes fail the check.
fn random_data_function(rng: &mut Rng, schema: &DataSchema) -> Vec<Assignment> {
    let declared: Vec<(&String, &Variable)> = schema.variables.iter().collect();
    let mut out = Vec::new();
    for _ in 0..rng.index(4) {
        if declared.is_empty() {
            break;
        }
        let (target, v) = declared[rng.index(declared.len())];
        let same: Vec<&String> = declared
            .iter()
            .filter(|(_, w)| w.ty == v.ty)
            .map(|(n, _)| *n)
            .collect();
        let limit = schema.limits.value;
        out.push(match rng.index(10) {
            0 => Assignment::unset(target),
            1 | 2 => Assignment::copy(target, same[rng.index(same.len())]),
            4 if v.ty != Type::Bytes => {
                Assignment::set(target, expr::var(same[rng.index(same.len())]))
            }
            5 if v.ty == Type::Bool => Assignment::set(target, random_guard(rng, schema, 1)),
            _ if v.ty == Type::Bytes => Assignment::copy(target, same[rng.index(same.len())]),
            _ => Assignment::set(target, literal(rng, v.ty, Some(v), limit)),
        });
    }
    out
}

/// Whether the firings on `description` are computed by it (EXEC-003): it has a guard or a data function. Otherwise
/// the test gives every firing random writes, and the consistency check leaves out guards and data functions.
fn described(description: &Description) -> bool {
    description
        .transitions
        .iter()
        .any(|s| s.guard.is_some() || !s.data.is_empty())
}

/// The net of a run with its description and the kinds of its inbox places: what every deployment of the run deploys,
/// with initial counts of its own.
struct Template {
    net: Net,
    description: Description,
    /// The kinds of the inbox places; `None` takes them from the requests (`Process::from_net`).
    inbox: Option<BTreeMap<usize, InboxKind>>,
    /// Whether the run aims at messages and resets or at scopes (`gateway_net`, `scope_net`): it starts instances
    /// with one or two start tokens, more often with none, and it sends messages more often.
    focus: bool,
    /// A transition that a valid random firing takes in half the cases where it is enabled: the cancel of a scope,
    /// so that it often comes before the ends of the tasks it races with.
    prefer: Option<usize>,
}

impl Template {
    /// The message names of the template with the variables each writes.
    fn messages(&self) -> Vec<(String, BTreeSet<String>)> {
        self.inbox
            .iter()
            .flatten()
            .filter_map(|(_, k)| match k {
                InboxKind::Message { name, writes } => Some((name.clone(), writes.clone())),
                _ => None,
            })
            .collect()
    }

    /// The process `p` of this template with the initial counts `counts`.
    fn process(&self, counts: &[usize]) -> Process {
        let mut process = Process::from_net("p", &self.net, counts, self.description.clone());
        if let Some(inbox) = &self.inbox {
            process.inbox = inbox.clone();
        }
        process
    }
}

/// A random net with up to 6 places, some of them inbox places, and up to 6 transitions with arc weights up to 2 and
/// up to 2 requests each; with a random schema and the effect specs of its transitions. Every inbox place has a kind
/// (result, failure, timer or message), and a request answers only into places of its kind, as a deployment requires.
/// Most nets have at least three inbox places, so that most requests can be effects and timers, and a third of the
/// nets with four places or more have a fourth, a message place (EXEC-001). An eighth of the transitions reset some
/// places (NET-010): mostly inbox places, sometimes ordinary ones, never one they produce into or one their own
/// requests answer into. In more than half of the nets the transitions have random guards and data functions
/// (`described`), transition 0 at least one of them.
fn random_net(rng: &mut Rng) -> Template {
    let schema = random_schema(rng);
    let with_functions = rng.chance(60);
    let places = 1 + rng.index(6);
    let mut inbox: Vec<usize> = (0..places).filter(|_| rng.chance(30)).collect();
    if places >= 3 && rng.chance(80) {
        let wanted = if places >= 4 && rng.chance(30) { 4 } else { 3 };
        while inbox.len() < wanted {
            let p = rng.index(places);
            if !inbox.contains(&p) {
                inbox.push(p);
            }
        }
        inbox.sort();
    }
    // The kinds: a result, a failure, a timer and a message place first, in random order of the places, then random
    // ones but messages. A message place is named after its place and writes some of the variables (DATA-007).
    let mut order = inbox.clone();
    rng.shuffle(&mut order);
    let mut kinds = BTreeMap::new();
    for (i, &p) in order.iter().enumerate() {
        let kind = match i {
            0 => InboxKind::Result,
            1 => InboxKind::Failure,
            2 => InboxKind::Timer,
            3 => InboxKind::Message {
                name: format!("m{p}"),
                writes: some_names(rng, &schema),
            },
            _ => [InboxKind::Result, InboxKind::Failure, InboxKind::Timer][rng.index(3)].clone(),
        };
        kinds.insert(p, kind);
    }
    let of_kind = |kind: InboxKind| -> Vec<usize> {
        kinds
            .iter()
            .filter(|(_, k)| **k == kind)
            .map(|(p, _)| *p)
            .collect()
    };
    let (results, failures, timers) = (
        of_kind(InboxKind::Result),
        of_kind(InboxKind::Failure),
        of_kind(InboxKind::Timer),
    );
    // A draining net, in which every transition consumes and produces little, runs its instances out of tokens, so that
    // firings complete them (FIRE-008).
    let draining = rng.chance(40);
    let mut specs = Vec::new();
    let mut transitions: Vec<Transition> = (0..1 + rng.index(6))
        .map(|_| {
            let mut requests = Vec::new();
            let mut effects = Vec::new();
            for _ in 0..rng.index(3) {
                if !results.is_empty()
                    && !failures.is_empty()
                    && (timers.is_empty() || rng.chance(75))
                {
                    let result = results[rng.index(results.len())];
                    let failure = failures[rng.index(failures.len())];
                    requests.push(Request::Effect { result, failure });
                    let (inputs, outs) = some_aliases(rng, &schema);
                    effects.push(EffectSpec {
                        handler: format!("h{}", rng.index(3)),
                        attempt_limit: 1 + rng.index(3) as u32,
                        // At the top of the range of the store now and then, so that a lease expiry lies above it.
                        lease_duration: if rng.chance(3) {
                            MAX_STORED - rng.below(2)
                        } else {
                            rng.below(1000)
                        },
                        inputs,
                        results: outs,
                    });
                } else if !timers.is_empty() {
                    let duration = if rng.chance(5) {
                        MAX_STORED - rng.below(2)
                    } else {
                        rng.below(100)
                    };
                    requests.push(Request::Timer {
                        place: timers[rng.index(timers.len())],
                        duration,
                    });
                }
            }
            let (guard, data) = if with_functions {
                let guard = rng.chance(60).then(|| random_guard(rng, &schema, 2));
                let mut data = random_data_function(rng, &schema);
                let mut guard = guard;
                if specs.is_empty() && data.is_empty() && guard.is_none() {
                    match schema.variables.keys().next() {
                        Some(name) => data.push(Assignment::unset(name)),
                        None => guard = Some(expr::boolean(true)),
                    }
                }
                (guard, data)
            } else {
                (None, Vec::new())
            };
            specs.push(TransitionSpec {
                effects,
                guard,
                data,
            });
            let mut pre: Vec<usize> = (0..places)
                .map(|_| if rng.chance(60) { 0 } else { 1 + rng.index(2) })
                .collect();
            if draining && pre.iter().all(|&w| w == 0) {
                pre[rng.index(places)] = 1;
            }
            let post: Vec<usize> = (0..places)
                .map(|p| match (inbox.contains(&p), draining) {
                    (true, _) => 0,
                    (false, true) => usize::from(rng.chance(10)),
                    (false, false) => rng.index(3),
                })
                .collect();
            // NET-010: the places a firing resets, in random order.
            let mut withdraw = Vec::new();
            if rng.chance(12) {
                let answered = |p: usize| {
                    requests.iter().any(|r| match *r {
                        Request::Effect { result, failure } => p == result || p == failure,
                        Request::Timer { place, .. } => p == place,
                    })
                };
                withdraw = (0..places)
                    .filter(|&p| {
                        post[p] == 0
                            && !answered(p)
                            && rng.chance(if inbox.contains(&p) { 75 } else { 20 })
                    })
                    .collect();
                rng.shuffle(&mut withdraw);
            }
            Transition {
                pre,
                post,
                requests,
                withdraw,
            }
        })
        .collect();
    // In a draining net every place has a transition that consumes from it, so that no token stays for good, and so
    // has every message place, so that messages do not only wait.
    for p in 0..places {
        let message = matches!(kinds.get(&p), Some(InboxKind::Message { .. }));
        if (draining || message) && transitions.iter().all(|t| t.pre[p] == 0) {
            let k = rng.index(transitions.len());
            transitions[k].pre[p] = 1;
        }
    }
    Template {
        net: Net::new(places, inbox, transitions).unwrap(),
        description: Description {
            schema,
            transitions: specs,
        },
        inbox: Some(kinds),
        focus: false,
        prefer: None,
    }
}

/// A random event-based gateway (EXEC-006, FIRE-012), for runs aimed at messages and resets. `open` (0) takes a start
/// token, puts it on the gateway and requests a timer, now and then an effect too. Each event takes the gateway token:
/// the message (1), the timer (2), the result (3) and the failure (4) of the effect, each into `done`, and each resets
/// a random choice of the inbox places of the other events, so that it takes back their requests (or not, and their
/// entries stay open). `end` (5) takes the done token. The initial counts put up to two tokens on the start, so that
/// the gateway may hold two, and now and then one into an inbox place. The schema is random; the transitions have no
/// guard and no data function, and the message name writes some of the variables.
fn gateway_net(rng: &mut Rng) -> Template {
    const START: usize = 0;
    const GATE: usize = 1;
    const TIMER: usize = 2;
    const MESSAGE: usize = 3;
    const RESULT: usize = 4;
    const FAILURE: usize = 5;
    const DONE: usize = 6;
    let schema = random_schema(rng);
    let row = |arcs: &[usize]| {
        let mut w = vec![0; 7];
        for &p in arcs {
            w[p] += 1;
        }
        w
    };
    let mut requests = vec![Request::Timer {
        place: TIMER,
        duration: rng.below(100),
    }];
    let mut effects = Vec::new();
    if rng.chance(60) {
        requests.push(Request::Effect {
            result: RESULT,
            failure: FAILURE,
        });
        let (inputs, results) = some_aliases(rng, &schema);
        effects.push(EffectSpec {
            handler: "h".to_string(),
            attempt_limit: 1 + rng.index(2) as u32,
            lease_duration: rng.below(1000),
            inputs,
            results,
        });
    }
    let mut transitions = vec![Transition {
        pre: row(&[START]),
        post: row(&[GATE]),
        requests,
        withdraw: vec![],
    }];
    for event in [MESSAGE, TIMER, RESULT, FAILURE] {
        let mut withdraw: Vec<usize> = [TIMER, MESSAGE, RESULT, FAILURE]
            .into_iter()
            .filter(|&p| p != event && rng.chance(if p == MESSAGE { 30 } else { 70 }))
            .collect();
        rng.shuffle(&mut withdraw);
        transitions.push(Transition {
            pre: row(&[GATE, event]),
            post: row(&[DONE]),
            requests: vec![],
            withdraw,
        });
    }
    transitions.push(Transition {
        pre: row(&[DONE]),
        post: row(&[]),
        requests: vec![],
        withdraw: vec![],
    });
    let mut specs = vec![TransitionSpec::default(); transitions.len()];
    specs[0].effects = effects;
    let kinds = BTreeMap::from([
        (TIMER, InboxKind::Timer),
        (
            MESSAGE,
            InboxKind::Message {
                name: "paid".to_string(),
                writes: some_names(rng, &schema),
            },
        ),
        (RESULT, InboxKind::Result),
        (FAILURE, InboxKind::Failure),
    ]);
    Template {
        net: Net::new(7, vec![TIMER, MESSAGE, RESULT, FAILURE], transitions).unwrap(),
        description: Description {
            schema,
            transitions: specs,
        },
        inbox: Some(kinds),
        focus: true,
        prefer: None,
    }
}

/// A random scope with a boundary timer (NET-010, FIRE-012, TRANS-005), for runs aimed at the cancel of a scope.
/// Places: `start` (0), `active` (1), `exit` (2), the boundary timer's place (3), then per task a ready place (for a
/// task that starts later), a busy place, a done place, its result and failure places, and now and then the place of
/// a timer of its own. `enter` (0) takes the start token, marks the scope active, starts some of one to three tasks
/// and readies the others, and requests the boundary timer. A task starts with its busy token, its effect and its
/// timer, if it has one: in `enter` or, if it starts later, in a transition of its own. Each task ends on its result
/// or its failure and withdraws its timer. `leave` takes the active token and every done token and withdraws the
/// boundary timer; `cancel` takes the active token and the boundary timer's token and resets every place of the scope
/// (ready, busy, done, result, failure and the timers of the tasks), in random order, now and then all but one of
/// them; `end` takes the exit token. The schema is random; the transitions have no guard and no data function.
fn scope_net(rng: &mut Rng) -> Template {
    const START: usize = 0;
    const ACTIVE: usize = 1;
    const EXIT: usize = 2;
    const TIMER: usize = 3;
    struct Task {
        ready: Option<usize>,
        busy: usize,
        done: usize,
        result: usize,
        failure: usize,
        timer: Option<usize>,
    }
    let schema = random_schema(rng);
    let mut next = 4;
    let mut place = || {
        next += 1;
        next - 1
    };
    let layout: Vec<Task> = (0..1 + rng.index(3))
        .map(|i| {
            let ready = (i > 0 && rng.chance(60)).then(&mut place);
            let (busy, done, result, failure) = (place(), place(), place(), place());
            let timer = rng.chance(60).then(&mut place);
            Task {
                ready,
                busy,
                done,
                result,
                failure,
                timer,
            }
        })
        .collect();
    let places = next;
    let row = |arcs: &[usize]| {
        let mut w = vec![0; places];
        for &p in arcs {
            w[p] += 1;
        }
        w
    };
    // The requests of the start of task `i` and their effect specs.
    let start = |i: usize, task: &Task, rng: &mut Rng| {
        let mut requests = vec![Request::Effect {
            result: task.result,
            failure: task.failure,
        }];
        let (inputs, results) = some_aliases(rng, &schema);
        let effect = EffectSpec {
            handler: format!("h{i}"),
            attempt_limit: 1 + rng.index(3) as u32,
            lease_duration: rng.below(1000),
            inputs,
            results,
        };
        if let Some(timer) = task.timer {
            requests.push(Request::Timer {
                place: timer,
                duration: rng.below(100),
            });
        }
        (requests, effect)
    };
    let mut transitions = Vec::new();
    let mut specs = Vec::new();
    // enter
    let mut post = vec![ACTIVE];
    let mut requests = vec![Request::Timer {
        place: TIMER,
        duration: rng.below(100),
    }];
    let mut effects = Vec::new();
    for (i, task) in layout.iter().enumerate() {
        match task.ready {
            Some(r) => post.push(r),
            None => {
                post.push(task.busy);
                let (r, e) = start(i, task, rng);
                requests.extend(r);
                effects.push(e);
            }
        }
    }
    transitions.push(Transition {
        pre: row(&[START]),
        post: row(&post),
        requests,
        withdraw: vec![],
    });
    specs.push(TransitionSpec {
        effects,
        ..TransitionSpec::default()
    });
    for (i, task) in layout.iter().enumerate() {
        if let Some(r) = task.ready {
            let (requests, effect) = start(i, task, rng);
            transitions.push(Transition {
                pre: row(&[r]),
                post: row(&[task.busy]),
                requests,
                withdraw: vec![],
            });
            specs.push(TransitionSpec {
                effects: vec![effect],
                ..TransitionSpec::default()
            });
        }
        for answer in [task.result, task.failure] {
            transitions.push(Transition {
                pre: row(&[task.busy, answer]),
                post: row(&[task.done]),
                requests: vec![],
                withdraw: task.timer.into_iter().collect(),
            });
            specs.push(TransitionSpec::default());
        }
    }
    let dones: Vec<usize> = layout.iter().map(|t| t.done).collect();
    transitions.push(Transition {
        pre: row(&[&[ACTIVE][..], &dones].concat()),
        post: row(&[EXIT]),
        requests: vec![],
        withdraw: vec![TIMER],
    });
    let mut scope: Vec<usize> = layout
        .iter()
        .flat_map(|t| {
            t.ready
                .into_iter()
                .chain([t.busy, t.done, t.result, t.failure])
                .chain(t.timer)
        })
        .collect();
    rng.shuffle(&mut scope);
    if rng.chance(15) {
        scope.pop();
    }
    let cancel = transitions.len();
    transitions.push(Transition {
        pre: row(&[ACTIVE, TIMER]),
        post: row(&[EXIT]),
        requests: vec![],
        withdraw: scope,
    });
    transitions.push(Transition {
        pre: row(&[EXIT]),
        post: row(&[]),
        requests: vec![],
        withdraw: vec![],
    });
    specs.resize(transitions.len(), TransitionSpec::default());
    let mut kinds = BTreeMap::from([(TIMER, InboxKind::Timer)]);
    for task in &layout {
        kinds.insert(task.result, InboxKind::Result);
        kinds.insert(task.failure, InboxKind::Failure);
        if let Some(timer) = task.timer {
            kinds.insert(timer, InboxKind::Timer);
        }
    }
    let inbox: Vec<usize> = kinds.keys().copied().collect();
    Template {
        net: Net::new(places, inbox, transitions).unwrap(),
        description: Description {
            schema,
            transitions: specs,
        },
        inbox: Some(kinds),
        focus: true,
        prefer: Some(cancel),
    }
}

/// A random binding that enables `t` in `m`, if there is one.
fn random_binding(rng: &mut Rng, net: &Net, m: &Marking, t: usize) -> Option<Binding> {
    let lowest = m.lowest_binding(net, t)?;
    let consumed = lowest
        .consumed
        .iter()
        .enumerate()
        .map(|(p, ids)| {
            let mut held: Vec<u64> = m
                .token_slice()
                .iter()
                .filter(|k| k.place == p)
                .map(|k| k.id)
                .collect();
            rng.shuffle(&mut held);
            held.truncate(ids.len());
            held
        })
        .collect();
    Some(Binding { consumed })
}

/// A binding that is likely, but not certain, to be invalid: one change to a valid or lowest binding.
fn spoil(rng: &mut Rng, mut b: Binding, next: u64) -> Binding {
    let places = b.consumed.len();
    match rng.index(5) {
        0 => b.consumed.truncate(rng.index(places)),
        1 => {
            let p = rng.index(places);
            b.consumed[p].push(rng.below(next + 3));
        }
        2 => {
            if let Some(p) = (0..places).find(|&p| b.consumed[p].len() >= 2) {
                b.consumed[p][1] = b.consumed[p][0];
            } else {
                b.consumed.push(vec![]);
            }
        }
        3 => {
            if let Some(p) = (0..places).find(|&p| !b.consumed[p].is_empty()) {
                let id = b.consumed[p].pop().unwrap();
                let q = (p + 1 + rng.index(places)) % places;
                b.consumed[q].push(id);
            } else {
                b.consumed[0].push(0);
            }
        }
        _ => {
            if let Some(p) = (0..places).find(|&p| !b.consumed[p].is_empty()) {
                b.consumed[p][0] = rng.below(next + 3);
            } else {
                b.consumed[0].push(rng.below(next + 3));
            }
        }
    }
    b
}

/// A call of the store interface.
#[derive(Debug)]
enum Call {
    /// The deployment of a new version of the run's process with the initial counts `counts`; with `broken`, of a
    /// bundle that fails `Bundle::validate` in the way it names.
    Deploy {
        counts: Vec<usize>,
        /// The capacity of every place, above 1 now and then (EXEC-010).
        capacities: Vec<usize>,
        broken: Option<&'static str>,
    },
    Create {
        process: ProcessId,
        start: u64,
        data: Data,
    },
    Processes,
    Process(ProcessId),
    Sources(DeploymentId),
    Load(InstanceId),
    Journal(InstanceId),
    Fire {
        id: InstanceId,
        fire: FireArgs,
    },
    Lease {
        entry: OutboxId,
        attempt: u32,
        now: u64,
    },
    Answer {
        entry: OutboxId,
        answer: Answer,
    },
    Message {
        id: InstanceId,
        message: Message,
    },
    Outbox(InstanceId),
    Scan,
    /// The firing step of the driver on a described net (`driver::fire_next`). `skips` says what the step passes over
    /// before the transition it fires: a transition enabled in the net whose guard does not hold (`"guard"`), else one
    /// that cannot be evaluated (`"unset"`), or nothing (`""`).
    Step {
        id: InstanceId,
        skips: &'static str,
    },
}

impl Call {
    /// The kind of write, or `None` for a read.
    fn write(&self) -> Option<&'static str> {
        match self {
            Call::Deploy { .. } => Some("deploy"),
            Call::Create { .. } => Some("create"),
            Call::Fire { .. } => Some("fire"),
            Call::Lease { .. } => Some("lease"),
            Call::Answer { .. } => Some("answer"),
            Call::Message { .. } => Some("message"),
            _ => None,
        }
    }

    /// What the call is, for the coverage counts.
    fn label(&self) -> &'static str {
        match self {
            Call::Step { skips: "guard", .. } => "step:guard",
            Call::Step { skips: "unset", .. } => "step:unset",
            Call::Step { .. } => "step",
            Call::Answer {
                answer: Answer::Result { .. },
                ..
            } => "result",
            Call::Answer {
                answer: Answer::Failure { .. },
                ..
            } => "failure",
            Call::Answer {
                answer: Answer::Timer,
                ..
            } => "timer",
            other => other.write().unwrap_or("read"),
        }
    }
}

/// The bundle that a deployment of `template` with `counts` stores, broken as `broken` says.
fn bundle_of(
    template: &Template,
    counts: &[usize],
    capacities: &[usize],
    broken: Option<&str>,
) -> Bundle {
    let mut process = template.process(counts);
    process.capacities = capacities.to_vec();
    let mut bundle = Bundle::of(vec![process]);
    match broken {
        None => {}
        Some("counts") => bundle.processes[0].counts.push(1),
        Some("source") => bundle.sources.clear(),
        Some("name") => bundle.processes.push(bundle.processes[0].clone()),
        Some("empty") => bundle.processes.clear(),
        Some("capacity") => bundle.processes[0].capacities[0] = 0,
        Some(other) => unreachable!("{other}"),
    }
    bundle
}

/// Runs `call` against `store`; the success value as text.
fn apply<S: Store + ?Sized>(
    call: &Call,
    template: &Template,
    store: &mut S,
) -> Result<String, StoreError> {
    fn text<T: std::fmt::Debug>(r: Result<T, StoreError>) -> Result<String, StoreError> {
        r.map(|v| format!("{v:?}"))
    }
    match call {
        Call::Deploy {
            counts,
            capacities,
            broken,
        } => text(store.deploy(&bundle_of(template, counts, capacities, *broken))),
        Call::Create {
            process,
            start,
            data,
        } => text(store.create(*process, *start, data)),
        Call::Processes => text(store.processes()),
        // TRANS-002, STORE-013: what a store hands out is what was deployed.
        Call::Process(id) => text(
            store
                .process(*id)
                .map(|d| (d.version.clone(), d.process.clone())),
        ),
        Call::Sources(id) => text(store.sources(*id)),
        Call::Load(id) => text(store.load(*id)),
        Call::Journal(id) => text(store.journal(*id)),
        Call::Fire { id, fire } => text(store.fire(*id, fire)),
        Call::Lease {
            entry,
            attempt,
            now,
        } => text(store.lease(*entry, *attempt, *now)),
        Call::Answer { entry, answer } => text(store.answer(*entry, answer.clone())),
        Call::Message { id, message } => text(store.message(*id, message)),
        Call::Outbox(id) => text(store.outbox(*id)),
        Call::Scan => text(store.open_entries()),
        Call::Step { id, .. } => text(driver::fire_next(store, *id)),
    }
}

/// The comparable outcome of a call.
fn outcome(r: &Result<String, StoreError>) -> String {
    match r {
        Ok(v) => format!("Ok({v})"),
        Err(e) => format!("Err({})", kind(e)),
    }
}

/// The name of the outcome, for the coverage counts: `Ok` (`Ok:completed` for a firing that completed its instance)
/// or the error variant, for a data error with its kind, for example `Data:WrongType`.
fn outcome_name(r: &Result<String, StoreError>) -> String {
    match r {
        Ok(v) if v.contains("Commit {") && v.contains("completed: true") => {
            "Ok:completed".to_string()
        }
        Ok(v) if v == "None" => "Ok:none".to_string(),
        Ok(_) => "Ok".to_string(),
        Err(StoreError::Data(e)) => {
            let text = format!("{e:?}");
            format!("Data:{}", text.split(['(', ' ']).next().unwrap())
        }
        Err(e) => {
            let text = format!("{e:?}");
            text.split(['(', ' ', '{']).next().unwrap().to_string()
        }
    }
}

/// The instance of a firing, lease or answer and its outbox before the call, for the coverage of resets; `None` for
/// another call or an instance that does not exist.
fn before_reset(call: &Call, model: &mut ModelStore) -> Option<(Instance, Vec<OutboxEntry>)> {
    let id = match call {
        Call::Fire { id, .. } => *id,
        Call::Lease { entry, .. } | Call::Answer { entry, .. } => entry.instance,
        _ => return None,
    };
    Some((model.load(id).ok()?, model.outbox(id).ok()?))
}

/// An instance id: mostly an existing one, sometimes one that does not exist.
fn some_instance(rng: &mut Rng, ids: &[InstanceId]) -> InstanceId {
    if ids.is_empty() || rng.chance(5) {
        ids.last().map_or(1, |l| l + 1) + rng.below(3)
    } else {
        ids[rng.index(ids.len())]
    }
}

/// An outbox entry: mostly an open one, effects preferred when `effects` is set, sometimes a closed one; `None`
/// stands for one that does not exist.
fn some_entry(
    rng: &mut Rng,
    model: &mut ModelStore,
    ids: &[InstanceId],
    effects: bool,
) -> Option<OutboxEntry> {
    let open = model.open_entries().unwrap();
    let open_effects: Vec<_> = open
        .iter()
        .filter(|e| matches!(e.kind, EntryKind::Effect(_)))
        .cloned()
        .collect();
    // A closed entry now and then, for duplicates.
    if rng.chance(12) {
        let closed: Vec<OutboxEntry> = ids
            .iter()
            .flat_map(|&id| model.outbox(id).unwrap())
            .filter(|e| e.state != EntryState::Open)
            .collect();
        if !closed.is_empty() {
            return Some(closed[rng.index(closed.len())].clone());
        }
    }
    if effects && !open_effects.is_empty() && rng.chance(80) {
        return Some(open_effects[rng.index(open_effects.len())].clone());
    }
    if !open.is_empty() && rng.chance(70) {
        return Some(open[rng.index(open.len())].clone());
    }
    let all = model.outbox(some_instance(rng, ids)).unwrap_or_default();
    if all.is_empty() || rng.chance(10) {
        None
    } else {
        Some(all[rng.index(all.len())].clone())
    }
}

/// An entry closed `withdrawn` of one of the instances `ids`, if there is one.
fn withdrawn_entry(
    rng: &mut Rng,
    model: &mut ModelStore,
    ids: &[InstanceId],
) -> Option<OutboxEntry> {
    let withdrawn: Vec<OutboxEntry> = ids
        .iter()
        .flat_map(|&id| model.outbox(id).unwrap())
        .filter(|e| e.state == EntryState::Closed(Outcome::Withdrawn))
        .collect();
    (!withdrawn.is_empty()).then(|| withdrawn[rng.index(withdrawn.len())].clone())
}

/// An attempt near `current`, mostly `current` itself.
fn near(rng: &mut Rng, current: u32) -> u32 {
    match rng.index(10) {
        0 => current + 1,
        1 => current.saturating_sub(1),
        2 => rng.below(4) as u32,
        _ => current,
    }
}

/// A timestamp, now and then at or above the range of the store.
fn some_time(rng: &mut Rng) -> u64 {
    if rng.chance(3) {
        ABOVE[rng.index(3)]
    } else if rng.chance(2) {
        MAX_STORED - rng.below(500)
    } else {
        rng.below(1_000_000)
    }
}

/// A random call, chosen with the help of the model store's state.
fn random_call(rng: &mut Rng, template: &Template, model: &mut ModelStore) -> Call {
    let (net, description) = (&template.net, &template.description);
    let versions = model.processes().unwrap();
    let ids = model.instances().unwrap();
    let roll = rng.index(100);
    // A new version with random initial counts, now and then a bundle that cannot be deployed.
    if versions.is_empty() || roll < 2 {
        // Now and then an empty initial marking, whose instances may start complete (FIRE-008).
        let empty = rng.chance(if template.focus { 15 } else { 5 });
        // On a gateway or a scope, one or two start tokens and now and then a token in an inbox place.
        let counts: Vec<usize> = (0..net.places())
            .map(|p| match (empty, template.focus, p) {
                (true, _, _) => 0,
                (false, true, 0) => 1 + usize::from(rng.chance(20)),
                (false, true, p) if net.is_inbox(p) => usize::from(rng.chance(5)),
                (false, true, _) => 0,
                (false, false, _) => rng.index(4),
            })
            .collect();
        let capacities: Vec<usize> = (0..net.places())
            .map(|p| {
                let message = matches!(
                    template.inbox.as_ref().and_then(|i| i.get(&p)),
                    Some(InboxKind::Message { .. })
                );
                if message || rng.chance(70) {
                    1
                } else {
                    2 + rng.index(3)
                }
            })
            .collect();
        let broken = rng
            .chance(15)
            .then(|| ["counts", "source", "name", "empty", "capacity"][rng.index(5)]);
        return Call::Deploy {
            counts,
            capacities,
            broken,
        };
    }
    if ids.is_empty() || roll < 10 {
        let process = if rng.chance(5) {
            versions.len() as u64 + 1 + rng.below(2)
        } else {
            versions[rng.index(versions.len())].id
        };
        let start = if rng.chance(5) {
            ABOVE[rng.index(3)]
        } else {
            rng.below(1_000_000)
        };
        // Start data now and then, which may fail the check (DATA-007).
        let data = if rng.chance(30) {
            some_values(rng, &description.schema, None)
        } else {
            Data::new()
        };
        return Call::Create {
            process,
            start,
            data,
        };
    }
    if roll < 45 {
        if described(description) && rng.chance(45) {
            let id = some_instance(rng, &ids);
            return random_step(net, description, model, id);
        }
        return random_fire(rng, net, description, model, &ids, template.prefer);
    }
    let messages = template.messages();
    // A message, mostly of a name of the net, with an id of a small set so that some are duplicates (STORE-012), now
    // and then to a complete instance.
    let band = if template.focus { 80 } else { 92 };
    if roll >= band && !messages.is_empty() && (template.focus || rng.chance(25)) {
        let (name, writes) = if rng.chance(90) {
            messages[rng.index(messages.len())].clone()
        } else {
            ("unknown".to_string(), BTreeSet::new())
        };
        // The ids of the messages each instance has accepted, and whether it is complete.
        let mut accepted: Vec<(InstanceId, Vec<String>)> = Vec::new();
        let mut complete = Vec::new();
        for &i in &ids {
            if model.load(i).is_ok_and(|x| x.completed) {
                complete.push(i);
                continue;
            }
            let journal = model.journal(i).unwrap_or_default();
            let m: Vec<String> = journal
                .into_iter()
                .filter_map(|r| match r {
                    getriebe_store::Record::Message { message, .. } => Some(message),
                    _ => None,
                })
                .collect();
            if !m.is_empty() {
                accepted.push((i, m));
            }
        }
        // Now and then a complete instance, or one that has accepted messages, with the id of one of them: a duplicate.
        let (id, message_id) = if !complete.is_empty() && rng.chance(20) {
            (
                complete[rng.index(complete.len())],
                format!("id{}", rng.index(4)),
            )
        } else if !accepted.is_empty() && rng.chance(25) {
            let (i, m) = &accepted[rng.index(accepted.len())];
            (*i, m[rng.index(m.len())].clone())
        } else if rng.chance(8) {
            (
                ids.last().map_or(1, |l| l + 1),
                format!("id{}", rng.index(4)),
            )
        } else {
            (some_instance(rng, &ids), format!("id{}", rng.index(4)))
        };
        let message = Message {
            name,
            id: message_id,
            time: if rng.chance(8) {
                ABOVE[rng.index(3)]
            } else {
                some_time(rng)
            },
            values: some_values(rng, &description.schema, Some(&writes)),
        };
        return Call::Message { id, message };
    }
    if roll < 92 {
        let lease = roll < 66;
        let effects = lease || rng.chance(60);
        // On a scope, now and then an entry that a firing has withdrawn: a late lease or answer (STORE-010).
        let late = template.prefer.is_some() && rng.chance(15);
        let entry = match late.then(|| withdrawn_entry(rng, model, &ids)).flatten() {
            Some(e) => Some(e),
            None => some_entry(rng, model, &ids, effects),
        };
        let missing = OutboxId {
            instance: some_instance(rng, &ids),
            position: rng.below(5),
            index: rng.index(3),
        };
        let id = entry.as_ref().map_or(missing, |e| e.id);
        let (is_effect, current, limit, results) = match entry.as_ref().map(|e| &e.kind) {
            Some(EntryKind::Effect(e)) => (true, e.attempt, e.attempt_limit, e.results.clone()),
            _ => (false, rng.below(3) as u32, 1, BTreeMap::new()),
        };
        if lease {
            return Call::Lease {
                entry: id,
                attempt: near(rng, current),
                now: some_time(rng),
            };
        }
        // On a scope, half the answers to an effect under lease are a result of its current attempt, so that results
        // often race with the cancel.
        if template.prefer.is_some() && is_effect && current > 0 && rng.chance(50) {
            return Call::Answer {
                entry: id,
                answer: Answer::Result {
                    attempt: current,
                    time: rng.below(1_000_000),
                    values: Data::new(),
                },
            };
        }
        let time = if rng.chance(5) {
            ABOVE[rng.index(3)]
        } else {
            some_time(rng)
        };
        let answer = match (is_effect, rng.index(10)) {
            (_, 0) => Answer::Timer,
            // A failure mostly when the attempt limit is reached, so that some are accepted.
            (true, 1..=4) => Answer::Failure {
                attempt: if current == limit && rng.chance(70) {
                    current
                } else {
                    near(rng, current)
                },
                time,
            },
            (false, 1 | 2) => Answer::Failure {
                attempt: current,
                time,
            },
            (true, _) | (false, 3) => Answer::Result {
                attempt: near(rng, current),
                time,
                values: some_result(rng, &description.schema, &results),
            },
            (false, _) => Answer::Timer,
        };
        return Call::Answer { entry: id, answer };
    }
    let id = some_instance(rng, &ids);
    let version = versions.len() as u64;
    match rng.index(7) {
        0 => Call::Load(id),
        1 => Call::Journal(id),
        2 => Call::Outbox(id),
        3 => Call::Processes,
        4 => Call::Process(1 + rng.below(version + 1)),
        5 => Call::Sources(rng.below(version + 2)),
        _ => Call::Scan,
    }
}

/// The firing step of the driver on instance `id`, with what it passes over.
fn random_step(
    net: &Net,
    description: &Description,
    model: &mut ModelStore,
    id: InstanceId,
) -> Call {
    let mut skips = "";
    if let Ok(instance) = model.load(id) {
        for t in 0..net.transition_count() {
            if !instance.marking.is_enabled(net, t) {
                continue;
            }
            match description.evaluate(t, &instance.data) {
                Ok(Some(_)) => break,
                Ok(None) => skips = "guard",
                Err(_) if skips.is_empty() => skips = "unset",
                Err(_) => {}
            }
        }
    }
    Call::Step { id, skips }
}

/// A random firing: mostly valid, sometimes with a stale version, an unknown transition, a spoiled binding or wrong
/// effect specs. On a described net its writes are those of the data function (EXEC-003); a transition whose guard
/// does not hold or that cannot be evaluated is given a binding that enables nothing, so that only firings of the
/// description commit, and the writes of a data function that cannot be evaluated are empty. A valid firing takes
/// `prefer` in half the cases where it is enabled.
fn random_fire(
    rng: &mut Rng,
    net: &Net,
    description: &Description,
    model: &mut ModelStore,
    ids: &[InstanceId],
    prefer: Option<usize>,
) -> Call {
    let id = some_instance(rng, ids);
    let Ok(instance) = model.load(id) else {
        return Call::Load(id);
    };
    let m = &instance.marking;
    let described = described(description);
    // On a described net, enabled means also that the guard holds and the data function evaluates (EXEC-003).
    let admissible =
        |t: usize| !described || matches!(description.evaluate(t, &instance.data), Ok(Some(_)));
    let enabled: Vec<usize> = (0..net.transition_count())
        .filter(|&t| m.is_enabled(net, t) && admissible(t))
        .collect();
    let mut version = instance.version;
    let empty = || Binding {
        consumed: vec![vec![]; net.places()],
    };
    let (transition, mut binding) = match rng.index(10) {
        // A stale version. STORE-003
        0 => {
            version = if version > 0 && rng.chance(50) {
                version - 1
            } else {
                version + 1 + rng.below(2)
            };
            let t = rng.index(net.transition_count());
            (t, m.lowest_binding(net, t).unwrap_or_else(empty))
        }
        // A transition that does not exist.
        1 => (net.transition_count() + rng.index(2), empty()),
        // A spoiled binding. NET-003
        2 => {
            let t = rng.index(net.transition_count());
            let b = random_binding(rng, net, m, t).unwrap_or_else(empty);
            (t, spoil(rng, b, m.next_id()))
        }
        // A valid firing, if any transition is enabled.
        _ => match enabled.as_slice() {
            [] => (rng.index(net.transition_count()), empty()),
            ts => {
                let t = match prefer {
                    Some(p) if ts.contains(&p) && rng.chance(50) => p,
                    _ => ts[rng.index(ts.len())],
                };
                (t, random_binding(rng, net, m, t).unwrap())
            }
        },
    };
    let mut writes = if described {
        if !admissible(transition) {
            binding = Binding { consumed: vec![] };
        }
        description
            .writes(transition, &instance.data)
            .unwrap_or_default()
    } else {
        some_writes(rng, &description.schema)
    };
    // Now and then random writes on a described net too, but only writes that the model store refuses with a data
    // error, so that the refusals of the check stay as frequent as on the other nets.
    if described && rng.chance(25) {
        let random = some_writes(rng, &description.schema);
        let fire = FireArgs {
            version,
            transition,
            binding: binding.clone(),
            effects: description.effects(transition).to_vec(),
            writes: random.clone(),
        };
        if let Err(StoreError::Data(_)) = model.clone().fire(id, &fire) {
            writes = random;
        }
    }
    let mut effects = description.effects(transition).to_vec();
    if rng.chance(6) {
        match rng.index(6) {
            // A lease duration above the range of the store, which a deployment does not take.
            4 => {
                if let Some(e) = effects.first_mut() {
                    e.lease_duration = ABOVE[1 + rng.index(2)];
                }
            }
            0 => {
                effects.pop();
            }
            1 => effects.push(EffectSpec {
                handler: "extra".to_string(),
                attempt_limit: 1,
                lease_duration: 1,
                inputs: Aliases::new(),
                results: Aliases::new(),
            }),
            2 => {
                if let Some(e) = effects.first_mut() {
                    e.attempt_limit = 0;
                }
            }
            3 => {
                // DATA-009: two declared variables under one alias, so that only the check of the aliases refuses.
                let declared: Vec<&String> = description.schema.variables.keys().take(2).collect();
                if let (Some(e), [first, second]) = (effects.first_mut(), declared.as_slice()) {
                    e.inputs.insert(first.to_string(), "same".to_string());
                    e.results.insert(second.to_string(), "same".to_string());
                }
            }
            _ => {
                if let Some(e) = effects.first_mut() {
                    let names = if rng.chance(50) {
                        &mut e.inputs
                    } else {
                        &mut e.results
                    };
                    names.insert("undeclared".to_string(), "undeclared".to_string());
                }
            }
        }
    }
    Call::Fire {
        id,
        fire: FireArgs {
            version,
            transition,
            binding,
            effects,
            writes,
        },
    }
}

/// Asserts that both stores hold the same process versions, each with the process that was deployed, and the same
/// sources (TRANS-002, STORE-013). They change only with a deployment; the SQLite store loads them again after a
/// reopen.
fn assert_same_processes(model: &mut ModelStore, sqlite: &mut SqliteStore, context: &str) {
    let versions = model.processes().unwrap();
    assert_eq!(
        sqlite.processes().unwrap(),
        versions,
        "{context}: process versions"
    );
    for v in &versions {
        let (stored, expected) = (sqlite.process(v.id).unwrap(), model.process(v.id).unwrap());
        assert_eq!(
            stored.version, expected.version,
            "{context}: version {}",
            v.id
        );
        assert_eq!(
            stored.process, expected.process,
            "{context}: process {}",
            v.id
        );
        assert_eq!(
            sqlite.sources(v.deployment).unwrap(),
            model.sources(v.deployment).unwrap(),
            "{context}: sources of {}",
            v.deployment
        );
    }
}

/// Asserts that both stores hold the same instances and outbox entries, and that every instance passes the
/// consistency check.
fn assert_same_state(
    description: &Description,
    model: &mut ModelStore,
    sqlite: &mut SqliteStore,
    context: &str,
) {
    let ids = model.instances().unwrap();
    assert_eq!(sqlite.instances().unwrap(), ids, "{context}: instances");
    for id in ids {
        assert_eq!(
            sqlite.load(id).unwrap(),
            model.load(id).unwrap(),
            "{context}: instance {id}"
        );
        assert_eq!(
            sqlite.journal(id).unwrap(),
            model.journal(id).unwrap(),
            "{context}: journal of {id}"
        );
        assert_eq!(
            sqlite.outbox(id).unwrap(),
            model.outbox(id).unwrap(),
            "{context}: outbox of {id}"
        );
        // FIRE-004, FIRE-007, FIRE-009, FIRE-010, STORE-010, DATA-004; on a described net also EXEC-003, DATA-003 and
        // DATA-005: every firing had its guard and the writes of its data function.
        if described(description) {
            driver::check(sqlite, id).unwrap();
        } else {
            driver::check_stored(sqlite, id).unwrap();
        }
    }
    // FIRE-006: the outbox scan finds the open entries.
    assert_eq!(
        sqlite.open_entries().unwrap(),
        model.open_entries().unwrap(),
        "{context}: open entries"
    );
}

/// How often each kind of call ended with each outcome.
#[derive(Default)]
struct Coverage(BTreeMap<(&'static str, String), usize>);

impl Coverage {
    fn add(&mut self, call: &Call, r: &Result<String, StoreError>) {
        *self.0.entry((call.label(), outcome_name(r))).or_insert(0) += 1;
        // An accepted firing with an unset write. DATA-003
        if let Call::Fire { fire, .. } = call
            && fire.writes.values().any(Option::is_none)
        {
            *self.0.entry(("unset", outcome_name(r))).or_insert(0) += 1;
        }
        // A firing that closed entries it withdrew. FIRE-012
        if let Ok(v) = r
            && v.contains("withdrawn: [OutboxId")
        {
            *self.0.entry(("withdraw", "Ok".to_string())).or_insert(0) += 1;
        }
    }

    /// The outcomes of the cancel of a scope (the transition `prefer` of a scope net) and of a late write to an entry
    /// that a firing closed (FIRE-012, STORE-010), under the label `cancel`: `Ok:running` for a cancel that closed an
    /// effect entry with an attempt under lease, `Ok:timer` for one that closed an open timer entry, `Ok:ordinary` for
    /// one that removed a token from an ordinary place, `Ok:result kept` and `Ok:failure kept` for one that removed the
    /// result or failure token of an effect whose entry keeps its outcome; under the labels `late lease` and `late
    /// answer` the outcome of a lease or an answer to an entry closed `withdrawn`. `before` is the instance of the call
    /// and its outbox before the call.
    fn add_reset(
        &mut self,
        template: &Template,
        call: &Call,
        before: Option<(Instance, Vec<OutboxEntry>)>,
        model: &mut ModelStore,
        r: &Result<String, StoreError>,
    ) {
        let Some((instance, outbox)) = before else {
            return;
        };
        let net = &template.net;
        let mut add = |label: &'static str, outcome: &str| {
            *self.0.entry((label, outcome.to_string())).or_insert(0) += 1;
        };
        let withdrawn = |e: &OutboxEntry| e.state == EntryState::Closed(Outcome::Withdrawn);
        match call {
            Call::Fire { id, fire } if r.is_ok() && template.prefer == Some(fire.transition) => {
                let after = model.outbox(*id).unwrap();
                let state_after =
                    |entry: &OutboxId| after.iter().find(|a| a.id == *entry).map(|a| a.state);
                for e in outbox.iter().filter(|e| e.state == EntryState::Open) {
                    let closed = after.iter().any(|a| a.id == e.id && withdrawn(a));
                    match &e.kind {
                        EntryKind::Effect(x) if closed && x.attempt > 0 => {
                            add("cancel", "Ok:running")
                        }
                        EntryKind::Timer { .. } if closed => add("cancel", "Ok:timer"),
                        _ => {}
                    }
                }
                let reset = &net.transitions()[fire.transition].withdraw;
                let consumed: BTreeSet<u64> =
                    fire.binding.consumed.iter().flatten().copied().collect();
                for k in instance.marking.token_slice() {
                    if !reset.contains(&k.place) || consumed.contains(&k.id) {
                        continue;
                    }
                    if !net.is_inbox(k.place) {
                        add("cancel", "Ok:ordinary");
                        continue;
                    }
                    let answered = instance.answers.iter().find(|(t, _)| *t == k.id);
                    match answered.and_then(|(_, entry)| state_after(entry)) {
                        Some(EntryState::Closed(Outcome::Result)) => {
                            add("cancel", "Ok:result kept")
                        }
                        Some(EntryState::Closed(Outcome::Failed)) => {
                            add("cancel", "Ok:failure kept")
                        }
                        _ => {}
                    }
                }
            }
            Call::Lease { entry, .. } if outbox.iter().any(|e| e.id == *entry && withdrawn(e)) => {
                add("late lease", &outcome_name(r));
            }
            Call::Answer { entry, .. } if outbox.iter().any(|e| e.id == *entry && withdrawn(e)) => {
                add("late answer", &outcome_name(r));
            }
            _ => {}
        }
    }

    /// How often a call with `label` ended with `outcome`; the label `answer` stands for every kind of answer, and the
    /// outcome `Data` for every kind of data error.
    fn count(&self, label: &str, outcome: &str) -> usize {
        let fits = |l: &str| {
            l == label || (label == "answer" && ["result", "failure", "timer"].contains(&l))
        };
        let matches =
            |o: &str| o == outcome || o.strip_prefix("Data:").is_some() && outcome == "Data";
        self.0
            .iter()
            .filter(|((l, o), _)| fits(l) && matches(o))
            .map(|(_, n)| n)
            .sum()
    }

    /// The outcomes in `must` that have not occurred yet.
    fn missing(&self, must: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
        must.iter()
            .copied()
            .filter(|(l, o)| self.count(l, o) == 0)
            .collect()
    }
}

/// What a run of the gate must have exercised: every accepted write, and the refusals of each write in the order the
/// store interface promises them; accepted unset writes; and firing steps of the driver that pass over a transition
/// whose guard does not hold or cannot be evaluated, or find nothing to fire. Rarer outcomes (a deadline or a value out
/// of range in a firing, a stale failure, a result outside the domain) occur too, but are not required.
const MUST_COVER: [(&str, &str); 45] = [
    ("deploy", "Ok"),
    ("deploy", "Bundle"),
    ("create", "Ok"),
    ("create", "NoProcess"),
    ("create", "Data"),
    ("fire", "Ok"),
    ("fire", "Ok:completed"),
    ("fire", "Completed"),
    ("fire", "Stale"),
    ("fire", "NotEnabled"),
    ("fire", "WrongEffects"),
    ("fire", "Data:Undeclared"),
    ("fire", "Data:WrongType"),
    ("fire", "Data:OutOfDomain"),
    ("fire", "Data:TooLarge"),
    ("fire", "Data:InstanceTooLarge"),
    ("lease", "Ok"),
    ("lease", "OutOfRange"),
    ("lease", "NoEntry"),
    ("lease", "WrongKind"),
    ("lease", "EntryClosed"),
    ("lease", "StaleAttempt"),
    ("lease", "AttemptLimit"),
    ("result", "Ok"),
    ("result", "OutOfRange"),
    ("result", "NoEntry"),
    ("result", "WrongKind"),
    ("result", "EntryClosed"),
    ("result", "NoAttempt"),
    ("result", "StaleAttempt"),
    ("result", "Data:NotResult"),
    ("result", "Data"),
    ("failure", "Ok"),
    ("failure", "WrongKind"),
    ("failure", "NoAttempt"),
    ("failure", "AttemptLimit"),
    ("timer", "Ok"),
    ("timer", "NoEntry"),
    ("timer", "WrongKind"),
    ("timer", "EntryClosed"),
    ("unset", "Ok"),
    ("step", "Ok"),
    ("step", "Ok:none"),
    ("step:guard", "Ok"),
    ("step:unset", "Ok"),
];

/// What a run on event-based gateways (`gateway_net`) must have exercised: every refusal of a message (their order is
/// checked by the two stores agreeing), accepted messages, firings that complete their instance, also with
/// a message left, and firings that close the entries of the inbox places they reset.
const MUST_COVER_MESSAGES: [(&str, &str); 11] = [
    ("message", "Ok"),
    ("message", "OutOfRange"),
    ("message", "NoInstance"),
    ("message", "Completed"),
    ("message", "Duplicate"),
    ("message", "NoMessagePlace"),
    ("message", "MessageWaiting"),
    ("message", "Data:NotMessage"),
    ("withdraw", "Ok"),
    ("fire", "Ok:completed"),
    ("complete", "Ok:message left"),
];

/// What the nets of a run aim at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Aim {
    /// Random nets (`random_net`).
    General,
    /// Messages and resets, on event-based gateways (`gateway_net`).
    Messages,
    /// The cancel of a scope (`scope_net`).
    Scopes,
}

/// What a run on scopes (`scope_net`) must have exercised: cancels that close an effect under lease and an open timer,
/// remove tokens of ordinary places and the result token of an effect that keeps its outcome; late leases and answers
/// to entries a firing closed, refused as closed; firings that close what they withdraw, stale firings, results and
/// completions. A cancel that removes a failure token (`Ok:failure kept`) is counted but rarer, and not required.
const MUST_COVER_SCOPES: [(&str, &str); 10] = [
    ("cancel", "Ok:running"),
    ("cancel", "Ok:timer"),
    ("cancel", "Ok:ordinary"),
    ("cancel", "Ok:result kept"),
    ("late lease", "EntryClosed"),
    ("late answer", "EntryClosed"),
    ("withdraw", "Ok"),
    ("fire", "Stale"),
    ("result", "Ok"),
    ("fire", "Ok:completed"),
];

/// The net of run `n`: with `example_first`, the example net (no requests) first, then random nets; aimed at messages,
/// random event-based gateways; aimed at scopes, random scopes.
fn net_of_run(rng: &mut Rng, n: usize, example_first: bool, aim: Aim) -> Template {
    if aim == Aim::Messages {
        gateway_net(rng)
    } else if aim == Aim::Scopes {
        scope_net(rng)
    } else if n == 0 && example_first {
        Template {
            net: example::net(),
            description: Description::default(),
            inbox: None,
            focus: false,
            prefer: None,
        }
    } else {
        random_net(rng)
    }
}

/// How many times its `nets` nets a run of the gate may take to exercise every outcome in `MUST_COVER`.
const COVER_WITHIN: usize = 4;

/// `nets` runs of `calls` random calls on both stores, on nets with the aim `aim`. With `gate`, the run goes on after
/// `nets` nets until it has exercised every outcome in `MUST_COVER` (`MUST_COVER_MESSAGES` aimed at messages,
/// `MUST_COVER_SCOPES` aimed at scopes), and fails if it has not within `COVER_WITHIN` times `nets` nets: a few
/// outcomes need a net with effects and instance data and come from only a few nets, so that a seed can miss them in
/// the first nets, but a generator that cannot reach an outcome still fails. Returns the number of nets.
fn differential(
    test: &str,
    mut rng: Rng,
    profile: Profile,
    (nets, calls): (usize, usize),
    gate: bool,
    aim: Aim,
) -> usize {
    let must: &[(&str, &str)] = match aim {
        Aim::General => &MUST_COVER,
        Aim::Messages => &MUST_COVER_MESSAGES,
        Aim::Scopes => &MUST_COVER_SCOPES,
    };
    let mut coverage = Coverage::default();
    let mut n = 0;
    while n < nets || (gate && n < COVER_WITHIN * nets && !coverage.missing(must).is_empty()) {
        let template = net_of_run(&mut rng, n, profile == Profile::Dev, aim);
        let scratch = Scratch::new(test);
        let mut model = ModelStore::new();
        let mut sqlite = SqliteStore::open(&scratch.db(), profile).unwrap();
        for c in 0..calls {
            // Durability across a close: reopening the store keeps every committed call. STORE-002
            let reopened = rng.chance(5);
            if reopened {
                drop(sqlite);
                sqlite = SqliteStore::open(&scratch.db(), profile).unwrap();
            }
            let call = random_call(&mut rng, &template, &mut model);
            let before = (aim == Aim::Scopes).then(|| before_reset(&call, &mut model));
            let expected = apply(&call, &template, &mut model);
            let actual = apply(&call, &template, &mut sqlite);
            let context = format!("net {n} call {c} ({call:?})");
            assert_eq!(outcome(&actual), outcome(&expected), "{context}");
            coverage.add(&call, &expected);
            if let Some(before) = before {
                coverage.add_reset(&template, &call, before, &mut model, &expected);
            }
            // FIRE-008, EXEC-007: a completion that leaves a message token.
            if let Call::Fire { id, .. } = &call
                && outcome_name(&expected) == "Ok:completed"
                && !model.load(*id).unwrap().marking.token_slice().is_empty()
            {
                *coverage
                    .0
                    .entry(("complete", "Ok:message left".to_string()))
                    .or_insert(0) += 1;
            }
            if reopened || call.write() == Some("deploy") {
                assert_same_processes(&mut model, &mut sqlite, &context);
            }
            assert_same_state(&template.description, &mut model, &mut sqlite, &context);
        }
        n += 1;
    }
    eprintln!("{test}: {n} nets, {:?}", coverage.0);
    if gate {
        let missing = coverage.missing(must);
        assert!(
            missing.is_empty(),
            "not exercised within {n} nets: {missing:?}"
        );
    }
    n
}

// FIRE-001, FIRE-002, FIRE-004, FIRE-007, FIRE-008, FIRE-009, FIRE-010, FIRE-011, STORE-001, STORE-003, STORE-009,
// STORE-010, STORE-011, STORE-013, NET-003, DATA-001, DATA-002, DATA-003, DATA-004, DATA-005, DATA-006, DATA-007,
// EXEC-001, EXEC-003, EXEC-004, EXEC-005, EXEC-007, EXEC-008, TRANS-002: on random nets with effects, timers and random
// schemas with domains the SQLite store behaves exactly like the model store: deployments of new versions (and of
// bundles that cannot be deployed), whose nets and descriptions read back as they were deployed, also after a reopen;
// creations with start data; firings with their writes (unset writes included) and outbox entries with their inputs,
// completions with the guards of the stored description, leases, answers with their values and the outbox scan,
// including failed writes (also those to complete instances), which change nothing. On nets with random guards and
// data functions the firings are those of the description, and the firing step of the driver passes over guards that
// do not hold or cannot be evaluated alike on both stores. The run must exercise every outcome in `MUST_COVER`.
#[test]
fn sqlite_store_agrees_with_the_model_store() {
    let test = "sqlite_store_agrees_with_the_model_store";
    differential(
        test,
        Rng::from_env(test),
        Profile::Dev,
        (40, 80),
        true,
        Aim::General,
    );
}

// STORE-012, EXEC-006, DATA-007, FIRE-002, FIRE-012, NET-010, FIRE-008, EXEC-004, EXEC-007, STORE-010: on random
// event-based gateways with a message place and transitions that reset places, the SQLite store behaves exactly like
// the model store:
// messages with duplicate ids, to unknown or complete instances, of unknown names, into a place that holds a message,
// and with values the name does not write, each refused alike in the order of the store interface, and accepted
// messages with their tokens, values, journal records and ids; firings that remove the tokens of the places they
// reset and close the entries that answer into them with the outcome `withdrawn`; and completions with tokens left in
// message places. The run must exercise every outcome in `MUST_COVER_MESSAGES`.
#[test]
fn sqlite_store_agrees_with_the_model_store_on_messages_and_resets() {
    let test = "sqlite_store_agrees_with_the_model_store_on_messages_and_resets";
    differential(
        test,
        Rng::from_env(test),
        Profile::Dev,
        (12, 80),
        true,
        Aim::Messages,
    );
}

// NET-010, FIRE-002, FIRE-012, EXEC-004, STORE-003, STORE-009, STORE-010, FIRE-008, CONC-011: on random scopes with
// a boundary timer, whose cancel resets ordinary places and the result, failure and timer places of its tasks, the
// SQLite store behaves exactly like the model store, and after every call the journal of every instance replays
// through the reference stepper to the stored state (`driver::check_stored`): cancels that remove the tokens of the
// scope and close the entries of effects still open, also under lease, and of timers of its tasks, and leave a result
// that came first with its outcome; cancels that race with results, timer tokens and the ends of tasks in any order;
// late leases and answers to the closed entries, refused alike. The run must exercise every outcome in
// `MUST_COVER_SCOPES`.
#[test]
fn sqlite_store_agrees_with_the_model_store_on_cancels() {
    let test = "sqlite_store_agrees_with_the_model_store_on_cancels";
    differential(
        test,
        Rng::from_env(test),
        Profile::Dev,
        (8, 120),
        true,
        Aim::Scopes,
    );
}

// The same with the durable profile, shorter because every commit syncs.
#[test]
fn sqlite_store_agrees_with_the_model_store_durably() {
    let test = "sqlite_store_agrees_with_the_model_store_durably";
    differential(
        test,
        Rng::from_env(test),
        Profile::Durable,
        (2, 30),
        false,
        Aim::General,
    );
}

// A longer run, outside the gates.
#[test]
#[ignore = "slow: long differential run"]
fn sqlite_store_agrees_with_the_model_store_long() {
    let test = "sqlite_store_agrees_with_the_model_store_long";
    differential(
        test,
        Rng::from_env(test),
        Profile::Dev,
        (300, 200),
        true,
        Aim::General,
    );
    let test = "sqlite_store_agrees_with_the_model_store_on_messages_and_resets_long";
    differential(
        test,
        Rng::from_env(test),
        Profile::Dev,
        (100, 200),
        true,
        Aim::Messages,
    );
    let test = "sqlite_store_agrees_with_the_model_store_on_cancels_long";
    differential(
        test,
        Rng::from_env(test),
        Profile::Dev,
        (100, 200),
        true,
        Aim::Scopes,
    );
}

// A seed whose first 40 nets miss an outcome of `MUST_COVER` (with this generator most often a firing step that
// passes over a guard that does not hold); the run goes on until it has them. A change to the generator changes what a
// seed does: then run `sqlite_store_agrees_with_the_model_store` with `--nocapture` over a range of `GETRIEBE_SEED`
// values and take a seed whose run prints more than 40 nets (about half do).
#[test]
fn a_seed_that_misses_an_outcome_runs_on_until_it_is_covered() {
    let test = "a_seed_that_misses_an_outcome_runs_on_until_it_is_covered";
    let seed = 112;
    let nets = differential(
        test,
        Rng::new(seed),
        Profile::Dev,
        (40, 80),
        true,
        Aim::General,
    );
    assert!(nets > 40, "seed {seed} was covered within 40 nets");
}

// A run that fails names its seed after the panic message, where it is not lost among the output of the run. The
// test runs itself as a child that panics on purpose.
#[test]
fn a_failed_run_prints_its_seed() {
    let test = "a_failed_run_prints_its_seed";
    if std::env::var_os("GETRIEBE_PANIC_ON_PURPOSE").is_some() {
        let _rng = Rng::from_env(test);
        panic!("on purpose");
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("GETRIEBE_PANIC_ON_PURPOSE", "1")
        .env("GETRIEBE_SEED", "4242")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let panic = stderr.find("on purpose").expect(&stderr);
    assert!(
        stderr[panic..].contains(&format!("{test} failed with GETRIEBE_SEED=4242")),
        "{stderr}"
    );
}

/// The kinds of write a fault can hit.
const WRITES: [&str; 6] = ["deploy", "create", "fire", "lease", "answer", "message"];

/// One run with a fault in the `skip + 1`-th accepted write of kind `target`. Returns false if the run ended before
/// such a write came up.
fn fault_run(rng: &mut Rng, test: &str, target: &str, fault: Fault, context: &str) -> bool {
    // A message is accepted mostly on a gateway.
    let template = if target == "message" {
        gateway_net(rng)
    } else {
        random_net(rng)
    };
    let scratch = Scratch::new(test);
    let mut model = ModelStore::new();
    let mut store = Faulty::new(SqliteStore::open(&scratch.db(), Profile::Dev).unwrap());
    let mut skip = rng.below(3);
    for _ in 0..400 {
        let call = random_call(rng, &template, &mut model);
        let mut after = model.clone();
        let accepted = apply(&call, &template, &mut after).is_ok();
        if call.write() == Some(target) && accepted && skip == 0 {
            store.fail_next(fault);
            let actual = apply(&call, &template, &mut store);
            assert!(
                matches!(actual, Err(StoreError::CommitFailed(_))),
                "{context}: {actual:?}"
            );
            assert!(store.stopped());
            // The durable outcome took effect in the inner store.
            if fault.durability == Durability::Durable {
                model = after;
            }
            // STORE-005: after the error the store accepts no further calls, reads included.
            for _ in 0..5 {
                let call = random_call(rng, &template, &mut model);
                assert!(
                    matches!(
                        apply(&call, &template, &mut store),
                        Err(StoreError::Stopped)
                    ),
                    "{context}: {call:?} after the fault"
                );
            }
            // The restart sees the write exactly if it was durable. STORE-001, STORE-002
            drop(store.into_inner());
            let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
            assert_same_processes(&mut model, &mut sqlite, context);
            assert_same_state(&template.description, &mut model, &mut sqlite, context);
            return true;
        }
        if call.write() == Some(target) && accepted {
            skip -= 1;
        }
        let actual = apply(&call, &template, &mut store);
        assert_eq!(
            outcome(&actual),
            outcome(&apply(&call, &template, &mut model)),
            "{context}: {call:?}"
        );
    }
    false
}

/// `rounds` rounds over every kind of write, both durabilities and both kinds of error.
fn faults(test: &str, rounds: usize) {
    let mut rng = Rng::from_env(test);
    let mut runs = 0;
    for round in 0..rounds {
        for target in WRITES {
            for durability in [Durability::Durable, Durability::Lost] {
                let kind = [fault::Kind::Commit, fault::Kind::Sync][round % 2];
                let fault = Fault { kind, durability };
                let context = format!("round {round}: {target} with {fault:?}");
                let mut tries = 0;
                while !fault_run(&mut rng, test, target, fault, &context) {
                    tries += 1;
                    runs += 1;
                    assert!(tries < 50, "{context}: no accepted write of that kind");
                }
                runs += 1;
            }
        }
    }
    eprintln!(
        "{test}: {} faults in accepted writes, {runs} runs",
        rounds * 2 * WRITES.len()
    );
}

// STORE-005, STORE-001, STORE-002: a commit or sync error in an accepted write of each kind stops the store, and after
// a restart the store holds the state with the write if it was durable and without it if it was lost.
#[test]
fn a_failed_commit_stops_the_store_and_either_outcome_recovers() {
    faults(
        "a_failed_commit_stops_the_store_and_either_outcome_recovers",
        4,
    );
}

// ---- Through the store thread ----

/// The write that `call` stands for, or `None` for a read; as `apply` does it.
fn write_of(call: &Call, template: &Template) -> Option<Write> {
    Some(match call {
        Call::Deploy {
            counts,
            capacities,
            broken,
        } => Write::Deploy {
            bundle: Arc::new(bundle_of(template, counts, capacities, *broken)),
        },
        Call::Create {
            process,
            start,
            data,
        } => Write::Create {
            process: *process,
            start: *start,
            data: data.clone(),
        },
        Call::Fire { id, fire } => Write::Fire {
            id: *id,
            fire: fire.clone(),
        },
        Call::Lease {
            entry,
            attempt,
            now,
        } => Write::Lease {
            entry: *entry,
            attempt: *attempt,
            now: *now,
        },
        Call::Answer { entry, answer } => Write::Answer {
            entry: *entry,
            answer: answer.clone(),
        },
        Call::Message { id, message } => Write::Message {
            id: *id,
            message: message.clone(),
        },
        _ => return None,
    })
}

/// `count` random writes on the net of run `n`, with the model store after each of them (`models[k]` after `k`
/// writes) and the outcome of each in the model store.
struct Run {
    template: Template,
    calls: Vec<Call>,
    writes: Vec<Write>,
    outcomes: Vec<String>,
    models: Vec<ModelStore>,
}

impl Run {
    fn new(rng: &mut Rng, n: usize, count: usize) -> Run {
        let aim = if n % 3 == 2 {
            Aim::Messages
        } else {
            Aim::General
        };
        let template = net_of_run(rng, n, true, aim);
        let mut model = ModelStore::new();
        let mut w = Run {
            template,
            calls: Vec::new(),
            writes: Vec::new(),
            outcomes: Vec::new(),
            models: vec![model.clone()],
        };
        while w.writes.len() < count {
            let call = random_call(rng, &w.template, &mut model);
            let Some(write) = write_of(&call, &w.template) else {
                continue;
            };
            let r = apply(&call, &w.template, &mut model);
            w.outcomes.push(outcome(&r));
            w.calls.push(call);
            w.writes.push(write);
            w.models.push(model.clone());
        }
        w
    }
}

/// The replies of a run, each with the number of its write.
type Replies = Vec<(usize, Result<String, StoreError>)>;

/// Runs `writes` through a store thread on `store`: the first commit is held until every write is queued, so that the
/// groups after it are full. Returns how the thread ended and the replies that arrived, each with the number of its
/// write, in the order they arrived.
fn through_thread<S: getriebe_store::GroupStore + Send + 'static>(
    store: S,
    writes: &[Write],
    group_commit: bool,
    max_group: usize,
) -> (getriebe_store::Ended<Gate<S>>, Replies) {
    let (hold, held, release) = hold_first();
    let config = Config {
        queue: writes.len(),
        group_commit,
        max_group,
    };
    let thread = StoreThread::spawn(Gate::new(store, hold), config).unwrap();
    let handle = thread.handle();
    let (replies, arrived) = mpsc::channel();
    for (k, w) in writes.iter().enumerate() {
        let replies = replies.clone();
        handle
            .send(w.clone(), move |r| {
                replies.send((k, reply_text(r))).unwrap()
            })
            .unwrap();
        if k == 0 {
            held.recv().unwrap();
        }
    }
    drop(replies);
    release.send(()).unwrap();
    let ended = thread.join();
    (ended, arrived.iter().collect())
}

/// `nets` runs of `count` random writes through the store thread: every write gets the reply the model store gives,
/// in order, and after a restart the SQLite store holds what the model store holds. With group commit the groups are
/// full, of a random size.
fn thread_differential(test: &str, nets: usize, count: usize, group_commit: bool) {
    let mut rng = Rng::from_env(test);
    let mut refused = 0;
    for n in 0..nets {
        let w = Run::new(&mut rng, n, count);
        let max_group = 2 + rng.index(10);
        let scratch = Scratch::new(test);
        let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let (ended, replies) = through_thread(store, &w.writes, group_commit, max_group);
        assert!(ended.error.is_none(), "net {n}: {:?}", ended.error);
        assert_eq!(replies.len(), count, "net {n}");
        for (i, (k, r)) in replies.iter().enumerate() {
            assert_eq!(*k, i, "net {n}: replies out of order");
            assert_eq!(
                outcome(r),
                w.outcomes[i],
                "net {n} write {i} ({:?})",
                w.calls[i]
            );
            refused += usize::from(r.is_err());
        }
        // The first commit was held with one write; the next group takes as many as fit.
        let largest = if group_commit {
            max_group.min(count - 1)
        } else {
            1
        };
        assert_eq!(ended.stats.largest, largest, "net {n}");
        drop(ended.store);
        let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        let mut model = w.models[count].clone();
        let context = format!("net {n} after the thread");
        assert_same_processes(&mut model, &mut sqlite, &context);
        assert_same_state(&w.template.description, &mut model, &mut sqlite, &context);
    }
    eprintln!("{test}: {refused} refused writes");
    assert!(refused > 0, "no write was refused");
}

// CONC-001, STORE-004, FIRE-001, FIRE-002, STORE-001, STORE-003, STORE-009, STORE-010: with group commit, full
// groups of random writes (accepted and refused, each under its own savepoint) give every write the reply of the
// model store that runs them one after another, in order, and leave the same state.
#[test]
fn the_store_thread_agrees_with_the_model_store_with_group_commit() {
    thread_differential(
        "the_store_thread_agrees_with_the_model_store_with_group_commit",
        20,
        60,
        true,
    );
}

// The same without group commit: every write is a transaction of its own.
#[test]
fn the_store_thread_agrees_with_the_model_store_without_group_commit() {
    thread_differential(
        "the_store_thread_agrees_with_the_model_store_without_group_commit",
        8,
        60,
        false,
    );
}

// STORE-005, STORE-004, STORE-001, STORE-002: a commit or sync error in the second commit, a full group of random
// writes (or one write without group commit), leaves the reply of the first commit as the only one; after a restart
// the store holds the state after the whole failed group if it was durable, and the state after the first commit if
// it was lost.
#[test]
fn a_failed_group_commit_stops_the_replies_and_either_outcome_recovers() {
    let test = "a_failed_group_commit_stops_the_replies_and_either_outcome_recovers";
    let mut rng = Rng::from_env(test);
    let mut n = 0;
    for group_commit in [true, false] {
        for kind in [fault::Kind::Commit, fault::Kind::Sync] {
            for durability in [Durability::Durable, Durability::Lost] {
                for _ in 0..2 {
                    let context = format!("group commit {group_commit}, {kind:?}, {durability:?}");
                    let count = 24;
                    let w = Run::new(&mut rng, n, count);
                    n += 1;
                    let max_group = 2 + rng.index(10);
                    let scratch = Scratch::new(test);
                    let mut store =
                        Faulty::new(SqliteStore::open(&scratch.db(), Profile::Dev).unwrap());
                    store.fail_after(1, Fault { kind, durability });
                    let (ended, replies) =
                        through_thread(store, &w.writes, group_commit, max_group);
                    assert!(
                        matches!(ended.error, Some(StoreError::CommitFailed(_))),
                        "{context}: {:?}",
                        ended.error
                    );
                    assert_eq!(replies.len(), 1, "{context}: {replies:?}");
                    assert_eq!(outcome(&replies[0].1), w.outcomes[0], "{context}");
                    let failed = if group_commit { max_group } else { 1 };
                    let after = match durability {
                        Durability::Durable => 1 + failed,
                        Durability::Lost => 1,
                    };
                    drop(ended.store);
                    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
                    let mut model = w.models[after].clone();
                    assert_same_processes(&mut model, &mut sqlite, &context);
                    assert_same_state(&w.template.description, &mut model, &mut sqlite, &context);
                }
            }
        }
    }
}
