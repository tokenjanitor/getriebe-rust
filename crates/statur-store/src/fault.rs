//! Fault injection at the store interface (ADR 0006): a wrapper around a store that fails one chosen write with a
//! commit or sync error, with either outcome, and then stops like the embedded store after such an error (STORE-005).
//!
//! A commit or sync error leaves the outcome of the write unknown: the transaction may have reached the disk or not.
//! The wrapper produces both cases on purpose, so that tests of the layers above can check that they stop replying,
//! and that recovery after a restart is correct either way.

use crate::store::{
    Accepted, Answer, Attempt, Commit, EffectSpec, Instance, InstanceId, OutboxEntry, OutboxId,
    Record, Store, StoreError, Version,
};
use rusqlite::ffi;
use statur_core::net::{Binding, Net, Timestamp};

/// What the failed write reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The commit failed (`SQLITE_IOERR`).
    Commit,
    /// The sync of the commit failed (`SQLITE_IOERR_FSYNC`).
    Sync,
}

/// What the failed write did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The write took effect: it is in the inner store, and will be found after a restart.
    Durable,
    /// The write did not take effect: the inner store never saw it.
    Lost,
}

/// A fault: which write fails (counted from 1, over `create`, `fire`, `lease` and `answer`), how, and with which
/// outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub write: u64,
    pub error: Error,
    pub outcome: Outcome,
}

/// A store that passes every call to `inner` until the write named by its fault. That write fails with
/// `StoreError::Commit`, after it was passed on (`Durable`) or without it (`Lost`); from then on every call fails with
/// `StoreError::Stopped`. Reads do not count as writes and never fail by injection.
#[derive(Debug)]
pub struct Faulty<S> {
    inner: S,
    fault: Option<Fault>,
    writes: u64,
    stopped: bool,
}

impl<S: Store> Faulty<S> {
    /// Wraps `inner`; `fault` names the write that fails, or `None` for no fault.
    pub fn new(inner: S, fault: Option<Fault>) -> Faulty<S> {
        Faulty {
            inner,
            fault,
            writes: 0,
            stopped: false,
        }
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
        self.writes += 1;
        match self.fault {
            Some(fault) if fault.write == self.writes => {
                if fault.outcome == Outcome::Durable {
                    // The write's own result is lost with the reply; a write the inner store refused committed
                    // nothing, which is one of the outcomes the caller must expect anyway.
                    let _ = call(&mut self.inner);
                }
                self.stopped = true;
                Err(StoreError::Commit(injected(fault.error)))
            }
            _ => call(&mut self.inner),
        }
    }
}

/// The SQLite error that a real failure of this kind reports.
fn injected(error: Error) -> rusqlite::Error {
    let code = match error {
        Error::Commit => ffi::SQLITE_IOERR,
        Error::Sync => ffi::SQLITE_IOERR_FSYNC,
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
        id: InstanceId,
        version: Version,
        t: usize,
        binding: Binding,
        effects: &[EffectSpec],
    ) -> Result<Commit, StoreError> {
        self.write(|s| s.fire(net, id, version, t, binding, effects))
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        expiry: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        self.write(|s| s.lease(entry, attempt, expiry))
    }

    fn answer(
        &mut self,
        net: &Net,
        entry: OutboxId,
        answer: Answer,
    ) -> Result<Accepted, StoreError> {
        self.write(|s| s.answer(net, entry, answer))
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

    fn faulty(write: u64, error: Error, outcome: Outcome) -> Faulty<ModelStore> {
        Faulty::new(
            ModelStore::new(),
            Some(Fault {
                write,
                error,
                outcome,
            }),
        )
    }

    // STORE-005: the chosen write fails with a commit error of the chosen kind, takes effect only for the durable
    // outcome, and every later call fails with `Stopped`.
    #[test]
    fn the_chosen_write_fails_and_the_store_stops() {
        let net = example::net();
        for (error, code) in [
            (Error::Commit, ffi::SQLITE_IOERR),
            (Error::Sync, ffi::SQLITE_IOERR_FSYNC),
        ] {
            for outcome in [Outcome::Durable, Outcome::Lost] {
                let mut store = faulty(2, error, outcome);
                store.create(&net, &example::initial_counts(), 0).unwrap();
                assert_eq!(store.instances().unwrap(), vec![1]);
                assert!(!store.stopped());
                match store.create(&net, &example::initial_counts(), 0) {
                    Err(StoreError::Commit(rusqlite::Error::SqliteFailure(e, _))) => {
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
                let expected = match outcome {
                    Outcome::Durable => vec![1, 2],
                    Outcome::Lost => vec![1],
                };
                assert_eq!(store.into_inner().instances().unwrap(), expected);
            }
        }
    }

    // Without a fault the wrapper only passes calls on.
    #[test]
    fn without_a_fault_every_call_passes() {
        let net = example::net();
        let mut store = Faulty::new(ModelStore::new(), None);
        for _ in 0..3 {
            store.create(&net, &example::initial_counts(), 0).unwrap();
        }
        assert!(!store.stopped());
        assert_eq!(store.instances().unwrap(), vec![1, 2, 3]);
    }
}
