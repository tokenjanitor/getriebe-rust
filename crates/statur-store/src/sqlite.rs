//! The SQLite store: one database file in WAL mode, one writing connection, one transaction per write (ADR 0006).

use crate::profile::{self, Profile};
use crate::store::{
    Accepted, Answer, Attempt, Commit, Effect, EffectSpec, EntryKind, EntryState, FireArgs,
    Instance, InstanceId, OutboxEntry, OutboxId, Outcome, Record, Store, StoreError, Version,
    canonical, check_stored, to_stored,
};
use rusqlite::{
    Connection, OptionalExtension, Row as SqlRow, Transaction, TransactionBehavior, params,
};
use statur_core::net::{Binding, Id, Marking, Net, Output, Timestamp, Token};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

/// Version of the schema below, kept in `PRAGMA user_version`.
const SCHEMA_VERSION: i64 = 3;

/// The schema.
///
/// - `instance`: `version` is the number of journal records, `next_id` the lowest unused token id, `counts` the
///   initial counts per place and `start` the start time of the instance.
/// - `token`: the live tokens with their timestamps (NET-008); a token written into an inbox place names the outbox
///   entry it answers (`answers_position`, `answers_index`).
/// - `journal`: the row with `seq = s` moved the instance from version `s - 1` to `s`. It is a firing (`kind =
///   'fire'`: transition and binding) or a token written into an inbox place (`kind = 'inbox'`: place, timestamp and
///   the answered outbox entry).
/// - `outbox`: one row per request of a committed firing, keyed by the instance, the journal position of the firing
///   and the index of the request (FIRE-009). A timer has its place and deadline; an effect its handler, result and
///   failure place, attempt limit, lease duration, current attempt (0 before the first lease) and the expiry of the
///   current lease. The partial index `outbox_open` serves the outbox scan.
const SCHEMA: &str = "
CREATE TABLE instance (
    id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id >= 1),
    version INTEGER NOT NULL CHECK (version >= 0),
    counts TEXT NOT NULL,
    next_id INTEGER NOT NULL CHECK (next_id >= 0),
    start INTEGER NOT NULL CHECK (start >= 0)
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
    kind TEXT NOT NULL CHECK (kind IN ('fire', 'inbox')),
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
        ELSE transition IS NULL AND binding IS NULL AND place IS NOT NULL AND time IS NOT NULL
            AND answers_position IS NOT NULL AND answers_index IS NOT NULL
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

    /// A read transaction: everything read in it belongs to the same commit.
    fn read(&mut self) -> Result<Transaction<'_>, StoreError> {
        self.running()?;
        Ok(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Deferred)?)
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
        self.running()?;
        let marking = Marking::initial(net, counts, start)?;
        check_stored(marking.next_id())?;
        let tx = begin(&mut self.conn)?;
        // `AUTOINCREMENT` issues ids in increasing order and never reuses one (FIRE-009).
        tx.execute(
            "INSERT INTO instance (version, counts, next_id, start) VALUES (0, ?1, ?2, ?3)",
            params![
                encode_counts(counts),
                to_stored(marking.next_id())?,
                to_stored(start)?
            ],
        )?;
        let id = tx.last_insert_rowid();
        insert_tokens(&tx, id, marking.token_slice())?;
        Self::commit(&mut self.stopped, tx)?;
        Ok(id as InstanceId)
    }

    fn instances(&mut self) -> Result<Vec<InstanceId>, StoreError> {
        self.running()?;
        let mut stmt = self.conn.prepare("SELECT id FROM instance ORDER BY id")?;
        let ids = stmt
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        ids.into_iter()
            .map(|id| unsigned(id, "instance id"))
            .collect()
    }

    fn load(&mut self, net: &Net, id: InstanceId) -> Result<Instance, StoreError> {
        let tx = self.read()?;
        let row = read_instance(&tx, id)?;
        let (marking, answers) = read_marking(&tx, net, &row)?;
        tx.finish()?;
        Ok(Instance {
            id,
            version: row.version,
            counts: row.counts,
            marking,
            answers,
        })
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<Record>, StoreError> {
        let tx = self.read()?;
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
            let record = match (kind.as_str(), transition, binding, place, time) {
                ("fire", Some(transition), Some(binding), None, None) => Record::Fire {
                    transition: index_of(transition, "transition")?,
                    binding: decode_binding(&binding)?,
                },
                ("inbox", None, None, Some(place), Some(time)) => Record::Inbox {
                    place: index_of(place, "place")?,
                    time: unsigned(time, "journal time")?,
                    answers: answered(id, position, index)?.ok_or_else(|| {
                        StoreError::Corrupt(format!(
                            "journal record {seq} of instance {id} answers no entry"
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
        Ok(journal)
    }

    fn fire(&mut self, net: &Net, id: InstanceId, fire: &FireArgs) -> Result<Commit, StoreError> {
        let (version, t) = (fire.version, fire.transition);
        self.running()?;
        // FIRE-001: everything below runs in one write transaction; an early return drops `tx` and rolls it back.
        let tx = begin(&mut self.conn)?;
        let row = read_instance(&tx, id)?;
        // STORE-003: the version check, inside the transaction that writes.
        if row.version != version {
            return Err(StoreError::Stale {
                expected: version,
                actual: row.version,
            });
        }
        let (mut marking, _) = read_marking(&tx, net, &row)?;
        let consumed = &fire.binding;
        let firing = marking.fire(net, t, consumed.clone())?;
        check_stored(marking.next_id())?;
        let new_version = version.checked_add(1).ok_or(StoreError::OutOfRange)?;
        let entries = new_entries(id, new_version, &firing.outputs, &fire.effects)?;
        let stored_version = to_stored(new_version)?;
        let instance = row.stored_id;
        // FIRE-002 without the instance data: consume, produce, journal, outbox, version.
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
        insert_tokens(&tx, instance, &firing.produced)?;
        tx.execute(
            "INSERT INTO journal (instance, seq, kind, transition, binding) VALUES (?1, ?2, 'fire', ?3, ?4)",
            params![
                instance,
                stored_version,
                to_stored(t as u64)?,
                encode_binding(consumed)
            ],
        )?;
        for entry in &entries {
            insert_entry(&tx, entry)?;
        }
        set_version(&tx, &row, stored_version, marking.next_id())?;
        Self::commit(&mut self.stopped, tx)?;
        Ok(Commit {
            version: new_version,
            firing,
            entries,
        })
    }

    fn lease(
        &mut self,
        entry: OutboxId,
        attempt: Attempt,
        now: Timestamp,
    ) -> Result<OutboxEntry, StoreError> {
        self.running()?;
        check_stored(now)?;
        let tx = begin(&mut self.conn)?;
        let current = read_entry(&tx, entry)?;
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
        Self::commit(&mut self.stopped, tx)?;
        Ok(leased)
    }

    fn answer(
        &mut self,
        net: &Net,
        entry: OutboxId,
        answer: Answer,
    ) -> Result<Accepted, StoreError> {
        self.running()?;
        if let Answer::Result { time, .. } | Answer::Failure { time, .. } = answer {
            check_stored(time)?;
        }
        let tx = begin(&mut self.conn)?;
        let current = read_entry(&tx, entry)?;
        let (place, time, outcome) = answered_by(&current, answer)?;
        let row = read_instance(&tx, entry.instance)?;
        let (mut marking, _) = read_marking(&tx, net, &row)?;
        let write = marking.write_inbox(net, place, time)?;
        check_stored(marking.next_id())?;
        let new_version = row.version.checked_add(1).ok_or(StoreError::OutOfRange)?;
        let stored_version = to_stored(new_version)?;
        let key = entry_key(entry)?;
        // STORE-010: token, journal record, version and the closing of the entry in one transaction.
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
        set_version(&tx, &row, stored_version, marking.next_id())?;
        // The conditional close: `answered_by` has checked the same conditions on the row read above.
        let attempt = match (&current.kind, answer) {
            (
                EntryKind::Effect(_),
                Answer::Result { attempt, .. } | Answer::Failure { attempt, .. },
            ) => Some(i64::from(attempt)),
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
        Self::commit(&mut self.stopped, tx)?;
        Ok(Accepted {
            version: new_version,
            token: write.token,
        })
    }

    fn outbox(&mut self, id: InstanceId) -> Result<Vec<OutboxEntry>, StoreError> {
        let tx = self.read()?;
        let row = read_instance(&tx, id)?;
        let entries = read_entries(
            &tx,
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM outbox WHERE instance = ?1 ORDER BY position, idx"
            ),
            params![row.stored_id],
        )?;
        tx.finish()?;
        Ok(entries)
    }

    fn open_entries(&mut self) -> Result<Vec<OutboxEntry>, StoreError> {
        let tx = self.read()?;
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
}

/// The instance row, decoded.
struct Row {
    /// The instance id as stored.
    stored_id: i64,
    version: Version,
    counts: Vec<usize>,
    next: Id,
    start: Timestamp,
}

fn read_instance(conn: &Connection, id: InstanceId) -> Result<Row, StoreError> {
    let Ok(stored_id) = to_stored(id) else {
        return Err(StoreError::NoInstance(id));
    };
    let row = conn
        .query_row(
            "SELECT version, counts, next_id, start FROM instance WHERE id = ?1",
            [stored_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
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
    rows.into_iter().map(|r| r?.decode()).collect()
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
        EntryKind::Effect(e) => conn.execute(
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
        )?,
    };
    Ok(())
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

/// The outbox entries that a firing of instance `id`, producing version `position`, creates from its outputs: one per
/// output, open, effects at attempt 0. `effects` holds one spec per effect output, in order.
fn new_entries(
    id: InstanceId,
    position: Version,
    outputs: &[Output],
    effects: &[EffectSpec],
) -> Result<Vec<OutboxEntry>, StoreError> {
    let wanted = outputs
        .iter()
        .filter(|o| matches!(o, Output::Effect { .. }))
        .count();
    if wanted != effects.len() || effects.iter().any(|s| s.attempt_limit == 0) {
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
    answer: Answer,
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
        (EntryKind::Effect(effect), Answer::Result { attempt, time })
        | (EntryKind::Effect(effect), Answer::Failure { attempt, time }) => {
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
