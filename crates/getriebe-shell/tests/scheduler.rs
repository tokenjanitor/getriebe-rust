//! The default scheduler (CONC-003, CONC-004, CONC-011): among transitions that compete for tokens, the one whose
//! firing time is the earliest fires, every other choice would be allowed too, and a transition that stays enabled
//! still fires within one round, whichever races go on around it. The choice itself on small nets, then the races of
//! an event-based gateway in the state machine over the model store.

mod common;

use common::*;
use getriebe_core::net::{Marking, Net, Timestamp, Token, Transition};
use getriebe_shell::choice::{self, Refused};
use getriebe_shell::machine::{self, Command, Event};
use getriebe_store::driver::{self, Description, TransitionSpec};
use getriebe_store::expr::{self, Assignment};
use getriebe_store::{
    DataSchema, EntryState, InstanceId, ModelStore, Outcome, Store, Type, Variable,
};
use std::collections::BTreeSet;

fn token(id: u64, place: usize, time: Timestamp) -> Token {
    Token { id, place, time }
}

/// Places and transitions of [`race`]: `result` takes the busy token and the result, `deadline` the busy token and the
/// timer token, so the two compete for the busy token.
const BUSY: usize = 0;
const RESULT: usize = 1;
const TIMER: usize = 2;
const T_RESULT: usize = 0;
const T_DEADLINE: usize = 1;

fn race() -> Net {
    Net::new(
        5,
        vec![RESULT, TIMER],
        vec![
            transition(5, &[(BUSY, 1), (RESULT, 1)], &[(3, 1)], vec![]),
            transition(5, &[(BUSY, 1), (TIMER, 1)], &[(4, 1)], vec![]),
        ],
    )
    .unwrap()
}

/// The marking of [`race`] with the busy token at `busy`, the result at `result` and the timer token at `timer`.
fn race_marking(net: &Net, busy: Timestamp, result: Timestamp, timer: Timestamp) -> Marking {
    let tokens = vec![
        token(1, BUSY, busy),
        token(2, RESULT, result),
        token(3, TIMER, timer),
    ];
    Marking::from_parts(net, tokens, 0, 4).unwrap()
}

/// The transitions chosen in `m` after no firing, after each of the two transitions.
fn choices(net: &Net, m: &Marking) -> Vec<usize> {
    [None, Some(0), Some(1)]
        .into_iter()
        .map(|last| choice::choose(net, m, last, |_| false).unwrap().0)
        .collect()
}

// CONC-004, CONC-011, NET-008: the event that happened first wins the race, whichever transition the cyclic order
// reaches first.
#[test]
fn the_earlier_event_wins_a_race() {
    let net = race();
    let m = race_marking(&net, 0, 5, 3);
    assert_eq!(choices(&net, &m), vec![T_DEADLINE; 3]);
    let m = race_marking(&net, 0, 3, 5);
    assert_eq!(choices(&net, &m), vec![T_RESULT; 3]);
    // The binding is the one of the winner: its own tokens.
    let (t, binding) = choice::choose(&net, &m, Some(0), |_| false).unwrap();
    assert_eq!(t, T_RESULT);
    assert_eq!(binding.consumed[RESULT], vec![2]);
}

// CONC-004, NET-008: the time of a firing is the latest timestamp it consumes, so a busy token that is later than both
// events decides nothing, and equal times go to the lower transition, whichever one the cyclic order reaches first.
#[test]
fn the_firing_time_is_the_latest_consumed_and_a_tie_goes_to_the_lower_transition() {
    let net = race();
    for (result, timer) in [(3, 5), (5, 3)] {
        let m = race_marking(&net, 9, result, timer);
        assert_eq!(choices(&net, &m), vec![T_RESULT; 3]);
    }
    let m = race_marking(&net, 0, 4, 4);
    assert_eq!(choices(&net, &m), vec![T_RESULT; 3]);
    // A skipped transition is no competitor: the other one fires although its event came later.
    let m = race_marking(&net, 0, 3, 5);
    let skipped = choice::choose(&net, &m, None, |t| t == T_RESULT).unwrap();
    assert_eq!(skipped.0, T_DEADLINE);
    // A firing that consumes nothing has the start time of the instance (NET-008).
    let net = Net::new(
        2,
        vec![],
        vec![
            transition(2, &[(0, 1)], &[(1, 1)], vec![]),
            transition(2, &[], &[(1, 1)], vec![]),
        ],
    )
    .unwrap();
    let m = Marking::from_parts(&net, vec![token(1, 0, 7)], 3, 2).unwrap();
    // The transition without a precondition shares no place with the other, so nothing competes.
    assert_eq!(choice::choose(&net, &m, None, |_| false).unwrap().0, 0);
}

// CONC-004, CONC-011: transitions that do not compete, because every place holds enough tokens for both, keep the
// cyclic order: the choice is a rotation, whatever the times of the tokens.
#[test]
fn transitions_that_do_not_compete_go_round() {
    let net = fork();
    let m = Marking::from_parts(
        &net,
        vec![token(1, 0, 9), token(2, 0, 1), token(3, 0, 5)],
        0,
        4,
    )
    .unwrap();
    let none = |_| false;
    assert_eq!(choice::choose(&net, &m, None, none).unwrap().0, 0);
    assert_eq!(choice::choose(&net, &m, Some(0), none).unwrap().0, 1);
    assert_eq!(choice::choose(&net, &m, Some(1), none).unwrap().0, 0);
}

/// The description of [`race`] in which `deadline` fires only while the variable `late` is set.
fn guarded() -> Description {
    Description {
        schema: DataSchema::new([("late".to_string(), Variable::new(Type::Bool).control())]),
        transitions: vec![
            TransitionSpec::default(),
            TransitionSpec {
                guard: Some(expr::eq(expr::var("late"), expr::boolean(true))),
                data: vec![Assignment::set("late", expr::boolean(true))],
                ..TransitionSpec::default()
            },
        ],
    }
}

// CONC-004, CONC-011, EXEC-003: a competitor competes only if it may fire. While the guard of `deadline` cannot be
// evaluated, `result` fires although the timer token is older, and nothing is reported for the competitor that was
// passed over: it is reported when the choice reaches it.
#[test]
fn a_competitor_that_may_not_fire_does_not_win() {
    let net = race();
    let mut store = ModelStore::new();
    let id = create(&mut store, &net, &[0; 5], &guarded(), 0);
    let mut instance = store.load(id).unwrap();
    instance.marking = race_marking(&net, 0, 5, 3);
    let choice = choice::prepare(&net, &guarded(), &instance, None, None);
    assert_eq!(choice.fire.unwrap().transition, T_RESULT);
    assert!(choice.failed.is_empty(), "{:?}", choice.failed);
    // Reached first, it is reported, and the other one fires.
    let choice = choice::prepare(&net, &guarded(), &instance, Some(T_RESULT), None);
    assert_eq!(choice.fire.unwrap().transition, T_RESULT);
    assert_eq!(choice.failed.len(), 1);
    assert_eq!(choice.failed[0].0, T_DEADLINE);
}

/// A net in which `a` (0) and `b` (2) compete for place 0, `a` with a result in place 3 that is late and `b` with one
/// in place 4 that is early, and in which `x` (1) loops on place 1 between them, where `with_x` says whether `x` is
/// there. The transitions after `a` and `b` end in place 2 and place 5.
fn between(with_x: bool) -> Net {
    let mut transitions = vec![transition(6, &[(0, 1), (3, 1)], &[(2, 1)], vec![])];
    if with_x {
        transitions.push(transition(6, &[(1, 1)], &[(1, 1)], vec![]));
    }
    transitions.push(transition(6, &[(0, 1), (4, 1)], &[(5, 1)], vec![]));
    Net::new(6, vec![], transitions).unwrap()
}

// CONC-004: the winner of a race passes over a transition only if it takes away what that transition needs. `b` is
// earlier than `a`; without `x` it wins, but `x`, which stays enabled, lies between them, so `a` fires and `x` is
// reached on the next choice, and without it the loop could wait for ever behind races.
#[test]
fn a_race_does_not_pass_over_a_transition_that_stays_enabled() {
    let tokens = |with_x: bool| {
        let mut tokens = vec![token(1, 0, 1)];
        if with_x {
            tokens.push(token(2, 1, 0));
        }
        // `a` has a late second input (time 8), `b` an early one (time 2).
        tokens.push(token(3, 3, 8));
        tokens.push(token(4, 4, 2));
        tokens
    };
    let net = between(false);
    let m = Marking::from_parts(&net, tokens(false), 0, 5).unwrap();
    // `b` is transition 1 here.
    assert_eq!(choice::choose(&net, &m, None, |_| false).unwrap().0, 1);
    let net = between(true);
    let m = Marking::from_parts(&net, tokens(true), 0, 5).unwrap();
    assert_eq!(choice::choose(&net, &m, None, |_| false).unwrap().0, 0);
    // After `a` fired, the race is over and `x` fires.
    assert_eq!(choice::choose(&net, &m, Some(0), |_| false).unwrap().0, 1);
}

// CONC-004: a loop that competes with a transition does not starve it. `loop_on` takes the token and puts it back, so
// it never takes it away from `leave`: it does not win, however early it is, and `leave` fires on its turn.
#[test]
fn a_loop_does_not_starve_its_competitor() {
    let net = Net::new(
        2,
        vec![],
        vec![
            transition(2, &[(0, 1)], &[(0, 1)], vec![]),
            transition(2, &[(0, 1)], &[(1, 1)], vec![]),
        ],
    )
    .unwrap();
    let mut m = Marking::from_parts(&net, vec![token(1, 0, 0)], 0, 2).unwrap();
    let mut last = None;
    let mut fired = Vec::new();
    while let Some((t, binding)) = choice::choose(&net, &m, last, |_| false) {
        fired.push(t);
        m.fire(&net, t, binding).unwrap();
        last = Some(t);
        assert!(fired.len() < 10, "{fired:?}");
    }
    assert_eq!(fired, vec![0, 1]);
}

/// A tiny random generator: the same sequence for the same seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// A random net of `n` transitions over `places` places: each takes one or two kinds of tokens and gives back some.
fn random_net(rng: &mut Rng, places: usize, n: usize) -> Net {
    let row = |rng: &mut Rng, at_least: usize| {
        let mut row = vec![0; places];
        for _ in 0..at_least + rng.next(2) {
            row[rng.next(places)] = 1 + rng.next(2);
        }
        row
    };
    let transitions = (0..n)
        .map(|_| {
            let (pre, post) = (row(rng, 1), row(rng, 0));
            // A third of the transitions reset a place that they put nothing into (NET-010).
            let free: Vec<usize> = (0..places).filter(|&p| post[p] == 0).collect();
            let withdraw = if !free.is_empty() && rng.next(3) == 0 {
                vec![free[rng.next(free.len())]]
            } else {
                vec![]
            };
            Transition {
                pre,
                post,
                requests: vec![],
                withdraw,
            }
        })
        .collect();
    Net::new(places, vec![], transitions).unwrap()
}

/// A random marking of `net`: a few tokens per place with random times.
fn random_marking(rng: &mut Rng, net: &Net) -> Marking {
    let mut tokens = Vec::new();
    for place in 0..net.places() {
        for _ in 0..rng.next(4) {
            tokens.push(token(
                tokens.len() as u64 + 1,
                place,
                rng.next(6) as Timestamp,
            ));
        }
    }
    let next = tokens.len() as u64 + 1;
    Marking::from_parts(net, tokens, 0, next).unwrap()
}

// CONC-003, CONC-004: weak fairness under races. On random nets with random token times, a transition that is enabled
// at every choice fires within one round of the transitions, whoever wins the races meanwhile, and the same net and
// marking lead to the same run.
#[test]
fn a_transition_that_stays_enabled_fires_within_a_round() {
    let seed = std::env::var("GETRIEBE_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0x5eed_u64);
    eprintln!("a_transition_that_stays_enabled_fires_within_a_round: GETRIEBE_SEED={seed}");
    let mut rng = Rng(seed | 1);
    let (mut firings, mut preferred) = (0, 0);
    for _ in 0..600 {
        let places = 2 + rng.next(3);
        let n = 2 + rng.next(4);
        let net = random_net(&mut rng, places, n);
        let start = random_marking(&mut rng, &net);
        let mut run = || {
            let mut m = Marking::from_parts(&net, start.token_slice().to_vec(), 0, start.next_id())
                .unwrap();
            let mut last = None;
            let mut streak = vec![0usize; n];
            let mut fired = Vec::new();
            while fired.len() < 80 {
                let Some((t, binding)) = choice::choose(&net, &m, last, |_| false) else {
                    break;
                };
                for (u, count) in streak.iter_mut().enumerate() {
                    *count = if m.is_enabled(&net, u) { *count + 1 } else { 0 };
                    assert!(
                        *count <= n,
                        "transition {u} was enabled at {count} choices in a row without firing: {fired:?}"
                    );
                }
                streak[t] = 0;
                // The first enabled transition in cyclic order is the plain choice; a different one won a race.
                let plain = (0..n)
                    .map(|k| (last.map_or(0, |l| l + 1) + k) % n)
                    .find(|&u| m.is_enabled(&net, u))
                    .unwrap();
                if plain != t {
                    preferred += 1;
                }
                m.fire(&net, t, binding).unwrap();
                fired.push(t);
                last = Some(t);
            }
            fired
        };
        let first = run();
        firings += first.len();
        assert_eq!(run(), first, "the same net and marking give the same run");
    }
    assert!(firings > 2000, "{firings} firings");
    assert!(
        preferred > 50,
        "only {preferred} races were decided by time"
    );
}

// ---- Races at an event-based gateway in the state machine ----

/// The harness on [`gateway`], with its message place.
fn harness() -> Harness {
    let mut h = Harness::start(
        ModelStore::new(),
        gateway(),
        gateway_description(),
        machine::Config::default(),
    );
    h.inbox = gateway_inbox();
    h
}

/// An instance of the gateway after `open`, at the deadline of its timer, with a message `paid` that was sent at
/// `sent` and accepted, and the timer token committed: both `pay` and `late` are enabled, and a read of the instance is
/// the next step.
fn both_enabled(h: &mut Harness, sent: Timestamp) -> InstanceId {
    let id = h.create(&[1, 0, 0, 0, 0]);
    h.run(100);
    h.set_time(G_DURATION);
    h.message(id, paid("m1", sent, 3)).unwrap();
    let token = h
        .pending
        .iter()
        .position(|c| {
            matches!(
                c,
                Command::Outbox(getriebe_shell::outbox::Command::Timers(
                    getriebe_shell::timers::Command::Answer(_)
                ))
            )
        })
        .unwrap();
    h.step_at(token);
    assert!(
        h.pending
            .iter()
            .any(|c| matches!(c, Command::Read { id: i, .. } if *i == id))
    );
    id
}

/// The transitions that fired in instance `id`, in order.
fn fired_in(h: &Harness, id: InstanceId) -> Vec<usize> {
    h.fired()
        .into_iter()
        .filter(|(i, _, _)| *i == id)
        .map(|(_, t, _)| t)
        .collect()
}

// CONC-004, CONC-011, FIRE-012, TIME-002: a message that was sent before the deadline wins against the timer token
// (the plain cyclic choice takes `pay` here as well; only the test after this one separates the two schedulers); its
// firing withdraws the timer entry, which is closed already, and
// takes the timer token with it.
#[test]
fn a_message_before_the_deadline_wins_the_race() {
    let mut h = harness();
    let id = both_enabled(&mut h, G_DURATION - 10);
    h.run(100);
    assert_eq!(fired_in(&h, id), vec![G_OPEN, G_PAY, G_END]);
    assert_eq!(h.completed(), vec![id]);
    assert!(h.store.load(id).unwrap().marking.token_slice().is_empty());
    driver::check(&mut h.store, id).unwrap();
}

// CONC-004, CONC-011: a message that was sent after the deadline loses against the timer token, although the cyclic
// choice after `open` would take `pay` first. The message stays where it is, since only `pay` consumes it.
#[test]
fn a_message_after_the_deadline_loses_the_race() {
    let mut h = harness();
    let id = both_enabled(&mut h, G_DURATION + 10);
    h.run(100);
    assert_eq!(fired_in(&h, id), vec![G_OPEN, G_LATE, G_END]);
    assert_eq!(h.completed(), vec![id]);
    let tokens = h.store.load(id).unwrap().marking;
    assert_eq!(
        tokens
            .token_slice()
            .iter()
            .map(|t| t.place)
            .collect::<Vec<_>>(),
        vec![G_PAID]
    );
    let outbox = h.store.outbox(id).unwrap();
    assert_eq!(outbox[0].state, EntryState::Closed(Outcome::Fired));
    driver::check(&mut h.store, id).unwrap();
}

// CONC-003, CONC-004, CONC-011: every other choice stays allowed. The firing of the loser, computed by a scheduler
// that excludes the winner, commits like any other, and the instance completes with the other outcome, whichever of the
// two the default scheduler prefers.
#[test]
fn the_loser_of_a_race_may_fire_too() {
    for (sent, winner, loser) in [
        (G_DURATION - 10, G_PAY, G_LATE),
        (G_DURATION + 10, G_LATE, G_PAY),
    ] {
        let mut h = harness();
        let id = both_enabled(&mut h, sent);
        let read = h
            .pending
            .iter()
            .position(|c| matches!(c, Command::Read { .. }))
            .unwrap();
        let Some(Command::Read { last, .. }) = h.pending.remove(read) else {
            unreachable!()
        };
        // The default choice first, to see that it is the winner.
        let default = getriebe_shell::read::prepare(&mut h.store, id, last, None).unwrap();
        let machine::Plan::Fire(fire) = &default.plan else {
            panic!("{default:?}");
        };
        assert_eq!(fire.transition, winner);
        // A scheduler that never takes the winner.
        let refused = Refused {
            version: default.version,
            transitions: BTreeSet::from([winner]),
        };
        let other = getriebe_shell::read::prepare(&mut h.store, id, last, Some(&refused)).unwrap();
        let machine::Plan::Fire(fire) = &other.plan else {
            panic!("{other:?}");
        };
        assert_eq!(fire.transition, loser);
        h.event(Event::Prepared {
            id,
            result: Ok(other),
        });
        h.run(100);
        assert_eq!(fired_in(&h, id), vec![G_OPEN, loser, G_END]);
        assert_eq!(h.completed(), vec![id]);
        driver::check(&mut h.store, id).unwrap();
    }
}
