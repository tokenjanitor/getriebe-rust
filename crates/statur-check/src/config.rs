//! The configuration of a model check: profile and budget, the bound of `P-SAFE`, the mode of exploration and the
//! policy of every property (SOUND-009, SOUND-010), and the properties themselves with their maturity and cost class
//! (SOUND-014).

use std::fmt;

/// A named budget (SOUND-009). The values are provisional until the measurement of the explorer fixes them.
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

/// The configuration of a check (SOUND-009, SOUND-010): a profile that sets the budget, single overrides of the budget
/// and the bound, the mode, and a policy per property. The default is the default of the engine: `Warn` for every
/// property with the profile `Quick` and the bound 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configuration {
    pub profile: Profile,
    /// Overrides the budget of the profile.
    pub budget: Option<usize>,
    /// The bound of `P-SAFE`: the most tokens a place other than a message place may hold (SOUND-006). The default is 1.
    pub bound: usize,
    pub mode: Mode,
    policies: [Policy; 3],
}

impl Default for Configuration {
    fn default() -> Configuration {
        Configuration::new(Profile::Quick)
    }
}

impl Configuration {
    /// A configuration with `profile`, the bound 1 and the policy `Warn` for every property.
    pub fn new(profile: Profile) -> Configuration {
        Configuration {
            profile,
            budget: None,
            bound: 1,
            mode: Mode::Exhaustive,
            policies: [Policy::Warn; 3],
        }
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

    /// The same configuration with the bound `bound` for `P-SAFE`.
    pub fn with_bound(mut self, bound: usize) -> Configuration {
        self.bound = bound;
        self
    }

    /// Whether every property is skipped; the caller then has no reason to call the check (SOUND-010).
    pub fn all_skipped(&self) -> bool {
        Property::ALL
            .iter()
            .all(|p| self.policy(*p) == Policy::Skip)
    }
}
