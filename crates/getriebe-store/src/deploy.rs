//! Deployed processes (TRANS-001, TRANS-002, EXEC-001, STORE-013): the compiled bundle that a deployment stores, and
//! the process versions it creates.
//!
//! A bundle is what the compiler makes of a set of process models: their source files and, per process, the compiled
//! result. That is the net as the parts `Net::new` takes, the initial counts (TRANS-008), the description of the net
//! (the data schema, per transition its effect specs with the aliases of their variables, guard and data function), the
//! capacity of every place (EXEC-010), the kind of every inbox place, and for every place and transition its name with
//! the node, file and line it comes from (TRANS-001). A store keeps all of it in one transaction (`Store::deploy`):
//! every process of the bundle becomes a new version of its name, numbered from 1, and a stored version never changes.
//! The store does not compile; what it keeps is what it was given, and an instance runs on the net and the description
//! of its process version for its whole life.
//!
//! The glossary's description of a deployed process includes the capacities of its places and the kinds of its inbox
//! places; here they sit beside `driver::Description` in `Process::capacities` and `Process::inbox`, since the firing
//! step of the shell does not need them.

use crate::driver::Description;
use crate::store::{MAX_STORED, StoreError};
use getriebe_core::net::{Net, NetError, Request, Transition};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Identity of a process version. The store issues ids from 1 in deployment order; they are unique across process
/// names.
pub type ProcessId = u64;

/// Identity of a deployment. The store issues ids from 1 in deployment order.
pub type DeploymentId = u64;

/// A net as the parts that `Net::new` takes: the place count, the inbox places in increasing order, and the
/// transitions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetParts {
    pub places: usize,
    pub inbox: Vec<usize>,
    pub transitions: Vec<Transition>,
}

impl NetParts {
    /// The parts of `net`.
    pub fn of(net: &Net) -> NetParts {
        NetParts {
            places: net.places(),
            inbox: net.inbox_places().to_vec(),
            transitions: net.transitions().to_vec(),
        }
    }

    /// The net of these parts, if it is well formed.
    pub fn build(&self) -> Result<Net, NetError> {
        Net::new(self.places, self.inbox.clone(), self.transitions.clone())
    }
}

/// The kind of an inbox place (EXEC-001): the place of the results or of the failures of an effect, the place of a
/// timer, or the place of a message name with the variables a message of that name may write (DATA-007).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InboxKind {
    Result,
    Failure,
    Timer,
    Message {
        name: String,
        writes: BTreeSet<String>,
    },
}

/// Where a place or a transition of the net comes from (TRANS-001): its name in the net (for example `check.busy`)
/// and the node of the model, the source file and the line (from 1) it was translated from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub name: String,
    pub node: String,
    pub file: String,
    pub line: u32,
}

/// A compiled process of a bundle (EXEC-001).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    /// The name of the process; every deployment of the name makes a new version of it.
    pub name: String,
    /// The path of the source file that declares the process, one of the bundle's.
    pub source: String,
    pub net: NetParts,
    /// The initial counts per place (TRANS-008); every instance starts from them (EXEC-008).
    pub counts: Vec<usize>,
    /// The capacity of every place, at least 1 (EXEC-010, TRANS-032): the most tokens the translation means it to
    /// hold. Nothing enforces it at run time; the model check reports a place over it (SOUND-006). A message place
    /// holds at most one token by the message step (EXEC-006) and has capacity 1 here.
    pub capacities: Vec<usize>,
    /// The description, with one transition spec per transition of the net.
    pub description: Description,
    /// The kind of every inbox place, by place.
    pub inbox: BTreeMap<usize, InboxKind>,
    /// The origin of every place, by place.
    pub places: Vec<Origin>,
    /// The origin of every transition, by transition.
    pub transitions: Vec<Origin>,
}

impl Process {
    /// A process made directly from a net, for tests and for nets not written in the notation: its source is the file
    /// `<name>.getriebe`, places and transitions are named `p<i>` and `t<i>` from line 1 of it, every place has capacity
    /// 1, the description gets a transition spec for every transition, and every inbox place takes its kind from the
    /// first request that answers into it, or `Result` if none does.
    pub fn from_net(name: &str, net: &Net, counts: &[usize], description: Description) -> Process {
        let file = format!("{name}.getriebe");
        let origin = |prefix: &str, i: usize| Origin {
            name: format!("{prefix}{i}"),
            node: format!("{prefix}{i}"),
            file: file.clone(),
            line: 1,
        };
        let mut description = description;
        description.transitions.resize_with(
            net.transition_count().max(description.transitions.len()),
            Default::default,
        );
        let mut inbox = BTreeMap::new();
        for t in net.transitions() {
            for r in &t.requests {
                let kinds = match *r {
                    Request::Effect { result, failure } => {
                        vec![(result, InboxKind::Result), (failure, InboxKind::Failure)]
                    }
                    Request::Timer { place, .. } => vec![(place, InboxKind::Timer)],
                };
                for (p, kind) in kinds {
                    inbox.entry(p).or_insert(kind);
                }
            }
        }
        for &p in net.inbox_places() {
            inbox.entry(p).or_insert(InboxKind::Result);
        }
        Process {
            name: name.to_string(),
            source: file.clone(),
            net: NetParts::of(net),
            counts: counts.to_vec(),
            capacities: vec![1; net.places()],
            description,
            inbox,
            places: (0..net.places()).map(|p| origin("p", p)).collect(),
            transitions: (0..net.transition_count())
                .map(|t| origin("t", t))
                .collect(),
        }
    }

    /// Checks the process against the net it compiles to and against `files`, the paths of the bundle's sources.
    pub(crate) fn validate(&self, files: &BTreeSet<&str>) -> Result<(), String> {
        if !files.contains(self.source.as_str()) {
            return Err(format!("the source {:?} is not in the bundle", self.source));
        }
        let parts = &self.net;
        bounded(parts.places as u64, "the place count")?;
        let net = parts
            .build()
            .map_err(|e| format!("the net is not well formed: {e:?}"))?;
        if !parts.inbox.windows(2).all(|w| w[0] < w[1]) {
            return Err("the inbox places are not in increasing order".to_string());
        }
        if self.counts.len() != parts.places {
            return Err("the initial counts do not have one count per place".to_string());
        }
        for &c in &self.counts {
            bounded(c as u64, "an initial count")?;
        }
        if self.capacities.len() != parts.places {
            return Err("the capacities do not have one capacity per place".to_string());
        }
        for (p, &c) in self.capacities.iter().enumerate() {
            bounded(c as u64, "a capacity")?;
            let message = matches!(self.inbox.get(&p), Some(InboxKind::Message { .. }));
            if c < 1 || (message && c != 1) {
                return Err(format!(
                    "place {p} has capacity {c}; a place has at least 1, a message place 1"
                ));
            }
        }
        if !self.inbox.keys().copied().eq(parts.inbox.iter().copied()) {
            return Err("the inbox kinds are not those of the inbox places".to_string());
        }
        let schema = &self.description.schema;
        let mut messages = BTreeSet::new();
        for kind in self.inbox.values() {
            if let InboxKind::Message { name, writes } = kind {
                if name.is_empty() || !messages.insert(name.as_str()) {
                    return Err(format!(
                        "the message name {name:?} is empty or has two places"
                    ));
                }
                if let Some(v) = writes.iter().find(|v| !schema.variables.contains_key(*v)) {
                    return Err(format!(
                        "message {name:?} writes the undeclared variable {v:?}"
                    ));
                }
            }
        }
        self.description
            .validate()
            .map_err(|e| format!("the description: {e}"))?;
        bounded(schema.limits.value as u64, "the limit of a value")?;
        bounded(schema.limits.instance as u64, "the limit of an instance")?;
        if self.description.transitions.len() != parts.transitions.len() {
            return Err("the description does not have one spec per transition".to_string());
        }
        for (t, (tr, spec)) in parts
            .transitions
            .iter()
            .zip(&self.description.transitions)
            .enumerate()
        {
            for w in tr.pre.iter().chain(&tr.post) {
                bounded(*w as u64, "a weight")?;
            }
            let mut effects = 0;
            for r in &tr.requests {
                let fits = match *r {
                    Request::Effect { result, failure } => {
                        effects += 1;
                        self.inbox.get(&result) == Some(&InboxKind::Result)
                            && self.inbox.get(&failure) == Some(&InboxKind::Failure)
                    }
                    Request::Timer { place, duration } => {
                        bounded(duration, "a timer duration")?;
                        self.inbox.get(&place) == Some(&InboxKind::Timer)
                    }
                };
                if !fits {
                    return Err(format!(
                        "transition {t}: a request answers into a place of another kind"
                    ));
                }
            }
            if spec.effects.len() != effects {
                return Err(format!(
                    "transition {t}: the effect specs do not match the effect requests"
                ));
            }
            for e in &spec.effects {
                bounded(e.lease_duration, "a lease duration")?;
                let undeclared = e
                    .inputs
                    .keys()
                    .chain(e.results.keys())
                    .find(|v| !schema.variables.contains_key(*v));
                if e.attempt_limit < 1 || e.handler.is_empty() || undeclared.is_some() {
                    return Err(format!(
                        "transition {t}: an effect spec has no handler, no attempt or an undeclared variable"
                    ));
                }
                if !e.aliases_valid() {
                    return Err(format!(
                        "transition {t}: an effect spec has an empty alias, two aliases of a variable or an alias \
                         of two variables"
                    ));
                }
            }
        }
        if self.places.len() != net.places() || self.transitions.len() != net.transition_count() {
            return Err("the origins do not name every place and transition once".to_string());
        }
        let mut names = BTreeSet::new();
        for o in self.places.iter().chain(&self.transitions) {
            if o.name.is_empty() || !names.insert(o.name.as_str()) {
                return Err(format!("the name {:?} is empty or given twice", o.name));
            }
            if o.node.is_empty() || o.line < 1 || !files.contains(o.file.as_str()) {
                return Err(format!(
                    "the origin of {:?} has no node, no line or a file outside the bundle",
                    o.name
                ));
            }
        }
        Ok(())
    }
}

/// A source file of a bundle: its path, as the compiler saw it, and its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub path: String,
    pub text: String,
}

/// A bundle (TRANS-002): process models compiled together, with their sources. A call activity is inlined from the
/// same bundle (TRANS-016), so the origins of a process may name several of its files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bundle {
    pub sources: Vec<Source>,
    pub processes: Vec<Process>,
}

impl Bundle {
    /// The bundle of `processes`, with an empty source file for every file that they name.
    pub fn of(processes: Vec<Process>) -> Bundle {
        let files: BTreeSet<&str> = processes
            .iter()
            .flat_map(|p| {
                std::iter::once(p.source.as_str()).chain(
                    p.places
                        .iter()
                        .chain(&p.transitions)
                        .map(|o| o.file.as_str()),
                )
            })
            .collect();
        Bundle {
            sources: files
                .into_iter()
                .map(|path| Source {
                    path: path.to_string(),
                    text: String::new(),
                })
                .collect(),
            processes,
        }
    }

    /// Checks that the bundle can be stored as it is: it has a process; its sources have distinct, non-empty paths; its
    /// processes have distinct, non-empty names; and every process is consistent. That is, its net is well formed with
    /// the inbox places in increasing order; it has one initial count and one capacity per place, every capacity at
    /// least 1 and that of a message place 1 (EXEC-010); every inbox place has a kind, and the requests of every
    /// transition answer into places of the fitting kind; message names are distinct and declare only declared
    /// variables; the description is valid (`Description::validate`) and has one spec per transition with one effect
    /// spec per effect request, each with a handler, at least one attempt, declared variables and well formed aliases
    /// (`EffectSpec::aliases_valid`, DATA-009); every place and transition has an origin with a name of its own, a
    /// node, a line and a file of the bundle; and every number fits the range of the store (`MAX_STORED`). Returns the
    /// first failure.
    pub fn validate(&self) -> Result<(), String> {
        if self.processes.is_empty() {
            return Err("the bundle has no process".to_string());
        }
        let mut files = BTreeSet::new();
        for s in &self.sources {
            if s.path.is_empty() || !files.insert(s.path.as_str()) {
                return Err(format!(
                    "the source path {:?} is empty or given twice",
                    s.path
                ));
            }
        }
        let mut names = BTreeSet::new();
        for p in &self.processes {
            if p.name.is_empty() || !names.insert(p.name.as_str()) {
                return Err(format!(
                    "the process name {:?} is empty or given twice",
                    p.name
                ));
            }
            p.validate(&files)
                .map_err(|e| format!("process {:?}: {e}", p.name))?;
        }
        Ok(())
    }
}

/// A stored process version: its id, its process name, its version of that name (from 1) and its deployment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessVersion {
    pub id: ProcessId,
    pub name: String,
    pub version: u64,
    pub deployment: DeploymentId,
}

/// A stored deployment: its id and the process versions it created, in the order of the processes of its bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deployment {
    pub id: DeploymentId,
    pub processes: Vec<ProcessVersion>,
}

/// A process version as a store hands it out: the version, the compiled process and its net, built once.
#[derive(Debug)]
pub struct Deployed {
    pub version: ProcessVersion,
    pub process: Process,
    pub net: Arc<Net>,
}

impl Deployed {
    /// The deployed process of `version`; `Corrupt` if its net is not well formed.
    pub(crate) fn new(version: ProcessVersion, process: Process) -> Result<Deployed, StoreError> {
        let net = process.net.build().map_err(|e| {
            StoreError::Corrupt(format!(
                "the net of process version {} is not well formed: {e:?}",
                version.id
            ))
        })?;
        Ok(Deployed {
            version,
            process,
            net: Arc::new(net),
        })
    }

    pub fn description(&self) -> &Description {
        &self.process.description
    }
}

/// The latest version of the process `name` among `versions`: the one with the highest version number (TRANS-002).
pub fn latest<'a>(versions: &'a [ProcessVersion], name: &str) -> Option<&'a ProcessVersion> {
    versions
        .iter()
        .filter(|v| v.name == name)
        .max_by_key(|v| v.version)
}

fn bounded(v: u64, what: &str) -> Result<(), String> {
    if v > MAX_STORED {
        Err(format!("{what} is above the range of the store"))
    } else {
        Ok(())
    }
}
