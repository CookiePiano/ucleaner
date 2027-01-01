//! Collects the license texts of everything that ships with the application.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

const FILE_PREFIXES: [&str; 6] = [
    "license",
    "licence",
    "copying",
    "copyright",
    "notice",
    "unlicense",
];
const RULE: &str =
    "================================================================================";

/// Parts that are not crates, with their license files in the repository.
const OTHERS: [(&str, &str); 2] = [
    (
        "Pretendard font, https://github.com/orioncactus/pretendard",
        "Pretendard.txt",
    ),
    ("Lucide icons, https://lucide.dev", "Lucide.txt"),
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Package {
    name: String,
    version: String,
    license: String,
    /// Who wrote it and where it comes from, for packages without a license text.
    origin: String,
    folder: PathBuf,
    license_file: Option<PathBuf>,
}

pub(crate) fn collect(root: &Path) -> Result<String> {
    let packages = packages(root)?;
    ensure!(!packages.is_empty(), "no dependencies found");
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut without_text = Vec::new();
    for package in &packages {
        let label = format!("{} {}", package.name, package.version);
        let found = license_texts(&package.folder, package.license_file.as_deref())?;
        if found.is_empty() {
            without_text.push(package);
        }
        for text in found {
            texts.entry(text).or_default().insert(label.clone());
        }
    }

    let mut document =
        String::from("UCleaner contains the following third-party software, font and icons.\n\n");
    for package in &packages {
        let Package {
            name,
            version,
            license,
            ..
        } = package;
        writeln!(document, "{name} {version}: {license}")?;
    }
    for (title, file) in OTHERS {
        let path = root.join("licenses").join(file);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        section(&mut document, title, &text)?;
    }
    for (text, users) in &texts {
        let users: Vec<&str> = users.iter().map(String::as_str).collect();
        section(&mut document, &users.join(", "), text)?;
    }
    if !without_text.is_empty() {
        let mut text = String::from(
            "These packages come without a bundled license text. Their licenses are listed\n\
             at the top of this file. The texts of MIT and Apache-2.0 come with UCleaner as\n\
             LICENSE-MIT and LICENSE-APACHE, and other common license texts appear in the\n\
             sections above.\n\n",
        );
        for Package {
            name,
            version,
            origin,
            ..
        } in without_text
        {
            writeln!(text, "{name} {version}: {origin}")?;
        }
        section(&mut document, "Packages without a license text", &text)?;
    }
    Ok(document)
}

fn section(document: &mut String, title: &str, text: &str) -> std::fmt::Result {
    writeln!(document, "\n{RULE}\n{title}\n{RULE}\n\n{}", text.trim_end())
}

const TARGET: &str = if cfg!(target_arch = "aarch64") {
    "--target=aarch64-unknown-linux-gnu"
} else {
    "--target=x86_64-unknown-linux-gnu"
};

/// The crates that are compiled into the two programs.
fn packages(root: &Path) -> Result<BTreeSet<Package>> {
    let used = crate::output(
        root,
        "cargo",
        &[
            "tree",
            "--locked",
            "--package=ucleaner",
            "--package=ucleaner-helper",
            "--edges=no-build,no-dev,no-proc-macro",
            TARGET,
            "--prefix=none",
            "--format={p}",
        ],
    )?;
    let metadata = crate::output(
        root,
        "cargo",
        &["metadata", "--locked", "--format-version=1"],
    )?;
    select(
        &String::from_utf8(used)?,
        &serde_json::from_slice(&metadata)?,
    )
}

fn select(used: &str, metadata: &Value) -> Result<BTreeSet<Package>> {
    let used: BTreeSet<(&str, &str)> = used
        .lines()
        .filter_map(|line| {
            let mut words = line.split(' ');
            Some((words.next()?, words.next()?.strip_prefix('v')?))
        })
        .collect();
    let mut selected = BTreeSet::new();
    let packages = metadata["packages"].as_array().context("no packages")?;
    for package in packages {
        let text = |key: &str| package[key].as_str();
        let (name, version) = text("name")
            .zip(text("version"))
            .context("unnamed package")?;
        // Only packages from a registry have a source; the others are UCleaner itself.
        if text("source").is_none() || !used.contains(&(name, version)) {
            continue;
        }
        let manifest = Path::new(text("manifest_path").context("no manifest path")?);
        let authors = package["authors"].as_array().into_iter().flatten();
        let origin: Vec<&str> = authors
            .chain([&package["repository"]])
            .filter_map(Value::as_str)
            .collect();
        let folder = manifest.parent().context("no package folder")?.to_owned();
        let license_file = text("license_file").map(|file| folder.join(file));
        selected.insert(Package {
            name: name.to_owned(),
            version: version.to_owned(),
            license: text("license").unwrap_or("see below").to_owned(),
            origin: origin.join(", "),
            folder,
            license_file,
        });
    }
    Ok(selected)
}

fn license_texts(folder: &Path, license_file: Option<&Path>) -> Result<BTreeSet<String>> {
    let mut texts = BTreeSet::new();
    let mut read_text = |path: &Path| -> Result<()> {
        let text = String::from_utf8_lossy(&std::fs::read(path)?).replace("\r\n", "\n");
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            texts.insert(trimmed.to_owned());
        }
        Ok(())
    };
    if let Some(path) = license_file
        && path.is_file()
    {
        read_text(path)?;
    }
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let path = entry.path();
        if path.is_file() && FILE_PREFIXES.iter().any(|prefix| name.starts_with(prefix)) {
            read_text(&path)?;
        }
    }
    Ok(texts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_should_only_keep_foreign_packages_that_are_used() {
        let package = |name: &str, source: Value| {
            serde_json::json!({
                "name": name, "version": "1.0.0", "source": source,
                "license": "MIT", "manifest_path": format!("/crates/{name}/Cargo.toml"),
            })
        };
        let metadata = serde_json::json!({ "packages": [
            package("used", "registry".into()),
            package("unused", "registry".into()),
            package("ucleaner", Value::Null),
        ]});
        let selected = select(
            "ucleaner v1.0.0 (/x)\nused v1.0.0\nused v2.0.0\n",
            &metadata,
        )
        .expect("valid metadata");
        let names: Vec<_> = selected.iter().map(|package| &package.name).collect();
        assert_eq!(names, ["used"], "unused crates and UCleaner need no notice");
    }

    #[test]
    fn license_texts_should_find_all_spellings() {
        let folder = tempfile::tempdir().expect("temporary folder");
        for (name, text) in [
            ("LICENSE-MIT", "mit\r\nline"),
            ("Copying.txt", "other"),
            ("README.md", "no license"),
        ] {
            std::fs::write(folder.path().join(name), text).expect("writable");
        }
        let texts = license_texts(folder.path(), None).expect("readable");
        assert_eq!(
            texts.into_iter().collect::<Vec<_>>(),
            ["mit\nline", "other"],
            "texts are cleaned up and sorted"
        );
    }
}
