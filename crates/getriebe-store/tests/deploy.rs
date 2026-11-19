//! Deployments (STORE-013, TRANS-001, TRANS-002): a bundle is stored as a whole and reads back as it was deployed,
//! every process gets a new version of its name, instances run on the net and the description of their version, start
//! with checked start data, and the consistency check uses the stored description. The description keeps the capacity
//! of every place (EXEC-010) and the alias of every variable of an effect request (DATA-009). Each test runs against
//! both stores.

mod common;

use common::{Scratch, data, names};
use getriebe_core::net::{Net, Request, Transition};
use getriebe_store::deploy::latest;
use getriebe_store::driver::{self, Description, TransitionSpec};
use getriebe_store::expr::{self, Assignment};
use getriebe_store::{
    Bundle, Data, DataError, DataSchema, EffectSpec, InboxKind, Limits, ModelStore, Origin,
    Process, ProcessVersion, Profile, Source, SqliteStore, Store, StoreError, Type, Value,
    Variable,
};

/// Runs `test` on the model store and on a SQLite store.
fn both(name: &str, test: impl Fn(&mut dyn Store)) {
    test(&mut ModelStore::new());
    let scratch = Scratch::new(name);
    test(&mut SqliteStore::open(&scratch.db(), Profile::Dev).unwrap());
}

const START: usize = 0;
const BUSY: usize = 1;
const DONE: usize = 2;
const RESULT: usize = 3;
const FAILURE: usize = 4;
const TIMER: usize = 5;
const REMINDER: usize = 6;

/// The net of the process `order` in `version` 1 or 2: `request` takes the start token, requests the effect `check`
/// and a timer, and withdraws the reminder place; `ok` takes the result, `late` the timer token, `remind` a message.
/// Version 2 has one more transition, `close`, which ends the instance from `DONE`; its `ok` writes another value.
fn order_net(version: u64) -> Net {
    let row = |pairs: &[usize]| {
        let mut v = vec![0; 7];
        for &p in pairs {
            v[p] += 1;
        }
        v
    };
    let t = |pre: &[usize], post: &[usize], requests, withdraw| Transition {
        pre: row(pre),
        post: row(post),
        requests,
        withdraw,
    };
    let mut transitions = vec![
        t(
            &[START],
            &[BUSY],
            vec![
                Request::Effect {
                    result: RESULT,
                    failure: FAILURE,
                },
                Request::Timer {
                    place: TIMER,
                    duration: 60_000,
                },
            ],
            vec![REMINDER],
        ),
        t(&[BUSY, RESULT], &[DONE], vec![], vec![]),
        t(&[TIMER], &[], vec![], vec![]),
        t(&[REMINDER], &[], vec![], vec![]),
        t(&[BUSY, FAILURE], &[DONE], vec![], vec![]),
    ];
    if version == 2 {
        transitions.push(t(&[DONE], &[], vec![], vec![]));
    }
    Net::new(7, vec![RESULT, FAILURE, TIMER, REMINDER], transitions).unwrap()
}

/// The schema of `order`: an amount with a range, a state from a set of values, a flag and a note.
fn order_schema() -> DataSchema {
    DataSchema {
        variables: [
            ("amount".to_string(), Variable::range(0, 1000).control()),
            (
                "state".to_string(),
                Variable::values(["new", "checked", "closed"]),
            ),
            ("approved".to_string(), Variable::new(Type::Bool).control()),
            ("note".to_string(), Variable::new(Type::Text)),
        ]
        .into_iter()
        .collect(),
        limits: Limits {
            value: 64,
            instance: 256,
        },
    }
}

/// The process `order` in `version` 1 or 2, compiled from the file `order.getriebe`, with the timer withdrawn by nothing,
/// a message place `reminder` and origins from two files.
fn order(version: u64) -> Process {
    let net = order_net(version);
    let mut transitions = vec![
        // `request` needs an amount below 500 and marks the order new; its effect sees the amount as `sum`, the note
        // under its own name, and answers `approved` as `ok` (DATA-009).
        TransitionSpec {
            effects: vec![EffectSpec {
                handler: "check".to_string(),
                attempt_limit: 3,
                lease_duration: 60_000,
                inputs: aliases(&[("amount", "sum"), ("note", "note")]),
                results: aliases(&[("approved", "ok")]),
            }],
            guard: Some(expr::lt(expr::var("amount"), expr::int(500))),
            data: vec![
                Assignment::set("state", expr::text("new")),
                Assignment::unset("note"),
            ],
        },
        TransitionSpec {
            guard: Some(expr::eq(expr::var("approved"), expr::boolean(true))),
            data: vec![Assignment::set(
                "state",
                expr::text(if version == 1 { "checked" } else { "closed" }),
            )],
            ..TransitionSpec::default()
        },
        TransitionSpec::default(),
        TransitionSpec {
            data: vec![Assignment::copy("note", "note")],
            ..TransitionSpec::default()
        },
        TransitionSpec::default(),
    ];
    if version == 2 {
        transitions.push(TransitionSpec::default());
    }
    let description = Description {
        schema: order_schema(),
        transitions,
    };
    let mut counts = vec![0; 7];
    counts[START] = 1;
    let mut process = Process::from_net("order", &net, &counts, description);
    process.source = "order.getriebe".to_string();
    // EXEC-010: a place with a capacity above 1, as a counter of a join has.
    process.capacities[DONE] = 3;
    process.inbox.insert(
        REMINDER,
        InboxKind::Message {
            name: "reminder".to_string(),
            writes: names(&["note"]),
        },
    );
    let place_nodes = [
        "start", "request", "ok", "request", "request", "late", "remind",
    ];
    for (p, o) in process.places.iter_mut().enumerate() {
        *o = Origin {
            name: format!("{}.{p}", place_nodes[p]),
            node: place_nodes[p].to_string(),
            file: "order.getriebe".to_string(),
            line: 2 + p as u32,
        };
    }
    for (t, o) in process.transitions.iter_mut().enumerate() {
        *o = Origin {
            name: format!("t{t}.fire"),
            node: format!("node{t}"),
            file: if t == 0 {
                "lib.getriebe"
            } else {
                "order.getriebe"
            }
            .to_string(),
            line: 20 + t as u32,
        };
    }
    process
}

/// A small process `audit` without effects, whose single transition ends the instance.
fn audit() -> Process {
    let net = Net::new(
        1,
        vec![],
        vec![Transition {
            pre: vec![1],
            post: vec![0],
            requests: vec![],
            withdraw: vec![],
        }],
    )
    .unwrap();
    Process::from_net("audit", &net, &[1], Description::default())
}

/// The bundle of `order` in `version` with `audit`, and their sources.
fn bundle(version: u64) -> Bundle {
    Bundle {
        sources: vec![
            Source {
                path: "order.getriebe".to_string(),
                text: format!("process order {version}\n  \"quoted\" ä\n"),
            },
            Source {
                path: "lib.getriebe".to_string(),
                text: String::new(),
            },
            Source {
                path: "audit.getriebe".to_string(),
                text: "process audit".to_string(),
            },
        ],
        processes: vec![order(version), audit()],
    }
}

/// The sources of `bundle` in path order, as a store returns them.
fn sorted_sources(bundle: &Bundle) -> Vec<Source> {
    let mut sources = bundle.sources.clone();
    sources.sort_by(|a, b| a.path.cmp(&b.path));
    sources
}

// TRANS-001, TRANS-002, STORE-013, EXEC-001: a deployment stores every process of its bundle as a new version, and a
// stored version reads back as it was deployed: the net, the initial counts, the description with its guards, data
// functions, effect specs and schema, the kinds of the inbox places, the origins of every place and transition, and
// the sources. Both stores agree, the SQLite store also after a reopen and through a reader; later deployments add
// versions and leave the stored ones as they are.
#[test]
fn a_deployment_reads_back_as_it_was_deployed() {
    let expected = |id, name: &str, version, deployment| ProcessVersion {
        id,
        name: name.to_string(),
        version,
        deployment,
    };
    let deployments = [bundle(1), Bundle::of(vec![order(2)]), bundle(1)];
    let versions = vec![
        expected(1, "order", 1, 1),
        expected(2, "audit", 1, 1),
        expected(3, "order", 2, 2),
        expected(4, "order", 3, 3),
        expected(5, "audit", 2, 3),
    ];
    let processes = [order(1), audit(), order(2), order(1), audit()];
    let check = |store: &mut dyn Store| {
        assert_eq!(store.processes().unwrap(), versions);
        for (i, process) in processes.iter().enumerate() {
            let deployed = store.process(i as u64 + 1).unwrap();
            assert_eq!(&deployed.process, process, "process version {}", i + 1);
            assert_eq!(deployed.version, versions[i]);
            assert_eq!(
                deployed.net.transition_count(),
                process.net.transitions.len()
            );
        }
        for (k, b) in deployments.iter().enumerate() {
            assert_eq!(store.sources(k as u64 + 1).unwrap(), sorted_sources(b));
        }
        assert!(matches!(store.process(6), Err(StoreError::NoProcess(6))));
        assert!(matches!(store.process(0), Err(StoreError::NoProcess(0))));
        assert!(matches!(store.sources(4), Err(StoreError::NoDeployment(4))));
        assert!(matches!(store.sources(0), Err(StoreError::NoDeployment(0))));
    };
    let deploy_all = |store: &mut dyn Store| {
        let mut created = Vec::new();
        for (k, b) in deployments.iter().enumerate() {
            let d = store.deploy(b).unwrap();
            assert_eq!(d.id, k as u64 + 1);
            created.extend(d.processes);
        }
        assert_eq!(created, versions);
    };
    both("reads_back", |store| {
        assert!(store.processes().unwrap().is_empty());
        deploy_all(store);
        check(store);
        let versions = store.processes().unwrap();
        assert_eq!(latest(&versions, "order").unwrap().id, 4);
        assert_eq!(latest(&versions, "audit").unwrap().id, 5);
        assert_eq!(latest(&versions, "other"), None);
    });
    // The SQLite store after a reopen, without a cache, and through a reader.
    let scratch = Scratch::new("reads_back_reopened");
    deploy_all(&mut SqliteStore::open(&scratch.db(), Profile::Durable).unwrap());
    let mut store = SqliteStore::open(&scratch.db(), Profile::Durable).unwrap();
    check(&mut store);
    let mut reader = store.reader().unwrap();
    assert_eq!(reader.processes().unwrap(), versions);
    for (i, process) in processes.iter().enumerate() {
        assert_eq!(&reader.process(i as u64 + 1).unwrap().process, process);
    }
    assert_eq!(reader.sources(1).unwrap(), sorted_sources(&deployments[0]));
}

// STORE-013: a bundle that `Bundle::validate` rejects is refused with the reason, in both stores alike, and nothing of
// it is stored: the next deployment still gets the first ids.
#[test]
fn a_bundle_that_does_not_validate_stores_nothing() {
    let broken: Vec<(&str, Bundle)> = {
        let mut cases = Vec::new();
        let mut add = |what, f: &dyn Fn(&mut Bundle)| {
            let mut b = bundle(1);
            f(&mut b);
            cases.push((what, b));
        };
        add("no process", &|b| b.processes.clear());
        add("two processes of one name", &|b| {
            b.processes[1].name = "order".to_string()
        });
        add("a source twice", &|b| {
            b.sources[1].path = "order.getriebe".to_string()
        });
        add("a missing source", &|b| {
            b.sources.remove(1);
        });
        add("counts", &|b| {
            b.processes[0].counts.pop();
        });
        add("an inbox kind of another place", &|b| {
            b.processes[0].inbox.insert(RESULT, InboxKind::Timer);
        });
        add("a missing inbox kind", &|b| {
            b.processes[0].inbox.remove(&TIMER);
        });
        add("a message of an undeclared variable", &|b| {
            b.processes[0].inbox.insert(
                REMINDER,
                InboxKind::Message {
                    name: "reminder".to_string(),
                    writes: names(&["nothing"]),
                },
            );
        });
        add("an ill-typed guard", &|b| {
            b.processes[0].description.transitions[1].guard = Some(expr::var("amount"));
        });
        add("an effect spec too many", &|b| {
            let spec = b.processes[0].description.transitions[0].effects[0].clone();
            b.processes[0].description.transitions[2].effects.push(spec);
        });
        add("a spec too few", &|b| {
            b.processes[0].description.transitions.pop();
        });
        add("no attempt", &|b| {
            b.processes[0].description.transitions[0].effects[0].attempt_limit = 0;
        });
        add("a lease above the range", &|b| {
            b.processes[0].description.transitions[0].effects[0].lease_duration = u64::MAX;
        });
        add("a name twice", &|b| {
            b.processes[0].places[1].name = b.processes[0].places[0].name.clone()
        });
        add("a missing origin", &|b| {
            b.processes[0].transitions.pop();
        });
        add("line 0", &|b| b.processes[0].places[0].line = 0);
        add("a malformed net", &|b| {
            b.processes[1].net.transitions[0].pre.push(1)
        });
        add("unsorted inbox places", &|b| {
            b.processes[0].net.inbox.reverse()
        });
        // EXEC-010
        add("capacities", &|b| {
            b.processes[0].capacities.pop();
        });
        add("capacity 0", &|b| b.processes[0].capacities[BUSY] = 0);
        add("a message place with capacity 2", &|b| {
            b.processes[0].capacities[REMINDER] = 2
        });
        add("a capacity above the range", &|b| {
            b.processes[0].capacities[BUSY] = usize::MAX
        });
        // DATA-009
        add("an empty alias", &|b| {
            effect(b).inputs.insert("amount".to_string(), String::new());
        });
        add("two inputs under one alias", &|b| {
            effect(b)
                .inputs
                .insert("note".to_string(), "sum".to_string());
        });
        add("an input and a result under one alias", &|b| {
            effect(b)
                .results
                .insert("approved".to_string(), "sum".to_string());
        });
        add("a variable with two aliases", &|b| {
            effect(b)
                .results
                .insert("amount".to_string(), "amount".to_string());
        });
        cases
    };
    for (what, b) in &broken {
        assert!(b.validate().is_err(), "{what}");
        let mut errors = Vec::new();
        for store in [
            &mut ModelStore::new() as &mut dyn Store,
            &mut SqliteStore::open(&Scratch::new("refused").db(), Profile::Dev).unwrap(),
        ] {
            match store.deploy(b) {
                Err(StoreError::Bundle(why)) => errors.push(why),
                other => panic!("{what}: expected a refused bundle, got {other:?}"),
            }
            assert!(store.processes().unwrap().is_empty(), "{what}");
            assert!(matches!(store.sources(1), Err(StoreError::NoDeployment(1))));
            let d = store.deploy(&bundle(1)).unwrap();
            assert_eq!((d.id, d.processes[0].id), (1, 1), "{what}");
        }
        assert_eq!(errors[0], errors[1], "{what}");
    }
}

/// Fires the instance `id` to its end with the firing step of the driver, answering its effect with `approved` and
/// leaving the timer open; returns the transitions fired.
fn run<S: Store + ?Sized>(store: &mut S, id: u64, approved: bool) -> Vec<usize> {
    let mut fired = Vec::new();
    loop {
        match driver::fire_next(store, id).unwrap() {
            Some(c) => match c.firing.entry {
                getriebe_core::net::JournalEntry::Fire { transition, .. } => fired.push(transition),
                other => panic!("expected a firing, got {other:?}"),
            },
            None => {
                let Some(entry) = store.open_entries().unwrap().into_iter().find(|e| {
                    e.id.instance == id && matches!(e.kind, getriebe_store::EntryKind::Effect(_))
                }) else {
                    return fired;
                };
                store.lease(entry.id, 0, 10).unwrap();
                store
                    .answer(
                        entry.id,
                        getriebe_store::Answer::Result {
                            attempt: 1,
                            time: 20,
                            values: data(&[("ok", Value::Bool(approved))]),
                        },
                    )
                    .unwrap();
            }
        }
    }
}

// TRANS-002, STORE-013, EXEC-001, EXEC-003, EXEC-008: two versions of a process with running instances on both: every
// instance names the version it was created from and runs on its net and description, also after a new version and a
// reopen; the firing step of the driver takes the guards and data functions of the instance's version, and the check
// replays every instance with them.
#[test]
fn instances_of_two_versions_run_side_by_side() {
    let scratch = Scratch::new("two_versions");
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let mut model = ModelStore::new();
    let start = data(&[("amount", Value::Int(100))]);
    for store in [&mut model as &mut dyn Store, &mut sqlite] {
        let v1 = store.deploy(&bundle(1)).unwrap().processes[0].id;
        let a = store.create(v1, 5, &start).unwrap();
        let v2 = store.deploy(&bundle(2)).unwrap().processes[0].id;
        let b = store.create(v2, 6, &start).unwrap();
        // An instance of version 1 created after version 2 was deployed stays on version 1.
        let c = store.create(v1, 7, &start).unwrap();
        assert_eq!((v1, v2), (1, 3));
        assert_eq!(
            [a, b, c].map(|id| store.load(id).unwrap().process),
            [v1, v2, v1]
        );
        // Version 1 has no `close`; its `ok` writes `checked`, that of version 2 `closed`.
        assert_eq!(run(store, a, true), vec![0, 1]);
        assert_eq!(run(store, b, true), vec![0, 1, 5]);
        assert_eq!(run(store, c, true), vec![0, 1]);
        for (id, state) in [(a, "checked"), (b, "closed"), (c, "checked")] {
            let instance = driver::check(store, id).unwrap();
            assert_eq!(
                instance.data.get("state"),
                Some(&Value::Text(state.to_string()))
            );
            assert_eq!(instance.start, start);
            assert!(!instance.completed, "the timer of {id} is open");
        }
    }
    // The same after a reopen, and the same as the model store.
    drop(sqlite);
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    for id in model.instances().unwrap() {
        assert_eq!(sqlite.load(id).unwrap(), model.load(id).unwrap());
        assert_eq!(sqlite.journal(id).unwrap(), model.journal(id).unwrap());
        assert_eq!(sqlite.outbox(id).unwrap(), model.outbox(id).unwrap());
        driver::check(&mut sqlite, id).unwrap();
    }
}

// DATA-007, DATA-002, DATA-004, EXEC-008, TRANS-002: the start data of an instance are checked like any write, in the
// order of the check, after the process version and the range; a start that fails changes nothing and takes no id.
// The start data stay with the instance, also when a firing changes the instance data, and the check replays from
// them.
#[test]
fn start_data_are_checked_and_kept() {
    let text = |t: &str| Value::Text(t.to_string());
    let refused = [
        (
            data(&[("other", Value::Int(1))]),
            DataError::Undeclared("other".to_string()),
        ),
        (
            data(&[("amount", text("1"))]),
            DataError::WrongType("amount".to_string()),
        ),
        (
            data(&[("amount", Value::Int(1001))]),
            DataError::OutOfDomain("amount".to_string()),
        ),
        (
            data(&[("state", text("old"))]),
            DataError::OutOfDomain("state".to_string()),
        ),
        (
            data(&[("note", text(&"x".repeat(65)))]),
            DataError::TooLarge("note".to_string()),
        ),
        (
            data(&[
                ("note", text(&"x".repeat(64))),
                ("amount", Value::Int(3)),
                ("state", text("new")),
            ]),
            DataError::InstanceTooLarge,
        ),
    ];
    both("start_data", |store| {
        let p = store.deploy(&bundle(1)).unwrap().processes[0].id;
        for (start, error) in &refused {
            let mut tight = bundle(1);
            tight.processes[0].description.schema.limits.instance = 70;
            let q = store.deploy(&tight).unwrap().processes[0].id;
            match store.create(q, 0, start) {
                Err(StoreError::Data(e)) => assert_eq!(&e, error),
                other => panic!("{start:?}: expected {error:?}, got {other:?}"),
            }
            assert!(store.instances().unwrap().is_empty());
        }
        // The process version first, then the range of the start time, then the data.
        let bad = &refused[0].0;
        assert!(matches!(
            store.create(99, 0, bad),
            Err(StoreError::NoProcess(99))
        ));
        assert!(matches!(
            store.create(p, u64::MAX, bad),
            Err(StoreError::OutOfRange)
        ));
        let start = data(&[("amount", Value::Int(100)), ("note", text("hello"))]);
        let id = store.create(p, 3, &start).unwrap();
        assert_eq!(id, 1, "a refused start takes no id");
        let instance = store.load(id).unwrap();
        assert_eq!(
            (instance.data.clone(), instance.start.clone()),
            (start.clone(), start.clone())
        );
        assert!(store.journal(id).unwrap().is_empty());
        // `request` sets the state and unsets the note; the start data stay as they were.
        driver::fire_next(store, id).unwrap().unwrap();
        let instance = driver::check(store, id).unwrap();
        assert_eq!(instance.start, start);
        assert_eq!(
            instance.data,
            data(&[("amount", Value::Int(100)), ("state", text("new"))])
        );
        // A guard that holds only with the start data: without an amount, `request` cannot be evaluated.
        let other = store.create(p, 3, &Data::new()).unwrap();
        assert_eq!(driver::fire_next(store, other).unwrap(), None);
    });
}

// EXEC-003, DATA-003, DATA-005, STORE-013: the consistency check takes the description from the store. A stored
// instance whose firings fit its version passes; when the guard or the data function in the stored version is changed
// behind the store's back, the same journal no longer fits, and the check reports it. A version whose stored rows do
// not form a valid process is reported as corrupt.
#[test]
fn the_check_uses_the_stored_description() {
    let corruptions = [
        // The guard of `request` no longer holds for the amount.
        (
            "UPDATE transition SET guard = '(< (var \"amount\") 50)' WHERE process = 1 AND idx = 0",
            true,
        ),
        // The data function of `request` writes another state.
        (
            "UPDATE assignment SET value = '\"checked\"' WHERE process = 1 AND transition = 0 AND idx = 0",
            true,
        ),
        // A guard that is not the stored form of an expression.
        (
            "UPDATE transition SET guard = '(< (var amount) 50)' WHERE process = 1 AND idx = 0",
            false,
        ),
        // The first request of a transition is missing: the requests are not numbered from 0.
        (
            "DELETE FROM request_variable WHERE process = 1; DELETE FROM request WHERE process = 1 AND idx = 0",
            false,
        ),
    ];
    for (n, (sql, loads)) in corruptions.iter().enumerate() {
        let scratch = Scratch::new(&format!("check_stored_description_{n}"));
        {
            let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
            store.deploy(&bundle(1)).unwrap();
            let id = store
                .create(1, 0, &data(&[("amount", Value::Int(100))]))
                .unwrap();
            run(&mut store, id, true);
            driver::check(&mut store, id).unwrap();
        }
        let raw = rusqlite::Connection::open(scratch.db()).unwrap();
        raw.execute_batch(sql).unwrap();
        drop(raw);
        let mut store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
        assert_eq!(store.process(1).is_ok(), *loads, "{sql}");
        match driver::check(&mut store, 1) {
            Err(StoreError::Corrupt(_)) => {}
            other => panic!("{sql}: expected a corrupt instance, got {other:?}"),
        }
        // The other version of the deployment is untouched.
        assert_eq!(store.process(2).unwrap().process, audit());
    }
}

/// Variables with their aliases (DATA-009).
fn aliases(pairs: &[(&str, &str)]) -> getriebe_store::Aliases {
    pairs
        .iter()
        .map(|(v, a)| (v.to_string(), a.to_string()))
        .collect()
}

// DATA-009, FIRE-010, FIRE-011: the entry hands the inputs out under their aliases, a result under an alias is written
// into the variable behind it and kept so in the journal, and a result under the name of the variable is no result.
#[test]
fn an_effect_sees_its_variables_under_their_aliases() {
    both("aliases", |store| {
        let d = store.deploy(&bundle(1)).unwrap();
        let start = data(&[
            ("amount", Value::Int(120)),
            ("note", Value::Text("n".into())),
        ]);
        let id = store.create(d.processes[0].id, 0, &start).unwrap();
        driver::fire_next(store, id).unwrap().unwrap();
        let entry = store
            .open_entries()
            .unwrap()
            .into_iter()
            .find(|e| matches!(e.kind, getriebe_store::EntryKind::Effect(_)))
            .unwrap();
        let getriebe_store::EntryKind::Effect(effect) = &entry.kind else {
            unreachable!()
        };
        assert_eq!(
            effect.inputs,
            [
                ("note".to_string(), None),
                ("sum".to_string(), Some(Value::Int(120)))
            ]
            .into_iter()
            .collect()
        );
        assert_eq!(effect.results, aliases(&[("ok", "approved")]));
        store.lease(entry.id, 0, 10).unwrap();
        let answer = |values: Data| getriebe_store::Answer::Result {
            attempt: 1,
            time: 20,
            values,
        };
        assert!(matches!(
            store.answer(entry.id, answer(data(&[("approved", Value::Bool(true))]))),
            Err(StoreError::Data(DataError::NotResult(n))) if n == "approved"
        ));
        store
            .answer(entry.id, answer(data(&[("ok", Value::Bool(true))])))
            .unwrap();
        assert_eq!(
            store.load(id).unwrap().data.get("approved"),
            Some(&Value::Bool(true))
        );
        let journal = store.journal(id).unwrap();
        assert!(journal.iter().any(|r| matches!(r,
            getriebe_store::Record::Inbox { values, .. } if *values == data(&[("approved", Value::Bool(true))])
        )));
        driver::check(store, id).unwrap();
    });
}

/// The effect spec of `request` in the process `order` of `b`.
fn effect(b: &mut Bundle) -> &mut EffectSpec {
    &mut b.processes[0].description.transitions[0].effects[0]
}
