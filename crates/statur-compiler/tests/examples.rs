//! The example files under `examples/` pass the checks as one bundle, and every file survives the round trip
//! source → process graph → notation → process graph (LANG-010). A model that uses every construct of the grammar
//! survives the round trip too (LANG-011: the parser reads the whole grammar).

use std::path::{Path, PathBuf};
use std::process::Command;

use statur_compiler::graph::{Block, Process};
use statur_compiler::{Code, Source, check, check_graphs, parse};

/// Drafts that use constructs the compiler does not translate yet. They stay out of the bundle of the example files;
/// `drafts_wait_for_their_constructs` shows that `E-NOT-YET` is all that the checks have against them.
const DRAFTS: &[&str] = &[
    "intro/ordering.statur",
    "intro/payment.statur",
    "main/timeout-cancel.statur",
    "main/multi-approval.statur",
];

fn examples() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "statur") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut paths = Vec::new();
    walk(&root, &mut paths);
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let name = p.strip_prefix(&root).unwrap().display().to_string();
            (name, std::fs::read_to_string(&p).unwrap())
        })
        .collect()
}

/// The graph without its source lines, which a round trip does not keep.
fn without_lines(mut p: Process) -> Process {
    fn block(b: &mut Block) {
        for n in &mut b.nodes {
            n.line = 0;
            n.attrs.iter_mut().for_each(|a| a.line = 0);
            if let Some(inner) = &mut n.block {
                block(inner);
            }
        }
        b.edges.iter_mut().for_each(|e| e.line = 0);
    }
    p.line = 0;
    p.data.iter_mut().for_each(|d| d.line = 0);
    p.effects.iter_mut().for_each(|a| a.line = 0);
    block(&mut p.body);
    p
}

fn round_trip(file: &str, text: &str) {
    let first = parse(file, text).unwrap_or_else(|d| panic!("{file}: {d:?}"));
    let written = first.to_string();
    let second =
        parse(file, &written).unwrap_or_else(|d| panic!("{file}, written:\n{written}\n{d:?}"));
    assert_eq!(second.to_string(), written, "{file}: writing is not stable");
    assert_eq!(
        without_lines(second),
        without_lines(first),
        "{file}: round trip changes the graph:\n{written}"
    );
}

// LANG-010, LANG-012
#[test]
fn introductory_examples_pass_the_checks() {
    let files: Vec<(String, String)> = examples()
        .into_iter()
        .filter(|(f, _)| !DRAFTS.contains(&f.as_str()))
        .collect();
    for name in ["approval", "invoicing", "parallel", "waiting"] {
        let file = format!("intro/{name}.statur");
        assert!(files.iter().any(|(f, _)| *f == file), "{file} is missing");
    }
    let sources: Vec<Source> = files
        .iter()
        .map(|(file, text)| Source { file, text })
        .collect();
    let processes = check(&sources).unwrap_or_else(|d| {
        panic!(
            "{}",
            d.iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    assert_eq!(processes.len(), files.len());
}

// LANG-011: the drafts read, and only the constructs that are not translated yet stand in their way. They are checked
// as one bundle, so that the messages between them pass the checks of LANG-016 to LANG-018.
#[test]
fn drafts_wait_for_their_constructs() {
    let files = examples();
    let sources: Vec<Source> = DRAFTS
        .iter()
        .map(|draft| {
            let (file, text) = files
                .iter()
                .find(|(f, _)| f == draft)
                .unwrap_or_else(|| panic!("{draft} is missing"));
            Source { file, text }
        })
        .collect();
    let diagnostics = check(&sources).expect_err("the drafts use constructs of later milestones");
    for draft in DRAFTS {
        assert!(
            diagnostics.iter().any(|d| d.file == *draft),
            "{draft} has no E-NOT-YET"
        );
    }
    assert!(
        diagnostics.iter().all(|d| d.code == Code::NotYet),
        "{diagnostics:?}"
    );
}

// LANG-010: the checks take graphs from any reader; here, a graph changed after reading.
#[test]
fn checks_work_on_graphs() {
    let mut p = parse("p.statur", "process p\nstart s\nend e\ns -> e\n").unwrap();
    assert_eq!(check_graphs(std::slice::from_ref(&p)), []);
    p.body.edges.clear();
    let codes: Vec<Code> = check_graphs(&[p]).iter().map(|d| d.code).collect();
    assert_eq!(codes, [Code::FlowDangling, Code::FlowOrphan]);
}

// LANG-010
#[test]
fn examples_round_trip() {
    for (file, text) in examples() {
        round_trip(&file, &text);
    }
}

// LANG-010, LANG-011
#[test]
fn whole_grammar_round_trips() {
    let text = r#"
process everything   // a comment
data flag: bool control
data count: int[-2..5] control
data amount: int
data name: text
data kind: enum(small, large) control
data raw: bytes
data cid: int correlation
data items: list(list(text))
effects attempts=4 lease=PT90S

start s "Begin" message "order" [out=amount]
user u "Ask" [handler=ui.ask in=amount,name,c.2.name out=flag attempts=2 lease=P1DT2H loop while=(not flag and count < 3 and c.1.name != "")]
service sv
script sc
send sd
receive rc "Wait" message "reply" [out=name]
manual mn
rule rl [multi=sequential over=items]
xor x
and a "2 of 3" [wait=2]
or o
eventgw w
catch ct timer "P2W"
catch cm "Paid" message "payment" [out=amount]
throw th message "notice" [to=other key=cid in=amount attempts=2 retry=PT5S]
send sm "Ask" message "ask" [to=other key=cid]
boundary bt timer "PT30M" on u [nonint]
boundary be error "failed" on sv
call c "Call" [process=other in=amount out=name multi=parallel count=3]
subprocess sub "Inner" [loop while=(kind = small)]
  start is
  subprocess deeper
    start ds
    end de
    ds -> de
  end ie terminate
  is -> deeper -> ie
  is -[flag]-> ie ==> deeper
subprocess handler "Handler" event
  start hs error "failed" [nonint]
  end he error
  hs -> he
end e1 message "done" [to=other key=cid in=amount]
end e2

s -> u -> x
x -[flag = true and (kind != large or not (count >= 0))]-> sv
x -[name = "a ]-> b" or amount <= -3]-> sc -> rc ==> mn -[true]-> rl
x ==> sd
sv -> a -> e2
"#;
    round_trip("everything.statur", text);
}

// LANG-007
#[test]
fn staturc_checks_files() {
    let bin = env!("CARGO_BIN_EXE_staturc");
    let intro = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/intro");
    // The drafts of constructs that are not translated yet are checked by `drafts_wait_for_their_constructs`.
    let mut files: Vec<PathBuf> = std::fs::read_dir(&intro)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            !DRAFTS
                .contains(&format!("intro/{}", p.file_name().unwrap().to_string_lossy()).as_str())
        })
        .collect();
    files.sort();
    let ok = Command::new(bin)
        .arg("check")
        .args(&files)
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );

    let bad = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bad.statur");
    std::fs::write(
        &bad,
        "process bad\nstart s\nservice a [colour=red]\ns -> a\n",
    )
    .unwrap();
    let failed = Command::new(bin).arg("check").arg(&bad).output().unwrap();
    assert_eq!(failed.status.code(), Some(1));
    let report = String::from_utf8_lossy(&failed.stderr);
    assert!(report.contains("bad.statur:3: E-ATTR"), "{report}");
    assert!(report.contains("E-FLOW-DANGLING"), "{report}");

    let usage = Command::new(bin).output().unwrap();
    assert_eq!(usage.status.code(), Some(2));
}
