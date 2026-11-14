//! Fault injection at the store interface (ADR 0006): a wrapper around a store that fails one chosen write with a
//! commit or sync error, with either outcome, and then stops like the embedded store after such an error (STORE-005).
//!
//! A commit or sync error leaves the outcome of the write unknown: the transaction may have reached the disk or not.
//! The wrapper produces both cases on purpose, so that tests of the layers above can check that they stop replying,
//! and that recovery after a restart is correct either way.

use crate::data::DataSchema;
use crate::store::{
    Accepted, Answer, Attempt, Commit, FireArgs, Instance, InstanceId, OutboxEntry, OutboxId,
    Record, Store, StoreError,
};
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

/// What the failed write did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Durability {
    /// The write was passed on to the inner store: if the inner store accepted it, it is there and will be found
    /// after a restart.
    Durable,
    /// The write did not take effect: the inner store never saw it.
    Lost,
}

/// A fault: how the write fails, and what became of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub kind: Kind,
    pub durability: Durability,
}

/// A store that passes every call to `inner` until a fault is armed with `fail_next`. The next write (`create`,
/// `fire`, `lease` or `answer`) then fails with `StoreError::CommitFailed`, after it was passed on (`Durable`) or
/// without it (`Lost`); from then on every call fails with `StoreError::Stopped`. Reads never fail by injection.
///
/// To produce a durable outcome that changed something, arm the fault only for a write the inner store will accept;
/// a write the inner store refuses commits nothing, whatever the fault says.
#[derive(Debug)]
pub struct Faulty<S> {
    inner: S,
    armed: Option<Fault>,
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

    /// Arms `fault` for the next write.
    pub fn fail_next(&mut self, fault: Fault) {
        self.armed = Some(fault);
    }

    /// Whether the fault has happened.
    pub fn stopped(&self) -> bool {
        self.stopped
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

    /// Runs the write `call` on the inner store, or fails it as the fault says.
    fn write<T>(
        &mut self,
        call: impl FnOnce(&mut S) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.running()?;
        match self.armed.take() {
            Some(fault) => {
                if fault.durability == Durability::Durable {
                    // The reply is lost with the error.
                    let _ = call(&mut self.inner);
                }
                self.stopped = true;
                Err(StoreError::CommitFailed(injected(fault.kind)))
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
