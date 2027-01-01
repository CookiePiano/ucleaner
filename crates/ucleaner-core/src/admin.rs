//! The work that needs an administrator, and how the helper reports it.

use std::fmt;
use std::io;
use std::os::fd::{AsFd as _, OwnedFd};
use std::process::{Command, Stdio};
use std::str::FromStr;

use rustix::fs::{FlockOperation, Mode, OFlags, fcntl_lock, openat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::crash::{self, Owner};
use crate::sweep::{Action, HardLinks, Tally, open_child_folder, open_folder, sweep_files_by};
use crate::{Item, Places, Retention, journal, snap};

const APT_ARCHIVES: [&str; 4] = ["var", "cache", "apt", "archives"];
/// Held by every program that installs or removes packages.
const DPKG_DIR: [&str; 3] = ["var", "lib", "dpkg"];
const DPKG_LOCK_FILE: &std::ffi::CStr = c"lock-frontend";

/// One thing the helper can do. There is no way to name a path or a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    AptCache,
    Journal(Retention),
    CrashReports,
    SnapRevisions,
}

impl Task {
    pub const ALL: [Self; 6] = [
        Self::AptCache,
        Self::Journal(Retention::OneDay),
        Self::Journal(Retention::SevenDays),
        Self::Journal(Retention::ThirtyDays),
        Self::CrashReports,
        Self::SnapRevisions,
    ];

    /// The argument that stands for this task.
    pub const fn name(self) -> &'static str {
        match self {
            Self::AptCache => "apt-cache",
            Self::Journal(Retention::OneDay) => "journal-1d",
            Self::Journal(Retention::SevenDays) => "journal-7d",
            Self::Journal(Retention::ThirtyDays) => "journal-30d",
            Self::CrashReports => "crash-reports",
            Self::SnapRevisions => "snap-revisions",
        }
    }

    pub const fn item(self) -> Item {
        match self {
            Self::AptCache => Item::AptCache,
            Self::Journal(_) => Item::Journal,
            Self::CrashReports => Item::CrashReports,
            Self::SnapRevisions => Item::SnapRevisions,
        }
    }
}

/// An argument that stands for no task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownTask;

impl fmt::Display for UnknownTask {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("unknown task")
    }
}

impl std::error::Error for UnknownTask {}

impl FromStr for Task {
    type Err = UnknownTask;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|task| task.name() == name)
            .ok_or(UnknownTask)
    }
}

/// Why something was not cleaned. Every cause has its own code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    /// Another program installs or removes packages right now.
    AptBusy,
    AptFailed,
    JournalUnreadable,
    JournalIncomplete,
    CrashUnreadable,
    CrashIncomplete,
    SnapUnavailable,
    SnapIncomplete,
}

/// What the helper tells the app, one JSON document on each line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum Report {
    /// The password was right and the work begins.
    Ready,
    Ok {
        item: Item,
        bytes: u64,
    },
    Skipped {
        item: Item,
        cause: Cause,
    },
    Failed {
        item: Item,
        bytes: u64,
        cause: Cause,
    },
}

/// Does the work. Must run as an administrator.
pub fn run(places: &Places, task: Task) -> Report {
    let item = task.item();
    match task {
        Task::AptCache => clean_apt(places),
        Task::Journal(retention) => report(
            item,
            &journal::sweep(places, retention, Action::Remove),
            Cause::JournalUnreadable,
            Cause::JournalIncomplete,
        ),
        Task::CrashReports => report(
            item,
            &crash::sweep(places, Owner::Anyone, Action::Remove),
            Cause::CrashUnreadable,
            Cause::CrashIncomplete,
        ),
        Task::SnapRevisions => report(
            item,
            &snap::remove(places),
            Cause::SnapUnavailable,
            Cause::SnapIncomplete,
        ),
    }
}

fn report(item: Item, result: &io::Result<Tally>, unreadable: Cause, incomplete: Cause) -> Report {
    match result {
        &Ok(Tally { bytes, failed: 0 }) => Report::Ok { item, bytes },
        &Ok(Tally { bytes, .. }) => Report::Failed {
            item,
            bytes,
            cause: incomplete,
        },
        Err(_) => Report::Failed {
            item,
            bytes: 0,
            cause: unreadable,
        },
    }
}

/// Space of the downloaded packages.
pub(crate) fn apt_size(places: &Places) -> u64 {
    let Ok(Some(archives)) = open_folder(&places.root, &APT_ARCHIVES) else {
        return 0;
    };
    let mut links = HardLinks::default();
    let measure = |folder: &OwnedFd, links: &mut HardLinks| {
        sweep_files_by(
            folder.as_fd(),
            Action::Measure,
            links,
            |name, _| name.to_str().is_ok_and(|name| name.contains(".deb")),
            |_, _| true,
        )
        .bytes
    };
    let mut bytes = measure(&archives, &mut links);
    // Only an administrator can look into the folder of unfinished downloads.
    if let Ok(Some(partial)) = open_child_folder(archives.as_fd(), c"partial") {
        bytes = bytes.saturating_add(measure(&partial, &mut links));
    }
    bytes
}

/// Lets APT clean its own folder, unless packages are being installed.
fn clean_apt(places: &Places) -> Report {
    let item = Item::AptCache;
    let busy = Report::Skipped {
        item,
        cause: Cause::AptBusy,
    };
    // The lock stays until the end, so that no installation starts meanwhile.
    let _lock = match lock(places) {
        Ok(lock) => lock,
        Err(Errno::AGAIN | Errno::ACCESS) => return busy,
        Err(_) => None,
    };
    let before = apt_size(places);
    let output = Command::new(&places.apt_get)
        .arg("clean")
        .env_clear()
        .env("LC_ALL", "C")
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(Stdio::null())
        .output();
    let left = apt_size(places);
    let bytes = before.saturating_sub(left);
    let is_busy = || {
        output.as_ref().is_ok_and(|output| {
            String::from_utf8_lossy(&output.stderr).contains("Could not get lock")
        })
    };
    match &output {
        Ok(output) if output.status.success() => Report::Ok { item, bytes },
        // APT cleans other folders afterwards, and those may be in use.
        Ok(_) if bytes > 0 && left == 0 => Report::Ok { item, bytes },
        _ if bytes == 0 && is_busy() => busy,
        _ => Report::Failed {
            item,
            bytes,
            cause: Cause::AptFailed,
        },
    }
}

fn lock(places: &Places) -> Result<Option<OwnedFd>, Errno> {
    let Ok(Some(dir)) = open_folder(&places.root, &DPKG_DIR) else {
        return Ok(None);
    };
    let Ok(file) = openat(
        dir.as_fd(),
        DPKG_LOCK_FILE,
        OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) else {
        return Ok(None);
    };
    fcntl_lock(&file, FlockOperation::NonBlockingLockExclusive)?;
    Ok(Some(file))
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    use super::*;

    const DPKG_LOCK: &str = "var/lib/dpkg/lock-frontend";

    fn program(path: &Path, script: &str) {
        fs::write(path, format!("#!/bin/sh\n{script}\n")).expect("writable");
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("own file");
    }

    fn with_package(places: &Places) -> std::path::PathBuf {
        let package = places.root.join("var/cache/apt/archives/a_1_amd64.deb");
        fs::create_dir_all(package.parent().expect("has a parent")).expect("writable");
        fs::write(&package, vec![1; 9000]).expect("writable");
        package
    }

    #[test]
    fn names_should_be_read_back() {
        for task in Task::ALL {
            assert_eq!(task.name().parse(), Ok(task), "{}", task.name());
        }
    }

    #[test]
    fn unknown_names_should_be_refused() {
        for name in ["", "journal", "journal-2d", "/etc", "apt-cache ", "--help"] {
            assert_eq!(name.parse::<Task>(), Err(UnknownTask), "{name:?}");
        }
    }

    #[test]
    fn apt_should_report_the_space_that_is_really_free() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let package = with_package(&places);
        let size = apt_size(&places);
        program(
            &places.apt_get,
            &format!("[ \"$1\" = clean ] && /bin/rm '{}'", package.display()),
        );

        assert_eq!(
            run(&places, Task::AptCache),
            Report::Ok {
                item: Item::AptCache,
                bytes: size
            },
            "the file is gone"
        );
        assert!(size >= 9000, "the package was counted");
    }

    #[test]
    fn apt_should_wait_for_other_installations() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        with_package(&places);
        program(
            &places.apt_get,
            "echo 'E: Could not get lock /var/cache/apt/archives/lock.' >&2; exit 100",
        );

        assert_eq!(
            run(&places, Task::AptCache),
            Report::Skipped {
                item: Item::AptCache,
                cause: Cause::AptBusy
            },
            "a busy computer is no failure"
        );
    }

    #[test]
    fn packages_that_are_gone_should_count_even_if_apt_complains() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let package = with_package(&places);
        let size = apt_size(&places);
        program(
            &places.apt_get,
            &format!(
                "/bin/rm '{}'; echo 'E: Could not get lock /var/lib/apt/lists/lock.' >&2; exit 100",
                package.display()
            ),
        );

        assert_eq!(
            run(&places, Task::AptCache),
            Report::Ok {
                item: Item::AptCache,
                bytes: size
            },
            "the space is free"
        );
    }

    /// Holds the lock of dpkg in a process of its own, because a process never
    /// sees its own locks.
    #[test]
    #[ignore = "started by another test"]
    fn hold_the_lock() {
        let Some(file) = std::env::var_os("UCLEANER_TEST_LOCK") else {
            return;
        };
        let file = File::options().write(true).open(file).expect("exists");
        fcntl_lock(&file, FlockOperation::NonBlockingLockExclusive).expect("free");
        println!("\nlocked");
        let _ = io::stdin().read(&mut [0]);
    }

    #[test]
    fn apt_should_not_start_while_packages_are_installed() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let package = with_package(&places);
        program(&places.apt_get, &format!("/bin/rm '{}'", package.display()));
        let file = places.root.join(DPKG_LOCK);
        fs::create_dir_all(file.parent().expect("has a parent")).expect("writable");
        fs::write(&file, "").expect("writable");
        let mut holder = Command::new(std::env::current_exe().expect("runs"))
            .args([
                "--exact",
                "admin::tests::hold_the_lock",
                "--ignored",
                "--nocapture",
            ])
            .env("UCLEANER_TEST_LOCK", &file)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("starts");
        let output = BufReader::new(holder.stdout.take().expect("is piped"));
        assert!(
            output
                .lines()
                .map_while(Result::ok)
                .any(|line| line == "locked"),
            "the other process has the lock"
        );

        let report = run(&places, Task::AptCache);

        drop(holder.stdin.take());
        holder.wait().expect("ends");
        assert!(package.exists(), "nothing was touched");
        assert_eq!(
            report,
            Report::Skipped {
                item: Item::AptCache,
                cause: Cause::AptBusy
            },
            "the app can tell why"
        );
    }

    #[test]
    fn old_logs_and_reports_of_others_should_be_removed() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let log = places
            .root
            .join("var/log/journal/7b00ab30206641d4bccf1752067281f9/system@1.journal");
        let crash = places.root.join("var/crash/app.crash");
        for file in [&log, &crash] {
            fs::create_dir_all(file.parent().expect("has a parent")).expect("writable");
            fs::write(file, vec![1; 9000]).expect("writable");
        }
        let long_ago = SystemTime::now()
            .checked_sub(Duration::from_hours(8 * 24))
            .expect("is after 1970");
        File::options()
            .write(true)
            .open(&log)
            .and_then(|file| file.set_modified(long_ago))
            .expect("own file");

        let reports = [Task::Journal(Retention::SevenDays), Task::CrashReports]
            .map(|task| run(&places, task));

        assert!(!log.exists() && !crash.exists(), "both are gone");
        assert!(
            reports
                .iter()
                .all(|report| matches!(report, Report::Ok { bytes: 9000.., .. })),
            "{reports:?} tell the size"
        );
    }

    #[test]
    fn snaps_should_only_lose_their_old_versions() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let snaps = places.root.join("var/lib/snapd/snaps");
        fs::create_dir_all(&snaps).expect("writable");
        let installed = [
            ("editor", "1", "installed"),
            ("editor", "2", "active"),
            ("paused", "1", "installed"),
            ("paused", "2", "installed"),
            ("seeded", "1", "installed"),
            ("seeded", "2", "active"),
        ];
        for (name, revision, _) in installed {
            let file = snaps.join(format!("{name}_{revision}.snap"));
            fs::write(file, vec![1; 9000]).expect("writable");
        }
        let downloads = places.root.join("var/lib/snapd/cache");
        fs::create_dir_all(&downloads).expect("writable");
        for (name, download) in [("editor_1", "old"), ("editor_2", "current")] {
            let file = snaps.join(format!("{name}.snap"));
            fs::hard_link(file, downloads.join(download)).expect("same file system");
        }
        fs::write(downloads.join("other"), vec![1; 9000]).expect("writable");
        let seeds = places.root.join("var/lib/snapd/seed/snaps");
        fs::create_dir_all(&seeds).expect("writable");
        fs::hard_link(snaps.join("seeded_1.snap"), seeds.join("seeded_1.snap"))
            .expect("same file system");
        let list: Vec<_> = installed
            .iter()
            .map(|(name, revision, status)| {
                serde_json::json!({"name": name, "revision": revision, "status": status, "type": "app"})
            })
            .collect();
        let answer = serde_json::json!({ "result": list });
        let socket = UnixListener::bind(&places.snapd_socket).expect("free");
        std::thread::spawn(move || {
            for stream in socket.incoming() {
                let mut stream = stream.expect("the app asks");
                let _ = stream.read(&mut [0; 1000]);
                let _ = write!(stream, "HTTP/1.0 200 OK\r\n\r\n{answer}");
            }
        });
        let calls = folder.path().join("calls");
        program(
            &places.snap,
            &format!(
                "echo \"$@\" >> '{}'; /bin/rm '{}'",
                calls.display(),
                snaps.join("editor_1.snap").display()
            ),
        );

        let promised = snap::measure(&places).expect("snapd answers");
        let report = run(&places, Task::SnapRevisions);

        assert_eq!(
            fs::read_to_string(calls).expect("was called"),
            "remove --revision=1 editor\n",
            "one call, never without a version, and none that frees nothing"
        );
        assert_eq!(
            ["old", "current", "other"].map(|name| downloads.join(name).exists()),
            [false, true, true],
            "only the download of the removed version is gone"
        );
        assert_eq!(
            report,
            Report::Ok {
                item: Item::SnapRevisions,
                bytes: promised
            },
            "the promise was kept"
        );
        assert!((9000..18_000).contains(&promised), "one version");
    }

    #[test]
    fn reports_should_survive_the_way_to_the_app() {
        let report = Report::Failed {
            item: Item::SnapRevisions,
            bytes: 5,
            cause: Cause::SnapIncomplete,
        };
        let line = serde_json::to_string(&report).expect("plain data");
        assert_eq!(
            line,
            r#"{"status":"failed","item":"snap-revisions","bytes":5,"cause":"snap-incomplete"}"#,
            "the format is part of the contract"
        );
        assert_eq!(
            serde_json::from_str::<Report>(&line).expect("valid"),
            report,
            "nothing is lost"
        );
    }

    #[test]
    fn lock_should_not_follow_symlinks() {
        use std::os::unix::fs::symlink;

        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let target = folder.path().join("outside");
        fs::write(&target, "").expect("writable");
        let dpkg = places.root.join("var/lib/dpkg");
        fs::create_dir_all(&dpkg).expect("writable");
        symlink(&target, dpkg.join("lock-frontend")).expect("writable");

        assert!(
            lock(&places).expect("ignored").is_none(),
            "root helper must never open a symlinked lock file"
        );
    }
}
