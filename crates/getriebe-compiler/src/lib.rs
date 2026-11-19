//! Compiler of Getriebe: reads process models in the text notation (`docs/spec/notation.md`) into process graphs
//! (LANG-010), checks them, reporting every problem it finds as a diagnostic (LANG-007), draws them as diagrams
//! (LANG-003), and translates them into nets with their descriptions, ready to be deployed (TRANS-001). The library
//! does no input and output: sources come in as strings, and the binary `getriebec` reads the files.
//!
//! - `graph`: the process graph, independent of the syntax, and its writer back to the notation;
//! - `expr`: the expression language of conditions (DATA-006) and its type check (LANG-002);
//! - `parse`: the reader of the text notation;
//! - `check`: the checks on the graphs of a bundle;
//! - `diag`: diagnostics and their codes;
//! - `diagram`: Mermaid flowcharts of process graphs;
//! - `translate`: the translation of checked graphs into a bundle of deployed processes, nets with their descriptions
//!   (TRANS-001, TRANS-008 to TRANS-017, TRANS-025 to TRANS-029).

pub mod diag;
pub mod diagram;
pub mod expr;
pub mod graph;
pub mod translate;

mod check;
mod parse;

pub use check::MAX_COMBINATIONS;
pub use diag::{Code, Diagnostic};
pub use getriebe_store::deploy::Bundle;
pub use graph::Process;
pub use translate::{DEFAULT_ATTEMPTS, DEFAULT_LEASE, translate};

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

/// Reads, checks and translates the files of one bundle (TRANS-002): every process of the files becomes a compiled
/// process of the bundle, in the order of the files, ready to be deployed (STORE-013). Returns every diagnostic of
/// reading, checking and translating instead if there is one. The files need distinct, non-empty names, and at least
/// one of them; a store rejects a bundle without a process (`Bundle::validate`).
pub fn compile(sources: &[Source<'_>]) -> Result<Bundle, Vec<Diagnostic>> {
    let processes = check(sources)?;
    translate::bundle(&processes, sources)
}

#[cfg(test)]
mod soundness_catalog;
