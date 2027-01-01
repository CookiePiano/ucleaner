//! Looks for files to clean without changing anything.

use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::os::fd::AsFd as _;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::admin::Task;
use crate::program::{self, Program};
use crate::sweep::{Action, Tally, open_contents, sweep_tree};
use crate::{Item, Places, Retention, admin, crash, journal, recent, snap, trash};

pub(crate) const THUMBNAILS: [&str; 2] = [".cache", "thumbnails"];

/// The cache of one program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramCache {
    pub program: Program,
    pub bytes: u64,
    /// Caches of open programs are left alone.
    pub is_running: bool,
}

/// Everything that could be cleaned.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scan {
    /// Every browser and app that has a cache.
    pub programs: Vec<ProgramCache>,
    /// Size for each [`Retention`], in the order of [`Retention::ALL`].
    pub journal: [u64; 3],
    /// Number of files on the list of recent files.
    pub recent: usize,
    pub trash: u64,
    /// `None` on a computer without snapd.
    pub snap: Option<u64>,
    pub own_crashes: u64,
    pub other_crashes: u64,
    pub apt: u64,
    pub thumbnails: u64,
}

impl Scan {
    /// Space that cleaning the item frees.
    pub fn bytes(&self, item: Item, retention: Retention) -> u64 {
        self.user_bytes(item)
            .saturating_add(self.admin_bytes(item, retention))
    }

    /// Programs whose cache belongs to the item.
    pub fn programs_of(&self, item: Item) -> impl Iterator<Item = &ProgramCache> {
        self.programs
            .iter()
            .filter(move |cache| cache.program.item() == item)
    }

    /// Part of the item that the user may clean alone.
    pub fn user_bytes(&self, item: Item) -> u64 {
        match item {
            Item::BrowserCache | Item::AppCache => self
                .programs_of(item)
                .filter(|cache| !cache.is_running)
                .fold(0_u64, |sum, cache| sum.saturating_add(cache.bytes)),
            Item::Trash => self.trash,
            Item::CrashReports => self.own_crashes,
            Item::Thumbnails => self.thumbnails,
            Item::Journal | Item::RecentFiles | Item::SnapRevisions | Item::AptCache => 0,
        }
    }

    /// Part of the item that needs an administrator.
    pub fn admin_bytes(&self, item: Item, retention: Retention) -> u64 {
        match item {
            Item::Journal => Retention::ALL
                .iter()
                .zip(self.journal)
                .find_map(|(candidate, bytes)| (*candidate == retention).then_some(bytes))
                .unwrap_or(0),
            Item::SnapRevisions => self.snap.unwrap_or(0),
            Item::CrashReports => self.other_crashes,
            Item::AptCache => self.apt,
            Item::BrowserCache
            | Item::AppCache
            | Item::RecentFiles
            | Item::Trash
            | Item::Thumbnails => 0,
        }
    }

    /// The work for the helper, empty if no password is needed.
    pub fn admin_task(&self, item: Item, retention: Retention) -> Option<Task> {
        if self.admin_bytes(item, retention) == 0 {
            return None;
        }
        match item {
            Item::Journal => Some(Task::Journal(retention)),
            Item::SnapRevisions => Some(Task::SnapRevisions),
            Item::CrashReports => Some(Task::CrashReports),
            Item::AptCache => Some(Task::AptCache),
            Item::BrowserCache
            | Item::AppCache
            | Item::RecentFiles
            | Item::Trash
            | Item::Thumbnails => None,
        }
    }
}

/// Measures everything. Folders that cannot be read count as empty.
pub fn scan(places: &Places) -> Scan {
    const TASKS: usize = 13;
    let next = AtomicUsize::new(0);
    let program_bytes: [AtomicU64; 9] = std::array::from_fn(|_| AtomicU64::new(0));
    let running: OnceLock<BTreeSet<Program>> = OnceLock::new();
    let snap_bytes: OnceLock<Option<u64>> = OnceLock::new();
    let journal_bytes: OnceLock<[u64; 3]> = OnceLock::new();
    let trash_bytes = AtomicU64::new(0);
    let recent_count = AtomicUsize::new(0);
    let own_crashes = AtomicU64::new(0);
    let other_crashes = AtomicU64::new(0);
    let apt_bytes = AtomicU64::new(0);
    let thumbnails_bytes = AtomicU64::new(0);

    let worker = || {
        loop {
            match next.fetch_add(1, Ordering::Relaxed) {
                0 => {
                    let _ = snap_bytes.set(snap::measure(places));
                }
                1 => {
                    let _ = running.set(program::running(places));
                }
                2 => {
                    let bytes = trash::sweep(places, Action::Measure).map_or(0, |t| t.bytes);
                    trash_bytes.store(bytes, Ordering::Relaxed);
                }
                3 => {
                    let _ = journal_bytes.set(journal::measure(places));
                    let (own, others) = crash::measure(places);
                    own_crashes.store(own, Ordering::Relaxed);
                    other_crashes.store(others, Ordering::Relaxed);
                    apt_bytes.store(admin::apt_size(places), Ordering::Relaxed);
                    recent_count.store(recent::count(places), Ordering::Relaxed);
                    let thumbs = sweep_home(places, &THUMBNAILS, Action::Measure).bytes;
                    thumbnails_bytes.store(thumbs, Ordering::Relaxed);
                }
                task @ 4..TASKS => {
                    let index = task - 4;
                    let bytes = program::sweep(places, Program::ALL[index], Action::Measure).bytes;
                    program_bytes[index].store(bytes, Ordering::Relaxed);
                }
                _ => break,
            }
        }
    };

    let threads = std::thread::available_parallelism()
        .map_or(4, NonZeroUsize::get)
        .clamp(2, 8);
    std::thread::scope(|scope| {
        for _ in 1..threads {
            scope.spawn(worker);
        }
        worker();
    });

    let running = running.into_inner().unwrap_or_default();
    Scan {
        programs: Program::ALL
            .into_iter()
            .zip(program_bytes)
            .filter_map(|(program, bytes)| {
                let bytes = bytes.into_inner();
                (bytes > 0).then(|| ProgramCache {
                    program,
                    bytes,
                    is_running: running.contains(&program),
                })
            })
            .collect(),
        journal: journal_bytes.into_inner().unwrap_or([0; 3]),
        recent: recent_count.into_inner(),
        trash: trash_bytes.into_inner(),
        snap: snap_bytes.into_inner().flatten(),
        own_crashes: own_crashes.into_inner(),
        other_crashes: other_crashes.into_inner(),
        apt: apt_bytes.into_inner(),
        thumbnails: thumbnails_bytes.into_inner(),
    }
}

/// Counts or removes everything in a folder of the home folder.
pub(crate) fn sweep_home(places: &Places, parts: &[&str], action: Action) -> Tally {
    let Some(home) = places.home() else {
        return Tally::default();
    };
    match open_contents(home, parts) {
        Ok(Some(folder)) => sweep_tree(folder.as_fd(), action),
        Ok(None) => Tally::default(),
        Err(_) => Tally {
            bytes: 0,
            failed: 1,
        },
    }
}
