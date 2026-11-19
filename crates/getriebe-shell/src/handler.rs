//! Handlers: the code that carries out effects in the same process (ADR 0007), the reply through which a handler
//! reports, the registry of handlers by name, the pool of threads that calls them, and a controllable fake handler
//! for tests.
//!
//! The shell guarantees at least once, not exactly once: a handler may be called again with the same effect id, the
//! next attempt after an expired lease or after a restart, with the same inputs. Its reply may be used late, twice or
//! never; the effect worker takes only the first result of the current attempt (FIRE-007).

use crate::effects::{Call, Report};
use getriebe_store::{Attempt, Data, OutboxId};
use std::collections::BTreeMap;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The code that carries out an effect.
pub trait Handler: Send + Sync {
    /// Carries out `call`, on a thread of the handler pool, and reports through `reply`, now or later. A handler that
    /// blocks holds its thread; one that runs long should keep the reply and return. A panic counts as an error report.
    fn call(&self, call: Call, reply: Reply);
}

/// Where a handler reports for one attempt. It may be cloned, kept, and used late, twice or never.
#[derive(Clone)]
pub struct Reply {
    entry: OutboxId,
    attempt: Attempt,
    send: Arc<dyn Fn(OutboxId, Attempt, Report) + Send + Sync>,
}

impl Reply {
    /// A reply for attempt `attempt` of `entry` that hands its reports to `send`.
    pub fn new(
        entry: OutboxId,
        attempt: Attempt,
        send: impl Fn(OutboxId, Attempt, Report) + Send + Sync + 'static,
    ) -> Reply {
        Reply {
            entry,
            attempt,
            send: Arc::new(send),
        }
    }

    /// Reports `report`.
    pub fn report(&self, report: Report) {
        (self.send)(self.entry, self.attempt, report);
    }

    /// Reports the result values, each under the alias of its result variable (FIRE-011, DATA-009).
    pub fn result(&self, values: Data) {
        self.report(Report::Result(values));
    }

    /// Reports that the attempt failed; it ends early (CONC-008).
    pub fn error(&self, message: impl Into<String>) {
        self.report(Report::Error(message.into()));
    }
}

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reply")
            .field("entry", &self.entry)
            .field("attempt", &self.attempt)
            .finish_non_exhaustive()
    }
}

/// The handlers of an engine, by the names that the effect specs give.
#[derive(Clone, Default)]
pub struct Handlers {
    by_name: BTreeMap<String, Arc<dyn Handler>>,
}

impl Handlers {
    pub fn new() -> Handlers {
        Handlers::default()
    }

    /// Registers `handler` under `name`, in place of any handler registered under it before.
    pub fn register(&mut self, name: impl Into<String>, handler: impl Handler + 'static) {
        self.by_name.insert(name.into(), Arc::new(handler));
    }

    /// These handlers and `handler` under `name`.
    pub fn with(mut self, name: impl Into<String>, handler: impl Handler + 'static) -> Handlers {
        self.register(name, handler);
        self
    }

    pub fn get(&self, name: &str) -> Option<&Arc<dyn Handler>> {
        self.by_name.get(name)
    }
}

impl fmt::Debug for Handlers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.by_name.keys()).finish()
    }
}

/// A call for a thread of the pool: the attempt, its reply, and what to do once the handler call has returned.
type Job = (Call, Reply, Box<dyn FnOnce() + Send>);

/// The threads that call handlers. The effect worker hands out at most as many attempts as there are threads with a
/// call that has not returned (`effects::Config::handlers`), so an attempt finds a free thread at once; the queue only
/// passes it on, and handing out never blocks the machine. The threads end once the pool is dropped and their current
/// call has returned; nobody waits for them, so a handler that hangs keeps only its own thread.
pub(crate) struct Pool {
    queue: Sender<Job>,
}

impl Pool {
    /// Starts `threads` threads (at least one) that call `handlers`.
    pub(crate) fn start(handlers: Handlers, threads: usize) -> std::io::Result<Pool> {
        let (queue, calls) = mpsc::channel::<Job>();
        let calls = Arc::new(Mutex::new(calls));
        for n in 0..threads.max(1) {
            let calls = Arc::clone(&calls);
            let handlers = handlers.clone();
            thread::Builder::new()
                .name(format!("getriebe-handler-{n}"))
                .spawn(move || run(&handlers, &calls))?;
        }
        Ok(Pool { queue })
    }

    /// Hands `call` to its handler and calls `returned` once the handler call has returned, or panicked. An attempt
    /// whose handler is not registered fails at once.
    pub(crate) fn hand_out(
        &self,
        call: Call,
        reply: Reply,
        returned: impl FnOnce() + Send + 'static,
    ) {
        // The threads end only once the pool is dropped, so the queue is open.
        let _ = self.queue.send((call, reply, Box::new(returned)));
    }
}

fn run(handlers: &Handlers, calls: &Mutex<Receiver<Job>>) {
    loop {
        let next = match calls.lock() {
            Ok(calls) => calls.recv(),
            Err(_) => return,
        };
        let Ok((call, reply, returned)) = next else {
            return;
        };
        match handlers.get(&call.handler) {
            None => reply.error(format!("no handler is registered as {:?}", call.handler)),
            Some(handler) => {
                let kept = reply.clone();
                if panic::catch_unwind(AssertUnwindSafe(|| handler.call(call, reply))).is_err() {
                    kept.error("the handler panicked");
                }
            }
        }
        returned();
    }
}

/// What the fake handler does with an attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Behaviour {
    /// Report this result at once.
    Result(Data),
    /// Report this result twice at once.
    Twice(Data),
    /// Report an error at once.
    Fail(String),
    /// Report nothing for now: hang, or report late through the kept reply ([`Fake::calls`]).
    Hang,
}

/// A handler for tests that does what its script says for each attempt and keeps every call with its reply, so that
/// a test can report late, twice or never.
#[derive(Clone)]
pub struct Fake {
    shared: Arc<(Mutex<FakeState>, Condvar)>,
}

struct FakeState {
    script: Box<dyn FnMut(&Call) -> Behaviour + Send>,
    calls: Vec<(Call, Reply)>,
}

impl Fake {
    /// A fake that does `script(call)` with every call.
    pub fn new(script: impl FnMut(&Call) -> Behaviour + Send + 'static) -> Fake {
        Fake {
            shared: Arc::new((
                Mutex::new(FakeState {
                    script: Box::new(script),
                    calls: Vec::new(),
                }),
                Condvar::new(),
            )),
        }
    }

    /// A fake that never reports by itself.
    pub fn hanging() -> Fake {
        Fake::new(|_| Behaviour::Hang)
    }

    /// The calls so far, in order, with their replies.
    pub fn calls(&self) -> Vec<(Call, Reply)> {
        self.state().calls.clone()
    }

    /// Waits until there are at least `n` calls or `timeout` has passed, and returns the calls so far.
    pub fn wait_calls(&self, n: usize, timeout: Duration) -> Vec<(Call, Reply)> {
        let deadline = Instant::now() + timeout;
        let (_, ready) = &*self.shared;
        let mut state = self.state();
        while state.calls.len() < n {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            state = match ready.wait_timeout(state, left) {
                Ok((s, _)) => s,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
        state.calls.clone()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, FakeState> {
        match self.shared.0.lock() {
            Ok(s) => s,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

impl Handler for Fake {
    fn call(&self, call: Call, reply: Reply) {
        let behaviour = {
            let mut state = self.state();
            let behaviour = (state.script)(&call);
            state.calls.push((call, reply.clone()));
            behaviour
        };
        self.shared.1.notify_all();
        match behaviour {
            Behaviour::Result(values) => reply.result(values),
            Behaviour::Twice(values) => {
                reply.result(values.clone());
                reply.result(values);
            }
            Behaviour::Fail(message) => reply.error(message),
            Behaviour::Hang => {}
        }
    }
}
