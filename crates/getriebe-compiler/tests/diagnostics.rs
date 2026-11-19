//! One test per diagnostic code of `docs/spec/notation.md`. Each test checks the codes a model produces, not the
//! wording of the messages, and expects exactly the listed codes, so that a rule does not drag others along.

use getriebe_compiler::{Code, Diagnostic, Source, check, check_graphs, parse};

fn diagnostics(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    let sources: Vec<Source> = files
        .iter()
        .map(|&(file, text)| Source { file, text })
        .collect();
    match check(&sources) {
        Ok(_) => Vec::new(),
        Err(diagnostics) => diagnostics,
    }
}

fn codes_of(files: &[(&str, &str)]) -> Vec<Code> {
    diagnostics(files).iter().map(|d| d.code).collect()
}

fn codes(text: &str) -> Vec<Code> {
    codes_of(&[("model.getriebe", text)])
}

/// A valid process; the tests below change one thing in it.
const BASE: &str = "
process p
data ok: bool control
data n: int
start s
service a
end e
s -> a -> e
";

#[test]
fn base_is_valid() {
    assert_eq!(codes(BASE), []);
}

// LANG-007
#[test]
fn every_diagnostic_has_code_file_line_sentence_and_hint() {
    let bad = [
        "process p\nstart s\nfoo bar\n",
        "process p\nstart s\nservice a [colour=red]\ns -> a\n",
        "process p\nservice a\n",
        "process p\ndata x: int control\nstart s\nend e\ns -> e\n",
    ];
    for text in bad {
        let found = diagnostics(&[("bad.getriebe", text)]);
        assert!(!found.is_empty(), "no diagnostic for {text:?}");
        for d in found {
            assert_eq!(d.file, "bad.getriebe");
            assert!(d.line >= 1, "{d}");
            assert!(d.message.ends_with('.') && d.message.len() > 10, "{d}");
            assert!(!d.hint.is_empty(), "{d}");
            assert!(d.to_string().starts_with(&format!(
                "bad.getriebe:{}: {}",
                d.line,
                d.code.as_str()
            )));
        }
    }
}

// LANG-007: several diagnostics per run, also across files.
#[test]
fn several_diagnostics_per_run() {
    assert_eq!(
        codes("process p\nstart s\nfoo\nbar\n"),
        [Code::Syntax, Code::Syntax]
    );
    let found = codes_of(&[
        (
            "a.getriebe",
            "process a\nstart s\nservice x [colour=red]\ns -> x\n",
        ),
        ("b.getriebe", "process b\nstart s\nend e\nend e\ns -> e\n"),
    ]);
    assert_eq!(found, [Code::Attr, Code::FlowDangling, Code::IdDup]);
    // ordered by file and line, syntax errors included
    let found = diagnostics(&[
        ("b.getriebe", "process b\nstart s\nfoo\n"),
        ("a.getriebe", "process a\nend e\n"),
    ]);
    let order: Vec<(&str, Code)> = found.iter().map(|d| (d.file.as_str(), d.code)).collect();
    assert_eq!(
        order,
        [
            ("a.getriebe", Code::StartMissing),
            ("b.getriebe", Code::Syntax)
        ]
    );
}

// LANG-010
#[test]
fn syntax() {
    assert_eq!(codes("start s\n"), [Code::Syntax]);
    assert_eq!(
        codes("process p\nstart s \"unterminated\nend e\n"),
        [Code::Syntax]
    );
    assert_eq!(codes("process p\nstart s\nend e\ns -> \n"), [Code::Syntax]);
    assert_eq!(codes("process p\nstart s\n  end e\n"), [Code::Syntax]);
    assert_eq!(
        codes("process p\nstart s\nend e\ns -[ok and]-> e\n"),
        [Code::Syntax]
    );
    assert_eq!(
        codes("process p\nstart s\nend e\ns -> e\nprocess q\n"),
        [Code::Syntax]
    );
    // names in expressions are snake_case; reserved words do not name variables
    assert_eq!(
        codes("process p\nstart s\nend e\ns -[K = A]-> e\n"),
        [Code::Syntax]
    );
    assert_eq!(
        codes("process p\ndata not: bool\nstart s\nend e\ns -> e\n"),
        [Code::Syntax]
    );
    // deep nesting is an error, not a stack overflow
    let deep = format!(
        "process p\nstart s\nend e\ns -[{}true{}]-> e\n",
        "(".repeat(5000),
        ")".repeat(5000)
    );
    assert_eq!(codes(&deep), [Code::Syntax]);
    let negated = format!(
        "process p\nstart s\nend e\ns -[{}true]-> e\n",
        "not ".repeat(5000)
    );
    assert_eq!(codes(&negated), [Code::Syntax]);
    // a block line indented with a tab is reported once, and the block stays open
    let tabs =
        "process p\nstart s\nsubprocess b\n\tstart bs\n  end be\n  bs -> be\nend e\ns -> b -> e\n";
    assert_eq!(codes(tabs), [Code::Syntax]);
}

// LANG-010
#[test]
fn node_unknown() {
    assert_eq!(
        codes(&BASE.replace("s -> a -> e", "s -> a -> x")),
        [Code::NodeUnknown]
    );
    let host = "process p\nstart s\nboundary b timer \"PT1H\" on x\nend e\ns -> e\nb -> e\n";
    assert_eq!(codes(host), [Code::NodeUnknown]);
}

// LANG-005
#[test]
fn edge_cond() {
    // a condition on an edge that does not leave a gateway
    assert_eq!(
        codes(&BASE.replace("s -> a -> e", "s -> a -[ok]-> e")),
        [Code::EdgeCond]
    );
    // a plain edge next to a conditional one at a split
    let split = "process p\ndata ok: bool control\nstart s\nxor g\nend e\nend f\ns -> g\ng -[ok]-> e\ng -> f\n";
    assert_eq!(codes(split), [Code::EdgeCond]);
    // two default edges
    let defaults = "process p\ndata ok: bool control\nstart s\nxor g\nend e\nend f\nend h\n\
                    s -> g\ng -[ok]-> e\ng ==> f\ng ==> h\n";
    assert_eq!(codes(defaults), [Code::EdgeCond]);
    // a default edge without a conditional one beside it
    let lone = "process p\nstart s\nxor g\nend e\ns -> g\ng ==> e\n";
    assert_eq!(codes(lone), [Code::EdgeCond]);
}

// LANG-004
#[test]
fn gateway_mixed() {
    let text = "process p\ndata ok: bool control\nstart s\nand f\nxor g\nend e\nend h\n\
                s -> f\nf -> g\nf -> g\ng -[ok]-> e\ng ==> h\n";
    assert_eq!(codes(text), [Code::GwMixed]);
}

// LANG-005
#[test]
fn xor_without_default() {
    let split = |data: &str, conds: &[&str]| {
        let mut text = format!("process p\n{data}\nstart s\nxor g\n");
        for (i, _) in conds.iter().enumerate() {
            text += &format!("end e{i}\n");
        }
        text += "s -> g\n";
        for (i, c) in conds.iter().enumerate() {
            text += &format!("g -[{c}]-> e{i}\n");
        }
        codes(&text)
    };
    // exhaustive over control data: no default needed
    assert_eq!(split("data ok: bool control", &["ok", "not ok"]), []);
    assert_eq!(
        split("data k: enum(a, b, c) control", &["k = a", "k != a"]),
        []
    );
    assert_eq!(split("data r: int[0..3] control", &["r < 2", "r >= 2"]), []);
    // not exhaustive: a value combination matches no condition
    assert_eq!(
        split("data ok: bool control", &["ok"]),
        [Code::XorNoDefault]
    );
    assert_eq!(
        split("data k: enum(a, b, c) control", &["k = a", "k = b"]),
        [Code::XorNoDefault]
    );
    assert_eq!(
        split("data r: int[0..3] control", &["r < 2", "r > 2"]),
        [Code::XorNoDefault]
    );
    // a condition over data that is not control data
    assert_eq!(
        split("data n: int", &["n < 2", "n >= 2"]),
        [Code::XorNoDefault]
    );
    // a declaration with an error leaves exhaustiveness undecided instead of failing
    assert_eq!(
        split("data r: int[3..1] control", &["r > 1", "r <= 1"]),
        [Code::DataType]
    );
    assert_eq!(
        split("data n: int control", &["n < 2", "n >= 2"]),
        [Code::DataType]
    );
    let wide =
        "data r: int[3..1] control\ndata w: int[-9223372036854775808..9223372036854775807] control";
    assert_eq!(split(wide, &["r > 1", "w <= 1"]), [Code::DataType]);
    // more than 4096 combinations: a default is required even if the conditions are exhaustive
    assert_eq!(
        split("data r: int[0..4095] control", &["r < 2", "r >= 2"]),
        []
    );
    assert_eq!(
        split("data r: int[0..4096] control", &["r < 2", "r >= 2"]),
        [Code::XorNoDefault]
    );
}

// LANG-006
#[test]
fn flow_cross_scope() {
    let text = "process p\nstart s\nsubprocess b\n  start bs\n  service x\n  end be\n  bs -> x -> be\nend e\n\
                s -> b -> e\ns -> x\n";
    assert_eq!(codes(text), [Code::FlowCrossScope]);
}

// LANG-001, TRANS-014
#[test]
fn eventgw_target() {
    let text = "process p\nstart s\neventgw w\ncatch t timer \"PT1H\"\nservice a\nend e\n\
                s -> w\nw -> t -> e\nw -> a -> e\n";
    assert_eq!(codes(text), [Code::EventGwTarget]);
    // a catch after the gateway is reached only from it (TRANS-014)
    let shared = "process p\nstart s\neventgw w\ncatch t timer \"PT1H\"\ncatch m message \"go\"\nservice a\n\
                  end e\ns -> w\nw -> t -> e\nw -> m -> a -> t\n";
    assert_eq!(codes(shared), [Code::EventGwTarget]);
    let twice = "process p\nstart s\neventgw w\ncatch m message \"go\"\nend e\ns -> w\nw -> m\nw -> m\nm -> e\n";
    assert_eq!(codes(twice), [Code::EventGwTarget]);
    // the loop of a receive task after the gateway is no edge
    let looping = "process p\ndata n: int\nstart s\neventgw w\ncatch t timer \"PT1H\"\n\
                   receive r message \"go\" [out=n loop while=(n < 3)]\nend e\nend f\n\
                   s -> w\nw -> t -> e\nw -> r -> f\n";
    assert_eq!(codes(looping), []);
}

// LANG-008
#[test]
fn call_cycle() {
    let a = "process a\nstart s\ncall c [process=b]\nend e\ns -> c -> e\n";
    let b = "process b\nstart s\ncall c [process=a]\nend e\ns -> c -> e\n";
    assert_eq!(
        codes_of(&[("a.getriebe", a), ("b.getriebe", b)]),
        [Code::CallCycle]
    );
    let own = "process a\nstart s\ncall c [process=a]\nend e\ns -> c -> e\n";
    assert_eq!(codes_of(&[("a.getriebe", own)]), [Code::CallCycle]);
}

// TRANS-016
#[test]
fn call_missing() {
    let a = "process a\nstart s\ncall c [process=b]\nend e\ns -> c -> e\n";
    assert_eq!(codes_of(&[("a.getriebe", a)]), [Code::CallMissing]);
    let no_process = "process a\nstart s\ncall c\nend e\ns -> c -> e\n";
    assert_eq!(codes_of(&[("a.getriebe", no_process)]), [Code::Attr]);
}

// TRANS-016
#[test]
fn call_data() {
    let a = "process a\ndata x: int\ndata y: text\nstart s\ncall c [process=b in=x out=y]\nend e\ns -> c -> e\n";
    let same = "process b\ndata x: int\ndata y: text\nstart s\nend e\ns -> e\n";
    assert_eq!(codes_of(&[("a.getriebe", a), ("b.getriebe", same)]), []);
    let other_type = "process b\ndata x: bool\ndata y: text\nstart s\nend e\ns -> e\n";
    assert_eq!(
        codes_of(&[("a.getriebe", a), ("b.getriebe", other_type)]),
        [Code::CallData]
    );
    let missing = "process b\ndata x: int\nstart s\nend e\ns -> e\n";
    assert_eq!(
        codes_of(&[("a.getriebe", a), ("b.getriebe", missing)]),
        [Code::CallData]
    );
}

// LANG-001
#[test]
fn id_dup() {
    assert_eq!(codes(&BASE.replace("end e", "end e\nend a")), [Code::IdDup]);
    assert_eq!(
        codes(&BASE.replace("data n: int", "data n: int\ndata n: text")),
        [Code::IdDup]
    );
    let p = "process p\nstart s\nend e\ns -> e\n";
    assert_eq!(
        codes_of(&[("a.getriebe", p), ("b.getriebe", p)]),
        [Code::IdDup]
    );
    // node ids and variable names live apart
    assert_eq!(
        codes(
            &BASE
                .replace("service a", "service a\nservice n")
                .replace("a -> e", "a -> n -> e")
        ),
        []
    );
}

// LANG-002, DATA-006
#[test]
fn expr_type() {
    let cond = |c: &str| {
        codes(&format!(
            "process p\ndata ok: bool control\ndata n: int\ndata t: text\ndata k: enum(a, b) control\n\
             data raw: bytes\nstart s\nxor g\nend e\nend f\ns -> g\ng -[{c}]-> e\ng ==> f\n"
        ))
    };
    assert_eq!(
        cond("ok and n < 3 and t = \"x\" and k != b and not (n = 1 or ok)"),
        []
    );
    assert_eq!(cond("n"), [Code::ExprType]);
    assert_eq!(cond("ok < true"), [Code::ExprType]);
    assert_eq!(cond("n = \"3\""), [Code::ExprType]);
    assert_eq!(cond("not n"), [Code::ExprType]);
    assert_eq!(cond("raw = raw"), [Code::ExprType]);
    assert_eq!(cond("k = c"), [Code::ExprType]);
    assert_eq!(cond("k < a"), [Code::ExprType]);
    assert_eq!(cond("k = \"a\""), [Code::ExprType]);
    let looped = BASE.replace("service a", "service a [loop while=(n)]");
    assert_eq!(codes(&looped), [Code::ExprType]);
}

// DATA-001
#[test]
fn data_unknown() {
    let text = "process p\nstart s\nxor g\nend e\nend f\ns -> g\ng -[missing]-> e\ng ==> f\n";
    assert_eq!(codes(text), [Code::DataUnknown]);
    assert_eq!(
        codes(&BASE.replace("service a", "service a [in=n,x]")),
        [Code::DataUnknown]
    );
    assert_eq!(
        codes(&BASE.replace("service a", "service a [out=y]")),
        [Code::DataUnknown]
    );
    let looped = BASE.replace("service a", "service a [loop while=(missing)]");
    assert_eq!(codes(&looped), [Code::DataUnknown]);
}

// DATA-001
#[test]
fn data_type() {
    assert_eq!(
        codes(&BASE.replace("data n: int", "data n: int control")),
        [Code::DataType]
    );
    assert_eq!(
        codes(&BASE.replace("data n: int", "data n: int[3..1]")),
        [Code::DataType]
    );
    assert_eq!(
        codes(&BASE.replace("data n: int", "data n: enum(a, a)")),
        [Code::DataType]
    );
    assert_eq!(
        codes(&BASE.replace("data n: int", "data n: text control")),
        [Code::DataType]
    );
}

// DATA-007
#[test]
fn msg_out() {
    let text = "process p\ndata x: int\ndata y: int\nstart s\ncatch c1 message \"m\" [out=x]\n\
                receive c2 message \"m\" [out=x,y]\nend e\ns -> c1 -> c2 -> e\n";
    assert_eq!(codes(text), [Code::MsgOut]);
    let same = "process p\ndata x: int\ndata y: int\nstart s\ncatch c1 message \"m\" [out=y,x]\n\
                receive c2 message \"m\" [out=x,y]\nend e\ns -> c1 -> c2 -> e\n";
    assert_eq!(codes(same), []);
    // a message boundary event declares them too
    let boundary = "process p\ndata x: int\ndata y: int\nstart s\ncatch c1 message \"m\" [out=x]\nservice a\n\
                    boundary b message \"m\" on a [out=y]\nend e\nend f\ns -> c1 -> a -> e\nb -> f\n";
    assert_eq!(codes(boundary), [Code::MsgOut]);
}

// LANG-001, LANG-009
#[test]
fn attr() {
    assert_eq!(
        codes(&BASE.replace("service a", "service a [colour=red]")),
        [Code::Attr]
    );
    assert_eq!(
        codes(&BASE.replace("service a", "service a [attempts=x]")),
        [Code::Attr]
    );
    assert_eq!(
        codes(&BASE.replace("service a", "service a [attempts=0]")),
        [Code::Attr]
    );
    assert_eq!(
        codes(&BASE.replace("service a", "service a [in=n in=n]")),
        [Code::Attr]
    );
    assert_eq!(
        codes(&BASE.replace("service a", "service a [loop]")),
        [Code::Attr]
    );
    assert_eq!(
        codes(&BASE.replace("service a", "service a timer \"PT1M\"")),
        [Code::Attr]
    );
    assert_eq!(
        codes(&BASE.replace("data n: int", "data n: int\neffects attempts=2 handler=x")),
        [Code::Attr]
    );
    assert_eq!(
        codes(&BASE.replace("service a", "service a [attempts=+3]")),
        [Code::Attr]
    );
    assert_eq!(
        codes(&BASE.replace("start s", "start s [nonint]")),
        [Code::Attr]
    );
    assert_eq!(codes(&BASE.replace("end e", "end e [in=n]")), [Code::Attr]);
    let catch = "process p\nstart s\ncatch c\nend e\ns -> c -> e\n";
    assert_eq!(codes(catch), [Code::Attr]);
    let valid = BASE.replace(
        "service a",
        "service a \"A\" [handler=billing.write in=n out=ok attempts=5 lease=PT2M loop while=(not ok)]",
    );
    assert_eq!(
        codes(&valid.replace("data n: int", "data n: int\neffects attempts=3 lease=PT1M")),
        []
    );
}

// LANG-009
#[test]
fn duration() {
    let timer = |d: &str| {
        codes(&format!(
            "process p\nstart s\ncatch t timer \"{d}\"\nend e\ns -> t -> e\n"
        ))
    };
    for valid in ["P7D", "PT30M", "P1DT12H", "P2W", "PT1H30M15S", "PT0S"] {
        assert_eq!(timer(valid), [], "{valid}");
    }
    for invalid in [
        "P1M",
        "P1Y",
        "PT",
        "P",
        "7D",
        "P1.5D",
        "PT30M1H",
        "P1W2D",
        "P1DT",
        "P99999999999999999999D",
        // above the range of the store in milliseconds
        "PT9223372036854776S",
    ] {
        assert_eq!(timer(invalid), [Code::Duration], "{invalid}");
    }
    assert_eq!(
        codes(&BASE.replace("service a", "service a [lease=P1M]")),
        [Code::Duration]
    );
}

// LANG-012
#[test]
fn start_missing() {
    assert_eq!(codes("process p\nend e\n"), [Code::StartMissing]);
    let block = "process p\nstart s\nsubprocess b\n  end be\nend e\ns -> b -> e\n";
    assert_eq!(codes(block), [Code::StartMissing]);
    let empty = "process p\nstart s\nsubprocess b\nend e\ns -> b -> e\n";
    assert_eq!(codes(empty), [Code::StartMissing]);
}

// LANG-012
#[test]
fn start_many() {
    assert_eq!(
        codes(&BASE.replace("start s", "start s\nstart t\nt -> e")),
        [Code::StartMany]
    );
}

/// A process that receives the messages `done`, `invoice` and `m`; with it in the bundle, the sending nodes of the
/// tests pass the checks of LANG-017. It gives one `E-NOT-YET` itself, for its correlation variable.
const RECEIVER: &str = "
process q
data k: text correlation
data v: int
start s
catch a message \"done\"
catch b message \"invoice\" [out=v]
receive r message \"m\" [out=v]
end e
s -> a -> b -> r -> e
";

/// The codes of the diagnostics of `text` (file `model.getriebe`), checked together with `RECEIVER`.
fn codes_with_receiver(text: &str) -> Vec<Code> {
    diagnostics(&[("model.getriebe", text), ("q.getriebe", RECEIVER)])
        .iter()
        .filter(|d| d.file == "model.getriebe")
        .map(|d| d.code)
        .collect()
}

// LANG-011, LANG-016, LANG-017, LANG-018
#[test]
fn not_yet() {
    let cases = [
        "process p\ndata xs: bytes\nstart s\nservice a [multi=parallel over=xs]\nend e\ns -> a -> e\n",
        "process p\nstart s\nsubprocess a [multi=parallel count=2]\n  start x\n  catch c message \"m\"\n  end y\n  x -> c -> y\nend e\ns -> a -> e\n",
        "process p\nstart s\nservice a\nend e\ns -> a -> e\nsubprocess h event\n  start hs message \"cancel\"\n  end he\n  hs -> he\n",
        "process p\ndata k: text\nstart s\nend e message \"done\" [to=q key=k]\ns -> e\n",
        "process p\ndata k: text\ndata v: int\nstart s\nthrow t message \"invoice\" [to=q key=k in=v]\nend e\ns -> t -> e\n",
        "process p\ndata k: text\nstart s\nsend t message \"invoice\" [to=q key=k attempts=2 retry=PT5S]\nend e\ns -> t -> e\n",
        "process p\ndata k: text correlation\nstart s\nend e\ns -> e\n",
        "process p\ndata items: list(int)\nstart s\nend e\ns -> e\n",
    ];
    for text in cases {
        assert_eq!(codes_with_receiver(text), [Code::NotYet], "{text}");
    }
    // a message start needs a correlation variable, which is not translated yet either
    assert_eq!(
        codes("process p\ndata k: text correlation\nstart s message \"order\"\nend e\ns -> e\n"),
        [Code::NotYet, Code::NotYet]
    );
    // the diagnostic names the construct
    let handler = cases
        .iter()
        .find(|c| c.contains(" event\n"))
        .expect("a case");
    let found = diagnostics(&[("m.getriebe", handler)]);
    assert!(
        found[0].message.contains("event sub-process"),
        "{}",
        found[0]
    );
}

// LANG-017: a message to another instance needs `to` and `key`, and `key` names a declared variable.
#[test]
fn message_attributes() {
    let text = |attrs: &str| {
        format!(
            "process p\ndata k: text\nstart s\nthrow t message \"m\" {attrs}\nend e\ns -> t -> e\n"
        )
    };
    assert_eq!(codes_with_receiver(&text("[to=q key=k]")), [Code::NotYet]);
    assert_eq!(
        codes_with_receiver(&text("")),
        [Code::NotYet, Code::Attr, Code::Attr]
    );
    assert_eq!(
        codes_with_receiver(&text("[to=q]")),
        [Code::NotYet, Code::Attr]
    );
    assert_eq!(
        codes_with_receiver(&text("[to=q key=nope]")),
        [Code::NotYet, Code::DataUnknown]
    );
}

// LANG-016: the key is text or int, and not control.
#[test]
fn corr_type() {
    let decl = |ty: &str| format!("process p\ndata k: {ty} correlation\nstart s\nend e\ns -> e\n");
    for ty in ["text", "int", "int[1..9]"] {
        assert_eq!(codes(&decl(ty)), [Code::NotYet], "{ty}");
    }
    for ty in ["bool", "bytes", "enum(a, b)"] {
        assert_eq!(codes(&decl(ty)), [Code::NotYet, Code::CorrType], "{ty}");
    }
    // the notation cannot say `control correlation`; another reader can
    let mut p = parse("p.getriebe", &decl("int[1..9]")).unwrap();
    p.data[0].control = true;
    let found: Vec<Code> = check_graphs(&[p]).iter().map(|d| d.code).collect();
    assert_eq!(found, [Code::NotYet, Code::CorrType]);
}

// LANG-016
#[test]
fn corr_many() {
    let text =
        "process p\ndata k: text correlation\ndata j: int correlation\nstart s\nend e\ns -> e\n";
    assert_eq!(codes(text), [Code::NotYet, Code::NotYet, Code::CorrMany]);
}

// LANG-016, LANG-018: no `out` list names the correlation variable, also not that of a message start or a call; `in`
// may read it.
#[test]
fn corr_write() {
    let with = |nodes: &str, flow: &str| {
        format!(
            "process p\ndata k: text correlation\ndata v: int\nstart s\n{nodes}\nend e\ns -> {flow} -> e\n"
        )
    };
    assert_eq!(
        codes(&with("receive r message \"m\" [out=k]", "r")),
        [Code::NotYet, Code::CorrWrite]
    );
    assert_eq!(
        codes(&with("service a [out=v,k]", "a")),
        [Code::NotYet, Code::CorrWrite]
    );
    assert_eq!(codes(&with("service a [in=k out=v]", "a")), [Code::NotYet]);
    let start =
        "process p\ndata k: text correlation\nstart s message \"order\" [out=k]\nend e\ns -> e\n";
    assert_eq!(codes(start), [Code::NotYet, Code::NotYet, Code::CorrWrite]);
    // a call may set the key of the called process with `in`, but not copy a value back into its own key
    let caller = |attrs: &str| {
        format!(
            "process p\ndata k: text correlation\nstart s\ncall c [process=b {attrs}]\nend e\ns -> c -> e\n"
        )
    };
    let callee = "process b\ndata k: text correlation\nstart s\nend e\ns -> e\n";
    let found = |attrs: &str| {
        diagnostics(&[("p.getriebe", &caller(attrs)), ("b.getriebe", callee)])
            .iter()
            .map(|d| d.code)
            .collect::<Vec<_>>()
    };
    assert_eq!(found("in=k"), [Code::NotYet, Code::NotYet]);
    assert_eq!(
        found("out=k"),
        [Code::NotYet, Code::NotYet, Code::CorrWrite]
    );
}

// LANG-018: a process with a message start declares a correlation variable.
#[test]
fn corr_missing() {
    let text = "process p\ndata v: int\nstart s message \"order\" [out=v]\nend e\ns -> e\n";
    assert_eq!(codes(text), [Code::NotYet, Code::CorrMissing]);
    // the message start of an event sub-process is the trigger of its handler, no message start of the process
    let handler = "process p\nstart s\nsubprocess b\n  start bs\n  service x\n  end be\n  bs -> x -> be\n  subprocess h event\n    start hs message \"stop\"\n    end he\n    hs -> he\nend e\ns -> b -> e\n";
    assert_eq!(codes(handler), [Code::NotYet]);
}

// LANG-018: no other node of the process receives the name of its message start, also not a called process under the
// name of its call node (TRANS-016).
#[test]
fn message_start_name() {
    let with = |nodes: &str, flow: &str| {
        format!(
            "process p\ndata k: text correlation\nstart s message \"order\"\n{nodes}\nend e\ns -> {flow} -> e\n"
        )
    };
    let start = [Code::NotYet, Code::NotYet];
    assert_eq!(codes(&with("receive r message \"other\"", "r")), start);
    for nodes in ["receive r message \"order\"", "catch r message \"order\""] {
        assert_eq!(
            codes(&with(nodes, "r")),
            [Code::NotYet, Code::NotYet, Code::Attr],
            "{nodes}"
        );
    }
    let boundary = "service r\nboundary x message \"order\" on r\nend f\nx -> f";
    assert_eq!(
        codes(&with(boundary, "r")),
        [Code::NotYet, Code::NotYet, Code::Attr]
    );
    let callee = "process b\nstart s\ncatch w message \"order\"\nend e\ns -> w -> e\n";
    let caller = |name: &str| {
        format!(
            "process p\ndata k: text correlation\nstart s message \"{name}\"\ncall c [process=b]\nend e\ns -> c -> e\n"
        )
    };
    let found = |name: &str| {
        diagnostics(&[("p.getriebe", &caller(name)), ("b.getriebe", callee)])
            .iter()
            .map(|d| d.code)
            .collect::<Vec<_>>()
    };
    // the called process receives `order` as `c.order`
    assert_eq!(found("order"), start);
    assert_eq!(found("c.order"), [Code::NotYet, Code::NotYet, Code::Attr]);
}

/// A process `p` that sends message `name` to `to` with key `k` and the values `in`.
fn sender(to: &str, name: &str, key: &str, vars: &str) -> String {
    let vars = if vars.is_empty() {
        String::new()
    } else {
        format!(" in={vars}")
    };
    format!(
        "process p\ndata k: {key}\ndata v: int\ndata w: text\nstart s\nthrow t message \"{name}\" [to={to} key=k{vars}]\n\
         end e\ns -> t -> e\n"
    )
}

/// The codes of the diagnostics of the sender (file `p.getriebe`), checked together with `others`.
fn sender_codes(sender: &str, others: &[(&str, &str)]) -> Vec<Code> {
    let mut files = vec![("p.getriebe", sender)];
    files.extend_from_slice(others);
    diagnostics(&files)
        .iter()
        .filter(|d| d.file == "p.getriebe")
        .map(|d| d.code)
        .collect()
}

// LANG-017, TRANS-016, TRANS-024: the target is a process of the deployment that receives the name, in any of the ways
// it can, also under the id of a call node.
#[test]
fn msg_target() {
    let q = [("q.getriebe", RECEIVER)];
    assert_eq!(
        sender_codes(&sender("q", "m", "text", "v"), &q),
        [Code::NotYet]
    );
    assert_eq!(
        sender_codes(&sender("nobody", "m", "text", "v"), &q),
        [Code::NotYet, Code::MsgTarget]
    );
    assert_eq!(
        sender_codes(&sender("q", "unknown", "text", "v"), &q),
        [Code::NotYet, Code::MsgTarget]
    );
    // a missing target is not reported if a file of the bundle could not be read
    assert_eq!(
        sender_codes(
            &sender("nobody", "m", "text", "v"),
            &[("x.getriebe", "foo\n")]
        ),
        [Code::NotYet]
    );
    // receivers: message start, boundary event, start of an event sub-process, a call under the id of its node
    let target =
        |nodes: &str| format!("process q\ndata k: text correlation\ndata v: int\nstart s{nodes}\n");
    let receivers = [
        " message \"m\" [out=v]\nend e\ns -> e",
        "\nservice a\nboundary x message \"m\" on a [out=v]\nend e\nend f\ns -> a -> e\nx -> f",
        "\nsubprocess b\n  start bs\n  service x\n  end be\n  bs -> x -> be\n  subprocess h event\n    start hs message \"m\" [out=v]\n    end he\n    hs -> he\nend e\ns -> b -> e",
    ];
    for nodes in receivers {
        let q = target(nodes);
        assert_eq!(
            sender_codes(&sender("q", "m", "text", "v"), &[("q.getriebe", &q)]),
            [Code::NotYet],
            "{q}"
        );
    }
    let calling = target("\ncall c [process=b]\nend e\ns -> c -> e");
    let callee = "process b\nstart s\ncatch w message \"m\"\nend e\ns -> w -> e\n";
    let bundle = [("q.getriebe", calling.as_str()), ("b.getriebe", callee)];
    assert_eq!(
        sender_codes(&sender("q", "c.m", "text", ""), &bundle),
        [Code::NotYet]
    );
    assert_eq!(
        sender_codes(&sender("q", "m", "text", ""), &bundle),
        [Code::NotYet, Code::MsgTarget]
    );
    // inside a call, the message start of the called process does not receive (TRANS-024)
    let starting = "process b\ndata k: text correlation\nstart s message \"m\"\nend e\ns -> e\n";
    let bundle = [("q.getriebe", calling.as_str()), ("b.getriebe", starting)];
    assert_eq!(
        sender_codes(&sender("q", "c.m", "text", ""), &bundle),
        [Code::NotYet, Code::MsgTarget]
    );
    // a called process sends under the names of the receiver
    let sending = "process b\ndata k: text\nstart s\nthrow t message \"m\" [to=q key=k]\nend e\ns -> t -> e\n";
    let caller = "process a\ndata k: text\nstart s\ncall c [process=b in=k]\nend e\ns -> c -> e\n";
    let codes: Vec<Code> = diagnostics(&[
        ("a.getriebe", caller),
        ("b.getriebe", sending),
        ("q.getriebe", RECEIVER),
    ])
    .iter()
    .map(|d| d.code)
    .collect();
    assert_eq!(codes, [Code::NotYet, Code::NotYet]);
}

// LANG-017: the key is text or int, and the target has a correlation variable of its type.
#[test]
fn msg_key() {
    let q = [("q.getriebe", RECEIVER)];
    assert_eq!(
        sender_codes(&sender("q", "m", "bool", "v"), &q),
        [Code::NotYet, Code::MsgKey]
    );
    assert_eq!(
        sender_codes(&sender("q", "m", "int", "v"), &q),
        [Code::NotYet, Code::MsgKey]
    );
    assert_eq!(
        sender_codes(&sender("q", "m", "int[0..9]", "v"), &q),
        [Code::NotYet, Code::MsgKey]
    );
    let plain = RECEIVER.replace(" correlation", "");
    assert_eq!(
        sender_codes(&sender("q", "m", "text", "v"), &[("q.getriebe", &plain)]),
        [Code::NotYet, Code::MsgKey]
    );
}

// LANG-017, DATA-007, TRANS-016: every variable of `in` is declared in the target with its type and written by the
// message.
#[test]
fn msg_data() {
    let q = [("q.getriebe", RECEIVER)];
    assert_eq!(
        sender_codes(&sender("q", "m", "text", "v"), &q),
        [Code::NotYet]
    );
    // `w` is not declared in q, `done` writes nothing, `k` is the key, not a value of `m`
    for (name, vars) in [("m", "w"), ("done", "v"), ("m", "v,k")] {
        assert_eq!(
            sender_codes(&sender("q", name, "text", vars), &q),
            [Code::NotYet, Code::MsgData],
            "{name} {vars}"
        );
    }
    let other_type = RECEIVER.replace("data v: int", "data v: text");
    assert_eq!(
        sender_codes(
            &sender("q", "m", "text", "v"),
            &[("q.getriebe", &other_type)]
        ),
        [Code::NotYet, Code::MsgData]
    );
    // a message that a called process receives writes its variables under the id of the call node, which no `in`
    // list can name
    let calling = "process q\ndata k: text correlation\ndata v: int\nstart s\ncall c [process=b]\nend e\n\
                   s -> c -> e\n";
    let callee =
        "process b\ndata v: int\nstart s\ncatch w message \"m\" [out=v]\nend e\ns -> w -> e\n";
    let bundle = [("q.getriebe", calling), ("b.getriebe", callee)];
    assert_eq!(
        sender_codes(&sender("q", "c.m", "text", ""), &bundle),
        [Code::NotYet]
    );
    assert_eq!(
        sender_codes(&sender("q", "c.m", "text", "v"), &bundle),
        [Code::NotYet, Code::MsgData]
    );
}

// LANG-012
#[test]
fn block_split() {
    let block = |inner: &str| {
        codes(&format!(
            "process p\nstart s\nsubprocess b\n  start bs\n  and f\n  service x\n  service y\n{inner}\nend e\n\
             s -> b -> e\n"
        ))
    };
    let joined = "  and j\n  end be\n  bs -> f\n  f -> x -> j\n  f -> y -> j\n  j -> be";
    assert_eq!(block(joined), []);
    let split = "  end be\n  end bf\n  bs -> f\n  f -> x -> be\n  f -> y -> bf";
    assert_eq!(block(split), [Code::BlockSplit]);
    let from_start = "  end be\n  end bf\n  bs -> x -> be\n  bs -> y -> f -> bf";
    assert_eq!(block(from_start), [Code::BlockSplit]);
    let from_task = "  end be\n  end bf\n  bs -> x\n  x -> y -> be\n  x -> f -> bf";
    assert_eq!(block(from_task), [Code::BlockSplit]);
    // in the top level of a process that is not called, parallel branches may end on their own
    let top = "process p\nstart s\nservice x\nservice y\nend e\nend f\ns -> x -> e\ns -> y -> f\n";
    assert_eq!(codes(top), []);
    // a called process counts like a block
    let caller = "process a\nstart s\ncall c [process=p]\nend e\ns -> c -> e\n";
    assert_eq!(
        codes_of(&[("a.getriebe", caller), ("p.getriebe", top)]),
        [Code::BlockSplit]
    );
}

// LANG-012
#[test]
fn eventgw_parallel() {
    let text = "process p\nstart s\nand f\nservice x\neventgw w\ncatch t timer \"PT1H\"\nend e\n\
                s -> f\nf -> x -> w\nf -> w\nw -> t -> e\n";
    assert_eq!(codes(text), [Code::EventGwParallel]);
    let joined = "process p\nstart s\nand f\nand j\nservice x\nservice y\neventgw w\ncatch t timer \"PT1H\"\nend e\n\
                  s -> f\nf -> x -> j\nf -> y -> j\nj -> w\nw -> t -> e\n";
    assert_eq!(codes(joined), []);
    // a sub-process that holds an event-based gateway counts like the gateway
    let nested = "process p\nstart s\nand f\nsubprocess b\n  start bs\n  eventgw w\n  catch t timer \"PT1H\"\n\
                  \x20 end be\n  bs -> w -> t -> be\nend e\ns -> f\nf -> b -> e\nf -> b\n";
    assert_eq!(codes(nested), [Code::EventGwParallel]);
    // so does a call activity whose process holds one
    let caller =
        "process p\nstart s\nand f\ncall c [process=q]\nend e\ns -> f\nf -> c -> e\nf -> c\n";
    let called = "process q\nstart s\neventgw w\ncatch t timer \"PT1H\"\nend e\ns -> w -> t -> e\n";
    assert_eq!(
        codes_of(&[("p.getriebe", caller), ("q.getriebe", called)]),
        [Code::EventGwParallel]
    );
}

// LANG-012
#[test]
fn flow_dangling() {
    assert_eq!(
        codes(&BASE.replace("s -> a -> e", "s -> a\ns -> e")),
        [Code::FlowDangling]
    );
}

// LANG-012, TRANS-008
#[test]
fn flow_start_end() {
    assert_eq!(
        codes("process p\nstart s\nservice a\nend e\ns -> a -> e\na -> s\n"),
        [Code::FlowStartEnd]
    );
    let after_end =
        "process p\nstart s\nservice a\nservice b\nend e\nend f\ns -> a -> e -> b -> f\n";
    assert_eq!(codes(after_end), [Code::FlowStartEnd]);
    // in a block as well
    let block = "process p\ndata ok: bool control\nstart s\nsubprocess b\n  start bs\n  xor x\n  end be\n\
                 \x20 bs -> x\n  x -[ok]-> bs\n  x ==> be\nend e\ns -> b -> e\n";
    assert_eq!(codes(block), [Code::FlowStartEnd]);
    // no edge enters a boundary event (LANG-012)
    let boundary = "process p\nstart s\nservice a\nboundary b timer \"PT1H\" on a\nend e\nend f\n\
                    s -> a -> e\na -> b -> f\n";
    assert_eq!(codes(boundary), [Code::FlowStartEnd]);
}

/// A process with task `a`, the boundary event `b` given by `event` and the two ends `e` (after `a`) and `f` (after
/// `b`).
fn with_boundary(event: &str) -> String {
    format!(
        "process p\ndata v: int\nstart s\nservice a\nboundary b {event}\nend e\nend f\ns -> a -> e\nb -> f\n"
    )
}

// LANG-013
#[test]
fn boundary_host() {
    for event in [
        "timer \"PT1H\" on a",
        "timer \"PT1H\" on a [nonint]",
        "message \"stop\" on a [out=v]",
        "message \"stop\" on a [nonint]",
        "error on a",
    ] {
        assert_eq!(codes(&with_boundary(event)), [], "{event}");
    }
    // a host that is no task with a handler, sub-process or call activity
    let hosts = [
        "catch a timer \"PT1M\"",
        "receive a message \"m\"",
        "xor a",
        "boundary a timer \"PT1M\" on s",
        "send a message \"m\" [to=p key=v]",
        "service a [multi=parallel count=2]",
    ];
    for host in hosts {
        let text = with_boundary("timer \"PT1H\" on a").replace("service a", host);
        assert!(codes(&text).contains(&Code::BoundaryHost), "{host}");
    }
    // a host in another block
    let nested = "process p\nstart s\nsubprocess b\n  start bs\n  service a\n  end be\n  bs -> a -> be\n\
                  boundary x timer \"PT1H\" on a\nend e\nend f\ns -> b -> e\nx -> f\n";
    assert_eq!(codes(nested), [Code::BoundaryHost]);
    // a sub-process and a call activity are hosts, with every trigger (TRANS-018); an error with a code does not
    // leave a called process (TRANS-006), so a call activity catches none
    for (event, at_call) in [
        ("timer \"PT1H\" on b", vec![]),
        ("timer \"PT1H\" on b [nonint]", vec![]),
        ("message \"stop\" on b", vec![]),
        ("error on b", vec![]),
        ("error \"late\" on b", vec![Code::Attr]),
    ] {
        let sub = format!(
            "process p\nstart s\nsubprocess b\n  start bs\n  end be\n  bs -> be\n\
             boundary x {event}\nend e\nend f\ns -> b -> e\nx -> f\n"
        );
        assert_eq!(codes(&sub), [], "{event}");
        let call = format!(
            "process p\nstart s\ncall b [process=q]\nboundary x {event}\nend e\nend f\ns -> b -> e\nx -> f\n"
        );
        let callee = "process q\nstart s\nend e\ns -> e\n";
        assert_eq!(
            codes_of(&[("p.getriebe", &call), ("q.getriebe", callee)]),
            at_call,
            "{event}"
        );
    }
}

// LANG-015, TRANS-006: an error end needs a catcher at a sub-process around it, inside its own process.
#[test]
fn error_nocatch() {
    let nested = |end: &str, catcher: &str| {
        format!(
            "process p\nstart s\nsubprocess outer\n  start os\n  subprocess inner\n    start is\n    end ie {end}\n\
             \x20   is -> ie\n  end oe\n  os -> inner -> oe\n{catcher}end e\n{}s -> outer -> e\n{}",
            if catcher.is_empty() { "" } else { "end f\n" },
            if catcher.is_empty() { "" } else { "x -> f\n" }
        )
    };
    // at the top level of a process nothing catches
    assert_eq!(
        codes("process p\nstart s\nend e error \"late\"\ns -> e\n"),
        [Code::ErrorNocatch]
    );
    // two levels out, with the code or as a catch-all
    assert_eq!(
        codes(&nested(
            "error \"late\"",
            "boundary x error \"late\" on outer\n"
        )),
        []
    );
    assert_eq!(
        codes(&nested("error \"late\"", "boundary x error on outer\n")),
        []
    );
    // an error end names its code (E-ATTR)
    assert_eq!(
        codes(&nested("error", "boundary x error on outer\n")),
        [Code::Attr]
    );
    // no catcher, or another code
    assert_eq!(codes(&nested("error \"late\"", "")), [Code::ErrorNocatch]);
    assert_eq!(
        codes(&nested(
            "error \"late\"",
            "boundary x error \"other\" on outer\n"
        )),
        [Code::ErrorNocatch]
    );
    // a timer is no catcher
    assert_eq!(
        codes(&nested(
            "error \"late\"",
            "boundary x timer \"PT1H\" on outer\n"
        )),
        [Code::ErrorNocatch]
    );
    // an error does not leave the process that throws it, also when a call activity catches it
    let caller = "process p\nstart s\ncall c [process=q]\nboundary x error on c\nend e\nend f\n\
                  s -> c -> e\nx -> f\n";
    let callee = "process q\nstart s\nend e error \"late\"\ns -> e\n";
    assert_eq!(
        codes_of(&[("p.getriebe", caller), ("q.getriebe", callee)]),
        [Code::ErrorNocatch]
    );
}

// LANG-013: the trigger fits the event and the host (E-ATTR).
#[test]
fn boundary_attr() {
    for event in [
        "error on a [nonint]",
        "error \"late\" on a",
        "timer \"PT1H\" on a [out=v]",
        "error on a [out=v]",
        "terminate on a",
    ] {
        assert_eq!(codes(&with_boundary(event)), [Code::Attr], "{event}");
    }
    assert_eq!(
        codes(&with_boundary("timer \"P1Y\" on a")),
        [Code::Duration]
    );
}

// LANG-015: one catch-all per host.
#[test]
fn error_ambiguous() {
    let text = with_boundary("error on a")
        .replace("end e\n", "boundary c error on a\nend e\nend g\nc -> g\n");
    assert_eq!(codes(&text), [Code::ErrorAmbiguous]);
}

// LANG-012: a host holds one token at a time; the branch of a non-interrupting boundary event is none of its parallel
// branches.
#[test]
fn host_parallel() {
    let split = "process p\nstart s\nand f\nservice a\nservice x\nboundary b timer \"PT1H\" on a\nend e\nend g\n\
                 s -> f\nf -> x -> a\nf -> a\na -> e\nb -> g\n";
    assert_eq!(codes(split), [Code::HostParallel]);
    // joined first, or only interrupting events: no finding
    let joined = "process p\nstart s\nand f\nservice a\nservice x\nservice c\nand j\n\
                  boundary d timer \"PT1H\" on c\nend e\nend g\ns -> f\nf -> a -> j\nf -> x -> j\nj -> c -> e\nd -> g\n";
    assert_eq!(codes(joined), []);
    let interrupting = "process p\nstart s\nservice a\nservice c\nboundary b timer \"PT1H\" on a\n\
                        boundary d timer \"PT1H\" on c\nend e\ns -> a -> c -> e\nb -> c\nd -> e\n";
    assert_eq!(codes(interrupting), []);
    // a sub-process that holds a host counts like the host
    let nested = "process p\nstart s\nand f\nsubprocess k\n  start ks\n  service a\n\
                  \x20 boundary b timer \"PT1H\" on a\n  end ke\n  end kf\n  ks -> a -> ke\n  b -> kf\n\
                  end e\ns -> f\nf -> k -> e\nf -> k\n";
    assert_eq!(codes(nested), [Code::HostParallel]);
    // the branch of a non-interrupting event is no parallel branch here (LANG-013): hosts after the host and in the
    // branch are allowed
    let after = "process p\nstart s\nservice a\nservice c\nservice r\nboundary b timer \"PT1H\" on a [nonint]\n\
                 boundary d timer \"PT1H\" on c\nboundary x timer \"PT1H\" on r\nend e\nend g\nend h\nend i\n\
                 s -> a -> c -> e\nb -> r -> h\nd -> g\nx -> i\n";
    assert_eq!(codes(after), []);
    // a host with two outgoing edges splits along them, not along its boundary events
    let split_host = "process p\nstart s\nservice a\nservice r\nboundary b timer \"PT1H\" on a [nonint]\n\
                      boundary d timer \"PT1H\" on r\nend e\nend e2\nend g\nend h\n\
                      s -> a -> e\na -> e2\nb -> r -> h\nd -> g\n";
    assert_eq!(codes(split_host), []);
}

// LANG-013, TRANS-019: a non-interrupting boundary event stands at the top level of a process that no call activity
// calls; its branch meets no other path, and its host lies on no cycle.
#[test]
fn nonint_branch() {
    let base = "process p\nstart s\nservice a\nboundary b timer \"PT1H\" on a [nonint]\nend e\nend f\n\
                s -> a -> e\nb -> f\n";
    assert_eq!(codes(base), []);
    // the branch ends where the rest ends
    let shared = base.replace("b -> f", "b -> e").replace("end f\n", "");
    assert_eq!(codes(&shared), [Code::NonintBranch]);
    // the branch joins the rest: the join would wait for ever when the event does not fire
    let joined = "process p\nstart s\nservice a\nservice x\nand j\nboundary b timer \"PT1H\" on a [nonint]\n\
                  end e\ns -> a -> j\nb -> x -> j\nj -> e\n";
    assert_eq!(codes(joined), [Code::NonintBranch]);
    // the branch leads back to its host
    let back = "process p\nstart s\nxor m\nservice a\nboundary b timer \"PT1H\" on a [nonint]\nend e\n\
                s -> m -> a -> e\nb -> m\n";
    assert_eq!(codes(back), [Code::NonintBranch]);
    // the host lies on a cycle, through an exclusive gateway or through an interrupting event, or loops
    let cycle = "process p\ndata ok: bool\nstart s\nxor m\nservice a [out=ok]\nxor x\n\
                 boundary b timer \"PT1H\" on a [nonint]\nend e\nend f\n\
                 s -> m -> a -> x\nx -[ok]-> e\nx ==> m\nb -> f\n";
    assert_eq!(codes(cycle), [Code::NonintBranch]);
    let retry = base
        .replace(
            "end f\n",
            "end f\nboundary late timer \"PT2H\" on a\nxor m\n",
        )
        .replace("s -> a -> e", "s -> m -> a -> e\nlate -> m");
    assert_eq!(codes(&retry), [Code::NonintBranch]);
    let looping = "process p\ndata ok: bool\nstart s\nservice a [out=ok loop while=(ok)]\n\
                   boundary b timer \"PT1H\" on a [nonint]\nend e\nend f\ns -> a -> e\nb -> f\n";
    assert_eq!(codes(looping), [Code::NonintBranch]);
    // a cycle inside the branch is fine: the branch has one token
    let inner = "process p\ndata ok: bool\nstart s\nservice a\nboundary b timer \"PT1H\" on a [nonint]\n\
                 xor m\nservice r [out=ok]\nxor x\nend e\nend f\ns -> a -> e\nb -> m -> r -> x\n\
                 x -[ok]-> f\nx ==> m\n";
    assert_eq!(codes(inner), []);
    // a message trigger, and two non-interrupting events at one host, each with a branch of its own
    let two = "process p\nstart s\nservice a\nboundary b timer \"PT1H\" on a [nonint]\n\
               boundary m message \"ping\" on a [nonint]\nend e\nend f\nend g\ns -> a -> e\nb -> f\nm -> g\n";
    assert_eq!(codes(two), []);
    let met = two.replace("m -> g", "m -> f").replace("end g\n", "");
    // two branches that meet: each event is reported at its own line
    assert_eq!(codes(&met), [Code::NonintBranch, Code::NonintBranch]);
    let message = met.replace("m -> f", "m -> e");
    assert_eq!(codes(&message), [Code::NonintBranch]);
    // an interrupting event of the host that leads into the branch could put a second token there
    let into = base
        .replace(
            "end f\n",
            "end f\nboundary late timer \"PT2H\" on a\nservice r\n",
        )
        .replace("b -> f", "b -> r -> f\nlate -> r");
    assert_eq!(codes(&into), [Code::NonintBranch]);
    // not in a sub-process, an event sub-process or a called process yet
    let block = "process p\nstart s\nsubprocess k\n  start ks\n  service a\n  boundary b timer \"PT1H\" on a [nonint]\n\
                 \x20 end ke\n  end kf\n  ks -> a -> ke\n  b -> kf\nend e\ns -> k -> e\n";
    assert_eq!(codes(block), [Code::NotYet]);
    let handler = "process p\nstart s\nsubprocess k\n  start ks\n  end ke\n  ks -> ke\n\
                   \x20 subprocess h event\n    start hs timer \"PT1H\"\n    service a\n\
                   \x20   boundary b timer \"PT1M\" on a [nonint]\n    end he\n    end hf\n\
                   \x20   hs -> a -> he\n    b -> hf\nend e\ns -> k -> e\n";
    assert_eq!(codes(handler), [Code::NotYet, Code::NotYet]);
    let caller = "process q\nstart s\ncall c [process=p]\nend e\ns -> c -> e\n";
    assert_eq!(
        codes_of(&[("q.getriebe", caller), ("p.getriebe", base)]),
        [Code::NotYet]
    );
}

// LANG-012, TRANS-008
#[test]
fn flow_orphan() {
    assert_eq!(
        codes(&BASE.replace("end e", "end e\nservice b\nb -> e")),
        [Code::FlowOrphan]
    );
    let block = "process p\nstart s\nsubprocess b\n  start bs\n  service x\n  service y\n  end be\n\
                 \x20 bs -> x -> be\n  y -> be\nend e\ns -> b -> e\n";
    assert_eq!(codes(block), [Code::FlowOrphan]);
    // a boundary event needs no incoming edge
    let boundary = "process p\nstart s\nservice a\nboundary b timer \"PT1H\" on a\nend e\nend f\n\
                    s -> a -> e\nb -> f\n";
    assert_eq!(codes(boundary), []);
}

// LANG-012
#[test]
fn loop_out() {
    let text = "process p\ndata ok: bool control\nstart s\nservice a [loop while=(ok)]\nend e\nend f\n\
                s -> a\na -> e\na -> f\n";
    assert_eq!(codes(text), [Code::LoopOut]);
}

// LANG-001: a message has a name; the store keeps one message place per name (EXEC-001).
#[test]
fn empty_message_name() {
    let text = "process p\nstart s\ncatch m message \"\"\nend e\ns -> m -> e\n";
    assert_eq!(codes(text), [Code::Attr]);
}

// LANG-017: a name under a call that the checks cannot follow is not reported again; the call is.
#[test]
fn msg_target_behind_a_broken_call() {
    let calling = |attrs: &str| {
        format!(
            "process q\ndata k: text correlation\nstart s\ncall c [{attrs}]\nend e\ns -> c -> e\n"
        )
    };
    let send = sender("q", "c.m", "text", "v");
    // the called process is in a file that could not be read, is missing, or the call names it in the wrong form
    let broken = calling("process=b");
    for others in [
        vec![("q.getriebe", broken.as_str()), ("b.getriebe", "foo\n")],
        vec![("q.getriebe", broken.as_str())],
    ] {
        assert_eq!(sender_codes(&send, &others), [Code::NotYet], "{others:?}");
    }
    let wrong_form = calling("process=a,b");
    assert_eq!(
        sender_codes(&send, &[("q.getriebe", &wrong_form)]),
        [Code::NotYet]
    );
    // a name outside the broken call is still checked
    assert_eq!(
        sender_codes(&sender("q", "m", "text", ""), &[("q.getriebe", &broken)]),
        [Code::NotYet, Code::MsgTarget]
    );
}

// LANG-008, LANG-017, LANG-018: the checks of messages walk a cycle of calls once and leave it to `E-CALL-CYCLE`.
#[test]
fn messages_into_a_cycle_of_calls() {
    let q =
        "process q\ndata k: text correlation\nstart s\ncall c [process=b]\nend e\ns -> c -> e\n";
    let b =
        "process b\nstart s\ncatch w message \"m\"\ncall d [process=q]\nend e\ns -> w -> d -> e\n";
    let found = diagnostics(&[
        ("p.getriebe", &sender("q", "c.m", "text", "")),
        ("q.getriebe", q),
        ("b.getriebe", b),
    ]);
    let in_p: Vec<Code> = found
        .iter()
        .filter(|d| d.file == "p.getriebe")
        .map(|d| d.code)
        .collect();
    assert_eq!(in_p, [Code::NotYet]);
    assert!(found.iter().any(|d| d.code == Code::CallCycle));
    // every process calls every other one and has a message start: the walk stays linear in the processes
    let n = 12;
    let files: Vec<(String, String)> = (0..n)
        .map(|i| {
            let calls: String = (0..n)
                .filter(|&j| j != i)
                .map(|j| format!("call c{j} [process=p{j}]\n"))
                .collect();
            let chain: String = (0..n)
                .filter(|&j| j != i)
                .map(|j| format!(" -> c{j}"))
                .collect();
            let text = format!(
                "process p{i}\ndata k: text correlation\nstart s message \"go\"\n{calls}end e\ns{chain} -> e\n"
            );
            (format!("p{i}.getriebe"), text)
        })
        .collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(f, t)| (f.as_str(), t.as_str()))
        .collect();
    assert!(codes_of(&files).contains(&Code::CallCycle));
}

// LANG-017: no `E-MSG-KEY` against a correlation variable that is `E-CORR-TYPE` in the target.
#[test]
fn msg_key_after_corr_type() {
    let bool_key = RECEIVER.replace("data k: text correlation", "data k: bool correlation");
    let found = diagnostics(&[
        ("p.getriebe", &sender("q", "m", "text", "v")),
        ("q.getriebe", &bool_key),
    ]);
    let codes: Vec<Code> = found.iter().map(|d| d.code).collect();
    assert_eq!(
        codes,
        [Code::NotYet, Code::NotYet, Code::CorrType],
        "{found:?}"
    );
}

// LANG-016: `out` on a node that takes none is `E-ATTR`, and not also `E-CORR-WRITE`.
#[test]
fn corr_write_only_where_out_is_taken() {
    let with = |nodes: &str| {
        format!("process p\ndata k: text correlation\nstart s\n{nodes}\nend e\ns -> t -> e\n")
    };
    for nodes in [
        "send t message \"m\" [to=p key=k out=k]",
        "catch t timer \"PT1M\" [out=k]",
    ] {
        let found: Vec<Code> = codes(&with(nodes))
            .into_iter()
            .filter(|c| *c == Code::CorrWrite || *c == Code::Attr)
            .collect();
        assert_eq!(found, [Code::Attr], "{nodes}");
    }
}

// LANG-018, TRANS-024: the start of an event sub-process takes the name of the message start too; the message start
// of a called process does not, since it is ignored in a call. The diagnostic names the node as the caller sees it.
#[test]
fn message_start_name_and_other_starts() {
    let handler = "process p\ndata k: text correlation\nstart s message \"order\"\nsubprocess b\n  start bs\n  \
                   service x\n  end be\n  bs -> x -> be\n  subprocess h event\n    start hs message \"order\"\n    \
                   end he\n    hs -> he\nend e\ns -> b -> e\n";
    assert_eq!(
        codes(handler),
        [Code::NotYet, Code::NotYet, Code::Attr, Code::NotYet]
    );
    let caller = "process p\ndata k: text correlation\nstart s message \"c.order\"\ncall c [process=b]\nend e\n\
                  s -> c -> e\n";
    let starting =
        "process b\ndata k: text correlation\nstart s message \"order\"\nend e\ns -> e\n";
    let found: Vec<Code> = diagnostics(&[("p.getriebe", caller), ("b.getriebe", starting)])
        .iter()
        .filter(|d| d.file == "p.getriebe")
        .map(|d| d.code)
        .collect();
    assert_eq!(found, [Code::NotYet, Code::NotYet]);
    let catching = "process b\nstart s\ncatch w message \"order\"\nend e\ns -> w -> e\n";
    let found = diagnostics(&[("p.getriebe", caller), ("b.getriebe", catching)]);
    let attr = found
        .iter()
        .find(|d| d.code == Code::Attr)
        .expect("the call receives `c.order`");
    assert!(attr.message.contains("`c.w`"), "{attr}");
}

// LANG-017: a variable named twice in `in` is reported once.
#[test]
fn msg_data_once_per_variable() {
    assert_eq!(
        sender_codes(
            &sender("q", "m", "text", "w,w"),
            &[("q.getriebe", RECEIVER)]
        ),
        [Code::NotYet, Code::MsgData]
    );
}
