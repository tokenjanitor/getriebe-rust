//! A returned counterexample replays, and a corrupted one is a checker error.
mod common;

use common::Model;
use getriebe_check::{CheckError, Configuration, Finding, Property, check, replay};
use getriebe_store::Value;

fn flawed() -> getriebe_check::Process {
    let mut m = Model::new();
    let s = m.place("s", 1);
    let a = m.place("a", 0);
    let b = m.place("b", 0);
    m.transition("choose", &[s], &[a]);
    m.transition("join", &[a, b], &[]);
    m.build()
}

// SOUND-011: replay uses the recorded steps and start data, and confirms the entire end state.
#[test]
fn returned_runs_replay_and_corruptions_are_errors() {
    let process = flawed();
    let config = Configuration::default();
    let report = check(&process, &config).unwrap();
    let Finding::Stuck { counterexample, .. } = &report.property(Property::Complete).findings[0]
    else {
        panic!("expected stuck");
    };
    replay(&process, &config, counterexample).unwrap();
    let mut bad = counterexample.clone();
    bad.steps[0].transition = 99;
    assert!(matches!(
        replay(&process, &config, &bad),
        Err(CheckError::Internal(_))
    ));
    let mut bad = counterexample.clone();
    bad.end.tokens.clear();
    assert!(replay(&process, &config, &bad).is_err());
    let mut bad = counterexample.clone();
    bad.start.push(("unknown".into(), Value::Bool(true)));
    assert!(replay(&process, &config, &bad).is_err());
    let mut bad = counterexample.clone();
    bad.steps[0].open_guard = true;
    assert!(replay(&process, &config, &bad).is_err());
}

// SOUND-004, SOUND-011: an abstract guard can fire with a recorded open choice; result omissions keep
// control data unset, and neither kind of choice can be replaced by a different record.
#[test]
fn abstract_guards_and_omitted_results_replay() {
    use getriebe_compiler::{Source, compile};
    let text = "process p\ndata flag: bool control\ndata raw: bool\nstart s\nservice ask [out=flag]\nxor x\nend e\ns -> ask -> x\nx -[raw and flag]-> e\nx ==> e\n";
    let bundle = compile(&[Source {
        file: "p.getriebe",
        text,
    }])
    .unwrap();
    let p = &bundle.processes[0];
    let c = Configuration::default();
    let report = check(p, &c).unwrap();
    let Finding::Stuck {
        counterexample: run,
        ..
    } = &report.property(Property::Complete).findings[0]
    else {
        panic!("stuck when flag stays unset");
    };
    assert!(run.steps.iter().any(|s| {
        s.choices
            .iter()
            .any(|(name, v)| name == "flag" && v.is_none())
    }));
    replay(p, &c, run).unwrap();
    let mut bad = run.clone();
    let answer = bad
        .steps
        .iter_mut()
        .find(|s| !s.choices.is_empty())
        .unwrap();
    answer.choices[0].1 = Some(Value::Int(100));
    assert!(replay(p, &c, &bad).is_err());

    let mut m = Model::new();
    let s = m.place("s", 1);
    let a = m.place("a", 0);
    m.variable(
        "raw",
        getriebe_store::Variable::new(getriebe_store::Type::Bool),
    );
    let t = m.transition("open", &[s], &[a]);
    m.guard(t, getriebe_store::expr::var("raw"));
    let p = m.build();
    let report = check(&p, &c).unwrap();
    let Finding::Stuck {
        counterexample: run,
        ..
    } = &report.property(Property::Complete).findings[0]
    else {
        panic!("stuck");
    };
    assert!(run.steps[0].open_guard);
    replay(&p, &c, run).unwrap();
    let mut bad = run.clone();
    bad.steps[0].open_guard = false;
    assert!(replay(&p, &c, &bad).is_err());
}

// LANG-007, SOUND-006, SOUND-010, SOUND-012: codes retain their identity while policy changes severity.
#[test]
fn unsafe_and_unknown_diagnostics_follow_policy() {
    use getriebe_check::{Policy, Severity};
    let mut m = Model::new();
    let s = m.place("s", 1);
    let a = m.place("a", 0);
    m.transition("double", &[s], &[a, a]);
    let p = m.build();
    let c = Configuration::default();
    let report = check(&p, &c).unwrap();
    let diagnostics = report.diagnostics(&p);
    let unsafe_place = diagnostics
        .iter()
        .find(|d| d.code == "E-SOUND-UNSAFE")
        .unwrap();
    assert_eq!(unsafe_place.origin.node, "a");
    assert_eq!(unsafe_place.trace[0].origin.node, "double");
    assert_eq!(unsafe_place.severity, Severity::Warning);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "I-SOUND-UNKNOWN" && d.severity == Severity::Information)
    );
    let report = check(&p, &c.with_policy(Property::Safe, Policy::Enforce)).unwrap();
    assert!(
        report
            .diagnostics(&p)
            .iter()
            .any(|d| d.code == "E-SOUND-UNSAFE" && d.severity == Severity::Error)
    );
    let c = Configuration::default()
        .with_budget(0)
        .with_policy(Property::Complete, Policy::Enforce);
    let report = check(&p, &c).unwrap();
    assert!(
        report
            .diagnostics(&p)
            .iter()
            .any(|d| d.code == "I-SOUND-UNKNOWN"
                && d.property == Some(Property::Complete)
                && d.severity == Severity::Error)
    );
}

// SOUND-005, SOUND-011, SOUND-012: a shortest stuck run may end at creation; the diagnosis still names
// the semantic cycle, not its prefix or a structurally cyclic but disabled alternative.
#[test]
fn a_loop_diagnostic_names_the_cycle_after_a_prefix() {
    let mut m = Model::new();
    let s = m.place("s", 1);
    let a = m.place("a", 0);
    let b = m.place("b", 0);
    let c = m.place("disabled", 0);
    m.transition("prefix", &[s], &[a]);
    m.transition("loop_a", &[a], &[b]);
    m.transition("loop_b", &[b], &[a]);
    let disabled = m.transition("unreachable", &[a], &[c]);
    m.guard(disabled, getriebe_store::expr::boolean(false));
    m.transition("unreachable_loop", &[c], &[c]);
    let p = m.build();
    let report = check(&p, &Configuration::default()).unwrap();
    let d = report
        .diagnostics(&p)
        .into_iter()
        .find(|d| d.code == "E-SOUND-STUCK")
        .unwrap();
    assert!(d.trace.is_empty());
    assert_eq!(
        d.related
            .iter()
            .map(|o| o.node.as_str())
            .collect::<Vec<_>>(),
        ["loop_a", "loop_b"]
    );
}

// SOUND-005, SOUND-012: a consumer blocked by a false guard or an unset control guard owns the diagnosis;
// the marked place's producer does not. All input tokens are present, so this is not a missing-token join.
#[test]
fn blocked_guards_name_the_consumer() {
    for guard in [
        getriebe_store::expr::boolean(false),
        getriebe_store::expr::var("flag"),
    ] {
        let mut m = Model::new();
        let p = m.place("producer_edge", 1);
        m.variable(
            "flag",
            getriebe_store::Variable::new(getriebe_store::Type::Bool).control(),
        );
        let t = m.transition("consumer", &[p], &[]);
        m.guard(t, guard);
        let mut p = m.build();
        p.places[0].node = "producer".into();
        p.places[0].line = 2;
        p.transitions[t].line = 9;
        let report = check(&p, &Configuration::default()).unwrap();
        let d = report
            .diagnostics(&p)
            .into_iter()
            .find(|d| d.code == "E-SOUND-STUCK")
            .unwrap();
        assert_eq!((&*d.origin.node, d.origin.line), ("consumer", 9));
    }
}
