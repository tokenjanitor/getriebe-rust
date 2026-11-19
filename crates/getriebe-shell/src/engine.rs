//! The driver of the state machine on threads of the standard library (ADR 0007): the engine.
//!
//! It runs one thread for the machine, which takes events from a channel and carries out the commands; the store
//! thread of the embedded store (ADR 0006), which owns the only writing connection; and a configured number of firing
//! workers, each with a reading connection, which read instances, prepare their firings and run the scans. The
//! machine works on at most as many instances at a time as there are workers, so at most that many reads, firings
//! and scans are under way; the channel of events is unbounded for that reason, and because the store thread, which
//! sends the replies into it, must never wait for the machine thread, which may be sending to the store thread.
//!
//! The engine serves every process version in the store at once (TRANS-002): each instance runs on the net and the
//! description of the version it was created from, which a firing worker takes from its reading connection when it
//! reads the instance ([`crate::read`]). So the scan at start and the periodic scan cover the instances of all versions,
//! and a version deployed while the engine runs ([`Engine::deploy`]) is served from its first instance on, without a
//! restart. Instances are started from a process name, which takes the latest version, or from a version
//! ([`Engine::create`]).
//!
//! The effect worker's writes (leases, results, failure tokens) go to the store thread like the firings, and their
//! replies come back as events. Attempts go to a pool of handler threads ([`crate::handler`]), whose reports and
//! returns come back as events too.
//!
//! A message from outside ([`Engine::message`]) goes to the store thread from the caller's thread, like a creation;
//! once it is accepted, its instance gets the hint (CONC-009).
//!
//! The engine reads the injected clock (TIME-001) for the start of an instance in [`Engine::create`], for the token of
//! a message in [`Engine::message`], and on the machine thread: for the timer service and for watched leases, only
//! while one of them waits for a time, right after every input and when the channel's wait ends; for every write of the
//! effect worker (a lease, a result or failure token, TIME-003); and when it takes the reply to a lease, for the margin
//! of CONC-010. The wait is bounded by the time left until the earliest wake-up, so a deadline or an expiry of the
//! system clock is met as it comes, and a test clock that is set before [`Engine::wait_idle`] is seen before the
//! machine counts as idle. The firing workers get no clock.
//!
//! A reply of the store thread comes through a function that the thread calls after the commit. If the thread stops
//! after a commit or sync error, it drops these functions without calling them; dropping one tells the machine that
//! the store thread has stopped (STORE-005), and the engine stops. The machine thread also watches
//! `StoreHandle::failed`, so it may stop before it has taken the replies of the last commits; their notices are then
//! missing. A later start, with its scan, recovers.

use crate::check::{CheckError, CheckedDeployment, ModelCheck, ProcessReport};
use crate::choice::Refused;
use crate::clock::Clock;
use crate::effects;
use crate::handler::{Handlers, Pool, Reply as HandlerReply};
use crate::machine::{self, Command, Event, Last, Machine, Notice};
use crate::outbox;
use crate::read::{self, Stuck};
use crate::timers;
use getriebe_core::net::Timestamp;
use getriebe_store::thread::{self as store_thread, Ended};
use getriebe_store::{
    Accepted, Answer, Bundle, Data, DataError, GroupStore, InstanceId, Message, OutboxEntry,
    OutboxId, ProcessId, Reader, Reply, StoreError, StoreHandle, StoreThread, Write, deploy,
};
use std::fmt;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// The configuration of an engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub machine: machine::Config,
    pub store: store_thread::Config,
    /// How often the instances are scanned for an enabled transition, as a safety net for lost hints (ADR 0004);
    /// `None` for never. It is a timeout of the machine thread's channel, not a time of the injected clock: no time
    /// enters the machine or the store from it.
    pub scan_interval: Option<Duration>,
}

impl Default for Config {
    /// The default configurations of the machine and the store thread, and a scan every ten seconds.
    fn default() -> Config {
        Config {
            machine: machine::Config::default(),
            store: store_thread::Config::default(),
            scan_interval: Some(Duration::from_secs(10)),
        }
    }
}

/// How often the machine thread looks whether the store thread has stopped while no event arrives.
const POLL: Duration = Duration::from_millis(50);

/// What reaches the machine thread.
enum Input {
    Event(Event),
    /// The reply to a lease of the effect worker; the machine thread adds the time of the clock (CONC-010).
    Leased {
        entry: OutboxId,
        result: Result<OutboxEntry, StoreError>,
    },
    /// Reply once the machine is idle, or with `Stopped` once it has stopped.
    WhenIdle(SyncSender<Result<(), StoreError>>),
    /// Several inputs from one reply of the store thread, taken in order before the machine thread looks whether it
    /// is idle: between the end of an effect's answer and the hint of its instance, the machine would look idle.
    Batch(Vec<Input>),
}

/// The work of a firing worker.
enum Job {
    Read {
        id: InstanceId,
        last: Last,
        refused: Option<Refused>,
    },
    Scan,
}

/// What became of a message from outside (STORE-012).
#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    /// The instance accepted it: the token in the message place of its name, with the time of the clock, and the
    /// version it produced.
    Accepted(Accepted),
    /// The instance accepted a message with the same id before; this one changes nothing. A sender that sends a
    /// message again after a lost reply learns that it got through, also once the instance has completed.
    AlreadyAccepted,
    /// The instance did not take it, for this reason; nothing changed.
    Rejected(Rejection),
}

impl Delivery {
    /// What became of a message from the answer of the store to `Store::message` (STORE-012): a duplicate id is
    /// `AlreadyAccepted`, a refusal for a reason of the message is `Rejected`, and any other failure of the store stays
    /// an error.
    pub fn of(answer: Result<Accepted, StoreError>) -> Result<Delivery, StoreError> {
        let rejected = |r| Ok(Delivery::Rejected(r));
        match answer {
            Ok(accepted) => Ok(Delivery::Accepted(accepted)),
            Err(StoreError::Duplicate(_)) => Ok(Delivery::AlreadyAccepted),
            Err(StoreError::NoInstance(_)) => rejected(Rejection::UnknownInstance),
            Err(StoreError::Completed(_)) => rejected(Rejection::Complete),
            Err(StoreError::NoMessagePlace(_)) => rejected(Rejection::NoMessagePlace),
            Err(StoreError::MessageWaiting(_)) => rejected(Rejection::Waiting),
            Err(StoreError::Data(e)) => rejected(Rejection::Data(e)),
            Err(e) => Err(e),
        }
    }
}

/// Why a message from outside was rejected (STORE-012, DATA-007).
#[derive(Debug, PartialEq, Eq)]
pub enum Rejection {
    /// There is no instance with this id.
    UnknownInstance,
    /// The instance is complete and accepts no message.
    Complete,
    /// The process of the instance has no message place for the name.
    NoMessagePlace,
    /// A message of this name waits in its place and has not been consumed yet: at most one waits (EXEC-006).
    Waiting,
    /// The values fail the check: a variable the name does not write, or a value of the wrong type, outside its domain
    /// or too large.
    Data(DataError),
}

/// The process version an instance starts from (TRANS-002).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// The latest version of the process with this name at the time of the start.
    Latest(String),
    /// This version.
    Version(ProcessId),
}

/// Why a start failed; nothing was created.
#[derive(Debug)]
pub enum StartError {
    /// No version of a process with this name is deployed.
    UnknownProcess(String),
    /// There is no process version with this id.
    UnknownVersion(ProcessId),
    /// The start data fail the check (DATA-007): a variable that is not declared, or a value of the wrong type,
    /// outside its domain or too large.
    Data(DataError),
    /// The store could not take the creation: it has stopped (STORE-005), it cannot issue the ids, or a number is out
    /// of its range.
    Store(StoreError),
}

impl From<StoreError> for StartError {
    fn from(e: StoreError) -> StartError {
        match e {
            StoreError::NoProcess(id) => StartError::UnknownVersion(id),
            StoreError::Data(e) => StartError::Data(e),
            e => StartError::Store(e),
        }
    }
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::UnknownProcess(name) => write!(f, "no process {name:?} is deployed"),
            StartError::UnknownVersion(id) => write!(f, "no process version {id}"),
            StartError::Data(e) => write!(f, "the start data fail the check: {e}"),
            StartError::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for StartError {}

/// Why a deployment did not return committed versions. A policy or input rejection stores nothing; after a store
/// commit error the outcome may be unknown (STORE-005).
#[derive(Debug)]
pub enum DeployError<R = (), E = std::convert::Infallible> {
    /// Every process was checked; at least one report rejects its model. Nothing was stored.
    Rejected(Vec<ProcessReport<R>>),
    /// The check failed, rather than finding a flaw of the model. Nothing was stored.
    Check { process: String, error: E },
    /// The lease of an effect is not longer than the margin of the shell (LANG-009, CONC-010): no attempt but the
    /// last could ever reach its handler. `lease` and `margin` are milliseconds; `transition` is the transition of the
    /// process whose effect spec has the lease.
    Lease {
        process: String,
        transition: usize,
        lease: u64,
        margin: u64,
    },
    /// The store rejected the bundle: the reason why it fails `Bundle::validate` (STORE-013).
    Bundle(String),
    /// The store could not take the deployment: it has stopped (STORE-005), or it failed.
    Store(StoreError),
}

/// A deployment result with the supplied checker's full report and error types.
pub type DeployResult<C> = Result<
    CheckedDeployment<<C as ModelCheck>::Report>,
    DeployError<<C as ModelCheck>::Report, <C as ModelCheck>::Error>,
>;

impl<R, E> From<StoreError> for DeployError<R, E> {
    fn from(e: StoreError) -> DeployError<R, E> {
        match e {
            StoreError::Bundle(reason) => DeployError::Bundle(reason),
            e => DeployError::Store(e),
        }
    }
}

impl<R, E: fmt::Display> fmt::Display for DeployError<R, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeployError::Rejected(_) => write!(f, "the model check rejected the bundle"),
            DeployError::Check { process, error } => {
                write!(f, "model check of {process:?} failed: {error}")
            }
            DeployError::Lease {
                process,
                transition,
                lease,
                margin,
            } => write!(
                f,
                "process {process:?}, transition {transition}: a lease of {lease} ms is not longer than its margin \
                 of {margin} ms"
            ),
            DeployError::Bundle(reason) => write!(f, "the bundle cannot be stored: {reason}"),
            DeployError::Store(e) => write!(f, "{e}"),
        }
    }
}

impl<R: fmt::Debug, E: std::error::Error + 'static> std::error::Error for DeployError<R, E> {}

/// The margin of a lease of `lease` milliseconds (CONC-010): the time, in whole milliseconds, that must be left of it
/// when an attempt would be handed out, `margin` percent of the lease (above 100 counts as 100), rounded up as the
/// effect worker compares. A lease that is not longer than its margin leaves no millisecond between its write and the
/// hand-out (LANG-009).
pub fn lease_margin(lease: u64, margin: u64) -> u64 {
    let share = u128::from(lease) * u128::from(margin.min(100));
    // At most `lease`, so it fits.
    share.div_ceil(100) as u64
}

/// Checks the leases of `bundle` against the margin of the shell (LANG-009): every lease must be longer than its
/// margin. Returns the first that is not.
pub fn check_leases(bundle: &Bundle, margin: u64) -> Result<(), DeployError> {
    check_leases_for(bundle, margin)
}

fn check_leases_for<R, E>(bundle: &Bundle, margin: u64) -> Result<(), DeployError<R, E>> {
    for process in &bundle.processes {
        for (transition, spec) in process.description.transitions.iter().enumerate() {
            for effect in &spec.effects {
                let lease = effect.lease_duration;
                let margin = lease_margin(lease, margin);
                if lease <= margin {
                    return Err(DeployError::Lease {
                        process: process.name.clone(),
                        transition,
                        lease,
                        margin,
                    });
                }
            }
        }
    }
    Ok(())
}

/// The receiver of the notices of an engine. It runs on the machine thread: it must not block for long, and it must
/// not call the engine and wait for it (`wait_idle`, `create`, `answer`, `message`), which would wait for itself.
pub type Observer = Box<dyn FnMut(Notice) + Send>;

/// What an embedding gives an engine besides its store and its clock.
pub struct Embedding {
    /// The handlers of the effects, by name.
    pub handlers: Handlers,
    /// The receiver of the notices (see [`Observer`]).
    pub observer: Observer,
}

/// A running engine.
pub struct Engine<S> {
    /// A reading connection for the start by name.
    reader: Mutex<Reader>,
    /// A reading connection for the query of the stuck instances, which reads every instance, so that it does not hold
    /// up the starts by name.
    queries: Mutex<Reader>,
    /// The margin of the effect worker, in percent (CONC-010), for the check of a deployment (LANG-009).
    margin: u64,
    clock: Arc<dyn Clock>,
    events: Sender<Input>,
    handle: StoreHandle,
    store: StoreThread<S>,
    machine: JoinHandle<()>,
    workers: Vec<JoinHandle<()>>,
}

impl<S: GroupStore + Send + 'static> Engine<S> {
    /// Starts an engine on `store` for every process version stored in it. `reader` is a reading connection to the
    /// same database; the firing workers get further ones from it. Before anything runs, the instances of all versions
    /// and the outbox are scanned through `reader` (CONC-009, FIRE-006), so every instance that may fire gets its hint,
    /// every open timer is taken up again, and every leased effect watched. `clock` is the only source of time
    /// (TIME-001). The effects go to the handlers of `embedding`, and every notice to its observer.
    pub fn start(
        store: S,
        mut reader: Reader,
        clock: Arc<dyn Clock>,
        config: Config,
        embedding: Embedding,
    ) -> Result<Engine<S>, StoreError> {
        let scan = read::scan(&mut reader, true)?;
        let own = reader.another()?;
        let queries = reader.another()?;
        // First of the threads: if a later start fails, dropping the pool ends them.
        let pool = Pool::start(embedding.handlers, config.machine.effects.handlers)?;
        let (machine, first) = Machine::start(config.machine, scan);
        let workers = config.machine.workers.max(1);
        let mut readers = vec![reader];
        while readers.len() < workers {
            readers.push(readers[0].another()?);
        }
        let store = StoreThread::spawn(store, config.store)?;
        let handle = store.handle();
        let (events, inputs) = mpsc::channel();
        // At most `workers` reads and one scan are under way, so a sender never waits.
        let (jobs, queue) = mpsc::sync_channel(workers + 1);
        let queue = Arc::new(Mutex::new(queue));
        let mut threads = Vec::new();
        for (n, reader) in readers.into_iter().enumerate() {
            let worker = Worker {
                reader,
                queue: Arc::clone(&queue),
                events: events.clone(),
            };
            threads.push(
                thread::Builder::new()
                    .name(format!("getriebe-firing-{n}"))
                    .spawn(move || worker.run())?,
            );
        }
        let driver = Driver {
            machine,
            handle: handle.clone(),
            jobs,
            events: events.clone(),
            observer: embedding.observer,
            waiting: Vec::new(),
            scan_interval: config.scan_interval,
            clock: Arc::clone(&clock),
            timer_wake: None,
            pool,
        };
        let machine = thread::Builder::new()
            .name("getriebe-shell".to_string())
            .spawn(move || driver.run(first, inputs))?;
        Ok(Engine {
            reader: Mutex::new(own),
            queries: Mutex::new(queries),
            margin: config.machine.effects.margin,
            clock,
            events,
            handle,
            store,
            machine,
            workers: threads,
        })
    }
}

impl<S> Engine<S> {
    /// Deploys with the checker's default configuration: `warn` for every property and the `quick` profile
    /// (SOUND-010). The embedding selects the checker type; the shell does not link an explorer. Use `deploy_with`
    /// for another policy, budget or start-data assumption, or an explicit `SkipCheck` to opt out.
    pub fn deploy<C: ModelCheck + Default>(&self, bundle: Bundle) -> DeployResult<C> {
        self.deploy_with(bundle, &C::default())
    }

    /// Deploys `bundle` atomically (TRANS-002, SOUND-010, SOUND-013). After validating the bundle and its leases,
    /// checks every process before the single store transaction. A rejected report rejects the whole bundle and
    /// returns all reports; a failed check returns its process and error. Neither stores anything. Accepted reports
    /// are returned with the deployment and are never persisted. An embedding that does not check passes `SkipCheck`.
    /// The embedding's usual checker defaults to `warn` with `quick`; its policy decides acceptance, including that
    /// unknown under `enforce` rejects and experimental findings never reject (SOUND-014).
    pub fn deploy_with<C: ModelCheck + ?Sized>(
        &self,
        bundle: Bundle,
        checker: &C,
    ) -> DeployResult<C> {
        check_leases_for(&bundle, self.margin)?;
        bundle.validate().map_err(DeployError::Bundle)?;
        let mut reports = Vec::new();
        if !checker.all_skipped() {
            for process in &bundle.processes {
                let checked = checker.check(process).map_err(|error| DeployError::Check {
                    process: process.name.clone(),
                    error,
                })?;
                reports.push(ProcessReport {
                    process: process.name.clone(),
                    checked,
                });
            }
        }
        if reports.iter().any(|r| !r.checked.accepted) {
            return Err(DeployError::Rejected(reports));
        }
        let write = Write::Deploy {
            bundle: Arc::new(bundle),
        };
        match self.call(write)? {
            Reply::Deployed(deployment) => Ok(CheckedDeployment {
                deployment,
                reports,
            }),
            other => unreachable!("a deployment replied {other:?}"),
        }
    }

    /// Checks one stored process version (SOUND-013) without changing it or storing the report. `checker` may use
    /// another policy or profile than deployment did. The reading lock is released before the expensive check.
    /// For a check without a running engine, use [`crate::check::check_version`] on a store reader.
    pub fn check<C: ModelCheck + ?Sized>(
        &self,
        version: ProcessId,
        checker: &C,
    ) -> Result<Option<C::Report>, CheckError<C::Error>> {
        let process = self
            .queries
            .lock()
            .map_err(|_| CheckError::Store(StoreError::Stopped))?
            .process(version)
            .map_err(CheckError::Store)?;
        crate::check::check_process(&process.process, checker)
    }

    /// Creates an instance of the process version `start` names, with the start data `data` (DATA-007), and wakes it.
    /// A start by name takes the latest version of the name at the time this call reads the versions, so a deployment
    /// that commits during the call may or may not be taken (TRANS-002). The instance stays on its version. Its start
    /// time is the time of the clock read for the transaction (TIME-003). Returns its id after the commit.
    pub fn create(&self, start: Start, data: Data) -> Result<InstanceId, StartError> {
        let process = match start {
            Start::Version(id) => id,
            Start::Latest(name) => {
                let versions = self
                    .reader
                    .lock()
                    .map_err(|_| StoreError::Stopped)?
                    .processes()?;
                match deploy::latest(&versions, &name) {
                    Some(v) => v.id,
                    None => return Err(StartError::UnknownProcess(name)),
                }
            }
        };
        let write = Write::Create {
            process,
            start: self.clock.now(),
            data,
        };
        match self.call(write)? {
            Reply::Created(id) => {
                self.created(id);
                Ok(id)
            }
            other => unreachable!("a creation replied {other:?}"),
        }
    }

    /// The stuck instances (TRANS-010): every token in a failure place without a catcher, with the task and the effect
    /// id, in the order of instance and token id (see [`read::stuck`]). It reads committed state, every instance once.
    pub fn stuck(&self) -> Result<Vec<Stuck>, StoreError> {
        let mut reader = self.queries.lock().map_err(|_| StoreError::Stopped)?;
        read::stuck(&mut *reader)
    }

    /// Writes the token `answer` for outbox entry `entry` (STORE-010) and wakes its instance: the token may enable a
    /// transition, and the entry it closes may have kept the instance from completing (CONC-009). The effect worker's
    /// tokens take the same steps from the machine thread, without waiting for the reply. Returns the accepted token
    /// after the commit. A timer token is refused with `WrongKind`: only the timer service writes those, from the
    /// machine thread, because the store knows no clock and would accept one before its deadline (TIME-002).
    pub fn answer(&self, entry: OutboxId, answer: Answer) -> Result<Accepted, StoreError> {
        if matches!(answer, Answer::Timer) {
            return Err(StoreError::WrongKind(entry));
        }
        let write = Write::Answer { entry, answer };
        match self.call(write) {
            Ok(Reply::Accepted(accepted)) => {
                self.closed(entry);
                Ok(accepted)
            }
            Ok(other) => unreachable!("an answer replied {other:?}"),
            Err(e) => Err(e),
        }
    }

    /// Writes the message `name` with the id `message` and the values `values` for instance `id` (STORE-012, EXEC-006),
    /// with the time of the clock read for its transaction as the time of its token (TIME-003), and wakes the instance:
    /// the token may enable a transition (CONC-009). Returns what became of it after the commit; a duplicate id is
    /// `AlreadyAccepted` whatever else is the case, also if the message has been consumed since or the instance has
    /// completed. Fails only if the store cannot take the write (it has stopped, or a number is out of its range).
    pub fn message(
        &self,
        id: InstanceId,
        name: &str,
        message: &str,
        values: Data,
    ) -> Result<Delivery, StoreError> {
        let write = Write::Message {
            id,
            message: Message {
                name: name.to_string(),
                id: message.to_string(),
                time: self.clock.now(),
                values,
            },
        };
        let answer = self.call(write).map(|reply| match reply {
            Reply::Accepted(accepted) => accepted,
            other => unreachable!("a message replied {other:?}"),
        });
        let delivery = Delivery::of(answer)?;
        if let Delivery::Accepted(_) = delivery {
            let _ = self.events.send(Input::Event(Event::Messaged(id)));
        }
        Ok(delivery)
    }

    /// Waits until the engine is idle: no instance has a hint and nothing is under way. Fails with `Stopped` if the
    /// engine has stopped (STORE-005).
    pub fn wait_idle(&self) -> Result<(), StoreError> {
        let (reply, wait) = mpsc::sync_channel(1);
        self.events
            .send(Input::WhenIdle(reply))
            .map_err(|_| StoreError::Stopped)?;
        wait.recv().unwrap_or(Err(StoreError::Stopped))
    }

    /// A handle of the store thread. A write sent through it bypasses the engine: it wakes no instance, so a change
    /// that can enable a transition is found only by the next scan. A
    /// commit error on such a write stops the engine too: the machine thread watches `StoreHandle::failed`.
    pub fn store(&self) -> StoreHandle {
        self.handle.clone()
    }

    /// Whether the store thread has stopped after a commit or sync error (STORE-005).
    pub fn failed(&self) -> bool {
        self.handle.failed()
    }

    /// Shuts the engine down: finishes the firings under way, starts no new ones, and stops the workers and the store
    /// thread. Returns the store and how its thread ended.
    pub fn stop(self) -> Ended<S> {
        let _ = self.events.send(Input::Event(Event::Shutdown));
        drop(self.events);
        if let Err(panic) = self.machine.join() {
            std::panic::resume_unwind(panic);
        }
        for worker in self.workers {
            if let Err(panic) = worker.join() {
                std::panic::resume_unwind(panic);
            }
        }
        self.store.join()
    }

    fn call(&self, write: Write) -> Result<Reply, StoreError> {
        self.handle.call(write).inspect_err(|e| {
            if matches!(e, StoreError::Stopped) {
                let _ = self.events.send(Input::Event(Event::StoreStopped));
            }
        })
    }

    /// CONC-009, FIRE-008: the creation has committed (the reply came after the commit), so the hint follows it.
    fn created(&self, id: InstanceId) {
        let _ = self.events.send(Input::Event(Event::Created(id)));
    }

    /// CONC-009: the entry is closed (the reply came after the commit); its instance gets the hint.
    fn closed(&self, entry: OutboxId) {
        let _ = self.events.send(Input::Event(Event::Closed(entry)));
    }
}

/// The machine thread.
struct Driver {
    machine: Machine,
    handle: StoreHandle,
    jobs: SyncSender<Job>,
    events: Sender<Input>,
    observer: Observer,
    waiting: Vec<SyncSender<Result<(), StoreError>>>,
    scan_interval: Option<Duration>,
    clock: Arc<dyn Clock>,
    /// When the timer service wants to be told the time (`timers::Command::WakeAt`).
    timer_wake: Option<Timestamp>,
    pool: Pool,
}

impl Driver {
    fn run(mut self, first: Vec<Command>, inputs: Receiver<Input>) {
        self.execute(first);
        let mut next_scan = self.scan_interval.map(|d| Instant::now() + d);
        loop {
            let now = Instant::now();
            // The tick comes when it is due, even while events keep arriving.
            let input = if next_scan.is_some_and(|at| now >= at) {
                next_scan = self.scan_interval.map(|d| now + d);
                Some(Input::Event(Event::Tick))
            } else {
                let wait = next_scan.map_or(POLL, |at| at.saturating_duration_since(now).min(POLL));
                let wake = match (self.timer_wake, self.machine.outbox().effects.wake_at()) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                let wait = wake.map_or(wait, |at| {
                    wait.min(Duration::from_millis(at.saturating_sub(self.clock.now())))
                });
                match inputs.recv_timeout(wait) {
                    Ok(input) => Some(input),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            };
            if let Some(input) = input {
                self.take(input);
            }
            self.tell_timers();
            self.tell_effects();
            // STORE-005: the store thread may have stopped on a write that the machine did not send (a lease, say),
            // and then no reply of the machine's own tells it.
            if self.handle.failed() && !self.machine.is_stopped() {
                let commands = self.machine.handle(Event::StoreStopped);
                self.execute(commands);
            }
            if self.machine.is_stopped() || self.machine.is_idle() {
                let answer = || {
                    if self.machine.is_stopped() {
                        Err(StoreError::Stopped)
                    } else {
                        Ok(())
                    }
                };
                for reply in self.waiting.drain(..) {
                    let _ = reply.send(answer());
                }
            }
            if self.machine.is_finished() {
                break;
            }
        }
        for reply in self.waiting.drain(..) {
            let _ = reply.send(Err(StoreError::Stopped));
        }
    }

    fn take(&mut self, input: Input) {
        match input {
            Input::Event(event) => {
                let commands = self.machine.handle(event);
                self.execute(commands);
            }
            Input::Leased { entry, result } => {
                let now = self.clock.now();
                let event = effects::Event::Leased { entry, result, now };
                let commands = self.machine.handle(Event::Effects(event));
                self.execute(commands);
            }
            Input::WhenIdle(reply) => self.waiting.push(reply),
            Input::Batch(inputs) => inputs.into_iter().for_each(|i| self.take(i)),
        }
    }

    fn execute(&mut self, commands: Vec<Command>) {
        let mut commands = std::collections::VecDeque::from(commands);
        while let Some(command) = commands.pop_front() {
            match command {
                Command::Read { id, last, refused } => self.job(Job::Read { id, last, refused }),
                Command::Scan => self.job(Job::Scan),
                Command::Fire { id, fire } => {
                    let write = Write::Fire { id, fire };
                    let respond = Respond {
                        events: self.events.clone(),
                        id,
                        sent: false,
                    };
                    // If the queue is closed, the respond function is dropped unsent, which reports the stop.
                    let _ = self.handle.send(write, move |r| respond.send(r));
                }
                Command::Outbox(outbox::Command::Effects(c)) => self.effect(c),
                Command::Outbox(outbox::Command::Timers(c)) => self.timers(c),
                Command::Notify(notice) => (self.observer)(notice),
            }
        }
    }

    fn job(&mut self, job: Job) {
        // The workers end only after the machine thread, so the queue is open.
        let _ = self.jobs.send(job);
    }

    /// Carries out a command of the timer service.
    fn timers(&mut self, command: timers::Command) {
        match command {
            timers::Command::WakeAt(at) => {
                self.timer_wake = Some(self.timer_wake.map_or(at, |w| w.min(at)));
            }
            timers::Command::Answer(entry) => {
                let write = Write::Answer {
                    entry,
                    answer: Answer::Timer,
                };
                let respond = TimerRespond {
                    events: self.events.clone(),
                    entry,
                    sent: false,
                };
                // If the queue is closed, the respond function is dropped unsent, which reports the stop.
                let _ = self.handle.send(write, move |r| respond.send(r));
            }
        }
    }

    /// CONC-008, TIME-001: tells the effect worker the time once the earliest watched lease may have expired. The clock
    /// is read only while a lease is watched.
    fn tell_effects(&mut self) {
        let Some(at) = self.machine.outbox().effects.wake_at() else {
            return;
        };
        let now = self.clock.now();
        if now >= at {
            let commands = self
                .machine
                .handle(Event::Effects(effects::Event::Now(now)));
            self.execute(commands);
        }
    }

    /// Carries out a command of the effect worker. Its writes read the clock (TIME-001, TIME-003).
    fn effect(&mut self, command: effects::Command) {
        match command {
            effects::Command::Lease { entry, attempt } => {
                let write = Write::Lease {
                    entry,
                    attempt,
                    now: self.clock.now(),
                };
                self.write(write, move |result| {
                    let result = result.map(|reply| match reply {
                        Reply::Leased(e) => e,
                        other => unreachable!("a lease replied {other:?}"),
                    });
                    vec![Input::Leased { entry, result }]
                });
            }
            effects::Command::HandOut(call) => {
                let (entry, attempt) = (call.entry, call.attempt);
                let back = self.events.clone();
                let events = self.events.clone();
                let reply = HandlerReply::new(entry, attempt, move |entry, attempt, report| {
                    let event = effects::Event::Reported {
                        entry,
                        attempt,
                        report,
                    };
                    // The engine may have stopped; the report then goes nowhere.
                    let _ = events.send(Input::Event(Event::Effects(event)));
                });
                self.pool.hand_out(call, reply, move || {
                    let event = effects::Event::Returned { entry, attempt };
                    let _ = back.send(Input::Event(Event::Effects(event)));
                });
            }
            effects::Command::Result {
                entry,
                attempt,
                values,
            } => {
                let time = self.clock.now();
                self.answer(
                    entry,
                    Answer::Result {
                        attempt,
                        time,
                        values,
                    },
                )
            }
            effects::Command::Fail { entry, attempt } => {
                let time = self.clock.now();
                self.answer(entry, Answer::Failure { attempt, time })
            }
            effects::Command::Notify(notice) => (self.observer)(Notice::Effect(notice)),
        }
    }

    /// Writes the token `answer` for `entry`. CONC-009: once it is accepted, the entry is closed (the reply came after
    /// the commit), and its instance gets the hint.
    fn answer(&mut self, entry: OutboxId, answer: Answer) {
        let write = Write::Answer { entry, answer };
        self.write(write, move |result| {
            let result = result.map(|reply| match reply {
                Reply::Accepted(a) => a,
                other => unreachable!("an answer replied {other:?}"),
            });
            let closed = result.is_ok();
            let mut inputs = vec![Input::Event(Event::Effects(effects::Event::Answered {
                entry,
                result,
            }))];
            if closed {
                inputs.push(Input::Event(Event::Closed(entry)));
            }
            inputs
        });
    }

    /// Sends `write` to the store thread; its reply comes back as the inputs that `back` makes of it.
    fn write(
        &mut self,
        write: Write,
        back: impl FnOnce(Result<Reply, StoreError>) -> Vec<Input> + Send + 'static,
    ) {
        let back = Back {
            events: self.events.clone(),
            make: Some(Box::new(back)),
        };
        // If the queue is closed, `back` is dropped unsent, which reports the stop.
        let _ = self.handle.send(write, move |r| back.send(r));
    }

    /// TIME-001: tells the timer service the time once the clock has reached the deadline it waits for. The clock is
    /// read only while it waits for one.
    fn tell_timers(&mut self) {
        let Some(at) = self.timer_wake else {
            return;
        };
        let now = self.clock.now();
        if now < at {
            return;
        }
        self.timer_wake = None;
        let commands = self.machine.handle(Event::Timers(timers::Event::Now(now)));
        self.execute(commands);
    }
}

/// Carries the reply of the store thread to a timer token back to the machine thread (TIME-002). An accepted token
/// closes the entry in the machine and wakes its instance (CONC-009); a refusal drops the entry without a hint (an
/// entry found closed already would mean another writer, which has woken nothing). Such a writer can only be a raw
/// write through [`Engine::store`], whose token wakes nothing: it is found by the next periodic scan, or never without
/// one. Dropped without a reply, it reports that the store thread has stopped
/// (STORE-005).
struct TimerRespond {
    events: Sender<Input>,
    entry: OutboxId,
    sent: bool,
}

impl TimerRespond {
    fn send(mut self, result: Result<Reply, StoreError>) {
        self.sent = true;
        let event = match result {
            Ok(Reply::Accepted(_)) => Event::Closed(self.entry),
            Ok(other) => unreachable!("a timer token replied {other:?}"),
            Err(StoreError::Stopped | StoreError::CommitFailed(_)) => Event::StoreStopped,
            Err(error) => Event::AnswerRefused {
                entry: self.entry,
                error,
            },
        };
        let _ = self.events.send(Input::Event(event));
    }
}

impl Drop for TimerRespond {
    fn drop(&mut self) {
        if !self.sent {
            let _ = self.events.send(Input::Event(Event::StoreStopped));
        }
    }
}

/// Carries the reply of the store thread to a firing back to the machine thread. Dropped without a reply, it reports
/// that the store thread has stopped (STORE-005).
struct Respond {
    events: Sender<Input>,
    id: InstanceId,
    sent: bool,
}

impl Respond {
    fn send(mut self, result: Result<Reply, StoreError>) {
        self.sent = true;
        let result = result.map(|reply| match reply {
            Reply::Fired(commit) => commit,
            other => unreachable!("a firing replied {other:?}"),
        });
        let _ = self.events.send(Input::Event(Event::Fired {
            id: self.id,
            result,
        }));
    }
}

impl Drop for Respond {
    fn drop(&mut self) {
        if !self.sent {
            let _ = self.events.send(Input::Event(Event::StoreStopped));
        }
    }
}

/// Carries the reply of the store thread to a write of the effect worker back to the machine thread. Dropped without a
/// reply, it reports that the store thread has stopped (STORE-005), which the machine thread would otherwise learn
/// only from its next look at `StoreHandle::failed`.
struct Back {
    events: Sender<Input>,
    make: Option<MakeInputs>,
}

/// Makes the inputs for the machine thread from the reply of the store thread.
type MakeInputs = Box<dyn FnOnce(Result<Reply, StoreError>) -> Vec<Input> + Send>;

impl Back {
    fn send(mut self, result: Result<Reply, StoreError>) {
        if let Some(make) = self.make.take() {
            let mut inputs = make(result);
            let input = match inputs.len() {
                1 => inputs.remove(0),
                _ => Input::Batch(inputs),
            };
            let _ = self.events.send(input);
        }
    }
}

impl Drop for Back {
    fn drop(&mut self) {
        if self.make.is_some() {
            let _ = self.events.send(Input::Event(Event::StoreStopped));
        }
    }
}

/// A firing worker. Its reading connection keeps the process versions it has read (see [`crate::read`]).
struct Worker {
    reader: Reader,
    queue: Arc<Mutex<Receiver<Job>>>,
    events: Sender<Input>,
}

impl Worker {
    fn run(mut self) {
        loop {
            let job = match self.queue.lock() {
                Ok(queue) => queue.recv(),
                Err(_) => return,
            };
            let event = match job {
                Err(_) => return,
                Ok(Job::Read { id, last, refused }) => Event::Prepared {
                    id,
                    result: read::prepare(&mut self.reader, id, last, refused.as_ref()),
                },
                Ok(Job::Scan) => Event::Scanned(read::scan(&mut self.reader, false)),
            };
            if self.events.send(Input::Event(event)).is_err() {
                return;
            }
        }
    }
}
