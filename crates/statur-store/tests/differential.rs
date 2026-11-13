//! Differential tests: random sequences of store calls on random nets run against the model store and the SQLite
//! store; after every call both return the same result and hold the same instances, markings and journals.

mod common;

use common::{Rng, Scratch, kind};
use statur_core::example;
use statur_core::net::{Binding, Marking, Net, Transition};
use statur_store::driver;
use statur_store::{Commit, InstanceId, ModelStore, Profile, SqliteStore, Store, StoreError};

/// A random net: up to 5 places and 6 transitions, arc weights up to 2.
fn random_net(rng: &mut Rng) -> Net {
    let places = 1 + rng.index(5);
    let transitions = (0..1 + rng.index(6))
        .map(|_| Transition {
            pre: (0..places)
                .map(|_| if rng.chance(60) { 0 } else { 1 + rng.index(2) })
                .collect(),
            post: (0..places).map(|_| rng.index(3)).collect(),
            requests: Vec::new(),
        })
        .collect();
    Net::new(places, Vec::new(), transitions).unwrap()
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

/// The comparable outcome of a call.
fn outcome<T: std::fmt::Debug>(r: &Result<T, StoreError>) -> String {
    match r {
        Ok(v) => format!("Ok({v:?})"),
        Err(e) => format!("Err({})", kind(e)),
    }
}

/// Asserts that both stores hold the same instances, and that every instance passes the consistency check.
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
        // FIRE-004
        driver::check(sqlite, net, id).unwrap();
    }
}

/// One random call against both stores.
fn random_call(
    rng: &mut Rng,
    net: &Net,
    model: &mut ModelStore,
    sqlite: &mut SqliteStore,
) -> (String, String, String) {
    let ids = model.instances().unwrap();
    if ids.is_empty() || rng.chance(10) {
        let mut counts: Vec<usize> = (0..net.places()).map(|_| rng.index(4)).collect();
        if rng.chance(10) {
            counts.push(1);
        }
        // Now and then a start time at or above the range of the store, which both stores must reject alike.
        let max_stored = i64::MAX as u64;
        let start = if rng.chance(5) {
            [max_stored, max_stored + 1, u64::MAX][rng.index(3)]
        } else {
            rng.below(1_000_000)
        };
        let what = format!("create {counts:?} at {start}");
        return (
            what,
            outcome(&model.create(net, &counts, start)),
            outcome(&sqlite.create(net, &counts, start)),
        );
    }
    let id: InstanceId = if rng.chance(3) {
        ids.len() as u64 + 1 + rng.below(3)
    } else {
        ids[rng.index(ids.len())]
    };
    let Ok(instance) = model.load(net, id) else {
        let what = format!("load {id}");
        return (
            what,
            outcome(&model.load(net, id)),
            outcome(&sqlite.load(net, id)),
        );
    };
    let m = &instance.marking;
    let enabled: Vec<usize> = (0..net.transition_count())
        .filter(|&t| m.is_enabled(net, t))
        .collect();
    let mut version = instance.version;
    let (t, binding) = match rng.index(10) {
        // A stale version. STORE-003
        0 => {
            version = if version > 0 && rng.chance(50) {
                version - 1
            } else {
                version + 1 + rng.below(2)
            };
            let t = rng.index(net.transition_count());
            (
                t,
                m.lowest_binding(net, t)
                    .unwrap_or(Binding { consumed: vec![] }),
            )
        }
        // A transition that does not exist.
        1 => (
            net.transition_count() + rng.index(2),
            Binding {
                consumed: vec![vec![]; net.places()],
            },
        ),
        // A spoiled binding. NET-003
        2 | 3 => {
            let t = rng.index(net.transition_count());
            let b = random_binding(rng, net, m, t).unwrap_or_else(|| Binding {
                consumed: vec![vec![]; net.places()],
            });
            (t, spoil(rng, b, m.next_id()))
        }
        // A valid firing, if any transition is enabled.
        _ => match enabled.as_slice() {
            [] => {
                let t = rng.index(net.transition_count());
                (
                    t,
                    Binding {
                        consumed: vec![vec![]; net.places()],
                    },
                )
            }
            ts => {
                let t = ts[rng.index(ts.len())];
                (t, random_binding(rng, net, m, t).unwrap())
            }
        },
    };
    let what = format!("fire {id} v{version} t{t} {:?}", binding.consumed);
    let r_model: Result<Commit, _> = model.fire(net, id, version, t, binding.clone());
    let r_sqlite = sqlite.fire(net, id, version, t, binding);
    (what, outcome(&r_model), outcome(&r_sqlite))
}

fn differential(test: &str, profile: Profile, nets: usize, calls: usize, min_percent: usize) {
    let mut rng = Rng::from_env(test);
    let mut commits = 0;
    for n in 0..nets {
        let net = if n == 0 {
            example::net()
        } else {
            random_net(&mut rng)
        };
        let scratch = Scratch::new(test);
        let mut model = ModelStore::new();
        let mut sqlite = SqliteStore::open(&scratch.db(), profile).unwrap();
        for c in 0..calls {
            // Durability across a close: reopening the store keeps every committed call. STORE-002
            if rng.chance(5) {
                drop(sqlite);
                sqlite = SqliteStore::open(&scratch.db(), profile).unwrap();
            }
            let (what, expected, actual) = random_call(&mut rng, &net, &mut model, &mut sqlite);
            let context = format!("net {n} call {c} ({what})");
            assert_eq!(actual, expected, "{context}");
            if expected.starts_with("Ok(Commit") {
                commits += 1;
            }
            assert_same_state(&net, &mut model, &mut sqlite, &context);
        }
    }
    // The calls are not only failures: a share of them commits a firing. Short runs on few random nets may fall
    // below any share, so they pass 0.
    eprintln!(
        "{test}: {commits} of {} calls committed a firing",
        nets * calls
    );
    assert!(
        commits * 100 >= nets * calls * min_percent,
        "only {commits} firings committed"
    );
}

// FIRE-001, STORE-001, STORE-003, NET-003: on random nets the SQLite store behaves exactly like the model
// store, including failed firings, stale versions and unknown instances, which change nothing.
#[test]
fn sqlite_store_agrees_with_the_model_store() {
    differential(
        "sqlite_store_agrees_with_the_model_store",
        Profile::Dev,
        25,
        80,
        10,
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
        10,
    );
}
