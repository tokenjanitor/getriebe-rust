//! The reference benchmark: firings per second and the latency of a firing, measured through the store thread. It is a
//! measurement basis, not a target; `docs/benchmark.md` describes it and records results. Run it with
//! `scripts/bench.sh` (options after the script name; `--help` lists them).
//!
//! **Engine.** The reference net is the example net of the net core; the driver's choice fires `split`, `work` and
//! `join`, three firings per instance. A run creates a pool of instances in a fresh database, then opens it with the
//! profile under test and starts the store thread with the configuration under test and `workers` threads. Each worker
//! takes the next instance from the pool and fires it to completion: it loads the instance through a reading
//! connection of its own, chooses the transition as the driver does, sends the firing to the store thread and waits
//! for the reply, which leaves only after the commit. The latency of a firing is the time from the load to the reply.
//! A run measures for a fixed time once the warm-up is over and every worker has had a reply, so that the first round,
//! which meets an empty queue, is not measured; it ends early, and says so, if the pool runs out. The variants are the
//! durability profile, group commit on and off, and the number of workers.
//!
//! **Commit.** A minimal SQLite commit: single-row transactions on a plain SQLite connection in WAL mode, with the
//! `synchronous` and `fullfsync` settings of the profiles. On macOS this includes `synchronous=FULL` with a plain
//! `fsync`, which is what `durable` would be without `F_FULLFSYNC`; the store itself never runs that way.

use rusqlite::Connection;
use statur_core::example;
use statur_core::net::Net;
use statur_store::driver;
use statur_store::{
    Config, DataSchema, FireArgs, InstanceId, Profile, Reader, Reply, SqliteStore, Stats,
    StoreError, StoreHandle, StoreThread, Write,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const USAGE: &str = "\
usage: scripts/bench.sh [options]

  --seconds S      measured time per run (default 3)
  --warmup S       warm-up before each run, not measured (default 0.5); an engine run
                   also waits until every worker has had a reply
  --reps N         repetitions of every variant (default 3)
  --workers LIST   worker counts, comma-separated (default 1,4,16,64,256)
  --instances N    instances created per run (default 40000)
  --only PART      engine or commit (default both)
  --quick          one repetition of one second, workers 1,16,256; other options
                   override it
  --help           this text";

struct Options {
    seconds: f64,
    warmup: f64,
    reps: usize,
    workers: Vec<usize>,
    instances: usize,
    engine: bool,
    commit: bool,
}

impl Options {
    fn parse(args: impl Iterator<Item = String>) -> Result<Options, String> {
        let mut o = Options {
            seconds: 3.0,
            warmup: 0.5,
            reps: 3,
            workers: vec![1, 4, 16, 64, 256],
            instances: 40_000,
            engine: true,
            commit: true,
        };
        // `cargo bench` passes `--bench` to every benchmark binary, after the options of the caller.
        let args: Vec<String> = args.filter(|a| a != "--bench").collect();
        if args.iter().any(|a| a == "--quick") {
            o.seconds = 1.0;
            o.reps = 1;
            o.workers = vec![1, 16, 256];
        }
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or(format!("{arg} needs a value"));
            match arg.as_str() {
                "--seconds" => o.seconds = number(&value()?)?,
                "--warmup" => o.warmup = number(&value()?)?,
                "--reps" => o.reps = number(&value()?)?,
                "--instances" => o.instances = number(&value()?)?,
                "--workers" => {
                    o.workers = value()?.split(',').map(number).collect::<Result<_, _>>()?
                }
                "--only" => match value()?.as_str() {
                    "engine" => o.commit = false,
                    "commit" => o.engine = false,
                    other => return Err(format!("--only takes engine or commit, not {other}")),
                },
                "--quick" => {}
                "--help" => return Err(String::new()),
                other => return Err(format!("unknown option {other}")),
            }
        }
        if !(o.seconds.is_finite() && o.seconds > 0.0) || o.reps == 0 || o.instances == 0 {
            return Err("--seconds, --reps and --instances must be positive".to_string());
        }
        if !(o.warmup.is_finite() && o.warmup >= 0.0) {
            return Err("--warmup must be zero or positive".to_string());
        }
        if o.workers.contains(&0) {
            return Err("a worker count must be positive".to_string());
        }
        Ok(o)
    }
}

fn number<T: std::str::FromStr>(s: &str) -> Result<T, String> {
    s.trim()
        .parse()
        .map_err(|_| format!("not a valid number: {s}"))
}

fn main() -> ExitCode {
    // Without `--bench`, the binary was started by `cargo test --all-targets` or by hand, not by `cargo bench`.
    if !std::env::args().any(|a| a == "--bench") {
        eprintln!(
            "the reference benchmark runs with scripts/bench.sh (cargo bench); nothing to do"
        );
        return ExitCode::SUCCESS;
    }
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("error: {e}");
            }
            eprintln!("{USAGE}");
            return if e.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
    };
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("statur-bench-{}", std::process::id()));
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        settings(&options);
        if options.engine {
            engine(&dir, &options)?;
        }
        if options.commit {
            commit(&dir, &options)?;
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn settings(o: &Options) {
    let config = Config::default();
    println!("## Settings\n");
    println!("- SQLite {}", rusqlite::version());
    println!(
        "- {} s measured after {} s warm-up, {} repetitions, {} instances per run",
        o.seconds, o.warmup, o.reps, o.instances
    );
    println!(
        "- store thread: queue {}, at most {} writes per group",
        config.queue, config.max_group
    );
    println!();
}

// ---- Engine ----

/// The variants of the engine measurement, in the order of the table.
fn variants(o: &Options) -> Vec<(Profile, bool, usize)> {
    let mut v = Vec::new();
    for profile in [Profile::Durable, Profile::Dev] {
        for group_commit in [false, true] {
            for &workers in &o.workers {
                v.push((profile, group_commit, workers));
            }
        }
    }
    v
}

/// What one run measured.
struct Run {
    firings: usize,
    seconds: f64,
    latencies: Vec<Duration>,
    stats: Stats,
    /// The pool ran out before the measured time was over.
    short: bool,
}

fn engine(dir: &Path, o: &Options) -> Result<(), Box<dyn std::error::Error>> {
    let variants = variants(o);
    let mut runs: Vec<Vec<Run>> = variants.iter().map(|_| Vec::new()).collect();
    // Repetitions go round the variants, so that a drift of the machine spreads over all of them.
    for rep in 0..o.reps {
        for (i, &(profile, group_commit, workers)) in variants.iter().enumerate() {
            eprintln!(
                "engine {}/{}: {} group commit {} workers {}",
                rep + 1,
                o.reps,
                profile.name(),
                on(group_commit),
                workers
            );
            runs[i].push(engine_run(dir, profile, group_commit, workers, o)?);
        }
    }
    println!("## Engine\n");
    println!(
        "| profile | group commit | workers | firings/s (median, min–max) | firings | p50 ms | p99 ms | p99.9 ms | max ms | writes per commit |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|");
    for (&(profile, group_commit, workers), runs) in variants.iter().zip(&runs) {
        let rates: Vec<f64> = runs.iter().map(|r| r.firings as f64 / r.seconds).collect();
        let mut latencies: Vec<Duration> = runs.iter().flat_map(|r| r.latencies.clone()).collect();
        latencies.sort();
        let commits: u64 = runs.iter().map(|r| r.stats.commits).sum();
        let writes: u64 = runs.iter().map(|r| r.stats.writes).sum();
        let short = if runs.iter().any(|r| r.short) {
            " (pool ran out)"
        } else {
            ""
        };
        println!(
            "| {} | {} | {} | {}{} | {} | {} | {} | {} | {} | {:.1} |",
            profile.name(),
            on(group_commit),
            workers,
            rate(&rates),
            short,
            latencies.len(),
            ms(percentile(&latencies, 0.5)),
            ms(percentile(&latencies, 0.99)),
            ms(percentile(&latencies, 0.999)),
            ms(latencies.last().copied().unwrap_or_default()),
            writes as f64 / commits.max(1) as f64
        );
    }
    println!();
    Ok(())
}

fn engine_run(
    dir: &Path,
    profile: Profile,
    group_commit: bool,
    workers: usize,
    o: &Options,
) -> Result<Run, Box<dyn std::error::Error>> {
    let db = fresh(dir)?;
    let net = Arc::new(example::net());
    let schema = Arc::new(DataSchema::default());
    let ids = create_pool(&db, &net, o.instances)?;
    let store = SqliteStore::open(&db, profile)?;
    let reader = store.reader()?;
    let readers = (0..workers)
        .map(|_| reader.another())
        .collect::<Result<Vec<_>, _>>()?;
    let thread = StoreThread::spawn(
        store,
        Config {
            group_commit,
            ..Config::default()
        },
    )?;
    let handle = thread.handle();
    let next = AtomicUsize::new(0);
    let exhausted = Mutex::new(None);
    let replied = AtomicUsize::new(0);
    let window = OnceLock::new();
    let failed = AtomicBool::new(false);
    let work = Work {
        handle: &handle,
        net: &net,
        schema: &schema,
        ids: &ids,
        next: &next,
        exhausted: &exhausted,
        workers,
        replied: &replied,
        warm: Instant::now() + secs(o.warmup),
        window: &window,
        seconds: secs(o.seconds),
        failed: &failed,
    };
    let samples = thread::scope(|s| {
        let workers: Vec<_> = readers
            .into_iter()
            .map(|reader| s.spawn(|| work.run(reader)))
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().expect("a worker panicked"))
            .collect::<Result<Vec<_>, _>>()
    });
    drop(handle);
    let ended = thread.join();
    if let Some(e) = ended.error {
        return Err(e.into());
    }
    let samples = samples?;
    let exhausted = exhausted.into_inner().unwrap();
    let too_small = || {
        format!(
            "the pool of {} instances ran out before the measurement began; raise --instances",
            o.instances
        )
    };
    let &from = window.get().ok_or_else(too_small)?;
    let deadline = from + secs(o.seconds);
    let to = exhausted.map_or(deadline, |t: Instant| t.min(deadline));
    if to <= from {
        return Err(too_small().into());
    }
    let latencies: Vec<Duration> = samples
        .into_iter()
        .flatten()
        .filter(|&(done, _)| from <= done && done < to)
        .map(|(_, latency)| latency)
        .collect();
    Ok(Run {
        firings: latencies.len(),
        seconds: (to - from).as_secs_f64(),
        latencies,
        stats: ended.stats,
        short: to < deadline,
    })
}

/// Creates `n` instances of `net` in the database at `db` and returns their ids. The pool is not measured, so it is
/// created with the `dev` profile and group commit, which is quicker; the store is closed again afterwards.
fn create_pool(
    db: &Path,
    net: &Arc<Net>,
    n: usize,
) -> Result<Vec<InstanceId>, Box<dyn std::error::Error>> {
    let thread = StoreThread::spawn(SqliteStore::open(db, Profile::Dev)?, Config::default())?;
    let handle = thread.handle();
    let (replies, received) = mpsc::channel();
    let mut closed = None;
    for _ in 0..n {
        let replies = replies.clone();
        let write = Write::Create {
            net: Arc::clone(net),
            counts: example::initial_counts(),
            start: 0,
        };
        // The queue closes only when the store thread has stopped; its error comes with `join` below.
        if let Err(e) = handle.send(write, move |r| {
            let _ = replies.send(r);
        }) {
            closed = Some(e);
            break;
        }
    }
    drop(replies);
    drop(handle);
    // The channel closes once every reply has arrived, or the store thread has dropped the rest after an error.
    let ids = received
        .into_iter()
        .map(|r| match r? {
            Reply::Created(id) => Ok(id),
            other => unreachable!("the store thread replied with {other:?} to a creation"),
        })
        .collect::<Result<Vec<_>, StoreError>>();
    let ended = thread.join();
    if let Some(e) = ended.error {
        return Err(e.into());
    }
    if let Some(e) = closed {
        return Err(e.into());
    }
    Ok(ids?)
}

/// What the workers of a run share.
struct Work<'a> {
    handle: &'a StoreHandle,
    net: &'a Arc<Net>,
    schema: &'a Arc<DataSchema>,
    ids: &'a [InstanceId],
    next: &'a AtomicUsize,
    /// When a worker first found the pool empty.
    exhausted: &'a Mutex<Option<Instant>>,
    workers: usize,
    /// How many workers have had a reply.
    replied: &'a AtomicUsize,
    /// The end of the warm-up.
    warm: Instant,
    /// The start of the measured time: the end of the warm-up, or the first moment at which every worker has had a
    /// reply, whichever comes later. Until then the queue has not yet filled.
    window: &'a OnceLock<Instant>,
    seconds: Duration,
    /// A worker has failed; the others stop, since the measured time may never begin.
    failed: &'a AtomicBool,
}

impl Work<'_> {
    /// Fires instances from the pool to completion until the measured time is over; returns for every firing when its
    /// reply arrived and how long it took from the load.
    fn run(&self, reader: Reader) -> Result<Vec<(Instant, Duration)>, StoreError> {
        let result = self.fire(reader);
        if result.is_err() {
            self.failed.store(true, Ordering::SeqCst);
        }
        result
    }

    fn fire(&self, mut reader: Reader) -> Result<Vec<(Instant, Duration)>, StoreError> {
        let mut samples: Vec<(Instant, Duration)> = Vec::new();
        'pool: loop {
            let Some(&id) = self.ids.get(self.next.fetch_add(1, Ordering::Relaxed)) else {
                let now = Instant::now();
                self.exhausted.lock().unwrap().get_or_insert(now);
                break;
            };
            loop {
                let began = Instant::now();
                if self.failed.load(Ordering::SeqCst) {
                    break 'pool;
                }
                if let Some(&from) = self.window.get()
                    && began >= from + self.seconds
                {
                    break 'pool;
                }
                let instance = reader.load(self.net, id)?;
                let Some((transition, binding)) = driver::choose(self.net, &instance.marking)
                else {
                    break;
                };
                let fire = FireArgs {
                    version: instance.version,
                    transition,
                    binding,
                    effects: Vec::new(),
                    writes: Default::default(),
                };
                match self.handle.call(Write::Fire {
                    net: Arc::clone(self.net),
                    schema: Arc::clone(self.schema),
                    id,
                    fire,
                })? {
                    Reply::Fired(_) => {}
                    other => unreachable!("the store thread replied with {other:?} to a firing"),
                }
                let done = Instant::now();
                if samples.is_empty()
                    && self.replied.fetch_add(1, Ordering::SeqCst) + 1 == self.workers
                {
                    let _ = self.window.set(done.max(self.warm));
                }
                samples.push((done, done - began));
            }
        }
        Ok(samples)
    }
}

// ---- Commit ----

/// A setting of the commit measurement: its name, what it stands for, and its pragmas.
struct Sync {
    name: &'static str,
    stands_for: &'static str,
    synchronous: &'static str,
    fullfsync: bool,
}

fn syncs() -> Vec<Sync> {
    let mut v = Vec::new();
    if cfg!(target_vendor = "apple") {
        v.push(Sync {
            name: "FULL, F_FULLFSYNC",
            stands_for: "durable",
            synchronous: "FULL",
            fullfsync: true,
        });
        v.push(Sync {
            name: "FULL, fsync",
            stands_for: "durable without F_FULLFSYNC (not a profile)",
            synchronous: "FULL",
            fullfsync: false,
        });
    } else {
        v.push(Sync {
            name: "FULL, fsync",
            stands_for: "durable",
            synchronous: "FULL",
            fullfsync: false,
        });
    }
    v.push(Sync {
        name: "NORMAL",
        stands_for: "dev",
        synchronous: "NORMAL",
        fullfsync: false,
    });
    v
}

fn commit(dir: &Path, o: &Options) -> Result<(), Box<dyn std::error::Error>> {
    let syncs = syncs();
    let mut runs: Vec<Vec<(f64, Vec<Duration>)>> = syncs.iter().map(|_| Vec::new()).collect();
    for rep in 0..o.reps {
        for (i, sync) in syncs.iter().enumerate() {
            eprintln!("commit {}/{}: {}", rep + 1, o.reps, sync.name);
            runs[i].push(commit_run(dir, sync, o)?);
        }
    }
    println!("## Commit\n");
    println!(
        "| synchronous, sync | stands for | commits/s (median, min–max) | p50 ms | p99 ms | max ms |"
    );
    println!("|---|---|---|---|---|---|");
    for (sync, runs) in syncs.iter().zip(&runs) {
        let rates: Vec<f64> = runs
            .iter()
            .map(|(seconds, l)| l.len() as f64 / seconds)
            .collect();
        let mut latencies: Vec<Duration> = runs.iter().flat_map(|(_, l)| l.clone()).collect();
        latencies.sort();
        println!(
            "| {} | {} | {} | {} | {} | {} |",
            sync.name,
            sync.stands_for,
            rate(&rates),
            ms(percentile(&latencies, 0.5)),
            ms(percentile(&latencies, 0.99)),
            ms(latencies.last().copied().unwrap_or_default())
        );
    }
    println!();
    Ok(())
}

/// Commits single-row transactions for the measured time; returns that time and the latency of every commit in it.
fn commit_run(
    dir: &Path,
    sync: &Sync,
    o: &Options,
) -> Result<(f64, Vec<Duration>), Box<dyn std::error::Error>> {
    let db = fresh(dir)?;
    let conn = Connection::open(&db)?;
    let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    conn.pragma_update(None, "synchronous", sync.synchronous)?;
    conn.pragma_update(None, "fullfsync", sync.fullfsync)?;
    conn.pragma_update(None, "checkpoint_fullfsync", sync.fullfsync)?;
    let synchronous: i64 = conn.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
    let fullfsync: bool = conn.query_row("PRAGMA fullfsync", [], |r| r.get(0))?;
    let want = if sync.synchronous == "FULL" { 2 } else { 1 };
    if mode != "wal" || synchronous != want || fullfsync != sync.fullfsync {
        return Err(format!(
            "the settings of {} did not take effect: journal_mode {mode}, synchronous {synchronous}, fullfsync {fullfsync}",
            sync.name
        )
        .into());
    }
    conn.execute_batch("CREATE TABLE t (k INTEGER PRIMARY KEY, v BLOB NOT NULL)")?;
    let mut insert = conn.prepare("INSERT INTO t (v) VALUES (zeroblob(100))")?;
    let from = Instant::now() + secs(o.warmup);
    let to = from + secs(o.seconds);
    let mut latencies = Vec::new();
    loop {
        let began = Instant::now();
        if began >= to {
            break;
        }
        conn.execute_batch("BEGIN IMMEDIATE")?;
        insert.execute([])?;
        conn.execute_batch("COMMIT")?;
        let done = Instant::now();
        if done >= from && done < to {
            latencies.push(done - began);
        }
    }
    Ok((o.seconds, latencies))
}

// ---- Helpers ----

/// A fresh, empty directory for one run, with the path of its database.
fn fresh(dir: &Path) -> std::io::Result<PathBuf> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    Ok(dir.join("statur.db"))
}

fn secs(s: f64) -> Duration {
    Duration::from_secs_f64(s)
}

fn on(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

/// The value at quantile `q` of `sorted` (nearest rank); zero if it is empty.
fn percentile(sorted: &[Duration], q: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let rank = (q * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

fn ms(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1e3;
    if ms < 10.0 {
        format!("{ms:.3}")
    } else {
        format!("{ms:.1}")
    }
}

/// The median of `rates` with their range, rounded.
fn rate(rates: &[f64]) -> String {
    let mut r = rates.to_vec();
    r.sort_by(f64::total_cmp);
    let median = if r.len() % 2 == 1 {
        r[r.len() / 2]
    } else {
        (r[r.len() / 2 - 1] + r[r.len() / 2]) / 2.0
    };
    if r.len() == 1 {
        format!("{median:.0}")
    } else {
        format!("{median:.0} ({:.0}–{:.0})", r[0], r[r.len() - 1])
    }
}
