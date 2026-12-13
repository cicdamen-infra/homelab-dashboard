//! The SMART source: Drive Health and the SSD's Temperature, from ATA SMART on the SSD. A timer on the host runs
//! `smartctl --json --all` every 5 minutes and writes its output to a file; this source reads and parses that file
//! (ADR-0003). The Pod has no access to the drive itself.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::SourceError;
use crate::clock::Clock;

/// How old the SMART export may get before Drive Health shows "unavailable: not updated since …". The host writes
/// it every 5 minutes, so this allows two missed runs.
pub const SMART_STALE_AFTER: SignedDuration = SignedDuration::from_mins(15);

/// The SSD's own report of its condition.
#[derive(Clone, Debug, PartialEq)]
pub struct DriveHealth {
    /// When the drive was read: when the host wrote the export.
    pub read_at: Timestamp,
    /// The drive's overall verdict on itself.
    pub self_assessment: SelfAssessment,
    /// The SSD's Temperature in °C (attribute 194).
    pub temperature_celsius: Option<f64>,
    /// Power-on hours (attribute 9).
    pub power_on_hours: Option<f64>,
    /// Remaining life in % (attribute 169). A vendor attribute whose meaning is not verified for this drive.
    pub remaining_life_percent: Option<f64>,
    /// The error counters the drive reports, in [`ERROR_COUNTERS`] order. A counter the drive lacks is left out.
    pub error_counters: Vec<ErrorCounter>,
}

/// The drive's overall verdict on itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelfAssessment {
    Passed,
    Failed,
}

impl SelfAssessment {
    /// As the owner reads it: `PASSED` or `FAILED`, as `smartctl` writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            SelfAssessment::Passed => "PASSED",
            SelfAssessment::Failed => "FAILED",
        }
    }
}

/// One error counter: how often something went wrong that should never go wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorCounter {
    /// The SMART attribute it comes from.
    pub attribute: u8,
    pub count: u64,
}

impl ErrorCounter {
    /// What the counter counts, as the owner reads it.
    pub fn label(&self) -> &'static str {
        ERROR_COUNTERS
            .iter()
            .find(|(attribute, _)| *attribute == self.attribute)
            .map_or("Unknown error counter", |(_, label)| label)
    }
}

/// The error counters shown, by attribute, with their labels. The drive (TWSC TSC10N512-H2T70S) is not in
/// smartctl's database, so these meanings are fixed here.
pub const ERROR_COUNTERS: [(u8, &str); 8] = [
    (5, "Reallocated sectors"),
    (197, "Pending sectors"),
    (198, "Uncorrectable sectors"),
    (175, "Program failures (chip)"),
    (176, "Erase failures (chip)"),
    (181, "Program failures (total)"),
    (182, "Erase failures (total)"),
    (199, "CRC errors"),
];

const TEMPERATURE: u8 = 194;
const POWER_ON_HOURS: u8 = 9;
const REMAINING_LIFE: u8 = 169;

/// Reads the SSD's Drive Health.
pub trait SmartSource: Send + Sync {
    fn read(&self) -> Result<DriveHealth, SourceError>;
}

/// The real SMART source: reads the file the host's SMART export timer writes (homelab-k3s
/// `hosts/homelab/install-smart-export.sh`): `smartctl --json --all` output, replaced every 5 minutes. The dashboard
/// never opens the drive itself (ADR-0003).
pub struct SmartFileSource {
    file: PathBuf,
    clock: Arc<dyn Clock>,
}

impl SmartFileSource {
    /// Read `file`, judging its age by `clock`.
    pub fn new(file: impl Into<PathBuf>, clock: Arc<dyn Clock>) -> Self {
        Self {
            file: file.into(),
            clock,
        }
    }
}

impl SmartSource for SmartFileSource {
    fn read(&self) -> Result<DriveHealth, SourceError> {
        let path = self.file.display();
        let output = match fs::read(&self.file) {
            Ok(output) => output,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(SourceError(format!(
                    "no SMART export at {path}: is the host's export timer installed? \
                     (homelab-k3s hosts/homelab/install-smart-export.sh)"
                )));
            }
            Err(e) => return Err(SourceError(format!("cannot read {path}: {e}"))),
        };
        let modified = fs::metadata(&self.file)
            .and_then(|m| m.modified())
            .map_err(|e| SourceError(format!("cannot tell when {path} was written: {e}")))?;
        let read_at = Timestamp::try_from(modified)
            .map_err(|e| SourceError(format!("cannot tell when {path} was written: {e}")))?;
        if self.clock.now().duration_since(read_at) > SMART_STALE_AFTER {
            return Err(SourceError(format!("not updated since {read_at}")));
        }
        parse(&output, read_at)
    }
}

/// smartctl's exit status is a bitmask. Only these bits mean it read nothing: bit 0, the command line did not parse,
/// and bit 1, the device could not be opened. Bit 2 (a SMART command failed) may leave the output incomplete, which
/// [`parse`] notices. Bits 3 to 7 report on the drive (bit 3: its self-assessment is FAILED) and come with a complete
/// reading.
const NOTHING_READ: i32 = 0b11;

/// What the dashboard needs of `smartctl --json --all` output.
#[derive(Deserialize)]
struct Output {
    #[serde(default)]
    smartctl: Option<Smartctl>,
    smart_status: Option<SmartStatus>,
    ata_smart_attributes: Option<Attributes>,
}

#[derive(Deserialize)]
struct Smartctl {
    #[serde(default)]
    messages: Vec<Message>,
    exit_status: i32,
}

#[derive(Deserialize)]
struct Message {
    string: String,
}

#[derive(Deserialize)]
struct SmartStatus {
    passed: bool,
}

#[derive(Deserialize)]
struct Attributes {
    table: Vec<Attribute>,
}

#[derive(Deserialize)]
struct Attribute {
    id: u8,
    raw: Raw,
}

#[derive(Deserialize)]
struct Raw {
    value: u64,
}

fn parse(output: &[u8], read_at: Timestamp) -> Result<DriveHealth, SourceError> {
    let parsed: Result<Output, _> = serde_json::from_slice(output);
    let exit_status = match &parsed {
        Ok(Output {
            smartctl: Some(smartctl),
            ..
        }) => smartctl.exit_status,
        Ok(_) => return Err(SourceError("smartctl's output has no exit status".into())),
        Err(e) => return Err(SourceError(format!("smartctl's output is not JSON: {e}"))),
    };
    // smartctl's own words for what went wrong, when it gave any.
    let reason = |fallback: String| {
        let messages: Vec<String> = parsed
            .as_ref()
            .ok()
            .and_then(|o| o.smartctl.as_ref())
            .map(|s| s.messages.iter().map(|m| m.string.clone()).collect())
            .unwrap_or_default();
        if messages.is_empty() {
            SourceError(fallback)
        } else {
            SourceError(messages.join("; "))
        }
    };
    if exit_status & NOTHING_READ != 0 {
        return Err(reason(format!(
            "smartctl failed with exit status {exit_status}"
        )));
    }
    let output = parsed.as_ref().expect("checked above");
    let self_assessment = match &output.smart_status {
        Some(SmartStatus { passed: true }) => SelfAssessment::Passed,
        Some(SmartStatus { passed: false }) => SelfAssessment::Failed,
        None => {
            return Err(reason(format!(
                "smartctl gave no self-assessment (exit status {exit_status})"
            )));
        }
    };
    let Some(attributes) = &output.ata_smart_attributes else {
        return Err(reason(format!(
            "smartctl gave no SMART attributes (exit status {exit_status})"
        )));
    };
    let raw = |id: u8| {
        attributes
            .table
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.raw.value)
    };
    Ok(DriveHealth {
        read_at,
        self_assessment,
        // Many drives pack the lowest and highest temperature seen into the raw value's upper bytes; the current
        // temperature is the lowest byte.
        temperature_celsius: raw(TEMPERATURE).map(|v| (v & 0xff) as f64),
        power_on_hours: raw(POWER_ON_HOURS).map(|v| v as f64),
        remaining_life_percent: raw(REMAINING_LIFE).map(|v| v as f64),
        error_counters: ERROR_COUNTERS
            .iter()
            .filter_map(|&(attribute, _)| {
                raw(attribute).map(|count| ErrorCounter { attribute, count })
            })
            .collect(),
    })
}
