//! Levels: how worrying a shown value is. Values turn amber or red past thresholds fixed in code.

/// How worrying a shown value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Normal,
    Amber,
    Red,
}

impl Level {
    /// The level's name, as the page marks a value with it (`data-level`).
    pub fn key(self) -> &'static str {
        match self {
            Level::Normal => "normal",
            Level::Amber => "amber",
            Level::Red => "red",
        }
    }

    /// The CSS class that colours a value at this level.
    pub fn css_class(self) -> &'static str {
        match self {
            Level::Normal => "level-normal",
            Level::Amber => "level-amber",
            Level::Red => "level-red",
        }
    }
}

/// A fixed threshold past which a value turns amber or red. Thresholds are fixed in code, not configurable, and
/// all of them live here: a Series opts into one with [`crate::series::SeriesReading::with_threshold`], and the
/// overview colours its value by [`Threshold::level`].
///
/// To add one: add a variant, its key, and its [`Bounds`]. A threshold on something that is not a Series, such as an
/// App's Status or the drive's self-assessment, uses [`Level`] directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Threshold {
    /// CPU Temperature, package or core: amber at 80 °C, red at 90 °C.
    CpuTemperature,
    /// How full a filesystem is: amber at 80%, red at 90%.
    Filesystem,
    /// SSD remaining life: amber at 30% or less, red at 10% or less.
    RemainingLife,
    /// A Drive Health error counter: red above 0, with no amber step.
    ErrorCounter,
    /// How much of the Machine's memory is in use (total less available): amber at 80%, red at 90%.
    Memory,
    /// How full a Volume is, of its claim's capacity: amber at 80%, red at 90%. A Volume's capacity is not a Series,
    /// so the page uses this through [`Threshold::level`] rather than a Series having it.
    Volume,
}

impl Threshold {
    const ALL: [Threshold; 6] = [
        Threshold::CpuTemperature,
        Threshold::Filesystem,
        Threshold::RemainingLife,
        Threshold::ErrorCounter,
        Threshold::Memory,
        Threshold::Volume,
    ];

    fn bounds(self) -> Bounds {
        match self {
            Threshold::CpuTemperature => Bounds::rising(80.0, 90.0),
            Threshold::Filesystem => Bounds::rising(80.0, 90.0),
            Threshold::RemainingLife => Bounds::falling(30.0, 10.0),
            // Counts are whole numbers, so red at 1 or more is red above 0; amber at the same bound never shows.
            Threshold::ErrorCounter => Bounds::rising(1.0, 1.0),
            Threshold::Memory => Bounds::rising(80.0, 90.0),
            Threshold::Volume => Bounds::rising(80.0, 90.0),
        }
    }

    /// Where the value turns amber and where red, for marking a meter; `None` for a count, which has no scale to
    /// mark.
    pub fn marks(self) -> Option<(f64, f64)> {
        match self {
            Threshold::ErrorCounter => None,
            _ => {
                let bounds = self.bounds();
                Some((bounds.amber, bounds.red))
            }
        }
    }

    /// Where the value turns amber and red, in words for the owner, such as "Amber from 80%, red from 90%.".
    pub fn describe(self) -> String {
        let bounds = self.bounds();
        let unit = match self {
            Threshold::CpuTemperature => " °C",
            Threshold::ErrorCounter => return "Red as soon as it is above 0.".to_string(),
            _ => "%",
        };
        let (amber, red) = (bounds.amber, bounds.red);
        if bounds.lower_is_worse {
            format!("Amber at {amber}{unit} or less, red at {red}{unit} or less.")
        } else {
            format!("Amber from {amber}{unit}, red from {red}{unit}.")
        }
    }

    /// How worrying `value` is.
    pub fn level(self, value: f64) -> Level {
        self.bounds().level(value)
    }

    /// The threshold's key in the store, which records which threshold a Series has (never the numbers, so a
    /// change here applies to history already kept).
    pub(crate) fn key(self) -> &'static str {
        match self {
            Threshold::CpuTemperature => "cpu_temperature",
            Threshold::Filesystem => "filesystem",
            Threshold::RemainingLife => "remaining_life",
            Threshold::ErrorCounter => "error_counter",
            Threshold::Memory => "memory",
            Threshold::Volume => "volume",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Threshold::ALL.into_iter().find(|t| t.key() == key)
    }
}

/// Where a value turns amber and red. A value exactly at a bound is past it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    amber: f64,
    red: f64,
    /// Lower values are worse (SSD remaining life), rather than higher (a temperature).
    lower_is_worse: bool,
}

impl Bounds {
    /// Higher is worse: amber at `amber` or more, red at `red` or more.
    const fn rising(amber: f64, red: f64) -> Self {
        Self {
            amber,
            red,
            lower_is_worse: false,
        }
    }

    /// Lower is worse: amber at `amber` or less, red at `red` or less.
    const fn falling(amber: f64, red: f64) -> Self {
        Self {
            amber,
            red,
            lower_is_worse: true,
        }
    }

    fn level(self, value: f64) -> Level {
        let past = |bound: f64| {
            if self.lower_is_worse {
                value <= bound
            } else {
                value >= bound
            }
        };
        if past(self.red) {
            Level::Red
        } else if past(self.amber) {
            Level::Amber
        } else {
            Level::Normal
        }
    }
}
