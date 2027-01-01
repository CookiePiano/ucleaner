//! Copies of files that browsers and other programs make for themselves.

use std::collections::BTreeSet;
use std::ffi::CStr;
use std::fs::File;
use std::io::{self, Read as _};
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::path::Path;

use rustix::fs::{Mode, OFlags, RawDir, open, openat, readlinkat_raw};
use rustix::io::Errno;

use crate::sweep::{
    Action, DIR_BUFFER_SIZE, HardLinks, Tally, child_folders, enlarge, has_space,
    open_child_folder, open_folder, open_inside_folder, sweep_tree_with,
};
use crate::{Item, Places};

/// Stands for every folder in a path.
const ANY: &str = "*";

/// A program whose cache the app knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Program {
    Firefox,
    Chrome,
    Chromium,
    Edge,
    Brave,
    Discord,
    Slack,
    Thunderbird,
    VsCode,
}

impl Program {
    pub const ALL: [Self; 9] = [
        Self::Firefox,
        Self::Chrome,
        Self::Chromium,
        Self::Edge,
        Self::Brave,
        Self::Discord,
        Self::Slack,
        Self::Thunderbird,
        Self::VsCode,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Firefox => "Firefox",
            Self::Chrome => "Chrome",
            Self::Chromium => "Chromium",
            Self::Edge => "Edge",
            Self::Brave => "Brave",
            Self::Discord => "Discord",
            Self::Slack => "Slack",
            Self::Thunderbird => "Thunderbird",
            Self::VsCode => "VS Code",
        }
    }

    /// The item that the cache of the program belongs to.
    pub const fn item(self) -> Item {
        match self {
            Self::Firefox | Self::Chrome | Self::Chromium | Self::Edge | Self::Brave => {
                Item::BrowserCache
            }
            Self::Discord | Self::Slack | Self::Thunderbird | Self::VsCode => Item::AppCache,
        }
    }

    /// Folders below the home folder that hold the caches, next to other data.
    const fn folders(self) -> &'static [&'static [&'static str]] {
        match self {
            Self::Firefox => &[
                &[".cache", "mozilla", "firefox", ANY],
                &[
                    "snap", "firefox", "common", ".cache", "mozilla", "firefox", ANY,
                ],
            ],
            Self::Chrome => &[&[".cache", "google-chrome", ANY]],
            Self::Chromium => &[
                &[".cache", "chromium", ANY],
                // The snap keeps the caches next to the other data of a profile.
                &["snap", "chromium", "common", "chromium", ANY],
            ],
            Self::Edge => &[&[".cache", "microsoft-edge", ANY]],
            Self::Brave => &[&[".cache", "BraveSoftware", "Brave-Browser", ANY]],
            Self::Discord => &[
                &[".config", "discord"],
                &["snap", "discord", ANY, ".config", "discord"],
            ],
            Self::Slack => &[
                &[".config", "Slack"],
                &["snap", "slack", ANY, ".config", "Slack"],
            ],
            Self::Thunderbird => &[
                &[".cache", "thunderbird", ANY],
                &[
                    "snap",
                    "thunderbird",
                    "common",
                    ".cache",
                    "thunderbird",
                    ANY,
                ],
            ],
            Self::VsCode => &[&[".config", "Code"]],
        }
    }

    /// Folders inside of those that the program builds again by itself.
    const fn caches(self) -> &'static [&'static str] {
        match self {
            Self::Firefox | Self::Thunderbird => &["cache2"],
            Self::Chrome | Self::Chromium | Self::Edge | Self::Brave => &["Cache", "Code Cache"],
            Self::Discord | Self::Slack => &[
                "Cache",
                "Code Cache",
                "DawnGraphiteCache",
                "DawnWebGPUCache",
                "GPUCache",
            ],
            Self::VsCode => &[
                "Cache",
                "CachedData",
                "CachedExtensionVSIXs",
                "Code Cache",
                "DawnGraphiteCache",
                "DawnWebGPUCache",
                "GPUCache",
            ],
        }
    }

    /// Whether a process belongs to this program. `path` is the full path of
    /// what it runs, or only the name when the system hides the path.
    fn owns(self, path: &str) -> bool {
        let path = path.strip_suffix(" (deleted)").unwrap_or(path);
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        match self {
            Self::Firefox => matches!(name, "firefox" | "firefox-bin" | "firefox-esr"),
            Self::Chrome => {
                name == "chrome" && (folder.contains("google") || !folder.contains("chromium"))
            }
            Self::Chromium => {
                // Linux truncates /proc/<pid>/comm to 15 bytes (TASK_COMM_LEN - 1).
                matches!(name, "chromium" | "chromium-browser" | "chromium-browse")
                    || (name == "chrome"
                        && (folder.contains("chromium") || !folder.contains("google")))
            }
            Self::Edge => name == "msedge",
            Self::Brave => name == "brave",
            Self::Discord => matches!(name, "Discord" | "discord"),
            Self::Slack => name == "slack",
            Self::Thunderbird => matches!(name, "thunderbird" | "thunderbird-bin"),
            Self::VsCode => name == "code",
        }
    }
}

/// Programs that the current user has open.
pub(crate) fn running(places: &Places) -> BTreeSet<Program> {
    let me = rustix::process::getuid().as_raw();
    let proc_dir = match open(
        places.root.join("proc"),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(dir) => dir,
        Err(Errno::NOENT) => return BTreeSet::new(),
        // Whoever cannot be seen may be open.
        Err(_) => return Program::ALL.into(),
    };
    let mut found = BTreeSet::new();
    let mut dir_buf = Vec::with_capacity(DIR_BUFFER_SIZE);
    let mut path_buf = Vec::with_capacity(32);
    let mut link_buf = [0_u8; 4096];
    let mut comm_buf = [0_u8; 64];
    let mut status_buf = String::with_capacity(2048);

    'read: loop {
        'resize: {
            let mut iter = RawDir::new(&proc_dir, dir_buf.spare_capacity_mut());
            while let Some(entry) = iter.next() {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(Errno::INVAL) => break 'resize,
                    Err(_) => break 'read,
                };
                let pid = entry.file_name().to_bytes();
                if pid.is_empty() || !pid.iter().all(u8::is_ascii_digit) {
                    continue;
                }
                let Some(exe) = process_name(
                    proc_dir.as_fd(),
                    pid,
                    &mut path_buf,
                    &mut link_buf,
                    &mut comm_buf,
                ) else {
                    continue;
                };
                let has_new_match = Program::ALL
                    .into_iter()
                    .any(|program| !found.contains(&program) && program.owns(&exe));
                if !has_new_match {
                    continue;
                }
                if belongs_to(proc_dir.as_fd(), pid, me, &mut path_buf, &mut status_buf) {
                    for program in Program::ALL {
                        if program.owns(&exe) {
                            found.insert(program);
                        }
                    }
                    if found.len() == Program::ALL.len() {
                        break 'read;
                    }
                }
            }
            break 'read;
        }
        if !enlarge(&mut dir_buf) {
            return Program::ALL.into();
        }
    }
    found
}

fn proc_subpath<'a>(buf: &'a mut Vec<u8>, pid: &[u8], suffix: &[u8]) -> &'a CStr {
    buf.clear();
    buf.extend_from_slice(pid);
    buf.push(b'/');
    buf.extend_from_slice(suffix);
    buf.push(0);
    CStr::from_bytes_with_nul(buf).expect("pid and suffix contain no interior nul bytes")
}

/// Path or name of what a process runs, before checking its owner.
fn process_name<'a>(
    proc_dir: BorrowedFd<'_>,
    pid: &[u8],
    path_buf: &mut Vec<u8>,
    link_buf: &'a mut [u8; 4096],
    comm_buf: &'a mut [u8; 64],
) -> Option<std::borrow::Cow<'a, str>> {
    let exe_path = proc_subpath(path_buf, pid, b"exe");
    if let Ok(len) = readlinkat_raw(proc_dir, exe_path, &mut link_buf[..]) {
        return Some(String::from_utf8_lossy(&link_buf[..len]));
    }
    let comm_path = proc_subpath(path_buf, pid, b"comm");
    let fd = openat(
        proc_dir,
        comm_path,
        OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let len = File::from(fd).read(&mut comm_buf[..]).ok()?;
    let trimmed = comm_buf[..len].trim_ascii();
    Some(String::from_utf8_lossy(trimmed))
}

fn belongs_to(
    proc_dir: BorrowedFd<'_>,
    pid: &[u8],
    user: u32,
    path_buf: &mut Vec<u8>,
    status_buf: &mut String,
) -> bool {
    let status_path = proc_subpath(path_buf, pid, b"status");
    let Ok(fd) = openat(
        proc_dir,
        status_path,
        OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    ) else {
        return false;
    };
    status_buf.clear();
    if File::from(fd).read_to_string(status_buf).is_err() {
        return false;
    }
    status_buf
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|rest| rest.split_whitespace().next())
        .is_some_and(|owner| owner.parse() == Ok(user))
}

/// Counts or removes the caches of a program.
pub(crate) fn sweep(places: &Places, program: Program, action: Action) -> Tally {
    let mut tally = Tally::default();
    let Some(home) = places.home() else {
        return tally;
    };
    let mut links = HardLinks::default();
    for_each_cache_folder(home, program, |folder| {
        match folder {
            Ok(folder) => tally += sweep_tree_with(folder.as_fd(), action, &mut links),
            Err(_) => tally.failed += 1,
        }
        true
    });
    tally
}

/// Returns true as soon as any reclaimable cache entry or error is found.
pub(crate) fn has_cache(places: &Places, program: Program) -> bool {
    let Some(home) = places.home() else {
        return false;
    };
    let mut found = false;
    let mut links = HardLinks::default();
    for_each_cache_folder(home, program, |folder| {
        let hit = match folder {
            Ok(folder) => has_space(folder.as_fd(), &mut links),
            Err(_) => true,
        };
        if hit {
            found = true;
            return false;
        }
        true
    });
    found
}

fn for_each_cache_folder(
    home: &Path,
    program: Program,
    mut visit: impl FnMut(io::Result<OwnedFd>) -> bool,
) {
    let caches = program.caches();
    for pattern in program.folders() {
        let Some(place) = pattern.iter().position(|part| *part == ANY) else {
            let base = match open_folder(home, pattern) {
                Ok(Some(folder)) => folder,
                Ok(None) => continue,
                Err(error) => {
                    if !visit(Err(error)) {
                        return;
                    }
                    continue;
                }
            };
            if !visit_caches(base.as_fd(), caches, &mut visit) {
                return;
            }
            continue;
        };
        let (before, after) = (&pattern[..place], &pattern[place + 1..]);
        let parent = match open_folder(home, before) {
            Ok(Some(folder)) => folder,
            Ok(None) => continue,
            Err(error) => {
                if !visit(Err(error)) {
                    return;
                }
                continue;
            }
        };
        let children = match child_folders(parent.as_fd()) {
            Ok(children) => children,
            Err(error) => {
                if !visit(Err(error)) {
                    return;
                }
                continue;
            }
        };
        for child in children {
            let mut folder = match open_child_folder(parent.as_fd(), child.as_c_str()) {
                Ok(Some(folder)) => folder,
                Ok(None) => continue,
                Err(error) => {
                    if !visit(Err(error)) {
                        return;
                    }
                    continue;
                }
            };
            let mut ok = true;
            for part in after {
                match open_child_folder(folder.as_fd(), *part) {
                    Ok(Some(next)) => folder = next,
                    Ok(None) => {
                        ok = false;
                        break;
                    }
                    Err(error) => {
                        ok = false;
                        if !visit(Err(error)) {
                            return;
                        }
                        break;
                    }
                }
            }
            if ok && !visit_caches(folder.as_fd(), caches, &mut visit) {
                return;
            }
        }
    }
}

fn visit_caches(
    base: BorrowedFd<'_>,
    caches: &[&str],
    visit: &mut impl FnMut(io::Result<OwnedFd>) -> bool,
) -> bool {
    for cache in caches {
        match open_inside_folder(base, *cache) {
            Ok(Some(folder)) => {
                if !visit(Ok(folder)) {
                    return false;
                }
            }
            Ok(None) => {}
            Err(error) => {
                if !visit(Err(error)) {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    fn process(places: &Places, id: u32, user: u32, program: &str) {
        let folder = places.root.join("proc").join(id.to_string());
        fs::create_dir_all(&folder).expect("writable");
        fs::write(
            folder.join("status"),
            format!("Name:\tx\nUid:\t{user}\t0\t0\t0\n"),
        )
        .expect("writable");
        if program.starts_with('/') {
            symlink(program, folder.join("exe")).expect("writable");
        } else {
            fs::write(folder.join("comm"), format!("{program}\n")).expect("writable");
        }
    }

    #[test]
    fn running_should_find_programs_of_this_user() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let me = rustix::process::getuid().as_raw();
        process(&places, 10, me, "/opt/google/chrome/chrome (deleted)");
        process(&places, 11, me, "/snap/firefox/99/usr/lib/firefox/firefox");
        process(&places, 12, me + 1, "/opt/microsoft/msedge/msedge");
        process(&places, 13, me, "brave");
        process(&places, 14, me, "/usr/bin/bash");
        process(&places, 15, me, "/snap/code/210/usr/share/code/code");

        assert_eq!(
            running(&places).into_iter().collect::<Vec<_>>(),
            [
                Program::Firefox,
                Program::Chrome,
                Program::Brave,
                Program::VsCode
            ],
            "updated, packaged and hidden programs count, other users do not"
        );
    }

    #[test]
    fn every_program_should_count_as_open_if_nobody_can_tell() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        fs::create_dir_all(&places.root).expect("writable");
        fs::write(places.root.join("proc"), "no folder").expect("writable");

        assert_eq!(running(&places), Program::ALL.into(), "better safe");
    }

    #[test]
    fn chrome_and_chromium_should_not_be_mixed_up() {
        let owners = |path: &str| {
            Program::ALL
                .into_iter()
                .filter(|program| program.owns(path))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            owners("/opt/google/chrome/chrome"),
            [Program::Chrome],
            "Chrome has its own folder"
        );
        assert_eq!(
            owners("/snap/chromium/3000/usr/lib/chromium-browser/chrome"),
            [Program::Chromium],
            "the program of Chromium is called chrome too"
        );
        assert_eq!(
            owners("chrome"),
            [Program::Chrome, Program::Chromium],
            "without a path it could be either, so both are left alone"
        );
        assert_eq!(
            owners("/home/me/google/chromium/chrome"),
            [Program::Chrome, Program::Chromium],
            "the same if the path names both"
        );
    }

    #[test]
    fn the_chromium_snap_should_keep_the_rest_of_its_profile() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let profile = folder
            .path()
            .join("home/snap/chromium/common/chromium/Default");
        for name in [
            "Cache/Cache_Data/f_1",
            "Code Cache/js/x",
            "Login Data",
            "Cookies",
        ] {
            let path = profile.join(name);
            fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
            fs::write(path, vec![1; 9000]).expect("writable");
        }

        sweep(&places, Program::Chromium, Action::Remove);

        let left = ["Cache/Cache_Data", "Code Cache/js", "Login Data", "Cookies"]
            .map(|name| profile.join(name).exists());
        assert_eq!(left, [false, false, true, true], "passwords are next door");
    }

    #[test]
    fn apps_should_keep_their_settings_and_sign_ins() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let home = folder.path().join("home");
        let gone = [
            ".config/Code/Cache/Cache_Data/f_1",
            ".config/Code/CachedData/0123/chrome/js/x",
            "snap/discord/250/.config/discord/Code Cache/js/x",
            "snap/discord/251/.config/discord/Cache/Cache_Data/f_1",
            ".config/discord/DawnWebGPUCache/data_0",
        ];
        let kept = [
            ".config/Code/User/settings.json",
            ".config/Code/Backups/unsaved",
            "snap/discord/251/.config/discord/Cookies",
            "snap/discord/251/.config/discord/Local Storage/leveldb/1.log",
            "snap/discord/common/Cache/x",
            // The package of Discord keeps the program itself there.
            ".config/discord/app-1.0.177/Discord",
            ".config/discord/Service Worker/CacheStorage/x",
        ];
        for path in gone.iter().chain(&kept) {
            let path = home.join(path);
            fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
            fs::write(path, vec![1; 9000]).expect("writable");
        }

        for program in [Program::VsCode, Program::Discord] {
            let tally = sweep(&places, program, Action::Remove);
            assert!(tally.bytes >= 18_000, "{program:?} is cleaned");
        }

        assert_eq!(
            gone.map(|path| home.join(path).exists()),
            [false; 5],
            "caches go, in every version of a snap"
        );
        assert_eq!(
            kept.map(|path| home.join(path).exists()),
            [true; 7],
            "everything next to them stays"
        );
    }

    #[test]
    fn sweep_should_keep_everything_but_the_caches() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let home = folder.path().join("home");
        let gone = [
            ".cache/google-chrome/Default/Cache/Cache_Data/f_1",
            ".cache/google-chrome/Profile 1/Code Cache/js/x",
        ];
        let kept = [
            ".cache/google-chrome/Default/image_cache/x",
            ".config/google-chrome/Default/Cookies",
            ".cache/uv/wheel",
        ];
        for path in gone.iter().chain(&kept) {
            let path = home.join(path);
            fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
            fs::write(path, vec![1; 9000]).expect("writable");
        }

        let tally = sweep(&places, Program::Chrome, Action::Remove);

        assert!(tally.bytes >= 18_000, "both profiles are cleaned");
        assert!(
            gone.iter().all(|path| !home.join(path).exists()),
            "caches go"
        );
        assert!(
            kept.iter().all(|path| home.join(path).exists()),
            "rest stays"
        );
    }

    #[test]
    fn truncated_chromium_comm_name_should_be_recognized() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let me = rustix::process::getuid().as_raw();
        process(&places, 20, me, "chromium-browse");

        assert_eq!(
            running(&places).into_iter().collect::<Vec<_>>(),
            [Program::Chromium],
            "Linux truncates /proc/<pid>/comm to 15 bytes"
        );
    }

    #[test]
    fn non_utf8_profile_folders_should_be_cleaned() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt as _;

        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let cache = folder
            .path()
            .join("home/.cache/google-chrome")
            .join(OsStr::from_bytes(b"profile_\xff\xfe"))
            .join("Cache/data");
        fs::create_dir_all(cache.parent().expect("has a parent")).expect("writable");
        fs::write(&cache, vec![1; 9000]).expect("writable");

        let measured = sweep(&places, Program::Chrome, Action::Measure);
        let removed = sweep(&places, Program::Chrome, Action::Remove);

        assert!(
            measured.bytes >= 9000,
            "non-UTF-8 profile folder is scanned"
        );
        assert_eq!(measured, removed, "measure and remove agree");
        assert!(
            !cache.exists(),
            "cache file inside non-UTF-8 profile is gone"
        );
    }
}
