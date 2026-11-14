//! Differential tests: random sequences of store calls on random nets run against the model store and the SQLite
//! store; after every call both return the same result and hold the same instances, markings, journals and outbox
//! entries. A second test injects a commit or sync error into one write and checks both outcomes after a restart.

mod common;

use common::{Rng, Scratch, kind};
use statur_core::example;
use statur_core::net::{Binding, Marking, Net, Request, Transition};
use statur_store::driver;
use statur_store::fault::{self, Fault, Faulty};
use statur_store::{
    Answer, EffectSpec, EntryKind, InstanceId, ModelStore, OutboxEntry, OutboxId, Profile,
    SqliteStore, Store, StoreError, Version,
};

/// Values at and above the range of the store, which both stores must reject alike.
const MAX_STORED: u64 = i64::MAX as u64;
const ABOVE: [u64; 3] = [MAX_STORED, MAX_STORED + 1, u64::MAX];

/// A random net with up to 6 places, some of them inbox places, and up to 6 transitions with arc weights up to 2 and
/// up to 2 requests each; with the effect specs of its transitions.
fn random_net(rng: &mut Rng) -> (Net, Vec<Vec<EffectSpec>>) {
    let places = 1 + rng.index(6);
    let inbox: Vec<usize> = (0..places).filter(|_| rng.chance(35)).collect();
    let mut specs = Vec::new();
    let transitions = (0..1 + rng.index(6))
        .map(|_| {
            let mut requests = Vec::new();
            let mut effects = Vec::new();
            for _ in 0..rng.index(3) {
                if inbox.len() >= 2 && rng.chance(60) {
                    let result = inbox[rng.index(inbox.len())];
                    let others: Vec<usize> =
                        inbox.iter().copied().filter(|&p| p != result).collect();
                    let failure = others[rng.index(others.len())];
                    requests.push(Request::Effect { result, failure });
                    effects.push(EffectSpec {
                        handler: format!("h{}", rng.index(3)),
                        attempt_limit: 1 + rng.index(3) as u32,
                        lease_duration: if rng.chance(3) {
                            MAX_STORED + 1
                        } else {
                            rng.below(1000)
                        },
                    });
                } else if !inbox.is_empty() {
                    let duration = if rng.chance(5) {
                        ABOVE[rng.index(3)]
                    } else {
                        rng.below(100)
                    };
                    requests.push(Request::Timer {
                        place: inbox[rng.index(inbox.len())],
                        duration,
                    });
                }
            }
            specs.push(effects);
            Transition {
                pre: (0..places)
                    .map(|_| if rng.chance(60) { 0 } else { 1 + rng.index(2) })
                    .collect(),
                post: (0..places)
                    .map(|p| if inbox.contains(&p) { 0 } else { rng.index(3) })
                    .collect(),
                requests,
            }
        })
        .collect();
    (Net::new(places, inbox, transitions).unwrap(), specs)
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
    Create {
        counts: Vec<usize>,
        start: u64,
    },
    Load(InstanceId),
    Journal(InstanceId),
    Fire {
        id: InstanceId,
        version: Version,
        t: usize,
        binding: Binding,
        effects: Vec<EffectSpec>,
    },
    Lease {
        entry: OutboxId,
        attempt: u32,
        expiry: u64,
    },
    Answer {
        entry: OutboxId,
        answer: Answer,
    },
    Outbox(InstanceId),
    Scan,
}

impl Call {
    fn is_write(&self) -> bool {
        matches!(
            self,
            Call::Create { .. } | Call::Fire { .. } | Call::Lease { .. } | Call::Answer { .. }
        )
    }
}

/// Runs `call` against `store`; the success value as text.
fn apply<S: Store + ?Sized>(call: &Call, net: &Net, store: &mut S) -> Result<String, StoreError> {
    fn text<T: std::fmt::Debug>(r: Result<T, StoreError>) -> Result<String, StoreError> {
        r.map(|v| format!("{v:?}"))
    }
    match call {
        Call::Create { counts, start } => text(store.create(net, counts, *start)),
        Call::Load(id) => text(store.load(net, *id)),
        Call::Journal(id) => text(store.journal(*id)),
        Call::Fire {
            id,
            version,
            t,
            binding,
            effects,
        } => text(store.fire(net, *id, *version, *t, binding.clone(), effects)),
        Call::Lease {
            entry,
            attempt,
            expiry,
        } => text(store.lease(*entry, *attempt, *expiry)),
        Call::Answer { entry, answer } => text(store.answer(net, *entry, *answer)),
        Call::Outbox(id) => text(store.outbox(*id)),
        Call::Scan => text(store.open_entries()),
    }
}

/// The comparable outcome of a call.
fn outcome(r: &Result<String, StoreError>) -> String {
    match r {
        Ok(v) => format!("Ok({v})"),
        Err(e) => format!("Err({})", kind(e)),
    }
}

/// An instance id: mostly an existing one, sometimes one that does not exist.
fn some_instance(rng: &mut Rng, ids: &[InstanceId]) -> InstanceId {
    if ids.is_empty() || rng.chance(5) {
        ids.len() as u64 + 1 + rng.below(3)
    } else {
        ids[rng.index(ids.len())]
    }
}

/// An outbox entry: mostly an existing one, open ones preferred; `None` stands for one that does not exist.
fn some_entry(rng: &mut Rng, model: &mut ModelStore, ids: &[InstanceId]) -> Option<OutboxEntry> {
    let open = model.open_entries().unwrap();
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
    } else {
        rng.below(1_000_000)
    }
}

/// A random call, chosen with the help of the model store's state.
fn random_call(
    rng: &mut Rng,
    net: &Net,
    specs: &[Vec<EffectSpec>],
    model: &mut ModelStore,
) -> Call {
    let ids = model.instances().unwrap();
    let roll = rng.index(100);
    if ids.is_empty() || roll < 8 {
        let mut counts: Vec<usize> = (0..net.places()).map(|_| rng.index(4)).collect();
        if rng.chance(10) {
            counts.push(1);
        }
        let start = if rng.chance(5) {
            ABOVE[rng.index(3)]
        } else {
            rng.below(1_000_000)
        };
        return Call::Create { counts, start };
    }
    if roll < 48 {
        return random_fire(rng, net, specs, model, &ids);
    }
    if roll < 90 {
        let missing = OutboxId {
            instance: some_instance(rng, &ids),
            position: rng.below(5),
            index: rng.index(3),
        };
        let entry = some_entry(rng, model, &ids);
        let id = entry.as_ref().map_or(missing, |e| e.id);
        let current = match entry.as_ref().map(|e| &e.kind) {
            Some(EntryKind::Effect(e)) => e.attempt,
            _ => rng.below(3) as u32,
        };
        if roll < 68 {
            return Call::Lease {
                entry: id,
                attempt: near(rng, current),
                expiry: some_time(rng),
            };
        }
        let is_effect = matches!(entry.map(|e| e.kind), Some(EntryKind::Effect(_)));
        let answer = match (is_effect, rng.index(10)) {
            (_, 0) => Answer::Timer,
            (true, 1..=3) | (false, 1) => Answer::Failure {
                attempt: near(rng, current),
                time: some_time(rng),
            },
            (true, _) | (false, 2) => Answer::Result {
                attempt: near(rng, current),
                time: some_time(rng),
            },
            (false, _) => Answer::Timer,
        };
        return Call::Answer { entry: id, answer };
    }
    let id = some_instance(rng, &ids);
    match rng.index(4) {
        0 => Call::Load(id),
        1 => Call::Journal(id),
        2 => Call::Outbox(id),
        _ => Call::Scan,
    }
}

/// A random firing: mostly valid, sometimes with a stale version, an unknown transition, a spoiled binding or wrong
/// effect specs.
fn random_fire(
    rng: &mut Rng,
    net: &Net,
    specs: &[Vec<EffectSpec>],
    model: &mut ModelStore,
    ids: &[InstanceId],
) -> Call {
    let id = some_instance(rng, ids);
    let Ok(instance) = model.load(net, id) else {
        return Call::Load(id);
    };
    let m = &instance.marking;
    let enabled: Vec<usize> = (0..net.transition_count())
        .filter(|&t| m.is_enabled(net, t))
        .collect();
    let mut version = instance.version;
    let empty = || Binding {
        consumed: vec![vec![]; net.places()],
    };
    let (t, binding) = match rng.index(10) {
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
                let t = ts[rng.index(ts.len())];
                (t, random_binding(rng, net, m, t).unwrap())
            }
        },
    };
    let mut effects = driver::specs(specs, t).to_vec();
    if rng.chance(5) {
        match rng.index(3) {
            0 => {
                effects.pop();
            }
            1 => effects.push(EffectSpec {
                handler: "extra".to_string(),
                attempt_limit: 1,
                lease_duration: 1,
            }),
            _ => {
                if let Some(e) = effects.first_mut() {
                    e.attempt_limit = 0;
                }
            }
        }
    }
    Call::Fire {
        id,
        version,
        t,
        binding,
        effects,
    }
}

/// Asserts that both stores hold the same instances and outbox entries, and that every instance passes the
/// consistency check.
fn assert_same_state(net: &Net, model: &mut ModelStore, sqlite: &mut SqliteStore, context: &str) {
    let ids = model.instances().unwrap();
    assert_eq!(sqlite.instances().unwrap(), ids, "{context}: instances");
    for id in ids {
        assert_eq!(
            sqlite.load(net, id).unwrap(),
            model.load(net, id).unwrap(),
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
        // FIRE-004, FIRE-007, FIRE-009, STORE-010
        driver::check(sqlite, net, id).unwrap();
    }
    // FIRE-006: the outbox scan finds the open entries.
    assert_eq!(
        sqlite.open_entries().unwrap(),
        model.open_entries().unwrap(),
        "{context}: open entries"
    );
}

/// What a run committed, per kind of write.
#[derive(Default)]
struct Counts {
    calls: usize,
    fired: usize,
    leased: usize,
    answered: usize,
}

impl Counts {
    fn add(&mut self, call: &Call, ok: bool) {
        self.calls += 1;
        if ok {
            match call {
                Call::Fire { .. } => self.fired += 1,
                Call::Lease { .. } => self.leased += 1,
                Call::Answer { .. } => self.answered += 1,
                _ => {}
            }
        }
    }
}

/// The net of run `n`: the example net first, then random nets. The example net has no requests.
fn net_of_run(rng: &mut Rng, n: usize) -> (Net, Vec<Vec<EffectSpec>>) {
    if n == 0 {
        (example::net(), Vec::new())
    } else {
        random_net(rng)
    }
}

fn differential(test: &str, profile: Profile, nets: usize, calls: usize, min_percent: usize) {
    let mut rng = Rng::from_env(test);
    let mut counts = Counts::default();
    for n in 0..nets {
        let (net, specs) = net_of_run(&mut rng, n);
        let scratch = Scratch::new(test);
        let mut model = ModelStore::new();
        let mut sqlite = SqliteStore::open(&scratch.db(), profile).unwrap();
        for c in 0..calls {
            // Durability across a close: reopening the store keeps every committed call. STORE-002
            if rng.chance(5) {
                drop(sqlite);
                sqlite = SqliteStore::open(&scratch.db(), profile).unwrap();
            }
            let call = random_call(&mut rng, &net, &specs, &mut model);
            let expected = outcome(&apply(&call, &net, &mut model));
            let actual = outcome(&apply(&call, &net, &mut sqlite));
            let context = format!("net {n} call {c} ({call:?})");
            assert_eq!(actual, expected, "{context}");
            counts.add(&call, expected.starts_with("Ok"));
            assert_same_state(&net, &mut model, &mut sqlite, &context);
        }
    }
    // The calls are not only failures: a share of them commits a firing, and some commit leases and answers. Short
    // runs on few random nets may fall below any share, so they pass 0.
    eprintln!(
        "{test}: of {} calls {} fired, {} leased, {} answered",
        counts.calls, counts.fired, counts.leased, counts.answered
    );
    assert!(
        counts.fired * 100 >= counts.calls * min_percent,
        "only {} firings committed",
        counts.fired
    );
    if min_percent > 0 {
        assert!(
            counts.leased > 0 && counts.answered > 0,
            "no lease or answer committed"
        );
    }
}

// FIRE-001, FIRE-002, FIRE-004, FIRE-007, FIRE-009, STORE-001, STORE-003, STORE-009, STORE-010, NET-003: on random
// nets with effects and timers the SQLite store behaves exactly like the model store: firings with their outbox
// entries, leases, answers and the outbox scan, including failed writes (stale versions and attempts, closed entries,
// wrong kinds, unknown instances and entries, values out of range), which change nothing.
#[test]
fn sqlite_store_agrees_with_the_model_store() {
    differential(
        "sqlite_store_agrees_with_the_model_store",
        Profile::Dev,
        40,
        80,
        8,
    );
}

// The same with the durable profile, shorter because every commit syncs.
#[test]
fn sqlite_store_agrees_with_the_model_store_durably() {
    differential(
        "sqlite_store_agrees_with_the_model_store_durably",
        Profile::Durable,
        2,
        25,
        0,
    );
}

// A longer run, outside the gates.
#[test]
#[ignore = "slow: long differential run"]
fn sqlite_store_agrees_with_the_model_store_long() {
    differential(
        "sqlite_store_agrees_with_the_model_store_long",
        Profile::Dev,
        300,
        200,
        8,
    );
}

/// `runs` runs, each with one injected fault in one of its first 40 writes.
fn faults(test: &str, runs: usize) {
    let mut rng = Rng::from_env(test);
    let mut seen = [[0usize; 2]; 2];
    for n in 0..runs {
        let (net, specs) = net_of_run(&mut rng, n);
        let scratch = Scratch::new(test);
        let error = [fault::Error::Commit, fault::Error::Sync][rng.index(2)];
        let durable = rng.chance(50);
        let fault = Fault {
            write: 1 + rng.below(40),
            error,
            outcome: if durable {
                fault::Outcome::Durable
            } else {
                fault::Outcome::Lost
            },
        };
        let mut model = ModelStore::new();
        let mut store = Faulty::new(
            SqliteStore::open(&scratch.db(), Profile::Dev).unwrap(),
            Some(fault),
        );
        let context = format!("run {n} ({fault:?})");
        while !store.stopped() {
            let call = random_call(&mut rng, &net, &specs, &mut model);
            let actual = apply(&call, &net, &mut store);
            if store.stopped() {
                assert!(call.is_write(), "{context}: a read failed");
                assert!(
                    matches!(actual, Err(StoreError::Commit(_))),
                    "{context}: {actual:?}"
                );
                // The durable outcome took effect in the inner store; the model takes the same call.
                if durable {
                    let _ = apply(&call, &net, &mut model);
                }
            } else {
                let expected = apply(&call, &net, &mut model);
                assert_eq!(outcome(&actual), outcome(&expected), "{context}: {call:?}");
            }
        }
        // STORE-005: after the error the store accepts no further calls, reads included.
        for _ in 0..5 {
            let call = random_call(&mut rng, &net, &specs, &mut model);
            assert!(
                matches!(apply(&call, &net, &mut store), Err(StoreError::Stopped)),
                "{context}: {call:?} after the fault"
            );
        }
        // The restart sees the write exactly if its outcome was durable. STORE-001, STORE-002
        drop(store.into_inner());
        let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        assert_same_state(&net, &mut model, &mut sqlite, &context);
        seen[error as usize][usize::from(durable)] += 1;
    }
    eprintln!("{test}: faults by error (commit, sync) and outcome (lost, durable): {seen:?}");
}

// STORE-005, STORE-001, STORE-002: a commit or sync error in any write stops the store, and after a restart the store
// holds the state with the write if its outcome was durable and without it if it was lost.
#[test]
fn a_failed_commit_stops_the_store_and_either_outcome_recovers() {
    faults(
        "a_failed_commit_stops_the_store_and_either_outcome_recovers",
        40,
    );
}
