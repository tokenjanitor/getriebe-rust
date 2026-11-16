//! Known flaws and the boundary between structural checks and model checking.
//! Only `without_structural_check` deliberately feeds a rejected graph to the internal translator: this is a
//! counterfactual test of removing a prerequisite, never an alternate compilation path for applications.
use crate::{Code, Source, compile, parse};
use statur_check::{Configuration, Finding, Property, StepKind, Verdict};
use statur_store::Process;

fn compiled(text: &str) -> Process {
    compile(&[Source {
        file: "catalog.statur",
        text,
    }])
    .unwrap()
    .processes
    .remove(0)
}

fn without_structural_check(text: &str, code: Code) -> Process {
    let source = Source {
        file: "catalog.statur",
        text,
    };
    let errors = compile(&[source]).unwrap_err();
    assert_eq!(errors.iter().map(|d| d.code).collect::<Vec<_>>(), [code]);
    let graph = parse(source.file, text).unwrap();
    crate::translate::bundle(&[graph], &[source])
        .unwrap()
        .processes
        .remove(0)
}

const XOR_AND: &str = "process p\ndata choice: bool control\nstart s\nxor split\nservice a\nservice b\nand join\nend e\ns -> split\nsplit -[choice]-> a\nsplit ==> b\na -> join\nb -> join\njoin -> e\n";
const AND_XOR: &str = "process p\nstart s\nand split\nxor merge\nend e\ns -> split\nsplit -> merge\nsplit -> merge\nmerge -> e\n";
const LOOP: &str = "process p\nstart s\nxor spin\ns -> spin\nspin -> spin\n";
const EVENT_EXIT: &str = "process p\nstart s\neventgw wait\ncatch good timer \"PT1H\"\ncatch bad timer \"PT2H\"\nxor spin\nend e\ns -> wait\nwait -> good -> e\nwait -> bad -> spin\nspin -> spin\n";
const NO_DEFAULT: &str =
    "process p\ndata ok: bool control\nstart s\nxor route\nend e\ns -> route\nroute -[ok]-> e\n";
const TWO_ENDS: &str = "process p\nstart s\nsubprocess b\n  start bs\n  and split\n  end left\n  end right\n  bs -> split\n  split -> left\n  split -> right\nend e\ns -> b -> e\n";

// SOUND-004, SOUND-005, SOUND-006, SOUND-007, SOUND-008, SOUND-011, LANG-002, LANG-012: the six baseline flaws, with codes and source traces.
#[test]
fn known_flaws() {
    use Verdict::{Holds as H, Unknown as U, Violated as V};
    let cases = [
        (
            compiled(XOR_AND),
            Some("choice"),
            [V, H, V],
            "E-SOUND-STUCK",
            "join",
            vec!["split", "b", "b", "b"],
        ),
        (
            compiled(AND_XOR),
            None,
            [U, V, U],
            "E-SOUND-UNSAFE",
            "merge",
            vec!["split", "merge", "merge"],
        ),
        (
            compiled(LOOP),
            None,
            [V, H, H],
            "E-SOUND-STUCK",
            "spin",
            vec![],
        ),
        (
            compiled(EVENT_EXIT),
            None,
            [V, H, H],
            "E-SOUND-STUCK",
            "spin",
            vec!["wait", "wait", "bad"],
        ),
        (
            without_structural_check(NO_DEFAULT, Code::XorNoDefault),
            Some("ok"),
            [V, H, H],
            "E-SOUND-STUCK",
            "route",
            vec![],
        ),
        (
            without_structural_check(TWO_ENDS, Code::BlockSplit),
            None,
            [U, V, U],
            "E-SOUND-UNSAFE",
            "b",
            vec!["b", "split", "left", "right"],
        ),
    ];
    for (process, start_set, verdicts, code, node, trace) in cases {
        let mut config = Configuration::default();
        if let Some(name) = start_set {
            config = config.with_start_set(name);
        }
        let report = statur_check::check(&process, &config).unwrap();
        assert_eq!(
            Property::ALL.map(|p| report.verdict(p)),
            verdicts,
            "{}",
            report.source_text(&process)
        );
        assert!(!report.exploration.budget_reached);
        let diagnostic = report
            .diagnostics(&process)
            .into_iter()
            .find(|d| d.code == code)
            .unwrap();
        assert_eq!(diagnostic.origin.node, node);
        assert_eq!(
            diagnostic
                .trace
                .iter()
                .map(|s| s.origin.node.as_str())
                .collect::<Vec<_>>(),
            trace
        );
        assert!(
            diagnostic
                .trace
                .iter()
                .all(|s| s.origin.file == "catalog.statur" && s.origin.line > 0)
        );
        assert_eq!(report, statur_check::check(&process, &config).unwrap());
        match code {
            "E-SOUND-UNSAFE" => {
                let Finding::Unsafe {
                    tokens,
                    counterexample,
                    ..
                } = &report.property(Property::Safe).findings[0]
                else {
                    panic!("expected capacity finding")
                };
                assert_eq!(*tokens, 2);
                assert!(counterexample.end.tokens.iter().any(|(_, n)| *n == 2));
            }
            _ => {
                let Finding::Stuck { counterexample, .. } =
                    &report.property(Property::Complete).findings[0]
                else {
                    panic!("expected stuck finding")
                };
                if start_set == Some("ok") {
                    // A missing default is a real gap for false, independently of the unset case.
                    assert_eq!(
                        counterexample.start,
                        [("ok".to_string(), statur_store::Value::Bool(false))]
                    );
                }
                if start_set == Some("choice") {
                    assert_eq!(counterexample.end.waiting.len(), 1);
                    let missing = counterexample.end.waiting[0].missing[0];
                    assert_eq!(process.places[missing].name, "a->join");
                }
                if trace == ["wait", "wait", "bad"] {
                    assert_eq!(
                        counterexample
                            .steps
                            .iter()
                            .map(|s| s.kind)
                            .collect::<Vec<_>>(),
                        [StepKind::Fire, StepKind::Expire, StepKind::Fire]
                    );
                }
            }
        }
    }
}

// LANG-012, TRANS-014, TRANS-015, SOUND-005, SOUND-006, SOUND-007: the old graph checks are not equivalent to the
// properties. A gateway on only one parallel branch can be sound; terminate may cancel the other branch of a block.
// Removing the graph checks would admit these models without any soundness finding, changing the supported language.
#[test]
fn structural_prerequisites_are_not_replaced_by_the_three_properties() {
    let gateway = "process p\nstart s\nand split\neventgw wait\ncatch t timer \"PT1H\"\nend a\nend b\ns -> split\nsplit -> a\nsplit -> wait -> t -> b\n";
    let terminate = TWO_ENDS
        .replace("end left", "end left terminate")
        .replace("end right", "end right terminate");
    for (text, code) in [
        (gateway, Code::EventGwParallel),
        (terminate.as_str(), Code::BlockSplit),
    ] {
        let process = without_structural_check(text, code);
        let report = statur_check::check(&process, &Configuration::default()).unwrap();
        for property in Property::ALL {
            assert_eq!(
                report.verdict(property),
                Verdict::Holds,
                "{}",
                report.source_text(&process)
            );
        }
        assert!(report.exploration.exhaustive);
    }
}
