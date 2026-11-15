//! The SQLite store: one database file in WAL mode, one writing connection, one transaction per write or one per
//! group of writes (group commit), and reading connections for scans and tools (ADR 0006).

use crate::data::{Data, DataError, DataSchema, Value, Writes};
use crate::profile::{self, Profile};
use crate::store::{
    Accepted, Answer, Attempt, Commit, Effect, EffectSpec, EntryKind, EntryState, FireArgs,
    Instance, InstanceId, OutboxEntry, OutboxId, Outcome, Record, Store, StoreError, Version,
    canonical, check_stored, is_complete, to_stored,
};
use crate::thread::{GroupStore, Reply, Write};
use rusqlite::types::Value as SqlValue;
use rusqlite::{
    Connection, OptionalExtension, Row as SqlRow, Transaction, TransactionBehavior, params,
};
use statur_core::net::{Binding, Id, Marking, Net, Output, Timestamp, Token};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

/// Version of the schema below, kept in `PRAGMA user_version`.
const SCHEMA_VERSION: i64 = 5;

/// The schema.
///
/// - `instance`: `version` is the number of journal records, `next_id` the lowest unused token id, `counts` the
///   initial counts per place, `start` the start time of the instance, and `completed` whether its journal ends with
///   the completion record (FIRE-008).
/// - `token`: the live tokens with their timestamps (NET-008); a token written into an inbox place names the outbox
///   entry it answers (`answers_position`, `answers_index`).
/// - `journal`: the row with `seq = s` moved the instance from version `s - 1` to `s`. It is a firing (`kind =
///   'fire'`: transition and binding), a token written into an inbox place (`kind = 'inbox'`: place, timestamp and
///   the answered outbox entry) or the completion (`kind = 'complete'`, no other column), which is the last record.
/// - `outbox`: one row per request of a committed firing, keyed by the instance, the journal position of the firing
///   and the index of the request (FIRE-009). A timer has its place and deadline; an effect its handler, result and
///   failure place, attempt limit, lease duration, current attempt (0 before the first lease) and the expiry of the
///   current lease. The partial index `outbox_open` serves the outbox scan.
/// - `variable`: the instance data, one row per set variable with its type and value (DATA-001).
/// - `journal_value`: the values a journal record wrote: the writes of a firing, an unset write with type and value
///   both NULL, or the values of an effect result (DATA-004).
/// - `outbox_variable`: per effect entry its input variables (`role = 'input'`) with the copy of their values, type
///   and value both NULL for an unset variable (FIRE-010), and its result variables (`role = 'result'`, FIRE-011).
///
/// A value is stored in an `ANY` column as an integer (`bool` as 0 or 1, `int`), as text or as a blob (`bytes`); its
/// `type` column names its type, and a CHECK keeps both in agreement.
const SCHEMA: &str = "
CREATE TABLE instance (
    id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id >= 1),
    version INTEGER NOT NULL CHECK (version >= 0),
    counts TEXT NOT NULL,
    next_id INTEGER NOT NULL CHECK (next_id >= 0),
    start INTEGER NOT NULL CHECK (start >= 0),
    completed INTEGER NOT NULL CHECK (completed IN (0, 1))
) STRICT;
CREATE TABLE token (
    instance INTEGER NOT NULL REFERENCES instance (id),
    id INTEGER NOT NULL CHECK (id >= 0),
    place INTEGER NOT NULL CHECK (place >= 0),
    time INTEGER NOT NULL CHECK (time >= 0),
    answers_position INTEGER,
    answers_index INTEGER,
    PRIMARY KEY (instance, id),
    CHECK ((answers_position IS NULL) = (answers_index IS NULL)),
    FOREIGN KEY (instance, answers_position, answers_index) REFERENCES outbox (instance, position, idx)
) STRICT, WITHOUT ROWID;
CREATE TABLE journal (
    instance INTEGER NOT NULL REFERENCES instance (id),
    seq INTEGER NOT NULL CHECK (seq >= 1),
    kind TEXT NOT NULL CHECK (kind IN ('fire', 'inbox', 'complete')),
    transition INTEGER CHECK (transition >= 0),
    binding TEXT,
    place INTEGER CHECK (place >= 0),
    time INTEGER CHECK (time >= 0),
    answers_position INTEGER,
    answers_index INTEGER,
    PRIMARY KEY (instance, seq),
    CHECK (CASE kind
        WHEN 'fire' THEN transition IS NOT NULL AND binding IS NOT NULL AND place IS NULL AND time IS NULL
            AND answers_position IS NULL AND answers_index IS NULL
        WHEN 'inbox' THEN transition IS NULL AND binding IS NULL AND place IS NOT NULL AND time IS NOT NULL
            AND answers_position IS NOT NULL AND answers_index IS NOT NULL
        ELSE transition IS NULL AND binding IS NULL AND place IS NULL AND time IS NULL
            AND answers_position IS NULL AND answers_index IS NULL
    END),
    FOREIGN KEY (instance, answers_position, answers_index) REFERENCES outbox (instance, position, idx)
) STRICT, WITHOUT ROWID;
CREATE TABLE outbox (
    instance INTEGER NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 1),
    idx INTEGER NOT NULL CHECK (idx >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('effect', 'timer')),
    state TEXT NOT NULL CHECK (state IN ('open', 'result', 'failed', 'fired')),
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
        WHEN 'timer' THEN state IN ('open', 'fired') AND place IS NOT NULL AND deadline IS NOT NULL
            AND handler IS NULL AND result_place IS NULL AND failure_place IS NULL AND attempt_limit IS NULL
            AND lease_duration IS NULL AND attempt IS NULL AND expiry IS NULL
        ELSE state IN ('open', 'result', 'failed') AND place IS NULL AND deadline IS NULL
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
    type TEXT,
    value ANY,
    PRIMARY KEY (instance, position, idx, role, name),
    FOREIGN KEY (instance, position, idx) REFERENCES outbox (instance, position, idx),
    CHECK (CASE role
        WHEN 'result' THEN type IS NULL AND value IS NULL
        ELSE (type IS NULL) = (value IS NULL)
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
        Ok(SqliteStore {
            conn,
            profile,
            path: path.to_path_buf(),
            stopped: false,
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
    fn create(
        &mut self,
        net: &Net,
        counts: &[usize],
        start: Timestamp,
    ) -> Result<InstanceId, StoreError> {
        self.write(|conn| create_in(conn, net, counts, start))
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        read_instances(self.reads()?)
    }

    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        read_load(self.reads()?, net, id)
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        read_journal(self.reads()?, id)
    }

    fn fire(
        &mut self,
        net: &Net,
        schema: &DataSchema,
        id: InstanceId,
        fire: &FireArgs,
    ) -> Result<Commit, StoreError> {
        self.write(|conn| fire_in(conn, net, schema, id, fire))
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        self.write(|conn| lease_in(conn, entry, attempt, now))
    }

    fn answer(
        &mut self,
        net: &Net,
        schema: &DataSchema,
        entry: OutboxId,
        answer: Answer,
    ) -> Result<Accepted, StoreError> {
        self.write(|conn| answer_in(conn, net, schema, entry, &answer))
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
        self.group(writes, write_in)
    }
}

impl SqliteStore {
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

    /// As `Store::load`.
    pub fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        read_load(&mut self.conn, net, id)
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

fn read_load(conn: &mut Connection, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
    let tx = read_tx(conn)?;
    let row = read_instance(&tx, id)?;
    let (marking, answers) = read_marking(&tx, net, &row)?;
    let data = read_data(&tx, row.stored_id)?;
    tx.finish()?;
    Ok(Instance {
        id,
        version: row.version,
        counts: row.counts,
        marking,
        answers,
        data,
        completed: row.completed,
    })
}

fn read_journal(conn: &mut Connection, id: InstanceId) -> Result<Vec<Record>, StoreError> {
    let tx = read_tx(conn)?;
    let row = read_instance(&tx, id)?;
    let mut stmt = tx.prepare(
        "SELECT seq, kind, transition, binding, place, time, answers_position, answers_index
         FROM journal WHERE instance = ?1 ORDER BY seq",
    )?;
    let rows = stmt
        .query_map([row.stored_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, Option<i64>>(7)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    let mut values = read_journal_values(&tx, row.stored_id)?;
    tx.finish()?;
    let mut journal = Vec::with_capacity(rows.len());
    for (i, (seq, kind, transition, binding, place, time, position, index)) in
        rows.into_iter().enumerate()
    {
        if unsigned(seq, "journal seq")? != i as u64 + 1 {
            return Err(StoreError::Corrupt(format!(
                "journal of instance {id} has seq {seq} at position {}",
                i + 1
            )));
        }
        let written = values.remove(&seq).unwrap_or_default();
        let unset = written.values().any(Option::is_none);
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
            ("inbox", None, None, Some(place), Some(time)) if !unset => Record::Inbox {
                place: index_of(place, "place")?,
                time: unsigned(time, "journal time")?,
                answers: answered(id, position, index)?.ok_or_else(|| {
                    StoreError::Corrupt(format!(
                        "journal record {seq} of instance {id} answers no entry"
                    ))
                })?,
                values: written
                    .into_iter()
                    .map(|(n, v)| v.map(|v| (n, v)))
                    .collect::<Option<Data>>()
                    .ok_or_else(|| {
                        StoreError::Corrupt(format!(
                            "journal record {seq} of instance {id} unsets a variable"
                        ))
                    })?,
            },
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
fn write_in(conn: &Connection, w: &Write) -> Result<Reply, StoreError> {
    match w {
        Write::Create { net, counts, start } => {
            create_in(conn, net, counts, *start).map(Reply::Created)
        }
        Write::Fire {
            net,
            schema,
            id,
            fire,
        } => fire_in(conn, net, schema, *id, fire).map(Reply::Fired),
        Write::Lease {
            entry,
            attempt,
            now,
        } => lease_in(conn, *entry, *attempt, *now).map(Reply::Leased),
        Write::Answer {
            net,
            schema,
            entry,
            answer,
        } => answer_in(conn, net, schema, *entry, answer).map(Reply::Accepted),
    }
}

fn create_in(
    conn: &Connection,
    net: &Net,
    counts: &[usize],
    start: Timestamp,
) -> Result<InstanceId, StoreError> {
    let marking = Marking::initial(net, counts, start)?;
    check_stored(marking.next_id())?;
    // `AUTOINCREMENT` issues ids in increasing order and never reuses one that was committed (FIRE-009).
    conn.execute(
        "INSERT INTO instance (version, counts, next_id, start, completed) VALUES (0, ?1, ?2, ?3, 0)",
        params![
            encode_counts(counts),
            to_stored(marking.next_id())?,
            to_stored(start)?
        ],
    )?;
    let id = conn.last_insert_rowid();
    insert_tokens(conn, id, marking.token_slice())?;
    // FIRE-008, STORE-011: an instance that starts complete is completed by its creation.
    if is_complete(net, &marking, false) {
        complete_in(conn, id, 1)?;
    }
    Ok(id as InstanceId)
}

fn fire_in(
    tx: &Connection,
    net: &Net,
    schema: &DataSchema,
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
    let (mut marking, _) = read_marking(tx, net, &row)?;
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
    // FIRE-008, STORE-011: whether the firing leaves the instance complete. A firing closes no entry, so the open
    // entries after it are those before it and those it creates.
    let completes = entries.is_empty()
        && marking.token_slice().is_empty()
        && is_complete(net, &marking, has_open_entry(tx, instance)?);
    let completion = if completes {
        Some(to_stored(
            new_version.checked_add(1).ok_or(StoreError::OutOfRange)?,
        )?)
    } else {
        None
    };
    // FIRE-002: consume, produce, instance data, journal, outbox, version.
    {
        let mut delete = tx.prepare("DELETE FROM token WHERE instance = ?1 AND id = ?2")?;
        for token_id in consumed.consumed.iter().flatten() {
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
    set_version(tx, &row, stored_version, marking.next_id())?;
    if let Some(seq) = completion {
        complete_in(tx, instance, seq)?;
    }
    Ok(Commit {
        version: new_version,
        firing,
        entries,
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
    net: &Net,
    schema: &DataSchema,
    entry: OutboxId,
    answer: &Answer,
) -> Result<Accepted, StoreError> {
    if let Answer::Result { time, .. } | Answer::Failure { time, .. } = answer {
        check_stored(*time)?;
    }
    let current = read_entry(tx, entry)?;
    let (place, time, outcome) = answered_by(&current, answer)?;
    let row = read_instance(tx, entry.instance)?;
    let (mut marking, _) = read_marking(tx, net, &row)?;
    let write = marking.write_inbox(net, place, time)?;
    check_stored(marking.next_id())?;
    let new_version = row.version.checked_add(1).ok_or(StoreError::OutOfRange)?;
    let stored_version = to_stored(new_version)?;
    let key = entry_key(entry)?;
    let (values, results): (Writes, _) = match (answer, &current.kind) {
        (Answer::Result { values, .. }, EntryKind::Effect(effect)) => (
            values
                .iter()
                .map(|(n, v)| (n.clone(), Some(v.clone())))
                .collect(),
            Some(&effect.results),
        ),
        _ => (Writes::new(), None),
    };
    let data = read_data(tx, row.stored_id)?;
    check_writes(schema, &data, &values, results).map_err(StoreError::Data)?;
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

/// The instance row, decoded.
struct Row {
    /// The instance id as stored.
    stored_id: i64,
    version: Version,
    counts: Vec<usize>,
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
            "SELECT version, counts, next_id, start, completed FROM instance WHERE id = ?1",
            [stored_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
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
        counts: decode_counts(&row.1)?,
        next: unsigned(row.2, "next id")?,
        start: unsigned(row.3, "start time")?,
        completed: row.4,
    })
}

/// The marking of the instance in `row`, checked by `Marking::from_parts`, and the entries its inbox tokens answer.
fn read_marking(
    conn: &Connection,
    net: &Net,
    row: &Row,
) -> Result<(Marking, Vec<(Id, OutboxId)>), StoreError> {
    if row.counts.len() != net.places() {
        return Err(StoreError::WrongNet);
    }
    let mut stmt = conn.prepare(
        "SELECT id, place, time, answers_position, answers_index FROM token WHERE instance = ?1 ORDER BY id",
    )?;
    let rows = stmt
        .query_map([row.stored_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let instance = unsigned(row.stored_id, "instance id")?;
    let mut tokens = Vec::with_capacity(rows.len());
    let mut answers = Vec::new();
    for (id, place, time, position, index) in rows {
        let id = unsigned(id, "token id")?;
        tokens.push(Token {
            id,
            place: index_of(place, "place")?,
            time: unsigned(time, "token time")?,
        });
        if let Some(entry) = answered(instance, position, index)? {
            answers.push((id, entry));
        }
    }
    Ok((
        Marking::from_parts(net, tokens, row.start, row.next)?,
        answers,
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
        "SELECT role, name, type, value FROM outbox_variable
         WHERE instance = ?1 AND position = ?2 AND idx = ?3 ORDER BY role, name",
    )?;
    let rows = stmt
        .query_map(params![key.0, key.1, key.2], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, SqlValue>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (role, name, ty, value) in rows {
        match (role.as_str(), ty, value) {
            ("input", None, SqlValue::Null) => {
                effect.inputs.insert(name, None);
            }
            ("input", Some(ty), value) => {
                effect.inputs.insert(name, Some(decode_value(&ty, value)?));
            }
            ("result", None, SqlValue::Null) => {
                effect.results.insert(name);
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
                    results: BTreeSet::new(),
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
                "INSERT INTO outbox_variable (instance, position, idx, role, name, type, value)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for (name, value) in &e.inputs {
                let (ty, value) = match value {
                    Some(v) => {
                        let (ty, value) = encode_value(v);
                        (Some(ty), value)
                    }
                    None => (None, SqlValue::Null),
                };
                insert.execute(params![key.0, key.1, key.2, "input", name, ty, value])?;
            }
            for name in &e.results {
                insert.execute(params![
                    key.0,
                    key.1,
                    key.2,
                    "result",
                    name,
                    None::<&str>,
                    SqlValue::Null
                ])?;
            }
            1
        }
    };
    Ok(())
}

// ---- Instance data ----

/// The instance data of the instance stored as `instance`.
fn read_data(conn: &Connection, instance: i64) -> Result<Data, StoreError> {
    let mut stmt =
        conn.prepare("SELECT name, type, value FROM variable WHERE instance = ?1 ORDER BY name")?;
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
            .iter()
            .chain(&s.results)
            .any(|n| !schema.variables.contains_key(n))
    };
    if wanted != effects.len()
        || effects
            .iter()
            .any(|s| s.attempt_limit == 0 || undeclared(s))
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
                    inputs: spec
                        .inputs
                        .iter()
                        .map(|n| (n.clone(), data.get(n).cloned()))
                        .collect(),
                    results: spec.results.clone(),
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

/// Whether `writes` pass the check of DATA-002 against the instance data `data`; for an effect result, `results` are
/// the result variables of its request (FIRE-011). Keeps the sum of the sizes as it goes; an unset write takes the
/// size of the old value off it.
fn check_writes(
    schema: &DataSchema,
    data: &Data,
    writes: &Writes,
    results: Option<&BTreeSet<String>>,
) -> Result<(), DataError> {
    let mut total: usize = data.values().map(Value::size).sum();
    for (name, value) in writes {
        if let Some(results) = results
            && !results.contains(name)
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

// ---- Encoding of counts and bindings ----

/// Counts as decimal numbers separated by `,`; the empty text is the empty list.
fn encode_counts(counts: &[usize]) -> String {
    counts
        .iter()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn decode_counts(text: &str) -> Result<Vec<usize>, StoreError> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    text.split(',').map(|c| number(c, "counts")).collect()
}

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
    use statur_core::example;
    use std::cell::Cell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A store in a fresh directory, removed again when the guard is dropped.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("statur-store-{name}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }

        fn open(&self) -> SqliteStore {
            SqliteStore::open(&self.0.join("statur.db"), Profile::Dev).unwrap()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn create(net: &Arc<Net>) -> Write {
        Write::Create {
            net: Arc::clone(net),
            counts: example::initial_counts(),
            start: 0,
        }
    }

    // STORE-001, FIRE-001: a write of a group that fails after it has written is rolled back to its savepoint: the
    // writes after it see the state without it, and the group commits the others.
    #[test]
    fn a_write_that_fails_after_writing_is_rolled_back_to_its_savepoint() {
        let temp = Temp::new("savepoint");
        let mut store = temp.open();
        let net = Arc::new(example::net());
        let schema = Arc::new(DataSchema::default());
        store.create(&net, &example::initial_counts(), 0).unwrap();
        let instance = store.load(&net, 1).unwrap();
        let (transition, binding) = driver::choose(&net, &instance.marking).unwrap();
        let fire = Write::Fire {
            net: Arc::clone(&net),
            schema,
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
        let run = |conn: &Connection, w: &Write| {
            calls.set(calls.get() + 1);
            let reply = write_in(conn, w)?;
            if calls.get() == 2 || calls.get() == 4 {
                return Err(StoreError::Corrupt("refused after writing".to_string()));
            }
            Ok(reply)
        };
        let writes = [create(&net), fire.clone(), fire, create(&net), create(&net)];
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
        driver::check(&mut store, &net, &driver::Description::default(), 1).unwrap();
    }

    // STORE-001, FIRE-001: when SQLite rolls the transaction of a group back, the writes run again, each in a transaction of its own, with
    // the results they have alone; nothing of the abandoned transaction remains.
    #[test]
    fn a_group_whose_transaction_is_rolled_back_runs_its_writes_alone() {
        let temp = Temp::new("fallback");
        let mut store = temp.open();
        let net = Arc::new(example::net());
        let calls = Cell::new(0);
        // The second write rolls the whole transaction back, as SQLite may after an I/O error, and fails.
        let run = |conn: &Connection, w: &Write| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                conn.execute_batch("ROLLBACK")?;
                return Err(StoreError::Corrupt("transaction rolled back".to_string()));
            }
            write_in(conn, w)
        };
        let results = store
            .group(&[create(&net), create(&net), create(&net)], run)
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

    // A reader cannot write, and it sees only committed writes.
    #[test]
    fn a_reader_cannot_write() {
        let temp = Temp::new("reader");
        let mut store = temp.open();
        let net = example::net();
        let mut reader = store.reader().unwrap();
        store.create(&net, &example::initial_counts(), 0).unwrap();
        assert_eq!(reader.instances().unwrap(), vec![1]);
        match reader.conn.execute_batch("DELETE FROM token") {
            Err(rusqlite::Error::SqliteFailure(e, _)) => {
                assert_eq!(e.code, rusqlite::ErrorCode::ReadOnly)
            }
            other => panic!("expected a read-only error, got {other:?}"),
        }
        // A write transaction of the store is invisible until it commits.
        let tx = begin(&mut store.conn).unwrap();
        create_in(&tx, &net, &example::initial_counts(), 0).unwrap();
        assert_eq!(reader.instances().unwrap(), vec![1]);
        tx.commit().unwrap();
        assert_eq!(reader.instances().unwrap(), vec![1, 2]);
        assert_eq!(reader.another().unwrap().instances().unwrap(), vec![1, 2]);
    }

    #[test]
    fn bindings_and_counts_round_trip() {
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
        for counts in [vec![], vec![0], vec![1, 0, 7]] {
            assert_eq!(decode_counts(&encode_counts(&counts)).unwrap(), counts);
        }
    }

    #[test]
    fn malformed_bindings_and_counts_are_corrupt() {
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
        for text in [",", "1,", "+1", "1, 2"] {
            assert!(
                matches!(decode_counts(text), Err(StoreError::Corrupt(_))),
                "{text}"
            );
        }
    }
}
