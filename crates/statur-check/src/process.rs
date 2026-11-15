//! The input of the model check: a deployed process (EXEC-001) and the names of its places and transitions
//! (TRANS-001).

use crate::explore::CheckError;
use statur_core::net::{Net, Transition};
use statur_store::driver::Description;

/// A deployed process version as the model check reads it (SOUND-001): the structure of its net, its initial marking
/// (TRANS-008), its description (EXEC-001) and the names of its places and transitions. The check builds the net
/// from the structure, so that it reads the arcs, requests and withdrawn places that `Net` does not hand out.
#[derive(Clone, Debug)]
pub struct Process {
    pub places: usize,
    /// The inbox places (NET-006).
    pub inbox: Vec<usize>,
    pub transitions: Vec<Transition>,
    /// The number of tokens in every place of the initial marking.
    pub initial: Vec<usize>,
    pub description: Description,
    /// Names for reports; places and transitions keep their numbers where there are none.
    pub names: Names,
}

impl Process {
    /// The net of the process, if it is well formed (NET-001).
    pub fn net(&self) -> Result<Net, CheckError> {
        Net::new(self.places, self.inbox.clone(), self.transitions.clone()).map_err(CheckError::Net)
    }
}

/// The names of the places and transitions of a net: derived from the node ids of the model (TRANS-001).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Names {
    pub places: Vec<String>,
    pub transitions: Vec<String>,
}

impl Names {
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
