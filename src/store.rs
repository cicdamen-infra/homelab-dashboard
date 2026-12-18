//! History of readings, in SQLite, as Series keyed by subject and metric.
//!
//! Raw readings are kept for [`RAW_FOR`]. [`Store::average_and_clean_up`] averages older ones into 1-minute points,
//! kept for [`MINUTES_FOR`], and deletes anything older.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, params};

use crate::level::Threshold;
use crate::series::{Section, SeriesReading, Unit};

/// The subject under which the Machine's readings are stored, and the name of its Source.
pub const MACHINE: &str = "machine";

/// The name of the Kubernetes source, under which it records its status.
pub const KUBERNETES: &str = "kubernetes";

/// The key of the Apps' snapshot: a [`crate::sources::KubernetesReading`], every App with its Status and Pods.
pub const APPS_SNAPSHOT: &str = "apps";

/// The subject under which an App's Series are stored, such as `app/agents`.
pub fn app_subject(app: &str) -> String {
    format!("app/{app}")
}

/// The key of the Volume folders' snapshot: the [`crate::sources::VolumeFolder`]s the last fresh slow measurement
/// found, each with its used space.
pub const VOLUME_FOLDERS_SNAPSHOT: &str = "volume_folders";

/// The subject under which a Volume's Series are stored, such as `volume/padel-booker/booker-data`.
pub fn volume_subject(namespace: &str, claim: &str) -> String {
    format!("volume/{namespace}/{claim}")
}

/// The name of the SMART source, under which its status is recorded and its self-assessment kept. Its Series are the
/// Machine's.
pub const SMART: &str = "smart";

/// Where the SMART source's Series start among the Machine's, so the page shows them after the Machine source's own
/// in a shared section (the SSD after the CPU in Temperature), though the two Sources store them apart.
pub const SMART_POSITIONS_FROM: usize = 1000;

/// The name under which a section of a subject records its own status, when it can fail on its own while the rest of
/// its Source answers (the Machine's Temperature and Power Estimate). Its status lives beside the Sources' own in
/// [`Store::record_source_status`], as part of the current snapshot rather than the numeric history.
pub fn section_source(subject: &str, section: Section) -> String {
    format!("{subject}/{}", section.key())
}

/// How long raw readings are kept before they are averaged into 1-minute points.
pub const RAW_FOR: SignedDuration = SignedDuration::from_hours(24);
/// How long 1-minute points are kept before they are deleted.
pub const MINUTES_FOR: SignedDuration = SignedDuration::from_hours(7 * 24);

const MINUTE_MS: i64 = 60_000;

pub struct Store {
    db: Mutex<Connection>,
}

pub type StoreError = rusqlite::Error;

/// What is known about a series: its label and unit, as last recorded.
#[derive(Clone, Debug, PartialEq)]
pub struct SeriesInfo {
    pub subject: String,
    pub metric: String,
    pub label: String,
    pub unit: Unit,
    pub section: Section,
    pub threshold: Option<Threshold>,
}

/// The values a subject's series had in its latest round.
#[derive(Clone, Debug, PartialEq)]
pub struct Round {
    pub at: Timestamp,
    values: HashMap<String, f64>,
}

impl Round {
    /// The value of `metric` in this round, if it had one.
    pub fn value(&self, metric: &str) -> Option<f64> {
        self.values.get(metric).copied()
    }
}

/// Points of one series: times (Unix milliseconds) and values, in time order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Points {
    pub times_ms: Vec<i64>,
    pub values: Vec<f64>,
}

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
             -- Every series ever recorded, with how to show it. position orders a subject's series on the page.
             CREATE TABLE IF NOT EXISTS series (
                 subject  TEXT NOT NULL,
                 metric   TEXT NOT NULL,
                 label    TEXT NOT NULL,
                 unit     TEXT NOT NULL,
                 position INTEGER NOT NULL,
                 section  TEXT NOT NULL DEFAULT 'other',
                 -- The key of the Threshold the series' values are coloured by, if any.
                 threshold TEXT,
                 PRIMARY KEY (subject, metric)
             );
             -- Raw readings, kept for RAW_FOR.
             CREATE TABLE IF NOT EXISTS readings (
                 subject TEXT NOT NULL,
                 metric  TEXT NOT NULL,
                 at_ms   INTEGER NOT NULL,
                 value   REAL NOT NULL
             );
             -- With the value, so a chart's points are read from the index alone: a Series' rows in the table lie
             -- among every other Series', and fetching each from there made a 24-hour chart take ~50 ms.
             DROP INDEX IF EXISTS readings_series;
             CREATE INDEX IF NOT EXISTS readings_series_values ON readings (subject, metric, at_ms, value);
             CREATE INDEX IF NOT EXISTS readings_at ON readings (at_ms);
             -- 1-minute averages of older readings, kept for MINUTES_FOR. at_ms is the start of the minute,
             -- count how many readings the average covers, so that readings arriving for a minute already averaged
             -- (after the system clock is set back) are merged in with the right weight.
             CREATE TABLE IF NOT EXISTS minutes (
                 subject TEXT NOT NULL,
                 metric  TEXT NOT NULL,
                 at_ms   INTEGER NOT NULL,
                 value   REAL NOT NULL,
                 count   INTEGER NOT NULL,
                 PRIMARY KEY (subject, metric, at_ms)
             );
             CREATE INDEX IF NOT EXISTS minutes_at ON minutes (at_ms);
             CREATE TABLE IF NOT EXISTS source_status (
                 source TEXT PRIMARY KEY,
                 at_ms  INTEGER NOT NULL,
                 error  TEXT
             );
             -- The current snapshot: non-numeric state (such as Statuses and Pod lists), latest only, as JSON.
             CREATE TABLE IF NOT EXISTS snapshots (key TEXT PRIMARY KEY, at_ms INTEGER NOT NULL, json TEXT NOT NULL);",
        )?;
        add_column(&db, "series", "section", "TEXT NOT NULL DEFAULT 'other'")?;
        add_column(&db, "series", "threshold", "TEXT")?;
        Ok(Self { db: Mutex::new(db) })
    }

    /// Store one round of a subject's readings taken at `at`, all of it or nothing. The order of `series` is the
    /// order the page shows them in.
    pub fn record(
        &self,
        subject: &str,
        at: Timestamp,
        series: &[SeriesReading],
    ) -> Result<(), StoreError> {
        self.record_from_position(subject, at, 0, series)
    }

    /// [`Store::record`], for one Source of a subject that several Sources record into: its Series take the
    /// positions from `first_position` on, so they keep their place beside the other Sources' Series.
    pub fn record_from_position(
        &self,
        subject: &str,
        at: Timestamp,
        first_position: usize,
        series: &[SeriesReading],
    ) -> Result<(), StoreError> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        {
            let mut describe = tx.prepare_cached(
                "INSERT INTO series (subject, metric, label, unit, position, section, threshold)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (subject, metric) DO UPDATE
                 SET label = excluded.label, unit = excluded.unit, position = excluded.position,
                     section = excluded.section, threshold = excluded.threshold",
            )?;
            let mut insert = tx.prepare_cached(
                "INSERT INTO readings (subject, metric, at_ms, value) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (position, s) in series.iter().enumerate() {
                describe.execute(params![
                    subject,
                    s.metric,
                    s.label,
                    s.unit.key(),
                    (first_position + position) as i64,
                    s.section.key(),
                    s.threshold.map(Threshold::key),
                ])?;
                insert.execute(params![subject, s.metric, at.as_millisecond(), s.value])?;
            }
        }
        tx.commit()
    }

    /// The subject's most recent round: every value taken at the latest time anything was recorded for it.
    pub fn latest_round(&self, subject: &str) -> Result<Option<Round>, StoreError> {
        let db = self.db.lock().unwrap();
        let at_ms: Option<i64> = db
            .prepare_cached(LATEST_AT)?
            .query_row(params![subject], |row| row.get(0))?;
        let Some(at_ms) = at_ms else {
            return Ok(None);
        };
        let mut query = db.prepare_cached(
            "SELECT metric, value FROM readings WHERE subject = ?1 AND at_ms = ?2
             UNION ALL SELECT metric, value FROM minutes WHERE subject = ?1 AND at_ms = ?2",
        )?;
        let values = query
            .query_map(params![subject, at_ms], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(Some(Round {
            at: timestamp(at_ms),
            values,
        }))
    }

    /// When `metric` of `subject` was last recorded, if it ever was (and is still kept).
    pub fn last_recorded(
        &self,
        subject: &str,
        metric: &str,
    ) -> Result<Option<Timestamp>, StoreError> {
        let at_ms: Option<i64> = self.db.lock().unwrap().query_row(
            "SELECT max(at_ms) FROM (
                 SELECT max(at_ms) AS at_ms FROM readings WHERE subject = ?1 AND metric = ?2
                 UNION ALL SELECT max(at_ms) FROM minutes WHERE subject = ?1 AND metric = ?2)",
            params![subject, metric],
            |row| row.get(0),
        )?;
        Ok(at_ms.map(timestamp))
    }

    /// Every series of a subject, in the order the page shows them.
    pub fn series_of(&self, subject: &str) -> Result<Vec<SeriesInfo>, StoreError> {
        let db = self.db.lock().unwrap();
        let mut query = db.prepare_cached(
            "SELECT subject, metric, label, unit, section, threshold FROM series WHERE subject = ?1
             ORDER BY position, metric",
        )?;
        query.query_map(params![subject], series_info)?.collect()
    }

    /// What is known about one series, or `None` if it was never recorded.
    pub fn series_info(
        &self,
        subject: &str,
        metric: &str,
    ) -> Result<Option<SeriesInfo>, StoreError> {
        self.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT subject, metric, label, unit, section, threshold FROM series WHERE subject = ?1 AND metric = ?2",
                params![subject, metric],
                series_info,
            )
            .optional()
    }

    /// The points of a series from `from` up to and including `to`: raw readings where they are still kept, 1-minute
    /// averages where they are not. With `step`, points are averaged further into buckets of that length, each
    /// timed at the bucket's start.
    pub fn points(
        &self,
        subject: &str,
        metric: &str,
        from: Timestamp,
        to: Timestamp,
        step: Option<SignedDuration>,
    ) -> Result<Points, StoreError> {
        let step_ms = step.map_or(1, |s| s.as_millis().clamp(1, i64::MAX as i128) as i64);
        let db = self.db.lock().unwrap();
        let mut query = db.prepare_cached(
            "SELECT (at_ms / ?5) * ?5 AS bucket, avg(value) FROM (
                 SELECT at_ms, value FROM readings WHERE subject = ?1 AND metric = ?2 AND at_ms BETWEEN ?3 AND ?4
                 UNION ALL
                 SELECT at_ms, value FROM minutes  WHERE subject = ?1 AND metric = ?2 AND at_ms BETWEEN ?3 AND ?4)
             GROUP BY bucket ORDER BY bucket",
        )?;
        let mut points = Points::default();
        let rows = query.query_map(
            params![
                subject,
                metric,
                from.as_millisecond(),
                to.as_millisecond(),
                step_ms
            ],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?)),
        )?;
        for row in rows {
            let (at_ms, value) = row?;
            points.times_ms.push(at_ms);
            points.values.push(value);
        }
        Ok(points)
    }

    /// The periodic history job: average raw readings older than [`RAW_FOR`] into 1-minute points, and delete
    /// 1-minute points older than [`MINUTES_FOR`]. Only whole minutes are averaged, so a minute's point always
    /// covers every reading taken in it.
    pub fn average_and_clean_up(&self, now: Timestamp) -> Result<(), StoreError> {
        let now_ms = now.as_millisecond();
        let raw_before = (now_ms - RAW_FOR.as_millis() as i64).div_euclid(MINUTE_MS) * MINUTE_MS;
        let minutes_before = now_ms - MINUTES_FOR.as_millis() as i64;
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        tx.execute(
            "INSERT INTO minutes (subject, metric, at_ms, value, count)
             SELECT subject, metric, (at_ms / ?2) * ?2, avg(value), count(*) FROM readings WHERE at_ms < ?1
             GROUP BY subject, metric, (at_ms / ?2) * ?2
             ON CONFLICT (subject, metric, at_ms) DO UPDATE
             SET value = (value * count + excluded.value * excluded.count) / (count + excluded.count),
                 count = count + excluded.count",
            params![raw_before, MINUTE_MS],
        )?;
        tx.execute("DELETE FROM readings WHERE at_ms < ?1", params![raw_before])?;
        tx.execute(
            "DELETE FROM minutes WHERE at_ms < ?1",
            params![minutes_before],
        )?;
        tx.commit()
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

    /// Keep `value` as the current snapshot under `key`, taken at `at`, replacing the one before.
    pub fn put_snapshot<T: serde::Serialize>(
        &self,
        key: &str,
        at: Timestamp,
        value: &T,
    ) -> Result<(), StoreError> {
        let json = serde_json::to_string(value)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        self.db.lock().unwrap().execute(
            "INSERT INTO snapshots (key, at_ms, json) VALUES (?1, ?2, ?3)
             ON CONFLICT (key) DO UPDATE SET at_ms = excluded.at_ms, json = excluded.json",
            params![key, at.as_millisecond(), json],
        )?;
        Ok(())
    }

    /// The current snapshot under `key` and when it was taken, or `None` if there is none.
    pub fn snapshot<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
    ) -> Result<Option<(Timestamp, T)>, StoreError> {
        let row: Option<(i64, String)> = self
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT at_ms, json FROM snapshots WHERE key = ?1",
                params![key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        row.map(|(at_ms, json)| {
            let value = serde_json::from_str(&json).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    2,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
            Ok((timestamp(at_ms), value))
        })
        .transpose()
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
}

impl Store {}

/// Add a column to a table made by an earlier release, unless it is there already.
fn add_column(
    db: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), StoreError> {
    let exists = db
        .prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?
        .exists(params![table, column])?;
    if !exists {
        db.execute_batch(&format!(
            "ALTER TABLE {table} ADD COLUMN {column} {definition}"
        ))?;
    }
    Ok(())
}

fn series_info(row: &rusqlite::Row) -> rusqlite::Result<SeriesInfo> {
    let unit: String = row.get(3)?;
    let section: String = row.get(4)?;
    let threshold: Option<String> = row.get(5)?;
    Ok(SeriesInfo {
        // A threshold this release doesn't know leaves the value uncoloured.
        threshold: threshold.as_deref().and_then(Threshold::from_key),
        // A section this release doesn't know (written by a newer one) shows under Other.
        section: Section::from_key(&section).unwrap_or(Section::Other),
        subject: row.get(0)?,
        metric: row.get(1)?,
        label: row.get(2)?,
        unit: Unit::from_key(&unit).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                3,
                rusqlite::types::Type::Text,
                format!("unknown unit {unit:?}").into(),
            )
        })?,
    })
}

fn timestamp(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(ms).expect("stored timestamp")
}

/// The latest time anything was recorded for subject `?1`. Asked per Series (from the `series` table, where every
/// recorded Series is described), so each lookup is one seek to the end of its `(subject, metric, at_ms)` index.
/// `max(at_ms) ... WHERE subject = ?1` alone can't seek, as `metric` sits between the two in the index: it read
/// every reading and 1-minute point the subject has, which made every page slower as history grew.
const LATEST_AT: &str = "SELECT max(at_ms) FROM (
     SELECT (SELECT max(at_ms) FROM readings WHERE readings.subject = series.subject
                                              AND readings.metric = series.metric) AS at_ms
     FROM series WHERE series.subject = ?1
     UNION ALL
     SELECT (SELECT max(at_ms) FROM minutes WHERE minutes.subject = series.subject
                                             AND minutes.metric = series.metric)
     FROM series WHERE series.subject = ?1)";

#[cfg(test)]
mod tests {
    use super::*;

    /// Every table [`LATEST_AT`] reads is searched by both subject and metric, never by subject alone, so its cost
    /// doesn't grow with the history kept.
    #[test]
    fn the_latest_time_seeks_each_series_instead_of_reading_its_history() {
        let store = Store::in_memory().unwrap();
        let db = store.db.lock().unwrap();
        let plan: Vec<String> = db
            .prepare(&format!("EXPLAIN QUERY PLAN {LATEST_AT}"))
            .unwrap()
            .query_map(params!["machine"], |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for table in ["readings", "minutes"] {
            let searches: Vec<&String> = plan
                .iter()
                .filter(|step| step.contains(&format!(" {table} ")))
                .collect();
            assert!(!searches.is_empty(), "{table} not in plan: {plan:#?}");
            for step in searches {
                assert!(
                    step.starts_with("SEARCH") && step.contains("metric=?"),
                    "{table} not sought by subject and metric: {plan:#?}"
                );
            }
        }
    }
}
