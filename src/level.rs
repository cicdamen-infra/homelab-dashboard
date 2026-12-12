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
