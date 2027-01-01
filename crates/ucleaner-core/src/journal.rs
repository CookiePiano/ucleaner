//! Old logs of the system.
//!
//! `journalctl --vacuum-time` compares the first entry of a file with the limit
//! and so removes recent entries too. These rules look at the last change
//! instead: a file goes only when everything in it is older than the limit.

use std::os::fd::AsFd as _;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::sweep::{
    Action, HardLinks, Tally, child_folders, open_folder, open_inside_folder, space,
    sweep_files_by, visit_files,
};
use crate::{Places, Retention};

const FOLDER: [&str; 3] = ["var", "log", "journal"];

pub(crate) fn sweep(
    places: &Places,
    retention: Retention,
    action: Action,
) -> std::io::Result<Tally> {
    let Some(journals) = open_folder(&places.root, &FOLDER)? else {
        return Ok(Tally::default());
    };
    let now = unix_now()?;
    let limit = now.saturating_sub(retention.seconds());
    let mut tally = Tally::default();
    let mut links = HardLinks::default();
    for machine in child_folders(journals.as_fd())? {
        if !machine.to_str().is_ok_and(is_machine) {
            continue;
        }
        match open_inside_folder(journals.as_fd(), machine.as_c_str()) {
            Ok(Some(folder)) => {
                tally += sweep_files_by(
                    folder.as_fd(),
                    action,
                    &mut links,
                    |name, _| name.to_str().is_ok_and(is_archive),
                    |_, stat| stat.st_mtime < limit,
                );
            }
            Ok(None) => {}
            // The logs of other folders may be gone already.
            Err(_) => tally.failed += 1,
        }
    }
    Ok(tally)
}

/// Measures all retention buckets in a single pass with one timestamp snapshot.
pub(crate) fn measure(places: &Places) -> [u64; 3] {
    let Ok(Some(journals)) = open_folder(&places.root, &FOLDER) else {
        return [0; 3];
    };
    let Ok(now) = unix_now() else {
        return [0; 3];
    };
    let limits = Retention::ALL.map(|retention| now.saturating_sub(retention.seconds()));
    let mut totals = [0_u64; 3];
    let Ok(machines) = child_folders(journals.as_fd()) else {
        return totals;
    };
    for machine in machines {
        if !machine.to_str().is_ok_and(is_machine) {
            continue;
        }
        let Ok(Some(folder)) = open_inside_folder(journals.as_fd(), machine.as_c_str()) else {
            continue;
        };
        let _ = visit_files(
            folder.as_fd(),
            |name| name.to_str().is_ok_and(is_archive),
            |_, stat| {
                let bytes = space(stat);
                for (total, limit) in totals.iter_mut().zip(limits) {
                    if stat.st_mtime < limit {
                        *total = total.saturating_add(bytes);
                    }
                }
            },
        );
    }
    totals
}

fn unix_now() -> std::io::Result<i64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|age| i64::try_from(age.as_secs()).ok())
        .ok_or_else(|| std::io::Error::other("the clock is before 1970"))
}

/// Folders are named after the machine, with an optional namespace.
fn is_machine(name: &str) -> bool {
    let id = name.split_once('.').map_or(name, |(id, _)| id);
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Files that are still being written have no `@` in their name.
fn is_archive(name: &str) -> bool {
    name.contains('@') && (name.ends_with(".journal") || name.ends_with(".journal~"))
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::*;

    const MACHINE: &str = "7b00ab30206641d4bccf1752067281f9";

    fn log(places: &Places, name: &str, days_since_last_entry: u64) -> PathBuf {
        let path = places.root.join("var/log/journal").join(MACHINE).join(name);
        fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
        fs::write(&path, vec![1; 9000]).expect("writable");
        let time = SystemTime::now() - Duration::from_secs(days_since_last_entry * 86_400 + 60);
        File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(time))
            .expect("own file");
        path
    }

    fn places(folder: &Path) -> Places {
        Places::below(folder)
    }

    #[test]
    fn a_log_with_recent_entries_should_stay_even_if_it_began_long_ago() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = places(folder.path());
        // The name carries the time of the first entry, here 2020-01-01.
        let mixed = log(&places, "system@a-1-00059b0a5c2e0000.journal", 2);
        let old = log(&places, "system@a-0-00059b0a5c2e0000.journal", 8);

        sweep(&places, Retention::SevenDays, Action::Remove).expect("readable");

        assert_eq!(
            (mixed.exists(), old.exists()),
            (true, false),
            "only logs without recent entries go"
        );
    }

    #[test]
    fn a_log_in_use_should_stay() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = places(folder.path());
        let active = log(&places, "system.journal", 90);

        sweep(&places, Retention::OneDay, Action::Remove).expect("readable");

        assert!(active.exists(), "the journal service still writes to it");
    }

    #[test]
    fn retention_should_decide_what_is_old() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = places(folder.path());
        for days in [0, 2, 10, 40] {
            log(&places, &format!("user-1000@{days}.journal"), days);
        }
        let one = sweep(&places, Retention::ThirtyDays, Action::Measure)
            .expect("readable")
            .bytes;

        let counts = Retention::ALL.map(|retention| {
            let tally = sweep(&places, retention, Action::Measure).expect("readable");
            tally.bytes / one
        });

        assert_eq!(counts, [3, 2, 1], "a longer time keeps more logs");
    }

    #[test]
    fn other_folders_should_stay() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = places(folder.path());
        let remote = places.root.join("var/log/journal/remote/a@b.journal");
        fs::create_dir_all(remote.parent().expect("has a parent")).expect("writable");
        fs::write(&remote, "x").expect("writable");
        File::options()
            .write(true)
            .open(&remote)
            .and_then(|file| file.set_modified(UNIX_EPOCH))
            .expect("own file");

        sweep(&places, Retention::OneDay, Action::Remove).expect("readable");

        assert!(remote.exists(), "logs of other computers are not ours");
    }
}
