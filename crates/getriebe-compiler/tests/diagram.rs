//! Diagrams drawn from the process graph (LANG-003): the form of every node kind, sub-processes as frames, edges with
//! conditions and defaults, text that Mermaid would misread, the command `getriebec diagram`, and `scripts/diagrams.sh`,
//! which writes the diagrams into `examples/README.md` and, with `--check`, reports diagrams that are out of date.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use getriebe_compiler::diagram::mermaid;
use getriebe_compiler::parse;

fn draw(text: &str) -> String {
    let process = parse("test.getriebe", text).unwrap_or_else(|d| panic!("{d:?}"));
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
        r#"n_check("Check order (user)")"#
    );
}

// LANG-003
#[test]
fn service_task() {
    assert_eq!(
        node(r#"service book "Book order""#),
        r#"n_book("Book order (service)")"#
    );
}

// LANG-003
#[test]
fn script_task() {
    assert_eq!(node("script sum"), r#"n_sum("sum (script)")"#);
}

// LANG-003
#[test]
fn send_task() {
    assert_eq!(node(r#"send mail "Mail""#), r#"n_mail("Mail (send)")"#);
}

// LANG-003
#[test]
fn receive_task() {
    assert_eq!(
        node(r#"receive reply "Wait" message "reply" [out=name]"#),
        r#"n_reply("Wait (receive message reply)")"#
    );
}

// LANG-003
#[test]
fn manual_task() {
    assert_eq!(node(r#"manual pack "Pack""#), r#"n_pack("Pack (manual)")"#);
}

// LANG-003
#[test]
fn rule_task() {
    assert_eq!(node(r#"rule rate "Rate""#), r#"n_rate("Rate (rule)")"#);
}

// LANG-003
#[test]
fn exclusive_gateway() {
    assert_eq!(
        node(r#"xor decide "Approved?""#),
        r#"n_decide{"× Approved?"}"#
    );
    assert_eq!(node("xor merge"), r#"n_merge{"×"}"#);
}

// LANG-003
#[test]
fn parallel_gateway() {
    // `+` is written as an entity code, since Mermaid would read `+ ` as a Markdown list item.
    assert_eq!(node(r#"and split "Start""#), r##"n_split{"#43; Start"}"##);
    assert_eq!(
        node(r#"and votes "2 of 3" [wait=2]"#),
        r##"n_votes{"#43; 2 of 3 (wait 2)"}"##
    );
}

// LANG-003
#[test]
fn inclusive_gateway() {
    assert_eq!(node("or some"), r#"n_some{"○"}"#);
}

// LANG-003
#[test]
fn event_based_gateway() {
    assert_eq!(
        node(r#"eventgw wait "Payment or deadline""#),
        r#"n_wait{{"Payment or deadline"}}"#
    );
}

// LANG-003
#[test]
fn start_event() {
    assert_eq!(
        node(r#"start s "Order received""#),
        r#"n_s(("Order received"))"#
    );
    assert_eq!(node("start s"), r#"n_s((" "))"#);
    assert_eq!(
        node(r#"start s "Begin" message "order" [out=amount]"#),
        r#"n_s(("Begin (message order)"))"#
    );
}

// LANG-003
#[test]
fn end_event() {
    let l = lines(r#"end done "Booked""#);
    assert_eq!(l[0], r#"n_done(("Booked"))"#);
    assert!(has(&l, "classDef end_event stroke-width:4px"), "{l:?}");
    assert!(has(&l, "class n_done end_event"), "{l:?}");
    assert_eq!(node("end stop terminate"), r#"n_stop(("terminate"))"#);
    assert_eq!(
        node(r#"end failed "Failed" error "late""#),
        r#"n_failed(("Failed (error late)"))"#
    );
}

// LANG-003
#[test]
fn catch_event() {
    assert_eq!(
        node(r#"catch late timer "P7D""#),
        r#"n_late((("timer P7D")))"#
    );
    assert_eq!(
        node(r#"catch paid "Paid" message "payment" [out=amount]"#),
        r#"n_paid((("Paid (message payment)")))"#
    );
}

// LANG-003
#[test]
fn throw_event() {
    assert_eq!(
        node(r#"throw note message "notice" [in=amount]"#),
        r#"n_note((("throw message notice")))"#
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
            r#"n_work("work (service)")"#,
            r#"n_late((("timer PT30M")))"#,
            "n_work -.- n_late",
            r#"n_soon((("timer PT5M")))"#,
            "n_work -.- n_soon",
        ]
    );
    // A non-interrupting boundary event has a dashed border.
    assert!(has(&l, "classDef nonint stroke-dasharray:5 5"), "{l:?}");
    assert!(has(&l, "class n_soon nonint"), "{l:?}");
}

// LANG-003
#[test]
fn call_activity() {
    assert_eq!(
        node(r#"call invoice "Write invoice" [process=invoicing in=order out=invoice]"#),
        r#"n_invoice[["Write invoice (call invoicing)"]]"#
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
    n_s((" "))
    subgraph n_pack ["Pack"]
        direction LR
        n_ps((" "))
        subgraph n_inner ["inner"]
            direction LR
            n_is((" "))
            n_ie((" "))
            n_is --> n_ie
        end
        n_pe((" "))
        n_ps --> n_inner
        n_inner --> n_pe
    end
    n_e((" "))
    n_s --> n_pack
    n_pack --> n_e
    classDef end_event stroke-width:4px
    class n_ie,n_pe,n_e end_event
"#;
    assert_eq!(diagram, expected);
}

// LANG-003
#[test]
fn event_sub_process() {
    let l = lines(
        "subprocess handler \"Handler\" event\n  start hs error \"failed\" [nonint]\n  end he\n  hs -> he",
    );
    assert_eq!(l[0], r#"subgraph n_handler ["Handler (event)"]"#);
    assert!(has(&l, "style n_handler stroke-dasharray:5 5"), "{l:?}");
    // The start of a non-interrupting event sub-process has a dashed border.
    assert!(has(&l, "class n_hs nonint"), "{l:?}");
}

// LANG-003
#[test]
fn edges_show_conditions_and_defaults() {
    let l = lines(
        "data reminders: int[0..3] control\nxor again\nservice a\nservice b\nservice c\nagain -[reminders < 3]-> a\nagain ==> b\na -> c",
    );
    assert!(has(&l, r##"n_again -->|"reminders #lt; 3"| n_a"##), "{l:?}");
    assert!(has(&l, r#"n_again ==>|"default"| n_b"#), "{l:?}");
    assert!(has(&l, "n_a --> n_c"), "{l:?}");
}

// LANG-003
#[test]
fn loops_and_multi_instance_are_marked() {
    assert_eq!(
        node("data ok: bool\nuser ask \"Ask\" [loop while=(not ok)]"),
        r#"n_ask("Ask ↻ (user)")"#
    );
    assert_eq!(
        node("call c \"Call\" [process=other multi=parallel count=3]"),
        r#"n_c[["Call ||| (call other)"]]"#
    );
    assert_eq!(
        node("data items: list(text)\nrule r [multi=sequential over=items]"),
        r#"n_r("r ≡ (rule)")"#
    );
    assert_eq!(
        node(
            "data ok: bool\nsubprocess sub \"Inner\" [loop while=(ok)]\n  start s\n  end e\n  s -> e"
        ),
        r#"subgraph n_sub ["Inner ↻"]"#
    );
}

// LANG-003
#[test]
fn text_is_escaped() {
    // Quotes, HTML and Markdown in labels and conditions reach the reader as written.
    assert_eq!(
        node(r#"user a "<b>bold</b> & *b* _c_ `d` [e](f) #1""#),
        r##"n_a("#lt;b#gt;bold#lt;/b#gt; #amp; #42;b#42; #95;c#95; #96;d#96; #91;e#93;(f) #35;1 (user)")"##
    );
    assert_eq!(node(r#"user a "- item""#), r##"n_a("#45; item (user)")"##);
    assert_eq!(node(r#"user a "1. item""#), r##"n_a("1#46; item (user)")"##);
    assert_eq!(
        node(r#"user a "see http://x $$x$$ fa:fa-car""#),
        r##"n_a("see http#58;//x #36;#36;x#36;#36; fa#58;fa-car (user)")"##
    );
    // Within a word, `_` stays as it is.
    assert_eq!(
        node("user check_order"),
        r#"n_check_order("check_order (user)")"#
    );
    let l = lines("data name: text\nxor x\nservice a\nservice b\nx -[name = \"a\"]-> a\nx ==> b");
    assert!(has(&l, r##"n_x -->|"name = #quot;a#quot;"| n_a"##), "{l:?}");
}

// LANG-003
#[test]
fn ids_are_prefixed() {
    // Mermaid reads `end`, `style`, `href`, `_self` and others as syntax; every id of the notation is valid, so all
    // get the prefix `n_`.
    let l = lines("start _self\nservice end\nend style\n_self -> end -> style");
    assert!(has(&l, r#"n_end("end (service)")"#), "{l:?}");
    assert!(has(&l, "n__self --> n_end"), "{l:?}");
    assert!(has(&l, "n_end --> n_style"), "{l:?}");
    assert!(has(&l, "class n_style end_event"), "{l:?}");
}

// LANG-003
#[test]
fn blank_labels_are_left_out() {
    // Mermaid rejects an empty quoted text.
    assert_eq!(node(r#"start s """#), r#"n_s((" "))"#);
    assert_eq!(node(r#"eventgw g " ""#), r#"n_g{{" "}}"#);
    assert_eq!(node(r#"catch c "" timer "P1D""#), r#"n_c((("timer P1D")))"#);
    assert_eq!(node(r#"user u """#), r#"n_u("u (user)")"#);
    assert_eq!(
        node("subprocess sp \" \"\n  start s\n  end e\n  s -> e"),
        r#"subgraph n_sp ["sp"]"#
    );
}

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn getriebec(args: &[&Path]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_getriebec"))
        .args(args)
        .output()
        .unwrap()
}

// LANG-003
#[test]
fn getriebec_draws_a_file() {
    let file = examples_dir().join("intro/approval.getriebe");
    let out = getriebec(&[Path::new("diagram"), &file]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), draw(&text));

    let bad = Path::new(env!("CARGO_TARGET_TMPDIR")).join("diagram-bad.getriebe");
    std::fs::write(&bad, "process bad\nstart\n").unwrap();
    let failed = getriebec(&[Path::new("diagram"), &bad]);
    assert_eq!(failed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&failed.stderr).contains("E-SYNTAX"));

    let two = getriebec(&[Path::new("diagram"), &file, &file]);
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
        .env("GETRIEBEC", env!("CARGO_BIN_EXE_getriebec"))
        .env("GETRIEBE_STATE", "none")
        .output()
        .unwrap()
}

// LANG-003
#[test]
fn diagrams_script_reports_stale_diagrams() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("diagrams-script-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    copy_dir(&examples_dir(), &root.join("examples"));
    let readme = root.join("examples/README.md");
    let original = std::fs::read_to_string(&readme).unwrap();
    assert!(
        original.contains("<!-- diagram: intro/approval.getriebe -->"),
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
    let file = root.join("examples/intro/approval.getriebe");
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
    std::fs::write(&readme, "<!-- diagram: intro/approval.getriebe -->\n").unwrap();
    let open = diagrams_script(&root, true);
    assert_eq!(open.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&open.stderr).contains("no end marker"));
    std::fs::write(
        &readme,
        "<!-- diagram: intro/missing.getriebe -->\n<!-- end diagram -->\n",
    )
    .unwrap();
    let missing = diagrams_script(&root, true);
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("cannot draw intro/missing.getriebe")
    );

    // A marker that is not well formed, an end marker without a diagram and a marker inside a diagram are errors, so
    // that a typo cannot hide a diagram from the check.
    for (readme_text, message) in [
        (
            "<!-- diagram:intro/approval.getriebe -->\n<!-- end diagram -->\n",
            "malformed marker",
        ),
        (
            "<!-- diagram: -->\n<!-- end diagram -->\n",
            "malformed marker",
        ),
        (
            "text\n<!-- end diagram -->\n",
            "end marker outside a diagram",
        ),
        (
            "<!-- diagram: intro/approval.getriebe -->\n<!-- diagram: intro/waiting.getriebe -->\n<!-- end diagram -->\n",
            "marker inside the diagram",
        ),
    ] {
        std::fs::write(&readme, readme_text).unwrap();
        let result = diagrams_script(&root, true);
        assert_eq!(result.status.code(), Some(1), "{readme_text}");
        let report = String::from_utf8_lossy(&result.stderr);
        assert!(report.contains(message), "{readme_text}: {report}");
    }

    // Blanks and a carriage return after a marker do not hide the diagram.
    std::fs::write(
        &readme,
        "<!-- diagram: intro/approval.getriebe --> \r\n```mermaid\nold\n```\n<!-- end diagram -->\r\n",
    )
    .unwrap();
    let crlf = diagrams_script(&root, true);
    assert_eq!(crlf.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&crlf.stderr).contains("out of date"));
    let _ = std::fs::remove_dir_all(&root);
}
