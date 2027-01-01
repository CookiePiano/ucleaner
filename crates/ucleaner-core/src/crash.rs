//! Reports that programs leave behind when they crash.

use std::os::fd::AsFd as _;
use std::path::Path;

use crate::Places;
use crate::sweep::{Action, HardLinks, Tally, open_folder, space, sweep_files_by, visit_files};

const FOLDER: [&str; 2] = ["var", "crash"];

/// Whose reports to look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    /// Reports that the current user may remove.
    Me,
    /// Reports that only an administrator may remove.
    #[cfg(test)]
    Others,
    Anyone,
}

pub(crate) fn sweep(places: &Places, owner: Owner, action: Action) -> std::io::Result<Tally> {
    let Some(folder) = open_folder(&places.root, &FOLDER)? else {
        return Ok(Tally::default());
    };
    let me = rustix::process::geteuid().as_raw();
    let mut links = HardLinks::default();
    Ok(sweep_files_by(
        folder.as_fd(),
        action,
        &mut links,
        |name, _| name.to_str().is_ok_and(is_report),
        |_, stat| match owner {
            Owner::Me => stat.st_uid == me,
            #[cfg(test)]
            Owner::Others => stat.st_uid != me,
            Owner::Anyone => true,
        },
    ))
}

/// Measures own and other users' crash reports in a single directory pass.
pub(crate) fn measure(places: &Places) -> (u64, u64) {
    let Ok(Some(folder)) = open_folder(&places.root, &FOLDER) else {
        return (0, 0);
    };
    let me = rustix::process::geteuid().as_raw();
    let mut own = 0_u64;
    let mut others = 0_u64;
    let _ = visit_files(
        folder.as_fd(),
        |name| name.to_str().is_ok_and(is_report),
        |_, stat| {
            let bytes = space(stat);
            if stat.st_uid == me {
                own = own.saturating_add(bytes);
            } else {
                others = others.saturating_add(bytes);
            }
        },
    );
    (own, others)
}

fn is_report(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|extension| {
        ["crash", "upload", "uploaded"]
            .iter()
            .any(|it| extension == *it)
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn sweep_should_keep_files_that_are_no_reports() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let crash = places.root.join("var/crash");
        fs::create_dir_all(&crash).expect("writable");
        let names = [
            "app.crash",
            "app.upload",
            "app.uploaded",
            "kdump_lock",
            "crash",
        ];
        for name in names {
            fs::write(crash.join(name), "x").expect("writable");
        }

        sweep(&places, Owner::Me, Action::Remove).expect("readable");

        assert_eq!(
            names.map(|name| crash.join(name).exists()),
            [false, false, false, true, true],
            "only reports are removed"
        );
    }

    #[test]
    fn own_reports_should_not_need_an_administrator() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        fs::create_dir_all(places.root.join("var/crash")).expect("writable");
        fs::write(places.root.join("var/crash/a.crash"), vec![1; 9000]).expect("writable");

        let others = sweep(&places, Owner::Others, Action::Measure).expect("readable");

        assert_eq!(others.bytes, 0, "the file belongs to this user");
    }
}
