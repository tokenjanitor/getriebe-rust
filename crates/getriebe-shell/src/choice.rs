//! The choice of the next firing of an instance: which enabled transition fires, with which binding, and what the
//! store thread is asked to commit. Pure functions, without input and output.
//!
//! Any choice among the enabled transitions keeps every property (CONC-003); this one refines it so that it is
//! deterministic and weakly fair (CONC-004). The transitions are tried in cyclic order, starting after the transition
//! that fired last in the instance, and the first enabled one, `r`, is reached with its lowest binding (the tokens
//! with the lowest ids, so the oldest token of a place goes first). The transition that fired last is part of the
//! journal, so the choice depends only on durable state, and a restart chooses as an uninterrupted run would; only
//! transitions refused at the current version (DATA-003) are forgotten at a restart and tried again.
//!
//! **Races** (CONC-004, CONC-011). If other enabled transitions compete with `r` (some place holds too few tokens
//! for both), the one whose firing time (NET-008, of its lowest binding) is the earliest fires instead of `r`, and
//! among equals the one with the lowest number: the event that happened first wins. The preference is allowed only if
//! it does not break the fairness: the winner `w` may pass over the transitions from `r` up to it in cyclic order only
//! if its firing takes away what each one among them needs that is enabled in the net (guards are not looked at,
//! which is conservative).
//! Then no transition that stays enabled is skipped, the start of the next round (after `w`) is never past one, and the
//! distance of the start to it shrinks with every firing, so it fires within one round. Otherwise `r` fires, which any
//! choice may do. So an unrelated enabled transition that lies between two competitors in cyclic order lets `r` fire,
//! and then the race is decided by the order, not by the time. Competition is counted on the tokens a transition
//! consumes, as CONC-011 defines it; a reset that takes away what another transition needs is no competition.
//!
//! For a deployed process, enabled means that the guard of the transition holds and its data function evaluates too,
//! on the instance data at the version that the firing checks (EXEC-003). The round still reaches every transition
//! that stays enabled in this sense, so the choice stays weakly fair. A guard or data function that cannot be
//! evaluated (it reads an unset variable) enables nothing; the machine reports it and does not evaluate it again at
//! that version (DATA-003, DATA-005).

use getriebe_core::net::{Binding, Marking, Net, Timestamp};
use getriebe_store::driver::Description;
use getriebe_store::expr::EvalError;
use getriebe_store::{FireArgs, Instance, Record, Version};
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

/// What looking at one transition found.
enum Look<W> {
    /// The guard does not hold.
    Disabled,
    /// The guard or the data function cannot be evaluated.
    Failed(EvalError),
    /// It may fire, with `W` the writes of its data function.
    Ready(W),
}

/// The first enabled transition of `net` in `m` in cyclic order after `last` (from 0 if `last` is `None`), with the
/// binding of the lowest token ids, skipping the transitions in `skip`, or the winner of a race with it (see the
/// module documentation). `None` if no other transition is enabled. Enabled here means enabled in the net; `prepare`
/// goes through the same choice and adds the guards and data functions. CONC-003, CONC-004
pub fn choose(
    net: &Net,
    m: &Marking,
    last: Option<usize>,
    skip: impl Fn(usize) -> bool,
) -> Option<(usize, Binding)> {
    select(net, m, last, skip, |_, _| Look::Ready(()), &mut Vec::new())
        .map(|(t, binding, ())| (t, binding))
}

/// The transitions of `net` in cyclic order after `last`, from 0 if `last` is `None`.
fn cyclic(net: &Net, last: Option<usize>) -> impl Iterator<Item = usize> {
    let n = net.transition_count();
    let start = last.map_or(0, |t| t.wrapping_add(1) % n.max(1));
    (0..n).map(move |k| (start + k) % n)
}

/// The choice of the module documentation. `look` says whether a transition with its binding may fire; a transition
/// that cannot be evaluated is passed over, and entered into `failed` if the choice reaches it (a competitor that
/// cannot be evaluated is none).
fn select<W>(
    net: &Net,
    m: &Marking,
    last: Option<usize>,
    skip: impl Fn(usize) -> bool,
    mut look: impl FnMut(usize, &Binding) -> Look<W>,
    failed: &mut Vec<(usize, EvalError)>,
) -> Option<(usize, Binding, W)> {
    let order: Vec<usize> = cyclic(net, last).collect();
    let mut reached = None;
    for (i, &t) in order.iter().enumerate() {
        if skip(t) {
            continue;
        }
        let Some(binding) = m.lowest_binding(net, t) else {
            continue;
        };
        match look(t, &binding) {
            Look::Ready(w) => {
                reached = Some((i, binding, w));
                break;
            }
            Look::Failed(e) => failed.push((t, e)),
            Look::Disabled => {}
        }
    }
    let (at, binding, writes) = reached?;
    let first = order[at];
    // The races: the transitions after `first` that compete with it, and the earliest of them and `first`.
    let mut counts = vec![0; net.places()];
    for token in m.token_slice() {
        counts[token.place] += 1;
    }
    let mut best = (firing_time(m, &binding), first);
    let mut winner = None;
    for (i, &t) in order.iter().enumerate().skip(at + 1) {
        if skip(t) || !competes(net, &counts, first, t) {
            continue;
        }
        let Some(b) = m.lowest_binding(net, t) else {
            continue;
        };
        match look(t, &b) {
            Look::Ready(w) => {
                let key = (firing_time(m, &b), t);
                if key < best {
                    best = key;
                    winner = Some((i, b, w));
                }
            }
            // Not reported: it is reported when it is reached, and until then it is no competitor.
            Look::Failed(_) | Look::Disabled => {}
        }
    }
    match winner {
        Some((i, b, w)) if takes_away(net, m, &counts, &order[at..i], order[i]) => {
            Some((order[i], b, w))
        }
        _ => Some((first, binding, writes)),
    }
}

/// The time of the firing of the binding `b` (NET-008): the latest timestamp it consumes, or the start time of the
/// instance if it consumes none.
fn firing_time(m: &Marking, b: &Binding) -> Timestamp {
    let tokens = m.token_slice();
    b.consumed
        .iter()
        .flatten()
        .filter_map(|id| {
            tokens
                .binary_search_by_key(id, |k| k.id)
                .ok()
                .map(|i| tokens[i].time)
        })
        .max()
        .unwrap_or_else(|| m.start_time())
}

/// Whether transitions `t` and `u` compete: some place holds too few tokens for both (CONC-011). `counts` are the
/// tokens per place.
fn competes(net: &Net, counts: &[usize], t: usize, u: usize) -> bool {
    let (pre_t, pre_u) = (&net.transitions()[t].pre, &net.transitions()[u].pre);
    (0..counts.len()).any(|p| pre_t[p] > 0 && pre_u[p] > 0 && counts[p] < pre_t[p] + pre_u[p])
}

/// Whether the firing of `winner` leaves none of the transitions `passed` over enabled that are enabled now: each of
/// them lacks tokens afterwards (the module documentation, races). `counts` are the tokens per place.
fn takes_away(net: &Net, m: &Marking, counts: &[usize], passed: &[usize], winner: usize) -> bool {
    let fired = &net.transitions()[winner];
    let after: Vec<usize> = (0..counts.len())
        .map(|p| {
            if fired.withdraw.contains(&p) {
                0
            } else {
                counts[p] - fired.pre[p] + fired.post[p]
            }
        })
        .collect();
    passed.iter().filter(|&&t| m.is_enabled(net, t)).all(|&t| {
        let pre = &net.transitions()[t].pre;
        (0..after.len()).any(|p| after[p] < pre[p])
    })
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
/// The choice is that of the module documentation (CONC-003, CONC-004); a transition whose guard does not hold is
/// passed over, and so is one whose guard or data function cannot be evaluated, which `Choice::failed` names. The
/// writes of the data function are checked by the store; writes that fail the check are refused there (DATA-002).
pub fn prepare(
    net: &Net,
    description: &Description,
    instance: &Instance,
    last: Option<usize>,
    refused: Option<&Refused>,
) -> Choice {
    let mut failed = Vec::new();
    let selected = select(
        net,
        &instance.marking,
        last,
        |t| refused.is_some_and(|r| r.contains(instance.version, t)),
        |t, _| match description.evaluate(t, &instance.data) {
            Ok(None) => Look::Disabled,
            Ok(Some(writes)) => Look::Ready(writes),
            Err(error) => Look::Failed(error),
        },
        &mut failed,
    );
    Choice {
        fire: selected.map(|(t, binding, writes)| FireArgs {
            version: instance.version,
            transition: t,
            binding,
            effects: description.effects(t).to_vec(),
            writes,
        }),
        failed,
    }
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
