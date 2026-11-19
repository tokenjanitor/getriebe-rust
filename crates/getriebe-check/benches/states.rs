//! The measurement of the model check (`docs/benchmark.md`, SOUND-009): the number of states and the time of the
//! explorer on the example models and on models that are big on purpose. A measurement basis, not a gate: nothing
//! here fails because a number is high. Run it with `scripts/bench-check.sh`.
//!
//! Every case runs in a process of its own, so that the peak memory of the case is its own; the parent prints the
//! tables. `--case <n>` is the child mode and not meant for people.

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use getriebe_check::{Configuration, Profile, Property, Verdict, check};
use getriebe_compiler::compile;

#[path = "../tests/example_models/mod.rs"]
mod example_models;
use example_models::{example_files, sources, translatable};

/// The highest number of states of a measurement: above every profile, so that the profiles can be read off the table.
const MEASURE_BUDGET: usize = 2_500_000;

struct Case {
    family: &'static str,
    name: String,
    /// The files of the bundle that is compiled, and the process of it that is measured.
    files: Vec<(String, String)>,
    process: String,
    /// The control variables that the start data are assumed to set (SOUND-004).
    start: Vec<&'static str>,
}

// The generated models. Each is text in the notation, so that the compiler translates it like a model of a user.

/// `n` parallel branches of one service task each, between an `and` split and an `and` join.
fn wide(n: usize) -> String {
    let mut s =
        String::from("process wide\nstart s\nand split\nand join\nend e\ns -> split\njoin -> e\n");
    for i in 0..n {
        s += &format!("service t{i}\nsplit -> t{i} -> join\n");
    }
    s
}

/// `n` parallel branches, each with a user task that writes a control variable and an `xor` on it: every branch has
/// two ways. The variables are exact in the state (SOUND-004).
fn wide_choice(n: usize) -> String {
    let mut s = String::from(
        "process wide_choice\nstart s\nand split\nand join\nend e\ns -> split\njoin -> e\n",
    );
    for i in 0..n {
        s += &format!(
            "data b{i}: bool control\nuser c{i} [out=b{i}]\nxor x{i}\nservice a{i}\nservice d{i}\nxor m{i}\n\
             split -> c{i} -> x{i}\nx{i} -[b{i}]-> a{i}\nx{i} ==> d{i}\na{i} -> m{i}\nd{i} -> m{i}\nm{i} -> join\n"
        );
    }
    s
}

/// `k` blocks one after the other, each with `w` parallel service tasks.
fn blocks(k: usize, w: usize) -> String {
    let mut s = String::from("process blocks\nstart s\nend e\n");
    let mut prev = "s".to_string();
    for b in 0..k {
        s += &format!("and sp{b}\nand jn{b}\n{prev} -> sp{b}\n");
        for i in 0..w {
            s += &format!("service t{b}_{i}\nsp{b} -> t{b}_{i} -> jn{b}\n");
        }
        prev = format!("jn{b}");
    }
    s += &format!("{prev} -> e\n");
    s
}

/// `wide(n)`, then a flaw: an `xor` split whose two branches end in an `and` join, so the instance hangs at the end of
/// every run. The flaw lies behind the whole parallel part, as deep as a run goes.
fn wide_flawed(n: usize) -> String {
    let mut s = String::from(
        "process wide_flawed\nstart s\nand split\nand join\nend e\ndata f: bool control\nuser c [out=f]\nxor g\n\
         service p\nservice q\nand j2\ns -> split\njoin -> c -> g\ng -[f]-> p\ng ==> q\np -> j2\nq -> j2\nj2 -> e\n",
    );
    for i in 0..n {
        s += &format!("service t{i}\nsplit -> t{i} -> join\n");
    }
    s
}

/// A chain of `n` service tasks.
fn chain(n: usize) -> String {
    let mut s = String::from("process chain\nstart s\nend e\n");
    let mut prev = "s".to_string();
    for i in 0..n {
        s += &format!("service t{i}\n{prev} -> t{i}\n");
        prev = format!("t{i}");
    }
    s += &format!("{prev} -> e\n");
    s
}

/// `k` parallel branches, each a loop that counts a control variable from 0 up to `m` (as in `waiting.getriebe`).
fn counters(k: usize, m: usize) -> String {
    let mut s = String::from(
        "process counters\nstart s\nand split\nand join\nend e\ns -> split\njoin -> e\n",
    );
    for i in 0..k {
        s += &format!(
            "data c{i}: int[0..{m}] control\nxor r{i}\nservice w{i} [in=c{i} out=c{i}]\nxor a{i}\n\
             split -> r{i} -> w{i} -> a{i}\na{i} -[c{i} < {m}]-> r{i}\na{i} ==> join\n"
        );
    }
    s
}

/// A chain of `n` decisions on `n` control variables that a first user task writes.
fn decisions(n: usize) -> String {
    let outs: Vec<String> = (0..n).map(|i| format!("v{i}")).collect();
    let mut s = String::from("process decisions\nstart s\nend e\n");
    for v in &outs {
        s += &format!("data {v}: bool control\n");
    }
    s += &format!("user c [out={}]\ns -> c\n", outs.join(","));
    let mut prev = "c".to_string();
    for i in 0..n {
        s += &format!(
            "xor x{i}\nservice a{i}\nservice d{i}\nxor m{i}\n{prev} -> x{i}\nx{i} -[v{i}]-> a{i}\nx{i} ==> d{i}\n\
             a{i} -> m{i}\nd{i} -> m{i}\n"
        );
        prev = format!("m{i}");
    }
    s += &format!("{prev} -> e\n");
    s
}

/// Main example 3 with up to `k` reviewers: a multi-instance user task whose number of copies is a start variable in
/// `2..k`, and a partial join that waits for two of them.
fn multi(k: usize) -> String {
    format!(
        "process multi\ndata total: int\ndata reviewers: int[2..{k}] control\nstart s\n\
         user review [multi=parallel count=reviewers in=total,index]\nand quorum [wait=2]\nservice release\nend e\n\
         s -> review -> quorum -> release -> e\n"
    )
}

/// `k` parallel copies of a user task, a fixed number, and a partial join that waits for two of them.
fn multi_fixed(k: usize) -> String {
    format!(
        "process multi_fixed\nstart s\nuser review [multi=parallel count={k} in=index]\nand quorum [wait=2]\n\
         service release\nend e\ns -> review -> quorum -> release -> e\n"
    )
}

/// Up to `k` copies of a user task one after the other, their number a start variable in `1..k`.
fn multi_sequential(k: usize) -> String {
    format!(
        "process multi_sequential\ndata n: int[1..{k}] control\nstart s\n\
         user review [multi=sequential count=n in=index]\nend e\ns -> review -> e\n"
    )
}

/// An inclusive block with `b` conditional branches of one service task each, the conditions on start variables.
fn inclusive(b: usize) -> String {
    let mut s = String::from(
        "process inclusive\nstart s\nor split\nor join\nend e\ns -> split\njoin -> e\n",
    );
    for i in 0..b {
        s += &format!("data x{i}: bool control\nservice t{i}\nsplit -[x{i}]-> t{i} -> join\n");
    }
    s += "service d\nsplit ==> d -> join\n";
    s
}

fn generated(quick: bool) -> Vec<Case> {
    let single = |family: &'static str, name: String, text: String| Case {
        family,
        name,
        files: vec![("gen.getriebe".into(), text)],
        process: String::new(),
        start: Vec::new(),
    };
    let mut cases = Vec::new();
    let ns: &[usize] = if quick {
        &[2, 4, 6]
    } else {
        &[2, 4, 6, 8, 10, 12]
    };
    for &n in ns {
        cases.push(single("wide", format!("wide({n})"), wide(n)));
    }
    let ns: &[usize] = if quick { &[1, 2, 3] } else { &[1, 2, 3, 4, 5] };
    for &n in ns {
        cases.push(single(
            "wide-choice",
            format!("wide-choice({n})"),
            wide_choice(n),
        ));
    }
    let ns: &[usize] = if quick { &[2, 4] } else { &[4, 8, 10, 12] };
    for &n in ns {
        cases.push(single(
            "wide-flawed",
            format!("wide-flawed({n})"),
            wide_flawed(n),
        ));
    }
    for (k, w) in [(10, 3), (50, 3), (200, 3), (50, 6)] {
        if quick && k > 10 {
            continue;
        }
        cases.push(single("blocks", format!("blocks({k}, {w})"), blocks(k, w)));
    }
    for n in [10, 100, 1000] {
        if quick && n > 10 {
            continue;
        }
        cases.push(single("chain", format!("chain({n})"), chain(n)));
    }
    for (k, m) in [(1, 3), (1, 20), (2, 3), (2, 10), (3, 3), (3, 6), (4, 3)] {
        if quick && k > 2 {
            continue;
        }
        cases.push(single(
            "counters",
            format!("counters({k}, {m})"),
            counters(k, m),
        ));
    }
    let ns: &[usize] = if quick { &[2, 4] } else { &[2, 4, 6, 8] };
    for &n in ns {
        cases.push(single("decisions", format!("decisions({n})"), decisions(n)));
    }
    let ks: &[usize] = if quick {
        &[2, 3, 4]
    } else {
        &[2, 3, 4, 5, 6, 7, 8, 9, 10]
    };
    for &k in ks {
        let mut case = single("multi", format!("multi({k})"), multi(k));
        case.start = vec!["reviewers"];
        cases.push(case);
    }
    for &k in ks {
        cases.push(single(
            "multi-fixed",
            format!("multi-fixed({k})"),
            multi_fixed(k),
        ));
    }
    for &k in ks {
        let mut case = single(
            "multi-sequential",
            format!("multi-sequential({k})"),
            multi_sequential(k),
        );
        case.start = vec!["n"];
        cases.push(case);
    }
    let bs: &[usize] = if quick { &[2, 3] } else { &[2, 3, 4] };
    for &b in bs {
        let mut case = single("inclusive", format!("inclusive({b})"), inclusive(b));
        case.start = ["x0", "x1", "x2", "x3"][..b].to_vec();
        cases.push(case);
    }
    cases
}

fn cases(quick: bool) -> (Vec<Case>, Vec<String>) {
    let (files, skipped) = translatable(example_files());
    let bundle = compile(&sources(&files)).expect("the bundle compiled");
    let mut cases: Vec<Case> = bundle
        .processes
        .iter()
        .map(|p| Case {
            family: "example",
            name: format!("{} ({})", p.name, p.source),
            files: files.clone(),
            process: p.name.clone(),
            start: Vec::new(),
        })
        .collect();
    cases.extend(generated(quick));
    (cases, skipped)
}

/// What a child measured.
struct Measured {
    states: usize,
    edges: usize,
    exhaustive: bool,
    verdicts: String,
    millis: f64,
    reps: usize,
}

fn letter(v: Verdict) -> char {
    match v {
        Verdict::Holds => 'H',
        Verdict::Violated => 'V',
        Verdict::Unknown => '?',
        Verdict::NotChecked => '-',
    }
}

fn measure(case: &Case, budget: usize, reps: usize) -> Measured {
    let bundle = compile(&sources(&case.files)).expect("the case compiles");
    let process = bundle
        .processes
        .iter()
        .find(|p| case.process.is_empty() || p.name == case.process)
        .expect("the process is in the bundle");
    let configuration = case.start.iter().fold(
        Configuration::new(Profile::Thorough).with_budget(budget),
        |c, name| c.with_start_set(name),
    );
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..reps {
        let start = Instant::now();
        let report = check(process, &configuration).expect("the process can be checked");
        times.push(start.elapsed().as_secs_f64() * 1000.0);
        last = Some(report);
        // A case that has taken more than 20 s in all stops repeating.
        if times.iter().sum::<f64>() > 20_000.0 {
            break;
        }
    }
    times.sort_by(f64::total_cmp);
    let report = last.expect("at least one run");
    Measured {
        states: report.exploration.states,
        edges: report.exploration.edges,
        exhaustive: report.exploration.exhaustive,
        verdicts: [Property::Complete, Property::Safe, Property::Live]
            .iter()
            .map(|p| letter(report.verdict(*p)))
            .collect(),
        millis: times[times.len() / 2],
        reps: times.len(),
    }
}

/// Runs a case in a child process under `time`, to learn its peak memory; `None` for the memory where `time` does not
/// say.
fn child(
    exe: &Path,
    index: usize,
    budget: usize,
    reps: usize,
    quick: bool,
) -> (Measured, Option<u64>) {
    let mut args: Vec<String> = Vec::new();
    let timed = if cfg!(target_os = "macos") {
        args.push("-l".into());
        true
    } else if Path::new("/usr/bin/time").exists() {
        args.push("-v".into());
        true
    } else {
        false
    };
    let mut command = if timed {
        let mut c = Command::new("/usr/bin/time");
        c.args(&args).arg(exe);
        c
    } else {
        Command::new(exe)
    };
    command
        .args([
            "--case",
            &index.to_string(),
            "--budget",
            &budget.to_string(),
            "--reps",
            &reps.to_string(),
        ])
        .args(if quick { &["--quick"][..] } else { &[][..] });
    let output = command.output().expect("the child runs");
    assert!(
        output.status.success(),
        "the child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let out = String::from_utf8_lossy(&output.stdout);
    let line = out
        .lines()
        .find_map(|l| l.strip_prefix("RESULT\t"))
        .expect("the child reports");
    let f: Vec<&str> = line.split('\t').collect();
    let measured = Measured {
        states: f[0].parse().unwrap(),
        edges: f[1].parse().unwrap(),
        exhaustive: f[2] == "true",
        verdicts: f[3].to_string(),
        millis: f[4].parse().unwrap(),
        reps: f[5].parse().unwrap(),
    };
    let err = String::from_utf8_lossy(&output.stderr);
    let rss = err.lines().find_map(|l| {
        let l = l.trim();
        if l.ends_with("maximum resident set size") {
            // macOS: bytes
            l.split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
                .map(|b| b / 1024)
        } else {
            // Linux: "Maximum resident set size (kbytes): n"
            l.strip_prefix("Maximum resident set size (kbytes):")?
                .trim()
                .parse()
                .ok()
        }
    });
    (measured, rss)
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn fmt_ms(ms: f64) -> String {
    if ms >= 1000.0 {
        format!("{:.2} s", ms / 1000.0)
    } else if ms >= 10.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{ms:.2} ms")
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help") {
        println!(
            "usage: bench-check.sh [--quick] [--budget <states>] [--reps <n>] [--family <name>]\n\n\
             Measures the model check: states, edges and time on the examples and on generated models.\n\
             --quick   fewer and smaller models, once each\n\
             --family  one family: example, wide, wide-choice, wide-flawed, blocks, chain, counters,\n\
                       decisions, multi, multi-fixed, multi-sequential, inclusive\n\
             --budget  the states a check may create (default {MEASURE_BUDGET})\n\
             --reps    the runs of a case for the median (default 5, 1 with --quick)"
        );
        return;
    }
    let quick = args.iter().any(|a| a == "--quick");
    let budget = arg(&args, "--budget").map_or(MEASURE_BUDGET, |b| b.parse().expect("a number"));
    let reps =
        arg(&args, "--reps").map_or(if quick { 1 } else { 5 }, |b| b.parse().expect("a number"));
    let (cases, skipped) = cases(quick);

    if let Some(index) = arg(&args, "--case") {
        let case = &cases[index.parse::<usize>().expect("an index")];
        let m = measure(case, budget, reps);
        println!(
            "RESULT\t{}\t{}\t{}\t{}\t{}\t{}",
            m.states, m.edges, m.exhaustive, m.verdicts, m.millis, m.reps
        );
        return;
    }

    let exe = std::env::current_exe().expect("the path of the benchmark");
    println!("## Model check\n");
    println!(
        "Budget of the measurement: {budget} states. Verdicts: `P-COMPLETE`, `P-SAFE`, `P-LIVE` as H (holds), V \
         (violated), ? (unknown). Time: median of the runs, `reps` of them.\n"
    );
    if !skipped.is_empty() {
        println!("Left out, not translated yet: {}.\n", skipped.join(", "));
    }
    let only = arg(&args, "--family");
    if let Some(f) = only.as_deref()
        && !cases.iter().any(|c| c.family == f)
    {
        eprintln!("no family `{f}`; see --help");
        std::process::exit(2);
    }
    let mut family = "";
    for (index, case) in cases.iter().enumerate() {
        if only.as_deref().is_some_and(|f| f != case.family) {
            continue;
        }
        if case.family != family {
            family = case.family;
            println!(
                "\n### {family}\n\n| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |\n|---|---|---|---|---|---|---|---|---|"
            );
        }
        let (m, rss) = child(&exe, index, budget, reps, quick);
        let rate = m.states as f64 / (m.millis / 1000.0);
        println!(
            "| {} | {} | {} | {} | {} | {} | {:.0} | {} | {} |",
            case.name,
            m.states,
            m.edges,
            if m.exhaustive { "yes" } else { "budget" },
            m.verdicts,
            fmt_ms(m.millis),
            rate,
            rss.map_or("n/a".to_string(), |k| format!("{} MiB", k / 1024)),
            m.reps,
        );
    }
}
