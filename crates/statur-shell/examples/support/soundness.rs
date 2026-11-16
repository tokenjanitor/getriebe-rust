use statur_check::{Configuration, Maturity, Policy, Report, Verdict};
use statur_shell::check::{Checked, ModelCheck};
use statur_store::Process;

#[derive(Default)]
pub struct Soundness(pub Configuration);

impl ModelCheck for Soundness {
    type Report = Report;
    type Error = statur_check::CheckError;

    fn all_skipped(&self) -> bool {
        self.0.all_skipped()
    }

    fn check(&self, process: &Process) -> Result<Checked<Report>, Self::Error> {
        let report = statur_check::check(process, &self.0)?;
        let accepted = accepts(&report);
        Ok(Checked { report, accepted })
    }
}

/// Policy is separate from exploration: experimental properties never block deployment.
pub fn accepts(report: &Report) -> bool {
    report.properties.iter().all(|p| {
        p.maturity == Maturity::Experimental
            || p.policy != Policy::Enforce
            || p.verdict == Verdict::Holds
    })
}
