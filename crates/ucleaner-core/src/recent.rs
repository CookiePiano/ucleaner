//! The list of recently opened files.

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};

use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, renameat, statat, unlinkat};
use rustix::io::Errno;

use crate::Places;
use crate::sweep::open_folder;

const SHARE: [&str; 2] = [".local", "share"];
const LIST_NAME: &std::ffi::CStr = c"recently-used.xbel";
const EMPTY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks"
      xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info"
>
</xbel>
"#;

fn open_share(places: &Places) -> io::Result<Option<OwnedFd>> {
    let Some(home) = places.home() else {
        return Ok(None);
    };
    open_folder(home, &SHARE)
}

fn read_existing(share: BorrowedFd<'_>) -> io::Result<Option<Vec<u8>>> {
    match statat(share, LIST_NAME, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) if FileType::from_raw_mode(stat.st_mode).is_file() => {}
        Ok(_) | Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let fd = match openat(
        share,
        LIST_NAME,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::NOENT | Errno::LOOP) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut file = File::from(fd);
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    Ok(Some(data))
}

fn count_bookmarks(bytes: &[u8]) -> usize {
    const TAG: &[u8] = b"<bookmark";
    let mut count = 0;
    let mut pos = 0;
    while pos + TAG.len() < bytes.len() {
        if bytes[pos..].starts_with(TAG)
            && matches!(bytes[pos + TAG.len()], b' ' | b'\t' | b'\n' | b'\r')
        {
            count += 1;
            pos += TAG.len() + 1;
        } else {
            pos += 1;
        }
    }
    count
}

/// Number of files on the list.
pub(crate) fn count(places: &Places) -> usize {
    open_share(places)
        .ok()
        .flatten()
        .and_then(|share| read_existing(share.as_fd()).ok().flatten())
        .map_or(0, |list| count_bookmarks(&list))
}

/// Replaces the list with an empty one in a single step. Yields how many files
/// were on it.
pub(crate) fn clear(places: &Places) -> io::Result<usize> {
    let Some(share) = open_share(places)? else {
        return Ok(0);
    };
    let Some(existing) = read_existing(share.as_fd())? else {
        return Ok(0);
    };
    let count = count_bookmarks(&existing);
    let temporary = CString::new(format!("recently-used.xbel.{}", std::process::id()))
        .map_err(io::Error::other)?;
    let fd = openat(
        share.as_fd(),
        temporary.as_c_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?;
    let mut list = File::from(fd);
    let result = list.write_all(EMPTY.as_bytes()).and_then(|()| {
        renameat(
            share.as_fd(),
            temporary.as_c_str(),
            share.as_fd(),
            LIST_NAME,
        )
        .map_err(io::Error::from)
    });
    if result.is_err() {
        let _ = unlinkat(share.as_fd(), temporary.as_c_str(), AtFlags::empty());
    }
    result.map(|()| count)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn clear_should_leave_a_valid_empty_list() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let list = folder.path().join("home/.local/share/recently-used.xbel");
        fs::create_dir_all(list.parent().expect("has a parent")).expect("writable");
        fs::write(
            &list,
            r#"<xbel version="1.0"><bookmark href="file:///a"/><bookmark href="file:///b"/></xbel>"#,
        )
        .expect("writable");
        let cleared = clear(&places).expect("writable");

        assert_eq!(
            (cleared, count(&places)),
            (2, 0),
            "both files are forgotten"
        );
        assert_eq!(
            fs::read_to_string(list).expect("readable"),
            EMPTY,
            "programs expect a valid document"
        );
    }

    #[test]
    fn a_missing_list_should_be_fine() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        assert_eq!(clear(&places).expect("nothing to do"), 0, "no list");
        assert_eq!(count(&places), 0, "no files");
    }

    #[test]
    fn a_failure_should_leave_the_folder_as_it_was() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let share = folder.path().join("home/.local/share");
        let taken = share.join(format!("recently-used.xbel.{}", std::process::id()));
        fs::create_dir_all(&share).expect("writable");
        fs::write(share.join("recently-used.xbel"), "<bookmark ").expect("writable");
        fs::write(&taken, "mine").expect("writable");

        clear(&places).expect_err("the name is taken");

        assert_eq!(
            fs::read_to_string(taken).expect("still there"),
            "mine",
            "a file of somebody else is no leftover"
        );
        assert_eq!(count(&places), 1, "the list is untouched");
    }

    #[test]
    fn symlinks_on_the_way_to_recent_files_should_not_be_followed() {
        use std::os::unix::fs::symlink;

        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let outside = folder.path().join("outside");
        fs::create_dir_all(&outside).expect("writable");
        let target = outside.join("recently-used.xbel");
        let original = r#"<xbel version="1.0"><bookmark href="file:///secret"/></xbel>"#;
        fs::write(&target, original).expect("writable");
        let local = folder.path().join("home/.local");
        fs::create_dir_all(&local).expect("writable");
        symlink(&outside, local.join("share")).expect("writable");

        assert_eq!(count(&places), 0, "a linked share folder is ignored");
        assert_eq!(clear(&places).expect("ignored"), 0, "nothing cleared");
        assert_eq!(
            fs::read_to_string(target).expect("untouched"),
            original,
            "the linked file stays untouched"
        );
    }

    #[test]
    fn multiline_bookmark_tags_should_be_counted() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let list = folder.path().join("home/.local/share/recently-used.xbel");
        fs::create_dir_all(list.parent().expect("has a parent")).expect("writable");
        fs::write(
            &list,
            "<xbel version=\"1.0\"><bookmark\n  href=\"file:///a\"/><bookmark\thref=\"file:///b\"/></xbel>",
        )
        .expect("writable");

        assert_eq!(
            count(&places),
            2,
            "XML allows any whitespace after tag name"
        );
    }
}
