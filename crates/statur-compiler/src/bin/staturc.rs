//! `staturc`, the command line of the compiler.
//!
//! `staturc check <file>...` reads the files, checks them as one bundle and prints every diagnostic to standard
//! error. Exit code 0: no diagnostic; 1: diagnostics; 2: wrong arguments or a file that cannot be read.

use std::process::ExitCode;

use statur_compiler::{Source, check};

const USAGE: &str = "usage: staturc check <file.statur>...";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((command, files)) if command == "check" && !files.is_empty() => check_files(files),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn check_files(files: &[String]) -> ExitCode {
    let mut texts = Vec::new();
    for file in files {
        match std::fs::read_to_string(file) {
            Ok(text) => texts.push(text),
            Err(e) => {
                eprintln!("staturc: cannot read {file}: {e}");
                return ExitCode::from(2);
            }
        }
    }
    let sources: Vec<Source> = files
        .iter()
        .zip(&texts)
        .map(|(file, text)| Source { file, text })
        .collect();
    match check(&sources) {
        Ok(processes) => {
            println!(
                "staturc: {} process(es) checked, no diagnostics",
                processes.len()
            );
            ExitCode::SUCCESS
        }
        Err(diagnostics) => {
            for d in &diagnostics {
                eprintln!("{d}");
            }
            eprintln!("staturc: {} diagnostic(s)", diagnostics.len());
            ExitCode::from(1)
        }
    }
}
