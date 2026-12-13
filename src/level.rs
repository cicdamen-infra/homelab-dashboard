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
/// To add one (the spec's SSD remaining life and Drive Health error counters are next): add a variant, its
/// key, and its [`Bounds`]. A threshold on something that is not a Series, such as an App's Status, uses [`Level`]
/// directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Threshold {
    /// CPU Temperature, package or core: amber at 80 °C, red at 90 °C.
    CpuTemperature,
    /// How full a filesystem is: amber at 80%, red at 90%.
    Filesystem,
}

impl Threshold {
    const ALL: [Threshold; 2] = [Threshold::CpuTemperature, Threshold::Filesystem];

    fn bounds(self) -> Bounds {
        match self {
            Threshold::CpuTemperature => Bounds::rising(80.0, 90.0),
            Threshold::Filesystem => Bounds::rising(80.0, 90.0),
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
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Threshold::ALL.into_iter().find(|t| t.key() == key)
    }
}

/// Where a value turns amber and red. A value exactly at a bound is past it. (Thresholds where lower is worse, such
/// as SSD remaining life, or with no amber step, such as an error counter, add a constructor and a field here.)
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    amber: f64,
    red: f64,
}

impl Bounds {
    /// Higher is worse: amber at `amber` or more, red at `red` or more.
    const fn rising(amber: f64, red: f64) -> Self {
        Self { amber, red }
    }

    fn level(self, value: f64) -> Level {
        if value >= self.red {
            Level::Red
        } else if value >= self.amber {
            Level::Amber
        } else {
            Level::Normal
        }
    }
}
