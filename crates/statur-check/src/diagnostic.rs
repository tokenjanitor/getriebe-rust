//! Source diagnostics for a checked process (LANG-007, TRANS-001, SOUND-011, SOUND-012).
use crate::{Finding, Hint, Maturity, Policy, Property, Report, Step, Verdict};
use statur_store::deploy::{Origin, Process};
use std::fmt;

/// The policy, rather than the first letter of the code, determines the severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Information,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Information => "info",
        })
    }
}

/// A step with both its net identity and its source node (including inlined calls and copies).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocatedStep {
    pub step: Step,
    pub origin: Origin,
}

/// A diagnostic ready for a caller to display, retaining the machine-readable counterexample in the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub property: Option<Property>,
    pub origin: Origin,
    /// Other waiting nodes, or nodes on a loop when no quiet stuck state exists.
    pub related: Vec<Origin>,
    pub message: String,
    pub hint: String,
    pub trace: Vec<LocatedStep>,
}

fn fallback(process: &Process) -> Origin {
    process
        .transitions
        .first()
        .or_else(|| process.places.first())
        .cloned()
        .unwrap_or_else(|| Origin {
            name: process.name.clone(),
            node: process.name.clone(),
            file: process.source.clone(),
            line: 1,
        })
}

fn transition(process: &Process, t: usize) -> Origin {
    process
        .transitions
        .get(t)
        .cloned()
        .unwrap_or_else(|| fallback(process))
}

fn place(process: &Process, p: usize) -> Origin {
    process
        .places
        .get(p)
        .cloned()
        .unwrap_or_else(|| fallback(process))
}

impl Report {
    /// Source diagnostics in property/finding order (SOUND-012); the report must belong to `process`.
    pub fn diagnostics(&self, process: &Process) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        for property in &self.properties {
            let severity =
                if property.policy == Policy::Enforce && property.maturity == Maturity::Stable {
                    Severity::Error
                } else if property.verdict == Verdict::Unknown {
                    Severity::Information
                } else {
                    Severity::Warning
                };
            for finding in &property.findings {
                let mut d = Diagnostic {
                    code: finding.code(),
                    severity,
                    property: Some(property.property),
                    origin: fallback(process),
                    related: Vec::new(),
                    message: String::new(),
                    hint: String::new(),
                    trace: Vec::new(),
                };
                let run = match finding {
                    Finding::Stuck { counterexample, .. } => {
                        d.related = counterexample
                            .end
                            .waiting
                            .iter()
                            .map(|w| transition(process, w.transition))
                            .collect();
                        // A cycle can lose completion at creation, with an empty shortest run. Name its active nodes.
                        if d.related.is_empty() {
                            d.related = process
                                .net
                                .transitions
                                .iter()
                                .enumerate()
                                .filter(|(_, t)| {
                                    t.pre.iter().enumerate().any(|(p, need)| {
                                        *need > 0
                                            && counterexample
                                                .end
                                                .tokens
                                                .iter()
                                                .any(|(at, n)| *at == p && *n > 0)
                                    })
                                })
                                .map(|(t, _)| transition(process, t))
                                .collect();
                        }
                        if let Some(origin) = d.related.first() {
                            d.origin = origin.clone();
                        } else if let Some((p, _)) = counterexample.end.tokens.first() {
                            d.origin = place(process, *p);
                        }
                        d.message = format!(
                            "Completion cannot be reached from the recorded state at node {:?}.",
                            d.origin.node
                        );
                        d.hint = "Follow the trace and the missing inputs; check guards and the join's incoming branches under the listed environment assumptions.".into();
                        Some(counterexample)
                    }
                    Finding::Unsafe {
                        place: p,
                        tokens,
                        counterexample,
                    } => {
                        d.origin = place(process, *p);
                        d.message = format!(
                            "Place {:?} holds {tokens} tokens, exceeding its declared capacity.",
                            d.origin.name
                        );
                        d.hint = "Check splits, merges and repeated deliveries on the trace to this place.".into();
                        Some(counterexample)
                    }
                    Finding::Dead { transition: t } => {
                        d.origin = transition(process, *t);
                        d.message = format!(
                            "Transition {:?} of node {:?} never fires.",
                            d.origin.name, d.origin.node
                        );
                        d.hint = "Check its incoming branches and guard; an unreachable default may be intentional.".into();
                        None
                    }
                    Finding::Unknown { reason, states } => {
                        d.message = format!(
                            "{} is undecided after {states} states ({reason:?}).",
                            property.property
                        );
                        d.hint = "An unknown verdict is no soundness proof; use a larger profile for a reached budget, or fix the reported capacity violation.".into();
                        None
                    }
                };
                if let Some(run) = run {
                    d.trace = run
                        .steps
                        .iter()
                        .map(|s| LocatedStep {
                            step: s.clone(),
                            origin: transition(process, s.transition),
                        })
                        .collect();
                }
                out.push(d);
            }
        }
        for hint in &self.hints {
            let Hint::Failure { transition: t, .. } = hint;
            let origin = transition(process, *t);
            out.push(Diagnostic {
                code: hint.code(), severity: Severity::Information, property: None,
                message: format!("Failure of task {:?} leaves it waiting unless a cancel takes it.", origin.node),
                hint: "Add an error catcher if failure must be handled; uncaught failures are excluded from the explored moves.".into(),
                origin, related: Vec::new(), trace: Vec::new(),
            });
        }
        out
    }

    /// The report as text with source diagnostics and node-id traces, followed by the full end states and assumptions.
    pub fn source_text(&self, process: &Process) -> String {
        let mut out = self
            .diagnostics(process)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&self.text(&crate::Names::of(process)));
        out
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{}:{}: {} ({}): {}",
            self.origin.file, self.origin.line, self.code, self.severity, self.message
        )?;
        writeln!(f, "  hint: {}", self.hint)?;
        for origin in &self.related {
            writeln!(
                f,
                "  node {} ({}:{})",
                origin.node, origin.file, origin.line
            )?;
        }
        for (i, s) in self.trace.iter().enumerate() {
            writeln!(
                f,
                "  {}. {:?} {} ({}:{})",
                i + 1,
                s.step.kind,
                s.origin.node,
                s.origin.file,
                s.origin.line
            )?;
        }
        Ok(())
    }
}
