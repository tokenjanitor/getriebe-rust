//! The names of the places and transitions of a deployed process, for reports (TRANS-001).

use getriebe_store::deploy::Process;

/// The names of the places and transitions of a net: derived from the node ids of the model (TRANS-001).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Names {
    pub places: Vec<String>,
    pub transitions: Vec<String>,
}

impl Names {
    /// The names a deployed process gives its places and transitions.
    pub fn of(process: &Process) -> Names {
        Names {
            places: process.places.iter().map(|o| o.name.clone()).collect(),
            transitions: process.transitions.iter().map(|o| o.name.clone()).collect(),
        }
    }

    /// The name of place `p`, or `p<number>`.
    pub fn place(&self, p: usize) -> String {
        self.places
            .get(p)
            .cloned()
            .unwrap_or_else(|| format!("p{p}"))
    }

    /// The name of transition `t`, or `t<number>`.
    pub fn transition(&self, t: usize) -> String {
        self.transitions
            .get(t)
            .cloned()
            .unwrap_or_else(|| format!("t{t}"))
    }
}
