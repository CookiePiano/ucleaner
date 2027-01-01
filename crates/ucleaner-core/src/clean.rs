//! Cleans what the user may clean without a password.

use std::io;

use crate::crash::{self, Owner};
use crate::program::{self, Program};
use crate::scan::{THUMBNAILS, sweep_home};
use crate::sweep::{Action, Tally};
use crate::{Item, Places, recent, trash};

/// What happened to one item.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cleaned {
    /// Disk space that is free now.
    pub bytes: u64,
    /// Entries that could not be removed.
    pub failed: u64,
    /// Files that are no longer on the list of recent files.
    pub recent: usize,
    /// Programs that were open, so that their cache was left alone.
    pub open_programs: Vec<Program>,
}

impl From<Tally> for Cleaned {
    fn from(tally: Tally) -> Self {
        Self {
            bytes: tally.bytes,
            failed: tally.failed,
            ..Self::default()
        }
    }
}

impl From<io::Result<Tally>> for Cleaned {
    fn from(result: io::Result<Tally>) -> Self {
        result.map_or_else(
            |_| Self {
                failed: 1,
                ..Self::default()
            },
            Self::from,
        )
    }
}

/// Cleans the part of an item that belongs to the user.
pub fn clean(places: &Places, item: Item) -> Cleaned {
    match item {
        Item::BrowserCache | Item::AppCache => clean_programs(places, item),
        Item::RecentFiles => match recent::clear(places) {
            Ok(recent) => Cleaned {
                recent,
                ..Cleaned::default()
            },
            Err(_) => Cleaned {
                failed: 1,
                ..Cleaned::default()
            },
        },
        Item::Trash => trash::sweep(places, Action::Remove).into(),
        Item::CrashReports => crash::sweep(places, Owner::Me, Action::Remove).into(),
        Item::Thumbnails => sweep_home(places, &THUMBNAILS, Action::Remove).into(),
        Item::Journal | Item::SnapRevisions | Item::AptCache => Cleaned::default(),
    }
}

/// Looks for open programs again, because one may have started since the scan.
fn clean_programs(places: &Places, item: Item) -> Cleaned {
    let running = program::running(places);
    let programs: Vec<Program> = Program::ALL
        .into_iter()
        .filter(|program| program.item() == item)
        .collect();
    let results: Vec<(Program, Option<Tally>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = programs
            .into_iter()
            .map(|program| {
                let is_running = running.contains(&program);
                let handle = scope.spawn(move || {
                    if is_running {
                        (!program::has_cache(places, program)).then(Tally::default)
                    } else {
                        Some(program::sweep(places, program, Action::Remove))
                    }
                });
                (program, handle)
            })
            .collect();
        handles
            .into_iter()
            .map(|(program, handle)| {
                let result = handle.join().unwrap_or(Some(Tally {
                    bytes: 0,
                    failed: 1,
                }));
                (program, result)
            })
            .collect()
    });
    let mut tally = Tally::default();
    let mut open_programs = Vec::new();
    for (program, result) in results {
        match result {
            Some(part) => tally += part,
            None => open_programs.push(program),
        }
    }
    Cleaned {
        open_programs,
        ..tally.into()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::{Retention, scan};

    fn write(path: &Path) {
        fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
        fs::write(path, vec![1; 9000]).expect("writable");
    }

    fn start_chrome(places: &Places) {
        let process = places.root.join("proc/42");
        fs::create_dir_all(&process).expect("writable");
        let me = rustix::process::getuid().as_raw();
        fs::write(process.join("status"), format!("Uid:\t{me}\t{me}\n")).expect("writable");
        fs::write(process.join("comm"), "chrome\n").expect("writable");
    }

    #[test]
    fn cleaning_should_free_what_the_scan_promised() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let home = folder.path().join("home");
        for file in [
            ".cache/thumbnails/normal/a.png",
            ".local/share/Trash/files/old.txt",
            ".local/share/Trash/info/old.txt.trashinfo",
            ".cache/mozilla/firefox/abc.default/cache2/entries/1",
            ".config/discord/Cache/Cache_Data/f_1",
        ] {
            write(&home.join(file));
        }
        write(&places.root.join("var/crash/app.crash"));
        let promised = scan(&places);

        for item in Item::ALL {
            let cleaned = clean(&places, item);
            assert_eq!(
                (cleaned.bytes, cleaned.failed),
                (promised.user_bytes(item), 0),
                "{item:?}"
            );
        }

        let left = scan(&places);
        assert_eq!(
            Item::ALL.map(|item| left.bytes(item, Retention::SevenDays)),
            [0; 9],
            "nothing is left"
        );
    }

    #[test]
    fn a_browser_that_started_after_the_scan_should_be_left_alone() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let cache = folder
            .path()
            .join("home/.cache/google-chrome/Default/Cache/data");
        write(&cache);
        assert!(!scan(&places).programs[0].is_running, "still closed");

        start_chrome(&places);
        let cleaned = clean(&places, Item::BrowserCache);

        assert_eq!(
            cleaned.open_programs,
            [Program::Chrome],
            "named to the user"
        );
        assert!(cache.exists(), "an open browser still uses its cache");
    }

    #[test]
    fn the_cache_of_an_open_browser_should_not_be_promised() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        write(
            &folder
                .path()
                .join("home/.cache/google-chrome/Default/Cache/data"),
        );
        start_chrome(&places);

        let scan = scan(&places);

        assert!(
            scan.programs[0].bytes > 0,
            "the app can tell what it would free"
        );
        assert_eq!(
            scan.user_bytes(Item::BrowserCache),
            0,
            "but promises nothing"
        );
    }
}
