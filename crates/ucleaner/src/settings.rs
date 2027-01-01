//! Choices that are remembered between starts.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use ucleaner_core::{Item, Retention};

use crate::i18n::Language;

/// Light or dark colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

/// Everything that is remembered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Settings {
    /// `None` follows the desktop.
    pub(crate) language: Option<Language>,
    pub(crate) appearance: Appearance,
    /// Optional items that are switched on.
    pub(crate) chosen: BTreeSet<Item>,
    pub(crate) retention: Retention,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            appearance: Appearance::default(),
            chosen: BTreeSet::from([Item::BrowserCache, Item::AppCache, Item::Journal]),
            retention: Retention::default(),
        }
    }
}

impl Settings {
    /// Location of the settings file.
    pub(crate) fn file() -> Option<PathBuf> {
        let folder = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|folder| folder.is_absolute())
            .or_else(|| Some(std::env::home_dir()?.join(".config")))?;
        Some(folder.join("ucleaner/settings.toml"))
    }

    /// Reads the settings. Everything that is missing or unknown yields its
    /// default and leaves the rest alone.
    pub(crate) fn load(file: &Path) -> Self {
        let saved: toml::Table = std::fs::read_to_string(file)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default();
        let defaults = Self::default();
        let chosen = saved.get("chosen").and_then(toml::Value::as_array);
        Self {
            language: saved.get("language").and_then(known),
            appearance: saved
                .get("appearance")
                .and_then(known)
                .unwrap_or(defaults.appearance),
            chosen: chosen.map_or(defaults.chosen, |items| {
                items.iter().filter_map(known).collect()
            }),
            retention: saved
                .get("retention")
                .and_then(known)
                .unwrap_or(defaults.retention),
        }
    }

    /// Writes the settings, replacing the old file in one step.
    pub(crate) fn save(&self, file: &Path) -> std::io::Result<()> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let text = toml::to_string(self).map_err(std::io::Error::other)?;
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let pid = std::process::id();
        for _ in 0..64 {
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let temporary = file.with_extension(format!("{pid}.{seq}.tmp"));
            let mut handle = match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)
            {
                Ok(handle) => handle,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            };
            let result = handle
                .write_all(text.as_bytes())
                .and_then(|()| std::fs::rename(&temporary, file));
            if result.is_err() {
                let _ = std::fs::remove_file(temporary);
            }
            return result;
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not allocate a temporary settings file",
        ))
    }

    /// Whether the item will be cleaned.
    pub(crate) fn includes(&self, item: Item) -> bool {
        !item.is_optional() || self.chosen.contains(&item)
    }
}

/// A value, unless only another version of the app knows it.
fn known<T: DeserializeOwned>(value: &toml::Value) -> Option<T> {
    value.clone().try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_should_keep_every_choice() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let file = folder.path().join("new/settings.toml");
        let settings = Settings {
            language: Some(Language::English),
            appearance: Appearance::Dark,
            chosen: BTreeSet::from([Item::Trash, Item::RecentFiles]),
            retention: Retention::ThirtyDays,
        };

        settings.save(&file).expect("writable");

        assert_eq!(Settings::load(&file), settings, "read back unchanged");
    }

    #[test]
    fn a_broken_file_should_yield_the_defaults() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let file = folder.path().join("settings.toml");
        std::fs::write(&file, "chosen = [").expect("writable");

        assert_eq!(Settings::load(&file), Settings::default(), "safe choices");
    }

    #[test]
    fn one_unknown_value_should_not_reset_the_others() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let file = folder.path().join("settings.toml");
        let text = r#"
            language = "klingon"
            appearance = "dark"
            chosen = ["trash", "future-item"]
            retention = "30d"
        "#;
        std::fs::write(&file, text).expect("writable");

        assert_eq!(
            Settings::load(&file),
            Settings {
                language: None,
                appearance: Appearance::Dark,
                chosen: BTreeSet::from([Item::Trash]),
                retention: Retention::ThirtyDays,
            },
            "another version may know more"
        );
    }

    #[test]
    fn nothing_that_cannot_be_undone_should_be_on_at_first() {
        let settings = Settings::default();
        for item in [Item::Trash, Item::SnapRevisions, Item::RecentFiles] {
            assert!(!settings.includes(item), "{item:?}");
        }
    }

    #[test]
    fn save_should_not_clobber_an_existing_or_symlinked_temp_file() {
        use std::os::unix::fs::symlink;

        let folder = tempfile::tempdir().expect("temporary folder");
        let file = folder.path().join("settings.toml");
        let outside = folder.path().join("outside.txt");
        std::fs::write(&outside, "secret").expect("writable");
        let decoy = file.with_extension(format!("{}.tmp", std::process::id()));
        symlink(&outside, &decoy).expect("writable");

        let settings = Settings {
            appearance: Appearance::Dark,
            ..Settings::default()
        };
        settings.save(&file).expect("uses a fresh temp file");

        assert_eq!(
            std::fs::read_to_string(&outside).expect("untouched"),
            "secret",
            "symlink target must never be overwritten"
        );
        assert!(decoy.is_symlink(), "pre-existing temp symlink is untouched");
        assert_eq!(Settings::load(&file), settings, "settings saved cleanly");
    }
}
