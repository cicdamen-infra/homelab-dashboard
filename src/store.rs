//! History of readings, in SQLite.

use std::path::Path;
use std::sync::Mutex;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};

pub struct Store {
    db: Mutex<Connection>,
}

pub type StoreError = rusqlite::Error;

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(db: Connection) -> Result<Self, StoreError> {
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS readings (
                 subject TEXT NOT NULL,
                 metric  TEXT NOT NULL,
                 at_ms   INTEGER NOT NULL,
                 value   REAL NOT NULL
             );
             CREATE INDEX IF NOT EXISTS readings_series ON readings (subject, metric, at_ms);
             CREATE TABLE IF NOT EXISTS source_status (
                 source TEXT PRIMARY KEY,
                 at_ms  INTEGER NOT NULL,
                 error  TEXT
             );",
        )?;
        Ok(Self { db: Mutex::new(db) })
    }

    /// Store one reading of `metric` for `subject` (for example the Machine) taken at `at`.
    pub fn record(
        &self,
        subject: &str,
        metric: &str,
        at: Timestamp,
        value: f64,
    ) -> Result<(), StoreError> {
        self.db.lock().unwrap().execute(
            "INSERT INTO readings (subject, metric, at_ms, value) VALUES (?1, ?2, ?3, ?4)",
            params![subject, metric, at.as_millisecond(), value],
        )?;
        Ok(())
    }

    /// Record how a Source did in the round at `at`: `None` when it answered, the reason when it failed.
    pub fn record_source(
        &self,
        source: &str,
        at: Timestamp,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        self.db.lock().unwrap().execute(
            "INSERT INTO source_status (source, at_ms, error) VALUES (?1, ?2, ?3)
             ON CONFLICT (source) DO UPDATE SET at_ms = excluded.at_ms, error = excluded.error",
            params![source, at.as_millisecond(), error],
        )?;
        Ok(())
    }

    /// Why a Source failed in its latest round, or `None` if it answered (or never ran).
    pub fn source_error(&self, source: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT error FROM source_status WHERE source = ?1",
                params![source],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// The most recent reading of a series, with when it was taken.
    pub fn latest(
        &self,
        subject: &str,
        metric: &str,
    ) -> Result<Option<(Timestamp, f64)>, StoreError> {
        self.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT at_ms, value FROM readings WHERE subject = ?1 AND metric = ?2
                 ORDER BY at_ms DESC LIMIT 1",
                params![subject, metric],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?)),
            )
            .optional()
            .map(|found| {
                found.map(|(ms, v)| {
                    (
                        Timestamp::from_millisecond(ms).expect("stored timestamp"),
                        v,
                    )
                })
            })
    }
}
