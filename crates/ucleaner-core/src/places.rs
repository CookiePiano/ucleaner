//! Where everything is on this computer.

use std::path::{Path, PathBuf};

/// The folders and programs the rules refer to.
#[derive(Debug, Clone)]
pub struct Places {
    /// Home folder of the user, if there is one.
    pub(crate) home: Option<PathBuf>,
    /// Folder that holds `var` and `proc`.
    pub(crate) root: PathBuf,
    pub(crate) snapd_socket: PathBuf,
    pub(crate) apt_get: PathBuf,
    pub(crate) snap: PathBuf,
}

impl Places {
    /// The places for a normal user.
    pub fn user() -> Self {
        Self {
            home: std::env::home_dir().filter(|home| home.is_absolute()),
            ..Self::administrator()
        }
    }

    /// The places for the helper. It reads nothing from the environment and
    /// never looks into a home folder.
    pub fn administrator() -> Self {
        Self {
            home: None,
            root: PathBuf::from("/"),
            snapd_socket: PathBuf::from("/run/snapd.socket"),
            apt_get: PathBuf::from("/usr/bin/apt-get"),
            snap: PathBuf::from("/usr/bin/snap"),
        }
    }

    pub(crate) fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    /// Space that is left on the disk with the home folder.
    pub fn free_space(&self) -> Option<u64> {
        let disk = rustix::fs::statvfs(self.home().unwrap_or(&self.root)).ok()?;
        Some(disk.f_bavail.saturating_mul(disk.f_frsize))
    }

    /// Places inside a folder that stands for a whole computer. Tests use it to
    /// stay away from the real one.
    pub fn below(folder: &Path) -> Self {
        Self {
            home: Some(folder.join("home")),
            root: folder.join("root"),
            snapd_socket: folder.join("snapd.socket"),
            apt_get: folder.join("apt-get"),
            snap: folder.join("snap"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_should_need_a_folder_that_exists() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        assert_eq!(places.free_space(), None, "there is no home folder");

        std::fs::create_dir(folder.path().join("home")).expect("writable");
        assert!(places.free_space().is_some(), "the disk answers");
    }
}
