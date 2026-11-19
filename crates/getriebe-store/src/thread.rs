//! The store thread (ADR 0006): it owns the only writing connection, takes every write from a bounded queue, and
//! replies to a write only after the transaction that contains it has committed (STORE-004). The writes are those of
//! the store interface: a deployment, the creation of an instance, a firing, a lease, an answer (a result, a
//! failure or a timer token) and a message.
//!
//! With group commit, the thread takes the writes that wait in the queue when it starts a transaction, up to a
//! limit, and runs them in that one transaction, each under its own savepoint, so that one sync commits them all.
//! This is equivalent to committing them one after another: each write sees the writes before it, a write that fails
//! changes nothing, and no reply leaves before the commit. Group commit can be switched off; then every write is a
//! transaction of its own.
//!
//! A commit or sync error stops the thread (STORE-005): it replies to nothing any more, not even with an error, so a
//! reply always means that the write is durable. The writes it had taken stay without a reply, the queue closes, and
//! only a restart, with recovery, may continue. Only the thread knows the outcome of a commit, and every reply comes
//! from it: this is the assumption of the protocol model (`models/quint/README.md`).
//!
//! The thread uses threads and channels of the standard library (ADR 0007). Reads do not go through it: a
//! [`Reader`](crate::Reader) is a reading connection for scans and tools.

use crate::data::Data;
use crate::deploy::{Bundle, Deployment, ProcessId};
use crate::model::ModelStore;
use crate::store::{
    Accepted, Answer, Attempt, Commit, FireArgs, InstanceId, Message, OutboxEntry, OutboxId, Store,
    StoreError,
};
use getriebe_core::net::Timestamp;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::thread::{self, JoinHandle};

/// A write of the store interface, as a value that can travel to the store thread. A bundle is shared, so that a
/// write does not copy it.
#[derive(Clone, Debug)]
pub enum Write {
    /// `Store::deploy`.
    Deploy { bundle: Arc<Bundle> },
    /// `Store::create`.
    Create {
        process: ProcessId,
        start: Timestamp,
        data: Data,
    },
    /// `Store::fire`.
    Fire { id: InstanceId, fire: FireArgs },
    /// `Store::lease`.
    Lease {
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    },
    /// `Store::answer`.
    Answer { entry: OutboxId, answer: Answer },
    /// `Store::message`.
    Message { id: InstanceId, message: Message },
}

/// The reply to an accepted write, of the kind of the write.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Deployed(Deployment),
    Created(InstanceId),
    Fired(Commit),
    Leased(OutboxEntry),
    Accepted(Accepted),
}

/// Runs `write` on `store` as the call of the store interface it stands for.
pub fn apply<S: Store + ?Sized>(store: &mut S, write: &Write) -> Result<Reply, StoreError> {
    match write {
        Write::Deploy { bundle } => store.deploy(bundle).map(Reply::Deployed),
        Write::Create {
            process,
            start,
            data,
        } => store.create(*process, *start, data).map(Reply::Created),
        Write::Fire { id, fire } => store.fire(*id, fire).map(Reply::Fired),
        Write::Lease {
            entry,
            attempt,
            now,
        } => store.lease(*entry, *attempt, *now).map(Reply::Leased),
        Write::Answer { entry, answer } => {
            store.answer(*entry, answer.clone()).map(Reply::Accepted)
        }
        Write::Message { id, message } => store.message(*id, message).map(Reply::Accepted),
    }
}

/// A store that can commit several writes together.
pub trait GroupStore: Store {
    /// Runs `writes` in order in one transaction, each under its own savepoint, and commits them together (group
    /// commit). Each write sees the writes before it; a write that fails changes nothing and has the error it would
    /// have had alone. Returns the result of every write, in order, once the commit has returned, so that the results
    /// equal those of the writes run one after another with `apply`.
    ///
    /// Fails with `CommitFailed` if the commit or its sync failed, and the outcome of the whole group is unknown, and
    /// with `Stopped` after such an error; the store has then stopped (STORE-005).
    fn write_group(
        &mut self,
        writes: &[Write],
    ) -> Result<Vec<Result<Reply, StoreError>>, StoreError>;
}

impl GroupStore for ModelStore {
    /// Every write of the model store is atomic already, and nothing is ever lost.
    fn write_group(
        &mut self,
        writes: &[Write],
    ) -> Result<Vec<Result<Reply, StoreError>>, StoreError> {
        Ok(writes.iter().map(|w| apply(self, w)).collect())
    }
}

/// The configuration of a store thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// How many writes the queue holds; a sender waits while it is full. 0 makes every sender wait until the thread
    /// takes its write.
    pub queue: usize,
    /// Whether the thread commits several writes together.
    pub group_commit: bool,
    /// The most writes in one group; 0 counts as 1.
    pub max_group: usize,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            queue: 1024,
            group_commit: true,
            max_group: 64,
        }
    }
}

/// What the thread did: the transactions it ran, the writes in them, and the largest group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Groups committed (without group commit, writes). A group whose transaction SQLite abandoned runs its writes
    /// in transactions of their own, but counts once.
    pub commits: u64,
    /// Writes in the committed transactions, accepted or refused.
    pub writes: u64,
    /// The most writes in one committed transaction.
    pub largest: usize,
}

/// How a store thread ended: its store, the commit error that stopped it, if any, and what it did before.
pub struct Ended<S> {
    pub store: S,
    pub error: Option<StoreError>,
    pub stats: Stats,
}

/// The function that receives the reply to a write. The store thread calls it after the commit, at most once; it
/// must not block for long, since the thread waits for it, and it must not send to the store thread, which would wait
/// for itself.
pub type Respond = Box<dyn FnOnce(Result<Reply, StoreError>) + Send>;

enum Job {
    Write(Write, Respond),
    Stop,
}

/// The store thread queue accepts no more writes: the thread stopped after a commit error or was shut down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Closed;

impl fmt::Display for Closed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the store thread accepts no more writes")
    }
}

impl std::error::Error for Closed {}

/// A store thread. Writes go to it through handles ([`StoreHandle`]); [`StoreThread::join`] shuts it down.
pub struct StoreThread<S> {
    handle: StoreHandle,
    thread: JoinHandle<Ended<S>>,
}

impl<S: GroupStore + Send + 'static> StoreThread<S> {
    /// Starts a store thread that owns `store`.
    pub fn spawn(store: S, config: Config) -> Result<StoreThread<S>, StoreError> {
        let (sender, queue) = mpsc::sync_channel(config.queue);
        let failed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&failed);
        let thread = thread::Builder::new()
            .name("getriebe-store".to_string())
            .spawn(move || run(store, config, queue, &flag))?;
        Ok(StoreThread {
            handle: StoreHandle {
                queue: sender,
                failed,
            },
            thread,
        })
    }
}

impl<S> StoreThread<S> {
    /// A handle for sending writes.
    pub fn handle(&self) -> StoreHandle {
        self.handle.clone()
    }

    /// Shuts the thread down: it runs and answers the writes queued before, then ends, or it has ended after a
    /// commit error already. Writes sent after the shutdown get no reply. Returns the store and how the thread ended.
    pub fn join(self) -> Ended<S> {
        // Fails if the thread has ended already, and then nothing is left to stop.
        let _ = self.handle.queue.send(Job::Stop);
        drop(self.handle);
        match self.thread.join() {
            Ok(ended) => ended,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}

/// A handle of a store thread; it can be cloned and sent to other threads.
#[derive(Clone)]
pub struct StoreHandle {
    queue: SyncSender<Job>,
    failed: Arc<AtomicBool>,
}

impl StoreHandle {
    /// Queues `write`; waits while the queue is full. `respond` receives the reply after the commit, unless the thread
    /// stops first; then it is dropped without a call.
    pub fn send(
        &self,
        write: Write,
        respond: impl FnOnce(Result<Reply, StoreError>) + Send + 'static,
    ) -> Result<(), Closed> {
        self.queue
            .send(Job::Write(write, Box::new(respond)))
            .map_err(|_| Closed)
    }

    /// Sends `write` and waits for its reply. Fails with `Stopped` if the thread stops or ends before it replies.
    pub fn call(&self, write: Write) -> Result<Reply, StoreError> {
        let (reply, wait) = mpsc::sync_channel(1);
        self.send(write, move |r| {
            // The caller may have stopped waiting; the reply then goes nowhere.
            let _ = reply.send(r);
        })
        .map_err(|_| StoreError::Stopped)?;
        wait.recv().unwrap_or(Err(StoreError::Stopped))
    }

    /// Whether the thread has stopped after a commit or sync error (STORE-005), or because it panicked.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }
}

/// The loop of the store thread.
fn run<S: GroupStore>(
    mut store: S,
    config: Config,
    queue: Receiver<Job>,
    failed: &AtomicBool,
) -> Ended<S> {
    // A panic of the store or of a respond function ends the thread without replies, like a commit error. The writes
    // and the replies catch it to set the flag before the replies waiting in the group are dropped (a caller that gets
    // `Stopped` then sees `failed`); the guard sets it for any other panic, before the queue is dropped. What a
    // panicking respond function holds itself is dropped while it unwinds, before the flag is set.
    struct OnPanic<'a>(&'a AtomicBool);
    impl Drop for OnPanic<'_> {
        fn drop(&mut self) {
            if thread::panicking() {
                self.0.store(true, Ordering::SeqCst);
            }
        }
    }
    let _guard = OnPanic(failed);
    let max = if config.group_commit {
        config.max_group.max(1)
    } else {
        1
    };
    let mut stats = Stats::default();
    let mut open = true;
    while open {
        let Ok(Job::Write(first, respond)) = queue.recv() else {
            break;
        };
        let mut writes = vec![first];
        let mut responds = vec![respond];
        while writes.len() < max {
            match queue.try_recv() {
                Ok(Job::Write(w, r)) => {
                    writes.push(w);
                    responds.push(r);
                }
                Err(TryRecvError::Empty) => break,
                Ok(Job::Stop) | Err(TryRecvError::Disconnected) => {
                    open = false;
                    break;
                }
            }
        }
        let write = || {
            let results = if config.group_commit {
                store.write_group(&writes)
            } else {
                match apply(&mut store, &writes[0]) {
                    Err(e @ (StoreError::CommitFailed(_) | StoreError::Stopped)) => Err(e),
                    r => Ok(vec![r]),
                }
            };
            if let Ok(results) = &results {
                debug_assert_eq!(results.len(), writes.len());
            }
            results
        };
        let results = match panic::catch_unwind(AssertUnwindSafe(write)) {
            Ok(results) => results,
            // The flag is set before the waiting replies are dropped, so a caller that sees `Stopped` sees it.
            Err(panic) => {
                failed.store(true, Ordering::SeqCst);
                drop(responds);
                panic::resume_unwind(panic);
            }
        };
        match results {
            Ok(results) => {
                stats.commits += 1;
                stats.writes += writes.len() as u64;
                stats.largest = stats.largest.max(writes.len());
                // STORE-004: the commit has returned; only now do the replies leave.
                let mut replies = responds.into_iter().zip(results);
                while let Some((respond, result)) = replies.next() {
                    if let Err(panic) = panic::catch_unwind(AssertUnwindSafe(|| respond(result))) {
                        failed.store(true, Ordering::SeqCst);
                        drop(replies);
                        panic::resume_unwind(panic);
                    }
                }
            }
            Err(error) => {
                // STORE-005: no reply for this group or any later write. The queue closes when `queue` is dropped.
                failed.store(true, Ordering::SeqCst);
                drop(responds);
                return Ended {
                    store,
                    error: Some(error),
                    stats,
                };
            }
        }
    }
    Ended {
        store,
        error: None,
        stats,
    }
}
