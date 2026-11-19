//! The SQLite store: one database file in WAL mode, one writing connection, one transaction per write or one per
//! group of writes (group commit), and reading connections for scans and tools (ADR 0006).

use crate::data::{
    Data, DataError, DataSchema, Domain, Limits, Type, Value, Variable, Writes, apply_writes,
};
use crate::deploy::{
    Bundle, Deployed, Deployment, DeploymentId, InboxKind, NetParts, Origin, Process, ProcessId,
    ProcessVersion, Source,
};
use crate::driver::{Description, TransitionSpec};
use crate::expr::{self, Assignment};
use crate::profile::{self, Profile};
use crate::store::{
    Accepted, Aliases, Answer, Attempt, Commit, Effect, EffectSpec, EntryKind, EntryState,
    FireArgs, Instance, InstanceId, Message, OutboxEntry, OutboxId, Outcome, Record, Store,
    StoreError, Version, canonical, check_stored, is_complete, to_stored,
};
use crate::thread::{GroupStore, Reply, Write};
use getriebe_core::net::{Binding, Id, Marking, Output, Request, Timestamp, Token, Transition};
use rusqlite::types::Value as SqlValue;
use rusqlite::{
    Connection, OptionalExtension, Params, Row as SqlRow, Transaction, TransactionBehavior, params,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Version of the schema below, kept in `PRAGMA user_version`.
const SCHEMA_VERSION: i64 = 9;

/// The schema.
///
/// Deployments (STORE-013, TRANS-001, TRANS-002, EXEC-001). Every row of these tables is written by the deployment
/// that creates it and never changed.
///
/// - `deployment`: one row per deployment; `source` holds the source files of its bundle, by path.
/// - `process`: one row per process version: its deployment and position in the bundle, its name and version of that
///   name (`UNIQUE`), the path of its source file, its place and transition counts, and the limits of its instance
///   data (DATA-002).
/// - `place`: per place of the net its initial count, its capacity (EXEC-010), its name with node, file and line
///   (TRANS-001), and for an inbox place its kind (`result`, `failure`, `timer` or `message` with the message name);
///   `message_variable` holds the variables a message of that name may write (DATA-007).
/// - `transition`: per transition its name with node, file and line, and its guard in the stored form of `expr`
///   (DATA-005). `arc` holds the non-zero input (`pre`) and output (`post`) weights per transition and place,
///   `withdraw` the places a transition resets, in order (NET-010), and `assignment` its data function in order
///   (DATA-003): a `set` with the stored form of its value, a `copy` with its source, or an `unset`.
/// - `request`: the requests of a transition in order (NET-007): a timer with its place and duration, or an effect
///   with its result and failure place and its effect spec (handler, attempt limit, lease duration, CONC-008);
///   `request_variable` holds the input and result variables of an effect spec with their aliases (FIRE-010,
///   FIRE-011, DATA-009); the aliases of one role are distinct.
/// - `declaration`: the data schema (DATA-001): per variable its type, its domain (`any`, a `range` from `lo` to `hi`,
///   or `values` listed in `declaration_value`) and whether it is a control variable.
///
/// Instances.
///
/// - `instance`: `process` is the process version it was created from, `version` the number of journal records,
///   `next_id` the lowest unused token id, `start` the start time of the instance, and `completed` whether its journal
///   ends with the completion record (FIRE-008). Its initial counts are those of its process version.
/// - `start_value`: the start data of an instance (DATA-007), which replay starts from (DATA-004).
/// - `token`: the live tokens with their timestamps (NET-008); a token that answers an outbox entry names it
///   (`answers_position`, `answers_index`), and a token that a message wrote names the message id (`message`).
/// - `journal`: the row with `seq = s` moved the instance from version `s - 1` to `s`. It is a firing (`kind =
///   'fire'`: transition and binding), a token that answers an outbox entry (`kind = 'inbox'`: place, timestamp and
///   the answered entry), an accepted message (`kind = 'message'`: place, timestamp, message name and message id,
///   STORE-012) or the completion (`kind = 'complete'`, no other column), which is the last record. The unique
///   partial index `journal_message` keeps the accepted message ids of an instance and lets each be accepted once.
/// - `outbox`: one row per request of a committed firing, keyed by the instance, the journal position of the firing
///   and the index of the request (FIRE-009). A timer has its place and deadline; an effect its handler, result and
///   failure place, attempt limit, lease duration, current attempt (0 before the first lease) and the expiry of the
///   current lease. A closed entry has its outcome as its state, `withdrawn` if a firing closed it (FIRE-012). The
///   partial index `outbox_open` serves the outbox scan.
/// - `variable`: the instance data, one row per set variable with its type and value (DATA-001).
/// - `journal_value`: the values a journal record wrote: the writes of a firing, an unset write with type and value
///   both NULL, or the values of an effect result (DATA-004).
/// - `outbox_variable`: per effect entry its input variables (`role = 'input'`) under their aliases with the copy of
///   their values, type and value both NULL for an unset variable (FIRE-010), and its result variables (`role =
///   'result'`, FIRE-011) by their aliases, with the variable behind each (DATA-009).
///
/// A value is stored in an `ANY` column as an integer (`bool` as 0 or 1, `int`), as text or as a blob (`bytes`); its
/// `type` column names its type, and a CHECK keeps both in agreement.
const SCHEMA: &str = "
CREATE TABLE deployment (
    id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id >= 1)
) STRICT;
CREATE TABLE source (
    deployment INTEGER NOT NULL REFERENCES deployment (id),
    path TEXT NOT NULL CHECK (path <> ''),
    text TEXT NOT NULL,
    PRIMARY KEY (deployment, path)
) STRICT, WITHOUT ROWID;
CREATE TABLE process (
    id INTEGER PRIMARY KEY CHECK (id >= 1),
    deployment INTEGER NOT NULL REFERENCES deployment (id),
    position INTEGER NOT NULL CHECK (position >= 0),
    name TEXT NOT NULL CHECK (name <> ''),
    version INTEGER NOT NULL CHECK (version >= 1),
    source TEXT NOT NULL,
    places INTEGER NOT NULL CHECK (places >= 0),
    transitions INTEGER NOT NULL CHECK (transitions >= 0),
    value_limit INTEGER NOT NULL CHECK (value_limit >= 0),
    instance_limit INTEGER NOT NULL CHECK (instance_limit >= 0),
    UNIQUE (name, version),
    UNIQUE (deployment, position),
    FOREIGN KEY (deployment, source) REFERENCES source (deployment, path)
) STRICT;
CREATE TABLE place (
    process INTEGER NOT NULL REFERENCES process (id),
    idx INTEGER NOT NULL CHECK (idx >= 0),
    count INTEGER NOT NULL CHECK (count >= 0),
    capacity INTEGER NOT NULL CHECK (capacity >= 1),
    name TEXT NOT NULL CHECK (name <> ''),
    node TEXT NOT NULL CHECK (node <> ''),
    file TEXT NOT NULL,
    line INTEGER NOT NULL CHECK (line >= 1),
    inbox TEXT CHECK (inbox IN ('result', 'failure', 'timer', 'message')),
    message TEXT,
    PRIMARY KEY (process, idx),
    CHECK (CASE WHEN inbox = 'message' THEN message IS NOT NULL ELSE message IS NULL END)
) STRICT, WITHOUT ROWID;
CREATE TABLE message_variable (
    process INTEGER NOT NULL,
    place INTEGER NOT NULL,
    name TEXT NOT NULL,
    PRIMARY KEY (process, place, name),
    FOREIGN KEY (process, place) REFERENCES place (process, idx)
) STRICT, WITHOUT ROWID;
CREATE TABLE transition (
    process INTEGER NOT NULL REFERENCES process (id),
    idx INTEGER NOT NULL CHECK (idx >= 0),
    name TEXT NOT NULL CHECK (name <> ''),
    node TEXT NOT NULL CHECK (node <> ''),
    file TEXT NOT NULL,
    line INTEGER NOT NULL CHECK (line >= 1),
    guard TEXT,
    PRIMARY KEY (process, idx)
) STRICT, WITHOUT ROWID;
CREATE TABLE arc (
    process INTEGER NOT NULL,
    transition INTEGER NOT NULL,
    place INTEGER NOT NULL,
    pre INTEGER NOT NULL CHECK (pre >= 0),
    post INTEGER NOT NULL CHECK (post >= 0),
    PRIMARY KEY (process, transition, place),
    CHECK (pre > 0 OR post > 0),
    FOREIGN KEY (process, transition) REFERENCES transition (process, idx),
    FOREIGN KEY (process, place) REFERENCES place (process, idx)
) STRICT, WITHOUT ROWID;
CREATE TABLE withdraw (
    process INTEGER NOT NULL,
    transition INTEGER NOT NULL,
    idx INTEGER NOT NULL CHECK (idx >= 0),
    place INTEGER NOT NULL,
    PRIMARY KEY (process, transition, idx),
    FOREIGN KEY (process, transition) REFERENCES transition (process, idx),
    FOREIGN KEY (process, place) REFERENCES place (process, idx)
) STRICT, WITHOUT ROWID;
CREATE TABLE request (
    process INTEGER NOT NULL,
    transition INTEGER NOT NULL,
    idx INTEGER NOT NULL CHECK (idx >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('effect', 'timer')),
    place INTEGER,
    duration INTEGER CHECK (duration >= 0),
    result_place INTEGER,
    failure_place INTEGER,
    handler TEXT CHECK (handler <> ''),
    attempt_limit INTEGER CHECK (attempt_limit >= 1),
    lease_duration INTEGER CHECK (lease_duration >= 0),
    PRIMARY KEY (process, transition, idx),
    FOREIGN KEY (process, transition) REFERENCES transition (process, idx),
    FOREIGN KEY (process, place) REFERENCES place (process, idx),
    FOREIGN KEY (process, result_place) REFERENCES place (process, idx),
    FOREIGN KEY (process, failure_place) REFERENCES place (process, idx),
    CHECK (CASE kind
        WHEN 'timer' THEN place IS NOT NULL AND duration IS NOT NULL AND result_place IS NULL
            AND failure_place IS NULL AND handler IS NULL AND attempt_limit IS NULL AND lease_duration IS NULL
        ELSE place IS NULL AND duration IS NULL AND result_place IS NOT NULL AND failure_place IS NOT NULL
            AND handler IS NOT NULL AND attempt_limit IS NOT NULL AND lease_duration IS NOT NULL
    END)
) STRICT, WITHOUT ROWID;
CREATE TABLE request_variable (
    process INTEGER NOT NULL,
    transition INTEGER NOT NULL,
    request INTEGER NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('input', 'result')),
    name TEXT NOT NULL,
    alias TEXT NOT NULL CHECK (alias <> ''),
    PRIMARY KEY (process, transition, request, role, name),
    UNIQUE (process, transition, request, role, alias),
    FOREIGN KEY (process, transition, request) REFERENCES request (process, transition, idx)
) STRICT, WITHOUT ROWID;
CREATE TABLE assignment (
    process INTEGER NOT NULL,
    transition INTEGER NOT NULL,
    idx INTEGER NOT NULL CHECK (idx >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('set', 'copy', 'unset')),
    target TEXT NOT NULL,
    source TEXT,
    value TEXT,
    PRIMARY KEY (process, transition, idx),
    FOREIGN KEY (process, transition) REFERENCES transition (process, idx),
    CHECK (CASE kind
        WHEN 'set' THEN value IS NOT NULL AND source IS NULL
        WHEN 'copy' THEN source IS NOT NULL AND value IS NULL
        ELSE source IS NULL AND value IS NULL
    END)
) STRICT, WITHOUT ROWID;
CREATE TABLE declaration (
    process INTEGER NOT NULL REFERENCES process (id),
    name TEXT NOT NULL,
    type TEXT NOT NULL CHECK (type IN ('bool', 'int', 'text', 'bytes')),
    domain TEXT NOT NULL CHECK (domain IN ('any', 'range', 'values')),
    lo INTEGER,
    hi INTEGER,
    control INTEGER NOT NULL CHECK (control IN (0, 1)),
    PRIMARY KEY (process, name),
    CHECK ((domain = 'range') = (lo IS NOT NULL) AND (domain = 'range') = (hi IS NOT NULL))
) STRICT, WITHOUT ROWID;
CREATE TABLE declaration_value (
    process INTEGER NOT NULL,
    name TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (process, name, value),
    FOREIGN KEY (process, name) REFERENCES declaration (process, name)
) STRICT, WITHOUT ROWID;
CREATE TABLE instance (
    id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id >= 1),
    process INTEGER NOT NULL REFERENCES process (id),
    version INTEGER NOT NULL CHECK (version >= 0),
    next_id INTEGER NOT NULL CHECK (next_id >= 0),
    start INTEGER NOT NULL CHECK (start >= 0),
    completed INTEGER NOT NULL CHECK (completed IN (0, 1))
) STRICT;
CREATE TABLE start_value (
    instance INTEGER NOT NULL REFERENCES instance (id),
    name TEXT NOT NULL,
    type TEXT NOT NULL,
    value ANY NOT NULL,
    PRIMARY KEY (instance, name),
    CHECK (CASE type
        WHEN 'bool' THEN typeof(value) = 'integer' AND value IN (0, 1)
        WHEN 'int' THEN typeof(value) = 'integer'
        WHEN 'text' THEN typeof(value) = 'text'
        WHEN 'bytes' THEN typeof(value) = 'blob'
        ELSE 0
    END)
) STRICT, WITHOUT ROWID;
CREATE TABLE token (
    instance INTEGER NOT NULL REFERENCES instance (id),
    id INTEGER NOT NULL CHECK (id >= 0),
    place INTEGER NOT NULL CHECK (place >= 0),
    time INTEGER NOT NULL CHECK (time >= 0),
    answers_position INTEGER,
    answers_index INTEGER,
    message TEXT,
    PRIMARY KEY (instance, id),
    CHECK ((answers_position IS NULL) = (answers_index IS NULL)),
    CHECK (answers_position IS NULL OR message IS NULL),
    FOREIGN KEY (instance, answers_position, answers_index) REFERENCES outbox (instance, position, idx)
) STRICT, WITHOUT ROWID;
CREATE TABLE journal (
    instance INTEGER NOT NULL REFERENCES instance (id),
    seq INTEGER NOT NULL CHECK (seq >= 1),
    kind TEXT NOT NULL CHECK (kind IN ('fire', 'inbox', 'message', 'complete')),
    transition INTEGER CHECK (transition >= 0),
    binding TEXT,
    place INTEGER CHECK (place >= 0),
    time INTEGER CHECK (time >= 0),
    answers_position INTEGER,
    answers_index INTEGER,
    name TEXT,
    message TEXT,
    PRIMARY KEY (instance, seq),
    CHECK ((kind = 'message') = (name IS NOT NULL) AND (kind = 'message') = (message IS NOT NULL)),
    CHECK (CASE kind
        WHEN 'fire' THEN transition IS NOT NULL AND binding IS NOT NULL AND place IS NULL AND time IS NULL
            AND answers_position IS NULL AND answers_index IS NULL
        WHEN 'inbox' THEN transition IS NULL AND binding IS NULL AND place IS NOT NULL AND time IS NOT NULL
            AND answers_position IS NOT NULL AND answers_index IS NOT NULL
        WHEN 'message' THEN transition IS NULL AND binding IS NULL AND place IS NOT NULL AND time IS NOT NULL
            AND answers_position IS NULL AND answers_index IS NULL
        ELSE transition IS NULL AND binding IS NULL AND place IS NULL AND time IS NULL
            AND answers_position IS NULL AND answers_index IS NULL
    END),
    FOREIGN KEY (instance, answers_position, answers_index) REFERENCES outbox (instance, position, idx)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX journal_message ON journal (instance, message) WHERE kind = 'message';
CREATE TABLE outbox (
    instance INTEGER NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 1),
    idx INTEGER NOT NULL CHECK (idx >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('effect', 'timer')),
    state TEXT NOT NULL CHECK (state IN ('open', 'result', 'failed', 'fired', 'withdrawn')),
    place INTEGER CHECK (place >= 0),
    deadline INTEGER CHECK (deadline >= 0),
    handler TEXT,
    result_place INTEGER CHECK (result_place >= 0),
    failure_place INTEGER CHECK (failure_place >= 0),
    attempt_limit INTEGER CHECK (attempt_limit >= 1),
    lease_duration INTEGER CHECK (lease_duration >= 0),
    attempt INTEGER CHECK (attempt >= 0 AND attempt <= attempt_limit),
    expiry INTEGER CHECK (expiry >= 0),
    PRIMARY KEY (instance, position, idx),
    FOREIGN KEY (instance, position) REFERENCES journal (instance, seq),
    CHECK (CASE kind
        WHEN 'timer' THEN state IN ('open', 'fired', 'withdrawn') AND place IS NOT NULL AND deadline IS NOT NULL
            AND handler IS NULL AND result_place IS NULL AND failure_place IS NULL AND attempt_limit IS NULL
            AND lease_duration IS NULL AND attempt IS NULL AND expiry IS NULL
        ELSE state IN ('open', 'result', 'failed', 'withdrawn') AND place IS NULL AND deadline IS NULL
            AND handler IS NOT NULL AND result_place IS NOT NULL AND failure_place IS NOT NULL
            AND attempt_limit IS NOT NULL AND lease_duration IS NOT NULL AND attempt IS NOT NULL
            AND (attempt = 0) = (expiry IS NULL) AND result_place <> failure_place
            AND (state <> 'result' OR attempt >= 1) AND (state <> 'failed' OR attempt = attempt_limit)
    END)
) STRICT, WITHOUT ROWID;
CREATE INDEX outbox_open ON outbox (instance, position, idx) WHERE state = 'open';
CREATE TABLE variable (
    instance INTEGER NOT NULL REFERENCES instance (id),
    name TEXT NOT NULL,
    type TEXT NOT NULL,
    value ANY NOT NULL,
    PRIMARY KEY (instance, name),
    CHECK (CASE type
        WHEN 'bool' THEN typeof(value) = 'integer' AND value IN (0, 1)
        WHEN 'int' THEN typeof(value) = 'integer'
        WHEN 'text' THEN typeof(value) = 'text'
        WHEN 'bytes' THEN typeof(value) = 'blob'
        ELSE 0
    END)
) STRICT, WITHOUT ROWID;
CREATE TABLE journal_value (
    instance INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    name TEXT NOT NULL,
    type TEXT,
    value ANY,
    PRIMARY KEY (instance, seq, name),
    FOREIGN KEY (instance, seq) REFERENCES journal (instance, seq),
    CHECK ((type IS NULL) = (value IS NULL)),
    CHECK (type IS NULL OR CASE type
        WHEN 'bool' THEN typeof(value) = 'integer' AND value IN (0, 1)
        WHEN 'int' THEN typeof(value) = 'integer'
        WHEN 'text' THEN typeof(value) = 'text'
        WHEN 'bytes' THEN typeof(value) = 'blob'
        ELSE 0
    END)
) STRICT, WITHOUT ROWID;
CREATE TABLE outbox_variable (
    instance INTEGER NOT NULL,
    position INTEGER NOT NULL,
    idx INTEGER NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('input', 'result')),
    name TEXT NOT NULL,
    variable TEXT,
    type TEXT,
    value ANY,
    PRIMARY KEY (instance, position, idx, role, name),
    FOREIGN KEY (instance, position, idx) REFERENCES outbox (instance, position, idx),
    CHECK (CASE role
        WHEN 'result' THEN variable IS NOT NULL AND type IS NULL AND value IS NULL
        ELSE variable IS NULL AND (type IS NULL) = (value IS NULL)
    END),
    CHECK (type IS NULL OR CASE type
        WHEN 'bool' THEN typeof(value) = 'integer' AND value IN (0, 1)
        WHEN 'int' THEN typeof(value) = 'integer'
        WHEN 'text' THEN typeof(value) = 'text'
        WHEN 'bytes' THEN typeof(value) = 'blob'
        ELSE 0
    END)
) STRICT, WITHOUT ROWID;
";

/// The columns of an outbox row, in the order `read_entry_row` expects them.
const ENTRY_COLUMNS: &str = "instance, position, idx, kind, state, place, deadline, handler, result_place, \
     failure_place, attempt_limit, lease_duration, attempt, expiry";

/// The embedded store. It holds an exclusive lock on the database for its lifetime, so that one process (and in it
/// one store) owns the database file (STORE-008).
#[derive(Debug)]
pub struct SqliteStore {
    conn: Connection,
    profile: Profile,
    path: PathBuf,
    stopped: bool,
    processes: Processes,
    /// Held, never read: the lock lasts as long as the file is open.
    _lock: File,
}

impl SqliteStore {
    /// Opens or creates the database at `path` with `profile`. Takes the lock first, then opens the one writing
    /// connection; fails with `Locked` if another store holds the database, and with `Profile` if a pragma does not
    /// take effect (STORE-006).
    ///
    /// The lock is an exclusive `flock` on the file `<path>.lock` beside the database. SQLite keeps its own POSIX
    /// locks on the database file; a separate lock file keeps the two kinds of lock apart. The lock ends with the
    /// process, also on a crash. Both are taken on the canonical path, so that a symbolic link or a relative path to
    /// the same database meets the same lock.
    pub fn open(path: &Path, profile: Profile) -> Result<SqliteStore, StoreError> {
        let path = &canonical_path(path)?;
        let mut lock_path = path.as_os_str().to_owned();
        lock_path.push(".lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::Locked(path.to_path_buf())),
            Err(TryLockError::Error(e)) => return Err(StoreError::Io(e)),
        }
        if profile == Profile::Dev {
            eprintln!(
                "warning: store {} runs with the dev profile; the last commits may roll back after a power loss",
                path.display()
            );
        }
        let mut conn = profile::open_connection(path, profile)?;
        init_schema(&mut conn)?;
        let processes = Processes::of_writer(&conn)?;
        Ok(SqliteStore {
            conn,
            profile,
            path: path.to_path_buf(),
            stopped: false,
            processes,
            _lock: lock,
        })
    }

    /// The active profile.
    pub fn profile(&self) -> Profile {
        self.profile
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The effective values of the profile's pragmas on the writing connection, read back now.
    pub fn effective_pragmas(&self) -> Result<Vec<(&'static str, Option<String>)>, StoreError> {
        profile::effective(&self.conn, self.profile)
    }

    fn running(&self) -> Result<(), StoreError> {
        if self.stopped {
            Err(StoreError::Stopped)
        } else {
            Ok(())
        }
    }

    /// Commits `tx`. A failed commit stops the store (STORE-005): the caller cannot know whether it took effect, so
    /// only a new start, with recovery, may continue.
    fn commit(stopped: &mut bool, tx: Transaction<'_>) -> Result<(), StoreError> {
        tx.commit().map_err(|e| {
            *stopped = true;
            StoreError::CommitFailed(e)
        })
    }
}

/// The canonical form of `path`: of the file if it exists, else of its directory joined with the file name.
fn canonical_path(path: &Path) -> Result<PathBuf, StoreError> {
    if path.exists() {
        return Ok(path.canonicalize()?);
    }
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the database path has no file name",
        )
    })?;
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.canonicalize()?,
        _ => std::env::current_dir()?,
    };
    Ok(dir.join(name))
}

/// Begins a write transaction. `IMMEDIATE` takes the write lock at the start, so the reads inside see the state the
/// writes apply to.
fn begin(conn: &mut Connection) -> Result<Transaction<'_>, StoreError> {
    Ok(conn.transaction_with_behavior(TransactionBehavior::Immediate)?)
}

fn init_schema(conn: &mut Connection) -> Result<(), StoreError> {
    let tx = begin(conn)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    match version {
        0 => {
            tx.execute_batch(SCHEMA)?;
            tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
        }
        SCHEMA_VERSION => {}
        v => return Err(StoreError::Corrupt(format!("unknown schema version {v}"))),
    }
    tx.commit()?;
    Ok(())
}

impl Store for SqliteStore {
    fn deploy(&mut self, bundle: &Bundle) -> Result<Deployment, StoreError> {
        self.write_with(|conn, processes| deploy_in(conn, processes, bundle))
    }

    fn processes(&mut self) -> Result<Vec<ProcessVersion>, StoreError> {
        read_processes(self.reads()?)
    }

    fn process(&mut self, id: ProcessId) -> Result<Arc<Deployed>, StoreError> {
        self.running()?;
        read_process(&mut self.conn, &self.processes, id)
    }

    fn sources(&mut self, id: DeploymentId) -> Result<Vec<Source>, StoreError> {
        read_sources(self.reads()?, id)
    }

    fn create(
        &mut self,
        process: ProcessId,
        start: Timestamp,
        data: &Data,
    ) -> Result<InstanceId, StoreError> {
        self.write_with(|conn, processes| create_in(conn, processes, process, start, data))
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        read_instances(self.reads()?)
    }

    fn load(&mut self, id: InstanceId) -> Result<Instance, StoreError> {
        self.running()?;
        read_load(&mut self.conn, &self.processes, id)
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        read_journal(self.reads()?, id)
    }

    fn fire(&mut self, id: InstanceId, fire: &FireArgs) -> Result<Commit, StoreError> {
        self.write_with(|conn, processes| fire_in(conn, processes, id, fire))
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        self.write(|conn| lease_in(conn, entry, attempt, now))
    }

    fn answer(&mut self, entry: OutboxId, answer: Answer) -> Result<Accepted, StoreError> {
        self.write_with(|conn, processes| answer_in(conn, processes, entry, &answer))
    }

    fn message(&mut self, id: InstanceId, message: &Message) -> Result<Accepted, StoreError> {
        self.write_with(|conn, processes| message_in(conn, processes, id, message))
    }

    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        read_outbox(self.reads()?, id)
    }

    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        read_open_entries(self.reads()?)
    }
}

impl GroupStore for SqliteStore {
    fn write_group(
        &mut self,
        writes: &[Write],
    ) -> Result<Vec<Result<Reply, StoreError>>, StoreError> {
        let processes = std::mem::take(&mut self.processes);
        let results = self.group(writes, |conn, w| write_in(conn, &processes, w));
        self.processes = processes;
        self.settle();
        results
    }
}

/// The process versions a store or a reader has loaded, each built once: a committed version never changes
/// (STORE-013).
///
/// A write may load a version that its own transaction deployed and that a rollback may still undo; the id would then
/// be issued again, to another bundle. So only versions up to `committed`, the highest id known to be committed, are
/// kept. A deployment marks the set as `pending`; after the write or group has ended, the store reads the highest
/// committed id again. A reader sees only committed versions and keeps every one.
#[derive(Debug)]
struct Processes {
    loaded: RefCell<BTreeMap<ProcessId, Arc<Deployed>>>,
    committed: Cell<ProcessId>,
    pending: Cell<bool>,
}

impl Default for Processes {
    /// The versions of a reader: every one it loads is committed.
    fn default() -> Processes {
        Processes {
            loaded: RefCell::new(BTreeMap::new()),
            committed: Cell::new(ProcessId::MAX),
            pending: Cell::new(false),
        }
    }
}

impl Processes {
    /// The versions of the writing connection `conn`, with the highest committed id read from it.
    fn of_writer(conn: &Connection) -> Result<Processes, StoreError> {
        let processes = Processes {
            committed: Cell::new(0),
            ..Processes::default()
        };
        processes.refresh(conn)?;
        Ok(processes)
    }

    /// Reads the highest committed id after a deployment, outside a transaction.
    fn refresh(&self, conn: &Connection) -> Result<(), StoreError> {
        let max: i64 =
            conn.query_row("SELECT COALESCE(MAX(id), 0) FROM process", [], |r| r.get(0))?;
        self.committed.set(unsigned(max, "process id")?);
        self.pending.set(false);
        Ok(())
    }

    /// The process version `id`, loaded once if it is committed.
    fn get(&self, conn: &Connection, id: ProcessId) -> Result<Arc<Deployed>, StoreError> {
        if let Some(d) = self.loaded.borrow().get(&id) {
            return Ok(Arc::clone(d));
        }
        let d = Arc::new(load_process(conn, id)?);
        if id <= self.committed.get() {
            self.loaded.borrow_mut().insert(id, Arc::clone(&d));
        }
        Ok(d)
    }
}

impl SqliteStore {
    /// As `write`, with the process versions of the store.
    fn write_with<T>(
        &mut self,
        f: impl FnOnce(&Connection, &Processes) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let processes = std::mem::take(&mut self.processes);
        let result = self.write(|conn| f(conn, &processes));
        self.processes = processes;
        self.settle();
        result
    }

    /// After a write or group that deployed, reads the highest committed process id (see `Processes`). If that read
    /// fails, the set stays pending and keeps no new version until a later write reads it.
    fn settle(&mut self) {
        if self.processes.pending.get() && !self.stopped {
            let _ = self.processes.refresh(&self.conn);
        }
    }

    /// Runs `f` in a write transaction of its own and commits it; a failure of `f` rolls the transaction back.
    fn write<T>(
        &mut self,
        f: impl FnOnce(&Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.running()?;
        // FIRE-001: everything `f` does runs in one write transaction; if `f` fails, the transaction is rolled back.
        let tx = begin(&mut self.conn)?;
        match f(&tx) {
            Ok(value) => {
                Self::commit(&mut self.stopped, tx)?;
                Ok(value)
            }
            Err(e) => {
                Self::roll_back(&mut self.stopped, tx)?;
                Err(e)
            }
        }
    }

    /// The group commit of `writes`, each carried out by `run` (`write_in`; a unit test passes one that breaks the
    /// transaction).
    ///
    /// The writes run in one transaction, each under its own savepoint, so a write that fails is rolled back to its
    /// savepoint and changes nothing, and the writes after it see exactly the writes before it that succeeded. If the
    /// transaction itself does not hold (it cannot begin, a savepoint cannot be set or rolled back, or SQLite rolled
    /// the whole transaction back after an error, as it may after `SQLITE_FULL` or `SQLITE_IOERR`), nothing of the
    /// group has taken effect, and the writes run once more, each in its own transaction, as without group commit.
    /// Either way the results equal those of the writes run one after another.
    fn group(
        &mut self,
        writes: &[Write],
        run: impl Fn(&Connection, &Write) -> Result<Reply, StoreError>,
    ) -> Result<Vec<Result<Reply, StoreError>>, StoreError> {
        self.running()?;
        if let Some(results) = self.try_group(writes, &run)? {
            return Ok(results);
        }
        let mut results = Vec::with_capacity(writes.len());
        for w in writes {
            match self.write(|conn| run(conn, w)) {
                Err(e @ (StoreError::CommitFailed(_) | StoreError::Stopped)) => return Err(e),
                r => results.push(r),
            }
        }
        Ok(results)
    }

    /// The group commit in one transaction; `None` if the transaction did not hold and was rolled back.
    fn try_group(
        &mut self,
        writes: &[Write],
        run: &impl Fn(&Connection, &Write) -> Result<Reply, StoreError>,
    ) -> Result<Option<Vec<Result<Reply, StoreError>>>, StoreError> {
        let Ok(mut tx) = begin(&mut self.conn) else {
            return Ok(None);
        };
        let mut results = Vec::with_capacity(writes.len());
        for w in writes {
            let Ok(sp) = tx.savepoint() else {
                return Self::abandon(&mut self.stopped, tx);
            };
            let result = run(&sp, w);
            // A savepoint that is not committed rolls back to its start and is released.
            let held = match result {
                Ok(_) => sp.commit().is_ok(),
                Err(_) => sp.finish().is_ok(),
            };
            if !held || tx.is_autocommit() {
                return Self::abandon(&mut self.stopped, tx);
            }
            results.push(result);
        }
        // STORE-004: the results leave only after this commit has returned.
        Self::commit(&mut self.stopped, tx)?;
        Ok(Some(results))
    }

    /// Rolls back a group whose transaction did not hold.
    fn abandon<T>(stopped: &mut bool, tx: Transaction<'_>) -> Result<Option<T>, StoreError> {
        Self::roll_back(stopped, tx)?;
        Ok(None)
    }

    /// Rolls `tx` back, unless SQLite has done so already. A failed rollback leaves the connection in an unknown
    /// state, possibly inside the transaction, so it stops the store like a failed commit (STORE-005).
    fn roll_back(stopped: &mut bool, tx: Transaction<'_>) -> Result<(), StoreError> {
        tx.finish().map_err(|e| {
            *stopped = true;
            StoreError::CommitFailed(e)
        })
    }

    /// The connection for a read, if the store has not stopped.
    fn reads(&mut self) -> Result<&mut Connection, StoreError> {
        self.running()?;
        Ok(&mut self.conn)
    }
}

/// A reading connection to the database of a store, for scans and tools (ADR 0006). It cannot write
/// (`query_only`), and every call runs in a read transaction of its own, so it sees only committed writes, each
/// completely or not at all. A store hands out its readers; they may outlive it and move to other threads.
///
/// A reader does not know whether the store or its store thread has stopped after a commit error (STORE-005): what it
/// reads is committed, but a caller that acts on it checks `StoreHandle::failed` first.
#[derive(Debug)]
pub struct Reader {
    conn: Connection,
    path: PathBuf,
    profile: Profile,
    processes: Processes,
}

impl SqliteStore {
    /// A new reading connection to the database of this store.
    pub fn reader(&self) -> Result<Reader, StoreError> {
        Reader::open(&self.path, self.profile)
    }
}

impl Reader {
    fn open(path: &Path, profile: Profile) -> Result<Reader, StoreError> {
        Ok(Reader {
            conn: profile::open_reader(path, profile)?,
            path: path.to_path_buf(),
            profile,
            processes: Processes::default(),
        })
    }

    /// Another reading connection to the same database.
    pub fn another(&self) -> Result<Reader, StoreError> {
        Reader::open(&self.path, self.profile)
    }

    /// As `Store::instances`.
    pub fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        read_instances(&mut self.conn)
    }

    /// As `Store::processes`.
    pub fn processes(&mut self) -> Result<Vec<ProcessVersion>, StoreError> {
        read_processes(&mut self.conn)
    }

    /// As `Store::process`.
    pub fn process(&mut self, id: ProcessId) -> Result<Arc<Deployed>, StoreError> {
        read_process(&mut self.conn, &self.processes, id)
    }

    /// As `Store::sources`.
    pub fn sources(&mut self, id: DeploymentId) -> Result<Vec<Source>, StoreError> {
        read_sources(&mut self.conn, id)
    }

    /// As `Store::load`.
    pub fn load(&mut self, id: InstanceId) -> Result<Instance, StoreError> {
        read_load(&mut self.conn, &self.processes, id)
    }

    /// As `Store::journal`.
    pub fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        read_journal(&mut self.conn, id)
    }

    /// As `Store::outbox`.
    pub fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        read_outbox(&mut self.conn, id)
    }

    /// As `Store::open_entries`: the outbox scan.
    pub fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        read_open_entries(&mut self.conn)
    }
}

// ---- Reads ----

/// A read transaction: everything read in it belongs to the same commit.
fn read_tx(conn: &mut Connection) -> Result<Transaction<'_>, StoreError> {
    Ok(conn.transaction_with_behavior(TransactionBehavior::Deferred)?)
}

fn read_instances(conn: &mut Connection) -> Result<Vec<InstanceId>, StoreError> {
    let mut stmt = conn.prepare("SELECT id FROM instance ORDER BY id")?;
    let ids = stmt
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    ids.into_iter()
        .map(|id| unsigned(id, "instance id"))
        .collect()
}

fn read_load(
    conn: &mut Connection,
    processes: &Processes,
    id: InstanceId,
) -> Result<Instance, StoreError> {
    let tx = read_tx(conn)?;
    let row = read_instance(&tx, id)?;
    let deployed = processes.get(&tx, row.process)?;
    let (marking, answers, messages) = read_marking(&tx, &deployed.net, &row)?;
    let data = read_data(&tx, row.stored_id)?;
    let start = read_values(&tx, "start_value", row.stored_id)?;
    tx.finish()?;
    Ok(Instance {
        id,
        process: row.process,
        version: row.version,
        counts: deployed.process.counts.clone(),
        start,
        marking,
        answers,
        messages,
        data,
        completed: row.completed,
    })
}

fn read_processes(conn: &mut Connection) -> Result<Vec<ProcessVersion>, StoreError> {
    let tx = read_tx(conn)?;
    let versions = rows(
        &tx,
        "SELECT id, name, version, deployment FROM process ORDER BY id",
        [],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        },
    )?
    .into_iter()
    .map(|(id, name, version, deployment)| {
        Ok(ProcessVersion {
            id: unsigned(id, "process id")?,
            name,
            version: unsigned(version, "process version")?,
            deployment: unsigned(deployment, "deployment id")?,
        })
    })
    .collect::<Result<Vec<_>, StoreError>>()?;
    tx.finish()?;
    Ok(versions)
}

fn read_process(
    conn: &mut Connection,
    processes: &Processes,
    id: ProcessId,
) -> Result<Arc<Deployed>, StoreError> {
    let tx = read_tx(conn)?;
    let deployed = processes.get(&tx, id)?;
    tx.finish()?;
    Ok(deployed)
}

fn read_sources(conn: &mut Connection, id: DeploymentId) -> Result<Vec<Source>, StoreError> {
    let tx = read_tx(conn)?;
    let Ok(stored) = to_stored(id) else {
        return Err(StoreError::NoDeployment(id));
    };
    let exists: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM deployment WHERE id = ?1)",
        [stored],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(StoreError::NoDeployment(id));
    }
    let sources = rows(
        &tx,
        "SELECT path, text FROM source WHERE deployment = ?1 ORDER BY path",
        [stored],
        |r| {
            Ok(Source {
                path: r.get(0)?,
                text: r.get(1)?,
            })
        },
    )?;
    tx.finish()?;
    Ok(sources)
}

fn read_journal(conn: &mut Connection, id: InstanceId) -> Result<Vec<Record>, StoreError> {
    let tx = read_tx(conn)?;
    let row = read_instance(&tx, id)?;
    let mut stmt = tx.prepare(
        "SELECT seq, kind, transition, binding, place, time, answers_position, answers_index, name, message
         FROM journal WHERE instance = ?1 ORDER BY seq",
    )?;
    let rows = stmt
        .query_map([row.stored_id], |r| {
            Ok((
                (
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                ),
                (
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                ),
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    let mut values = read_journal_values(&tx, row.stored_id)?;
    tx.finish()?;
    let mut journal = Vec::with_capacity(rows.len());
    for (i, ((seq, kind, transition, binding, place, time, position, index), (name, message))) in
        rows.into_iter().enumerate()
    {
        if unsigned(seq, "journal seq")? != i as u64 + 1 {
            return Err(StoreError::Corrupt(format!(
                "journal of instance {id} has seq {seq} at position {}",
                i + 1
            )));
        }
        let written = values.remove(&seq).unwrap_or_default();
        // The values of an answer or a message: set values only.
        let set = |written: Writes| {
            written
                .into_iter()
                .map(|(n, v)| v.map(|v| (n, v)))
                .collect::<Option<Data>>()
                .ok_or_else(|| {
                    StoreError::Corrupt(format!(
                        "journal record {seq} of instance {id} unsets a variable"
                    ))
                })
        };
        if kind != "message" && (name.is_some() || message.is_some()) {
            return Err(StoreError::Corrupt(format!(
                "journal record {seq} of instance {id} is malformed"
            )));
        }
        let record = match (kind.as_str(), transition, binding, place, time) {
            ("fire", Some(transition), Some(binding), None, None) => Record::Fire {
                transition: index_of(transition, "transition")?,
                binding: decode_binding(&binding)?,
                writes: written,
            },
            ("complete", None, None, None, None)
                if position.is_none() && index.is_none() && written.is_empty() =>
            {
                Record::Complete
            }
            ("inbox", None, None, Some(place), Some(time)) => Record::Inbox {
                place: index_of(place, "place")?,
                time: unsigned(time, "journal time")?,
                answers: answered(id, position, index)?.ok_or_else(|| {
                    StoreError::Corrupt(format!(
                        "journal record {seq} of instance {id} answers no entry"
                    ))
                })?,
                values: set(written)?,
            },
            ("message", None, None, Some(place), Some(time))
                if position.is_none() && index.is_none() =>
            {
                let (Some(name), Some(message)) = (name, message) else {
                    return Err(StoreError::Corrupt(format!(
                        "journal record {seq} of instance {id} names no message"
                    )));
                };
                Record::Message {
                    place: index_of(place, "place")?,
                    time: unsigned(time, "journal time")?,
                    name,
                    message,
                    values: set(written)?,
                }
            }
            _ => {
                return Err(StoreError::Corrupt(format!(
                    "journal record {seq} of instance {id} is malformed"
                )));
            }
        };
        journal.push(record);
    }
    if let Some(seq) = values.keys().next() {
        return Err(StoreError::Corrupt(format!(
            "values of instance {id} belong to no journal record {seq}"
        )));
    }
    Ok(journal)
}

fn read_outbox(conn: &mut Connection, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
    let tx = read_tx(conn)?;
    let row = read_instance(&tx, id)?;
    let entries = read_entries(
        &tx,
        &format!("SELECT {ENTRY_COLUMNS} FROM outbox WHERE instance = ?1 ORDER BY position, idx"),
        params![row.stored_id],
    )?;
    tx.finish()?;
    Ok(entries)
}

fn read_open_entries(conn: &mut Connection) -> Result<Vec<OutboxEntry>, StoreError> {
    let tx = read_tx(conn)?;
    let entries = read_entries(
        &tx,
        &format!(
            "SELECT {ENTRY_COLUMNS} FROM outbox WHERE state = 'open' ORDER BY instance, position, idx"
        ),
        params![],
    )?;
    tx.finish()?;
    Ok(entries)
}

// ---- Writes ----
//
// Each runs on a connection inside a write transaction that the caller begins and commits: its own (`write`) or the
// transaction of a group, under a savepoint (`group`).

/// The write `w`.
fn write_in(conn: &Connection, processes: &Processes, w: &Write) -> Result<Reply, StoreError> {
    match w {
        Write::Deploy { bundle } => deploy_in(conn, processes, bundle).map(Reply::Deployed),
        Write::Create {
            process,
            start,
            data,
        } => create_in(conn, processes, *process, *start, data).map(Reply::Created),
        Write::Fire { id, fire } => fire_in(conn, processes, *id, fire).map(Reply::Fired),
        Write::Lease {
            entry,
            attempt,
            now,
        } => lease_in(conn, *entry, *attempt, *now).map(Reply::Leased),
        Write::Answer { entry, answer } => {
            answer_in(conn, processes, *entry, answer).map(Reply::Accepted)
        }
        Write::Message { id, message } => {
            message_in(conn, processes, *id, message).map(Reply::Accepted)
        }
    }
}

fn create_in(
    conn: &Connection,
    processes: &Processes,
    process: ProcessId,
    start: Timestamp,
    data: &Data,
) -> Result<InstanceId, StoreError> {
    // `NoProcess` if the version does not exist; a version in `processes` is committed.
    let deployed = processes.get(conn, process)?;
    let stored_process = to_stored(process)?;
    let (net, description) = (&*deployed.net, deployed.description());
    let marking = Marking::initial(net, &deployed.process.counts, start)?;
    check_stored(marking.next_id())?;
    check_stored(start)?;
    // DATA-007: the start data are checked like any write.
    let writes: Writes = data
        .iter()
        .map(|(n, v)| (n.clone(), Some(v.clone())))
        .collect();
    check_writes(&description.schema, &Data::new(), &writes, None).map_err(StoreError::Data)?;
    // `AUTOINCREMENT` issues ids in increasing order and never reuses one that was committed (FIRE-009).
    conn.execute(
        "INSERT INTO instance (process, version, next_id, start, completed) VALUES (?1, 0, ?2, ?3, 0)",
        params![stored_process, to_stored(marking.next_id())?, to_stored(start)?],
    )?;
    let id = conn.last_insert_rowid();
    insert_tokens(conn, id, marking.token_slice())?;
    {
        let mut variable = conn.prepare(
            "INSERT INTO variable (instance, name, type, value) VALUES (?1, ?2, ?3, ?4)",
        )?;
        let mut start_value = conn.prepare(
            "INSERT INTO start_value (instance, name, type, value) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for (name, value) in data {
            let (ty, value) = encode_value(value);
            variable.execute(params![id, name, ty, value])?;
            start_value.execute(params![id, name, ty, value])?;
        }
    }
    // FIRE-008, STORE-011, EXEC-007: an instance that starts complete is completed by its creation.
    if is_complete(
        net,
        description,
        &deployed.process.inbox,
        &marking,
        data,
        false,
    ) {
        complete_in(conn, id, 1)?;
    }
    Ok(id as InstanceId)
}

fn fire_in(
    tx: &Connection,
    processes: &Processes,
    id: InstanceId,
    fire: &FireArgs,
) -> Result<Commit, StoreError> {
    let (version, t) = (fire.version, fire.transition);
    let row = read_instance(tx, id)?;
    // STORE-011: a complete instance accepts no firing.
    if row.completed {
        return Err(StoreError::Completed(id));
    }
    // STORE-003: the version check, inside the transaction that writes.
    if row.version != version {
        return Err(StoreError::Stale {
            expected: version,
            actual: row.version,
        });
    }
    let deployed = processes.get(tx, row.process)?;
    let (net, description) = (&*deployed.net, deployed.description());
    let schema = &description.schema;
    let (mut marking, _, _) = read_marking(tx, net, &row)?;
    let consumed = &fire.binding;
    let firing = marking.fire(net, t, consumed.clone())?;
    check_stored(marking.next_id())?;
    let new_version = version.checked_add(1).ok_or(StoreError::OutOfRange)?;
    let instance = row.stored_id;
    let data = read_data(tx, instance)?;
    let entries = new_entries(
        id,
        new_version,
        &firing.outputs,
        &fire.effects,
        schema,
        &Overlay {
            below: &data,
            above: &fire.writes,
        },
    )?;
    let stored_version = to_stored(new_version)?;
    check_writes(schema, &data, &fire.writes, None).map_err(StoreError::Data)?;
    // FIRE-012: the open entries of the instance that answer into a place the transition resets. The firing creates
    // none of those (NET-010), so they are the ones open before it.
    let reset = &net.transitions()[t].withdraw;
    let open = if reset.is_empty() {
        Vec::new()
    } else {
        read_entries(
            tx,
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM outbox WHERE instance = ?1 AND state = 'open' ORDER BY position, idx"
            ),
            params![instance],
        )?
    };
    let withdrawn: Vec<OutboxId> = open
        .iter()
        .filter(|e| match &e.kind {
            EntryKind::Timer { place, .. } => reset.contains(place),
            EntryKind::Effect(e) => {
                reset.contains(&e.result_place) || reset.contains(&e.failure_place)
            }
        })
        .map(|e| e.id)
        .collect();
    // FIRE-008, STORE-011, EXEC-007: whether the firing leaves the instance complete, with the guards of the
    // description on the data after the writes. The open entries after the firing are those before it that it does
    // not close, and those it creates.
    let inbox = &deployed.process.inbox;
    let completes = entries.is_empty()
        && marking
            .token_slice()
            .iter()
            .all(|k| matches!(inbox.get(&k.place), Some(InboxKind::Message { .. })))
        && {
            let mut after = data.clone();
            apply_writes(&mut after, &fire.writes);
            let still_open = if reset.is_empty() {
                has_open_entry(tx, instance)?
            } else {
                open.len() > withdrawn.len()
            };
            is_complete(net, description, inbox, &marking, &after, still_open)
        };
    let completion = if completes {
        Some(to_stored(
            new_version.checked_add(1).ok_or(StoreError::OutOfRange)?,
        )?)
    } else {
        None
    };
    // FIRE-002: consume, reset (NET-010), produce, instance data, journal, outbox, closing (FIRE-012), version.
    {
        let mut delete = tx.prepare("DELETE FROM token WHERE instance = ?1 AND id = ?2")?;
        let reset_tokens = firing.withdrawn.iter().map(|k| &k.id);
        for token_id in consumed.consumed.iter().flatten().chain(reset_tokens) {
            if delete.execute(params![instance, to_stored(*token_id)?])? != 1 {
                return Err(StoreError::Corrupt(format!(
                    "token {token_id} of instance {id} vanished during the firing"
                )));
            }
        }
    }
    insert_tokens(tx, instance, &firing.produced)?;
    tx.execute(
        "INSERT INTO journal (instance, seq, kind, transition, binding) VALUES (?1, ?2, 'fire', ?3, ?4)",
        params![
            instance,
            stored_version,
            to_stored(t as u64)?,
            encode_binding(consumed)
        ],
    )?;
    write_values(tx, instance, stored_version, &fire.writes)?;
    for entry in &entries {
        insert_entry(tx, entry)?;
    }
    for id in &withdrawn {
        let key = entry_key(*id)?;
        let closed = tx.execute(
            "UPDATE outbox SET state = 'withdrawn'
             WHERE instance = ?1 AND position = ?2 AND idx = ?3 AND state = 'open'",
            params![key.0, key.1, key.2],
        )?;
        if closed != 1 {
            return Err(StoreError::Corrupt(format!(
                "outbox entry {id} changed during the firing"
            )));
        }
    }
    set_version(tx, &row, stored_version, marking.next_id())?;
    if let Some(seq) = completion {
        complete_in(tx, instance, seq)?;
    }
    Ok(Commit {
        version: new_version,
        firing,
        entries,
        withdrawn,
        completed: completion.is_some(),
    })
}

/// Whether the instance with the stored id `instance` has an open outbox entry.
fn has_open_entry(conn: &Connection, instance: i64) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM outbox WHERE instance = ?1 AND state = 'open')",
        [instance],
        |r| r.get(0),
    )?)
}

/// Completes the instance with the stored id `instance` (FIRE-008, STORE-011): appends the completion record with
/// `seq`, which is one above the version, and marks the instance complete at version `seq`.
fn complete_in(conn: &Connection, instance: i64, seq: i64) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO journal (instance, seq, kind) VALUES (?1, ?2, 'complete')",
        params![instance, seq],
    )?;
    let updated = conn.execute(
        "UPDATE instance SET version = ?2, completed = 1 WHERE id = ?1 AND version = ?2 - 1 AND completed = 0",
        params![instance, seq],
    )?;
    if updated != 1 {
        return Err(StoreError::Corrupt(format!(
            "instance {instance} changed during its completion"
        )));
    }
    Ok(())
}

fn lease_in(
    tx: &Connection,
    entry: OutboxId,
    attempt: Attempt,
    now: Timestamp,
) -> Result<OutboxEntry, StoreError> {
    check_stored(now)?;
    let current = read_entry(tx, entry)?;
    let (leased, expiry) = leased(&current, attempt, now)?;
    let stored_expiry = to_stored(expiry)?;
    let key = entry_key(entry)?;
    // STORE-009: the conditional update; `leased` has checked the same conditions on the row read above.
    let updated = tx.execute(
        "UPDATE outbox SET attempt = ?1, expiry = ?2
         WHERE instance = ?3 AND position = ?4 AND idx = ?5
           AND kind = 'effect' AND state = 'open' AND attempt = ?6 AND attempt < attempt_limit",
        params![
            i64::from(attempt) + 1,
            stored_expiry,
            key.0,
            key.1,
            key.2,
            i64::from(attempt)
        ],
    )?;
    if updated != 1 {
        return Err(StoreError::Corrupt(format!(
            "outbox entry {entry} changed during the lease"
        )));
    }
    Ok(leased)
}

fn answer_in(
    tx: &Connection,
    processes: &Processes,
    entry: OutboxId,
    answer: &Answer,
) -> Result<Accepted, StoreError> {
    if let Answer::Result { time, .. } | Answer::Failure { time, .. } = answer {
        check_stored(*time)?;
    }
    let current = read_entry(tx, entry)?;
    let (place, time, outcome) = answered_by(&current, answer)?;
    let row = read_instance(tx, entry.instance)?;
    let deployed = processes.get(tx, row.process)?;
    let (net, schema) = (&*deployed.net, &deployed.description().schema);
    let (mut marking, _, _) = read_marking(tx, net, &row)?;
    let write = marking.write_inbox(net, place, time)?;
    check_stored(marking.next_id())?;
    let new_version = row.version.checked_add(1).ok_or(StoreError::OutOfRange)?;
    let stored_version = to_stored(new_version)?;
    let key = entry_key(entry)?;
    // DATA-009: the values come under the aliases of the result variables and are written into the variables.
    let mut values = Writes::new();
    if let (Answer::Result { values: v, .. }, EntryKind::Effect(effect)) = (answer, &current.kind) {
        for (alias, value) in v {
            let Some(variable) = effect.results.get(alias) else {
                return Err(StoreError::Data(DataError::NotResult(alias.clone())));
            };
            values.insert(variable.clone(), Some(value.clone()));
        }
    }
    let data = read_data(tx, row.stored_id)?;
    check_writes(schema, &data, &values, None).map_err(StoreError::Data)?;
    // STORE-010, FIRE-011: token, values, journal record, version and the closing of the entry in one transaction.
    tx.execute(
        "INSERT INTO token (instance, id, place, time, answers_position, answers_index)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            row.stored_id,
            to_stored(write.token.id)?,
            to_stored(place as u64)?,
            to_stored(time)?,
            key.1,
            key.2
        ],
    )?;
    tx.execute(
        "INSERT INTO journal (instance, seq, kind, place, time, answers_position, answers_index)
         VALUES (?1, ?2, 'inbox', ?3, ?4, ?5, ?6)",
        params![
            row.stored_id,
            stored_version,
            to_stored(place as u64)?,
            to_stored(time)?,
            key.1,
            key.2
        ],
    )?;
    write_values(tx, row.stored_id, stored_version, &values)?;
    set_version(tx, &row, stored_version, marking.next_id())?;
    // The conditional close: `answered_by` has checked the same conditions on the row read above.
    let attempt = match (&current.kind, answer) {
        (
            EntryKind::Effect(_),
            Answer::Result { attempt, .. } | Answer::Failure { attempt, .. },
        ) => Some(i64::from(*attempt)),
        _ => None,
    };
    let closed = tx.execute(
        "UPDATE outbox SET state = ?1
         WHERE instance = ?2 AND position = ?3 AND idx = ?4 AND state = 'open' AND attempt IS ?5
           AND (?1 <> 'failed' OR attempt = attempt_limit)",
        params![encode_outcome(outcome), key.0, key.1, key.2, attempt],
    )?;
    if closed != 1 {
        return Err(StoreError::Corrupt(format!(
            "outbox entry {entry} changed during the answer"
        )));
    }
    Ok(Accepted {
        version: new_version,
        token: write.token,
    })
}

fn message_in(
    tx: &Connection,
    processes: &Processes,
    id: InstanceId,
    message: &Message,
) -> Result<Accepted, StoreError> {
    let row = read_instance(tx, id)?;
    // STORE-012: the accepted ids are those of the journal, read inside the transaction that writes. A message whose id
    // was accepted is answered so, whatever else is the case.
    let duplicate: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM journal WHERE instance = ?1 AND kind = 'message' AND message = ?2)",
        params![row.stored_id, message.id],
        |r| r.get(0),
    )?;
    if duplicate {
        return Err(StoreError::Duplicate(message.id.clone()));
    }
    check_stored(message.time)?;
    // STORE-011: a complete instance accepts no message.
    if row.completed {
        return Err(StoreError::Completed(id));
    }
    let deployed = processes.get(tx, row.process)?;
    let (net, schema) = (&*deployed.net, &deployed.description().schema);
    let (place, writes) = deployed
        .process
        .inbox
        .iter()
        .find_map(|(&p, k)| match k {
            InboxKind::Message { name, writes } if *name == message.name => Some((p, writes)),
            _ => None,
        })
        .ok_or_else(|| StoreError::NoMessagePlace(message.name.clone()))?;
    let stored_place = to_stored(place as u64)?;
    // EXEC-006: at most one message of a name waits.
    let waiting: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM token WHERE instance = ?1 AND place = ?2)",
        params![row.stored_id, stored_place],
        |r| r.get(0),
    )?;
    if waiting {
        return Err(StoreError::MessageWaiting(message.name.clone()));
    }
    let (mut marking, _, _) = read_marking(tx, net, &row)?;
    let write = marking.write_inbox(net, place, message.time)?;
    check_stored(marking.next_id())?;
    let new_version = row.version.checked_add(1).ok_or(StoreError::OutOfRange)?;
    let stored_version = to_stored(new_version)?;
    let values: Writes = message
        .values
        .iter()
        .map(|(n, v)| (n.clone(), Some(v.clone())))
        .collect();
    let data = read_data(tx, row.stored_id)?;
    // DATA-007: only the variables of the message name, each checked like any write.
    check_writes(schema, &data, &values, Some(writes)).map_err(|e| match e {
        DataError::NotResult(n) => StoreError::Data(DataError::NotMessage(n)),
        e => StoreError::Data(e),
    })?;
    // STORE-012: token, values, journal record with the id, and version in one transaction.
    tx.execute(
        "INSERT INTO token (instance, id, place, time, message) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            row.stored_id,
            to_stored(write.token.id)?,
            stored_place,
            to_stored(message.time)?,
            message.id
        ],
    )?;
    tx.execute(
        "INSERT INTO journal (instance, seq, kind, place, time, name, message)
         VALUES (?1, ?2, 'message', ?3, ?4, ?5, ?6)",
        params![
            row.stored_id,
            stored_version,
            stored_place,
            to_stored(message.time)?,
            message.name,
            message.id
        ],
    )?;
    write_values(tx, row.stored_id, stored_version, &values)?;
    set_version(tx, &row, stored_version, marking.next_id())?;
    Ok(Accepted {
        version: new_version,
        token: write.token,
    })
}

/// The instance row, decoded.
struct Row {
    /// The instance id as stored.
    stored_id: i64,
    process: ProcessId,
    version: Version,
    next: Id,
    start: Timestamp,
    completed: bool,
}

fn read_instance(conn: &Connection, id: InstanceId) -> Result<Row, StoreError> {
    let Ok(stored_id) = to_stored(id) else {
        return Err(StoreError::NoInstance(id));
    };
    let row = conn
        .query_row(
            "SELECT version, process, next_id, start, completed FROM instance WHERE id = ?1",
            [stored_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::NoInstance(id))?;
    Ok(Row {
        stored_id,
        version: unsigned(row.0, "version")?,
        process: unsigned(row.1, "process id")?,
        next: unsigned(row.2, "next id")?,
        start: unsigned(row.3, "start time")?,
        completed: row.4,
    })
}

/// The tokens of an instance: the marking, the entries its inbox tokens answer, and the ids of the messages of its
/// message tokens.
type Tokens = (Marking, Vec<(Id, OutboxId)>, Vec<(Id, String)>);

/// The marking of the instance in `row`, checked by `Marking::from_parts`, the entries its inbox tokens answer and
/// the message ids of its message tokens.
fn read_marking(
    conn: &Connection,
    net: &getriebe_core::net::Net,
    row: &Row,
) -> Result<Tokens, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, place, time, answers_position, answers_index, message FROM token WHERE instance = ?1 ORDER BY id",
    )?;
    let rows = stmt
        .query_map([row.stored_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let instance = unsigned(row.stored_id, "instance id")?;
    let mut tokens = Vec::with_capacity(rows.len());
    let mut answers = Vec::new();
    let mut messages = Vec::new();
    for (id, place, time, position, index, message) in rows {
        let id = unsigned(id, "token id")?;
        tokens.push(Token {
            id,
            place: index_of(place, "place")?,
            time: unsigned(time, "token time")?,
        });
        if let Some(entry) = answered(instance, position, index)? {
            answers.push((id, entry));
        }
        if let Some(message) = message {
            messages.push((id, message));
        }
    }
    Ok((
        Marking::from_parts(net, tokens, row.start, row.next)?,
        answers,
        messages,
    ))
}

/// Sets the version and the next id of the instance in `row`, if it still has the version read in this transaction.
fn set_version(
    conn: &Connection,
    row: &Row,
    stored_version: i64,
    next: Id,
) -> Result<(), StoreError> {
    let updated = conn.execute(
        "UPDATE instance SET version = ?1, next_id = ?2 WHERE id = ?3 AND version = ?4",
        params![
            stored_version,
            to_stored(next)?,
            row.stored_id,
            to_stored(row.version)?
        ],
    )?;
    if updated != 1 {
        return Err(StoreError::Corrupt(format!(
            "instance {} changed during the write",
            row.stored_id
        )));
    }
    Ok(())
}

fn insert_tokens(conn: &Connection, instance: i64, tokens: &[Token]) -> Result<(), StoreError> {
    let mut insert =
        conn.prepare("INSERT INTO token (instance, id, place, time) VALUES (?1, ?2, ?3, ?4)")?;
    for k in tokens {
        insert.execute(params![
            instance,
            to_stored(k.id)?,
            to_stored(k.place as u64)?,
            to_stored(k.time)?
        ])?;
    }
    Ok(())
}

/// The stored key of an outbox entry id.
fn entry_key(id: OutboxId) -> Result<(i64, i64, i64), StoreError> {
    Ok((
        to_stored(id.instance)?,
        to_stored(id.position)?,
        to_stored(id.index as u64)?,
    ))
}

/// The outbox entry `id`, or `NoEntry`.
fn read_entry(conn: &Connection, id: OutboxId) -> Result<OutboxEntry, StoreError> {
    let Ok(key) = entry_key(id) else {
        return Err(StoreError::NoEntry(id));
    };
    let entries = read_entries(
        conn,
        &format!(
            "SELECT {ENTRY_COLUMNS} FROM outbox WHERE instance = ?1 AND position = ?2 AND idx = ?3"
        ),
        params![key.0, key.1, key.2],
    )?;
    entries.into_iter().next().ok_or(StoreError::NoEntry(id))
}

fn read_entries(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<OutboxEntry>, StoreError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt
        .query_map(params, |r| Ok(EntryRow::read(r)))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut entries = rows
        .into_iter()
        .map(|r| r?.decode())
        .collect::<Result<Vec<_>, _>>()?;
    for entry in &mut entries {
        if let EntryKind::Effect(effect) = &mut entry.kind {
            read_entry_variables(conn, entry.id, effect)?;
        }
    }
    Ok(entries)
}

/// Reads the input and result variables of the effect entry `id` into `effect`.
fn read_entry_variables(
    conn: &Connection,
    id: OutboxId,
    effect: &mut Effect,
) -> Result<(), StoreError> {
    let key = entry_key(id)?;
    let mut stmt = conn.prepare(
        "SELECT role, name, variable, type, value FROM outbox_variable
         WHERE instance = ?1 AND position = ?2 AND idx = ?3 ORDER BY role, name",
    )?;
    let rows = stmt
        .query_map(params![key.0, key.1, key.2], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, SqlValue>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (role, name, variable, ty, value) in rows {
        match (role.as_str(), variable, ty, value) {
            ("input", None, None, SqlValue::Null) => {
                effect.inputs.insert(name, None);
            }
            ("input", None, Some(ty), value) => {
                effect.inputs.insert(name, Some(decode_value(&ty, value)?));
            }
            ("result", Some(variable), None, SqlValue::Null) => {
                effect.results.insert(name, variable);
            }
            _ => {
                return Err(StoreError::Corrupt(format!(
                    "variable {name:?} of outbox entry {id} is malformed"
                )));
            }
        }
    }
    Ok(())
}

/// An outbox row as stored.
struct EntryRow {
    key: (i64, i64, i64),
    kind: String,
    state: String,
    place: Option<i64>,
    deadline: Option<i64>,
    handler: Option<String>,
    result: Option<i64>,
    failure: Option<i64>,
    attempt_limit: Option<i64>,
    lease_duration: Option<i64>,
    attempt: Option<i64>,
    expiry: Option<i64>,
}

impl EntryRow {
    /// Reads the columns of `ENTRY_COLUMNS`.
    fn read(r: &SqlRow<'_>) -> Result<EntryRow, StoreError> {
        Ok(EntryRow {
            key: (r.get(0)?, r.get(1)?, r.get(2)?),
            kind: r.get(3)?,
            state: r.get(4)?,
            place: r.get(5)?,
            deadline: r.get(6)?,
            handler: r.get(7)?,
            result: r.get(8)?,
            failure: r.get(9)?,
            attempt_limit: r.get(10)?,
            lease_duration: r.get(11)?,
            attempt: r.get(12)?,
            expiry: r.get(13)?,
        })
    }

    fn decode(self) -> Result<OutboxEntry, StoreError> {
        let id = OutboxId {
            instance: unsigned(self.key.0, "entry instance")?,
            position: unsigned(self.key.1, "entry position")?,
            index: index_of(self.key.2, "entry index")?,
        };
        let corrupt = || StoreError::Corrupt(format!("outbox entry {id} is malformed"));
        let state = match self.state.as_str() {
            "open" => EntryState::Open,
            "result" => EntryState::Closed(Outcome::Result),
            "failed" => EntryState::Closed(Outcome::Failed),
            "fired" => EntryState::Closed(Outcome::Fired),
            "withdrawn" => EntryState::Closed(Outcome::Withdrawn),
            _ => return Err(corrupt()),
        };
        let kind = match (self.kind.as_str(), self.place, self.deadline) {
            ("timer", Some(place), Some(deadline)) => EntryKind::Timer {
                place: index_of(place, "timer place")?,
                deadline: unsigned(deadline, "deadline")?,
            },
            ("effect", None, None) => {
                let (
                    Some(handler),
                    Some(result_place),
                    Some(failure_place),
                    Some(limit),
                    Some(duration),
                    Some(attempt),
                ) = (
                    self.handler,
                    self.result,
                    self.failure,
                    self.attempt_limit,
                    self.lease_duration,
                    self.attempt,
                )
                else {
                    return Err(corrupt());
                };
                let attempt = attempt_of(attempt)?;
                let expiry = self
                    .expiry
                    .map(|e| unsigned(e, "lease expiry"))
                    .transpose()?;
                if (attempt == 0) != expiry.is_none() {
                    return Err(corrupt());
                }
                EntryKind::Effect(Effect {
                    handler,
                    result_place: index_of(result_place, "result place")?,
                    failure_place: index_of(failure_place, "failure place")?,
                    attempt_limit: attempt_of(limit)?,
                    lease_duration: unsigned(duration, "lease duration")?,
                    attempt,
                    expiry,
                    // Read separately, from `outbox_variable`.
                    inputs: BTreeMap::new(),
                    results: BTreeMap::new(),
                })
            }
            _ => return Err(corrupt()),
        };
        Ok(OutboxEntry { id, state, kind })
    }
}

fn insert_entry(conn: &Connection, entry: &OutboxEntry) -> Result<(), StoreError> {
    let key = entry_key(entry.id)?;
    let state = match entry.state {
        EntryState::Open => "open",
        EntryState::Closed(outcome) => encode_outcome(outcome),
    };
    match &entry.kind {
        EntryKind::Timer { place, deadline } => conn.execute(
            "INSERT INTO outbox (instance, position, idx, kind, state, place, deadline)
             VALUES (?1, ?2, ?3, 'timer', ?4, ?5, ?6)",
            params![
                key.0,
                key.1,
                key.2,
                state,
                to_stored(*place as u64)?,
                to_stored(*deadline)?
            ],
        )?,
        EntryKind::Effect(e) => {
            conn.execute(
                "INSERT INTO outbox (instance, position, idx, kind, state, handler, result_place, failure_place,
                                     attempt_limit, lease_duration, attempt, expiry)
                 VALUES (?1, ?2, ?3, 'effect', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    key.0,
                    key.1,
                    key.2,
                    state,
                    e.handler,
                    to_stored(e.result_place as u64)?,
                    to_stored(e.failure_place as u64)?,
                    i64::from(e.attempt_limit),
                    to_stored(e.lease_duration)?,
                    i64::from(e.attempt),
                    e.expiry.map(to_stored).transpose()?
                ],
            )?;
            let mut insert = conn.prepare(
                "INSERT INTO outbox_variable (instance, position, idx, role, name, variable, type, value)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for (name, value) in &e.inputs {
                let (ty, value) = match value {
                    Some(v) => {
                        let (ty, value) = encode_value(v);
                        (Some(ty), value)
                    }
                    None => (None, SqlValue::Null),
                };
                insert.execute(params![
                    key.0,
                    key.1,
                    key.2,
                    "input",
                    name,
                    None::<&str>,
                    ty,
                    value
                ])?;
            }
            for (alias, variable) in &e.results {
                insert.execute(params![
                    key.0,
                    key.1,
                    key.2,
                    "result",
                    alias,
                    variable,
                    None::<&str>,
                    SqlValue::Null
                ])?;
            }
            1
        }
    };
    Ok(())
}

// ---- Deployments ----

/// Stores the deployment of `bundle` (STORE-013): the deployment with its sources, then every process version with
/// everything it consists of.
fn deploy_in(
    conn: &Connection,
    processes: &Processes,
    bundle: &Bundle,
) -> Result<Deployment, StoreError> {
    bundle.validate().map_err(StoreError::Bundle)?;
    conn.execute("INSERT INTO deployment DEFAULT VALUES", [])?;
    let deployment = conn.last_insert_rowid();
    {
        let mut insert =
            conn.prepare("INSERT INTO source (deployment, path, text) VALUES (?1, ?2, ?3)")?;
        for source in &bundle.sources {
            insert.execute(params![deployment, source.path, source.text])?;
        }
    }
    let mut versions = Vec::with_capacity(bundle.processes.len());
    for (position, process) in bundle.processes.iter().enumerate() {
        processes.pending.set(true);
        let next: i64 =
            conn.query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM process", [], |r| {
                r.get(0)
            })?;
        let id = unsigned(next, "process id")?;
        let version: i64 = conn.query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM process WHERE name = ?1",
            [&process.name],
            |r| r.get(0),
        )?;
        insert_process(conn, to_stored(id)?, deployment, position, version, process)?;
        versions.push(ProcessVersion {
            id,
            name: process.name.clone(),
            version: unsigned(version, "process version")?,
            deployment: unsigned(deployment, "deployment id")?,
        });
    }
    Ok(Deployment {
        id: unsigned(deployment, "deployment id")?,
        processes: versions,
    })
}

/// Stores `process` as the process version `id`; `Bundle::validate` has checked it.
fn insert_process(
    conn: &Connection,
    id: i64,
    deployment: i64,
    position: usize,
    version: i64,
    process: &Process,
) -> Result<(), StoreError> {
    let stored = |v: usize| to_stored(v as u64);
    let schema = &process.description.schema;
    conn.execute(
        "INSERT INTO process (id, deployment, position, name, version, source, places, transitions, value_limit,
                              instance_limit)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id,
            deployment,
            stored(position)?,
            process.name,
            version,
            process.source,
            stored(process.net.places)?,
            stored(process.net.transitions.len())?,
            stored(schema.limits.value)?,
            stored(schema.limits.instance)?
        ],
    )?;
    let mut place = conn.prepare(
        "INSERT INTO place (process, idx, count, capacity, name, node, file, line, inbox, message)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )?;
    let mut message_variable =
        conn.prepare("INSERT INTO message_variable (process, place, name) VALUES (?1, ?2, ?3)")?;
    for (p, origin) in process.places.iter().enumerate() {
        let (inbox, message) = match process.inbox.get(&p) {
            None => (None, None),
            Some(InboxKind::Result) => (Some("result"), None),
            Some(InboxKind::Failure) => (Some("failure"), None),
            Some(InboxKind::Timer) => (Some("timer"), None),
            Some(InboxKind::Message { name, .. }) => (Some("message"), Some(name.as_str())),
        };
        place.execute(params![
            id,
            stored(p)?,
            stored(process.counts[p])?,
            stored(process.capacities[p])?,
            origin.name,
            origin.node,
            origin.file,
            origin.line,
            inbox,
            message
        ])?;
        if let Some(InboxKind::Message { writes, .. }) = process.inbox.get(&p) {
            for v in writes {
                message_variable.execute(params![id, stored(p)?, v])?;
            }
        }
    }
    let mut transition = conn.prepare(
        "INSERT INTO transition (process, idx, name, node, file, line, guard) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    let mut arc = conn.prepare(
        "INSERT INTO arc (process, transition, place, pre, post) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    let mut withdraw = conn.prepare(
        "INSERT INTO withdraw (process, transition, idx, place) VALUES (?1, ?2, ?3, ?4)",
    )?;
    let mut timer = conn.prepare(
        "INSERT INTO request (process, transition, idx, kind, place, duration) VALUES (?1, ?2, ?3, 'timer', ?4, ?5)",
    )?;
    let mut effect = conn.prepare(
        "INSERT INTO request (process, transition, idx, kind, result_place, failure_place, handler, attempt_limit,
                              lease_duration)
         VALUES (?1, ?2, ?3, 'effect', ?4, ?5, ?6, ?7, ?8)",
    )?;
    let mut request_variable = conn.prepare(
        "INSERT INTO request_variable (process, transition, request, role, name, alias)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    let mut assignment = conn.prepare(
        "INSERT INTO assignment (process, transition, idx, kind, target, source, value)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for (t, (tr, spec)) in process
        .net
        .transitions
        .iter()
        .zip(&process.description.transitions)
        .enumerate()
    {
        let origin = &process.transitions[t];
        let t = stored(t)?;
        transition.execute(params![
            id,
            t,
            origin.name,
            origin.node,
            origin.file,
            origin.line,
            spec.guard.as_ref().map(expr::encode)
        ])?;
        for (p, (&pre, &post)) in tr.pre.iter().zip(&tr.post).enumerate() {
            if pre > 0 || post > 0 {
                arc.execute(params![id, t, stored(p)?, stored(pre)?, stored(post)?])?;
            }
        }
        for (i, &p) in tr.withdraw.iter().enumerate() {
            withdraw.execute(params![id, t, stored(i)?, stored(p)?])?;
        }
        let mut specs = spec.effects.iter();
        for (i, request) in tr.requests.iter().enumerate() {
            let i = stored(i)?;
            match *request {
                Request::Timer { place, duration } => {
                    timer.execute(params![id, t, i, stored(place)?, to_stored(duration)?])?;
                }
                Request::Effect { result, failure } => {
                    let spec = specs.next().ok_or_else(|| {
                        StoreError::Bundle("an effect without a spec".to_string())
                    })?;
                    effect.execute(params![
                        id,
                        t,
                        i,
                        stored(result)?,
                        stored(failure)?,
                        spec.handler,
                        i64::from(spec.attempt_limit),
                        to_stored(spec.lease_duration)?
                    ])?;
                    for (v, alias) in &spec.inputs {
                        request_variable.execute(params![id, t, i, "input", v, alias])?;
                    }
                    for (v, alias) in &spec.results {
                        request_variable.execute(params![id, t, i, "result", v, alias])?;
                    }
                }
            }
        }
        for (i, a) in spec.data.iter().enumerate() {
            let (kind, source, value) = match a {
                Assignment::Set { value, .. } => ("set", None, Some(expr::encode(value))),
                Assignment::Copy { source, .. } => ("copy", Some(source.as_str()), None),
                Assignment::Unset { .. } => ("unset", None, None),
            };
            assignment.execute(params![id, t, stored(i)?, kind, a.target(), source, value])?;
        }
    }
    let mut declaration = conn.prepare(
        "INSERT INTO declaration (process, name, type, domain, lo, hi, control) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    let mut declaration_value =
        conn.prepare("INSERT INTO declaration_value (process, name, value) VALUES (?1, ?2, ?3)")?;
    for (name, v) in &schema.variables {
        let (domain, lo, hi) = match &v.domain {
            Domain::Any => ("any", None, None),
            Domain::Range { lo, hi } => ("range", Some(*lo), Some(*hi)),
            Domain::Values(_) => ("values", None, None),
        };
        declaration.execute(params![
            id,
            name,
            type_name(v.ty),
            domain,
            lo,
            hi,
            v.control
        ])?;
        if let Domain::Values(values) = &v.domain {
            for value in values {
                declaration_value.execute(params![id, name, value])?;
            }
        }
    }
    Ok(())
}

/// Runs the query `sql` and maps every row with `f`.
fn rows<T>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
    f: impl FnMut(&SqlRow<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, StoreError> {
    let mut stmt = conn.prepare(sql)?;
    let out = stmt.query_map(params, f)?.collect::<Result<Vec<_>, _>>()?;
    Ok(out)
}

/// Loads process version `id` from its rows, checks it as a deployment does (`Bundle::validate`) and builds its net;
/// `NoProcess` if there is none, `Corrupt` if its rows do not form a valid process.
fn load_process(conn: &Connection, id: ProcessId) -> Result<Deployed, StoreError> {
    let corrupt = |what: &str| StoreError::Corrupt(format!("process version {id}: {what}"));
    let Ok(pid) = to_stored(id) else {
        return Err(StoreError::NoProcess(id));
    };
    let head = conn
        .query_row(
            "SELECT deployment, name, version, source, places, transitions, value_limit, instance_limit
             FROM process WHERE id = ?1",
            [pid],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::NoProcess(id))?;
    let (deployment, name, version, source, places, transition_count, value_limit, instance_limit) =
        head;
    let places = index_of(places, "place count")?;
    let transition_count = index_of(transition_count, "transition count")?;
    // Places: initial counts, capacities, origins and inbox kinds.
    let place_rows = rows(
        conn,
        "SELECT idx, count, capacity, name, node, file, line, inbox, message FROM place
         WHERE process = ?1 ORDER BY idx",
        [pid],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                (r.get::<_, i64>(1)?, r.get::<_, i64>(2)?),
                Origin {
                    name: r.get(3)?,
                    node: r.get(4)?,
                    file: r.get(5)?,
                    line: r.get(6)?,
                },
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<String>>(8)?,
            ))
        },
    )?;
    let mut message_writes: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for (place, v) in rows(
        conn,
        "SELECT place, name FROM message_variable WHERE process = ?1",
        [pid],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
    )? {
        message_writes
            .entry(index_of(place, "place")?)
            .or_default()
            .insert(v);
    }
    let mut counts = Vec::with_capacity(places);
    let mut capacities = Vec::with_capacity(places);
    let mut place_origins = Vec::with_capacity(places);
    let mut inbox = BTreeMap::new();
    for (i, (idx, (count, capacity), origin, kind, message)) in place_rows.into_iter().enumerate() {
        if index_of(idx, "place")? != i {
            return Err(corrupt("its places are not numbered from 0"));
        }
        counts.push(index_of(count, "initial count")?);
        capacities.push(index_of(capacity, "capacity")?);
        place_origins.push(origin);
        let writes = message_writes.remove(&i);
        let kind = match (kind.as_deref(), message, writes) {
            (None, None, None) => None,
            (Some("result"), None, None) => Some(InboxKind::Result),
            (Some("failure"), None, None) => Some(InboxKind::Failure),
            (Some("timer"), None, None) => Some(InboxKind::Timer),
            (Some("message"), Some(name), writes) => Some(InboxKind::Message {
                name,
                writes: writes.unwrap_or_default(),
            }),
            _ => return Err(corrupt("a place has a malformed kind")),
        };
        if let Some(kind) = kind {
            inbox.insert(i, kind);
        }
    }
    if counts.len() != places || !message_writes.is_empty() {
        return Err(corrupt("its places do not fit its place count"));
    }
    // Transitions: origins, guards and weights.
    let transition_rows = rows(
        conn,
        "SELECT idx, name, node, file, line, guard FROM transition WHERE process = ?1 ORDER BY idx",
        [pid],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                Origin {
                    name: r.get(1)?,
                    node: r.get(2)?,
                    file: r.get(3)?,
                    line: r.get(4)?,
                },
                r.get::<_, Option<String>>(5)?,
            ))
        },
    )?;
    let mut transition_origins = Vec::with_capacity(transition_count);
    let mut transitions = Vec::with_capacity(transition_count);
    let mut specs = Vec::with_capacity(transition_count);
    for (i, (idx, origin, guard)) in transition_rows.into_iter().enumerate() {
        if index_of(idx, "transition")? != i {
            return Err(corrupt("its transitions are not numbered from 0"));
        }
        transition_origins.push(origin);
        transitions.push(Transition {
            pre: vec![0; places],
            post: vec![0; places],
            requests: Vec::new(),
            withdraw: Vec::new(),
        });
        specs.push(TransitionSpec {
            effects: Vec::new(),
            guard: guard
                .map(|g| expr::decode(&g))
                .transpose()
                .map_err(|e| corrupt(&e))?,
            data: Vec::new(),
        });
    }
    if transitions.len() != transition_count {
        return Err(corrupt("its transitions do not fit its transition count"));
    }
    let transition_of = |t: i64| -> Result<usize, StoreError> {
        let t = index_of(t, "transition")?;
        if t < transition_count {
            Ok(t)
        } else {
            Err(corrupt("a row names a transition it lacks"))
        }
    };
    let place_of = |p: i64| -> Result<usize, StoreError> {
        let p = index_of(p, "place")?;
        if p < places {
            Ok(p)
        } else {
            Err(corrupt("a row names a place it lacks"))
        }
    };
    for (t, p, pre, post) in rows(
        conn,
        "SELECT transition, place, pre, post FROM arc WHERE process = ?1",
        [pid],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        },
    )? {
        let (t, p) = (transition_of(t)?, place_of(p)?);
        transitions[t].pre[p] = index_of(pre, "weight")?;
        transitions[t].post[p] = index_of(post, "weight")?;
    }
    for (t, idx, p) in rows(
        conn,
        "SELECT transition, idx, place FROM withdraw WHERE process = ?1 ORDER BY transition, idx",
        [pid],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        },
    )? {
        let t = transition_of(t)?;
        if index_of(idx, "withdraw index")? != transitions[t].withdraw.len() {
            return Err(corrupt(
                "the withdrawn places of a transition are not numbered from 0",
            ));
        }
        transitions[t].withdraw.push(place_of(p)?);
    }
    let mut variables: BTreeMap<(usize, usize), (Aliases, Aliases)> = BTreeMap::new();
    for (t, request, role, v, alias) in rows(
        conn,
        "SELECT transition, request, role, name, alias FROM request_variable WHERE process = ?1",
        [pid],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        },
    )? {
        let key = (transition_of(t)?, index_of(request, "request")?);
        let (inputs, results) = variables.entry(key).or_default();
        match role.as_str() {
            "input" => inputs.insert(v, alias),
            "result" => results.insert(v, alias),
            _ => return Err(corrupt("a request variable has a malformed role")),
        };
    }
    type RequestRow = (
        i64,
        i64,
        String,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<String>,
        Option<i64>,
        Option<i64>,
    );
    let request_rows: Vec<RequestRow> = rows(
        conn,
        "SELECT transition, idx, kind, place, duration, result_place, failure_place, handler, attempt_limit,
                lease_duration
         FROM request WHERE process = ?1 ORDER BY transition, idx",
        [pid],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
            ))
        },
    )?;
    for (t, idx, kind, place, duration, result, failure, handler, limit, lease) in request_rows {
        let t = transition_of(t)?;
        let i = index_of(idx, "request")?;
        if i != transitions[t].requests.len() {
            return Err(corrupt(
                "the requests of a transition are not numbered from 0",
            ));
        }
        let request = match (
            kind.as_str(),
            place,
            duration,
            result,
            failure,
            handler,
            limit,
            lease,
        ) {
            ("timer", Some(place), Some(duration), None, None, None, None, None) => {
                Request::Timer {
                    place: place_of(place)?,
                    duration: unsigned(duration, "timer duration")?,
                }
            }
            (
                "effect",
                None,
                None,
                Some(result),
                Some(failure),
                Some(handler),
                Some(limit),
                Some(lease),
            ) => {
                let (inputs, results) = variables.remove(&(t, i)).unwrap_or_default();
                specs[t].effects.push(EffectSpec {
                    handler,
                    attempt_limit: attempt_of(limit)?,
                    lease_duration: unsigned(lease, "lease duration")?,
                    inputs,
                    results,
                });
                Request::Effect {
                    result: place_of(result)?,
                    failure: place_of(failure)?,
                }
            }
            _ => return Err(corrupt("a request is malformed")),
        };
        transitions[t].requests.push(request);
    }
    if !variables.is_empty() {
        return Err(corrupt("request variables belong to no effect"));
    }
    for (t, idx, kind, target, source, value) in rows(
        conn,
        "SELECT transition, idx, kind, target, source, value FROM assignment WHERE process = ?1
         ORDER BY transition, idx",
        [pid],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        },
    )? {
        let t = transition_of(t)?;
        if index_of(idx, "assignment")? != specs[t].data.len() {
            return Err(corrupt(
                "the assignments of a transition are not numbered from 0",
            ));
        }
        let a = match (kind.as_str(), source, value) {
            ("set", None, Some(value)) => Assignment::Set {
                target,
                value: expr::decode(&value).map_err(|e| corrupt(&e))?,
            },
            ("copy", Some(source), None) => Assignment::Copy { target, source },
            ("unset", None, None) => Assignment::Unset { target },
            _ => return Err(corrupt("an assignment is malformed")),
        };
        specs[t].data.push(a);
    }
    // The schema.
    let mut values: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, value) in rows(
        conn,
        "SELECT name, value FROM declaration_value WHERE process = ?1",
        [pid],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )? {
        values.entry(name).or_default().insert(value);
    }
    let mut declared = BTreeMap::new();
    for (name, ty, domain, lo, hi, control) in rows(
        conn,
        "SELECT name, type, domain, lo, hi, control FROM declaration WHERE process = ?1 ORDER BY name",
        [pid],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, bool>(5)?,
            ))
        },
    )? {
        let listed = values.remove(&name);
        let domain = match (domain.as_str(), lo, hi, listed) {
            ("any", None, None, None) => Domain::Any,
            ("range", Some(lo), Some(hi), None) => Domain::Range { lo, hi },
            ("values", None, None, Some(values)) => Domain::Values(values),
            _ => return Err(corrupt("a declaration has a malformed domain")),
        };
        let ty = type_of_name(&ty).ok_or_else(|| corrupt("a declaration has an unknown type"))?;
        declared.insert(
            name,
            Variable {
                ty,
                domain,
                control,
            },
        );
    }
    if !values.is_empty() {
        return Err(corrupt("listed values belong to no declaration"));
    }
    let files: Vec<String> = rows(
        conn,
        "SELECT path FROM source WHERE deployment = ?1",
        [deployment],
        |r| r.get(0),
    )?;
    let process = Process {
        name: name.clone(),
        source,
        net: NetParts {
            places,
            inbox: inbox.keys().copied().collect(),
            transitions,
        },
        counts,
        capacities,
        description: Description {
            schema: DataSchema {
                variables: declared,
                limits: Limits {
                    value: index_of(value_limit, "value limit")?,
                    instance: index_of(instance_limit, "instance limit")?,
                },
            },
            transitions: specs,
        },
        inbox,
        places: place_origins,
        transitions: transition_origins,
    };
    process
        .validate(&files.iter().map(String::as_str).collect())
        .map_err(|e| corrupt(&e))?;
    Deployed::new(
        ProcessVersion {
            id,
            name,
            version: unsigned(version, "process version")?,
            deployment: unsigned(deployment, "deployment id")?,
        },
        process,
    )
}

fn type_name(ty: Type) -> &'static str {
    match ty {
        Type::Bool => "bool",
        Type::Int => "int",
        Type::Text => "text",
        Type::Bytes => "bytes",
    }
}

fn type_of_name(name: &str) -> Option<Type> {
    match name {
        "bool" => Some(Type::Bool),
        "int" => Some(Type::Int),
        "text" => Some(Type::Text),
        "bytes" => Some(Type::Bytes),
        _ => None,
    }
}

// ---- Instance data ----

/// The instance data of the instance stored as `instance`.
fn read_data(conn: &Connection, instance: i64) -> Result<Data, StoreError> {
    read_values(conn, "variable", instance)
}

/// The values of the instance stored as `instance` in `table`: `variable` (its instance data) or `start_value` (its
/// start data).
fn read_values(conn: &Connection, table: &str, instance: i64) -> Result<Data, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT name, type, value FROM {table} WHERE instance = ?1 ORDER BY name"
    ))?;
    let rows = stmt
        .query_map([instance], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, SqlValue>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|(name, ty, value)| Ok((name, decode_value(&ty, value)?)))
        .collect()
}

/// The writes of the journal records of the instance stored as `instance`, by stored `seq`.
fn read_journal_values(
    conn: &Connection,
    instance: i64,
) -> Result<BTreeMap<i64, Writes>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT seq, name, type, value FROM journal_value WHERE instance = ?1 ORDER BY seq, name",
    )?;
    let rows = stmt
        .query_map([instance], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, SqlValue>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut values: BTreeMap<i64, Writes> = BTreeMap::new();
    for (seq, name, ty, value) in rows {
        let value = match (ty, value) {
            (None, SqlValue::Null) => None,
            (Some(ty), value) => Some(decode_value(&ty, value)?),
            (None, value) => {
                return Err(StoreError::Corrupt(format!(
                    "value {value:?} without a type"
                )));
            }
        };
        values.entry(seq).or_default().insert(name, value);
    }
    Ok(values)
}

/// Writes `values` into the instance data of the instance stored as `instance`, deleting the variables of unset writes,
/// and records them with its journal record `seq`, which must exist already.
fn write_values(
    conn: &Connection,
    instance: i64,
    seq: i64,
    values: &Writes,
) -> Result<(), StoreError> {
    let mut upsert = conn.prepare(
        "INSERT INTO variable (instance, name, type, value) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (instance, name) DO UPDATE SET type = excluded.type, value = excluded.value",
    )?;
    let mut delete = conn.prepare("DELETE FROM variable WHERE instance = ?1 AND name = ?2")?;
    let mut record = conn.prepare(
        "INSERT INTO journal_value (instance, seq, name, type, value) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (name, value) in values {
        match value {
            Some(value) => {
                let (ty, value) = encode_value(value);
                upsert.execute(params![instance, name, ty, value])?;
                record.execute(params![instance, seq, name, ty, value])?;
            }
            None => {
                delete.execute(params![instance, name])?;
                record.execute(params![instance, seq, name, SqlValue::Null, SqlValue::Null])?;
            }
        }
    }
    Ok(())
}

/// The stored form of a value: its type name and the SQLite value.
fn encode_value(v: &Value) -> (&'static str, SqlValue) {
    match v {
        Value::Bool(b) => ("bool", SqlValue::Integer(i64::from(*b))),
        Value::Int(i) => ("int", SqlValue::Integer(*i)),
        Value::Text(t) => ("text", SqlValue::Text(t.clone())),
        Value::Bytes(b) => ("bytes", SqlValue::Blob(b.clone())),
    }
}

fn decode_value(ty: &str, value: SqlValue) -> Result<Value, StoreError> {
    match (ty, value) {
        ("bool", SqlValue::Integer(0)) => Ok(Value::Bool(false)),
        ("bool", SqlValue::Integer(1)) => Ok(Value::Bool(true)),
        ("int", SqlValue::Integer(i)) => Ok(Value::Int(i)),
        ("text", SqlValue::Text(t)) => Ok(Value::Text(t)),
        ("bytes", SqlValue::Blob(b)) => Ok(Value::Bytes(b)),
        (ty, value) => Err(StoreError::Corrupt(format!(
            "value {value:?} of type {ty:?}"
        ))),
    }
}

fn encode_outcome(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Result => "result",
        Outcome::Failed => "failed",
        Outcome::Fired => "fired",
        Outcome::Withdrawn => "withdrawn",
    }
}

/// The outbox entry of `instance` that a token or journal row answers, from its two stored columns.
fn answered(
    instance: InstanceId,
    position: Option<i64>,
    index: Option<i64>,
) -> Result<Option<OutboxId>, StoreError> {
    match (position, index) {
        (None, None) => Ok(None),
        (Some(position), Some(index)) => Ok(Some(OutboxId {
            instance,
            position: unsigned(position, "answered position")?,
            index: index_of(index, "answered index")?,
        })),
        _ => Err(StoreError::Corrupt(format!(
            "half an answered entry in instance {instance}"
        ))),
    }
}

fn unsigned(v: i64, what: &str) -> Result<u64, StoreError> {
    u64::try_from(v).map_err(|_| StoreError::Corrupt(format!("negative {what} {v}")))
}

fn index_of(v: i64, what: &str) -> Result<usize, StoreError> {
    usize::try_from(v).map_err(|_| StoreError::Corrupt(format!("{what} {v} out of range")))
}

fn attempt_of(v: i64) -> Result<Attempt, StoreError> {
    Attempt::try_from(v).map_err(|_| StoreError::Corrupt(format!("attempt {v} out of range")))
}

// ---- The rules of the writes ----
//
// What `fire`, `lease` and `answer` do to outbox entries, decided on the rows read inside the transaction; the
// conditional updates above enforce the same conditions once more. The model store has its own version of these
// rules, so that the differential tests compare two independent implementations.

/// The instance data as a firing's effects see them: `above` (the writes of the firing, an unset write hiding the
/// value below) over `below` (the data the firing read).
struct Overlay<'a> {
    below: &'a Data,
    above: &'a Writes,
}

impl Overlay<'_> {
    fn get(&self, name: &str) -> Option<&Value> {
        match self.above.get(name) {
            Some(written) => written.as_ref(),
            None => self.below.get(name),
        }
    }
}

/// The outbox entries that a firing of instance `id`, producing version `position`, creates from its outputs: one per
/// output, open, effects at attempt 0 with the copy of their inputs from `data` (FIRE-010). `effects` holds one spec
/// per effect output, in order, and names only variables that `schema` declares.
fn new_entries(
    id: InstanceId,
    position: Version,
    outputs: &[Output],
    effects: &[EffectSpec],
    schema: &DataSchema,
    data: &Overlay<'_>,
) -> Result<Vec<OutboxEntry>, StoreError> {
    let wanted = outputs
        .iter()
        .filter(|o| matches!(o, Output::Effect { .. }))
        .count();
    let undeclared = |s: &EffectSpec| {
        s.inputs
            .keys()
            .chain(s.results.keys())
            .any(|n| !schema.variables.contains_key(n))
    };
    if wanted != effects.len()
        || effects
            .iter()
            .any(|s| s.attempt_limit == 0 || undeclared(s) || !s.aliases_valid())
    {
        return Err(StoreError::WrongEffects);
    }
    let mut specs = effects.iter();
    let mut entries = Vec::with_capacity(outputs.len());
    for o in outputs {
        let (index, kind) = match *o {
            Output::Effect {
                index,
                result,
                failure,
            } => {
                let spec = specs.next().ok_or(StoreError::WrongEffects)?;
                check_stored(spec.lease_duration)?;
                let effect = Effect {
                    handler: spec.handler.clone(),
                    result_place: result,
                    failure_place: failure,
                    attempt_limit: spec.attempt_limit,
                    lease_duration: spec.lease_duration,
                    attempt: 0,
                    expiry: None,
                    // DATA-009: the entry keeps its variables under their aliases.
                    inputs: spec
                        .inputs
                        .iter()
                        .map(|(n, alias)| (alias.clone(), data.get(n).cloned()))
                        .collect(),
                    results: spec
                        .results
                        .iter()
                        .map(|(n, alias)| (alias.clone(), n.clone()))
                        .collect(),
                };
                (index, EntryKind::Effect(effect))
            }
            Output::Timer {
                index,
                place,
                deadline,
            } => {
                check_stored(deadline)?;
                (index, EntryKind::Timer { place, deadline })
            }
        };
        let id = OutboxId {
            instance: id,
            position,
            index,
        };
        entries.push(OutboxEntry {
            id,
            state: EntryState::Open,
            kind,
        });
    }
    Ok(entries)
}

/// The entry after a lease of attempt `attempt + 1` written at `now` (STORE-009), with its expiry, or why there is
/// none.
fn leased(
    entry: &OutboxEntry,
    attempt: Attempt,
    now: Timestamp,
) -> Result<(OutboxEntry, Timestamp), StoreError> {
    let EntryKind::Effect(effect) = &entry.kind else {
        return Err(StoreError::WrongKind(entry.id));
    };
    if entry.state != EntryState::Open {
        return Err(StoreError::EntryClosed(entry.id));
    }
    if effect.attempt != attempt {
        return Err(StoreError::StaleAttempt {
            expected: attempt,
            actual: effect.attempt,
        });
    }
    if attempt >= effect.attempt_limit {
        return Err(StoreError::AttemptLimit(entry.id));
    }
    let expiry = now
        .checked_add(effect.lease_duration)
        .ok_or(StoreError::OutOfRange)?;
    let leased = OutboxEntry {
        kind: EntryKind::Effect(Effect {
            attempt: attempt + 1,
            expiry: Some(expiry),
            ..effect.clone()
        }),
        ..entry.clone()
    };
    Ok((leased, expiry))
}

/// Where `answer` puts its token, with which timestamp, and with which outcome it closes `entry` (STORE-010), or why
/// it is refused.
fn answered_by(
    entry: &OutboxEntry,
    answer: &Answer,
) -> Result<(usize, Timestamp, Outcome), StoreError> {
    let open = || match entry.state {
        EntryState::Open => Ok(()),
        EntryState::Closed(_) => Err(StoreError::EntryClosed(entry.id)),
    };
    match (&entry.kind, answer) {
        (EntryKind::Timer { place, deadline }, Answer::Timer) => {
            open()?;
            Ok((*place, *deadline, Outcome::Fired))
        }
        (EntryKind::Effect(effect), Answer::Result { attempt, time, .. })
        | (EntryKind::Effect(effect), Answer::Failure { attempt, time }) => {
            let (attempt, time) = (*attempt, *time);
            open()?;
            if effect.attempt == 0 {
                return Err(StoreError::NoAttempt(entry.id));
            }
            if attempt != effect.attempt {
                return Err(StoreError::StaleAttempt {
                    expected: attempt,
                    actual: effect.attempt,
                });
            }
            if matches!(answer, Answer::Result { .. }) {
                Ok((effect.result_place, time, Outcome::Result))
            } else if attempt == effect.attempt_limit {
                Ok((effect.failure_place, time, Outcome::Failed))
            } else {
                Err(StoreError::AttemptLimit(entry.id))
            }
        }
        _ => Err(StoreError::WrongKind(entry.id)),
    }
}

/// Whether `writes` pass the check of DATA-002 against the instance data `data`; for a message, `allowed` are the
/// variables its message name writes (DATA-007), and a write of another one is `NotResult`. Keeps the sum of the sizes
/// as it goes; an unset write takes the size of the old value off it.
fn check_writes(
    schema: &DataSchema,
    data: &Data,
    writes: &Writes,
    allowed: Option<&BTreeSet<String>>,
) -> Result<(), DataError> {
    let mut total: usize = data.values().map(Value::size).sum();
    for (name, value) in writes {
        if let Some(allowed) = allowed
            && !allowed.contains(name)
        {
            return Err(DataError::NotResult(name.clone()));
        }
        let declared = schema
            .variables
            .get(name)
            .ok_or_else(|| DataError::Undeclared(name.clone()))?;
        let size = match value {
            None => 0,
            Some(value) if declared.ty != value.ty() => {
                return Err(DataError::WrongType(name.clone()));
            }
            Some(value) if !declared.contains(value) => {
                return Err(DataError::OutOfDomain(name.clone()));
            }
            Some(value) if value.size() > schema.limits.value => {
                return Err(DataError::TooLarge(name.clone()));
            }
            Some(value) => value.size(),
        };
        total = total - data.get(name).map_or(0, Value::size) + size;
    }
    if !writes.is_empty() && total > schema.limits.instance {
        return Err(DataError::InstanceTooLarge);
    }
    Ok(())
}

// ---- Encoding of bindings ----

/// A binding as one bracketed list of ids per place, for example `[0][][3,4]`.
fn encode_binding(b: &Binding) -> String {
    let mut out = String::new();
    for ids in &b.consumed {
        out.push('[');
        out.push_str(
            &ids.iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push(']');
    }
    out
}

fn decode_binding(text: &str) -> Result<Binding, StoreError> {
    let corrupt = || StoreError::Corrupt(format!("binding {text:?}"));
    let mut consumed = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let inner = rest.strip_prefix('[').ok_or_else(corrupt)?;
        let end = inner.find(']').ok_or_else(corrupt)?;
        let list = &inner[..end];
        let ids = if list.is_empty() {
            Vec::new()
        } else {
            list.split(',')
                .map(|id| number(id, "binding"))
                .collect::<Result<Vec<_>, _>>()?
        };
        consumed.push(ids);
        rest = &inner[end + 1..];
    }
    Ok(Binding { consumed })
}

/// A canonical decimal number: digits only, no sign, no leading zero.
fn number<T: std::str::FromStr>(text: &str, what: &str) -> Result<T, StoreError> {
    canonical(text).ok_or_else(|| StoreError::Corrupt(format!("{what}: {text:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver;
    use getriebe_core::example;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A store in a fresh directory, removed again when the guard is dropped.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("getriebe-store-{name}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }

        fn open(&self) -> SqliteStore {
            SqliteStore::open(&self.0.join("getriebe.db"), Profile::Dev).unwrap()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Deploys the example net into `store`; the id of its process version.
    fn deploy_example(store: &mut SqliteStore) -> ProcessId {
        let process = Process::from_net(
            "example",
            &example::net(),
            &example::initial_counts(),
            Description::default(),
        );
        store.deploy(&Bundle::of(vec![process])).unwrap().processes[0].id
    }

    fn create(process: ProcessId) -> Write {
        Write::Create {
            process,
            start: 0,
            data: Data::new(),
        }
    }

    // STORE-001, FIRE-001: a write of a group that fails after it has written is rolled back to its savepoint: the
    // writes after it see the state without it, and the group commits the others.
    #[test]
    fn a_write_that_fails_after_writing_is_rolled_back_to_its_savepoint() {
        let temp = Temp::new("savepoint");
        let mut store = temp.open();
        let net = example::net();
        let p = deploy_example(&mut store);
        store.create(p, 0, &Data::new()).unwrap();
        let instance = store.load(1).unwrap();
        let (transition, binding) = driver::choose(&net, &instance.marking).unwrap();
        let fire = Write::Fire {
            id: 1,
            fire: FireArgs {
                version: 0,
                transition,
                binding,
                effects: vec![],
                writes: Writes::new(),
            },
        };
        let calls = Cell::new(0);
        // The second and the fourth write of the group, a firing and a creation, write everything and then fail.
        let processes = Processes::default();
        let run = |conn: &Connection, w: &Write| {
            calls.set(calls.get() + 1);
            let reply = write_in(conn, &processes, w)?;
            if calls.get() == 2 || calls.get() == 4 {
                return Err(StoreError::Corrupt("refused after writing".to_string()));
            }
            Ok(reply)
        };
        let writes = [create(p), fire.clone(), fire, create(p), create(p)];
        let results = store.group(&writes, run).unwrap();
        assert_eq!(calls.get(), 5, "the group ran once, without falling back");
        assert!(matches!(results[0], Ok(Reply::Created(2))));
        assert!(matches!(results[1], Err(StoreError::Corrupt(_))));
        // The same firing again: the version is still 0.
        assert!(matches!(&results[2], Ok(Reply::Fired(c)) if c.version == 1));
        assert!(matches!(results[3], Err(StoreError::Corrupt(_))));
        // The id of the rolled-back creation is not taken.
        assert!(matches!(results[4], Ok(Reply::Created(3))));
        drop(store);
        let mut store = temp.open();
        assert_eq!(store.instances().unwrap(), vec![1, 2, 3]);
        assert_eq!(store.journal(1).unwrap().len(), 1);
        driver::check(&mut store, 1).unwrap();
    }

    // STORE-001, FIRE-001: when SQLite rolls the transaction of a group back, the writes run again, each in a transaction of its own, with
    // the results they have alone; nothing of the abandoned transaction remains.
    #[test]
    fn a_group_whose_transaction_is_rolled_back_runs_its_writes_alone() {
        let temp = Temp::new("fallback");
        let mut store = temp.open();
        let p = deploy_example(&mut store);
        let processes = Processes::default();
        let calls = Cell::new(0);
        // The second write rolls the whole transaction back, as SQLite may after an I/O error, and fails.
        let run = |conn: &Connection, w: &Write| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                conn.execute_batch("ROLLBACK")?;
                return Err(StoreError::Corrupt("transaction rolled back".to_string()));
            }
            write_in(conn, &processes, w)
        };
        let results = store
            .group(&[create(p), create(p), create(p)], run)
            .unwrap();
        assert_eq!(calls.get(), 5, "two calls in the group, then three alone");
        let ids: Vec<_> = results
            .into_iter()
            .map(|r| match r {
                Ok(Reply::Created(id)) => id,
                other => panic!("expected a creation, got {other:?}"),
            })
            .collect();
        assert_eq!(ids, vec![1, 2, 3]);
        assert!(store.conn.is_autocommit());
        drop(store);
        assert_eq!(temp.open().instances().unwrap(), vec![1, 2, 3]);
    }

    // STORE-013: a version that a write loads inside its own transaction is not kept when that write is rolled back:
    // its id goes to the next deployment, and every load sees that one. Ids are issued as by the model store.
    #[test]
    fn a_rolled_back_deployment_leaves_no_version_behind() {
        let temp = Temp::new("rolled_back_deployment");
        let mut store = temp.open();
        let example = deploy_example(&mut store);
        let bundle = |name: &str| {
            Arc::new(Bundle::of(vec![Process::from_net(
                name,
                &example::net(),
                &example::initial_counts(),
                Description::default(),
            )]))
        };
        let (first, second) = (bundle("first"), bundle("second"));
        let processes = Processes::of_writer(&store.conn).unwrap();
        let calls = Cell::new(0);
        // The first write deploys, loads its version and then fails, so its savepoint is rolled back.
        let run = |conn: &Connection, w: &Write| {
            calls.set(calls.get() + 1);
            let reply = write_in(conn, &processes, w)?;
            if calls.get() == 1 {
                assert_eq!(processes.get(conn, 2).unwrap().version.name, "first");
                return Err(StoreError::Corrupt("refused after writing".to_string()));
            }
            Ok(reply)
        };
        let writes = [
            Write::Deploy { bundle: first },
            Write::Create {
                process: 2,
                start: 0,
                data: Data::new(),
            },
            Write::Deploy { bundle: second },
            Write::Create {
                process: 2,
                start: 0,
                data: Data::new(),
            },
        ];
        let results = store.group(&writes, run).unwrap();
        assert!(matches!(results[1], Err(StoreError::NoProcess(2))));
        assert!(matches!(&results[2], Ok(Reply::Deployed(d)) if d.processes[0].id == 2));
        assert!(matches!(results[3], Ok(Reply::Created(1))));
        processes.refresh(&store.conn).unwrap();
        assert_eq!(
            processes.get(&store.conn, 2).unwrap().version.name,
            "second"
        );
        assert_eq!(store.process(2).unwrap().version.name, "second");
        assert_eq!(store.load(1).unwrap().process, 2);
        assert_eq!(store.process(example).unwrap().version.version, 1);
    }

    // A reader cannot write, and it sees only committed writes.
    #[test]
    fn a_reader_cannot_write() {
        let temp = Temp::new("reader");
        let mut store = temp.open();
        let p = deploy_example(&mut store);
        let mut reader = store.reader().unwrap();
        store.create(p, 0, &Data::new()).unwrap();
        assert_eq!(reader.instances().unwrap(), vec![1]);
        match reader.conn.execute_batch("DELETE FROM token") {
            Err(rusqlite::Error::SqliteFailure(e, _)) => {
                assert_eq!(e.code, rusqlite::ErrorCode::ReadOnly)
            }
            other => panic!("expected a read-only error, got {other:?}"),
        }
        // A write transaction of the store is invisible until it commits.
        let tx = begin(&mut store.conn).unwrap();
        create_in(&tx, &Processes::default(), p, 0, &Data::new()).unwrap();
        assert_eq!(reader.instances().unwrap(), vec![1]);
        tx.commit().unwrap();
        assert_eq!(reader.instances().unwrap(), vec![1, 2]);
        assert_eq!(reader.another().unwrap().instances().unwrap(), vec![1, 2]);
    }

    #[test]
    fn bindings_round_trip() {
        for consumed in [
            vec![],
            vec![vec![]],
            vec![vec![0], vec![], vec![3, 4]],
            vec![vec![], vec![u64::MAX]],
        ] {
            let b = Binding { consumed };
            assert_eq!(decode_binding(&encode_binding(&b)).unwrap(), b);
        }
        assert_eq!(
            encode_binding(&Binding {
                consumed: vec![vec![0], vec![], vec![3, 4]]
            }),
            "[0][][3,4]"
        );
    }

    #[test]
    fn malformed_bindings_are_corrupt() {
        for text in [
            "[",
            "]",
            "[1,]",
            "[01]",
            "[-1]",
            "[1]x",
            "x",
            "[ 1]",
            "[18446744073709551616]",
        ] {
            assert!(
                matches!(decode_binding(text), Err(StoreError::Corrupt(_))),
                "{text}"
            );
        }
    }
}
