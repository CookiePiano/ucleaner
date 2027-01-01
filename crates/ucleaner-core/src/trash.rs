//! The trash in the home folder.

use std::ffi::CString;
use std::io;
use std::os::fd::AsFd as _;

use crate::Places;
use crate::sweep::{
    Action, HardLinks, Tally, exists, open_folder, open_inside_folder, sweep_discarded_with,
    sweep_files_by,
};

const TRASH: [&str; 3] = [".local", "share", "Trash"];

/// Counts or empties the trash. The record of a file, which knows where it came
/// from, stays as long as the file does.
pub(crate) fn sweep(places: &Places, action: Action) -> io::Result<Tally> {
    let mut tally = Tally::default();
    let Some(home) = places.home() else {
        return Ok(tally);
    };
    let Some(trash) = open_folder(home, &TRASH)? else {
        return Ok(tally);
    };
    let files = open_inside_folder(trash.as_fd(), c"files")?;
    if files.is_none() && exists(trash.as_fd(), c"files") {
        // The files are kept somewhere else, where only their records lead back from.
        return Ok(tally);
    }
    let mut links = HardLinks::default();
    if let Some(files) = &files {
        tally += sweep_discarded_with(files.as_fd(), action, &mut links);
    }
    // From here on something may be gone already, which has to be counted.
    match open_inside_folder(trash.as_fd(), c"info") {
        Ok(Some(records)) => {
            tally += sweep_files_by(
                records.as_fd(),
                action,
                &mut links,
                |name, _| {
                    name.to_bytes()
                        .strip_suffix(b".trashinfo")
                        .is_some_and(|stem| !stem.is_empty())
                },
                |name, _| {
                    if action == Action::Measure {
                        return true;
                    }
                    let Some(file) = name
                        .to_bytes()
                        .strip_suffix(b".trashinfo")
                        .and_then(|stem| CString::new(stem).ok())
                    else {
                        return false;
                    };
                    !files
                        .as_ref()
                        .is_some_and(|files| exists(files.as_fd(), &file))
                },
            );
        }
        Ok(None) => {}
        Err(_) => tally.failed += 1,
    }
    match open_inside_folder(trash.as_fd(), c"expunged") {
        Ok(Some(leftovers)) => tally += sweep_discarded_with(leftovers.as_fd(), action, &mut links),
        Ok(None) => {}
        Err(_) => tally.failed += 1,
    }
    Ok(tally)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::Path;

    use super::*;

    fn mode(path: &Path) -> u32 {
        let data = fs::metadata(path).expect("still there");
        data.permissions().mode() & 0o777
    }

    #[test]
    fn a_file_that_stays_should_keep_its_record() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let trash = folder.path().join("home/.local/share/Trash");
        // Nested too deeply to be removed.
        let deep = format!("files/project/{}file", "d/".repeat(450));
        for path in [
            deep.as_str(),
            "files/letter.txt",
            "info/project.trashinfo",
            "info/letter.txt.trashinfo",
            "info/gone.trashinfo",
            "expunged/123/file",
        ] {
            let path = trash.join(path);
            fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
            fs::write(path, "x").expect("writable");
        }
        let locked = trash.join("files/project");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o550)).expect("own folder");

        let tally = sweep(&places, Action::Remove).expect("readable");

        assert_eq!(mode(&locked), 0o550, "it comes back the way it was");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("own folder");
        let left = [
            deep.as_str(),
            "info/project.trashinfo",
            "files/letter.txt",
            "info/letter.txt.trashinfo",
            "info/gone.trashinfo",
            "expunged/123",
        ]
        .map(|path| trash.join(path).exists());
        assert_eq!(
            left,
            [true, true, false, false, false, false],
            "only the deep file can still be restored"
        );
        assert_eq!(tally.failed, 1, "the deep file is reported");
    }

    #[test]
    fn locked_folders_should_go_like_everything_else() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let trash = folder.path().join("home/.local/share/Trash");
        let outside = folder.path().join("photos");
        for path in [
            trash.join("files/module/locked/hidden/file"),
            trash.join("info/module.trashinfo"),
            trash.join("expunged/1/locked/file"),
            outside.join("holiday.jpg"),
        ] {
            fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
            fs::write(path, vec![1; 9000]).expect("writable");
        }
        symlink(&outside, trash.join("files/module/photos")).expect("writable");
        for (path, mode) in [
            (trash.join("files/module/locked/hidden"), 0o000),
            (trash.join("files/module/locked"), 0o555),
            (trash.join("files/module"), 0o555),
            (trash.join("expunged/1/locked"), 0o500),
            (outside.clone(), 0o555),
        ] {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("own folder");
        }

        let tally = sweep(&places, Action::Remove).expect("readable");

        assert_eq!(tally.failed, 0, "the owner may remove them");
        assert!(tally.bytes >= 18_000, "both files count: {tally:?}");
        let left = ["files/module", "info/module.trashinfo", "expunged/1"]
            .map(|path| trash.join(path).exists());
        assert_eq!(left, [false; 3], "nothing is left");
        assert!(
            outside.join("holiday.jpg").exists(),
            "a link is only a link"
        );
        assert_eq!(mode(&outside), 0o555, "and its target stays locked");
    }

    #[test]
    fn records_should_stay_if_the_files_are_somewhere_else() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let trash = folder.path().join("home/.local/share/Trash");
        let record = trash.join("info/letter.txt.trashinfo");
        let file = folder.path().join("disk/letter.txt");
        for path in [&record, &file] {
            fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
            fs::write(path, "x").expect("writable");
        }
        symlink(folder.path().join("disk"), trash.join("files")).expect("writable");

        let tally = sweep(&places, Action::Remove).expect("readable");

        assert!(
            file.exists() && record.exists(),
            "the file can still be restored"
        );
        assert_eq!(tally, Tally::default(), "nothing is claimed");
    }

    #[test]
    fn a_later_failure_should_not_hide_what_is_gone() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let trash = folder.path().join("home/.local/share/Trash");
        for path in ["files/film", "info/film.trashinfo", "expunged/1/old"] {
            let path = trash.join(path);
            fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
            fs::write(path, vec![1; 9000]).expect("writable");
        }
        let locked = trash.join("info");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("own folder");

        let tally = sweep(&places, Action::Remove);

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("own folder");
        let tally = tally.expect("the files were readable");
        assert!(tally.bytes >= 18_000, "both files count: {tally:?}");
        assert_eq!(tally.failed, 1, "and the failure does too");
    }

    #[test]
    fn non_trashinfo_files_in_info_should_stay() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let trash = folder.path().join("home/.local/share/Trash");
        for path in [
            "files/letter.txt",
            "info/letter.txt.trashinfo",
            "info/.goutputstream-abc",
            "info/.trashinfo",
        ] {
            let path = trash.join(path);
            fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
            fs::write(path, vec![1; 9000]).expect("writable");
        }

        let measured = sweep(&places, Action::Measure).expect("readable");
        let removed = sweep(&places, Action::Remove).expect("readable");

        assert_eq!(measured, removed, "only real trash entries count");
        assert_eq!(
            [
                "files/letter.txt",
                "info/letter.txt.trashinfo",
                "info/.goutputstream-abc",
                "info/.trashinfo",
            ]
            .map(|path| trash.join(path).exists()),
            [false, false, true, true],
            "temporary and malformed entries in info stay"
        );
    }

    #[test]
    fn hard_linked_files_inside_trash_should_be_measured_and_removed() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let trash = folder.path().join("home/.local/share/Trash");
        let first = trash.join("files/a");
        let second = trash.join("expunged/b");
        fs::create_dir_all(first.parent().expect("has a parent")).expect("writable");
        fs::create_dir_all(second.parent().expect("has a parent")).expect("writable");
        fs::write(&first, vec![1; 10_000]).expect("writable");
        fs::hard_link(&first, &second).expect("same file system");

        let measured = sweep(&places, Action::Measure).expect("readable");
        let removed = sweep(&places, Action::Remove).expect("readable");

        assert!(measured.bytes >= 10_000, "both links are in trash");
        assert_eq!(measured, removed, "measure agrees with remove");
    }
}
