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
/// To add one (the spec's filesystem, SSD remaining life and SMART error counters are next): add a variant, its
/// key, and its [`Bounds`]. A threshold on something that is not a Series, such as an App's Status, uses [`Level`]
/// directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Threshold {
    /// CPU Temperature, package or core: amber at 80 °C, red at 90 °C.
    CpuTemperature,
}

impl Threshold {
    const ALL: [Threshold; 1] = [Threshold::CpuTemperature];

    fn bounds(self) -> Bounds {
        match self {
            Threshold::CpuTemperature => Bounds::rising(80.0, 90.0),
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
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Threshold::ALL.into_iter().find(|t| t.key() == key)
    }
}

/// Where a value turns amber and red. A value exactly at a bound is past it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    /// `None` for a value that goes straight to red, such as an error counter.
    amber: Option<f64>,
    red: f64,
    /// Whether higher values are worse (a temperature) or lower ones (remaining life).
    higher_is_worse: bool,
}

impl Bounds {
    /// Higher is worse: amber at `amber` or more, red at `red` or more.
    const fn rising(amber: f64, red: f64) -> Self {
        Self {
            amber: Some(amber),
            red,
            higher_is_worse: true,
        }
    }

    fn level(self, value: f64) -> Level {
        let past = |bound: f64| {
            if self.higher_is_worse {
                value >= bound
            } else {
                value <= bound
            }
        };
        if past(self.red) {
            Level::Red
        } else if self.amber.is_some_and(past) {
            Level::Amber
        } else {
            Level::Normal
        }
    }
}
