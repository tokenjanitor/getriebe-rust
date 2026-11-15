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
//!
//! For a deployed process, enabled means that the guard of the transition holds and its data function evaluates too,
//! on the instance data at the version that the firing checks (EXEC-003). The round still reaches every transition
//! that stays enabled in this sense, so the choice stays weakly fair. A guard or data function that cannot be
//! evaluated (it reads an unset variable) enables nothing; the machine reports it and does not evaluate it again at
//! that version (DATA-003, DATA-005).

use statur_core::net::{Binding, Marking, Net};
use statur_store::driver::Description;
use statur_store::expr::EvalError;
use statur_store::{FireArgs, Instance, Record, Version};
use std::collections::BTreeSet;

/// Transitions that were refused at a version of an instance, by the store or because their guard or data function
/// could not be evaluated, and are not tried again until the instance changes (DATA-003, DATA-005).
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
/// Enabled here means enabled in the net; `prepare` goes through the same cyclic order and adds the guards and data
/// functions. CONC-003, CONC-004
pub fn choose(
    net: &Net,
    m: &Marking,
    last: Option<usize>,
    skip: impl Fn(usize) -> bool,
) -> Option<(usize, Binding)> {
    cyclic(net, last)
        .filter(|&t| !skip(t))
        .find_map(|t| m.lowest_binding(net, t).map(|b| (t, b)))
}

/// The transitions of `net` in cyclic order after `last`, from 0 if `last` is `None`.
fn cyclic(net: &Net, last: Option<usize>) -> impl Iterator<Item = usize> {
    let n = net.transition_count();
    let start = last.map_or(0, |t| t.wrapping_add(1) % n.max(1));
    (0..n).map(move |k| (start + k) % n)
}

/// What the choice found for an instance: the firing to commit, if any, and the transitions it passed over because
/// their guard or data function could not be evaluated (DATA-003, DATA-005).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub fire: Option<FireArgs>,
    pub failed: Vec<(usize, EvalError)>,
}

/// The firing of instance `instance` that the shell asks the store thread to commit, if a transition is enabled that
/// `refused` does not exclude. Enabled means as EXEC-003 says: enabled in the net, with a guard that holds and a data
/// function that evaluates, both on the instance data at the version that the firing checks (DATA-003, DATA-005).
/// The transitions are tried in the cyclic order of `choose`; one whose guard does not hold is passed over, and so is
/// one whose guard or data function cannot be evaluated, which `Choice::failed` names. The writes of the data function
/// are checked by the store; writes that fail the check are refused there (DATA-002).
pub fn prepare(
    net: &Net,
    description: &Description,
    instance: &Instance,
    last: Option<usize>,
    refused: Option<&Refused>,
) -> Choice {
    let mut choice = Choice::default();
    for t in cyclic(net, last) {
        if refused.is_some_and(|r| r.contains(instance.version, t)) {
            continue;
        }
        let Some(binding) = instance.marking.lowest_binding(net, t) else {
            continue;
        };
        match description.evaluate(t, &instance.data) {
            Ok(None) => {}
            Ok(Some(writes)) => {
                choice.fire = Some(FireArgs {
                    version: instance.version,
                    transition: t,
                    binding,
                    effects: description.effects(t).to_vec(),
                    writes,
                });
                break;
            }
            Err(error) => choice.failed.push((t, error)),
        }
    }
    choice
}

/// Whether instance `instance` may have a firing: a transition enabled in the net whose guard holds or cannot be
/// evaluated, so that a read reports it. Used by the scans (CONC-009). The scans evaluate guards without reporting
/// them and know nothing of refusals: an instance whose guard was reported at its version gets a read from every
/// periodic scan, which passes over the refused transition and reports nothing again.
pub fn may_fire(net: &Net, description: &Description, instance: &Instance) -> bool {
    (0..net.transition_count()).any(|t| {
        instance.marking.is_enabled(net, t) && description.guard(t, &instance.data) != Ok(false)
    })
}

/// The transition of the last firing in `journal`, if any.
pub fn last_fired(journal: &[Record]) -> Option<usize> {
    journal.iter().rev().find_map(|r| match r {
        Record::Fire { transition, .. } => Some(*transition),
        Record::Inbox { .. } | Record::Message { .. } | Record::Complete => None,
    })
}
