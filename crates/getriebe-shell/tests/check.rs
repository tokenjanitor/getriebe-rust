//! Deployment and later checks against the real explorer through an application-owned adapter.

mod common;
#[path = "../examples/support/soundness.rs"]
mod soundness;

use common::Scratch;
use getriebe_check::{Configuration, Finding, Maturity, Policy, Property, Verdict};
use getriebe_core::net::{Net, Transition};
use getriebe_shell::TestClock;
use getriebe_shell::check::{CheckError, Checked, ModelCheck, SkipCheck, check_version};
use getriebe_shell::engine::{Config, DeployError, Embedding, Engine};
use getriebe_shell::handler::Handlers;
use getriebe_store::driver::Description;
use getriebe_store::{Bundle, Process, Profile, Reader, SqliteStore, StoreError};
use soundness::Soundness;
use std::cell::RefCell;
use std::sync::Arc;

#[derive(Default)]
struct Checker {
    soundness: Soundness,
    calls: RefCell<Vec<String>>,
}

impl ModelCheck for Checker {
    type Report = getriebe_check::Report;
    type Error = getriebe_check::CheckError;

    fn all_skipped(&self) -> bool {
        self.soundness.all_skipped()
    }

    fn check(&self, process: &Process) -> Result<Checked<Self::Report>, Self::Error> {
        self.calls.borrow_mut().push(process.name.clone());
        self.soundness.check(process)
    }
}

fn checker(policy: Policy, budget: Option<usize>) -> Checker {
    let mut configuration = Configuration::default();
    for property in Property::ALL {
        configuration = configuration.with_policy(property, policy);
    }
    configuration.budget = budget;
    Checker {
        soundness: Soundness(configuration),
        ..Checker::default()
    }
}

fn start(scratch: &Scratch) -> (Engine<SqliteStore>, Reader) {
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let own = reader.another().unwrap();
    let engine = Engine::start(
        store,
        reader,
        Arc::new(TestClock::new(0)),
        Config::default(),
        Embedding {
            handlers: Handlers::new(),
            observer: Box::new(|_| {}),
        },
    )
    .unwrap();
    (engine, own)
}

/// A join waiting for a token that the start never supplies; corrected by supplying it. No compiler is involved.
fn process(name: &str, corrected: bool) -> Process {
    let net = Net::new(
        2,
        vec![],
        vec![Transition {
            pre: vec![1, 1],
            post: vec![0, 0],
            requests: vec![],
            withdraw: vec![],
        }],
    )
    .unwrap();
    Process::from_net(
        name,
        &net,
        &[1, usize::from(corrected)],
        Description::default(),
    )
}

// SOUND-010, SOUND-013, TRANS-002: enforce rejects an entire multi-process bundle before storage, with every report;
// warn stores it with the same counterexample; a corrected model is accepted. Reports are not stored.
#[test]
fn enforce_rejects_atomically_warn_returns_the_same_counterexample() {
    let scratch = Scratch::new("model_check_atomic");
    let (engine, mut reader) = start(&scratch);
    let bundle = Bundle::of(vec![
        process("good", true),
        process("bad", false),
        process("last", true),
    ]);
    let enforce = checker(Policy::Enforce, None);
    let rejected = match engine.deploy_with(bundle.clone(), &enforce) {
        Err(DeployError::Rejected(reports)) => reports,
        other => panic!("expected rejection, got {other:?}"),
    };
    assert_eq!(*enforce.calls.borrow(), ["good", "bad", "last"]);
    assert_eq!(rejected.len(), 3);
    assert!(reader.processes().unwrap().is_empty());
    let bad = &rejected[1].checked.report;
    assert_eq!(bad.verdict(Property::Complete), Verdict::Violated);
    assert!(matches!(
        bad.property(Property::Complete).findings.as_slice(),
        [Finding::Stuck { .. }]
    ));
    let warning = Checker::default();
    assert_eq!(warning.soundness.0, Configuration::default());
    let injected: &dyn ModelCheck<Report = getriebe_check::Report, Error = getriebe_check::CheckError> =
        &warning;
    let deployed = engine.deploy_with(bundle, injected).unwrap();
    assert_eq!(*warning.calls.borrow(), ["good", "bad", "last"]);
    assert_eq!(
        deployed.reports[1]
            .checked
            .report
            .property(Property::Complete)
            .findings,
        bad.property(Property::Complete).findings
    );
    assert_eq!(reader.processes().unwrap(), deployed.deployment.processes);
    let fixed = engine
        .deploy_with(Bundle::of(vec![process("bad", true)]), &enforce)
        .unwrap();
    assert_eq!(fixed.deployment.processes[0].version, 2);
    assert!(fixed.reports[0].checked.accepted);
    // Rejection did not consume ids, create a hidden deployment or advance version counters.
    assert_eq!(deployed.deployment.id, 1);
    assert_eq!(fixed.deployment.id, 2);
    engine.stop();
}

// SOUND-008, SOUND-009, SOUND-010, SOUND-013: an undecided budget never becomes proof. Skip calls no checker.
#[test]
fn budget_exhaustion_under_each_policy_and_entirely_skipped_checks() {
    let scratch = Scratch::new("model_check_budget");
    let (engine, mut reader) = start(&scratch);
    let bundle = Bundle::of(vec![process("p", true)]);
    for policy in [Policy::Enforce, Policy::Warn, Policy::Skip] {
        let checker = checker(policy, Some(1));
        match engine.deploy_with(bundle.clone(), &checker) {
            Err(DeployError::Rejected(reports)) if policy == Policy::Enforce => {
                assert!(reports[0].checked.report.exploration.budget_reached);
                assert_eq!(
                    reports[0].checked.report.verdict(Property::Complete),
                    Verdict::Unknown
                );
                assert!(reader.processes().unwrap().is_empty());
            }
            Ok(deployed) if policy == Policy::Warn => {
                assert!(
                    deployed.reports[0]
                        .checked
                        .report
                        .exploration
                        .budget_reached
                );
                assert_eq!(
                    deployed.reports[0]
                        .checked
                        .report
                        .verdict(Property::Complete),
                    Verdict::Unknown
                );
            }
            Ok(deployed) if policy == Policy::Skip => {
                assert!(deployed.reports.is_empty());
                let version = deployed.deployment.processes[0].id;
                assert!(engine.check(version, &checker).unwrap().is_none());
                assert!(
                    check_version(&mut reader, version, &checker)
                        .unwrap()
                        .is_none()
                );
            }
            other => panic!("{policy:?}: {other:?}"),
        }
        assert_eq!(
            checker.calls.borrow().len(),
            usize::from(policy != Policy::Skip)
        );
    }
    engine.stop();
}

// SOUND-010, SOUND-013: individual policies leave other properties checked; a later check uses the exact version,
// with names from its stored process, and also works with just a Reader after the engine has stopped.
#[test]
fn check_stored_versions_separately_and_mix_policies() {
    let scratch = Scratch::new("model_check_stored");
    let (engine, mut reader) = start(&scratch);
    let old = engine
        .deploy_with(Bundle::of(vec![process("p", false)]), &SkipCheck)
        .unwrap()
        .deployment
        .processes[0]
        .id;
    let new = engine
        .deploy_with(Bundle::of(vec![process("p", true)]), &SkipCheck)
        .unwrap()
        .deployment
        .processes[0]
        .id;
    let mut mixed = checker(Policy::Enforce, None);
    mixed.soundness.0 = mixed
        .soundness
        .0
        .with_policy(Property::Complete, Policy::Warn)
        .with_policy(Property::Live, Policy::Skip);
    let deployed = engine
        .deploy_with(Bundle::of(vec![process("p", false)]), &mixed)
        .unwrap();
    assert_eq!(
        deployed.reports[0].checked.report.verdict(Property::Live),
        Verdict::NotChecked
    );
    let enforce = checker(Policy::Enforce, None);
    let report = engine.check(old, &enforce).unwrap().unwrap();
    assert_eq!(report.verdict(Property::Complete), Verdict::Violated);
    assert_eq!(
        engine
            .check(new, &enforce)
            .unwrap()
            .unwrap()
            .verdict(Property::Complete),
        Verdict::Holds
    );
    assert!(matches!(
        engine.check(u64::MAX, &SkipCheck),
        Err(CheckError::Store(StoreError::NoProcess(_)))
    ));
    engine.stop();
    assert_eq!(
        check_version(&mut reader, old, &enforce).unwrap().unwrap(),
        report
    );
    let stored = reader.process(old).unwrap();
    let text = report.text(&getriebe_check::Names::of(&stored.process));
    assert!(text.contains("E-SOUND-STUCK"));
    assert!(text.contains("p0"));
    assert_eq!(reader.processes().unwrap().len(), 3);
}

// SOUND-013, STORE-013: invalid bundles fail before checking. A check error rejects even under warn; it is distinct
// from a finding. A store-thread failure remains a store error and creates no deployment.
#[test]
fn input_check_and_store_errors_remain_distinct() {
    let scratch = Scratch::new("model_check_errors");
    let (engine, mut reader) = start(&scratch);
    let mut failing = Checker::default();
    assert!(matches!(
        engine.deploy_with(Bundle::default(), &failing),
        Err(DeployError::Bundle(_))
    ));
    assert!(failing.calls.borrow().is_empty());
    failing.soundness.0 = Configuration::default().with_start_set("absent");
    assert!(
        matches!(engine.deploy_with(Bundle::of(vec![process("p", true)]), &failing),
        Err(DeployError::Check { process, error: getriebe_check::CheckError::StartData(_) }) if process == "p")
    );
    assert!(reader.processes().unwrap().is_empty());
    let id = engine
        .deploy_with(Bundle::of(vec![process("p", true)]), &SkipCheck)
        .unwrap()
        .deployment
        .processes[0]
        .id;
    assert!(matches!(
        engine.check(id, &failing),
        Err(CheckError::Check(getriebe_check::CheckError::StartData(_)))
    ));
    engine.stop();
}

// SOUND-010, SOUND-013, STORE-005: a commit error after successful checking is a store error, not a finding; a lost
// deployment leaves no version or report behind.
#[test]
fn store_failure_is_distinct_from_a_finding() {
    use getriebe_store::fault::{Durability, Fault, Faulty, Kind};
    let scratch = Scratch::new("model_check_store_error");
    let store = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    let reader = store.reader().unwrap();
    let mut own = reader.another().unwrap();
    let mut store = Faulty::new(store);
    store.fail_after(
        0,
        Fault {
            kind: Kind::Commit,
            durability: Durability::Lost,
        },
    );
    let engine = Engine::start(
        store,
        reader,
        Arc::new(TestClock::new(0)),
        Config::default(),
        Embedding {
            handlers: Handlers::new(),
            observer: Box::new(|_| {}),
        },
    )
    .unwrap();
    let checker = Checker::default();
    assert!(matches!(
        engine.deploy_with(Bundle::of(vec![process("p", true)]), &checker),
        Err(DeployError::Store(StoreError::Stopped))
    ));
    assert_eq!(*checker.calls.borrow(), ["p"]);
    assert!(own.processes().unwrap().is_empty());
    assert!(matches!(
        engine.stop().error,
        Some(StoreError::CommitFailed(_))
    ));
}

// SOUND-010, SOUND-014: the embedding's adapter keeps experimental verdicts visible but never blocks on them,
// even with enforce. This test exercises the boundary with such a future property; today's properties are stable.
#[test]
fn experimental_findings_never_block() {
    struct Experimental;
    impl ModelCheck for Experimental {
        type Report = getriebe_check::Report;
        type Error = getriebe_check::CheckError;
        fn all_skipped(&self) -> bool {
            false
        }
        fn check(&self, process: &Process) -> Result<Checked<Self::Report>, Self::Error> {
            let mut checked = checker(Policy::Enforce, Some(1)).check(process)?;
            for property in &mut checked.report.properties {
                property.maturity = Maturity::Experimental;
            }
            checked.accepted = soundness::accepts(&checked.report);
            Ok(checked)
        }
    }
    let scratch = Scratch::new("model_check_experimental");
    let (engine, mut reader) = start(&scratch);
    let deployed = engine
        .deploy_with(Bundle::of(vec![process("p", true)]), &Experimental)
        .unwrap();
    assert!(
        deployed.reports[0]
            .checked
            .report
            .properties
            .iter()
            .all(|p| p.verdict == Verdict::Unknown)
    );
    assert_eq!(reader.processes().unwrap().len(), 1);
    engine.stop();
}

// SOUND-009, SOUND-010, SOUND-013: the engine's default entry point constructs the selected adapter with warn+quick,
// accepts a flawed process and returns its findings. Explicit policies are covered through deploy_with above.
#[test]
fn the_engine_default_warns_with_the_quick_profile() {
    let scratch = Scratch::new("model_check_default");
    let (engine, mut reader) = start(&scratch);
    let deployed = engine
        .deploy::<Soundness>(Bundle::of(vec![process("p", false)]))
        .unwrap();
    let checked = &deployed.reports[0].checked;
    assert_eq!(checked.report.configuration, Configuration::default());
    assert_eq!(checked.report.configuration.budget(), 20_000);
    assert!(checked.accepted);
    assert_eq!(
        checked.report.verdict(Property::Complete),
        Verdict::Violated
    );
    assert_eq!(reader.processes().unwrap().len(), 1);
    engine.stop();
}

fn release_bundle(corrected: bool) -> Bundle {
    let (file, text) = if corrected {
        (
            "main/corrected-release.getriebe",
            include_str!("../../../examples/main/corrected-release.getriebe"),
        )
    } else {
        (
            "main/flawed-release.getriebe",
            include_str!("../../../examples/main/flawed-release.getriebe"),
        )
    };
    getriebe_compiler::compile(&[getriebe_compiler::Source { file, text }]).unwrap()
}

// SOUND-004, SOUND-005, SOUND-010, SOUND-011, SOUND-012, SOUND-013, TRANS-002: main example 4, from the real notation
// through compiler, checker, engine and SQLite. Start data set `large`; an omitted result then preserves its value.
#[test]
fn main_example_four_rejects_the_flaw_and_accepts_the_correction() {
    let scratch = Scratch::new("main_example_four");
    let (engine, mut reader) = start(&scratch);
    let flawed = release_bundle(false);
    let mut enforce = checker(Policy::Enforce, None);
    enforce.soundness.0 = enforce.soundness.0.with_start_set("large");
    let rejected = match engine.deploy_with(flawed.clone(), &enforce) {
        Err(DeployError::Rejected(reports)) => reports,
        other => panic!("expected rejection, got {other:?}"),
    };
    assert!(reader.processes().unwrap().is_empty());
    assert_eq!(rejected.len(), 1);
    let bad = &rejected[0].checked.report;
    assert_eq!(bad.verdict(Property::Complete), Verdict::Violated);
    assert_eq!(bad.verdict(Property::Safe), Verdict::Holds);
    assert_eq!(bad.verdict(Property::Live), Verdict::Violated);
    let diagnostic = bad
        .diagnostics(&flawed.processes[0])
        .into_iter()
        .find(|d| d.code == "E-SOUND-STUCK")
        .unwrap();
    assert_eq!(diagnostic.origin.node, "join");
    assert_eq!(
        diagnostic
            .trace
            .iter()
            .map(|s| s.origin.node.as_str())
            .collect::<Vec<_>>(),
        [
            "check", "check", "check", "route", "release", "release", "release"
        ]
    );
    let Finding::Stuck { counterexample, .. } = &bad.property(Property::Complete).findings[0]
    else {
        panic!("expected stuck finding")
    };
    let names = getriebe_check::Names::of(&flawed.processes[0]);
    assert_eq!(
        counterexample
            .end
            .tokens
            .iter()
            .map(|(p, n)| (names.place(*p), *n))
            .collect::<Vec<_>>(),
        [("release->join".to_string(), 1)]
    );
    assert_eq!(counterexample.end.waiting.len(), 1);
    assert_eq!(
        names.transition(counterexample.end.waiting[0].transition),
        "join"
    );
    assert_eq!(
        counterexample.end.waiting[0]
            .missing
            .iter()
            .map(|p| names.place(*p))
            .collect::<Vec<_>>(),
        ["approve->join"]
    );
    assert!(counterexample.end.open.is_empty());
    assert!(
        diagnostic
            .trace
            .iter()
            .all(|s| s.origin.file == "main/flawed-release.getriebe")
    );
    let mut warning = checker(Policy::Warn, None);
    warning.soundness.0 = warning.soundness.0.with_start_set("large");
    let deployed = engine.deploy_with(flawed, &warning).unwrap();
    let warned = &deployed.reports[0].checked.report;
    assert_eq!(warned.exploration, bad.exploration);
    assert_eq!(warned.assumptions, bad.assumptions);
    for property in Property::ALL {
        assert_eq!(warned.verdict(property), bad.verdict(property));
        assert_eq!(
            warned.property(property).findings,
            bad.property(property).findings
        );
    }
    assert_eq!(reader.processes().unwrap(), deployed.deployment.processes);
    assert_eq!(deployed.deployment.id, 1);
    let corrected = release_bundle(true);
    // No assumption: the answer may omit `large`, leaving a guard unset. Correcting the join does not fix that.
    let unconditional =
        getriebe_check::check(&corrected.processes[0], &Configuration::default()).unwrap();
    assert_eq!(unconditional.verdict(Property::Complete), Verdict::Violated);
    let fixed = engine.deploy_with(corrected, &enforce).unwrap();
    assert!(fixed.reports[0].checked.accepted);
    assert!(fixed.reports[0].checked.report.exploration.exhaustive);
    for property in Property::ALL {
        assert_eq!(
            fixed.reports[0].checked.report.verdict(property),
            Verdict::Holds
        );
    }
    assert_eq!(fixed.deployment.id, 2);
    assert_eq!(reader.processes().unwrap().len(), 2);
    engine.stop();
}
