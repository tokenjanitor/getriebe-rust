//! Model-check diagnostics through the compiler CLI and the reusable checker report.
use getriebe_check::{Configuration, Policy, Property, Severity};
use getriebe_compiler::{Source, compile};
use std::{path::Path, process::Command};

const BAD: &str = "process wrong\nstart s\nxor choice\nservice a\nservice b\nand join\nend e\ns -> choice\nchoice -[true]-> a\nchoice ==> b\na -> join\nb -> join\njoin -> e\n";

// LANG-007, TRANS-001, SOUND-011, SOUND-012: stable codes and source node traces, independent of message wording.
#[test]
fn a_flawed_model_names_the_join_and_the_run() {
    let bundle = compile(&[Source {
        file: "wrong.getriebe",
        text: BAD,
    }])
    .unwrap();
    let p = &bundle.processes[0];
    let c = Configuration::default().with_policy(Property::Complete, Policy::Enforce);
    let r = getriebe_check::check(p, &c).unwrap();
    let diagnostics = r.diagnostics(p);
    let stuck = diagnostics
        .iter()
        .find(|d| d.code == "E-SOUND-STUCK")
        .unwrap();
    assert_eq!(stuck.severity, Severity::Error);
    assert_eq!(
        (&*stuck.origin.node, &*stuck.origin.file, stuck.origin.line),
        ("join", "wrong.getriebe", 6)
    );
    assert_eq!(
        stuck
            .trace
            .iter()
            .map(|s| s.origin.node.as_str())
            .collect::<Vec<_>>(),
        ["choice", "a", "a", "a"]
    );
    assert!(
        stuck
            .trace
            .iter()
            .all(|s| s.origin.file == "wrong.getriebe" && s.origin.line > 0)
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "W-SOUND-DEAD" && d.origin.node == "join")
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "I-SOUND-FAILURE" && d.origin.node == "a")
    );
    assert!(r.source_text(p).contains("wrong.getriebe:6: E-SOUND-STUCK"));
}

fn cli(args: &[&str]) -> std::process::Output {
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("soundness-wrong.getriebe");
    std::fs::write(&file, BAD).unwrap();
    Command::new(env!("CARGO_BIN_EXE_getriebec"))
        .arg("check")
        .args(args)
        .arg(file)
        .output()
        .unwrap()
}

// SOUND-009, SOUND-010, SOUND-013: default warn accepts; enforce rejects; explicit skip omits the check.
#[test]
fn cli_applies_profiles_and_individual_policies() {
    let warn = cli(&[]);
    assert!(warn.status.success());
    assert!(String::from_utf8_lossy(&warn.stderr).contains("E-SOUND-STUCK"));
    let enforce = cli(&["--profile", "standard", "--policy", "P-COMPLETE=enforce"]);
    assert_eq!(enforce.status.code(), Some(1));
    let no_sound = cli(&["--no-sound"]);
    assert!(no_sound.status.success());
    assert!(!String::from_utf8_lossy(&no_sound.stderr).contains("SOUND"));
    let skipped = cli(&["--policy", "skip"]);
    assert!(skipped.status.success());
    assert!(!String::from_utf8_lossy(&skipped.stderr).contains("SOUND"));
    assert_eq!(cli(&["--profile", "typo"]).status.code(), Some(2));
    assert_eq!(cli(&["--policy", "P-TYPO=enforce"]).status.code(), Some(2));
}

// SOUND-009, SOUND-010, SOUND-013: entry examples and main example 1 are accepted under default warn;
// their structural checks still run when the model check is disabled.
#[test]
fn cli_accepts_the_entry_examples_and_main_example_one() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let files = [
        "intro/approval.getriebe",
        "intro/invoicing.getriebe",
        "intro/parallel.getriebe",
        "intro/waiting.getriebe",
        "main/crash-recovery.getriebe",
    ];
    let output = Command::new(env!("CARGO_BIN_EXE_getriebec"))
        .arg("check")
        .args(files.map(|file| root.join(file)))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("I-SOUND-UNKNOWN"));
}

// TRANS-001, SOUND-011: an inlined call keeps the called node's source file, rather than the caller's location.
#[test]
fn an_inlined_counterexample_keeps_the_called_source() {
    let caller = "process caller\nstart s\ncall c [process=wrong]\nend e\ns -> c -> e\n";
    let b = compile(&[
        Source {
            file: "caller.getriebe",
            text: caller,
        },
        Source {
            file: "called.getriebe",
            text: BAD,
        },
    ])
    .unwrap();
    let p = &b.processes[0];
    let report = getriebe_check::check(p, &Configuration::default()).unwrap();
    let d = report
        .diagnostics(p)
        .into_iter()
        .find(|d| d.code == "E-SOUND-STUCK")
        .unwrap();
    assert_eq!(
        (&*d.origin.file, &*d.origin.node, d.origin.line),
        ("called.getriebe", "join", 6)
    );
    assert!(
        d.trace
            .iter()
            .any(|s| s.origin.file == "called.getriebe" && s.origin.node == "a")
    );
}

// SOUND-005, SOUND-012, LANG-007, TRANS-001: an unset control guard blocks its consumer, not the task
// that produced the marked edge; source data and the CLI must point to the gateway's declaration.
#[test]
fn an_unset_approval_guard_names_the_waiting_gateway() {
    let file = "examples/intro/approval.getriebe";
    let text = include_str!("../../../examples/intro/approval.getriebe");
    let bundle = compile(&[Source { file, text }]).unwrap();
    let p = &bundle.processes[0];
    let report = getriebe_check::check(p, &Configuration::default()).unwrap();
    let d = report
        .diagnostics(p)
        .into_iter()
        .find(|d| d.code == "E-SOUND-STUCK")
        .unwrap();
    assert_eq!(
        (&*d.origin.node, &*d.origin.file, d.origin.line),
        ("decide", file, 11)
    );
    assert!(d.related.iter().all(|origin| origin.node == "decide"));
    assert!(
        report
            .source_text(p)
            .contains("approval.getriebe:11: E-SOUND-STUCK")
    );

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/intro/approval.getriebe");
    let output = Command::new(env!("CARGO_BIN_EXE_getriebec"))
        .arg("check")
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("approval.getriebe:11: E-SOUND-STUCK")
    );
}

// SOUND-004, SOUND-010, SOUND-013: CLI enforce exercises the real example with its explicit assumption, rather than
// treating the success of default warn as proof. Missing start data remain a real finding for the corrected file.
#[test]
fn cli_checks_main_example_four_under_enforce() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/main");
    for (file, start_set, exit) in [
        ("flawed-release.getriebe", true, 1),
        ("corrected-release.getriebe", true, 0),
        ("corrected-release.getriebe", false, 1),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_getriebec"));
        command.args(["check", "--policy", "enforce"]);
        if start_set {
            command.args(["--start-set", "large"]);
        }
        let output = command.arg(root.join(file)).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(exit), "{file}: {stderr}");
        assert!(!stderr.contains("I-SOUND-UNKNOWN"));
        assert_eq!(stderr.contains("E-SOUND-STUCK"), exit == 1);
        if exit == 0 {
            assert!(
                !stderr.contains("E-SOUND-") && !stderr.contains("W-SOUND-DEAD"),
                "{stderr}"
            );
        }
    }
}

// SOUND-004, SOUND-010, SOUND-013: every introductory example and main example 1 also passes the CLI under enforce,
// with the same assumptions as the data-API verdict test. No warning policy hides a violated property.
#[test]
fn cli_enforces_the_positive_entry_examples() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for (files, start_set) in [
        (vec!["intro/approval.getriebe"], Some("approved")),
        (
            vec!["intro/parallel.getriebe", "intro/invoicing.getriebe"],
            None,
        ),
        (vec!["intro/waiting.getriebe"], Some("reminders")),
        (vec!["main/crash-recovery.getriebe"], None),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_getriebec"));
        command.args(["check", "--policy", "enforce"]);
        if let Some(variable) = start_set {
            command.args(["--start-set", variable]);
        }
        let output = command
            .args(files.iter().map(|f| root.join(f)))
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{files:?}: {stderr}");
        for code in ["E-SOUND-", "W-SOUND-DEAD", "I-SOUND-UNKNOWN"] {
            assert!(!stderr.contains(code), "{files:?}: {stderr}");
        }
    }
}
