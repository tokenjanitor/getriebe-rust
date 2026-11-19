//! Hand-built processes for the tests of the model check: a small builder for nets and their descriptions.

#![allow(dead_code)]

use getriebe_check::Process;
use getriebe_core::net::{Net, Request, Transition};
use getriebe_store::deploy::InboxKind;
use getriebe_store::driver::{Description, TransitionSpec};
use getriebe_store::expr::{Assignment, Expr};
use getriebe_store::{DataSchema, EffectSpec, Variable};
use std::collections::BTreeSet;

pub struct Model {
    places: Vec<String>,
    inbox: Vec<usize>,
    initial: Vec<usize>,
    names: Vec<String>,
    pre: Vec<Vec<usize>>,
    post: Vec<Vec<usize>>,
    requests: Vec<Vec<Request>>,
    withdraw: Vec<Vec<usize>>,
    specs: Vec<TransitionSpec>,
    variables: Vec<(String, Variable)>,
    messages: Vec<(usize, String, BTreeSet<String>)>,
    capacities: Vec<(usize, usize)>,
}

impl Model {
    pub fn new() -> Model {
        Model {
            places: Vec::new(),
            inbox: Vec::new(),
            initial: Vec::new(),
            names: Vec::new(),
            pre: Vec::new(),
            post: Vec::new(),
            requests: Vec::new(),
            withdraw: Vec::new(),
            specs: Vec::new(),
            variables: Vec::new(),
            messages: Vec::new(),
            capacities: Vec::new(),
        }
    }

    /// A place with `tokens` tokens in the initial marking.
    pub fn place(&mut self, name: &str, tokens: usize) -> usize {
        self.places.push(name.to_string());
        self.initial.push(tokens);
        self.places.len() - 1
    }

    /// Gives place `p` the capacity `capacity` (EXEC-010); every other place has 1.
    pub fn capacity(&mut self, p: usize, capacity: usize) {
        self.capacities.push((p, capacity));
    }

    /// An inbox place (NET-006).
    pub fn inbox(&mut self, name: &str) -> usize {
        let p = self.place(name, 0);
        self.inbox.push(p);
        p
    }

    /// A message place for the message `message`, which may write the variables `writes` (DATA-007).
    pub fn message_place(&mut self, name: &str, message: &str, writes: &[&str]) -> usize {
        let p = self.inbox(name);
        self.messages.push((
            p,
            message.to_string(),
            writes.iter().map(|n| n.to_string()).collect(),
        ));
        p
    }

    /// A transition that takes one token from every place of `pre` and puts one into every place of `post`; a place
    /// listed twice counts twice.
    pub fn transition(&mut self, name: &str, pre: &[usize], post: &[usize]) -> usize {
        self.names.push(name.to_string());
        self.pre.push(pre.to_vec());
        self.post.push(post.to_vec());
        self.requests.push(Vec::new());
        self.withdraw.push(Vec::new());
        self.specs.push(TransitionSpec::default());
        self.names.len() - 1
    }

    pub fn guard(&mut self, t: usize, guard: Expr) {
        self.specs[t].guard = Some(guard);
    }

    pub fn data(&mut self, t: usize, assignments: Vec<Assignment>) {
        self.specs[t].data = assignments;
    }

    /// An effect request of `t` with its result variables.
    pub fn effect(&mut self, t: usize, result: usize, failure: usize, results: &[&str]) {
        self.requests[t].push(Request::Effect { result, failure });
        self.specs[t].effects.push(EffectSpec {
            handler: "work".to_string(),
            attempt_limit: 1,
            lease_duration: 1_000,
            inputs: Default::default(),
            results: getriebe_store::own_names(results.iter().copied()),
        });
    }

    pub fn timer(&mut self, t: usize, place: usize, duration: u64) {
        self.requests[t].push(Request::Timer { place, duration });
    }

    pub fn withdraw(&mut self, t: usize, place: usize) {
        self.withdraw[t].push(place);
    }

    pub fn variable(&mut self, name: &str, variable: Variable) {
        self.variables.push((name.to_string(), variable));
    }

    pub fn build(self) -> Process {
        let n = self.places.len();
        let weights = |places: &[usize]| {
            let mut w = vec![0; n];
            for &p in places {
                w[p] += 1;
            }
            w
        };
        let transitions = (0..self.names.len())
            .map(|t| Transition {
                pre: weights(&self.pre[t]),
                post: weights(&self.post[t]),
                requests: self.requests[t].clone(),
                withdraw: self.withdraw[t].clone(),
            })
            .collect();
        let description = Description {
            schema: DataSchema::new(self.variables),
            transitions: self.specs,
        };
        let net = Net::new(n, self.inbox, transitions).expect("a well formed net");
        let mut process = Process::from_net("test", &net, &self.initial, description);
        for (place, capacity) in self.capacities {
            process.capacities[place] = capacity;
        }
        for (place, name, writes) in self.messages {
            process
                .inbox
                .insert(place, InboxKind::Message { name, writes });
        }
        for (origin, name) in process.places.iter_mut().zip(&self.places) {
            origin.name = name.clone();
            origin.node = name.clone();
        }
        for (origin, name) in process.transitions.iter_mut().zip(&self.names) {
            origin.name = name.clone();
            origin.node = name.clone();
        }
        process
    }
}
