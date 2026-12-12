//! History of readings, in SQLite.

use std::path::Path;
use std::sync::Mutex;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};

use crate::sources::{MachineReading, Memory, SourceError};

/// The subject under which the Machine's readings are stored, and the name of its Source.
pub const MACHINE: &str = "machine";

const CPU_PERCENT: &str = "cpu_percent";
const MEMORY_TOTAL: &str = "memory_total_bytes";
const MEMORY_AVAILABLE: &str = "memory_available_bytes";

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

    /// Store one reading of the Machine taken at `at`, all of it or nothing.
    pub fn record_machine(
        &self,
        at: Timestamp,
        reading: &MachineReading,
    ) -> Result<(), StoreError> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO readings (subject, metric, at_ms, value) VALUES (?1, ?2, ?3, ?4)",
            )?;
            let mut record = |metric: &str, value: f64| {
                insert.execute(params![MACHINE, metric, at.as_millisecond(), value])
            };
            if let Some(cpu) = reading.cpu_percent {
                record(CPU_PERCENT, cpu)?;
            }
            record(MEMORY_TOTAL, reading.memory.total_bytes as f64)?;
            record(MEMORY_AVAILABLE, reading.memory.available_bytes as f64)?;
        }
        tx.commit()
    }

    /// The Machine's most recent reading, as one consistent round, with when it was taken.
    pub fn latest_machine(&self) -> Result<Option<(Timestamp, MachineReading)>, StoreError> {
        let Some((at, total)) = self.latest(MACHINE, MEMORY_TOTAL)? else {
            return Ok(None);
        };
        let reading = MachineReading {
            cpu_percent: self.value_at(MACHINE, CPU_PERCENT, at)?,
            memory: Memory {
                total_bytes: total as u64,
                available_bytes: self.value_at(MACHINE, MEMORY_AVAILABLE, at)?.unwrap_or(0.0)
                    as u64,
            },
            usage: Default::default(),
            // Placeholders until #8's wiring stores Temperature and Power Estimate.
            temperature: Err(SourceError("not stored yet".into())),
            power: Err(SourceError("not stored yet".into())),
        };
        Ok(Some((at, reading)))
    }

    /// The value of a series in the round taken at `at`, if it has one.
    fn value_at(
        &self,
        subject: &str,
        metric: &str,
        at: Timestamp,
    ) -> Result<Option<f64>, StoreError> {
        self.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT value FROM readings WHERE subject = ?1 AND metric = ?2 AND at_ms = ?3",
                params![subject, metric, at.as_millisecond()],
                |row| row.get(0),
            )
            .optional()
    }

    /// Record how a Source did in the round at `at`: `None` when it answered, the reason when it failed.
    pub fn record_source_status(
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
    fn latest(&self, subject: &str, metric: &str) -> Result<Option<(Timestamp, f64)>, StoreError> {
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
