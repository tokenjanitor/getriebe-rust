//! The model check boundary (SOUND-010, SOUND-013). The shell knows no explorer or concrete report type: an embedding
//! supplies the checker and keeps its configuration. Reports, including counterexamples, cross this boundary intact.

use getriebe_store::{Deployment, Process, ProcessId, Reader, StoreError};
use std::convert::Infallible;
use std::fmt;

/// A check configured by the embedding. A usual implementation owns the explorer's configuration, whose default is
/// `warn` for every property with profile `quick` (SOUND-009, SOUND-010). Implementing `Default` opts into the
/// engine's default deployment API and must select that configuration. The shell never needs to link the explorer.
pub trait ModelCheck {
    type Report;
    type Error;

    /// Whether every property has policy `skip`. The shell then does not call `check`, even on a stored version.
    fn all_skipped(&self) -> bool;

    /// Checks `process` under this checker's configuration. Return an error for a failed check, never for a finding.
    /// The outcome accepts iff every stable property under `enforce` holds; `warn` and `skip` accept, and experimental
    /// properties never reject (SOUND-008, SOUND-010, SOUND-014). Preserve the whole report, also when rejecting.
    fn check(&self, process: &Process) -> Result<Checked<Self::Report>, Self::Error>;
}

/// A report and the embedding's policy decision. This decision never changes the report's verdicts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked<R> {
    pub report: R,
    pub accepted: bool,
}

/// An explicit opt-out for embeddings that do not link a model checker (SOUND-013).
#[derive(Clone, Copy, Debug, Default)]
pub struct SkipCheck;

impl ModelCheck for SkipCheck {
    type Report = ();
    type Error = Infallible;

    fn all_skipped(&self) -> bool {
        true
    }

    fn check(&self, _: &Process) -> Result<Checked<()>, Infallible> {
        unreachable!("the shell does not call an entirely skipped check")
    }
}

/// One process's report in the order of the processes of a bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessReport<R> {
    pub process: String,
    pub checked: Checked<R>,
}

/// The committed deployment and its reports. An entirely skipped check returns no reports.
#[derive(Debug)]
pub struct CheckedDeployment<R> {
    pub deployment: Deployment,
    pub reports: Vec<ProcessReport<R>>,
}

/// A read failure or a check failure, distinct from a report that finds a flawed model.
#[derive(Debug)]
pub enum CheckError<E> {
    Store(StoreError),
    Check(E),
}

impl<E: fmt::Display> fmt::Display for CheckError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(e) => write!(f, "{e}"),
            Self::Check(e) => write!(f, "model check failed: {e}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for CheckError<E> {}

/// Checks a stored version without starting an engine or loading a compiler (SOUND-013). The stored process contains
/// the names and source locations. A nonexistent version is a store error even when every property is skipped.
/// No store transaction is opened during the exploration, and no report is stored.
pub fn check_version<C: ModelCheck + ?Sized>(
    reader: &mut Reader,
    version: ProcessId,
    checker: &C,
) -> Result<Option<C::Report>, CheckError<C::Error>> {
    let process = reader.process(version).map_err(CheckError::Store)?;
    check_process(&process.process, checker)
}

pub(crate) fn check_process<C: ModelCheck + ?Sized>(
    process: &Process,
    checker: &C,
) -> Result<Option<C::Report>, CheckError<C::Error>> {
    if checker.all_skipped() {
        Ok(None)
    } else {
        checker
            .check(process)
            .map(|checked| Some(checked.report))
            .map_err(CheckError::Check)
    }
}
