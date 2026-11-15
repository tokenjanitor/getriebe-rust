//! Compiler of Statur, front end: reads process models in the text notation (`docs/spec/notation.md`) into process
//! graphs (LANG-010) and checks them, reporting every problem it finds as a diagnostic (LANG-007), and draws them as
//! diagrams (LANG-003). The library does no input and output: sources come in as strings, and the binary `staturc`
//! reads the files.
//!
//! - `graph`: the process graph, independent of the syntax, and its writer back to the notation;
//! - `expr`: the expression language of conditions (DATA-006) and its type check (LANG-002);
//! - `parse`: the reader of the text notation;
//! - `check`: the checks on the graphs of a bundle;
//! - `diag`: diagnostics and their codes;
//! - `diagram`: Mermaid flowcharts of process graphs.

pub mod diag;
pub mod diagram;
pub mod expr;
pub mod graph;

mod check;
mod parse;

pub use check::MAX_COMBINATIONS;
pub use diag::{Code, Diagnostic};
pub use graph::Process;

/// One source file of a bundle: its name, as diagnostics show it, and its text.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    pub file: &'a str,
    pub text: &'a str,
}

/// Reads one file into a process graph, without checking it, or returns its syntax errors.
pub fn parse(file: &str, text: &str) -> Result<Process, Vec<Diagnostic>> {
    parse::parse(file, text)
}

/// Checks process graphs as one bundle, whatever reader produced them.
pub fn check_graphs(processes: &[Process]) -> Vec<Diagnostic> {
    check::check(processes, true)
}

/// Reads and checks the files of one bundle (a deployment unit, TRANS-002). Returns the process graphs if there is no
/// diagnostic, and otherwise every diagnostic, ordered by file and line.
pub fn check(sources: &[Source<'_>]) -> Result<Vec<Process>, Vec<Diagnostic>> {
    let mut processes = Vec::new();
    let mut diagnostics = Vec::new();
    for s in sources {
        match parse(s.file, s.text) {
            Ok(p) => processes.push(p),
            Err(d) => diagnostics.extend(d),
        }
    }
    let complete = diagnostics.is_empty();
    diagnostics.extend(check::check(&processes, complete));
    diagnostics.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    if diagnostics.is_empty() {
        Ok(processes)
    } else {
        Err(diagnostics)
    }
}
