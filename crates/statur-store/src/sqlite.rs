//! The SQLite store: one database file in WAL mode, one writing connection, one transaction per firing (ADR 0006).

use crate::profile::{self, Profile};
use crate::store::{
    Commit, Instance, InstanceId, Store, StoreError, Version, check_ids_storable, to_stored,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use statur_core::net::{Binding, Id, JournalEntry, Marking, Net, Timestamp, Token};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

/// Version of the schema below, kept in `PRAGMA user_version`.
const SCHEMA_VERSION: i64 = 2;

/// The schema. `instance.version` is the number of committed firings and `instance.next_id` the lowest unused token
/// id; `instance.counts` holds the initial counts per place and `instance.start` the start time of the instance.
/// `token.time` is the timestamp of a token (NET-008). A journal row with `seq = s` is the firing that moved the
/// instance from version `s - 1` to `s`.
const SCHEMA: &str = "
CREATE TABLE instance (
    id INTEGER PRIMARY KEY CHECK (id >= 1),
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
    PRIMARY KEY (instance, id)
) STRICT, WITHOUT ROWID;
CREATE TABLE journal (
    instance INTEGER NOT NULL REFERENCES instance (id),
    seq INTEGER NOT NULL CHECK (seq >= 1),
    transition INTEGER NOT NULL CHECK (transition >= 0),
    binding TEXT NOT NULL,
    PRIMARY KEY (instance, seq)
) STRICT, WITHOUT ROWID;
";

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
        let path = &canonical(path)?;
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
            StoreError::Sqlite(e)
        })
    }
}

/// The canonical form of `path`: of the file if it exists, else of its directory joined with the file name.
fn canonical(path: &Path) -> Result<PathBuf, StoreError> {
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
        check_ids_storable(marking.next_id())?;
        let tx = begin(&mut self.conn)?;
        let id: i64 = tx.query_row("SELECT coalesce(max(id), 0) + 1 FROM instance", [], |r| {
            r.get(0)
        })?;
        tx.execute(
            "INSERT INTO instance (id, version, counts, next_id, start) VALUES (?1, 0, ?2, ?3, ?4)",
            params![
                id,
                encode_counts(counts),
                to_stored(marking.next_id())?,
                to_stored(start)?
            ],
        )?;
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
        self.running()?;
        // One read transaction, so that instance row and tokens belong to the same commit.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Deferred)?;
        let row = read_instance(&tx, id)?;
        let marking = read_marking(&tx, net, &row)?;
        tx.finish()?;
        Ok(Instance {
            id,
            version: row.version,
            counts: row.counts,
            marking,
        })
    }

    fn journal(&mut self, id: InstanceId) -> Result<Vec<JournalEntry>, StoreError> {
        self.running()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Deferred)?;
        read_instance(&tx, id)?;
        let mut stmt = tx.prepare(
            "SELECT seq, transition, binding FROM journal WHERE instance = ?1 ORDER BY seq",
        )?;
        let rows = stmt
            .query_map([to_stored(id)?], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        tx.finish()?;
        let mut journal = Vec::with_capacity(rows.len());
        for (i, (seq, transition, binding)) in rows.into_iter().enumerate() {
            if unsigned(seq, "journal seq")? != i as u64 + 1 {
                return Err(StoreError::Corrupt(format!(
                    "journal of instance {id} has seq {seq} at position {}",
                    i + 1
                )));
            }
            journal.push(JournalEntry::Fire {
                transition: index(transition, "transition")?,
                binding: decode_binding(&binding)?,
            });
        }
        Ok(journal)
    }

    fn fire(
        &mut self,
        net: &Net,
        id: InstanceId,
        version: Version,
        t: usize,
        binding: Binding,
    ) -> Result<Commit, StoreError> {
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
        let mut marking = read_marking(&tx, net, &row)?;
        let firing = marking.fire(net, t, binding)?;
        let JournalEntry::Fire { binding, .. } = &firing.entry else {
            unreachable!("a firing has a firing entry")
        };
        check_ids_storable(marking.next_id())?;
        let new_version = version.checked_add(1).ok_or(StoreError::OutOfRange)?;
        let instance = row.stored_id;
        // Consume, produce, journal, version: the part of FIRE-002 the store has so far. The outputs of the firing
        // are not stored yet (no outbox, no instance data).
        {
            let mut delete = tx.prepare("DELETE FROM token WHERE instance = ?1 AND id = ?2")?;
            for token_id in binding.consumed.iter().flatten() {
                if delete.execute(params![instance, to_stored(*token_id)?])? != 1 {
                    return Err(StoreError::Corrupt(format!(
                        "token {token_id} of instance {id} vanished during the firing"
                    )));
                }
            }
        }
        insert_tokens(&tx, instance, &firing.produced)?;
        tx.execute(
            "INSERT INTO journal (instance, seq, transition, binding) VALUES (?1, ?2, ?3, ?4)",
            params![
                instance,
                to_stored(new_version)?,
                to_stored(t as u64)?,
                encode_binding(binding)
            ],
        )?;
        let updated = tx.execute(
            "UPDATE instance SET version = ?1, next_id = ?2 WHERE id = ?3 AND version = ?4",
            params![
                to_stored(new_version)?,
                to_stored(marking.next_id())?,
                instance,
                to_stored(version)?
            ],
        )?;
        if updated != 1 {
            return Err(StoreError::Corrupt(format!(
                "instance {id} changed during the firing"
            )));
        }
        Self::commit(&mut self.stopped, tx)?;
        Ok(Commit {
            version: new_version,
            firing,
        })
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

/// The marking of the instance in `row`, checked by `Marking::from_parts`.
fn read_marking(conn: &Connection, net: &Net, row: &Row) -> Result<Marking, StoreError> {
    if row.counts.len() != net.places() {
        return Err(StoreError::WrongNet);
    }
    let mut stmt =
        conn.prepare("SELECT id, place, time FROM token WHERE instance = ?1 ORDER BY id")?;
    let rows = stmt
        .query_map([row.stored_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut tokens = Vec::with_capacity(rows.len());
    for (id, place, time) in rows {
        tokens.push(Token {
            id: unsigned(id, "token id")?,
            place: index(place, "place")?,
            time: unsigned(time, "token time")?,
        });
    }
    Ok(Marking::from_parts(net, tokens, row.start, row.next)?)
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

fn unsigned(v: i64, what: &str) -> Result<u64, StoreError> {
    u64::try_from(v).map_err(|_| StoreError::Corrupt(format!("negative {what} {v}")))
}

fn index(v: i64, what: &str) -> Result<usize, StoreError> {
    usize::try_from(v).map_err(|_| StoreError::Corrupt(format!("{what} {v} out of range")))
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
    let canonical = !text.is_empty()
        && text.bytes().all(|c| c.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    if !canonical {
        return Err(StoreError::Corrupt(format!("{what}: {text:?}")));
    }
    text.parse()
        .map_err(|_| StoreError::Corrupt(format!("{what}: {text:?}")))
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
