//! The cross-check of the explorer (SOUND-014): a second, independent reachability checker on the net alone
//! (`cross_check/reach.rs`) and the explorer must agree on small random nets without data.
//!
//! The second checker shares no code with the explorer or the reference stepper; it reads the net of
//! `cross_check/net.rs`, from which the tests build the deployed process for the explorer. With the whole graph
//! explored, the two must agree on the number of states and edges, the verdict of every property, the dead
//! transitions, the number of stuck states and the length of every counterexample; every counterexample of the
//! explorer must replay as a run of the second checker and end in a state that shows its finding, with the same end
//! state. When the budget runs out, the part explored depends on the order of the moves, so only what does not depend
//! on it is compared.
//!
//! The nets have no data: no variables, guards or data functions, so the three-valued guards and the choices of
//! control variables (SOUND-004) are not part of the cross-check; the tests in `model_check.rs` cover them. They have
//! effects (with and without a catcher), timers, message places and resets of inbox and ordinary places (a withdraw,
//! NET-010), and capacities of 1 and 2.
//!
//! The nets come from a generator with a fixed seed; `STATUR_SEED=<seed>` runs another set, `STATUR_NETS=<n>` another
//! number of nets, `STATUR_NET_SEED=<seed>` one net. A failure names the seed of the net. The tests are slow in a
//! debug build and new, so they are ignored and run in S2 (`slow-tests`).

mod common;
#[path = "cross_check/generate.rs"]
mod generate;
#[path = "cross_check/net.rs"]
mod net;
#[path = "cross_check/reach.rs"]
mod reach;

use generate::Rng;
use net::Net;
use reach::{Expected, Graph, Mutant};
use statur_check::{
    Configuration, Counterexample, Finding, Hint, Property, Report, Verdict, check,
};

/// The seed of the nets unless `STATUR_SEED` names another.
const SEED: u64 = 0x9d2c_5680_1b3a_7e41;

/// The number of nets of each family unless `STATUR_NETS` names another.
const NETS: usize = 5000;

/// The budget of both checkers: larger than the state space of most nets, smaller than that of some.
const BUDGET: usize = 400;

/// What a run over a family must have exercised, by name.
const MUST_COVER: [&str; 14] = [
    "P-COMPLETE holds",
    "P-COMPLETE violated",
    "P-COMPLETE unknown",
    "P-SAFE holds",
    "P-SAFE violated",
    "P-LIVE holds",
    "P-LIVE violated",
    "budget reached",
    "answer",
    "failure",
    "expiry",
    "message",
    "withdraw",
    "uncaught failure",
];

fn env(name: &str) -> Option<u64> {
    std::env::var(name).ok().map(|s| {
        s.parse()
            .unwrap_or_else(|_| panic!("{name} must be a number"))
    })
}

/// The seeds of the nets of a run: `STATUR_NET_SEED` alone, or `STATUR_NETS` seeds from `STATUR_SEED`.
fn seeds() -> (u64, Vec<u64>) {
    let base = env("STATUR_SEED").unwrap_or(SEED);
    if let Some(one) = env("STATUR_NET_SEED") {
        return (base, vec![one]);
    }
    let n = env("STATUR_NETS").map_or(NETS, |n| n as usize);
    let mut rng = Rng::new(base);
    (base, (0..n).map(|_| rng.next_u64()).collect())
}

fn verdict(report: &Report, property: Property) -> Verdict {
    report.verdict(property)
}

/// The counterexample of the one finding of `property`, if it has one.
fn counterexample(report: &Report, property: Property) -> Option<&Counterexample> {
    report
        .property(property)
        .findings
        .iter()
        .find_map(|f| match f {
            Finding::Stuck { counterexample, .. } | Finding::Unsafe { counterexample, .. } => {
                Some(counterexample)
            }
            _ => None,
        })
}

/// Checks that the end state of a counterexample is the state the second checker reaches with its steps.
fn same_end(c: &Counterexample, end: &reach::State) -> Result<(), String> {
    let tokens: Vec<(usize, usize)> = end
        .tokens
        .iter()
        .enumerate()
        .filter(|(_, n)| **n > 0)
        .map(|(p, n)| (p, *n))
        .collect();
    if c.end.tokens != tokens {
        return Err(format!(
            "the end state has the tokens {:?}, the replay {tokens:?}",
            c.end.tokens
        ));
    }
    let mut open: Vec<(usize, usize)> = c
        .end
        .open
        .iter()
        .map(|o| (o.transition, o.request))
        .collect();
    open.sort_unstable();
    if open != end.open {
        return Err(format!(
            "the end state has the open requests {open:?}, the replay {:?}",
            end.open
        ));
    }
    Ok(())
}

/// Compares the report of the explorer with the second checker on one net.
fn compare(net: &Net, report: &Report, g: &Graph, want: &Expected) -> Result<(), String> {
    let e = &report.exploration;
    let mut differences = Vec::new();
    let mut differ = |what: &str, explorer: String, second: String| {
        if explorer != second {
            differences.push(format!(
                "{what}: explorer {explorer}, second checker {second}"
            ));
        }
    };
    differ(
        "budget reached",
        e.budget_reached.to_string(),
        want.budget_reached.to_string(),
    );
    differ("states", e.states.to_string(), want.states.to_string());
    let complete = verdict(report, Property::Complete);
    let safe = verdict(report, Property::Safe);
    let live = verdict(report, Property::Live);
    differ("P-LIVE", format!("{live:?}"), format!("{:?}", want.live));
    let hints: Vec<(usize, usize)> = report
        .hints
        .iter()
        .map(
            |Hint::Failure {
                 transition,
                 request,
             }| (*transition, *request),
        )
        .collect();
    differ(
        "uncaught failures",
        format!("{hints:?}"),
        format!("{:?}", want.uncaught),
    );
    if !want.budget_reached {
        differ("edges", e.edges.to_string(), want.edges.to_string());
        differ(
            "exhaustive",
            e.exhaustive.to_string(),
            want.exhaustive.to_string(),
        );
        differ(
            "unsafe states",
            e.unsafe_states.to_string(),
            want.unsafe_states.to_string(),
        );
        differ(
            "P-COMPLETE",
            format!("{complete:?}"),
            format!("{:?}", want.complete),
        );
        differ("P-SAFE", format!("{safe:?}"), format!("{:?}", want.safe));
        let dead: Vec<usize> = report
            .property(Property::Live)
            .findings
            .iter()
            .filter_map(|f| match f {
                Finding::Dead { transition } => Some(*transition),
                _ => None,
            })
            .collect();
        differ(
            "dead transitions",
            format!("{dead:?}"),
            format!("{:?}", want.dead),
        );
        if let Some(Finding::Stuck {
            stuck_states,
            first_stuck,
            counterexample,
        }) = report.property(Property::Complete).findings.first()
        {
            differ(
                "stuck states",
                stuck_states.to_string(),
                want.stuck_states.to_string(),
            );
            differ(
                "nearest stuck state",
                format!("{first_stuck:?}"),
                format!("{:?}", want.first_stuck),
            );
            differ(
                "length of the run to a hang",
                format!("{:?}", Some(counterexample.steps.len())),
                format!("{:?}", want.stuck_run),
            );
        }
        if let Some(c) = counterexample(report, Property::Safe) {
            differ(
                "length of the run to an unsafe state",
                format!("{:?}", Some(c.steps.len())),
                format!("{:?}", want.unsafe_run),
            );
        }
    } else {
        // What the explorer finds before the budget runs out depends on its order; it must be a finding still.
        if complete == Verdict::Holds || safe == Verdict::Holds {
            differences.push(format!(
                "a verdict holds with the budget reached: P-COMPLETE {complete:?}, P-SAFE {safe:?}"
            ));
        }
    }
    if !differences.is_empty() {
        return Err(differences.join("; "));
    }
    // Every counterexample is a run of the second checker and ends in a state that shows its finding.
    if let Some(Finding::Stuck { counterexample, .. }) =
        report.property(Property::Complete).findings.first()
    {
        let end = reach::replay(net, &counterexample.steps)
            .map_err(|e| format!("the run to a hang does not replay: {e}"))?;
        same_end(counterexample, &end)?;
        let (moves, complete, _) = reach::moves(net, &end, Mutant::None);
        let stuck = if g.exhaustive() {
            let reached = g.reaches_completion();
            g.index.get(&end).is_some_and(|&i| !reached[i])
        } else {
            moves.is_empty() && !complete
        };
        if !stuck {
            return Err(format!(
                "the run to a hang ends in {end:?}, which is not stuck"
            ));
        }
    }
    if let Some(Finding::Unsafe {
        place,
        tokens,
        counterexample,
    }) = report.property(Property::Safe).findings.first()
    {
        let end = reach::replay(net, &counterexample.steps)
            .map_err(|e| format!("the run to an unsafe state does not replay: {e}"))?;
        same_end(counterexample, &end)?;
        let over = end.tokens.get(*place) == Some(tokens)
            && net.capacity(*place).is_some_and(|c| *tokens > c);
        if !over {
            return Err(format!(
                "the run to an unsafe state ends in {end:?}, not with {tokens} tokens in place {place}"
            ));
        }
    }
    Ok(())
}

/// The outcomes one net exercised, by the names of `MUST_COVER`.
fn covered(report: &Report, g: &Graph, want: &Expected) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (property, name) in [
        (Property::Complete, "P-COMPLETE"),
        (Property::Safe, "P-SAFE"),
        (Property::Live, "P-LIVE"),
    ] {
        let label = match (name, verdict(report, property)) {
            ("P-COMPLETE", Verdict::Holds) => "P-COMPLETE holds",
            ("P-COMPLETE", Verdict::Violated) => "P-COMPLETE violated",
            ("P-COMPLETE", Verdict::Unknown) => "P-COMPLETE unknown",
            ("P-SAFE", Verdict::Holds) => "P-SAFE holds",
            ("P-SAFE", Verdict::Violated) => "P-SAFE violated",
            ("P-LIVE", Verdict::Holds) => "P-LIVE holds",
            ("P-LIVE", Verdict::Violated) => "P-LIVE violated",
            _ => continue,
        };
        out.push(label);
    }
    let m = g.moves_seen;
    for (seen, name) in [
        (want.budget_reached, "budget reached"),
        (m.answer, "answer"),
        (m.fail, "failure"),
        (m.expire, "expiry"),
        (m.message, "message"),
        (m.withdraw, "withdraw"),
        (!want.uncaught.is_empty(), "uncaught failure"),
    ] {
        if seen {
            out.push(name);
        }
    }
    out
}

/// Runs the cross-check over the nets of a family and checks that the run exercised every outcome of `MUST_COVER`.
fn cross_check(test: &str, family: fn(&mut Rng) -> Net) {
    let (base, seeds) = seeds();
    let configuration = Configuration::default().with_budget(BUDGET);
    let mut counts = [0usize; MUST_COVER.len()];
    for (n, &seed) in seeds.iter().enumerate() {
        let net = family(&mut Rng::new(seed));
        let fail = |why: String| -> ! {
            panic!(
                "{test}: net {n} with STATUR_NET_SEED={seed} (of STATUR_SEED={base}): {why}\n{net:#?}\nrepeat it with \
                 STATUR_NET_SEED={seed} cargo test --release -p statur-check --test cross_check -- --ignored --exact \
                 {test}"
            )
        };
        let report = check(&net.process(), &configuration)
            .unwrap_or_else(|e| fail(format!("the explorer failed: {e}")));
        let g = reach::explore(&net, BUDGET, Mutant::None);
        let want = reach::expect(&net, &g);
        if let Err(why) = compare(&net, &report, &g, &want) {
            fail(why);
        }
        for name in covered(&report, &g, &want) {
            counts[MUST_COVER.iter().position(|c| *c == name).unwrap()] += 1;
        }
    }
    eprintln!("{test}: {} nets of STATUR_SEED={base}", seeds.len());
    for (name, count) in MUST_COVER.iter().zip(counts) {
        eprintln!("  {name}: {count}");
    }
    if seeds.len() > 1 {
        let missing: Vec<&str> = MUST_COVER
            .iter()
            .zip(counts)
            .filter(|(_, c)| *c == 0)
            .map(|(name, _)| *name)
            .collect();
        assert!(
            missing.is_empty(),
            "{test}: not exercised within {} nets of STATUR_SEED={base}: {missing:?}",
            seeds.len()
        );
    }
}

// SOUND-002, SOUND-003, SOUND-005, SOUND-006, SOUND-007, SOUND-008, SOUND-011: on nets with arcs at random, with
// effects, timers, messages and resets, the explorer and the second checker agree.
#[test]
#[ignore = "slow in a debug build; the cross-check runs in S2"]
fn the_explorer_agrees_with_a_second_checker_on_random_nets() {
    cross_check(
        "the_explorer_agrees_with_a_second_checker_on_random_nets",
        generate::random,
    );
}

// SOUND-002, SOUND-003, SOUND-005, SOUND-006, SOUND-007, SOUND-008, SOUND-011: on processes built from blocks, sound
// ones and ones with the known flaws, the explorer and the second checker agree.
#[test]
#[ignore = "slow in a debug build; the cross-check runs in S2"]
fn the_explorer_agrees_with_a_second_checker_on_structured_nets() {
    cross_check(
        "the_explorer_agrees_with_a_second_checker_on_structured_nets",
        generate::structured,
    );
}

// SOUND-014: the comparison finds a defect. Each mutant of the second checker leaves out a move or an effect of one;
// within the nets of a run, the explorer must disagree with every mutant.
#[test]
#[ignore = "slow in a debug build; the cross-check runs in S2"]
fn the_cross_check_finds_a_wrong_checker() {
    let (base, seeds) = seeds();
    if seeds.len() == 1 {
        return;
    }
    let configuration = Configuration::default().with_budget(BUDGET);
    for mutant in [
        Mutant::NoFailures,
        Mutant::ResetKeepsRequests,
        Mutant::NoMessages,
    ] {
        let found = seeds.iter().any(|&seed| {
            [generate::random, generate::structured]
                .iter()
                .any(|family| {
                    let net = family(&mut Rng::new(seed));
                    let report = check(&net.process(), &configuration).expect("the explorer");
                    let g = reach::explore(&net, BUDGET, mutant);
                    let want = reach::expect(&net, &g);
                    compare(&net, &report, &g, &want).is_err()
                })
        });
        assert!(
            found,
            "the mutant {mutant:?} agrees with the explorer on {} nets of STATUR_SEED={base}",
            seeds.len()
        );
    }
}
