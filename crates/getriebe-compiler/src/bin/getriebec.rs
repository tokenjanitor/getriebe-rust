//! `getriebec`, the command line of the compiler.
//!
//! - `getriebec check <file>...` reads the files, checks them as one bundle and prints every diagnostic to standard
//!   error.
//! - `getriebec diagram <file>` reads one file and prints the Mermaid flowchart of its process graph to standard output
//!   (LANG-003). It draws what it reads and reports only syntax errors; `check` judges the model.
//!
//! Exit code 0: accepted (including warnings); 1: structural diagnostics or enforced findings;
//! 2: wrong arguments, unreadable input or a checker error.

use std::process::ExitCode;

use getriebe_check::{Configuration, Maturity, Policy, Profile, Property, Verdict};
use getriebe_compiler::{Source, check, compile, diagram, parse};

const USAGE: &str = "usage: getriebec check [--no-sound] [--profile quick|standard|thorough]
                      [--policy [P-COMPLETE|P-SAFE|P-LIVE=]enforce|warn|skip]...
                      [--start-set <control-variable>]... <file.getriebe>...
       getriebec diagram <file.getriebe>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((command, args)) if command == "check" => match options(args) {
            Ok(options) => check_files(&options),
            Err(error) => {
                eprintln!("getriebec: {error}\n{USAGE}");
                ExitCode::from(2)
            }
        },
        Some((command, [file])) if command == "diagram" => draw(file),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn read(file: &str) -> Result<String, ExitCode> {
    std::fs::read_to_string(file).map_err(|e| {
        eprintln!("getriebec: cannot read {file}: {e}");
        ExitCode::from(2)
    })
}

struct Options {
    files: Vec<String>,
    sound: bool,
    configuration: Configuration,
}

fn options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        files: Vec::new(),
        sound: true,
        configuration: Configuration::default(),
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--no-sound" => options.sound = false,
            "--" => {
                options.files.extend(args.cloned());
                break;
            }
            "--profile" | "--policy" | "--start-set" => {
                let value = args
                    .next()
                    .ok_or_else(|| format!("{arg} requires a value"))?;
                match arg.as_str() {
                    "--profile" => {
                        options.configuration.profile = match value.as_str() {
                            "quick" => Profile::Quick,
                            "standard" => Profile::Standard,
                            "thorough" => Profile::Thorough,
                            _ => return Err(format!("unknown profile {value:?}")),
                        }
                    }
                    "--start-set" => {
                        options.configuration = options.configuration.with_start_set(value)
                    }
                    _ => {
                        let (property, policy) = value
                            .split_once('=')
                            .map_or((None, value.as_str()), |(p, v)| (Some(p), v));
                        let policy = match policy {
                            "enforce" => Policy::Enforce,
                            "warn" => Policy::Warn,
                            "skip" => Policy::Skip,
                            _ => return Err(format!("unknown policy {policy:?}")),
                        };
                        let properties = match property {
                            None => Property::ALL.to_vec(),
                            Some(name) => vec![
                                Property::ALL
                                    .into_iter()
                                    .find(|p| p.name() == name)
                                    .ok_or_else(|| format!("unknown property {name:?}"))?,
                            ],
                        };
                        for p in properties {
                            options.configuration = options.configuration.with_policy(p, policy);
                        }
                    }
                }
            }
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg:?}")),
            _ => options.files.push(arg.clone()),
        }
    }
    if options.files.is_empty() {
        return Err("no input files".into());
    }
    Ok(options)
}

fn check_files(options: &Options) -> ExitCode {
    let files = &options.files;
    let mut texts = Vec::new();
    for file in files {
        match read(file) {
            Ok(text) => texts.push(text),
            Err(code) => return code,
        }
    }
    let sources: Vec<Source> = files
        .iter()
        .zip(&texts)
        .map(|(file, text)| Source { file, text })
        .collect();
    // SOUND-013: structural failures stop before translation and exploration. --no-sound preserves the
    // structural-only call, including for models whose translation is not available yet.
    if !options.sound || options.configuration.all_skipped() {
        return match check(&sources) {
            Ok(processes) => {
                println!(
                    "getriebec: {} process(es) checked (model check skipped)",
                    processes.len()
                );
                ExitCode::SUCCESS
            }
            Err(diagnostics) => structural_errors(&diagnostics),
        };
    }
    let bundle = match compile(&sources) {
        Ok(bundle) => bundle,
        Err(diagnostics) => return structural_errors(&diagnostics),
    };
    let mut rejected = false;
    for process in &bundle.processes {
        match getriebe_check::check(process, &options.configuration) {
            Ok(report) => {
                rejected |= report.properties.iter().any(|p| {
                    p.maturity == Maturity::Stable
                        && p.policy == Policy::Enforce
                        && p.verdict != Verdict::Holds
                });
                eprintln!("{}: {}", process.name, report.source_text(process));
            }
            Err(error) => {
                // A checker error is never a model diagnostic or an accepted result, even under warn.
                eprintln!(
                    "getriebec: model check failed for {}: {error}",
                    process.name
                );
                return ExitCode::from(2);
            }
        }
    }
    println!("getriebec: {} process(es) checked", bundle.processes.len());
    if rejected {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn structural_errors(diagnostics: &[getriebe_compiler::Diagnostic]) -> ExitCode {
    for d in diagnostics {
        eprintln!("{d}");
    }
    eprintln!("getriebec: {} diagnostic(s)", diagnostics.len());
    ExitCode::from(1)
}

fn draw(file: &str) -> ExitCode {
    let text = match read(file) {
        Ok(text) => text,
        Err(code) => return code,
    };
    match parse(file, &text) {
        Ok(process) => {
            print!("{}", diagram::mermaid(&process));
            ExitCode::SUCCESS
        }
        Err(diagnostics) => {
            for d in &diagnostics {
                eprintln!("{d}");
            }
            eprintln!("getriebec: {} diagnostic(s)", diagnostics.len());
            ExitCode::from(1)
        }
    }
}
