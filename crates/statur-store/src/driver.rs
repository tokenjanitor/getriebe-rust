//! The synchronous driver: it runs a process instance by firing one enabled transition after another until none is
//! enabled, and checks the consistency of a stored instance.
//!
//! The driver fires through the store, one firing per call of `Store::fire`, so firings of one instance are a
//! sequence (CONC-001). Its choice is deterministic: the lowest enabled transition with the lowest binding
//! (CONC-004, deterministic part). Fairness among transitions that stay enabled is not provided yet.

use crate::store::{Commit, Instance, InstanceId, Store, StoreError, Version};
use statur_core::net::{Binding, Marking, Net};

/// The lowest enabled transition of `net` in `m`, with the binding of the lowest token ids.
pub fn choose(net: &Net, m: &Marking) -> Option<(usize, Binding)> {
    (0..net.transition_count()).find_map(|t| m.lowest_binding(net, t).map(|b| (t, b)))
}

/// Loads instance `id`, chooses a transition and fires it. `None` if no transition is enabled.
pub fn fire_next<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    id: InstanceId,
) -> Result<Option<Commit>, StoreError> {
    let instance = store.load(net, id)?;
    match choose(net, &instance.marking) {
        None => Ok(None),
        Some((t, b)) => store.fire(net, id, instance.version, t, b).map(Some),
    }
}

/// Runs instance `id` until no transition is enabled; calls `on_commit` after every committed firing. Returns the
/// final version.
pub fn run<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    id: InstanceId,
    mut on_commit: impl FnMut(&Commit),
) -> Result<Version, StoreError> {
    loop {
        match fire_next(store, net, id)? {
            Some(commit) => on_commit(&commit),
            None => return Ok(store.load(net, id)?.version),
        }
    }
}

/// Checks the stored instance `id` and returns it: the journal has one entry per version, and its replay from the
/// initial counts yields the stored marking (FIRE-004).
pub fn check<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    id: InstanceId,
) -> Result<Instance, StoreError> {
    let instance = store.load(net, id)?;
    let journal = store.journal(id)?;
    if journal.len() as u64 != instance.version {
        return Err(StoreError::Corrupt(format!(
            "instance {id} has version {} but {} journal entries",
            instance.version,
            journal.len()
        )));
    }
    match Marking::replay(
        net,
        &instance.counts,
        instance.marking.start_time(),
        &journal,
    ) {
        Ok(m) if m == instance.marking => Ok(instance),
        Ok(_) => Err(StoreError::Corrupt(format!(
            "replay of the journal of instance {id} differs from its marking"
        ))),
        Err(e) => Err(StoreError::Corrupt(format!(
            "the journal of instance {id} does not replay: {e:?}"
        ))),
    }
}

/// Recovery at start: checks every instance, then runs every instance to its end. All instances must belong to
/// `net`. Returns the instance ids.
pub fn recover<S: Store + ?Sized>(
    store: &mut S,
    net: &Net,
    mut on_commit: impl FnMut(InstanceId, &Commit),
) -> Result<Vec<InstanceId>, StoreError> {
    let ids = store.instances()?;
    for &id in &ids {
        check(store, net, id)?;
    }
    for &id in &ids {
        run(store, net, id, |c| on_commit(id, c))?;
    }
    Ok(ids)
}
