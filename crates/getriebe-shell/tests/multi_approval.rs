//! Main example 3, multi-approval: the acceptance test of milestone 6 (`docs/roadmap.md`), on the engine. The file
//! `examples/main/multi-approval.getriebe` is compiled and deployed on the engine over the embedded store, with fake
//! handlers. The claim: with three reviewers two approvals are enough; the third review is still carried out, its token
//! is consumed with the last `late` token, and the order is complete only after it, with no token left. With two
//! reviewers both approvals are needed. The number of reviewers is known only when the order starts, two to five; a
//! range that starts below the two approvals that the join waits for is rejected when the model is compiled. Every run
//! ends with `driver::check`, which replays the journal through the reference stepper and checks every firing against
//! the stored description. The crash points around the join are in `multi_approval_crash.rs`, the model check in
//! `crates/getriebe-check/tests/joins.rs` (`main_example_3_is_sound`).

mod common;
mod example;

use example::{Example, answers, data, input};
use getriebe_compiler::{Code, Source, compile};
use getriebe_shell::handler::{Fake, Handlers};
use getriebe_store::{Data, InstanceId, Value};

const SOURCE: &str = include_str!("../../../examples/main/multi-approval.getriebe");
const PROCESS: &str = "order_multi_approval";

/// The total of the order, an input of every review.
const TOTAL: i64 = 25_000;
/// The number of copies the translation builds: the upper bound of the range of `reviewers`.
const COPIES: i64 = 5;

/// The fake handlers: the reviews are held, so that the test decides the order in which they report; the release
/// answers at once.
struct Fakes {
    review: Fake,
    release: Fake,
}

impl Fakes {
    fn new() -> Fakes {
        Fakes {
            review: Fake::hanging(),
            release: answers(Data::new()),
        }
    }

    fn handlers(&self) -> Handlers {
        Handlers::new()
            .with("review", self.review.clone())
            .with("release", self.release.clone())
    }
}

/// Deploys the process and places an order with `reviewers` reviewers; returns once every review is with its handler.
fn place(name: &str, fakes: &Fakes, reviewers: i64) -> (Example, InstanceId) {
    let mut ex = Example::start(
        name,
        &[("main/multi-approval.getriebe", SOURCE)],
        fakes.handlers(),
    );
    let id = ex.create(
        PROCESS,
        &[
            ("total", Value::Int(TOTAL)),
            ("reviewers", Value::Int(reviewers)),
        ],
    );
    let n = reviewers as usize;
    ex.settle_holding(&[(&fakes.review, n)], n);
    (ex, id)
}

/// Lets the review of the reviewer with index `index` report its approval and waits until the engine has taken it;
/// `left` reviews are then still with their handler.
fn approve(ex: &mut Example, fakes: &Fakes, index: i64, left: usize) {
    let calls = fakes.review.calls();
    let (_, reply) = calls
        .iter()
        .find(|(call, _)| input(call, "index") == Some(Value::Int(index)))
        .unwrap_or_else(|| panic!("no review with index {index}"));
    reply.result(data(&[("approved", Value::Bool(true))]));
    let n = calls.len();
    ex.settle_holding(&[(&fakes.review, n)], left);
}

/// How often instance `id` fired transition `name`.
fn count(ex: &mut Example, id: InstanceId, name: &str) -> usize {
    ex.fired(id).iter().filter(|t| *t == name).count()
}

/// The places of the tokens of instance `id`, sorted.
fn sorted_places(ex: &mut Example, id: InstanceId) -> Vec<String> {
    let mut places = ex.places(id);
    places.sort();
    places
}

/// Every order of the elements of `items`.
fn orders(items: &[i64]) -> Vec<Vec<i64>> {
    if items.is_empty() {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for (i, &first) in items.iter().enumerate() {
        let mut rest = items.to_vec();
        rest.remove(i);
        for mut order in orders(&rest) {
            order.insert(0, first);
            all.push(order);
        }
    }
    all
}

/// Runs an order with `reviewers` reviewers whose approvals arrive in the order `arrival` (their indexes), and checks
/// the claim after every approval: the order is released with the second approval and not before, the reviews after it
/// are still carried out, and the order is complete only after the last one, with no token and no open entry left.
fn run(name: &str, reviewers: i64, arrival: &[i64]) {
    let fakes = Fakes::new();
    let (mut ex, id) = place(name, &fakes, reviewers);
    let n = reviewers as usize;

    // Every reviewer gets the total and its own index, under the names of the model, and nothing else (FIRE-010,
    // DATA-009); the copies above the number of reviewers are skipped and get no call (TRANS-030).
    let calls = fakes.review.calls();
    let mut indexes: Vec<Option<Value>> = calls.iter().map(|(c, _)| input(c, "index")).collect();
    indexes.sort();
    assert_eq!(
        indexes,
        (1..=reviewers)
            .map(|k| Some(Value::Int(k)))
            .collect::<Vec<_>>()
    );
    for (call, _) in &calls {
        assert_eq!(
            call.inputs.keys().collect::<Vec<_>>(),
            ["index", "total"],
            "{call:?}"
        );
        assert_eq!(input(call, "total"), Some(Value::Int(TOTAL)));
    }
    for k in 1..=COPIES {
        let skip = format!("review.{k}.skip");
        assert_eq!(
            count(&mut ex, id, &skip),
            usize::from(k > reviewers),
            "{skip}"
        );
    }

    for (i, &index) in arrival.iter().enumerate() {
        let approvals = i + 1;
        approve(&mut ex, &fakes, index, n - approvals);
        let released = approvals >= 2;
        assert_eq!(count(&mut ex, id, "quorum"), usize::from(released));
        assert_eq!(fakes.release.calls().len(), usize::from(released));
        assert_eq!(count(&mut ex, id, "released"), usize::from(released));
        let completed = approvals == n;
        assert_eq!(
            ex.load(id).completed,
            completed,
            "after {approvals} approvals"
        );
        if released && !completed {
            // The order is released, but the reviews still out keep it from completing: each holds its copy, and
            // waits for one of the `late` tokens the join left (TRANS-031).
            let mut expected: Vec<String> = arrival[approvals..]
                .iter()
                .map(|k| format!("review.{k}.busy"))
                .collect();
            expected.extend(vec!["quorum.late".to_string(); n - approvals]);
            expected.sort();
            assert_eq!(
                sorted_places(&mut ex, id),
                expected,
                "after {approvals} approvals"
            );
        }
    }

    assert!(ex.assert_ended(id).is_empty());
    // The join fired once; every arrival after it and every skipped copy took one of its three `late` tokens.
    assert_eq!(count(&mut ex, id, "quorum"), 1);
    assert_eq!(count(&mut ex, id, "quorum.drop.real"), n - 2);
    assert_eq!(
        count(&mut ex, id, "quorum.drop.skip"),
        (COPIES - reviewers) as usize
    );
    assert_eq!(fakes.review.calls().len(), n);
    assert_eq!(fakes.release.calls().len(), 1);
    // Each review wrote its answer under the name of its copy; the skipped copies wrote nothing (DATA-008).
    let instance = ex.load(id);
    for k in 1..=COPIES {
        let approved = instance.data.get(&format!("review.{k}.approved"));
        let expected = (k <= reviewers).then_some(&Value::Bool(true));
        assert_eq!(approved, expected, "review {k}");
    }
    assert_eq!(
        instance.data.get("review.count"),
        Some(&Value::Int(reviewers))
    );
    ex.finish(&[id]);
}

// TRANS-030, TRANS-031, DATA-008, DATA-009, FIRE-010, EXEC-007: three reviewers, whose approvals arrive in each of the
// six orders. The order is released with the second approval; the third review is still carried out, its token is
// consumed with the last `late` token, and the order completes after it, with no token and no open entry left.
#[test]
fn two_of_three_approvals_release_the_order_in_every_order() {
    for arrival in orders(&[1, 2, 3]) {
        run("two_of_three_approvals", 3, &arrival);
    }
}

// TRANS-030, TRANS-031, DATA-008, DATA-009, FIRE-010, EXEC-007: the number of reviewers is known only when the order
// starts, two to five.
// With two reviewers both approvals are needed, and the order completes with the second; with more, the order is
// released with the second approval and completes after the last. The copies above the number are skipped, and their
// empty tokens take the `late` tokens the join leaves for them.
#[test]
fn every_number_of_reviewers_from_two_to_five() {
    for reviewers in 2..=COPIES {
        let up: Vec<i64> = (1..=reviewers).collect();
        let down: Vec<i64> = up.iter().rev().copied().collect();
        run("every_number_of_reviewers", reviewers, &up);
        run("every_number_of_reviewers", reviewers, &down);
    }
}

// LANG-020: the join waits for two approvals, so the number of reviewers must not go below two. A range of
// `reviewers` that starts below 2 is rejected when the model is compiled (`E-JOIN-WAIT`); the range of the file
// compiles.
#[test]
fn a_range_below_the_quorum_is_rejected() {
    let declared = "data reviewers: int[2..5] control";
    assert!(SOURCE.contains(declared));
    for lower in [0, 1] {
        let text = SOURCE.replace(
            declared,
            &format!("data reviewers: int[{lower}..5] control"),
        );
        let codes: Vec<Code> = match compile(&[Source {
            file: "main/multi-approval.getriebe",
            text: &text,
        }]) {
            Ok(_) => Vec::new(),
            Err(d) => d.iter().map(|d| d.code).collect(),
        };
        assert_eq!(codes, [Code::JoinWait], "lower bound {lower}");
    }
    assert!(
        compile(&[Source {
            file: "main/multi-approval.getriebe",
            text: SOURCE,
        }])
        .is_ok()
    );
}
