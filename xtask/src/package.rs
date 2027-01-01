//! Builds the Debian package.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};

use crate::{notices, output, run, start, workspace_root};

const APP_ID: &str = "io.github.cookiepiano.UCleaner";
/// Names the question for the password.
const ACTIONS: &str = "io.github.cookiepiano.ucleaner";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const PROGRAMS: [&str; 2] = ["usr/bin/ucleaner", "usr/libexec/ucleaner/ucleaner-helper"];

/// What Debian calls the computer that the programs are built for.
const ARCHITECTURE: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else {
    "amd64"
};

pub(crate) fn build() -> Result<()> {
    let root = workspace_root();
    let private = private_folders(root)?;
    start(
        Command::new("cargo")
            .args([
                "build",
                "--release",
                "--locked",
                "--package=ucleaner",
                "--package=ucleaner-helper",
                // The files are taken from there, whatever the environment says.
                "--target-dir=target",
            ])
            .env("CARGO_ENCODED_RUSTFLAGS", compiler_flags(&private)?)
            .current_dir(root),
    )?;

    let dist = root.join("dist");
    let debian = dist.join("deb");
    if debian.exists() {
        fs::remove_dir_all(&debian)?;
    }
    stage(root, &debian.join("usr"), &notices::collect(root)?)?;
    for program in PROGRAMS {
        let content = fs::read(debian.join(program))?;
        for (folder, _) in &private {
            ensure!(
                !mentions(&content, folder),
                "{program} names {}, which tells who built it",
                folder.display()
            );
        }
    }
    fs::create_dir_all(debian.join("DEBIAN"))?;
    fs::write(debian.join("DEBIAN/control"), control(&debian)?)?;
    set_modes(&debian)?;
    let package = format!("ucleaner_{VERSION}_{ARCHITECTURE}.deb");
    run(
        &dist,
        "dpkg-deb",
        &[
            "--root-owner-group",
            "-Zxz",
            "-z6",
            "--build",
            "deb",
            &package,
        ],
    )?;
    fs::remove_dir_all(&debian)?;
    let path = dist.join(package);
    println!(
        "{} ({} KB)",
        path.display(),
        fs::metadata(&path)?.len() / 1000
    );
    Ok(())
}

/// Folders whose names must not get into the programs, because they tell the name
/// of the person who builds, and what stands for them instead.
fn private_folders(root: &Path) -> Result<[(PathBuf, &'static str); 3]> {
    let tool = |variable: &str, name: &str| {
        env::var_os(variable)
            .map(PathBuf::from)
            .or_else(|| Some(env::home_dir()?.join(name)))
            .with_context(|| format!("there is neither {variable} nor a home folder"))
    };
    Ok([
        (tool("CARGO_HOME", ".cargo")?, "cargo"),
        (tool("RUSTUP_HOME", ".rustup")?, "rustup"),
        (root.to_owned(), "ucleaner"),
    ])
}

/// Flags for the compiler, in the form that no other setting can override.
fn compiler_flags(private: &[(PathBuf, &str)]) -> Result<String> {
    let flags = private.iter().map(|(folder, name)| {
        let folder = folder.to_str().context("a folder has an unusual name")?;
        Ok(format!("--remap-path-prefix={folder}={name}"))
    });
    Ok(flags.collect::<Result<Vec<_>>>()?.join("\x1f"))
}

fn mentions(program: &[u8], folder: &Path) -> bool {
    let folder = folder.as_os_str().as_encoded_bytes();
    !folder.is_empty() && program.windows(folder.len()).any(|part| part == folder)
}

/// Lays out all files the way they are installed below `/usr`.
fn stage(root: &Path, target: &Path, notices: &str) -> Result<()> {
    let assets = root.join("assets/linux");
    let share = target.join("share");
    let documents = share.join("doc/ucleaner");
    let files = [
        (
            root.join("target/release/ucleaner"),
            target.join("bin/ucleaner"),
        ),
        (
            root.join("target/release/ucleaner-helper"),
            target.join("libexec/ucleaner/ucleaner-helper"),
        ),
        (
            assets.join(format!("{ACTIONS}.policy")),
            share.join(format!("polkit-1/actions/{ACTIONS}.policy")),
        ),
        (
            assets.join(format!("{APP_ID}.desktop")),
            share.join(format!("applications/{APP_ID}.desktop")),
        ),
        (
            assets.join(format!("{APP_ID}.svg")),
            share.join(format!("icons/hicolor/scalable/apps/{APP_ID}.svg")),
        ),
        (
            assets.join(format!("{APP_ID}.metainfo.xml")),
            share.join(format!("metainfo/{APP_ID}.metainfo.xml")),
        ),
        (root.join("LICENSE-MIT"), documents.join("LICENSE-MIT")),
        (
            root.join("LICENSE-APACHE"),
            documents.join("LICENSE-APACHE"),
        ),
        (
            root.join("assets/linux/copyright"),
            documents.join("copyright"),
        ),
    ];
    for (from, to) in files {
        let parent = to.parent().context("no target folder")?;
        fs::create_dir_all(parent)?;
        fs::copy(&from, &to).with_context(|| format!("copying {}", from.display()))?;
    }
    fs::write(documents.join("THIRD-PARTY-NOTICES.txt"), notices)?;
    set_modes(target)
}

/// Makes the permissions independent of the umask of the person who builds.
#[cfg(unix)]
fn set_modes(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let is_folder = path.is_dir();
    if is_folder {
        for entry in fs::read_dir(path)? {
            set_modes(&entry?.path())?;
        }
    }
    let is_program = path
        .parent()
        .is_some_and(|folder| folder.ends_with("bin") || folder.ends_with("libexec/ucleaner"));
    let mode = if is_folder || is_program {
        0o755
    } else {
        0o644
    };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_modes(_path: &Path) -> Result<()> {
    anyhow::bail!("packages can only be built on Linux")
}

fn control(debian: &Path) -> Result<String> {
    let mut glibc = (0, 0);
    for program in PROGRAMS {
        glibc = glibc.max(needed_glibc(&fs::read(debian.join(program))?));
    }
    ensure!(glibc > (2, 0), "the programs do not name a glibc version");
    let sizes = output(debian, "du", &["--summarize", "--block-size=1K", "usr"])?;
    let sizes = String::from_utf8(sizes)?;
    let size = sizes.split_whitespace().next().context("no size")?;
    let (major, minor) = glibc;
    let version = debian_version(VERSION);
    Ok(format!(
        "Package: ucleaner
Version: {version}
Architecture: {ARCHITECTURE}
Maintainer: CookiePiano <220297881+CookiePiano@users.noreply.github.com>
Homepage: https://github.com/CookiePiano/ucleaner
Section: utils
Priority: optional
Installed-Size: {size}
Depends: libc6 (>= {major}.{minor}), libgcc-s1, libwayland-client0, libxkbcommon0, libxkbcommon-x11-0, libx11-xcb1, libxcursor1, libxi6, pkexec, polkitd
Description: simple one-click cleaner for Ubuntu
 UCleaner finds files that the computer no longer needs, such as temporary
 files of browsers and apps, old system logs, error reports and installers
 kept by the system, and removes them with one click. It never touches
 documents, photos or passwords. The trash is only emptied if the user
 switches that on.
"
    ))
}

/// Debian sorts `0.1.0~alpha` before `0.1.0`, but `0.1.0-alpha` after it.
fn debian_version(version: &str) -> String {
    version.replacen('-', "~", 1)
}

/// Finds the newest glibc version among the symbol versions of a program.
fn needed_glibc(program: &[u8]) -> (u32, u32) {
    let mut newest = (0, 0);
    for entry in program.split(|&byte| byte == 0) {
        let Some(rest) = entry.strip_prefix(b"GLIBC_").or_else(|| {
            entry
                .split(|&byte| byte == b'@')
                .skip(1)
                .find_map(|part| part.strip_prefix(b"GLIBC_"))
        }) else {
            continue;
        };
        let end = rest
            .iter()
            .position(|byte| !byte.is_ascii_digit() && *byte != b'.')
            .unwrap_or(rest.len());
        let Ok(version) = std::str::from_utf8(&rest[..end]) else {
            continue;
        };
        let mut numbers = version.split('.').map_while(|part| part.parse().ok());
        if let (Some(major), Some(minor)) = (numbers.next(), numbers.next()) {
            newest = newest.max((major, minor));
        }
    }
    newest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn set_modes_should_only_make_programs_executable() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().expect("temporary folder");
        let paths = ["bin", "bin/ucleaner", "share", "share/README.md"].map(|name| {
            let path = folder.path().join(name);
            let is_folder = !name.contains('/');
            if is_folder {
                fs::create_dir(&path).expect("writable");
            } else {
                fs::write(&path, "").expect("writable");
            }
            fs::set_permissions(&path, fs::Permissions::from_mode(0o777)).expect("own file");
            path
        });
        set_modes(folder.path()).expect("own files");
        let modes = paths.map(|path| {
            let data = fs::metadata(path).expect("still there");
            data.permissions().mode() & 0o777
        });
        assert_eq!(
            modes,
            [0o755, 0o755, 0o755, 0o644],
            "nobody else may write, and only programs run"
        );
    }

    #[test]
    fn debian_version_should_sort_test_versions_before_the_release() {
        assert_eq!(
            ["0.1.0", "0.1.0-alpha.1"].map(debian_version),
            ["0.1.0", "0.1.0~alpha.1"],
            "a hyphen would make the alpha newer than the release"
        );
    }

    #[test]
    fn private_folders_should_be_replaced_and_found() {
        let private = [
            (PathBuf::from("/home/me/.cargo"), "cargo"),
            (PathBuf::from("/home/me/app"), "ucleaner"),
        ];
        assert_eq!(
            compiler_flags(&private).expect("usual names"),
            "--remap-path-prefix=/home/me/.cargo=cargo\x1f\
             --remap-path-prefix=/home/me/app=ucleaner",
            "cargo separates them with this character"
        );
        let program = b"\0/home/me/.cargo/registry/src/iced/lib.rs\0";
        assert!(mentions(program, &private[0].0), "left over");
        assert!(!mentions(program, &private[1].0), "not in there");
    }

    #[test]
    fn the_store_entry_should_be_about_this_version() {
        let file = workspace_root().join(format!("assets/linux/{APP_ID}.metainfo.xml"));
        let entry = fs::read_to_string(file).expect("is part of the project");
        assert!(
            entry.contains(&format!("<release version=\"{VERSION}\"")),
            "{VERSION} needs an entry with its date"
        );
    }

    #[test]
    fn needed_glibc_should_compare_versions_as_numbers() {
        let program = b"\0GLIBC_2.9\0GLIBC_2.39\0GLIBC_2.2.5\0GLIBC_PRIVATE\0GLIBC_";
        assert_eq!(needed_glibc(program), (2, 39), "2.39 is newer than 2.9");
    }
}
