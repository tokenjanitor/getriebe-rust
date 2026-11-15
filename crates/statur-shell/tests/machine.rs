//! Tests of the state machine of the shell, driven step by step over the model store: the scheduler, the ready hints,
//! the retry of a conflict, the scans, completion and the stop.

mod common;

use common::*;
use statur_shell::choice;
use statur_shell::machine::{Command, Config, Event, Notice, Plan};
use statur_store::driver::{Description, TransitionSpec};
use statur_store::expr::{self, Assignment};
use statur_store::{DataError, ModelStore, Store, StoreError};
use std::collections::BTreeMap;

fn config(workers: usize, turn: usize) -> Config {
    Config {
        workers,
        turn,
        ..Config::default()
    }
}

fn plain() -> Description {
    Description::default()
}

/// Whether `command` is a read or a firing of instance `id`.
fn works_on(command: &Command, id: u64) -> bool {
    matches!(command, Command::Read { id: i, .. } | Command::Fire { id: i, .. } if *i == id)
}

// CONC-005, CONC-004: with one worker and turns of two firings, three instances take turns in the order they got
// their hints, two firings each, until each has fired its five times; then nothing is left to do.
#[test]
fn instances_take_turns() {
    let run = || {
        let mut h = Harness::start(ModelStore::new(), countdown(), plain(), config(1, 2));
        let ids: Vec<u64> = (0..3).map(|_| h.create(&[5, 0])).collect();
        assert_eq!(ids, vec![1, 2, 3]);
        h.run(1000);
        assert!(h.machine.is_idle());
        h.fired()
    };
    let order: Vec<(u64, u64)> = run().iter().map(|&(id, _, v)| (id, v)).collect();
    assert_eq!(
        order,
        vec![
            (1, 1),
            (1, 2),
            (2, 1),
            (2, 2),
            (3, 1),
            (3, 2),
            (1, 3),
            (1, 4),
            (2, 3),
            (2, 4),
            (3, 3),
            (3, 4),
            (1, 5),
            (2, 5),
            (3, 5),
        ]
    );
    // CONC-004: the same events lead to the same firings.
    assert_eq!(run(), run());
}

// CONC-004: a transition that stays enabled fires, although a lower one is enabled all the time. The lowest-first
// choice would fire the loop forever.
#[test]
fn a_transition_that_stays_enabled_fires() {
    let mut h = Harness::start(ModelStore::new(), loop_and_step(), plain(), config(1, 4));
    h.create(&[1, 1, 0]);
    // The loop never ends; take a bounded number of steps.
    h.run(40);
    let transitions: Vec<usize> = h.fired().iter().map(|&(_, t, _)| t).collect();
    assert!(transitions.len() >= 10, "{transitions:?}");
    assert_eq!(&transitions[..3], &[0, 1, 0]);
    assert_eq!(transitions.iter().filter(|&&t| t == 1).count(), 1);
    // The loop keeps going, in turns: the instance is always under way or waiting.
    assert!(!h.machine.is_idle());
}

// CONC-003, CONC-004: the choice is an enabled transition with its lowest binding, the first in cyclic order after
// the transition that fired last.
#[test]
fn the_choice_is_cyclic_after_the_last_firing() {
    let net = fork();
    let mut store = ModelStore::new();
    let id = store.create(&net, &[3, 0, 0], 0).unwrap();
    let m = store.load(&net, id).unwrap().marking;
    let none = |_| false;
    assert_eq!(choice::choose(&net, &m, None, none).unwrap().0, 0);
    assert_eq!(choice::choose(&net, &m, Some(0), none).unwrap().0, 1);
    assert_eq!(choice::choose(&net, &m, Some(1), none).unwrap().0, 0);
    // The binding takes the lowest token id: the oldest token goes first.
    let (_, binding) = choice::choose(&net, &m, Some(1), none).unwrap();
    assert_eq!(binding.consumed[0], vec![m.token_slice()[0].id]);
    // A skipped transition is passed over.
    assert_eq!(choice::choose(&net, &m, Some(1), |t| t == 0).unwrap().0, 1);
    assert_eq!(choice::choose(&net, &m, None, |_| true), None);
    // A transition that is not enabled is passed over too.
    let mut empty = ModelStore::new();
    let e = empty.create(&net, &[0, 0, 0], 0).unwrap();
    let m = empty.load(&net, e).unwrap().marking;
    assert_eq!(choice::choose(&net, &m, Some(0), none), None);
}

// CONC-001: with several workers and the commands carried out in random order, the machine never works on one
// instance twice at the same time, and the firings of every instance form one sequence of versions.
#[test]
fn an_instance_has_one_worker_at_a_time() {
    let seed = std::env::var("STATUR_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0x5eed_u64);
    eprintln!("an_instance_has_one_worker_at_a_time: STATUR_SEED={seed}");
    let mut rng = seed;
    let mut next = move |n: usize| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng % n as u64) as usize
    };
    let mut h = Harness::start(ModelStore::new(), fork(), plain(), config(3, 3));
    let ids: Vec<u64> = (0..8).map(|i| h.create(&[i + 1, 0, 0])).collect();
    let mut steps = 0;
    while !h.pending.is_empty() {
        for &id in &ids {
            let n = h.pending.iter().filter(|c| works_on(c, id)).count();
            assert!(n <= 1, "instance {id} has {n} commands under way");
        }
        let busy = ids
            .iter()
            .filter(|&&id| h.pending.iter().any(|c| works_on(c, id)))
            .count();
        assert!(busy <= 3, "{busy} instances under way with 3 workers");
        let command = h.pending.remove(next(h.pending.len())).unwrap();
        let event = h.outcome(&command);
        h.event(event);
        steps += 1;
        assert!(steps < 10_000);
    }
    assert!(h.machine.is_idle());
    let mut versions: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for (id, _, v) in h.fired() {
        versions.entry(id).or_default().push(v);
    }
    for (i, &id) in ids.iter().enumerate() {
        let n = i as u64 + 1;
        assert_eq!(versions[&id], (1..=n).collect::<Vec<_>>(), "instance {id}");
        assert_eq!(h.store.load(&h.net, id).unwrap().version, n);
    }
}

// CONC-002: a firing that fails the version check is retried on the new version, even when no hint arrives for the
// change that made it stale (here an effect result written behind the machine's back).
#[test]
fn a_stale_firing_is_retried() {
    let mut h = Harness::start(
        ModelStore::new(),
        waiting(),
        waiting_description(),
        config(1, 8),
    );
    let id = h.create(&waiting_counts());
    h.step(); // read: fire the request
    h.step(); // commit: version 1, the effect entry is open
    h.step(); // read: fire transition 1 on version 1
    let fire = h.pending.pop_front().unwrap();
    assert!(
        matches!(&fire, Command::Fire { fire, .. } if fire.version == 1 && fire.transition == 1)
    );
    let net = h.net.clone();
    answer_in(&mut h.store, &net, waiting_entry(id));
    let event = h.outcome(&fire);
    assert!(matches!(&event, Event::Fired { result, .. } if is_stale(result)));
    h.event(event);
    h.run(100);
    assert!(h.machine.is_idle());
    let transitions: Vec<(usize, u64)> = h.fired().iter().map(|&(_, t, v)| (t, v)).collect();
    // The result token took version 2; transition 1 fired on it, then the result was consumed.
    assert_eq!(transitions, vec![(0, 1), (1, 3), (2, 4)]);
    assert_eq!(h.completed(), vec![id]);
    assert!(
        !h.notices
            .iter()
            .any(|n| matches!(n, Notice::Refused { .. }))
    );
}

// CONC-009: a hint set while a worker reads the instance is not lost. The worker found nothing to fire, but the
// result arrived after its read, so the instance is read once more and fires.
#[test]
fn a_hint_set_during_a_read_is_not_lost() {
    let mut h = Harness::start(
        ModelStore::new(),
        waiting(),
        waiting_description(),
        config(1, 8),
    );
    let id = h.create(&waiting_counts());
    h.run(100);
    assert_eq!(h.fired().len(), 2);
    assert!(h.machine.is_idle());
    // A spurious hint (a scan, say) sends a worker to the instance.
    h.event(Event::Changed(id));
    let read = h.pending.pop_front().unwrap();
    assert!(matches!(read, Command::Read { .. }));
    assert!(
        !h.machine.has_hint(id),
        "the hint is cleared before the read"
    );
    let found = h.outcome(&read);
    assert!(matches!(&found, Event::Prepared { result: Ok(p), .. } if p.plan == Plan::Idle));
    // The result commits after the read, and its hint arrives before the worker reports.
    let net = h.net.clone();
    answer_in(&mut h.store, &net, waiting_entry(id));
    h.event(Event::Closed(waiting_entry(id)));
    assert!(h.pending.is_empty(), "the instance has its worker");
    h.event(found);
    assert!(matches!(h.pending.front(), Some(Command::Read { .. })));
    h.run(100);
    assert_eq!(h.fired().last().map(|&(_, t, _)| t), Some(2));
    assert_eq!(h.completed(), vec![id]);
}

// CONC-009, FIRE-008: an accepted answer wakes its instance; an instance without tokens is complete only once no
// outbox entry of it is open.
#[test]
fn an_answer_wakes_and_completes_its_instance() {
    let mut h = Harness::start(
        ModelStore::new(),
        waiting(),
        waiting_description(),
        config(2, 8),
    );
    let id = h.create(&waiting_counts());
    h.run(100);
    assert!(
        h.store
            .load(&h.net, id)
            .unwrap()
            .marking
            .token_slice()
            .is_empty()
    );
    assert_eq!(h.completed(), Vec::<u64>::new(), "the effect entry is open");
    assert_eq!(
        h.machine
            .outbox()
            .effects
            .open()
            .map(|(e, _)| *e)
            .collect::<Vec<_>>(),
        vec![waiting_entry(id)]
    );
    let net = h.net.clone();
    answer_in(&mut h.store, &net, waiting_entry(id));
    h.event(Event::Closed(waiting_entry(id)));
    assert_eq!(
        h.machine.outbox().effects.open().count(),
        0,
        "the closed entry leaves"
    );
    h.run(100);
    assert_eq!(h.completed(), vec![id]);
    assert!(h.machine.is_idle());
}

// FIRE-008, STORE-011, CONC-009: the firing that leaves an instance complete completes it in the store, and the reply
// tells it once: a hint that comes late (the answer's, here after the completing firing) sends a worker that finds
// nothing to do. A crash after the commit of that firing and before its reply loses only the notice: after the
// restart the instance is complete in the store, the scan passes it by, and it takes no firing.
#[test]
fn a_completion_is_durable_and_told_once() {
    let mut h = Harness::start(
        ModelStore::new(),
        waiting(),
        waiting_description(),
        config(1, 8),
    );
    let net = h.net.clone();
    let id = h.create(&waiting_counts());
    h.run(100);
    answer_in(&mut h.store, &net, waiting_entry(id));
    // A spurious hint gets there before the answer's.
    h.event(Event::Changed(id));
    h.run(100);
    assert_eq!(h.completed(), vec![id]);
    h.event(Event::Closed(waiting_entry(id)));
    h.run(100);
    assert_eq!(h.completed(), vec![id]);
    assert!(h.machine.is_idle());
    let journal = h.store.journal(id).unwrap();
    assert_eq!(journal.last(), Some(&statur_store::Record::Complete));

    // The crash between the commit of the completing firing and its reply.
    let other = h.create(&waiting_counts());
    h.run(100);
    answer_in(&mut h.store, &net, waiting_entry(other));
    h.event(Event::Closed(waiting_entry(other)));
    h.step(); // read: fire transition 2
    let fire = h.pending.pop_front().unwrap();
    assert!(matches!(&fire, Command::Fire { fire, .. } if fire.transition == 2));
    let event = h.outcome(&fire);
    assert!(matches!(&event, Event::Fired { result: Ok(c), .. } if c.completed));
    h.restart();
    assert!(!h.machine.has_hint(other));
    assert_eq!(h.run(100), 0, "nothing to do after the restart");
    assert_eq!(h.completed(), vec![id]);
    let instance = h.store.load(&net, other).unwrap();
    assert!(instance.completed && instance.marking.token_slice().is_empty());
}

// FIRE-008: an instance that its creation completed is told complete once, by the worker that its creation sent; a
// later hint finds nothing to do.
#[test]
fn an_instance_complete_from_its_creation_is_told() {
    let mut h = Harness::start(
        ModelStore::new(),
        waiting(),
        waiting_description(),
        config(1, 8),
    );
    let id = h.create(&[0, 0, 0, 0]);
    h.run(100);
    assert_eq!(h.completed(), vec![id]);
    assert!(h.fired().is_empty());
    h.event(Event::Changed(id));
    h.run(100);
    h.event(Event::Tick);
    h.run(100);
    assert_eq!(h.completed(), vec![id], "the periodic scan passes it by");
    assert!(h.machine.is_idle());
}

// FIRE-008: a scan may send a worker to a new instance before its `Event::Created` arrives; the firing that completes
// it tells the completion, and the late `Created` adds no second notice.
#[test]
fn a_late_creation_event_tells_no_second_completion() {
    let mut h = Harness::start(
        ModelStore::new(),
        waiting(),
        waiting_description(),
        config(1, 8),
    );
    let net = h.net.clone();
    // Created in the store, its event not yet there; transition 1 consumes the only token and completes it.
    let id = h.store.create(&net, &[0, 1, 0, 0], 0).unwrap();
    h.event(Event::Tick);
    h.run(100);
    assert_eq!(h.fired(), vec![(id, 1, 1)]);
    assert_eq!(h.completed(), vec![id]);
    h.event(Event::Created(id));
    h.run(100);
    assert_eq!(h.completed(), vec![id]);
    assert!(h.machine.is_idle());
}

// CONC-009, FIRE-006: the scan at start gives every instance with an enabled transition its hint, without any other
// event, and hands every open outbox entry on. After a restart the choice continues after the transition that fired
// last, as an uninterrupted run would.
#[test]
fn the_scan_at_start_finds_every_instance() {
    let fork_net = fork();
    let mut store = ModelStore::new();
    let a = store.create(&fork_net, &[3, 0, 0], 0).unwrap();
    let b = store.create(&fork_net, &[2, 0, 0], 0).unwrap();
    let c = store.create(&fork_net, &[0, 0, 0], 0).unwrap();
    // Instance `a` fired transition 0 before the restart.
    let instance = store.load(&fork_net, a).unwrap();
    let fire = choice::prepare(&fork_net, &plain(), &instance, None, None)
        .fire
        .unwrap();
    assert_eq!(fire.transition, 0);
    store
        .fire(&fork_net, &Default::default(), a, &fire)
        .unwrap();

    let scan = statur_shell::read::scan(&mut store, &fork_net, &plain(), true).unwrap();
    assert_eq!(scan.ready, vec![a, b]);
    let mut h = Harness::start_with(store, fork(), plain(), config(1, 8), scan);
    h.run(100);
    assert!(h.machine.is_idle());
    let fired = h.fired();
    assert_eq!(fired, vec![(a, 1, 2), (a, 0, 3), (b, 0, 1), (b, 1, 2)]);
    // Instance `c` has no token: its creation completed it (FIRE-008), and the scan passed it by.
    let c = h.store.load(&h.net, c).unwrap();
    assert!(c.completed && c.version == 1);

    // Open outbox entries go to the effect worker at start.
    let net = waiting();
    let mut store = ModelStore::new();
    let w = store.create(&net, &waiting_counts(), 0).unwrap();
    let instance = store.load(&net, w).unwrap();
    let fire = choice::prepare(&net, &waiting_description(), &instance, None, None)
        .fire
        .unwrap();
    store.fire(&net, &Default::default(), w, &fire).unwrap();
    let h = Harness::start(store, waiting(), waiting_description(), config(1, 8));
    assert_eq!(
        h.machine
            .outbox()
            .effects
            .open()
            .map(|(e, _)| *e)
            .collect::<Vec<_>>(),
        vec![waiting_entry(w)]
    );
}

// ADR 0004, CONC-009: the periodic scan finds an instance whose hint was lost.
#[test]
fn the_periodic_scan_finds_a_lost_hint() {
    let mut h = Harness::start(ModelStore::new(), countdown(), plain(), config(1, 8));
    let net = h.net.clone();
    let id = h.store.create(&net, &[2, 0], 0).unwrap();
    assert_eq!(h.run(100), 0, "no hint, nothing to do");
    h.event(Event::Tick);
    assert!(matches!(h.pending.front(), Some(Command::Scan)));
    h.event(Event::Tick);
    assert_eq!(h.pending.len(), 1, "one scan at a time");
    h.run(100);
    assert_eq!(h.fired(), vec![(id, 0, 1), (id, 0, 2)]);
    assert!(h.machine.is_idle());
}

// STORE-005: once the store thread has stopped, the machine issues nothing any more, whatever arrives.
#[test]
fn nothing_after_the_store_stopped() {
    let mut h = Harness::start(ModelStore::new(), countdown(), plain(), config(2, 8));
    let a = h.create(&[3, 0]);
    let b = h.create(&[3, 0]);
    h.step();
    h.step();
    h.step();
    let commands: Vec<Command> = h.pending.drain(..).collect();
    let outcomes: Vec<Event> = commands.iter().map(|c| h.outcome(c)).collect();
    h.event(Event::StoreStopped);
    assert!(matches!(h.notices.last(), Some(Notice::Stopped)));
    let notices = h.notices.len();
    for event in outcomes {
        h.event(event);
    }
    h.event(Event::Changed(a));
    h.event(Event::Changed(b));
    h.event(Event::Tick);
    h.event(Event::StoreStopped);
    assert!(h.pending.is_empty());
    assert_eq!(h.notices.len(), notices);
    assert!(h.machine.is_stopped() && h.machine.is_finished());

    // A reply that says the store has stopped stops the machine too.
    let mut h = Harness::start(ModelStore::new(), countdown(), plain(), config(1, 8));
    let id = h.create(&[3, 0]);
    h.step();
    assert!(matches!(h.pending.front(), Some(Command::Fire { .. })));
    h.pending.clear();
    h.event(Event::Fired {
        id,
        result: Err(StoreError::Stopped),
    });
    assert!(h.machine.is_stopped());
    h.event(Event::Changed(id));
    assert!(h.pending.is_empty());
}

// DATA-003: a firing whose writes fail the check is reported and not tried again until the instance changes; the
// other enabled transitions fire meanwhile, and a scan does not bring the refused firing back.
#[test]
fn a_refused_firing_is_not_tried_again() {
    let net = statur_core::net::Net::new(
        4,
        vec![],
        vec![
            transition(4, &[(0, 1)], &[(1, 1)], vec![]),
            transition(4, &[(2, 1)], &[(3, 1)], vec![]),
        ],
    )
    .unwrap();
    let description = Description {
        schema: Default::default(),
        transitions: vec![TransitionSpec {
            data: vec![Assignment::set("undeclared", expr::int(1))],
            ..TransitionSpec::default()
        }],
    };
    let mut h = Harness::start(ModelStore::new(), net, description, config(1, 8));
    let id = h.create(&[1, 0, 1, 0]);
    h.run(100);
    h.event(Event::Tick);
    h.run(100);
    assert!(h.machine.is_idle());
    let seen: Vec<String> = h
        .notices
        .iter()
        .map(|n| match n {
            Notice::Fired {
                version,
                transition,
                ..
            } => format!("fired {transition} -> {version}"),
            Notice::Refused {
                version,
                transition,
                error,
                ..
            } => {
                assert!(matches!(
                    error,
                    StoreError::Data(DataError::Undeclared { .. })
                ));
                format!("refused {transition} at {version}")
            }
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        seen,
        vec!["refused 0 at 0", "fired 1 -> 1", "refused 0 at 1"]
    );
    assert_eq!(h.store.load(&h.net, id).unwrap().version, 1);
}

// Shutdown: the firings under way finish, nothing new starts.
#[test]
fn a_shutdown_finishes_what_is_under_way() {
    let mut h = Harness::start(ModelStore::new(), countdown(), plain(), config(1, 8));
    let id = h.create(&[3, 0]);
    let other = h.create(&[3, 0]);
    h.step(); // read: fire
    h.event(Event::Shutdown);
    assert!(!h.machine.is_finished());
    h.run(100);
    assert!(h.machine.is_finished());
    assert_eq!(h.fired(), vec![(id, 0, 1)]);
    assert_eq!(h.store.load(&h.net, other).unwrap().version, 0);
}
