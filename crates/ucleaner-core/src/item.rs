//! The kinds of files the app can clean.

use serde::{Deserialize, Serialize};

/// One line in the list of things to clean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Item {
    BrowserCache,
    AppCache,
    Journal,
    RecentFiles,
    Trash,
    SnapRevisions,
    CrashReports,
    AptCache,
    Thumbnails,
}

impl Item {
    pub const ALL: [Self; 9] = [
        Self::BrowserCache,
        Self::AppCache,
        Self::Journal,
        Self::RecentFiles,
        Self::Trash,
        Self::SnapRevisions,
        Self::CrashReports,
        Self::AptCache,
        Self::Thumbnails,
    ];

    /// Whether the user can switch the item on and off.
    pub const fn is_optional(self) -> bool {
        match self {
            Self::BrowserCache
            | Self::AppCache
            | Self::Journal
            | Self::RecentFiles
            | Self::Trash
            | Self::SnapRevisions => true,
            Self::CrashReports | Self::AptCache | Self::Thumbnails => false,
        }
    }
}

/// How many days of system logs to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Retention {
    #[serde(rename = "1d")]
    OneDay,
    #[default]
    #[serde(rename = "7d")]
    SevenDays,
    #[serde(rename = "30d")]
    ThirtyDays,
}

impl Retention {
    pub const ALL: [Self; 3] = [Self::OneDay, Self::SevenDays, Self::ThirtyDays];

    pub(crate) const fn seconds(self) -> i64 {
        let days = match self {
            Self::OneDay => 1,
            Self::SevenDays => 7,
            Self::ThirtyDays => 30,
        };
        days * 24 * 60 * 60
    }
}
