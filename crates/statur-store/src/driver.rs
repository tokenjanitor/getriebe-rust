//! The synchronous driver: it runs a process instance by firing one enabled transition after another until none is
//! enabled, and checks the consistency of a stored instance.
//!
//! The driver fires through the store, one firing per call of `Store::fire`, so firings of one instance are a
//! sequence (CONC-001). Its choice is deterministic: the lowest enabled transition with the lowest binding
//! (CONC-004, deterministic part). Fairness among transitions that stay enabled is not provided yet. The driver
//! creates outbox entries but carries out no effects and no timers; that is the work of the shell.

use crate::store::{
    Commit, EffectSpec, EntryKind, EntryState, FireArgs, Instance, InstanceId, OutboxId, Outcome,
    Record, Store, StoreError, Version,
};
use statur_core::net::{Binding, Id, Marking, Net, Output};
use std::collections::BTreeMap;

/// The effect specs of a net, per transition: `effects[t]` holds one spec per effect request of transition `t`, in
/// request order. Transitions beyond the end of the slice have no effect requests.
pub type Effects = [Vec<EffectSpec>];

/// The effect specs of transition `t`.
pub fn specs(effects: &Effects, t: usize) -> &[EffectSpec] {
    effects.get(t).map_or(&[], |s| s.as_slice())
}

/// The lowest enabled transition of `net` in `m`, with the binding of the lowest token ids.
pub fn choose(net: &Net, m: &Marking) -> Option<(usize, Binding)> {
    (0..net.transition_count()).find_map(|t| m.lowest_binding(net, t).map(|b| (t, b)))
}

/// Loads instance `id`, chooses a transition and fires it. `None` if no transition is enabled.
pub fn fire_next<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    effects: &Effects,
    id: InstanceId,
) -> Result<Option<Commit>, StoreError> {
    let instance = store.load(net, id)?;
    match choose(net, &instance.marking) {
        None => Ok(None),
        Some((transition, binding)) => {
            let fire = FireArgs {
                version: instance.version,
                transition,
                binding,
                effects: specs(effects, transition).to_vec(),
            };
            store.fire(net, id, &fire).map(Some)
        }
    }
}

/// Runs instance `id` until no transition is enabled; calls `on_commit` after every committed firing. Returns the
/// final version.
pub fn run<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    effects: &Effects,
    id: InstanceId,
    mut on_commit: impl FnMut(&Commit),
) -> Result<Version, StoreError> {
    loop {
        match fire_next(store, net, effects, id)? {
            Some(commit) => on_commit(&commit),
            None => return Ok(store.load(net, id)?.version),
        }
    }
}

/// Checks the stored instance `id` and returns it:
///
/// - the journal has one record per version, and its replay from the initial counts, firing by firing and token by
///   token through the net core, yields the stored marking (FIRE-004);
/// - the outbox entries of the instance are exactly those that the firings of the journal requested, with the ids of
///   FIRE-009 and the places and deadlines of the outputs;
/// - every inbox record answers an entry created earlier, and every entry is answered at most once: exactly the closed
///   entries are answered (FIRE-007, STORE-010), each into the place that fits its outcome, a timer with its deadline
///   as the timestamp (TIME-002), a result after at least one attempt and a failure at the attempt limit (CONC-008);
/// - the live inbox tokens name the entries their records answered.
pub fn check<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    id: InstanceId,
) -> Result<Instance, StoreError> {
    let corrupt = |what: String| StoreError::Corrupt(format!("instance {id}: {what}"));
    let instance = store.load(net, id)?;
    let journal = store.journal(id)?;
    let outbox = store.outbox(id)?;
    if journal.len() as u64 != instance.version {
        return Err(corrupt(format!(
            "version {} but {} journal records",
            instance.version,
            journal.len()
        )));
    }
    let mut m = Marking::initial(net, &instance.counts, instance.marking.start_time())?;
    let mut requested: BTreeMap<OutboxId, Output> = BTreeMap::new();
    let mut answered: BTreeMap<OutboxId, (usize, u64)> = BTreeMap::new();
    let mut live: BTreeMap<Id, OutboxId> = BTreeMap::new();
    let stored: BTreeMap<OutboxId, _> = outbox.iter().map(|e| (e.id, e)).collect();
    for (i, record) in journal.iter().enumerate() {
        let position = i as u64 + 1;
        match record {
            Record::Fire {
                transition,
                binding,
            } => {
                let firing = m
                    .fire(net, *transition, binding.clone())
                    .map_err(|e| corrupt(format!("record {position} does not fire: {e:?}")))?;
                for k in binding.consumed.iter().flatten() {
                    live.remove(k);
                }
                for o in firing.outputs {
                    let index = match o {
                        Output::Effect { index, .. } | Output::Timer { index, .. } => index,
                    };
                    requested.insert(
                        OutboxId {
                            instance: id,
                            position,
                            index,
                        },
                        o,
                    );
                }
            }
            Record::Inbox {
                place,
                time,
                answers,
            } => {
                let write = m.write_inbox(net, *place, *time).map_err(|e| {
                    corrupt(format!("record {position} writes no inbox token: {e:?}"))
                })?;
                if !requested.contains_key(answers) {
                    return Err(corrupt(format!(
                        "record {position} answers {answers}, which no earlier firing requested"
                    )));
                }
                if answered.insert(*answers, (*place, *time)).is_some() {
                    return Err(corrupt(format!("entry {answers} is answered twice")));
                }
                live.insert(write.token.id, *answers);
            }
        }
    }
    if m != instance.marking {
        return Err(corrupt("the replay differs from the marking".to_string()));
    }
    // The proven replay of the net core agrees (FIRE-004).
    let entries: Vec<_> = journal.iter().map(Record::entry).collect();
    match Marking::replay(net, &instance.counts, m.start_time(), &entries) {
        Ok(replayed) if replayed == m => {}
        other => return Err(corrupt(format!("the journal does not replay: {other:?}"))),
    }
    if requested.keys().ne(stored.keys()) {
        return Err(corrupt(
            "the outbox entries differ from the requests of the journal".to_string(),
        ));
    }
    for (eid, output) in &requested {
        let entry = stored[eid];
        let fits = match (output, &entry.kind) {
            (
                Output::Effect {
                    result, failure, ..
                },
                EntryKind::Effect(e),
            ) if e.result_place == *result
                && e.failure_place == *failure
                && e.attempt <= e.attempt_limit =>
            {
                match (entry.state, answered.get(eid)) {
                    (EntryState::Open, None) => true,
                    (EntryState::Closed(Outcome::Result), Some(&(p, _))) => {
                        p == *result && e.attempt >= 1
                    }
                    (EntryState::Closed(Outcome::Failed), Some(&(p, _))) => {
                        p == *failure && e.attempt == e.attempt_limit
                    }
                    _ => false,
                }
            }
            (
                Output::Timer {
                    place, deadline, ..
                },
                EntryKind::Timer {
                    place: p,
                    deadline: d,
                },
            ) if p == place && d == deadline => match (entry.state, answered.get(eid)) {
                (EntryState::Open, None) => true,
                (EntryState::Closed(Outcome::Fired), Some(&(p, t))) => {
                    p == *place && t == *deadline
                }
                _ => false,
            },
            _ => return Err(corrupt(format!("entry {eid} differs from its request"))),
        };
        if !fits {
            return Err(corrupt(format!(
                "entry {eid} is {:?}, answered by {:?}",
                entry.state,
                answered.get(eid)
            )));
        }
    }
    if instance.answers != live.into_iter().collect::<Vec<_>>() {
        return Err(corrupt(
            "the inbox tokens name other entries than their records".to_string(),
        ));
    }
    Ok(instance)
}

/// Recovery at start: checks every instance, then runs every instance until nothing is enabled. All instances must
/// belong to `net`. Returns the instance ids.
pub fn recover<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    effects: &Effects,
    mut on_commit: impl FnMut(InstanceId, &Commit),
) -> Result<Vec<InstanceId>, StoreError> {
    let ids = store.instances()?;
    for &id in &ids {
        check(store, net, id)?;
    }
    for &id in &ids {
        run(store, net, effects, id, |c| on_commit(id, c))?;
    }
    Ok(ids)
}
