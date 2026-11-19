//! What the tests of the translation share: compiling a bundle, and running an instance of it in the model store
//! with `driver::fire_next` and answers set by the test.

#![allow(dead_code)]

use std::collections::BTreeSet;

use getriebe_compiler::{Bundle, Code, Source, compile};
use getriebe_store::deploy::Process;
use getriebe_store::driver;
use getriebe_store::{
    Accepted, Answer, Commit, Data, Effect, EntryKind, EntryState, FireArgs, Instance, InstanceId,
    Message, ModelStore, OutboxEntry, Record, Store, StoreError, Value,
};

pub fn bundle(files: &[(&str, &str)]) -> Bundle {
    let sources: Vec<Source> = files
        .iter()
        .map(|&(file, text)| Source { file, text })
        .collect();
    let bundle = compile(&sources).unwrap_or_else(|d| {
        panic!(
            "{}",
            d.iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    bundle
        .validate()
        .expect("the bundle passes the check of the store");
    bundle
}

pub fn codes(files: &[(&str, &str)]) -> Vec<Code> {
    let sources: Vec<Source> = files
        .iter()
        .map(|&(file, text)| Source { file, text })
        .collect();
    match compile(&sources) {
        Ok(_) => Vec::new(),
        Err(d) => d.iter().map(|d| d.code).collect(),
    }
}

pub fn data(values: &[(&str, Value)]) -> Data {
    values
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

/// A deployed bundle and one instance of its process `name`, created at time 0 with `start`.
pub struct Run {
    pub store: ModelStore,
    pub id: InstanceId,
    /// The handlers of the effects that were answered and `timer` for each timer, in order.
    pub log: Vec<String>,
    pub now: u64,
}

/// What a test answers to an effect.
pub enum Reply {
    Result(Data),
    Failure,
}

impl Run {
    pub fn new(files: &[(&str, &str)], name: &str, start: &[(&str, Value)]) -> Run {
        let bundle = bundle(files);
        let mut store = ModelStore::new();
        let deployment = store
            .deploy(&bundle)
            .expect("the model store deploys the bundle");
        let version = deployment
            .processes
            .iter()
            .find(|v| v.name == name)
            .expect("the process is in the bundle");
        let id = store
            .create(version.id, 0, &data(start))
            .expect("the instance is created");
        Run {
            store,
            id,
            log: Vec::new(),
            now: 0,
        }
    }

    /// Fires until no transition is enabled.
    pub fn settle(&mut self) {
        for _ in 0..1000 {
            if driver::fire_next(&mut self.store, self.id)
                .expect("the firing step succeeds")
                .is_none()
            {
                return;
            }
        }
        panic!("more than 1000 firings in a row");
    }

    pub fn open(&mut self) -> Vec<OutboxEntry> {
        self.store
            .outbox(self.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.state == EntryState::Open)
            .collect()
    }

    /// Answers the open effect `entry` with `reply`, after one lease, or after every attempt for a failure.
    pub fn answer_effect(&mut self, entry: &OutboxEntry, reply: Reply) {
        let EntryKind::Effect(effect) = &entry.kind else {
            panic!("not an effect: {entry:?}");
        };
        self.now += 10;
        self.log.push(effect.handler.clone());
        match reply {
            Reply::Result(values) => {
                self.store.lease(entry.id, 0, self.now).unwrap();
                self.store
                    .answer(
                        entry.id,
                        Answer::Result {
                            attempt: 1,
                            time: self.now,
                            values,
                        },
                    )
                    .unwrap();
            }
            Reply::Failure => {
                for a in 0..effect.attempt_limit {
                    self.store.lease(entry.id, a, self.now).unwrap();
                }
                self.store
                    .answer(
                        entry.id,
                        Answer::Failure {
                            attempt: effect.attempt_limit,
                            time: self.now,
                        },
                    )
                    .unwrap();
            }
        }
    }

    pub fn answer_timer(&mut self, entry: &OutboxEntry) {
        assert!(matches!(entry.kind, EntryKind::Timer { .. }), "{entry:?}");
        self.log.push("timer".to_string());
        self.store.answer(entry.id, Answer::Timer).unwrap();
    }

    /// Fires and answers until nothing is enabled and no entry is open: the first open effect first, with `reply`,
    /// and a timer only when no effect is open.
    pub fn run(&mut self, mut reply: impl FnMut(&Effect) -> Reply) -> Instance {
        for _ in 0..1000 {
            self.settle();
            let open = self.open();
            let effect = open.iter().find(|e| matches!(e.kind, EntryKind::Effect(_)));
            match (effect, open.first()) {
                (Some(entry), _) => {
                    let EntryKind::Effect(effect) = &entry.kind else {
                        unreachable!()
                    };
                    let r = reply(effect);
                    self.answer_effect(&entry.clone(), r);
                }
                (None, Some(timer)) => self.answer_timer(&timer.clone()),
                (None, None) => return self.check(),
            }
        }
        panic!("more than 1000 answers");
    }

    pub fn check(&mut self) -> Instance {
        driver::check(&mut self.store, self.id).expect("the stored instance passes the check")
    }
}

/// An effect handler that answers every effect with no values.
pub fn done(_: &Effect) -> Reply {
    Reply::Result(Data::new())
}

pub fn tokens(i: &Instance) -> usize {
    i.marking.token_slice().len()
}

/// The names of the places of a transition's row, or of a list of places.
pub fn named(process: &Process, places: impl IntoIterator<Item = usize>) -> BTreeSet<String> {
    places
        .into_iter()
        .map(|p| process.places[p].name.clone())
        .collect()
}

pub fn transition(process: &Process, name: &str) -> usize {
    process
        .transitions
        .iter()
        .position(|o| o.name == name)
        .unwrap_or_else(|| panic!("no transition {name}"))
}

/// What transition `name` consumes, produces and withdraws, by place name.
pub fn arcs(process: &Process, name: &str) -> [BTreeSet<String>; 3] {
    let t = &process.net.transitions[transition(process, name)];
    let row = |r: &[usize]| named(process, (0..r.len()).filter(|&p| r[p] > 0));
    [
        row(&t.pre),
        row(&t.post),
        named(process, t.withdraw.iter().copied()),
    ]
}

pub fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

pub fn transitions(process: &Process) -> Vec<&str> {
    process
        .transitions
        .iter()
        .map(|o| o.name.as_str())
        .collect()
}

pub fn places(process: &Process) -> Vec<&str> {
    process.places.iter().map(|o| o.name.as_str()).collect()
}

/// The open entry of kind effect or timer.
pub fn open(run: &mut Run, effect: bool) -> OutboxEntry {
    run.open()
        .into_iter()
        .find(|e| matches!(e.kind, EntryKind::Effect(_)) == effect)
        .unwrap_or_else(|| panic!("no open {}", if effect { "effect" } else { "timer" }))
}

pub fn state(run: &mut Run, entry: &OutboxEntry) -> EntryState {
    run.store
        .outbox(run.id)
        .unwrap()
        .into_iter()
        .find(|e| e.id == entry.id)
        .expect("the entry exists")
        .state
}

/// Fires transition `name` of the instance, with the lowest binding and the writes of its data function: the choice
/// the scheduler may make instead of the lowest enabled transition (CONC-011).
pub fn fire(run: &mut Run, name: &str) -> Commit {
    let instance = run.store.load(run.id).unwrap();
    let deployed = run.store.process(instance.process).unwrap();
    let t = deployed
        .process
        .transitions
        .iter()
        .position(|o| o.name == name)
        .unwrap();
    let binding = instance
        .marking
        .lowest_binding(&deployed.net, t)
        .unwrap_or_else(|| panic!("{name} is not enabled"));
    let description = deployed.description();
    let fire = FireArgs {
        version: instance.version,
        transition: t,
        binding,
        effects: description.effects(t).to_vec(),
        writes: description.writes(t, &instance.data).unwrap(),
    };
    run.store.fire(run.id, &fire).unwrap()
}

/// The name of the transition a commit fired: the last firing in the journal.
pub fn fired(run: &mut Run, commit: &Commit) -> String {
    let instance = run.store.load(run.id).unwrap();
    let deployed = run.store.process(instance.process).unwrap();
    let journal = run.store.journal(run.id).unwrap();
    let transition = journal
        .iter()
        .rev()
        .find_map(|r| match r {
            Record::Fire { transition, .. } => Some(*transition),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no firing before {commit:?}"));
    deployed.process.transitions[transition].name.clone()
}

/// Takes the lease of the open effect, as a worker does before it calls the handler.
pub fn lease(run: &mut Run, entry: &OutboxEntry) {
    run.now += 10;
    run.store.lease(entry.id, 0, run.now).unwrap();
}

pub fn result(run: &mut Run, entry: &OutboxEntry) -> Result<Accepted, StoreError> {
    run.store.answer(
        entry.id,
        Answer::Result {
            attempt: 1,
            time: run.now,
            values: data(&[]),
        },
    )
}

pub fn message(run: &mut Run, name: &str, id: &str) -> Result<Accepted, StoreError> {
    run.now += 10;
    run.store.message(
        run.id,
        &Message {
            name: name.to_string(),
            id: id.to_string(),
            time: run.now,
            values: data(&[]),
        },
    )
}

/// Fires with `driver::fire_next` and returns the name of the transition, or `None` if nothing is enabled.
pub fn next(run: &mut Run) -> Option<String> {
    let commit = driver::fire_next(&mut run.store, run.id).unwrap()?;
    Some(fired(run, &commit))
}

pub fn finish(run: &mut Run) -> Instance {
    run.settle();
    let i = run.check();
    assert!(i.completed, "{:?}", i.marking);
    i
}
