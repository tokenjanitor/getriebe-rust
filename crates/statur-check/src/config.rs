//! The configuration of a model check: profile and budget, the mode of exploration and the policy of every property
//! (SOUND-009, SOUND-010), the control variables that the start data set (SOUND-004), and the properties themselves
//! with their maturity and cost class (SOUND-014).

use std::collections::BTreeSet;
use std::fmt;

/// A named budget (SOUND-009), fixed by the measurement of the explorer (`docs/benchmark.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Quick,
    Standard,
    Thorough,
}

impl Profile {
    /// The highest number of abstract states the exploration creates under this profile.
    pub fn budget(self) -> usize {
        match self {
            Profile::Quick => 20_000,
            Profile::Standard => 200_000,
            Profile::Thorough => 2_000_000,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Profile::Quick => "quick",
            Profile::Standard => "standard",
            Profile::Thorough => "thorough",
        }
    }
}

/// The mode of exploration (SOUND-009). The only mode is the exhaustive search; the parameter keeps room for others
/// (SOUND-014).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Exhaustive,
}

/// What the caller does with the findings of a property (SOUND-010). The check computes the same either way, except
/// that a property under `Skip` is not evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    Enforce,
    Warn,
    Skip,
}

/// Whether a property may make a caller reject a model (SOUND-014).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maturity {
    Stable,
    Experimental,
}

/// What a property needs besides the explored graph (SOUND-014).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cost {
    /// The explored graph is enough.
    Cheap,
    /// It needs an abstraction of its own or a further search.
    Expensive,
}

/// A property of a process model: a named evaluation on the explored graph (SOUND-005 to SOUND-007).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Property {
    /// Option to complete (SOUND-005).
    Complete,
    /// Bounded places (SOUND-006).
    Safe,
    /// No dead transitions (SOUND-007).
    Live,
}

impl Property {
    /// Every property, in the order of the report.
    pub const ALL: [Property; 3] = [Property::Complete, Property::Safe, Property::Live];

    /// The name of the property in reports and diagnostics.
    pub fn name(self) -> &'static str {
        match self {
            Property::Complete => "P-COMPLETE",
            Property::Safe => "P-SAFE",
            Property::Live => "P-LIVE",
        }
    }

    pub fn maturity(self) -> Maturity {
        Maturity::Stable
    }

    pub fn cost(self) -> Cost {
        Cost::Cheap
    }

    fn index(self) -> usize {
        match self {
            Property::Complete => 0,
            Property::Safe => 1,
            Property::Live => 2,
        }
    }
}

impl fmt::Display for Property {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The configuration of a check (SOUND-009, SOUND-010): a profile that sets the budget, an override of the budget,
/// the mode, a policy per property, and the control variables that the start data set (SOUND-004). The default is
/// the default of the engine: `Warn` for every property with the profile `Quick`, and no variable assumed set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configuration {
    pub profile: Profile,
    /// Overrides the budget of the profile.
    pub budget: Option<usize>,
    pub mode: Mode,
    policies: [Policy; 3],
    /// Control variables that the caller assumes every start sets: they are never unset in an initial state.
    start: BTreeSet<String>,
}

impl Default for Configuration {
    fn default() -> Configuration {
        Configuration::new(Profile::Quick)
    }
}

impl Configuration {
    /// A configuration with `profile` and the policy `Warn` for every property.
    pub fn new(profile: Profile) -> Configuration {
        Configuration {
            profile,
            budget: None,
            mode: Mode::Exhaustive,
            policies: [Policy::Warn; 3],
            start: BTreeSet::new(),
        }
    }

    /// The same configuration with the assumption that the start data of every instance set the control variable
    /// `name` (SOUND-004): no initial state leaves it unset, and the report lists the assumption. Nothing checks that
    /// the starts do so; the verdicts hold for the instances whose start does.
    pub fn with_start_set(mut self, name: &str) -> Configuration {
        self.start.insert(name.to_string());
        self
    }

    /// The control variables assumed set by the start data, in the order of their names.
    pub fn start_set(&self) -> &BTreeSet<String> {
        &self.start
    }

    /// The highest number of abstract states the exploration creates.
    pub fn budget(&self) -> usize {
        self.budget.unwrap_or_else(|| self.profile.budget())
    }

    pub fn policy(&self, property: Property) -> Policy {
        self.policies[property.index()]
    }

    /// The same configuration with `policy` for `property`.
    pub fn with_policy(mut self, property: Property, policy: Policy) -> Configuration {
        self.policies[property.index()] = policy;
        self
    }

    /// The same configuration with `budget` states.
    pub fn with_budget(mut self, budget: usize) -> Configuration {
        self.budget = Some(budget);
        self
    }

    /// Whether every property is skipped; the caller then has no reason to call the check (SOUND-010).
    pub fn all_skipped(&self) -> bool {
        Property::ALL
            .iter()
            .all(|p| self.policy(*p) == Policy::Skip)
    }
}
