//! Tests of the executable net core on the example net. The contracts are proven by `scripts/verify.sh`; these tests
//! check the plain build and document the behaviour.

use statur_core::example;
use statur_core::net::{
    Binding, FireError, JournalEntry, Marking, MarkingError, Net, NetError, ReplayError, Token,
    Transition,
};

const SPLIT: usize = 0;
const WORK: usize = 1;
const DIVIDE: usize = 2;
const MERGE: usize = 3;
const JOIN: usize = 4;

fn start(net: &Net) -> Marking {
    Marking::initial(net, &example::initial_counts()).unwrap()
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
            place: example::START
        }]
    );
    assert_eq!(m.next_id(), 1);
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
        vec![Token { id: 1, place: 1 }, Token { id: 2, place: 2 }]
    );
    assert_eq!(place(&m, example::START), Vec::<u64>::new());
    assert_eq!(m.next_id(), 3);

    let b = m.lowest_binding(&net, DIVIDE).unwrap();
    let f = m.fire(&net, DIVIDE, b).unwrap();
    assert_eq!(
        f.produced,
        vec![Token { id: 3, place: 4 }, Token { id: 4, place: 4 }]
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
    let replayed = Marking::replay(&net, &example::initial_counts(), &journal).unwrap();
    assert_eq!(replayed, m);
}

// FIRE-004
#[test]
fn replay_rejects_a_journal_that_does_not_fit() {
    let net = example::net();
    let entry = |transition, consumed| JournalEntry {
        transition,
        binding: Binding { consumed },
    };
    let journal = vec![
        entry(SPLIT, vec![vec![0], vec![], vec![], vec![], vec![], vec![]]),
        entry(JOIN, vec![vec![], vec![], vec![2], vec![1], vec![], vec![]]),
    ];
    assert_eq!(
        Marking::replay(&net, &example::initial_counts(), &journal),
        Err(ReplayError::NotEnabled { index: 1 })
    );
    assert_eq!(
        Marking::replay(&net, &[1], &journal),
        Err(ReplayError::WrongNet)
    );
}

#[test]
fn ids_exhausted_is_an_error() {
    let net = example::net();
    let tokens = vec![Token {
        id: u64::MAX - 1,
        place: example::START,
    }];
    let mut m = Marking::from_parts(&net, tokens, u64::MAX).unwrap();
    let b = m.lowest_binding(&net, SPLIT).unwrap();
    assert_eq!(m.fire(&net, SPLIT, b), Err(FireError::IdsExhausted));
    assert_eq!(m.next_id(), u64::MAX);
}

#[test]
fn constructors_check_their_input() {
    let bad = vec![Transition {
        pre: vec![1],
        post: vec![0, 1],
    }];
    assert_eq!(
        Net::new(2, bad).unwrap_err(),
        NetError::WeightCount { transition: 0 }
    );
    let net = example::net();
    assert_eq!(
        Marking::initial(&net, &[1, 0]).unwrap_err(),
        MarkingError::WrongNet
    );
    let unsorted = vec![Token { id: 2, place: 0 }, Token { id: 1, place: 0 }];
    assert_eq!(
        Marking::from_parts(&net, unsorted, 3).unwrap_err(),
        MarkingError::Malformed
    );
    let too_high = vec![Token { id: 3, place: 0 }];
    assert_eq!(
        Marking::from_parts(&net, too_high, 3).unwrap_err(),
        MarkingError::Malformed
    );
    let no_place = vec![Token { id: 0, place: 6 }];
    assert_eq!(
        Marking::from_parts(&net, no_place, 3).unwrap_err(),
        MarkingError::Malformed
    );
}
