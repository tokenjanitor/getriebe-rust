//! Diagrams drawn from the process graph (LANG-003): the form of every node kind, sub-processes as frames, edges with
//! conditions and defaults, text that Mermaid would misread, the command `staturc diagram`, and `scripts/diagrams.sh`,
//! which writes the diagrams into `examples/README.md` and, with `--check`, reports diagrams that are out of date.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use statur_compiler::diagram::mermaid;
use statur_compiler::parse;

fn draw(text: &str) -> String {
    let process = parse("test.statur", text).unwrap_or_else(|d| panic!("{d:?}"));
    mermaid(&process)
}

/// The diagram of a process with the given lines, without its first line (`flowchart LR`).
fn lines(body: &str) -> Vec<String> {
    let diagram = draw(&format!("process p\n{body}\n"));
    let mut lines = diagram.lines().map(|l| l.trim().to_string());
    assert_eq!(lines.next().as_deref(), Some("flowchart LR"), "{diagram}");
    lines.collect()
}

/// The first line of the diagram of a single node.
fn node(line: &str) -> String {
    lines(line).remove(0)
}

fn has(lines: &[String], line: &str) -> bool {
    lines.iter().any(|l| l == line)
}

// LANG-003
#[test]
fn user_task() {
    assert_eq!(
        node(r#"user check "Check order" [in=total out=approved]"#),
        r#"check("Check order (user)")"#
    );
}

// LANG-003
#[test]
fn service_task() {
    assert_eq!(
        node(r#"service book "Book order""#),
        r#"book("Book order (service)")"#
    );
}

// LANG-003
#[test]
fn script_task() {
    assert_eq!(node("script sum"), r#"sum("sum (script)")"#);
}

// LANG-003
#[test]
fn send_task() {
    assert_eq!(node(r#"send mail "Mail""#), r#"mail("Mail (send)")"#);
}

// LANG-003
#[test]
fn receive_task() {
    assert_eq!(
        node(r#"receive reply "Wait" message "reply" [out=name]"#),
        r#"reply("Wait (receive message reply)")"#
    );
}

// LANG-003
#[test]
fn manual_task() {
    assert_eq!(node(r#"manual pack "Pack""#), r#"pack("Pack (manual)")"#);
}

// LANG-003
#[test]
fn rule_task() {
    assert_eq!(node(r#"rule rate "Rate""#), r#"rate("Rate (rule)")"#);
}

// LANG-003
#[test]
fn exclusive_gateway() {
    assert_eq!(
        node(r#"xor decide "Approved?""#),
        r#"decide{"× Approved?"}"#
    );
    assert_eq!(node("xor merge"), r#"merge{"×"}"#);
}

// LANG-003
#[test]
fn parallel_gateway() {
    // `+` is written as an entity code, since Mermaid would read `+ ` as a Markdown list item.
    assert_eq!(node(r#"and split "Start""#), r##"split{"#43; Start"}"##);
    assert_eq!(
        node(r#"and votes "2 of 3" [wait=2]"#),
        r##"votes{"#43; 2 of 3 (wait 2)"}"##
    );
}

// LANG-003
#[test]
fn inclusive_gateway() {
    assert_eq!(node("or some"), r#"some{"○"}"#);
}

// LANG-003
#[test]
fn event_based_gateway() {
    assert_eq!(
        node(r#"eventgw wait "Payment or deadline""#),
        r#"wait{{"Payment or deadline"}}"#
    );
}

// LANG-003
#[test]
fn start_event() {
    assert_eq!(
        node(r#"start s "Order received""#),
        r#"s(("Order received"))"#
    );
    assert_eq!(node("start s"), r#"s((" "))"#);
    assert_eq!(
        node(r#"start s "Begin" message "order" [out=amount]"#),
        r#"s(("Begin (message order)"))"#
    );
}

// LANG-003
#[test]
fn end_event() {
    let l = lines(r#"end done "Booked""#);
    assert_eq!(l[0], r#"done(("Booked"))"#);
    assert!(has(&l, "classDef end_event stroke-width:4px"), "{l:?}");
    assert!(has(&l, "class done end_event"), "{l:?}");
    assert_eq!(node("end stop terminate"), r#"stop(("terminate"))"#);
    assert_eq!(
        node(r#"end failed "Failed" error "late""#),
        r#"failed(("Failed (error late)"))"#
    );
}

// LANG-003
#[test]
fn catch_event() {
    assert_eq!(
        node(r#"catch late timer "P7D""#),
        r#"late((("timer P7D")))"#
    );
    assert_eq!(
        node(r#"catch paid "Paid" message "payment" [out=amount]"#),
        r#"paid((("Paid (message payment)")))"#
    );
}

// LANG-003
#[test]
fn throw_event() {
    assert_eq!(
        node(r#"throw note message "notice" [in=amount]"#),
        r#"note((("throw message notice")))"#
    );
}

// LANG-003
#[test]
fn boundary_event() {
    let l = lines(
        "service work\nboundary late timer \"PT30M\" on work\nboundary soon timer \"PT5M\" on work [nonint]",
    );
    assert_eq!(
        l[..5],
        [
            r#"work("work (service)")"#,
            r#"late((("timer PT30M")))"#,
            "work -.- late",
            r#"soon((("timer PT5M")))"#,
            "work -.- soon",
        ]
    );
    // A non-interrupting boundary event has a dashed border.
    assert!(has(&l, "classDef nonint stroke-dasharray:5 5"), "{l:?}");
    assert!(has(&l, "class soon nonint"), "{l:?}");
}

// LANG-003
#[test]
fn call_activity() {
    assert_eq!(
        node(r#"call invoice "Write invoice" [process=invoicing in=order out=invoice]"#),
        r#"invoice[["Write invoice (call invoicing)"]]"#
    );
}

// LANG-003
#[test]
fn sub_process() {
    let diagram = draw(
        r#"process p
start s
subprocess pack "Pack"
  start ps
  subprocess inner
    start is
    end ie
    is -> ie
  end pe
  ps -> inner -> pe
end e
s -> pack -> e
"#,
    );
    let expected = r#"flowchart LR
    s((" "))
    subgraph pack ["Pack"]
        direction LR
        ps((" "))
        subgraph inner ["inner"]
            direction LR
            is((" "))
            ie((" "))
            is --> ie
        end
        pe((" "))
        ps --> inner
        inner --> pe
    end
    e((" "))
    s --> pack
    pack --> e
    classDef end_event stroke-width:4px
    class ie,pe,e end_event
"#;
    assert_eq!(diagram, expected);
}

// LANG-003
#[test]
fn event_sub_process() {
    let l = lines(
        "subprocess handler \"Handler\" event\n  start hs error \"failed\" [nonint]\n  end he\n  hs -> he",
    );
    assert_eq!(l[0], r#"subgraph handler ["Handler (event)"]"#);
    assert!(has(&l, "style handler stroke-dasharray:5 5"), "{l:?}");
    // The start of a non-interrupting event sub-process has a dashed border.
    assert!(has(&l, "class hs nonint"), "{l:?}");
}

// LANG-003
#[test]
fn edges_show_conditions_and_defaults() {
    let l = lines(
        "data reminders: int[0..3] control\nxor again\nservice a\nservice b\nservice c\nagain -[reminders < 3]-> a\nagain ==> b\na -> c",
    );
    assert!(has(&l, r##"again -->|"reminders #lt; 3"| a"##), "{l:?}");
    assert!(has(&l, r#"again ==>|"default"| b"#), "{l:?}");
    assert!(has(&l, "a --> c"), "{l:?}");
}

// LANG-003
#[test]
fn loops_and_multi_instance_are_marked() {
    assert_eq!(
        node("data ok: bool\nuser ask \"Ask\" [loop while=(not ok)]"),
        r#"ask("Ask ↻ (user)")"#
    );
    assert_eq!(
        node("call c \"Call\" [process=other multi=parallel count=3]"),
        r#"c[["Call ||| (call other)"]]"#
    );
    assert_eq!(
        node("data items: list(text)\nrule r [multi=sequential over=items]"),
        r#"r("r ≡ (rule)")"#
    );
    assert_eq!(
        node(
            "data ok: bool\nsubprocess sub \"Inner\" [loop while=(ok)]\n  start s\n  end e\n  s -> e"
        ),
        r#"subgraph sub ["Inner ↻"]"#
    );
}

// LANG-003
#[test]
fn text_is_escaped() {
    // Quotes, HTML and Markdown in labels and conditions reach the reader as written.
    assert_eq!(
        node(r#"user a "<b>bold</b> & *b* _c_ `d` [e](f) #1""#),
        r##"a("#lt;b#gt;bold#lt;/b#gt; #amp; #42;b#42; #95;c#95; #96;d#96; #91;e#93;(f) #35;1 (user)")"##
    );
    assert_eq!(node(r#"user a "- item""#), r##"a("#45; item (user)")"##);
    assert_eq!(node(r#"user a "1. item""#), r##"a("1#46; item (user)")"##);
    assert_eq!(
        node(r#"user a "see http://x""#),
        r##"a("see http#58;//x (user)")"##
    );
    // Within a word, `_` stays as it is.
    assert_eq!(
        node("user check_order"),
        r#"check_order("check_order (user)")"#
    );
    let l = lines("data name: text\nxor x\nservice a\nservice b\nx -[name = \"a\"]-> a\nx ==> b");
    assert!(has(&l, r##"x -->|"name = #quot;a#quot;"| a"##), "{l:?}");
}

// LANG-003
#[test]
fn ids_that_mermaid_reserves_are_renamed() {
    let l = lines("start s\nservice end\nend style\ns -> end -> style");
    assert!(has(&l, r#"End("end (service)")"#), "{l:?}");
    assert!(has(&l, "s --> End"), "{l:?}");
    assert!(has(&l, "End --> Style"), "{l:?}");
    assert!(has(&l, "class Style end_event"), "{l:?}");
}

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn staturc(args: &[&Path]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_staturc"))
        .args(args)
        .output()
        .unwrap()
}

// LANG-003
#[test]
fn staturc_draws_a_file() {
    let file = examples_dir().join("intro/approval.statur");
    let out = staturc(&[Path::new("diagram"), &file]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), draw(&text));

    let bad = Path::new(env!("CARGO_TARGET_TMPDIR")).join("diagram-bad.statur");
    std::fs::write(&bad, "process bad\nstart\n").unwrap();
    let failed = staturc(&[Path::new("diagram"), &bad]);
    assert_eq!(failed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&failed.stderr).contains("E-SYNTAX"));

    let two = staturc(&[Path::new("diagram"), &file, &file]);
    assert_eq!(two.status.code(), Some(2));
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

fn diagrams_script(root: &Path, check: bool) -> Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/diagrams.sh");
    let mut command = Command::new("bash");
    command.arg(script).arg("--root").arg(root);
    if check {
        command.arg("--check");
    }
    command
        .env("STATURC", env!("CARGO_BIN_EXE_staturc"))
        .env("STATUR_STATE", "none")
        .output()
        .unwrap()
}

// LANG-003
#[test]
fn diagrams_script_reports_stale_diagrams() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("diagrams-script");
    let _ = std::fs::remove_dir_all(&root);
    copy_dir(&examples_dir(), &root.join("examples"));
    let readme = root.join("examples/README.md");
    let original = std::fs::read_to_string(&readme).unwrap();
    assert!(
        original.contains("<!-- diagram: intro/approval.statur -->"),
        "examples/README.md has no diagram of the approval example"
    );

    // Written by the script, the diagrams are up to date.
    let written = diagrams_script(&root, false);
    assert!(
        written.status.success(),
        "{}",
        String::from_utf8_lossy(&written.stderr)
    );
    let check = diagrams_script(&root, true);
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );

    // An example changed without new diagrams fails the check, which changes nothing.
    let file = root.join("examples/intro/approval.statur");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("\"Book order\"", "\"Book the order\"")).unwrap();
    let before = std::fs::read_to_string(&readme).unwrap();
    let stale = diagrams_script(&root, true);
    assert_eq!(stale.status.code(), Some(1));
    let report = String::from_utf8_lossy(&stale.stderr);
    assert!(report.contains("out of date"), "{report}");
    assert!(report.contains("Book the order"), "{report}");
    assert_eq!(std::fs::read_to_string(&readme).unwrap(), before);

    // Writing the diagrams again makes the check pass.
    assert!(diagrams_script(&root, false).status.success());
    assert!(diagrams_script(&root, true).status.success());
    assert!(
        std::fs::read_to_string(&readme)
            .unwrap()
            .contains("Book the order (service)")
    );

    // A diagram without an end marker, or of a file that cannot be read, is an error.
    std::fs::write(&readme, "<!-- diagram: intro/approval.statur -->\n").unwrap();
    let open = diagrams_script(&root, true);
    assert_eq!(open.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&open.stderr).contains("no end marker"));
    std::fs::write(
        &readme,
        "<!-- diagram: intro/missing.statur -->\n<!-- end diagram -->\n",
    )
    .unwrap();
    let missing = diagrams_script(&root, true);
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("cannot draw intro/missing.statur"));
}
