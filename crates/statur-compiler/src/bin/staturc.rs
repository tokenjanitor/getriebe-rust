//! `staturc`, the command line of the compiler.
//!
//! - `staturc check <file>...` reads the files, checks them as one bundle and prints every diagnostic to standard
//!   error.
//! - `staturc diagram <file>` reads one file and prints the Mermaid flowchart of its process graph to standard output
//!   (LANG-003). It draws what it reads and reports only syntax errors; `check` judges the model.
//!
//! Exit code 0: success; 1: diagnostics; 2: wrong arguments or a file that cannot be read.

use std::process::ExitCode;

use statur_compiler::{Source, check, diagram, parse};

const USAGE: &str = "usage: staturc check <file.statur>...\n       staturc diagram <file.statur>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((command, files)) if command == "check" && !files.is_empty() => check_files(files),
        Some((command, [file])) if command == "diagram" => draw(file),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn read(file: &str) -> Result<String, ExitCode> {
    std::fs::read_to_string(file).map_err(|e| {
        eprintln!("staturc: cannot read {file}: {e}");
        ExitCode::from(2)
    })
}

fn check_files(files: &[String]) -> ExitCode {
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
            eprintln!("staturc: {} diagnostic(s)", diagnostics.len());
            ExitCode::from(1)
        }
    }
}
