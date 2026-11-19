//! The model check on the example models of `examples/`: the profile `quick` is enough for every one of them. The
//! measurement behind the budgets of the profiles is `scripts/bench-check.sh` (`docs/benchmark.md`).

mod example_models;

use example_models::{example_files, sources, translatable};
use getriebe_check::{Configuration, Finding, Names, Profile, Property, Verdict, check};
use getriebe_compiler::compile;

// SOUND-009: the default profile decides the example models; no verdict of theirs is `unknown`. The examples that the
// compiler does not translate yet wait for their constructs.
#[test]
fn quick_is_enough_for_the_examples() {
    let (files, mut skipped) = translatable(example_files());
    // A model that stops compiling must not drop out of the test unnoticed.
    skipped.sort();
    assert_eq!(
        skipped,
        ["intro/ordering.getriebe", "intro/payment.getriebe"],
        "the examples the compiler does not translate yet"
    );
    let bundle = compile(&sources(&files)).expect("the examples compile");
    let configuration = Configuration::new(Profile::Quick);
    for process in &bundle.processes {
        let report = check(process, &configuration).expect("the example can be checked");
        let e = &report.exploration;
        assert!(
            e.exhaustive && !e.budget_reached,
            "{}: the search did not end within {} states",
            process.name,
            configuration.budget()
        );
        // The examples stay well inside the budget, so that growth shows before it hurts.
        assert!(
            e.states * 2 <= configuration.budget(),
            "{}: {} states are over half of the budget of `quick`",
            process.name,
            e.states
        );
        for p in Property::ALL {
            assert_ne!(report.verdict(p), Verdict::Unknown, "{}: {p}", process.name);
        }
    }
}

// TRANS-033, SOUND-007: no example has a transition that no run fires, so the translation builds none that are dead by
// construction and `W-SOUND-DEAD` stays quiet on correct models. The flawed main example 4 is the one exception: its
// parallel join behind an exclusive split, and all after it, never fire.
#[test]
fn the_examples_have_no_dead_transition() {
    let (files, _) = translatable(example_files());
    let bundle = compile(&sources(&files)).expect("the examples compile");
    for process in &bundle.processes {
        let report = check(process, &Configuration::new(Profile::Quick)).expect("checked");
        let names = Names::of(process);
        let dead: Vec<String> = report
            .property(Property::Live)
            .findings
            .iter()
            .map(|f| match f {
                Finding::Dead { transition } => names.transition(*transition),
                other => panic!(
                    "{}: expected a dead transition, got {other:?}",
                    process.name
                ),
            })
            .collect();
        let expected: &[&str] = if process.name == "order_release" {
            &[
                "join",
                "pack.start",
                "pack.done",
                "ship.start",
                "ship.done",
                "shipped",
            ]
        } else {
            &[]
        };
        assert_eq!(dead, expected, "{}", process.name);
    }
}

// SOUND-004, SOUND-008, SOUND-009, SOUND-010: accepting under warn is not evidence of soundness. Every translated
// example has explicit expectations, and every corrected/positive model holds under its documented start assumptions.
#[test]
fn examples_have_explicit_verdicts_and_start_assumptions() {
    let (files, skipped) = translatable(example_files());
    assert_eq!(skipped.len(), 2);
    let bundle = compile(&sources(&files)).unwrap();
    for process in &bundle.processes {
        let start_set = match process.name.as_str() {
            "order_approval" => Some("approved"),
            "payment_wait" => Some("reminders"),
            "order_release" | "order_release_corrected" => Some("large"),
            "order_multi_approval" => Some("reviewers"),
            _ => None,
        };
        let mut configuration = Configuration::default();
        for property in Property::ALL {
            configuration = configuration.with_policy(property, getriebe_check::Policy::Enforce);
        }
        if let Some(variable) = start_set {
            let unconstrained = check(process, &configuration).unwrap();
            assert_eq!(
                unconstrained.verdict(Property::Complete),
                Verdict::Violated,
                "{}",
                process.name
            );
            configuration = configuration.with_start_set(variable);
        }
        let report = check(process, &configuration).unwrap();
        assert!(report.exploration.exhaustive, "{}", process.name);
        let expected = if process.name == "order_release" {
            [Verdict::Violated, Verdict::Holds, Verdict::Violated]
        } else {
            [Verdict::Holds; 3]
        };
        assert_eq!(
            Property::ALL.map(|p| report.verdict(p)),
            expected,
            "{}: {}",
            process.name,
            report.source_text(process)
        );
    }
}
