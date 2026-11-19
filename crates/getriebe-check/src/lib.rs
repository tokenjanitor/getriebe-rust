//! The model check of Getriebe (`docs/spec/soundness.md`): it explores every run of a deployed process and reports, for
//! each property, whether it holds, with a shortest run that shows a violation.
//!
//! The check is a pure function, [`check`], from a [`Process`] and a [`Configuration`] to a [`Report`] (SOUND-001): no
//! store, no engine, no clock, no input or output, and equal inputs give equal reports. It takes the moves from the
//! reference stepper of `getriebe-store` (`exec`), so that the execution semantics is written once; what the check adds
//! is the abstraction of the state (SOUND-002), the moves of the environment (SOUND-003), the three-valued guards
//! (SOUND-004), the breadth-first search with a budget (SOUND-008) and the properties as evaluations on the graph
//! (SOUND-005 to SOUND-007).
//!
//! The explorer is tested, not proven; a `Holds` rests on its completeness (ADR 0005, trusted base).

mod config;
mod cycles;
mod diagnostic;
mod explore;
mod guard;
mod process;
mod properties;
mod report;

pub use config::{Configuration, Cost, Maturity, Mode, Policy, Profile, Property};
pub use diagnostic::{Diagnostic, LocatedStep, Severity};
pub use explore::CheckError;
pub use getriebe_store::deploy::Process;
pub use guard::{Abstract, Tri, Val, Write};
pub use process::Names;
pub use report::{
    Assumption, Counterexample, EndState, Exploration, Finding, Hint, OpenRequest, PropertyReport,
    Reason, Report, Step, StepKind, Verdict, Waiting,
};

use getriebe_core::net::Request;

/// Checks `process` under `configuration` (SOUND-001). Findings about the model are in the report; an error means
/// that the input is not a process the explorer can take, or that the explorer failed.
///
/// A property under the policy `Skip` is not evaluated and has the verdict `NotChecked`; if every property is
/// skipped, nothing is explored.
pub fn check(process: &Process, configuration: &Configuration) -> Result<Report, CheckError> {
    let hints = hints(process);
    if configuration.all_skipped() {
        return Ok(Report {
            configuration: configuration.clone(),
            exploration: Exploration {
                states: 0,
                edges: 0,
                exhaustive: false,
                budget_reached: false,
                unsafe_states: 0,
            },
            assumptions: assumptions(configuration),
            properties: Property::ALL
                .iter()
                .map(|&property| PropertyReport {
                    property,
                    maturity: property.maturity(),
                    cost: property.cost(),
                    policy: Policy::Skip,
                    verdict: Verdict::NotChecked,
                    findings: Vec::new(),
                })
                .collect(),
            hints,
        });
    }
    let explorer = explore::Explorer::new(process, configuration)?;
    let graph = explorer.explore()?;
    let properties = properties::evaluate(&explorer, &graph, configuration)?;
    let report = Report {
        configuration: configuration.clone(),
        exploration: Exploration {
            states: graph.nodes.len(),
            edges: graph.edges.len(),
            exhaustive: graph.exhaustive(),
            budget_reached: graph.budget_reached,
            unsafe_states: graph.unsafe_nodes,
        },
        assumptions: assumptions(configuration),
        properties,
        hints,
    };
    // SOUND-011: validate the returned records, rather than trusting the graph's parent slots.
    for property in &report.properties {
        for finding in &property.findings {
            match finding {
                Finding::Stuck { counterexample, .. } | Finding::Unsafe { counterexample, .. } => {
                    explorer.replay(counterexample)?;
                }
                _ => {}
            }
        }
    }
    Ok(report)
}

/// Replays a recorded counterexample through the reference stepper under its abstract choices (SOUND-011).
/// This confirms the run and its end state, not the verdict or the existence of concrete data for an open guard.
/// A record that cannot replay is an error of the checker, never a finding about the model.
pub fn replay(
    process: &Process,
    configuration: &Configuration,
    run: &Counterexample,
) -> Result<(), CheckError> {
    explore::Explorer::new(process, configuration)?.replay(run)
}

/// The assumptions the verdicts rest on (SOUND-012): those of every exhaustive search, and the start data that the
/// configuration assumes (SOUND-004).
fn assumptions(configuration: &Configuration) -> Vec<Assumption> {
    let mut all = Assumption::ALL.to_vec();
    if !configuration.start_set().is_empty() {
        all.push(Assumption::StartSets);
    }
    all
}

/// `I-SOUND-FAILURE` (SOUND-003): an effect whose failure place no transition takes a token from leaves its task
/// waiting when the effect fails, until a boundary event at the task or a cancel takes it, if ever (TRANS-010).
fn hints(process: &Process) -> Vec<Hint> {
    let caught = |place: usize| {
        process
            .net
            .transitions
            .iter()
            .any(|t| t.pre.get(place).is_some_and(|w| *w > 0))
    };
    let mut hints = Vec::new();
    for (transition, t) in process.net.transitions.iter().enumerate() {
        for (request, r) in t.requests.iter().enumerate() {
            if let Request::Effect { failure, .. } = r
                && !caught(*failure)
            {
                hints.push(Hint::Failure {
                    transition,
                    request,
                });
            }
        }
    }
    hints
}
