//! Fault injection at the store interface (ADR 0006): a wrapper around a store that fails one chosen commit (of a
//! write or of a group of writes) with a commit or sync error, with either outcome, and then stops like the embedded
//! store after such an error (STORE-005).
//!
//! A commit or sync error leaves the outcome of the write unknown: the transaction may have reached the disk or not.
//! The wrapper produces both cases on purpose, so that tests of the layers above can check that they stop replying,
//! and that recovery after a restart is correct either way.

use crate::data::DataSchema;
use crate::store::{
    Accepted, Answer, Attempt, Commit, FireArgs, Instance, InstanceId, OutboxEntry, OutboxId,
    Record, Store, StoreError,
};
use crate::thread::{GroupStore, Reply, Write};
use rusqlite::ffi;
use statur_core::net::{Net, Timestamp};

/// What the failed write reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The commit failed (`SQLITE_IOERR`).
    Commit,
    /// The sync of the commit failed (`SQLITE_IOERR_FSYNC`).
    Sync,
}

/// What the failed commit did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Durability {
    /// The write or group was passed on to the inner store: what the inner store accepted is there and will be found
    /// after a restart.
    Durable,
    /// The write or group did not take effect: the inner store never saw it.
    Lost,
}

/// A fault: how the write fails, and what became of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub kind: Kind,
    pub durability: Durability,
}

/// A store that passes every call to `inner` until an armed fault comes due. A commit is a write (`create`, `fire`,
/// `lease` or `answer`) or a group of writes (`write_group`). The commit the fault is armed for fails with
/// `StoreError::CommitFailed`, after it was passed on (`Durable`) or without it (`Lost`); from then on every call
/// fails with `StoreError::Stopped`. Reads never fail by injection.
///
/// To produce a durable outcome that changed something, arm the fault only for a write the inner store will accept;
/// a write the inner store refuses commits nothing, whatever the fault says.
#[derive(Debug)]
pub struct Faulty<S> {
    inner: S,
    /// The fault and the number of commits that pass before it.
    armed: Option<(usize, Fault)>,
    stopped: bool,
}

impl<S: Store> Faulty<S> {
    /// Wraps `inner`, with no fault armed.
    pub fn new(inner: S) -> Faulty<S> {
        Faulty {
            inner,
            armed: None,
            stopped: false,
        }
    }

    /// Arms `fault` for the next commit.
    pub fn fail_next(&mut self, fault: Fault) {
        self.fail_after(0, fault);
    }

    /// Arms `fault` for the commit after the next `commits` commits, which pass.
    pub fn fail_after(&mut self, commits: usize, fault: Fault) {
        self.armed = Some((commits, fault));
    }

    /// Whether the fault has happened.
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    /// The inner store, for example to hand out a reader of it.
    pub fn inner(&self) -> &S {
        &self.inner
    }

    /// The inner store, for example to drop it and open the database again, as a restart would.
    pub fn into_inner(self) -> S {
        self.inner
    }

    fn running(&self) -> Result<(), StoreError> {
        if self.stopped {
            Err(StoreError::Stopped)
        } else {
            Ok(())
        }
    }

    /// Runs the commit `call` on the inner store, or fails it as the fault says.
    fn write<T>(
        &mut self,
        call: impl FnOnce(&mut S) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.running()?;
        match self.armed.take() {
            Some((0, fault)) => {
                if fault.durability == Durability::Durable {
                    // The reply is lost with the error.
                    let _ = call(&mut self.inner);
                }
                self.stopped = true;
                Err(StoreError::CommitFailed(injected(fault.kind)))
            }
            Some((n, fault)) => {
                self.armed = Some((n - 1, fault));
                call(&mut self.inner)
            }
            None => call(&mut self.inner),
        }
    }
}

/// The SQLite error that a real failure of this kind reports.
fn injected(kind: Kind) -> rusqlite::Error {
    let code = match kind {
        Kind::Commit => ffi::SQLITE_IOERR,
        Kind::Sync => ffi::SQLITE_IOERR_FSYNC,
    };
    rusqlite::Error::SqliteFailure(ffi::Error::new(code), Some("injected fault".to_string()))
}

impl<S: Store> Store for Faulty<S> {
    fn create(
        &mut self,
        net: &Net,
        counts: &[usize],
        start: Timestamp,
    ) -> Result<InstanceId, StoreError> {
        self.write(|s| s.create(net, counts, start))
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        self.running()?;
        self.inner.instances()
    }

    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        self.running()?;
        self.inner.load(net, id)
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        self.running()?;
        self.inner.journal(id)
    }

    fn fire(
        &mut self,
        net: &Net,
        schema: &DataSchema,
        id: InstanceId,
        fire: &FireArgs,
    ) -> Result<Commit, StoreError> {
        self.write(|s| s.fire(net, schema, id, fire))
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        self.write(|s| s.lease(entry, attempt, now))
    }

    fn answer(
        &mut self,
        net: &Net,
        schema: &DataSchema,
        entry: OutboxId,
        answer: Answer,
    ) -> Result<Accepted, StoreError> {
        self.write(|s| s.answer(net, schema, entry, answer))
    }

    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        self.running()?;
        self.inner.outbox(id)
    }

    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        self.running()?;
        self.inner.open_entries()
    }
}

impl<S: GroupStore> GroupStore for Faulty<S> {
    fn write_group(
        &mut self,
        writes: &[Write],
    ) -> Result<Vec<Result<Reply, StoreError>>, StoreError> {
        self.write(|s| s.write_group(writes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModelStore;
    use statur_core::example;

    // STORE-005: the armed write fails with a commit error of the chosen kind, takes effect only when durable, and
    // every later call fails with `Stopped`.
    #[test]
    fn the_armed_write_fails_and_the_store_stops() {
        let net = example::net();
        for (kind, code) in [
            (Kind::Commit, ffi::SQLITE_IOERR),
            (Kind::Sync, ffi::SQLITE_IOERR_FSYNC),
        ] {
            for durability in [Durability::Durable, Durability::Lost] {
                let mut store = Faulty::new(ModelStore::new());
                store.create(&net, &example::initial_counts(), 0).unwrap();
                store.fail_next(Fault { kind, durability });
                assert_eq!(store.instances().unwrap(), vec![1]);
                assert!(!store.stopped());
                match store.create(&net, &example::initial_counts(), 0) {
                    Err(StoreError::CommitFailed(rusqlite::Error::SqliteFailure(e, _))) => {
                        assert_eq!(e.extended_code, code)
                    }
                    other => panic!("expected an injected commit error, got {other:?}"),
                }
                assert!(store.stopped());
                assert!(matches!(store.instances(), Err(StoreError::Stopped)));
                assert!(matches!(store.load(&net, 1), Err(StoreError::Stopped)));
                assert!(matches!(store.open_entries(), Err(StoreError::Stopped)));
                assert!(matches!(
                    store.create(&net, &example::initial_counts(), 0),
                    Err(StoreError::Stopped)
                ));
                let expected = match durability {
                    Durability::Durable => vec![1, 2],
                    Durability::Lost => vec![1],
                };
                assert_eq!(store.into_inner().instances().unwrap(), expected);
            }
        }
    }

    // STORE-005: a fault armed after two commits lets them pass and fails the third, here a group of writes, which
    // takes effect only when durable.
    #[test]
    fn a_fault_after_some_commits_fails_the_group_that_comes_due() {
        let net = std::sync::Arc::new(example::net());
        let create = Write::Create {
            net: std::sync::Arc::clone(&net),
            counts: example::initial_counts(),
            start: 0,
        };
        for durability in [Durability::Durable, Durability::Lost] {
            let mut store = Faulty::new(ModelStore::new());
            store.fail_after(
                2,
                Fault {
                    kind: Kind::Sync,
                    durability,
                },
            );
            store.create(&net, &example::initial_counts(), 0).unwrap();
            assert_eq!(
                store
                    .write_group(std::slice::from_ref(&create))
                    .unwrap()
                    .len(),
                1
            );
            assert!(!store.stopped());
            assert!(matches!(
                store.write_group(&[create.clone(), create.clone()]),
                Err(StoreError::CommitFailed(_))
            ));
            assert!(matches!(
                store.write_group(std::slice::from_ref(&create)),
                Err(StoreError::Stopped)
            ));
            let expected = match durability {
                Durability::Durable => vec![1, 2, 3, 4],
                Durability::Lost => vec![1, 2],
            };
            assert_eq!(store.into_inner().instances().unwrap(), expected);
        }
    }

    // Without an armed fault the wrapper only passes calls on.
    #[test]
    fn without_a_fault_every_call_passes() {
        let net = example::net();
        let mut store = Faulty::new(ModelStore::new());
        for _ in 0..3 {
            store.create(&net, &example::initial_counts(), 0).unwrap();
        }
        assert!(!store.stopped());
        assert_eq!(store.instances().unwrap(), vec![1, 2, 3]);
    }
}
