//! The choice of the next firing of an instance: which enabled transition fires, with which binding, and what the
//! store thread is asked to commit. Pure functions, without input and output.
//!
//! Any choice among the enabled transitions keeps every property (CONC-003); this one refines it so that it is
//! deterministic and weakly fair (CONC-004). The transitions are tried in cyclic order, starting after the transition
//! that fired last in the instance, and the first enabled one fires with its lowest binding (the tokens with the
//! lowest ids, so the oldest token of a place goes first). A transition that stays enabled is reached within one
//! round of the transitions, because every firing moves the start past the transition that fired. The transition
//! that fired last is part of the journal, so the choice depends only on durable state, and a restart chooses as an
//! uninterrupted run would; only transitions refused at the current version (DATA-003) are forgotten at a restart and
//! tried again.

use statur_core::net::{Binding, Marking, Net};
use statur_store::driver::Description;
use statur_store::{EntryState, FireArgs, Instance, OutboxEntry, Record, Version};
use std::collections::BTreeSet;

/// Transitions that were refused at a version of an instance and are not tried again until the instance changes
/// (DATA-003).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refused {
    pub version: Version,
    pub transitions: BTreeSet<usize>,
}

impl Refused {
    /// Whether transition `t` is refused at `version`.
    pub fn contains(&self, version: Version, t: usize) -> bool {
        self.version == version && self.transitions.contains(&t)
    }
}

/// The first enabled transition of `net` in `m` in cyclic order after `last` (from 0 if `last` is `None`), with the
/// binding of the lowest token ids, skipping the transitions in `skip`. `None` if no other transition is enabled.
/// CONC-003, CONC-004
pub fn choose(
    net: &Net,
    m: &Marking,
    last: Option<usize>,
    skip: impl Fn(usize) -> bool,
) -> Option<(usize, Binding)> {
    let n = net.transition_count();
    let start = last.map_or(0, |t| t.wrapping_add(1) % n.max(1));
    (0..n)
        .map(|k| (start + k) % n)
        .filter(|&t| !skip(t))
        .find_map(|t| m.lowest_binding(net, t).map(|b| (t, b)))
}

/// The firing of instance `instance` that the shell asks the store thread to commit, or `None` if no transition is
/// enabled that `refused` does not exclude. The writes are those of the data function of the chosen transition,
/// computed on the instance data at the version that the firing checks (DATA-003).
pub fn prepare(
    net: &Net,
    description: &Description,
    instance: &Instance,
    last: Option<usize>,
    refused: Option<&Refused>,
) -> Option<FireArgs> {
    let skip = |t| refused.is_some_and(|r| r.contains(instance.version, t));
    choose(net, &instance.marking, last, skip).map(|(transition, binding)| FireArgs {
        version: instance.version,
        transition,
        binding,
        effects: description.effects(transition).to_vec(),
        writes: description.writes(transition, &instance.data),
    })
}

/// The transition of the last firing in `journal`, if any.
pub fn last_fired(journal: &[Record]) -> Option<usize> {
    journal.iter().rev().find_map(|r| match r {
        Record::Fire { transition, .. } => Some(*transition),
        Record::Inbox { .. } => None,
    })
}

/// Whether an instance is complete: no token is left and no outbox entry of it is open (FIRE-008).
pub fn is_complete(instance: &Instance, outbox: &[OutboxEntry]) -> bool {
    instance.marking.token_slice().is_empty() && outbox.iter().all(|e| e.state != EntryState::Open)
}
