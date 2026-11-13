//! The model store: process instances in memory, the oracle of the differential and crash tests.
//!
//! It shares nothing with the SQLite store but the net core and the store interface: no SQL, no encoding, no
//! transactions. A call either changes one entry of a map or nothing, which makes atomicity and the version check
//! evident.
//!
//! Both stores fire through the proven net core (`Marking::fire`), so the differential tests check what the stores
//! add: persistence, encoding, the version check and atomicity, not the firing rule itself.

use crate::store::{Commit, Instance, InstanceId, MAX_STORED, Store, StoreError, Version};
use statur_core::net::{Binding, Id, JournalEntry, Marking, Net, Timestamp, Token};
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub struct ModelStore {
    instances: BTreeMap<InstanceId, Entry>,
}

#[derive(Debug)]
struct Entry {
    version: Version,
    counts: Vec<usize>,
    tokens: Vec<Token>,
    start: Timestamp,
    next: Id,
    journal: Vec<JournalEntry>,
}

impl ModelStore {
    pub fn new() -> ModelStore {
        ModelStore::default()
    }

    fn entry(&self, id: InstanceId) -> Result<&Entry, StoreError> {
        self.instances.get(&id).ok_or(StoreError::NoInstance(id))
    }
}

impl Entry {
    fn marking(&self, net: &Net) -> Result<Marking, StoreError> {
        if self.counts.len() != net.places() {
            return Err(StoreError::WrongNet);
        }
        Marking::from_parts(net, self.tokens.clone(), self.start, self.next)
            .map_err(|_| StoreError::Corrupt("malformed marking".to_string()))
    }
}

/// Checks that `v` (an id bound, a version or a timestamp) fits the range of the embedded store, so that both stores
/// accept the same inputs.
fn check_storable(v: u64) -> Result<(), StoreError> {
    if v > MAX_STORED {
        Err(StoreError::OutOfRange)
    } else {
        Ok(())
    }
}

impl Store for ModelStore {
    fn create(
        &mut self,
        net: &Net,
        counts: &[usize],
        start: Timestamp,
    ) -> Result<InstanceId, StoreError> {
        let marking = Marking::initial(net, counts, start)?;
        check_storable(marking.next_id())?;
        check_storable(start)?;
        let id = self.instances.keys().next_back().map_or(1, |last| last + 1);
        self.instances.insert(
            id,
            Entry {
                version: 0,
                counts: counts.to_vec(),
                tokens: marking.token_slice().to_vec(),
                start,
                next: marking.next_id(),
                journal: Vec::new(),
            },
        );
        Ok(id)
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        Ok(self.instances.keys().copied().collect())
    }

    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        let e = self.entry(id)?;
        Ok(Instance {
            id,
            version: e.version,
            counts: e.counts.clone(),
            marking: e.marking(net)?,
        })
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<JournalEntry>, StoreError> {
        Ok(self.entry(id)?.journal.clone())
    }

    fn fire(
        &mut self,
        net: &Net,
        id: InstanceId,
        version: Version,
        t: usize,
        binding: Binding,
    ) -> Result<Commit, StoreError> {
        let e = self.entry(id)?;
        if e.version != version {
            return Err(StoreError::Stale {
                expected: version,
                actual: e.version,
            });
        }
        let mut marking = e.marking(net)?;
        let firing = marking.fire(net, t, binding)?;
        check_storable(marking.next_id())?;
        let new_version = version.checked_add(1).ok_or(StoreError::OutOfRange)?;
        check_storable(new_version)?;
        let e = self
            .instances
            .get_mut(&id)
            .ok_or(StoreError::NoInstance(id))?;
        e.version = new_version;
        e.tokens = marking.token_slice().to_vec();
        e.next = marking.next_id();
        e.journal.push(firing.entry.clone());
        Ok(Commit {
            version: new_version,
            firing,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use statur_core::example;

    // The model store applies the range limit of the SQLite store: no id above `MAX_STORED`.
    #[test]
    fn ids_above_the_stored_range_are_rejected() {
        let net = example::net();
        let mut store = ModelStore::new();
        let id = store.create(&net, &example::initial_counts(), 0).unwrap();
        let e = store.instances.get_mut(&id).unwrap();
        e.tokens = vec![Token {
            id: MAX_STORED - 1,
            place: example::START,
            time: 0,
        }];
        e.next = MAX_STORED;
        let m = store.load(&net, id).unwrap().marking;
        let b = m.lowest_binding(&net, 0).unwrap();
        assert!(matches!(
            store.fire(&net, id, 0, 0, b),
            Err(StoreError::OutOfRange)
        ));
        assert_eq!(store.load(&net, id).unwrap().version, 0);
    }
}
