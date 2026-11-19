//! Tests of the executable net core on the example net. The contracts are proven by `scripts/verify.sh`; these tests
//! check the plain build and document the behaviour.

use getriebe_core::example;
use getriebe_core::net::{
    Binding, FireError, InboxError, JournalEntry, Marking, MarkingError, Net, NetError, Output,
    ReplayError, Request, Token, Transition,
};

const SPLIT: usize = 0;
const WORK: usize = 1;
const DIVIDE: usize = 2;
const MERGE: usize = 3;
const JOIN: usize = 4;

/// The start time of the instances in these tests.
const T0: u64 = 100;

fn start(net: &Net) -> Marking {
    Marking::initial(net, &example::initial_counts(), T0).unwrap()
}

fn place(m: &Marking, p: usize) -> Vec<u64> {
    m.token_slice()
        .iter()
        .filter(|k| k.place == p)
        .map(|k| k.id)
        .collect()
}

/// Fires the lowest enabled transition with the lowest binding until nothing is enabled.
fn run(net: &Net, m: &mut Marking, journal: &mut Vec<JournalEntry>) {
    while let Some(t) = (0..net.transition_count()).find(|&t| m.is_enabled(net, t)) {
        let b = m.lowest_binding(net, t).unwrap();
        journal.push(m.fire(net, t, b).unwrap().entry);
    }
}

// NET-001, NET-005
#[test]
fn initial_marking_issues_ids_from_zero() {
    let net = example::net();
    let m = start(&net);
    assert_eq!(
        m.token_slice(),
        &[Token {
            id: 0,
            place: example::START,
            time: T0
        }]
    );
    assert_eq!(m.next_id(), 1);
    assert_eq!(m.start_time(), T0);
}

// NET-002
#[test]
fn enabling_counts_tokens() {
    let net = example::net();
    let m = start(&net);
    let enabled: Vec<usize> = (0..net.transition_count())
        .filter(|&t| m.is_enabled(&net, t))
        .collect();
    assert_eq!(enabled, vec![SPLIT]);
    assert!(!m.is_enabled(&net, 99));
    assert!(m.lowest_binding(&net, JOIN).is_none());

    let mut m = m;
    let b = m.lowest_binding(&net, SPLIT).unwrap();
    m.fire(&net, SPLIT, b).unwrap();
    let enabled: Vec<usize> = (0..net.transition_count())
        .filter(|&t| m.is_enabled(&net, t))
        .collect();
    assert_eq!(enabled, vec![WORK, DIVIDE]);
}

// NET-003, NET-005
#[test]
fn firing_consumes_the_binding_and_issues_fresh_ids() {
    let net = example::net();
    let mut m = start(&net);
    let b = m.lowest_binding(&net, SPLIT).unwrap();
    let f = m.fire(&net, SPLIT, b).unwrap();
    assert_eq!(
        f.produced,
        vec![
            Token {
                id: 1,
                place: 1,
                time: T0
            },
            Token {
                id: 2,
                place: 2,
                time: T0
            }
        ]
    );
    assert_eq!(place(&m, example::START), Vec::<u64>::new());
    assert_eq!(m.next_id(), 3);

    let b = m.lowest_binding(&net, DIVIDE).unwrap();
    let f = m.fire(&net, DIVIDE, b).unwrap();
    assert_eq!(
        f.produced,
        vec![
            Token {
                id: 3,
                place: 4,
                time: T0
            },
            Token {
                id: 4,
                place: 4,
                time: T0
            }
        ]
    );
    assert_eq!(
        m.token_slice().iter().map(|k| k.id).collect::<Vec<_>>(),
        vec![2, 3, 4]
    );
}

// NET-003
#[test]
fn firing_without_enabling_binding_fails_and_keeps_the_marking() {
    let net = example::net();
    let mut m = start(&net);
    let before = place(&m, example::START);
    let wrong = [
        (JOIN, vec![vec![], vec![], vec![0], vec![0], vec![], vec![]]),
        (SPLIT, vec![vec![7], vec![], vec![], vec![], vec![], vec![]]),
        (
            SPLIT,
            vec![vec![0, 0], vec![], vec![], vec![], vec![], vec![]],
        ),
        (SPLIT, vec![vec![], vec![0], vec![], vec![], vec![], vec![]]),
        (SPLIT, vec![vec![0]]),
        (17, vec![vec![0], vec![], vec![], vec![], vec![], vec![]]),
    ];
    for (t, consumed) in wrong {
        assert_eq!(
            m.fire(&net, t, Binding { consumed }),
            Err(FireError::NotEnabled)
        );
        assert_eq!(place(&m, example::START), before);
        assert_eq!(m.next_id(), 1);
    }
}

// NET-004
#[test]
fn firing_is_deterministic_and_ignores_binding_order() {
    let net = example::net();
    let mut m1 = start(&net);
    let mut m2 = start(&net);
    for m in [&mut m1, &mut m2] {
        for t in [SPLIT, DIVIDE] {
            let b = m.lowest_binding(&net, t).unwrap();
            m.fire(&net, t, b).unwrap();
        }
    }
    let f1 = m1.fire(
        &net,
        MERGE,
        Binding {
            consumed: vec![vec![], vec![], vec![], vec![], vec![3, 4], vec![]],
        },
    );
    let f2 = m2.fire(
        &net,
        MERGE,
        Binding {
            consumed: vec![vec![], vec![], vec![], vec![], vec![4, 3], vec![]],
        },
    );
    assert_eq!(f1.unwrap().produced, f2.unwrap().produced);
    assert_eq!(m1, m2);
}

// FIRE-004
#[test]
fn replay_of_the_journal_yields_the_live_marking() {
    let net = example::net();
    let mut m = start(&net);
    let mut journal = Vec::new();
    run(&net, &mut m, &mut journal);
    assert_eq!(place(&m, example::DONE).len(), 1);
    assert_eq!(m.token_slice().len(), 1);
    let replayed = Marking::replay(&net, &example::initial_counts(), T0, &journal).unwrap();
    assert_eq!(replayed, m);
}

// FIRE-004
#[test]
fn replay_rejects_a_journal_that_does_not_fit() {
    let net = example::net();
    let entry = |transition, consumed| JournalEntry::Fire {
        transition,
        binding: Binding { consumed },
    };
    let journal = vec![
        entry(SPLIT, vec![vec![0], vec![], vec![], vec![], vec![], vec![]]),
        entry(JOIN, vec![vec![], vec![], vec![2], vec![1], vec![], vec![]]),
    ];
    assert_eq!(
        Marking::replay(&net, &example::initial_counts(), T0, &journal),
        Err(ReplayError::DoesNotFit { index: 1 })
    );
    assert_eq!(
        Marking::replay(&net, &[1], T0, &journal),
        Err(ReplayError::WrongNet)
    );
}

#[test]
fn ids_exhausted_is_an_error() {
    let net = example::net();
    let tokens = vec![Token {
        id: u64::MAX - 1,
        place: example::START,
        time: T0,
    }];
    let mut m = Marking::from_parts(&net, tokens, T0, u64::MAX).unwrap();
    let b = m.lowest_binding(&net, SPLIT).unwrap();
    assert_eq!(m.fire(&net, SPLIT, b), Err(FireError::IdsExhausted));
    assert_eq!(m.next_id(), u64::MAX);
}

#[test]
fn constructors_check_their_input() {
    let bad = vec![Transition {
        pre: vec![1],
        post: vec![0, 1],
        requests: vec![],
        withdraw: vec![],
    }];
    assert_eq!(
        Net::new(2, vec![], bad).unwrap_err(),
        NetError::WeightCount { transition: 0 }
    );
    let net = example::net();
    assert_eq!(
        Marking::initial(&net, &[1, 0], T0).unwrap_err(),
        MarkingError::WrongNet
    );
    let token = |id, place| Token {
        id,
        place,
        time: T0,
    };
    let unsorted = vec![token(2, 0), token(1, 0)];
    assert_eq!(
        Marking::from_parts(&net, unsorted, T0, 3).unwrap_err(),
        MarkingError::Malformed
    );
    let too_high = vec![token(3, 0)];
    assert_eq!(
        Marking::from_parts(&net, too_high, T0, 3).unwrap_err(),
        MarkingError::Malformed
    );
    let no_place = vec![token(0, 6)];
    assert_eq!(
        Marking::from_parts(&net, no_place, T0, 3).unwrap_err(),
        MarkingError::Malformed
    );
}

// ---- Inbox places, requests and timestamps ----

/// A net with an effect and a timer. Places: 0 `start`, 1 `waiting`, 2 `result`, 3 `failure`, 4 `timeout`, 5 `done`;
/// the places 2, 3 and 4 are inbox places. Transitions:
///
/// | Transition | Consumes | Produces | Requests |
/// |---|---|---|---|
/// | 0 `ask` | `start` | `waiting` | effect (`result`, `failure`), timer (`timeout`, 1000) |
/// | 1 `accept` | `waiting`, `result` | `done` | |
/// | 2 `fail` | `waiting`, `failure` | `done` | |
/// | 3 `expire` | `waiting`, `timeout` | `done` | |
mod effects {
    use super::*;

    pub const START: usize = 0;
    pub const WAITING: usize = 1;
    pub const RESULT: usize = 2;
    pub const FAILURE: usize = 3;
    pub const TIMEOUT: usize = 4;
    pub const DONE: usize = 5;
    pub const ASK: usize = 0;
    pub const ACCEPT: usize = 1;
    pub const FAIL: usize = 2;
    pub const EXPIRE: usize = 3;
    pub const DURATION: u64 = 1000;

    pub fn only(p: usize) -> Vec<usize> {
        (0..6).map(|q| usize::from(q == p)).collect()
    }

    pub fn these(ps: &[usize]) -> Vec<usize> {
        (0..6).map(|q| usize::from(ps.contains(&q))).collect()
    }

    pub fn transitions() -> Vec<Transition> {
        let t = |pre, post, requests| Transition {
            pre,
            post,
            requests,
            withdraw: vec![],
        };
        vec![
            t(
                only(START),
                only(WAITING),
                vec![
                    Request::Effect {
                        result: RESULT,
                        failure: FAILURE,
                    },
                    Request::Timer {
                        place: TIMEOUT,
                        duration: DURATION,
                    },
                ],
            ),
            t(these(&[WAITING, RESULT]), only(DONE), vec![]),
            t(these(&[WAITING, FAILURE]), only(DONE), vec![]),
            t(these(&[WAITING, TIMEOUT]), only(DONE), vec![]),
        ]
    }

    pub fn net() -> Net {
        Net::new(6, vec![RESULT, FAILURE, TIMEOUT], transitions()).unwrap()
    }

    pub fn counts() -> Vec<usize> {
        only(START)
    }
}

fn fire_lowest(net: &Net, m: &mut Marking, t: usize) -> getriebe_core::net::Firing {
    let b = m.lowest_binding(net, t).unwrap();
    m.fire(net, t, b).unwrap()
}

// NET-006, NET-007
#[test]
fn net_checks_inbox_places_and_requests() {
    use effects::*;
    let net = net();
    assert!(net.is_inbox(RESULT) && net.is_inbox(TIMEOUT));
    assert!(!net.is_inbox(WAITING) && !net.is_inbox(99));
    assert_eq!(
        Net::new(6, vec![RESULT, 6], transitions()).unwrap_err(),
        NetError::InboxPlace { index: 1 }
    );
    assert_eq!(
        Net::new(6, vec![RESULT, FAILURE, TIMEOUT, DONE], transitions()).unwrap_err(),
        NetError::ArcIntoInbox {
            transition: 1,
            place: DONE
        }
    );
    let with_request = |r| {
        let mut ts = transitions();
        ts[FAIL].requests = vec![r];
        Net::new(6, vec![RESULT, FAILURE, TIMEOUT], ts).unwrap_err()
    };
    let bad = NetError::Request {
        transition: FAIL,
        index: 0,
    };
    assert_eq!(
        with_request(Request::Effect {
            result: DONE,
            failure: FAILURE
        }),
        bad
    );
    assert_eq!(
        with_request(Request::Effect {
            result: RESULT,
            failure: RESULT
        }),
        bad
    );
    assert_eq!(
        with_request(Request::Timer {
            place: WAITING,
            duration: 1
        }),
        bad
    );
}

// NET-007, NET-008
#[test]
fn firing_hands_over_one_output_per_request_in_order() {
    use effects::*;
    let net = net();
    let mut m = Marking::initial(&net, &counts(), T0).unwrap();
    let f = fire_lowest(&net, &mut m, ASK);
    assert_eq!(
        f.outputs,
        vec![
            Output::Effect {
                index: 0,
                result: RESULT,
                failure: FAILURE
            },
            Output::Timer {
                index: 1,
                place: TIMEOUT,
                deadline: T0 + DURATION
            },
        ]
    );
    assert_eq!(
        f.produced,
        vec![Token {
            id: 1,
            place: WAITING,
            time: T0
        }]
    );
    m.write_inbox(&net, TIMEOUT, T0 + DURATION).unwrap();
    let f = fire_lowest(&net, &mut m, EXPIRE);
    assert!(f.outputs.is_empty());
}

// NET-009, NET-005, NET-008
#[test]
fn inbox_write_adds_one_token_and_the_firing_takes_the_latest_time() {
    use effects::*;
    let net = net();
    let mut m = Marking::initial(&net, &counts(), T0).unwrap();
    fire_lowest(&net, &mut m, ASK);
    assert!(!m.is_enabled(&net, ACCEPT));
    let w = m.write_inbox(&net, RESULT, T0 + 150).unwrap();
    assert_eq!(
        w.token,
        Token {
            id: 2,
            place: RESULT,
            time: T0 + 150
        }
    );
    assert_eq!(
        w.entry,
        JournalEntry::Inbox {
            place: RESULT,
            time: T0 + 150
        }
    );
    assert_eq!(m.next_id(), 3);
    let f = fire_lowest(&net, &mut m, ACCEPT);
    assert_eq!(
        f.produced,
        vec![Token {
            id: 3,
            place: DONE,
            time: T0 + 150
        }]
    );
}

// NET-008
#[test]
fn a_firing_without_inputs_takes_the_start_time() {
    let ts = vec![Transition {
        pre: vec![0, 0],
        post: vec![1, 0],
        requests: vec![Request::Timer {
            place: 1,
            duration: 5,
        }],
        withdraw: vec![],
    }];
    let net = Net::new(2, vec![1], ts).unwrap();
    let mut m = Marking::initial(&net, &[0, 0], T0).unwrap();
    m.write_inbox(&net, 1, T0 + 50).unwrap();
    let f = fire_lowest(&net, &mut m, 0);
    assert_eq!(f.produced[0].time, T0);
    assert_eq!(
        f.outputs,
        vec![Output::Timer {
            index: 0,
            place: 1,
            deadline: T0 + 5
        }]
    );
}

// NET-009
#[test]
fn writing_into_a_place_that_is_not_an_inbox_place_fails() {
    use effects::*;
    let net = net();
    let mut m = Marking::initial(&net, &counts(), T0).unwrap();
    for p in [START, WAITING, DONE, 6, 99] {
        assert_eq!(m.write_inbox(&net, p, T0), Err(InboxError::NotInbox));
    }
    let small = Net::new(2, vec![1], vec![]).unwrap();
    let mut other = Marking::initial(&small, &[0, 0], T0).unwrap();
    assert_eq!(
        other.write_inbox(&net, RESULT, T0),
        Err(InboxError::NotInbox)
    );
    assert_eq!(m.token_slice().len(), 1);
    assert_eq!(m.next_id(), 1);
}

// NET-008
#[test]
fn overflowing_deadlines_and_ids_are_errors() {
    use effects::*;
    let net = net();
    let late = u64::MAX - DURATION + 1;
    let mut m = Marking::initial(&net, &counts(), late).unwrap();
    let b = m.lowest_binding(&net, ASK).unwrap();
    assert_eq!(m.fire(&net, ASK, b), Err(FireError::DeadlineOverflow));
    assert_eq!(m.next_id(), 1);
    assert_eq!(place(&m, START), vec![0]);

    let tokens = vec![Token {
        id: u64::MAX - 1,
        place: WAITING,
        time: T0,
    }];
    let mut m = Marking::from_parts(&net, tokens, T0, u64::MAX).unwrap();
    assert_eq!(
        m.write_inbox(&net, RESULT, T0),
        Err(InboxError::IdsExhausted)
    );
    assert_eq!(m.next_id(), u64::MAX);
}

// NET-004, NET-007
#[test]
fn outputs_do_not_depend_on_binding_order() {
    let ts = vec![Transition {
        pre: vec![2, 0],
        post: vec![0, 0],
        requests: vec![Request::Timer {
            place: 1,
            duration: 7,
        }],
        withdraw: vec![],
    }];
    let net = Net::new(2, vec![1], ts).unwrap();
    let tokens = vec![
        Token {
            id: 0,
            place: 0,
            time: T0 + 30,
        },
        Token {
            id: 1,
            place: 0,
            time: T0 + 10,
        },
    ];
    let mut outputs = Vec::new();
    for consumed in [vec![vec![0, 1], vec![]], vec![vec![1, 0], vec![]]] {
        let mut m = Marking::from_parts(&net, tokens.clone(), T0, 2).unwrap();
        outputs.push(m.fire(&net, 0, Binding { consumed }).unwrap().outputs);
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(
        outputs[0],
        vec![Output::Timer {
            index: 0,
            place: 1,
            deadline: T0 + 37
        }]
    );
}

// FIRE-004, NET-009
#[test]
fn replay_over_firings_and_inbox_tokens_yields_the_live_marking() {
    use effects::*;
    let net = net();
    let mut m = Marking::initial(&net, &counts(), T0).unwrap();
    let mut journal = vec![fire_lowest(&net, &mut m, ASK).entry];
    journal.push(m.write_inbox(&net, TIMEOUT, T0 + DURATION).unwrap().entry);
    journal.push(m.write_inbox(&net, RESULT, T0 + 2000).unwrap().entry);
    journal.push(fire_lowest(&net, &mut m, EXPIRE).entry);
    assert_eq!(place(&m, DONE), vec![4]);
    assert_eq!(place(&m, RESULT), vec![3]);
    let replayed = Marking::replay(&net, &counts(), T0, &journal).unwrap();
    assert_eq!(replayed, m);
    assert_ne!(
        Marking::replay(&net, &counts(), T0 + 1, &journal).unwrap(),
        m
    );
}

// FIRE-004
#[test]
fn replay_rejects_an_inbox_entry_for_another_place() {
    use effects::*;
    let net = net();
    let journal = vec![
        JournalEntry::Inbox {
            place: RESULT,
            time: T0,
        },
        JournalEntry::Inbox {
            place: WAITING,
            time: T0,
        },
    ];
    assert_eq!(
        Marking::replay(&net, &counts(), T0, &journal),
        Err(ReplayError::DoesNotFit { index: 1 })
    );
}

// FIRE-004
#[test]
fn replay_rejects_an_inbox_entry_for_a_place_out_of_range() {
    use effects::*;
    let journal = vec![JournalEntry::Inbox {
        place: 99,
        time: T0,
    }];
    assert_eq!(
        Marking::replay(&net(), &counts(), T0, &journal),
        Err(ReplayError::DoesNotFit { index: 0 })
    );
}

/// A race between two timers, as at an event-based gateway: `GATE` asks for both timers, and whichever branch takes
/// its timer withdraws the place of the other one.
mod race {
    use super::*;

    pub const START: usize = 0;
    pub const WAITING: usize = 1;
    pub const TIMER_A: usize = 2;
    pub const TIMER_B: usize = 3;
    pub const DONE_A: usize = 4;
    pub const DONE_B: usize = 5;

    pub const GATE: usize = 0;
    pub const TAKE_A: usize = 1;
    pub const TAKE_B: usize = 2;

    fn places(ps: &[usize]) -> Vec<usize> {
        let mut v = vec![0; 6];
        for &p in ps {
            v[p] = 1;
        }
        v
    }

    pub fn transitions() -> Vec<Transition> {
        vec![
            Transition {
                pre: places(&[START]),
                post: places(&[WAITING]),
                requests: vec![
                    Request::Timer {
                        place: TIMER_A,
                        duration: 10,
                    },
                    Request::Timer {
                        place: TIMER_B,
                        duration: 20,
                    },
                ],
                withdraw: vec![],
            },
            Transition {
                pre: places(&[WAITING, TIMER_A]),
                post: places(&[DONE_A]),
                requests: vec![],
                withdraw: vec![TIMER_B],
            },
            Transition {
                pre: places(&[WAITING, TIMER_B]),
                post: places(&[DONE_B]),
                requests: vec![],
                withdraw: vec![TIMER_A],
            },
        ]
    }

    pub fn net() -> Net {
        Net::new(6, vec![TIMER_A, TIMER_B], transitions()).unwrap()
    }

    pub fn counts() -> Vec<usize> {
        places(&[START])
    }
}

// NET-010, FIRE-004
#[test]
fn withdraw_empties_the_named_inbox_places() {
    use race::*;
    let net = net();
    let mut m = Marking::initial(&net, &counts(), T0).unwrap();
    let mut journal = vec![fire_lowest(&net, &mut m, GATE).entry];
    for (p, time) in [(TIMER_B, T0 + 20), (TIMER_A, T0 + 10), (TIMER_B, T0 + 25)] {
        journal.push(m.write_inbox(&net, p, time).unwrap().entry);
    }
    assert_eq!(place(&m, TIMER_B), vec![2, 4]);
    let f = fire_lowest(&net, &mut m, TAKE_A);
    assert_eq!(
        f.withdrawn,
        vec![
            Token {
                id: 2,
                place: TIMER_B,
                time: T0 + 20
            },
            Token {
                id: 4,
                place: TIMER_B,
                time: T0 + 25
            }
        ]
    );
    // The time of the firing comes from the consumed tokens only, and withdrawing issues no id.
    assert_eq!(
        f.produced,
        vec![Token {
            id: 5,
            place: DONE_A,
            time: T0 + 10
        }]
    );
    assert!(f.outputs.is_empty());
    assert_eq!(m.next_id(), 6);
    assert!(place(&m, TIMER_A).is_empty() && place(&m, TIMER_B).is_empty());
    assert_eq!(place(&m, DONE_A), vec![5]);
    assert!(!m.is_enabled(&net, TAKE_B));
    journal.push(f.entry);
    // Replay empties the place again.
    let r = Marking::replay(&net, &counts(), T0, &journal).unwrap();
    assert_eq!(r, m);
}

// NET-010
#[test]
fn withdrawing_an_empty_place_removes_nothing() {
    use race::*;
    let net = net();
    let mut m = Marking::initial(&net, &counts(), T0).unwrap();
    fire_lowest(&net, &mut m, GATE);
    m.write_inbox(&net, TIMER_A, T0 + 10).unwrap();
    let f = fire_lowest(&net, &mut m, TAKE_A);
    assert!(f.withdrawn.is_empty());
    assert_eq!(m.token_slice().len(), 1);
    assert_eq!(place(&m, DONE_A), vec![3]);
}

// NET-010
#[test]
fn a_withdrawn_place_that_is_also_an_input_reports_only_the_unconsumed_tokens() {
    let ts = vec![Transition {
        pre: vec![1, 0],
        post: vec![0, 1],
        requests: vec![],
        withdraw: vec![0],
    }];
    let net = Net::new(2, vec![0], ts).unwrap();
    let mut m = Marking::initial(&net, &[0, 0], T0).unwrap();
    for time in [T0 + 3, T0 + 1, T0 + 2] {
        m.write_inbox(&net, 0, time).unwrap();
    }
    let b = Binding {
        consumed: vec![vec![1], vec![]],
    };
    let f = m.fire(&net, 0, b).unwrap();
    assert_eq!(
        f.withdrawn,
        vec![
            Token {
                id: 0,
                place: 0,
                time: T0 + 3
            },
            Token {
                id: 2,
                place: 0,
                time: T0 + 2
            }
        ]
    );
    assert_eq!(
        m.token_slice(),
        &[Token {
            id: 3,
            place: 1,
            time: T0 + 1
        }]
    );
}

// NET-010
#[test]
fn net_checks_withdrawn_places() {
    use race::*;
    let with_withdraw = |t: usize, ws: Vec<usize>| {
        let mut ts = transitions();
        ts[t].withdraw = ws;
        Net::new(6, vec![TIMER_A, TIMER_B], ts).map(|_| ())
    };
    let bad = |transition, index| Err(NetError::Withdraw { transition, index });
    // Not a place at all, or a place that the transition has an arc into (NET-010 for ordinary places).
    assert_eq!(with_withdraw(TAKE_A, vec![TIMER_B, DONE_A]), bad(TAKE_A, 1));
    assert_eq!(with_withdraw(TAKE_A, vec![6]), bad(TAKE_A, 0));
    // An ordinary place without an arc from the transition is fine, mixed with inbox places or alone.
    assert_eq!(with_withdraw(TAKE_A, vec![TIMER_B, DONE_B]), Ok(()));
    assert_eq!(with_withdraw(TAKE_A, vec![DONE_B]), Ok(()));
    // Listed twice.
    assert_eq!(
        with_withdraw(TAKE_A, vec![TIMER_B, TIMER_B]),
        bad(TAKE_A, 1)
    );
    // A place that a request of the same transition answers into.
    assert_eq!(with_withdraw(GATE, vec![TIMER_A]), bad(GATE, 0));
    assert_eq!(with_withdraw(GATE, vec![TIMER_B]), bad(GATE, 0));
    // Both timer places, and its own input place, are fine for a transition without requests.
    assert_eq!(with_withdraw(TAKE_A, vec![TIMER_A, TIMER_B]), Ok(()));
    // The result and the failure place of an effect of the same transition.
    let effect = |ws: Vec<usize>| {
        let ts = vec![Transition {
            pre: vec![1, 0, 0],
            post: vec![0, 0, 0],
            requests: vec![Request::Effect {
                result: 1,
                failure: 2,
            }],
            withdraw: ws,
        }];
        Net::new(3, vec![1, 2], ts).map(|_| ())
    };
    assert_eq!(effect(vec![1]), bad(0, 0));
    assert_eq!(effect(vec![2]), bad(0, 0));
    assert_eq!(effect(vec![]), Ok(()));
}

/// A scope: `A` and `B` are the places of a scope, `LATE` an inbox place that belongs to it, `OTHER` lies outside.
/// `CANCEL` resets all three scope places, `REFILL` moves a token from `OTHER` into `A`.
mod scope {
    use super::*;

    pub const TRIGGER: usize = 0;
    pub const A: usize = 1;
    pub const B: usize = 2;
    pub const OTHER: usize = 3;
    pub const DONE: usize = 4;
    pub const LATE: usize = 5;

    pub const CANCEL: usize = 0;
    pub const REFILL: usize = 1;

    fn places(ps: &[usize]) -> Vec<usize> {
        let mut v = vec![0; 6];
        for &p in ps {
            v[p] = 1;
        }
        v
    }

    pub fn net() -> Net {
        let ts = vec![
            Transition {
                pre: places(&[TRIGGER]),
                post: places(&[DONE]),
                requests: vec![],
                withdraw: vec![A, B, LATE],
            },
            Transition {
                pre: places(&[OTHER]),
                post: places(&[A]),
                requests: vec![],
                withdraw: vec![],
            },
        ];
        Net::new(6, vec![LATE], ts).unwrap()
    }

    pub fn counts() -> Vec<usize> {
        let mut v = places(&[TRIGGER, B, OTHER]);
        v[A] = 2;
        v
    }
}

// NET-010, NET-011, FIRE-004
#[test]
fn a_reset_empties_ordinary_places_and_leaves_the_others() {
    use scope::*;
    let net = net();
    let mut m = Marking::initial(&net, &counts(), T0).unwrap();
    // Ids are issued place by place: TRIGGER 0, A 1 and 2, B 3, OTHER 4.
    let mut journal = vec![];
    journal.push(m.write_inbox(&net, LATE, T0 + 7).unwrap().entry);
    assert_eq!(m.next_id(), 6);
    let before = m.token_slice().len();
    let f = fire_lowest(&net, &mut m, CANCEL);
    journal.push(f.entry.clone());
    let token = |id, place, time| Token { id, place, time };
    // The reset tokens are reported in id order with their timestamps, whatever place they were in.
    assert_eq!(
        f.withdrawn,
        vec![
            token(1, A, T0),
            token(2, A, T0),
            token(3, B, T0),
            token(5, LATE, T0 + 7)
        ]
    );
    // The firing consumed one token and produced one; the reset only removed.
    assert_eq!(f.produced, vec![token(6, DONE, T0)]);
    assert!(place(&m, A).is_empty() && place(&m, B).is_empty() && place(&m, LATE).is_empty());
    assert_eq!(place(&m, OTHER), vec![4]);
    assert_eq!(place(&m, DONE), vec![6]);
    assert_eq!(m.token_slice().len(), 2);
    assert!(m.token_slice().len() <= before + f.produced.len());
    // The ids of the removed tokens stay used: the next token is a new one.
    assert_eq!(m.next_id(), 7);
    let g = fire_lowest(&net, &mut m, REFILL);
    journal.push(g.entry.clone());
    assert_eq!(g.produced, vec![token(7, A, T0)]);
    assert!(g.withdrawn.is_empty());
    // Replay repeats the reset.
    let r = Marking::replay(&net, &counts(), T0, &journal).unwrap();
    assert_eq!(r, m);
}

// NET-011
#[test]
fn a_transition_without_reset_places_fires_as_before() {
    use scope::*;
    let net = net();
    let mut m = Marking::initial(&net, &counts(), T0).unwrap();
    let f = fire_lowest(&net, &mut m, REFILL);
    assert!(f.withdrawn.is_empty());
    assert_eq!(place(&m, A), vec![1, 2, 5]);
    assert_eq!(place(&m, B), vec![3]);
    assert_eq!(place(&m, TRIGGER), vec![0]);
}

// NET-010
#[test]
fn a_reset_of_an_empty_scope_removes_nothing() {
    use scope::*;
    let net = net();
    let counts = vec![1, 0, 0, 0, 0, 0];
    let mut m = Marking::initial(&net, &counts, T0).unwrap();
    let f = fire_lowest(&net, &mut m, CANCEL);
    assert!(f.withdrawn.is_empty());
    assert_eq!(place(&m, DONE), vec![1]);
}

// NET-010
#[test]
fn an_ordinary_reset_place_that_is_also_an_input_reports_only_the_unconsumed_tokens() {
    let ts = vec![Transition {
        pre: vec![1, 0],
        post: vec![0, 1],
        requests: vec![],
        withdraw: vec![0],
    }];
    let net = Net::new(2, vec![], ts).unwrap();
    let mut m = Marking::initial(&net, &[3, 0], T0).unwrap();
    let b = Binding {
        consumed: vec![vec![1], vec![]],
    };
    let f = m.fire(&net, 0, b).unwrap();
    assert_eq!(
        f.withdrawn,
        vec![
            Token {
                id: 0,
                place: 0,
                time: T0
            },
            Token {
                id: 2,
                place: 0,
                time: T0
            }
        ]
    );
    assert_eq!(place(&m, 0), Vec::<u64>::new());
    assert_eq!(place(&m, 1), vec![3]);
}

// NET-010, NET-011, FIRE-004: a reset place that is an input with weight 2 and is fed by another transition; replay
// repeats the reset and a later firing may fill the place again.
#[test]
fn a_reset_place_may_be_fed_by_another_transition_and_replay_repeats_the_reset() {
    // Places: 0 is reset by transition 0 (and consumes two tokens from it), 1 is a source, 2 a sink.
    let ts = vec![
        Transition {
            pre: vec![2, 0, 0],
            post: vec![0, 0, 1],
            requests: vec![],
            withdraw: vec![0],
        },
        Transition {
            pre: vec![0, 1, 0],
            post: vec![1, 0, 0],
            requests: vec![],
            withdraw: vec![],
        },
    ];
    let net = Net::new(3, vec![], ts).unwrap();
    let counts = [4, 1, 0];
    let mut m = Marking::initial(&net, &counts, T0).unwrap();
    let b = Binding {
        consumed: vec![vec![3, 1], vec![], vec![]],
    };
    let f = m.fire(&net, 0, b).unwrap();
    let mut journal = vec![f.entry.clone()];
    // Two tokens consumed, the other two removed by the reset; the sink gets a new token with a new id.
    assert_eq!(
        f.withdrawn.iter().map(|k| k.id).collect::<Vec<_>>(),
        vec![0, 2]
    );
    assert!(place(&m, 0).is_empty());
    assert_eq!(place(&m, 2), vec![5]);
    // The other transition fills the reset place again; the id is a new one.
    let g = m.fire(&net, 1, m.lowest_binding(&net, 1).unwrap()).unwrap();
    journal.push(g.entry);
    assert_eq!(place(&m, 0), vec![6]);
    assert_eq!(Marking::replay(&net, &counts, T0, &journal).unwrap(), m);
}
