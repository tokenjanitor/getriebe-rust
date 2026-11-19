//! The report of a model check (SOUND-012): a data structure, with a text form for people.

use crate::config::{Configuration, Cost, Maturity, Policy, Property};
use crate::process::Names;
use getriebe_store::Value;
use std::fmt;

/// What a verdict says about a property (SOUND-008).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Holds,
    /// Violated, with a counterexample or, for `P-LIVE`, the dead transitions.
    Violated,
    /// The exploration did not decide the property. A verdict never reads `Holds` because the budget ran out.
    Unknown,
    NotChecked,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Holds => "holds",
            Verdict::Violated => "violated",
            Verdict::Unknown => "unknown",
            Verdict::NotChecked => "not checked",
        }
    }
}

/// An assumption the verdicts rest on (SOUND-003, SOUND-004); every report lists those of [`Assumption::ALL`], and
/// [`Assumption::StartSets`] when the configuration names variables that the start data set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assumption {
    /// Every open effect entry may be answered with a result.
    EffectsAnswer,
    /// Every open timer entry may expire, in any order of the open timers; the check computes with no durations.
    TimersExpireInAnyOrder,
    /// A message may arrive for every message place that holds no token, as long as the instance is not complete, also
    /// again after it was consumed.
    MessagesMayArrive,
    /// An effect of a task whose failure some transition consumes (a task with a catcher) may also fail.
    CaughtTasksMayFail,
    /// The failure of any other task is not a move; it leaves the task waiting for ever, and the instance stuck unless
    /// a boundary event at the task or the cancel of an enclosing scope takes the task (TRANS-010).
    UncaughtFailuresAreNotMoves,
    /// Control variables are exact in the abstract state, including that they are unset; at the creation of an
    /// instance each is unset or holds any value of its domain.
    ControlDataAreExact,
    /// The values of all other variables are not kept; guards that read them are unknown.
    OtherDataAreFree,
    /// A control variable written from values that are not known takes any value of its domain.
    UnknownControlWritesChooseAnyValue,
    /// The start data of every instance set the control variables that the configuration names
    /// (`Configuration::start_set`); no initial state leaves them unset.
    StartSets,
}

impl Assumption {
    /// Every assumption of the exhaustive search, in the order of the report.
    pub const ALL: [Assumption; 8] = [
        Assumption::EffectsAnswer,
        Assumption::TimersExpireInAnyOrder,
        Assumption::MessagesMayArrive,
        Assumption::CaughtTasksMayFail,
        Assumption::UncaughtFailuresAreNotMoves,
        Assumption::ControlDataAreExact,
        Assumption::OtherDataAreFree,
        Assumption::UnknownControlWritesChooseAnyValue,
    ];

    pub fn text(self) -> &'static str {
        match self {
            Assumption::EffectsAnswer => "every open effect is answered with a result",
            Assumption::TimersExpireInAnyOrder => {
                "every open timer expires, in any order, with no durations"
            }
            Assumption::MessagesMayArrive => {
                "a message may arrive for every empty message place, also again after it was consumed"
            }
            Assumption::CaughtTasksMayFail => "an effect of a task with a catcher may also fail",
            Assumption::UncaughtFailuresAreNotMoves => {
                "the failure of a task without a catcher is not a move (it leaves the task waiting until a cancel \
                 takes it)"
            }
            Assumption::ControlDataAreExact => {
                "control variables are exact; at the start each is unset or has any value, unless assumed set by \
                 the start data; a guard that reads an unset one is not enabled"
            }
            Assumption::OtherDataAreFree => {
                "other variables are not kept; a guard that reads one may go either way"
            }
            Assumption::UnknownControlWritesChooseAnyValue => {
                "a control variable written from unknown values takes any value of its domain"
            }
            Assumption::StartSets => "the start data of every instance set:",
        }
    }
}

/// What the exploration did (SOUND-012).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exploration {
    /// The abstract states created, the initial one included.
    pub states: usize,
    /// The edges of the explored graph; moves that lead to the same abstract state are one edge (SOUND-002).
    pub edges: usize,
    /// Whether every reachable state was explored: the search was not cut off by the budget, and no state was left out
    /// under `P-SAFE`.
    pub exhaustive: bool,
    /// Whether the budget cut the search off.
    pub budget_reached: bool,
    /// The number of states that hold more tokens in a place than its capacity, and were not explored further.
    pub unsafe_states: usize,
}

/// What a step of a counterexample is (SOUND-011).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// A transition fires.
    Fire,
    /// An effect answers with a result.
    Answer,
    /// An effect fails, after its last attempt (EXEC-005).
    Fail,
    /// A message arrives (EXEC-006); `Step::message` names it.
    Message,
    /// A timer expires.
    Expire,
}

/// One step of a counterexample run (SOUND-011).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub kind: StepKind,
    /// The transition the step belongs to: the one that fires, the one that requested the effect or timer, or for a
    /// message the first one that takes a token from its place (0 if there is none).
    pub transition: usize,
    /// The name of the message that arrives, for a `Message` step.
    pub message: Option<String>,
    /// For an answer or an expiry, the request of that transition.
    pub request: Option<usize>,
    /// Whether the transition fired on a guard that is unknown: the model leaves the branch open.
    pub open_guard: bool,
    /// What the environment chose for control variables that are written from unknown values: a value, or `None` for
    /// unset (a copy of an unset variable) or, for the answer of an effect, a result that does not write the variable.
    pub choices: Vec<(String, Option<Value>)>,
}

/// A request that is open at the end of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    pub kind: StepKind,
    pub transition: usize,
    pub request: usize,
}

/// A transition that holds some of the tokens it needs but not all: where a join waits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub transition: usize,
    /// The input places that hold fewer tokens than the arc requires.
    pub missing: Vec<usize>,
}

/// The state at the end of a counterexample (SOUND-011).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndState {
    /// The places that hold tokens, with the number of tokens, in place order.
    pub tokens: Vec<(usize, usize)>,
    pub open: Vec<OpenRequest>,
    /// The control variables with their values, in name order; `None` is unset.
    pub control: Vec<(String, Option<Value>)>,
    pub waiting: Vec<Waiting>,
}

/// A run from the creation of an instance to the end of a finding (SOUND-011).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counterexample {
    /// The control variables that the start data of the instance set; the others are unset (SOUND-004).
    pub start: Vec<(String, Value)>,
    pub steps: Vec<Step>,
    pub end: EndState,
}

/// Why a verdict is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The budget was reached before the property was decided.
    Budget,
    /// A state was left out because a place holds more tokens than its capacity (SOUND-006).
    Unsafe,
}

/// A finding of a property. The codes are those of SOUND-012's table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    /// `E-SOUND-STUCK` (`P-COMPLETE`): a reachable state from which completion is not reachable.
    ///
    /// The counterexample is the shortest run to a stuck state in which the instance hangs, one that only the arrival
    /// of a message can still move; if there is none, the shortest run to a stuck state. `first_stuck` is the length of
    /// the shortest run to any stuck state: the first point from which completion is no longer possible; it is known
    /// only when the search was exhaustive.
    Stuck {
        counterexample: Counterexample,
        /// The number of stuck states found; with an exhaustive search all of them, otherwise those that have no move
        /// (at least that many).
        stuck_states: usize,
        /// The length of the shortest run to any stuck state, if the whole graph was explored.
        first_stuck: Option<usize>,
    },
    /// `E-SOUND-UNSAFE` (`P-SAFE`): a reachable state in which a place holds more tokens than its capacity.
    Unsafe {
        place: usize,
        tokens: usize,
        counterexample: Counterexample,
    },
    /// `W-SOUND-DEAD` (`P-LIVE`): a transition that no run fires.
    Dead { transition: usize },
    /// `I-SOUND-UNKNOWN`: the property was not decided.
    Unknown { reason: Reason, states: usize },
}

impl Finding {
    /// The diagnostic code of the finding.
    pub fn code(&self) -> &'static str {
        match self {
            Finding::Stuck { .. } => "E-SOUND-STUCK",
            Finding::Unsafe { .. } => "E-SOUND-UNSAFE",
            Finding::Dead { .. } => "W-SOUND-DEAD",
            Finding::Unknown { .. } => "I-SOUND-UNKNOWN",
        }
    }
}

/// The report of one property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyReport {
    pub property: Property,
    pub maturity: Maturity,
    pub cost: Cost,
    pub policy: Policy,
    pub verdict: Verdict,
    pub findings: Vec<Finding>,
}

/// A hint that is no finding about the control flow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hint {
    /// `I-SOUND-FAILURE`: no transition takes the token of the failure place of this effect, so its failure leaves the
    /// task waiting, and the instance stuck unless a boundary event at the task or the cancel of an enclosing scope
    /// takes the task (TRANS-010).
    Failure { transition: usize, request: usize },
}

impl Hint {
    pub fn code(&self) -> &'static str {
        match self {
            Hint::Failure { .. } => "I-SOUND-FAILURE",
        }
    }
}

/// The report of a model check (SOUND-012).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The configuration the check ran with.
    pub configuration: Configuration,
    pub exploration: Exploration,
    pub assumptions: Vec<Assumption>,
    pub properties: Vec<PropertyReport>,
    pub hints: Vec<Hint>,
}

impl Report {
    /// The report of `property`.
    pub fn property(&self, property: Property) -> &PropertyReport {
        self.properties
            .iter()
            .find(|p| p.property == property)
            .expect("a report holds every property")
    }

    /// The verdict of `property`.
    pub fn verdict(&self, property: Property) -> Verdict {
        self.property(property).verdict
    }

    /// The report as text, with the places and transitions named by `names`.
    pub fn text(&self, names: &Names) -> String {
        let mut out = String::new();
        // Writing to a string cannot fail.
        let _ = self.write_text(&mut out, names);
        out
    }

    fn write_text(&self, f: &mut impl fmt::Write, names: &Names) -> fmt::Result {
        let e = &self.exploration;
        let c = &self.configuration;
        writeln!(
            f,
            "model check: profile {}, budget {}",
            c.profile.name(),
            c.budget()
        )?;
        writeln!(
            f,
            "explored {} states and {} edges; {}",
            e.states,
            e.edges,
            if e.exhaustive {
                "every reachable state"
            } else if e.budget_reached {
                "stopped at the budget"
            } else {
                "states over the capacity left out"
            }
        )?;
        writeln!(f, "assumptions:")?;
        for a in &self.assumptions {
            match a {
                Assumption::StartSets => {
                    let names: Vec<&str> = c.start_set().iter().map(String::as_str).collect();
                    writeln!(f, "  {} {}", a.text(), names.join(", "))?
                }
                _ => writeln!(f, "  {}", a.text())?,
            }
        }
        for p in &self.properties {
            writeln!(f, "{}: {}", p.property, p.verdict.name())?;
            for finding in &p.findings {
                write!(f, "  {}", finding.code())?;
                match finding {
                    Finding::Stuck {
                        counterexample,
                        stuck_states,
                        first_stuck,
                    } => {
                        let at_least = if first_stuck.is_some() {
                            ""
                        } else {
                            "at least "
                        };
                        write!(f, ": {at_least}{stuck_states} stuck states")?;
                        match first_stuck {
                            Some(n) => writeln!(f, ", completion is lost after {n} steps")?,
                            None => writeln!(f)?,
                        }
                        write_run(f, counterexample, names)?;
                    }
                    Finding::Unsafe {
                        place,
                        tokens,
                        counterexample,
                    } => {
                        writeln!(f, ": {} holds {tokens} tokens", names.place(*place))?;
                        write_run(f, counterexample, names)?;
                    }
                    Finding::Dead { transition } => {
                        writeln!(f, ": {} never fires", names.transition(*transition))?;
                    }
                    Finding::Unknown { reason, states } => {
                        let why = match reason {
                            Reason::Budget => "the budget was reached",
                            Reason::Unsafe => "states over the capacity were left out",
                        };
                        writeln!(f, ": {why} after {states} states")?;
                    }
                }
            }
        }
        for h in &self.hints {
            match h {
                Hint::Failure {
                    transition,
                    request,
                } => writeln!(
                    f,
                    "{}: request {request} of {} has no catcher; its failure leaves the task waiting until a \
                     cancel takes it",
                    h.code(),
                    names.transition(*transition)
                )?,
            }
        }
        Ok(())
    }
}

fn write_run(f: &mut impl fmt::Write, run: &Counterexample, names: &Names) -> fmt::Result {
    if !run.start.is_empty() {
        write!(f, "    start with")?;
        for (name, value) in &run.start {
            write!(f, " {name}={value:?}")?;
        }
        writeln!(f)?;
    }
    for (i, s) in run.steps.iter().enumerate() {
        let what = match s.kind {
            StepKind::Fire => "fire",
            StepKind::Answer => "answer of",
            StepKind::Fail => "failure of",
            StepKind::Message => "message for",
            StepKind::Expire => "expiry of a timer of",
        };
        match &s.message {
            Some(name) => write!(f, "    {}. {what} {name:?}", i + 1)?,
            None => write!(
                f,
                "    {}. {what} {}",
                i + 1,
                names.transition(s.transition)
            )?,
        }
        if s.open_guard {
            write!(f, " (guard open)")?;
        }
        for (name, value) in &s.choices {
            match value {
                Some(v) => write!(f, " {name}={v:?}")?,
                None => write!(f, " {name}=unset")?,
            }
        }
        writeln!(f)?;
    }
    let end = &run.end;
    write!(f, "    end:")?;
    for (place, n) in &end.tokens {
        write!(f, " {}x{n}", names.place(*place))?;
    }
    for r in &end.open {
        write!(f, " open({})", names.transition(r.transition))?;
    }
    writeln!(f)?;
    for w in &end.waiting {
        write!(f, "    {} waits for", names.transition(w.transition))?;
        for p in &w.missing {
            write!(f, " {}", names.place(*p))?;
        }
        writeln!(f)?;
    }
    Ok(())
}
