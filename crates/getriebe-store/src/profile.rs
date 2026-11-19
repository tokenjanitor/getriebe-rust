//! Durability profiles, and the one place in the code that opens SQLite connections (ADR 0006).

use crate::store::StoreError;
use rusqlite::Connection;
use rusqlite::types::Value;
use std::path::Path;

/// The durability profile of a store. `Durable` is the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    /// A committed transaction survives a process crash, an operating system crash and a power loss, provided the
    /// storage device honours flushes (STORE-002, STORE-007).
    #[default]
    Durable,
    /// A committed transaction survives a process crash, but the last commits may roll back after a power loss.
    /// Atomicity and isolation are unchanged.
    Dev,
}

/// A pragma of a profile: its name, the value that sets it, and the value it reads back as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pragma {
    pub name: &'static str,
    pub set: &'static str,
    pub reads: &'static str,
}

const fn pragma(name: &'static str, set: &'static str, reads: &'static str) -> Pragma {
    Pragma { name, set, reads }
}

/// On macOS a plain `fsync` does not flush the drive cache; `fullfsync` makes SQLite use `F_FULLFSYNC`.
const FULLFSYNC: bool = cfg!(target_vendor = "apple");

const DURABLE: [Pragma; 5] = [
    pragma("journal_mode", "WAL", "wal"),
    pragma("synchronous", "FULL", "2"),
    if FULLFSYNC {
        pragma("fullfsync", "ON", "1")
    } else {
        pragma("fullfsync", "OFF", "0")
    },
    if FULLFSYNC {
        pragma("checkpoint_fullfsync", "ON", "1")
    } else {
        pragma("checkpoint_fullfsync", "OFF", "0")
    },
    pragma("foreign_keys", "ON", "1"),
];

const DEV: [Pragma; 5] = [
    pragma("journal_mode", "WAL", "wal"),
    pragma("synchronous", "NORMAL", "1"),
    pragma("fullfsync", "OFF", "0"),
    pragma("checkpoint_fullfsync", "OFF", "0"),
    pragma("foreign_keys", "ON", "1"),
];

impl Profile {
    /// The pragmas the profile sets on every connection, with the values they must read back as.
    pub fn pragmas(self) -> &'static [Pragma] {
        match self {
            Profile::Durable => &DURABLE,
            Profile::Dev => &DEV,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Profile::Durable => "durable",
            Profile::Dev => "dev",
        }
    }
}

/// Opens a connection to the database at `path` and sets the pragmas of `profile`. Reads every pragma back and
/// refuses the connection if one differs from the profile (STORE-006). Every connection of the crate is opened here.
pub(crate) fn open_connection(path: &Path, profile: Profile) -> Result<Connection, StoreError> {
    let conn = Connection::open(path)?;
    for p in profile.pragmas() {
        // `journal_mode` answers with the new mode; the other pragmas answer with nothing. `query` handles both.
        // The names and values are constants of this module, not input.
        let mut stmt = conn.prepare(&format!("PRAGMA {} = {}", p.name, p.set))?;
        let mut rows = stmt.query([])?;
        while rows.next()?.is_some() {}
    }
    if let Some((pragma, expected, actual)) = mismatch(&conn, profile)? {
        return Err(StoreError::Profile {
            pragma,
            expected,
            actual,
        });
    }
    Ok(conn)
}

/// Opens a reading connection to the database at `path`: a connection of `profile` that cannot write
/// (`query_only`), so that only the store's writing connection changes the database.
pub(crate) fn open_reader(path: &Path, profile: Profile) -> Result<Connection, StoreError> {
    let conn = open_connection(path, profile)?;
    conn.execute_batch("PRAGMA query_only = ON")?;
    let on: i64 = conn.query_row("PRAGMA query_only", [], |r| r.get(0))?;
    if on != 1 {
        return Err(StoreError::Profile {
            pragma: "query_only",
            expected: "1",
            actual: on.to_string(),
        });
    }
    Ok(conn)
}

/// The effective value of every pragma of `profile` on `conn`, as text; `None` if the pragma reads back nothing.
pub(crate) fn effective(
    conn: &Connection,
    profile: Profile,
) -> Result<Vec<(&'static str, Option<String>)>, StoreError> {
    let mut out = Vec::new();
    for p in profile.pragmas() {
        let value: Option<Value> = conn
            .query_row(&format!("PRAGMA {}", p.name), [], |r| r.get(0))
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        let text = value.map(|v| match v {
            Value::Integer(i) => i.to_string(),
            Value::Text(s) => s.to_lowercase(),
            other => format!("{other:?}"),
        });
        out.push((p.name, text));
    }
    Ok(out)
}

/// The first pragma of `profile` whose effective value on `conn` differs from the profile.
fn mismatch(
    conn: &Connection,
    profile: Profile,
) -> Result<Option<(&'static str, &'static str, String)>, StoreError> {
    let values = effective(conn, profile)?;
    for (p, (_, actual)) in profile.pragmas().iter().zip(values) {
        if actual.as_deref() != Some(p.reads) {
            return Ok(Some((
                p.name,
                p.reads,
                actual.unwrap_or_else(|| "nothing".to_string()),
            )));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    // STORE-006: an in-memory database cannot run in WAL mode; the read-back notices it and the open is refused.
    #[test]
    fn a_pragma_that_does_not_take_effect_refuses_the_connection() {
        for profile in [Profile::Durable, Profile::Dev] {
            match open_connection(Path::new(":memory:"), profile) {
                Err(StoreError::Profile {
                    pragma: "journal_mode",
                    expected: "wal",
                    actual,
                }) => assert_eq!(actual, "memory"),
                other => panic!("expected a profile error, got {other:?}"),
            }
        }
    }
}
