//! The driver of the state machine on threads of the standard library (ADR 0007): the engine.
//!
//! It runs one thread for the machine, which takes events from a channel and carries out the commands; the store
//! thread of the embedded store (ADR 0006), which owns the only writing connection; and a configured number of firing
//! workers, each with a reading connection, which read instances, prepare their firings and run the scans. The
//! machine works on at most as many instances at a time as there are workers, so at most that many reads, firings
//! and scans are under way; the channel of events is unbounded for that reason, and because the store thread, which
//! sends the replies into it, must never wait for the machine thread, which may be sending to the store thread.
//!
//! The engine serves one net and its description; every instance in the store belongs to it.
//!
//! The engine reads the injected clock (TIME-001) for the start of an instance in [`Engine::create`], and on the
//! machine thread for the timer service: only while the service waits for a deadline, right after every input and
//! when the channel's wait ends. The wait is bounded by the time left until the deadline, so a deadline of the system
//! clock is met as it comes, and a test clock that is set before [`Engine::wait_idle`] is seen before the machine
//! counts as idle. The firing workers get no clock.
//!
//! A reply of the store thread comes through a function that the thread calls after the commit. If the thread stops
//! after a commit or sync error, it drops these functions without calling them; dropping one tells the machine that
//! the store thread has stopped (STORE-005), and the engine stops. The machine thread also watches
//! `StoreHandle::failed`, so it may stop before it has taken the replies of the last commits; their notices are then
//! missing. A later start, with its scan, recovers.

use crate::choice::Refused;
use crate::clock::Clock;
use crate::machine::{self, Command, Event, Last, Machine, Notice};
use crate::outbox;
use crate::read;
use crate::timers;
use statur_core::net::{Net, Timestamp};
use statur_store::driver::Description;
use statur_store::thread::{self as store_thread, Ended};
use statur_store::{
    Accepted, Answer, DataSchema, GroupStore, InstanceId, OutboxId, Reader, Reply, StoreError,
    StoreHandle, StoreThread, Write,
};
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
    /// Reply once the machine is idle, or with `Stopped` once it has stopped.
    WhenIdle(SyncSender<Result<(), StoreError>>),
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

/// The receiver of the notices of an engine. It runs on the machine thread: it must not block for long, and it must
/// not call the engine and wait for it (`wait_idle`, `create`, `answer`), which would wait for itself.
pub type Observer = Box<dyn FnMut(Notice) + Send>;

/// A running engine.
pub struct Engine<S> {
    net: Arc<Net>,
    schema: Arc<DataSchema>,
    clock: Arc<dyn Clock>,
    events: Sender<Input>,
    handle: StoreHandle,
    store: StoreThread<S>,
    machine: JoinHandle<()>,
    workers: Vec<JoinHandle<()>>,
}

impl<S: GroupStore + Send + 'static> Engine<S> {
    /// Starts an engine on `store`, which every instance of `net` with `description` is in. `reader` is a reading
    /// connection to the same database; the firing workers get further ones from it. Before anything runs, the
    /// instances and the outbox are scanned through `reader` (CONC-009, FIRE-006), so every open timer is taken up
    /// again. `clock` is the only source of time (TIME-001). Every notice goes to `observer` (see [`Observer`]).
    pub fn start(
        store: S,
        mut reader: Reader,
        net: Arc<Net>,
        description: Arc<Description>,
        clock: Arc<dyn Clock>,
        config: Config,
        observer: impl FnMut(Notice) + Send + 'static,
    ) -> Result<Engine<S>, StoreError> {
        let scan = read::scan(&mut reader, &net, true)?;
        let (machine, first) = Machine::start(config.machine, scan);
        let schema = Arc::new(description.schema.clone());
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
                net: Arc::clone(&net),
                description: Arc::clone(&description),
                queue: Arc::clone(&queue),
                events: events.clone(),
            };
            threads.push(
                thread::Builder::new()
                    .name(format!("statur-firing-{n}"))
                    .spawn(move || worker.run())?,
            );
        }
        let driver = Driver {
            machine,
            net: Arc::clone(&net),
            schema: Arc::clone(&schema),
            handle: handle.clone(),
            jobs,
            events: events.clone(),
            observer: Box::new(observer),
            waiting: Vec::new(),
            scan_interval: config.scan_interval,
            clock: Arc::clone(&clock),
            timer_wake: None,
        };
        let machine = thread::Builder::new()
            .name("statur-shell".to_string())
            .spawn(move || driver.run(first, inputs))?;
        Ok(Engine {
            net,
            schema,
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
    /// Creates an instance with the initial marking of `counts`, and wakes it. Its start time is the time of the clock
    /// read for the transaction (TIME-003). Returns its id after the commit.
    pub fn create(&self, counts: &[usize]) -> Result<InstanceId, StoreError> {
        let write = Write::Create {
            net: Arc::clone(&self.net),
            counts: counts.to_vec(),
            start: self.clock.now(),
        };
        match self.call(write)? {
            Reply::Created(id) => {
                self.wake(id);
                Ok(id)
            }
            other => unreachable!("a creation replied {other:?}"),
        }
    }

    /// Writes the token `answer` for outbox entry `entry` (STORE-010) and wakes its instance: the token may enable a
    /// transition, and the entry it closes may have kept the instance from completing (CONC-009). Returns the accepted
    /// token after the commit. A timer token is refused with `WrongKind`: only the timer service writes those, from the
    /// machine thread, because the store knows no clock and would accept one before its deadline (TIME-002).
    pub fn answer(&self, entry: OutboxId, answer: Answer) -> Result<Accepted, StoreError> {
        if matches!(answer, Answer::Timer) {
            return Err(StoreError::WrongKind(entry));
        }
        let write = Write::Answer {
            net: Arc::clone(&self.net),
            schema: Arc::clone(&self.schema),
            entry,
            answer,
        };
        match self.call(write) {
            Ok(Reply::Accepted(accepted)) => {
                self.closed(entry);
                Ok(accepted)
            }
            Ok(other) => unreachable!("an answer replied {other:?}"),
            Err(e) => Err(e),
        }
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
    /// that can enable a transition is found only by the next scan. The effect worker writes its leases this way. A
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

    /// CONC-009: the change has committed (the reply came after the commit), so the hint follows it.
    fn wake(&self, id: InstanceId) {
        let _ = self.events.send(Input::Event(Event::Changed(id)));
    }

    /// CONC-009: the entry is closed (the reply came after the commit); its instance gets the hint.
    fn closed(&self, entry: OutboxId) {
        let _ = self.events.send(Input::Event(Event::Closed(entry)));
    }
}

/// The machine thread.
struct Driver {
    machine: Machine,
    net: Arc<Net>,
    schema: Arc<DataSchema>,
    handle: StoreHandle,
    jobs: SyncSender<Job>,
    events: Sender<Input>,
    observer: Observer,
    waiting: Vec<SyncSender<Result<(), StoreError>>>,
    scan_interval: Option<Duration>,
    clock: Arc<dyn Clock>,
    /// When the timer service wants to be told the time (`timers::Command::WakeAt`).
    timer_wake: Option<Timestamp>,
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
                let wait = self.timer_wake.map_or(wait, |at| {
                    wait.min(Duration::from_millis(at.saturating_sub(self.clock.now())))
                });
                match inputs.recv_timeout(wait) {
                    Ok(input) => Some(input),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            };
            match input {
                None => {}
                Some(Input::Event(event)) => {
                    let commands = self.machine.handle(event);
                    self.execute(commands);
                }
                Some(Input::WhenIdle(reply)) => self.waiting.push(reply),
            }
            self.tell_timers();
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

    fn execute(&mut self, commands: Vec<Command>) {
        let mut commands = std::collections::VecDeque::from(commands);
        while let Some(command) = commands.pop_front() {
            match command {
                Command::Read { id, last, refused } => self.job(Job::Read { id, last, refused }),
                Command::Scan => self.job(Job::Scan),
                Command::Fire { id, fire } => {
                    let write = Write::Fire {
                        net: Arc::clone(&self.net),
                        schema: Arc::clone(&self.schema),
                        id,
                        fire,
                    };
                    let respond = Respond {
                        events: self.events.clone(),
                        id,
                        sent: false,
                    };
                    // If the queue is closed, the respond function is dropped unsent, which reports the stop.
                    let _ = self.handle.send(write, move |r| respond.send(r));
                }
                Command::Outbox(outbox::Command::Effects(c)) => match c {},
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
                    net: Arc::clone(&self.net),
                    schema: Arc::clone(&self.schema),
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
/// entry found closed already would mean another writer, and a hint could report a completed instance twice). Such a
/// writer can only be a raw write through [`Engine::store`], whose token wakes nothing: it is found by the next
/// periodic scan, or never without one. Dropped without a reply, it reports that the store thread has stopped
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

/// A firing worker.
struct Worker {
    reader: Reader,
    net: Arc<Net>,
    description: Arc<Description>,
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
                    result: read::prepare(
                        &mut self.reader,
                        &self.net,
                        &self.description,
                        id,
                        last,
                        refused.as_ref(),
                    ),
                },
                Ok(Job::Scan) => Event::Scanned(read::scan(&mut self.reader, &self.net, false)),
            };
            if self.events.send(Input::Event(event)).is_err() {
                return;
            }
        }
    }
}
