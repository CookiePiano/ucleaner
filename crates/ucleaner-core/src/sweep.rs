//! Measures and removes files without ever leaving the folder it was given.
//!
//! All work happens relative to open folders. Symbolic links are never followed
//! and mounts are never entered, so a path that somebody swaps in the middle of
//! the work cannot redirect it.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::io;
use std::ops::AddAssign;
use std::os::fd::{AsFd, AsRawFd as _, BorrowedFd, OwnedFd};
use std::path::Path;

use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RawDir, ResolveFlags, SeekFrom, Stat, chmod, open, openat,
    openat2, seek, statat, unlinkat,
};
use rustix::io::Errno;

/// Folders nested deeper than this are left alone.
const DEPTH_LIMIT: usize = 400;
/// Unit of `st_blocks`, independent of the file system.
const BLOCK: u64 = 512;
pub(crate) const DIR_BUFFER_SIZE: usize = 32 * 1024;
/// No name needs more, so a larger buffer would not help either.
const DIR_BUFFER_LIMIT: usize = 1024 * 1024;

/// Whether to count only or to remove as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Measure,
    Remove,
}

/// What to do with folders that do not let their owner change them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Locks {
    Respect,
    Open,
}

/// What was counted or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Tally {
    /// Disk space in bytes.
    pub(crate) bytes: u64,
    /// Entries that could not be read or removed.
    pub(crate) failed: u64,
}

impl AddAssign for Tally {
    fn add_assign(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.failed = self.failed.saturating_add(other.failed);
    }
}

const FAILED: Tally = Tally {
    bytes: 0,
    failed: 1,
};

/// Tracks hard-linked files seen during measurement so intra-item links count
/// once all of their names are accounted for, while external links stay zero.
#[derive(Debug, Default)]
pub(crate) struct HardLinks(HashMap<(u64, u64), u64>);

impl HardLinks {
    fn space(&mut self, stat: &Stat) -> u64 {
        if stat.st_nlink <= 1 {
            return content(stat);
        }
        let seen = self.0.entry((stat.st_dev, stat.st_ino)).or_insert(0);
        *seen = seen.saturating_add(1);
        if *seen == stat.st_nlink {
            content(stat)
        } else {
            0
        }
    }
}

struct DirBuffers(Vec<Vec<u8>>);

impl DirBuffers {
    const fn new() -> Self {
        Self(Vec::new())
    }

    fn take(&mut self) -> Vec<u8> {
        self.0
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(DIR_BUFFER_SIZE))
    }

    fn put(&mut self, buf: Vec<u8>) {
        self.0.push(buf);
    }
}

/// Opens a folder below `base`. Nothing after `base` may be a symbolic link.
///
/// `None` means that there is no such folder.
pub(crate) fn open_folder(base: &Path, parts: &[&str]) -> io::Result<Option<OwnedFd>> {
    let mut folder = match open(base, folder_flags(), Mode::empty()) {
        Ok(folder) => folder,
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    for part in parts {
        let Some(child) = open_child_folder(folder.as_fd(), *part)? else {
            return Ok(None);
        };
        folder = child;
    }
    Ok(Some(folder))
}

/// Opens a direct child folder without following symbolic links.
pub(crate) fn open_child_folder(
    parent: BorrowedFd<'_>,
    name: impl rustix::path::Arg,
) -> io::Result<Option<OwnedFd>> {
    match open_child(parent, name) {
        Ok(child) => Ok(Some(child)),
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Opens a direct child folder whose contents may be removed, refusing mounts
/// and symbolic links.
pub(crate) fn open_inside_folder(
    parent: BorrowedFd<'_>,
    name: impl rustix::path::Arg,
) -> io::Result<Option<OwnedFd>> {
    match open_inside(parent, name, folder_flags()) {
        Ok(folder) => Ok(Some(folder)),
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP | Errno::XDEV) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Opens a folder whose content may be removed as a whole.
///
/// If something is mounted there it belongs to somebody else, and the folder
/// counts as missing, as a symbolic link does. Folders on the way may be mounts,
/// because many people keep their files on a disk of their own.
pub(crate) fn open_contents(base: &Path, parts: &[&str]) -> io::Result<Option<OwnedFd>> {
    let Some((name, before)) = parts.split_last() else {
        return Ok(None);
    };
    let Some(parent) = open_folder(base, before)? else {
        return Ok(None);
    };
    open_inside_folder(parent.as_fd(), *name)
}

/// Names of the folders directly inside `folder`.
pub(crate) fn child_folders(folder: BorrowedFd<'_>) -> io::Result<Vec<CString>> {
    rewind_dir(folder)?;
    let mut buffers = DirBuffers::new();
    let mut names = Vec::new();
    for_each_entry(folder, &mut buffers, |_, name, file_type, _| {
        let is_dir = match file_type {
            FileType::Directory => true,
            FileType::Unknown => statat(folder, name, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode).is_dir()),
            _ => false,
        };
        if is_dir {
            names.push(name.to_owned());
        }
        true
    })?;
    Ok(names)
}

/// Counts or removes everything inside `folder`, but not `folder` itself.
pub(crate) fn sweep_tree(folder: BorrowedFd<'_>, action: Action) -> Tally {
    let mut links = HardLinks::default();
    sweep_tree_with(folder, action, &mut links)
}

/// Like [`sweep_tree`], sharing hard-link tracking across multiple trees of one item.
pub(crate) fn sweep_tree_with(
    folder: BorrowedFd<'_>,
    action: Action,
    links: &mut HardLinks,
) -> Tally {
    if rewind_dir(folder).is_err() {
        return FAILED;
    }
    let mut buffers = DirBuffers::new();
    sweep_level(folder, action, Locks::Respect, 0, &mut buffers, links)
}

/// Like [`sweep_tree`], but also removes what is inside of locked folders, as the
/// file manager does. Only for things that the user has thrown away.
pub(crate) fn sweep_discarded_with(
    folder: BorrowedFd<'_>,
    action: Action,
    links: &mut HardLinks,
) -> Tally {
    if rewind_dir(folder).is_err() {
        return FAILED;
    }
    let mut buffers = DirBuffers::new();
    sweep_level(folder, action, Locks::Open, 0, &mut buffers, links)
}

/// Returns true as soon as any file with reclaimable space or any error is found.
pub(crate) fn has_space(folder: BorrowedFd<'_>, links: &mut HardLinks) -> bool {
    if rewind_dir(folder).is_err() {
        return true;
    }
    let mut buffers = DirBuffers::new();
    has_space_level(folder, 0, &mut buffers, links)
}

/// Counts or removes the regular files directly inside `folder` that `wanted` picks.
#[cfg(test)]
pub(crate) fn sweep_files(
    folder: BorrowedFd<'_>,
    action: Action,
    wanted: impl Fn(&CStr, &Stat) -> bool,
) -> Tally {
    let mut links = HardLinks::default();
    sweep_files_by(folder, action, &mut links, |_, _| true, wanted)
}

/// Like [`sweep_files`], pre-filtering entries by name and inode before `statat`.
pub(crate) fn sweep_files_by(
    folder: BorrowedFd<'_>,
    action: Action,
    links: &mut HardLinks,
    name_ok: impl Fn(&CStr, u64) -> bool,
    wanted: impl Fn(&CStr, &Stat) -> bool,
) -> Tally {
    if rewind_dir(folder).is_err() {
        return FAILED;
    }
    let mut buffers = DirBuffers::new();
    let mut tally = Tally::default();
    let read = for_each_entry(folder, &mut buffers, |_, name, file_type, ino| {
        if !matches!(file_type, FileType::RegularFile | FileType::Unknown) || !name_ok(name, ino) {
            return true;
        }
        match statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode).is_file() && wanted(name, &stat) => {
                tally += sweep_file(folder, name, &stat, action, links);
            }
            Ok(_) | Err(Errno::NOENT) => {}
            Err(_) => tally += FAILED,
        }
        true
    });
    if read.is_err() {
        return FAILED;
    }
    tally
}

/// Visits regular files directly inside `folder` matching `name_ok`.
pub(crate) fn visit_files(
    folder: BorrowedFd<'_>,
    name_ok: impl Fn(&CStr) -> bool,
    mut visit: impl FnMut(&CStr, &Stat),
) -> io::Result<()> {
    rewind_dir(folder)?;
    let mut buffers = DirBuffers::new();
    for_each_entry(folder, &mut buffers, |_, name, file_type, _| {
        if !matches!(file_type, FileType::RegularFile | FileType::Unknown) || !name_ok(name) {
            return true;
        }
        if let Ok(stat) = statat(folder, name, AtFlags::SYMLINK_NOFOLLOW)
            && FileType::from_raw_mode(stat.st_mode).is_file()
        {
            visit(name, &stat);
        }
        true
    })
}

/// Whether there is anything with that name.
pub(crate) fn exists(folder: BorrowedFd<'_>, name: &CStr) -> bool {
    !matches!(
        statat(folder, name, AtFlags::SYMLINK_NOFOLLOW),
        Err(Errno::NOENT)
    )
}

/// Looks up a regular file, or returns `None` if there is none with that name.
pub(crate) fn find_file(folder: BorrowedFd<'_>, name: &str) -> Option<Stat> {
    statat(folder, name, AtFlags::SYMLINK_NOFOLLOW)
        .ok()
        .filter(|stat| FileType::from_raw_mode(stat.st_mode).is_file())
}

fn sweep_level(
    folder: BorrowedFd<'_>,
    action: Action,
    locks: Locks,
    depth: usize,
    buffers: &mut DirBuffers,
    links: &mut HardLinks,
) -> Tally {
    let mut tally = Tally::default();
    let read = for_each_entry(folder, buffers, |buffers, name, file_type, _| {
        let dir_mode = if file_type == FileType::Directory
            && !(action == Action::Remove && locks == Locks::Open)
        {
            Some(None)
        } else {
            let stat = match statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                Err(Errno::NOENT) => return true,
                Err(_) => {
                    tally += FAILED;
                    return true;
                }
            };
            if FileType::from_raw_mode(stat.st_mode).is_dir() {
                Some(Some(Mode::from_raw_mode(stat.st_mode)))
            } else {
                tally += sweep_file(folder, name, &stat, action, links);
                None
            }
        };
        let Some(mode) = dir_mode else {
            return true;
        };
        if depth == DEPTH_LIMIT {
            tally += FAILED;
            return true;
        }
        let is_unlocked = action == Action::Remove
            && locks == Locks::Open
            && mode.is_some_and(|mode| {
                !mode.contains(Mode::RWXU) && set_mode(folder, name, mode | Mode::RWXU).is_ok()
            });
        let mut inside = match open_inside(folder, name, folder_flags()) {
            Ok(child) => sweep_level(child.as_fd(), action, locks, depth + 1, buffers, links),
            Err(Errno::NOENT) => return true,
            Err(_) => FAILED,
        };
        // A folder that still holds something has been counted as a failure already.
        if action == Action::Remove && inside.failed == 0 {
            match unlinkat(folder, name, AtFlags::REMOVEDIR) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(_) => inside += FAILED,
            }
        }
        if is_unlocked
            && inside.failed > 0
            && let Some(mode) = mode
        {
            // It can still be restored, and then it has to be the way it was.
            let _ = set_mode(folder, name, mode);
        }
        tally += inside;
        true
    });
    if read.is_err() {
        return FAILED;
    }
    tally
}

fn has_space_level(
    folder: BorrowedFd<'_>,
    depth: usize,
    buffers: &mut DirBuffers,
    links: &mut HardLinks,
) -> bool {
    let mut found = false;
    let read = for_each_entry(folder, buffers, |buffers, name, file_type, _| {
        let is_dir = if file_type == FileType::Directory {
            true
        } else {
            let stat = match statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                Err(Errno::NOENT) => return true,
                Err(_) => {
                    found = true;
                    return false;
                }
            };
            if FileType::from_raw_mode(stat.st_mode).is_dir() {
                true
            } else {
                if links.space(&stat) > 0 {
                    found = true;
                    return false;
                }
                false
            }
        };
        if !is_dir {
            return true;
        }
        if depth == DEPTH_LIMIT {
            found = true;
            return false;
        }
        match open_inside(folder, name, folder_flags()) {
            Ok(child) => {
                if has_space_level(child.as_fd(), depth + 1, buffers, links) {
                    found = true;
                    return false;
                }
            }
            Err(Errno::NOENT) => {}
            Err(_) => {
                found = true;
                return false;
            }
        }
        true
    });
    found || read.is_err()
}

fn sweep_file(
    folder: BorrowedFd<'_>,
    name: &CStr,
    stat: &Stat,
    action: Action,
    links: &mut HardLinks,
) -> Tally {
    let bytes = match action {
        Action::Measure => links.space(stat),
        Action::Remove => space(stat),
    };
    let counted = Tally { bytes, failed: 0 };
    if action == Action::Measure {
        return counted;
    }
    match unlinkat(folder, name, AtFlags::empty()) {
        Ok(()) => counted,
        Err(Errno::NOENT) => Tally::default(),
        Err(_) => FAILED,
    }
}

/// Space that becomes free when the file goes. Another hard link would keep it.
pub(crate) fn space(stat: &Stat) -> u64 {
    if stat.st_nlink > 1 {
        return 0;
    }
    content(stat)
}

/// Space of the content of a file, however many names it has.
pub(crate) fn content(stat: &Stat) -> u64 {
    u64::try_from(stat.st_blocks)
        .unwrap_or(0)
        .saturating_mul(BLOCK)
}

fn rewind_dir(folder: BorrowedFd<'_>) -> io::Result<()> {
    seek(folder, SeekFrom::Start(0))?;
    Ok(())
}

/// Reads entries of `folder` with a reusable buffer. Stops early when `visit`
/// returns `false`.
fn for_each_entry(
    folder: BorrowedFd<'_>,
    buffers: &mut DirBuffers,
    mut visit: impl FnMut(&mut DirBuffers, &CStr, FileType, u64) -> bool,
) -> io::Result<()> {
    let mut buf = buffers.take();
    let result = 'read: loop {
        'resize: {
            let mut iter = RawDir::new(folder, buf.spare_capacity_mut());
            while let Some(entry) = iter.next() {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(Errno::INVAL) => break 'resize,
                    Err(Errno::NOENT) => break 'read Ok(()),
                    Err(error) => break 'read Err(error.into()),
                };
                let name = entry.file_name();
                if name != c"."
                    && name != c".."
                    && !visit(buffers, name, entry.file_type(), entry.ino())
                {
                    break 'read Ok(());
                }
            }
            break 'read Ok(());
        }
        if !enlarge(&mut buf) {
            break Err(Errno::INVAL.into());
        }
    };
    buffers.put(buf);
    result
}

/// Gives an empty buffer for entries more room. `false` means that it has had
/// enough already.
pub(crate) fn enlarge(buf: &mut Vec<u8>) -> bool {
    if buf.capacity() >= DIR_BUFFER_LIMIT {
        return false;
    }
    let grow = (buf.capacity() * 2).max(DIR_BUFFER_SIZE);
    buf.reserve(grow);
    true
}

fn folder_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC
}

fn open_child(folder: BorrowedFd<'_>, name: impl rustix::path::Arg) -> Result<OwnedFd, Errno> {
    openat(
        folder,
        name,
        folder_flags() | OFlags::NOFOLLOW,
        Mode::empty(),
    )
}

/// Opens a folder unless something is mounted there. A folder of the same file
/// system can be mounted too, so comparing the device number is not enough.
fn open_inside(
    folder: BorrowedFd<'_>,
    name: impl rustix::path::Arg,
    flags: OFlags,
) -> Result<OwnedFd, Errno> {
    openat2(
        folder,
        name,
        flags | OFlags::NOFOLLOW,
        Mode::empty(),
        ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS | ResolveFlags::BENEATH,
    )
}

/// Changes who may use a folder, even if it cannot be read yet.
fn set_mode(folder: BorrowedFd<'_>, name: &CStr, mode: Mode) -> Result<(), Errno> {
    let child = open_inside(folder, name, folder_flags() | OFlags::PATH)?;
    // Linux changes neither a name without following links nor a folder that is
    // only opened as a path. This name always leads to the folder that is open.
    chmod(format!("/proc/self/fd/{}", child.as_raw_fd()), mode)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use tempfile::{TempDir, tempdir};

    use super::*;

    fn write(path: &Path, size: usize) {
        fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
        fs::write(path, vec![7; size]).expect("writable");
    }

    fn opened(folder: &TempDir, parts: &[&str]) -> OwnedFd {
        open_folder(folder.path(), parts)
            .expect("readable")
            .expect("exists")
    }

    #[test]
    fn sweep_tree_should_empty_the_folder_and_nothing_else() {
        let home = tempdir().expect("temporary folder");
        write(&home.path().join("cache/a/b/deep file"), 5000);
        write(
            &home
                .path()
                .join("cache")
                .join(OsStr::from_bytes(b"\xff\xfe")),
            1,
        );
        fs::create_dir(home.path().join("cache/empty")).expect("writable");
        write(&home.path().join("cached/keep"), 10);
        let folder = opened(&home, &["cache"]);

        let tally = sweep_tree(folder.as_fd(), Action::Remove);

        assert_eq!(tally.failed, 0, "every entry is removable");
        assert!(
            home.path().join("cache").is_dir(),
            "the folder itself stays"
        );
        assert_eq!(
            fs::read_dir(home.path().join("cache"))
                .expect("readable")
                .count(),
            0,
            "nothing is left inside"
        );
        assert!(home.path().join("cached/keep").exists(), "neighbours stay");
    }

    #[test]
    fn measuring_should_remove_nothing_and_agree_with_removing() {
        let home = tempdir().expect("temporary folder");
        write(&home.path().join("cache/one"), 10_000);
        write(&home.path().join("cache/two/three"), 20_000);
        let folder = opened(&home, &["cache"]);

        let measured = sweep_tree(folder.as_fd(), Action::Measure);

        assert!(home.path().join("cache/two/three").exists(), "only counted");
        assert!(measured.bytes >= 30_000, "counts the space of both files");
        assert_eq!(
            measured,
            sweep_tree(folder.as_fd(), Action::Remove),
            "the promise has to match the result"
        );
    }

    #[test]
    fn symbolic_links_should_be_removed_but_never_followed() {
        let home = tempdir().expect("temporary folder");
        write(&home.path().join("photos/holiday.jpg"), 100);
        fs::create_dir(home.path().join("cache")).expect("writable");
        symlink(home.path().join("photos"), home.path().join("cache/folder")).expect("writable");
        symlink(
            home.path().join("photos/holiday.jpg"),
            home.path().join("cache/file"),
        )
        .expect("writable");

        let tally = sweep_tree(opened(&home, &["cache"]).as_fd(), Action::Remove);

        assert_eq!(tally.failed, 0, "links are ordinary entries");
        assert!(
            home.path().join("photos/holiday.jpg").exists(),
            "target stays"
        );
        assert!(
            !home.path().join("cache/folder").is_symlink(),
            "the link is gone"
        );
    }

    #[test]
    fn open_folder_should_refuse_links_on_the_way() {
        let home = tempdir().expect("temporary folder");
        write(&home.path().join("real/thumbnails/x"), 1);
        symlink(home.path().join("real"), home.path().join(".cache")).expect("writable");

        let found = open_folder(home.path(), &[".cache", "thumbnails"]).expect("no error");

        assert!(found.is_none(), "a linked folder belongs to somebody else");
    }

    #[test]
    fn a_mounted_folder_should_never_be_emptied() {
        let root = Path::new("/");
        assert!(
            open_folder(root, &["proc"]).is_ok_and(|folder| folder.is_some()),
            "every Linux system has a mount there"
        );
        let found = open_contents(root, &["proc"]).expect("no error");
        assert!(found.is_none(), "it belongs to somebody else");

        let behind = open_contents(root, &["proc", "self"]).expect("no error");
        assert!(behind.is_none(), "neither does a link");
        let inside = open_contents(root, &["proc", "sys"]).expect("no error");
        assert!(inside.is_some(), "but a mount on the way is fine");
    }

    #[test]
    fn open_folder_should_report_missing_folders_as_none() {
        let home = tempdir().expect("temporary folder");
        let found = open_folder(home.path(), &["missing", "folder"]).expect("no error");
        assert!(found.is_none(), "nothing to clean is not an error");
    }

    #[test]
    fn a_locked_folder_should_not_stop_the_rest() {
        let home = tempdir().expect("temporary folder");
        write(&home.path().join("cache/locked/file"), 10);
        write(&home.path().join("cache/open/file"), 10);
        let locked = home.path().join("cache/locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).expect("own folder");

        let tally = sweep_tree(opened(&home, &["cache"]).as_fd(), Action::Remove);

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("own folder");
        assert_eq!(tally.failed, 1, "the locked file is reported once");
        assert!(!home.path().join("cache/open").exists(), "the rest is gone");
    }

    #[test]
    fn sweep_files_should_only_touch_wanted_regular_files() {
        let home = tempdir().expect("temporary folder");
        write(&home.path().join("crash/a.crash"), 10);
        write(&home.path().join("crash/kdump_lock"), 10);
        write(&home.path().join("crash/folder.crash/inside"), 10);
        let is_crash = |name: &CStr, _: &Stat| name.to_bytes().ends_with(b".crash");

        sweep_files(opened(&home, &["crash"]).as_fd(), Action::Remove, is_crash);

        let left = ["a.crash", "kdump_lock", "folder.crash/inside"]
            .map(|name| home.path().join("crash").join(name).exists());
        assert_eq!(left, [false, true, true], "only the crash file goes");
    }

    #[test]
    fn mounts_should_not_be_entered() {
        let devices = open_folder(Path::new("/"), &["dev"])
            .expect("readable")
            .expect("exists");
        assert!(
            open_inside(devices.as_fd(), c"pts", folder_flags()).is_err(),
            "something else is mounted there"
        );
        assert!(
            open_inside(devices.as_fd(), c"fd", folder_flags()).is_err(),
            "this is a symbolic link"
        );
    }

    #[test]
    fn hard_linked_files_should_not_count_as_free_space() {
        let home = tempdir().expect("temporary folder");
        write(&home.path().join("cache/file"), 10_000);
        fs::hard_link(home.path().join("cache/file"), home.path().join("other")).expect("writable");

        let tally = sweep_tree(opened(&home, &["cache"]).as_fd(), Action::Measure);

        assert_eq!(tally.bytes, 0, "the other name keeps the space in use");
    }

    #[test]
    fn intra_tree_hard_links_should_match_between_measure_and_remove() {
        let home = tempdir().expect("temporary folder");
        write(&home.path().join("cache/a"), 10_000);
        fs::hard_link(home.path().join("cache/a"), home.path().join("cache/b")).expect("writable");
        let folder = opened(&home, &["cache"]);

        let measured = sweep_tree(folder.as_fd(), Action::Measure);
        let removed = sweep_tree(folder.as_fd(), Action::Remove);

        assert!(measured.bytes >= 10_000, "both links live inside cache");
        assert_eq!(measured, removed, "measure must match remove");
    }

    #[test]
    fn a_buffer_should_grow_until_it_has_had_enough() {
        let mut buffer = Vec::with_capacity(DIR_BUFFER_SIZE);
        let mut last = buffer.capacity();

        while enlarge(&mut buffer) {
            assert!(buffer.capacity() > last, "stuck at {last}");
            last = buffer.capacity();
        }

        assert!(last >= DIR_BUFFER_LIMIT, "gave up at {last}");
    }
}
