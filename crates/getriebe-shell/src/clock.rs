//! The injected clock (TIME-001): the only source of time in the shell.
//!
//! The engine takes a clock when it starts. It reads it for the timer service, for the start of an instance (TIME-003),
//! and for the effect worker: to write leases, to check the margin of a lease before an attempt is handed out
//! (CONC-010), to see when a lease has expired, and for the time of result and failure tokens (TIME-003). The state
//! machine, the firing workers and the net core never see it: none of them holds a [`Clock`] or takes one as an
//! argument, and the net core cannot name the trait at all, because it does not depend on the shell. The time a firing
//! works with comes from the timestamps of the tokens it consumes (NET-008).
//!
//! Times are milliseconds. [`SystemClock`] counts them from the Unix epoch; [`TestClock`] is set by hand, so that a
//! test decides when a deadline is reached.

use getriebe_core::net::Timestamp;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A source of the current time, in milliseconds. It may be read from several threads at once.
pub trait Clock: Send + Sync {
    /// The current time. It need not be monotonic: the system clock may be set back, and the shell does not rely on
    /// it, only on the comparison of the time with stored deadlines.
    fn now(&self) -> Timestamp;
}

/// The clock of the operating system: milliseconds since the Unix epoch, 0 for a time before it.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| {
            Timestamp::try_from(d.as_millis()).unwrap_or(Timestamp::MAX)
        })
    }
}

/// A clock that moves only when it is told to. Clones share the same time, so a test keeps one clone and hands
/// another to the engine.
#[derive(Clone, Debug, Default)]
pub struct TestClock(Arc<AtomicU64>);

impl TestClock {
    /// A clock that shows `now`.
    pub fn new(now: Timestamp) -> TestClock {
        TestClock(Arc::new(AtomicU64::new(now)))
    }

    /// Sets the time to `now`, also backwards.
    pub fn set(&self, now: Timestamp) {
        self.0.store(now, Ordering::SeqCst);
    }

    /// Moves the time forward by `by`, saturating at the largest timestamp.
    pub fn advance(&self, by: Timestamp) {
        let _ = self.0.try_update(Ordering::SeqCst, Ordering::SeqCst, |t| {
            Some(t.saturating_add(by))
        });
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        self.0.load(Ordering::SeqCst)
    }
}
