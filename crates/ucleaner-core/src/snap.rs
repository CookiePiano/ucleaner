//! Older versions of installed snaps.

use std::collections::BTreeMap;
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsFd as _, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::Duration;

use rustix::fs::Stat;
use serde::Deserialize;

use crate::Places;
use crate::sweep::{Action, HardLinks, Tally, content, find_file, open_folder, sweep_files_by};

const FILES: [&str; 4] = ["var", "lib", "snapd", "snaps"];
/// Holds the versions that came with the installation of Ubuntu. They stay
/// there for good, and the installed file is only a second name of them.
const SEEDS: [&str; 5] = ["var", "lib", "snapd", "seed", "snaps"];
/// Holds a second name of every version that came from the store. snapd
/// downloads a version again if it is missing there.
const DOWNLOADS: [&str; 4] = ["var", "lib", "snapd", "cache"];
const PATIENCE: Duration = Duration::from_secs(10);
const MAX_REPLY_BYTES: u64 = 16 * 1024 * 1024;

/// One installed version of a snap.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Installed {
    name: String,
    revision: String,
    status: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Debug, Deserialize)]
struct Reply {
    result: Vec<Installed>,
}

/// Disk space of all older versions, or `None` without snapd.
pub(crate) fn measure(places: &Places) -> Option<u64> {
    let files_dir = open_folder(&places.root, &FILES).ok().flatten();
    let seeds_dir = open_folder(&places.root, &SEEDS).ok().flatten();
    let old = removable_in(places, files_dir.as_ref(), seeds_dir.as_ref()).ok()?;
    let Some(files_dir) = files_dir else {
        return Some(0);
    };
    let total = old
        .iter()
        .filter_map(|snap| find_in(files_dir.as_fd(), snap))
        .fold(0_u64, |sum, file| sum.saturating_add(content(&file)));
    Some(total)
}

/// Removes all older versions.
pub(crate) fn remove(places: &Places) -> io::Result<Tally> {
    let mut tally = Tally::default();
    let candidates = removable(places)?;
    let files_dir = open_folder(&places.root, &FILES).ok().flatten();
    let seeds_dir = open_folder(&places.root, &SEEDS).ok().flatten();
    for (index, snap) in candidates.into_iter().enumerate() {
        // The user may have gone back to this version while an earlier removal ran.
        if index > 0 {
            match removable_in(places, files_dir.as_ref(), seeds_dir.as_ref()) {
                Ok(now) if now.contains(&snap) => {}
                Ok(_) => continue,
                Err(_) => {
                    tally.failed += 1;
                    continue;
                }
            }
        }
        let file = files_dir
            .as_ref()
            .and_then(|dir| find_in(dir.as_fd(), &snap));
        let status = Command::new(&places.snap)
            .arg("remove")
            .arg(format!("--revision={}", snap.revision))
            .arg(&snap.name)
            .env_clear()
            .env("HOME", "/root")
            .env("LC_ALL", "C.UTF-8")
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let still_there = files_dir
            .as_ref()
            .is_some_and(|dir| find_in(dir.as_fd(), &snap).is_some());
        if !status.is_ok_and(|status| status.success()) || still_there {
            tally.failed += 1;
            continue;
        }
        match file {
            Some(file) if file.st_nlink == 1 => {
                tally.bytes = tally.bytes.saturating_add(content(&file));
            }
            Some(file) => match forget_download(places, &file) {
                Ok(download) => tally += download,
                Err(_) => tally.failed += 1,
            },
            None => {}
        }
    }
    Ok(tally)
}

/// Removes the download of a version that is gone, because it still takes the space.
fn forget_download(places: &Places, file: &Stat) -> io::Result<Tally> {
    let Some(downloads) = open_folder(&places.root, &DOWNLOADS)? else {
        return Ok(Tally::default());
    };
    let mut links = HardLinks::default();
    Ok(sweep_files_by(
        downloads.as_fd(),
        Action::Remove,
        &mut links,
        |_, ino| ino == 0 || ino == file.st_ino,
        |_, download| {
            download.st_nlink == 1
                && (download.st_dev, download.st_ino) == (file.st_dev, file.st_ino)
        },
    ))
}

/// Older versions that take space of their own.
fn removable(places: &Places) -> io::Result<Vec<Installed>> {
    let files_dir = open_folder(&places.root, &FILES).ok().flatten();
    let seeds_dir = open_folder(&places.root, &SEEDS).ok().flatten();
    removable_in(places, files_dir.as_ref(), seeds_dir.as_ref())
}

fn removable_in(
    places: &Places,
    files_dir: Option<&std::os::fd::OwnedFd>,
    seeds_dir: Option<&std::os::fd::OwnedFd>,
) -> io::Result<Vec<Installed>> {
    let mut old = replaced(installed(places)?);
    if let (Some(files_dir), Some(seeds_dir)) = (files_dir, seeds_dir) {
        old.retain(|snap| {
            let pair = find_in(files_dir.as_fd(), snap).zip(find_in(seeds_dir.as_fd(), snap));
            pair.is_none_or(|(file, seed)| (file.st_dev, file.st_ino) != (seed.st_dev, seed.st_ino))
        });
    }
    Ok(old)
}

/// Keeps the versions that a newer, active one has replaced.
///
/// A snap that the user has switched off has no active version at all. Its
/// current version looks like an old one, but removing it would remove the app.
/// After `snap revert` the newest version is not active, but it still holds
/// files of the user. Versions from a local file have no number to compare.
///
/// On some computers the kernel is a snap too. Its last version stays, because it
/// is the way out if the new one does not start.
fn replaced(snaps: Vec<Installed>) -> Vec<Installed> {
    let active: BTreeMap<String, u64> = snaps
        .iter()
        .filter(|snap| snap.status == "active")
        .filter_map(|snap| Some((snap.name.clone(), number(&snap.revision)?)))
        .collect();
    snaps
        .into_iter()
        .filter(|snap| snap.status == "installed" && is_plain(&snap.name))
        .filter(|snap| !matches!(snap.kind.as_str(), "kernel" | "gadget"))
        .filter(|snap| {
            let pair = number(&snap.revision).zip(active.get(&snap.name));
            pair.is_some_and(|(old, current)| old < *current)
        })
        .collect()
}

fn number(revision: &str) -> Option<u64> {
    let is_number = revision.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| revision.parse().ok()).flatten()
}

/// The name becomes an argument of a program and a part of a file name.
fn is_plain(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_alphanumeric())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn find_in(folder: BorrowedFd<'_>, snap: &Installed) -> Option<Stat> {
    find_file(folder, &format!("{}_{}.snap", snap.name, snap.revision))
}

/// Asks snapd directly, because the output of `snap list` is made for people.
fn installed(places: &Places) -> io::Result<Vec<Installed>> {
    let mut stream = UnixStream::connect(&places.snapd_socket)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    // HTTP/1.0 makes the server send the answer in one piece.
    stream.write_all(b"GET /v2/snaps?select=all HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut answer = String::new();
    stream.take(MAX_REPLY_BYTES).read_to_string(&mut answer)?;
    parse(&answer)
}

fn parse(answer: &str) -> io::Result<Vec<Installed>> {
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .ok_or_else(|| io::Error::other("snapd sent no complete answer"))?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1));
    if status != Some("200") {
        return Err(io::Error::other("snapd refused the request"));
    }
    Ok(serde_json::from_str::<Reply>(body)?.result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(name: &str, revision: &str, status: &str) -> Installed {
        Installed {
            name: name.to_owned(),
            revision: revision.to_owned(),
            status: status.to_owned(),
            kind: "app".to_owned(),
        }
    }

    #[test]
    fn replaced_should_only_pick_versions_with_an_active_successor() {
        let snaps = vec![
            snap("firefox", "100", "installed"),
            snap("firefox", "101", "active"),
            snap("paused", "7", "installed"),
            snap("paused", "8", "installed"),
            snap("single", "3", "active"),
            snap("reverted", "9", "installed"),
            snap("reverted", "10", "active"),
            snap("reverted", "11", "installed"),
            snap("local", "x1", "installed"),
            snap("local", "x2", "active"),
        ];
        assert_eq!(
            replaced(snaps),
            [
                snap("firefox", "100", "installed"),
                snap("reverted", "9", "installed")
            ],
            "switched off, newer and local versions stay"
        );
    }

    #[test]
    fn replaced_should_keep_what_the_computer_starts_from() {
        let boot = |name: &str, kind: &str, revision: &str, status: &str| Installed {
            kind: kind.to_owned(),
            ..snap(name, revision, status)
        };
        let snaps = vec![
            boot("pc-kernel", "kernel", "1", "installed"),
            boot("pc-kernel", "kernel", "2", "active"),
            boot("pc", "gadget", "1", "installed"),
            boot("pc", "gadget", "2", "active"),
            boot("core24", "base", "1", "installed"),
            boot("core24", "base", "2", "active"),
        ];
        assert_eq!(
            replaced(snaps),
            [boot("core24", "base", "1", "installed")],
            "the last kernel is the way out if the new one does not start"
        );
    }

    #[test]
    fn replaced_should_refuse_names_that_look_like_options_or_paths() {
        let snaps = vec![
            snap("--purge", "1", "installed"),
            snap("--purge", "2", "active"),
            snap("fine", "+1", "installed"),
            snap("fine", "2", "active"),
            snap("a/../b", "1", "installed"),
            snap("a/../b", "2", "active"),
        ];
        assert!(replaced(snaps).is_empty(), "they are passed to a program");
    }

    #[test]
    fn parse_should_read_an_answer_of_snapd() {
        let answer = "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n\
            {\"type\":\"sync\",\"result\":[{\"name\":\"hello\",\"revision\":\"1\",\
            \"status\":\"installed\",\"type\":\"app\",\"installed-size\":5}]}";
        assert_eq!(
            parse(answer).expect("valid"),
            [snap("hello", "1", "installed")],
            "unknown fields are ignored"
        );
    }

    #[test]
    fn parse_should_report_errors_of_snapd() {
        assert!(
            parse("HTTP/1.0 403 Forbidden\r\n\r\n{}").is_err(),
            "no list means no removal"
        );
    }

    #[test]
    fn parse_should_accept_status_line_without_reason_phrase() {
        let answer = "HTTP/1.0 200\r\nContent-Type: application/json\r\n\r\n\
            {\"type\":\"sync\",\"result\":[]}";
        assert_eq!(
            parse(answer).expect("valid HTTP status line"),
            [],
            "empty reason phrase is valid HTTP"
        );
    }

    #[test]
    fn computers_without_snapd_should_hide_the_item() {
        let folder = tempfile::tempdir().expect("temporary folder");
        assert_eq!(
            measure(&Places::below(folder.path())),
            None,
            "there is no socket"
        );
    }
}
