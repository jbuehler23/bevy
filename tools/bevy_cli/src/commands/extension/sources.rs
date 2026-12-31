//! Lists the crates in an extension whose version does not tell what is in them.

use std::{fs, io, path::Path};

use anyhow::Context;
use serde::Serialize;

use super::project::plain_url;
use crate::external_cli::cargo::metadata::{Metadata, Package};

/// A crate from a folder or a repository. Extensions with the same one in different states do not fit
/// together.
#[derive(Serialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ExtensionCrate {
    name: String,
    version: String,
    /// A hash of the place it is from, which can be private.
    source: String,
    /// The commit it is from, or a hash of its files.
    content: String,
}

/// Lists the crates of the package in the folder `project` that are neither from a registry nor a part of
/// the Bevy from `bevy`.
pub(super) fn crates(
    metadata: &Metadata,
    project: &Path,
    bevy: &str,
) -> anyhow::Result<Vec<ExtensionCrate>> {
    let mut found = Vec::new();
    for package in &metadata.packages {
        if package.folder()? != project
            && let Some((source, content)) = state(package, bevy)?
        {
            found.push(ExtensionCrate {
                name: package.name.clone(),
                version: package.version.clone(),
                source: blake3::hash(source.as_bytes()).to_string(),
                content,
            });
        }
    }
    found.sort();
    Ok(found)
}

/// Where a package is from and what tells its files apart from others, unless its version does.
fn state(package: &Package, bevy: &str) -> anyhow::Result<Option<(String, String)>> {
    let Some(source) = &package.source else {
        let folder = package.folder()?;
        let bevy = Path::new(bevy);
        if folder == bevy || folder.starts_with(bevy.join("crates")) {
            return Ok(None);
        }
        let hash = hash(folder);
        let hash = hash.with_context(|| format!("cannot read {}", folder.display()))?;
        return Ok(Some((folder.display().to_string(), hash)));
    };
    let Some(repository) = source.strip_prefix("git+") else {
        return Ok(None);
    };
    if repository.starts_with(bevy) && bevy.contains('#') {
        return Ok(None);
    }
    let (place, commit) = repository.rsplit_once('#').unwrap_or((repository, ""));
    let (url, reference) = place.split_once('?').unwrap_or((place, ""));
    let place = format!("{}?{reference}", plain_url(url));
    Ok(Some((place, commit.to_owned())))
}

/// Hashes the files in a folder, without those that Git and Cargo write.
fn hash(folder: &Path) -> io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    let mut waiting = vec![(String::new(), folder.to_owned())];
    let mut files = Vec::new();
    while let Some((name, path)) = waiting.pop() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let part = entry.file_name();
            let name = format!("{name}/{}", part.to_string_lossy());
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                if part != ".git" && !path.join("CACHEDIR.TAG").exists() {
                    waiting.push((name, path));
                }
            } else {
                files.push((name, path));
            }
        }
    }
    files.sort();
    for (name, path) in files {
        let bytes = if path.is_dir() {
            fs::read_link(&path)?.into_os_string().into_encoded_bytes()
        } else {
            fs::read(&path).or_else(|error| match error.kind() {
                io::ErrorKind::NotFound => Ok(Vec::new()),
                _ => Err(error),
            })?
        };
        for part in [name.as_bytes(), &bytes] {
            hasher.update(&(part.len() as u64).to_le_bytes());
            hasher.update(part);
        }
    }
    Ok(hasher.finalize().to_string())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;

    use super::{super::tests::TestFolder, *};

    const BEVY: &str = "https://example.com/bevy?branch=main#0a1b2c3d";

    fn metadata(packages: &[(&str, &Path, Option<&str>)]) -> Metadata {
        let packages = packages.iter().map(|(name, folder, source)| {
            json!({
                "name": name, "version": "0.1.0", "edition": "2024", "authors": [], "features": {},
                "targets": [], "dependencies": [], "manifest_path": folder.join("Cargo.toml"),
                "source": source,
            })
        });
        Metadata {
            packages: packages
                .map(|package| serde_json::from_value(package).unwrap())
                .collect(),
            workspace_root: PathBuf::new(),
            target_directory: PathBuf::new(),
        }
    }

    fn listed(source: &str) -> Option<ExtensionCrate> {
        let metadata = metadata(&[("one", Path::new("/one"), Some(source))]);
        crates(&metadata, Path::new("/hello"), BEVY).unwrap().pop()
    }

    #[test]
    fn a_crate_from_a_repository_has_its_commit() {
        let first = listed("git+https://example.com/one?branch=main#0a1b").unwrap();
        assert_eq!(first.content, "0a1b");
        assert!(!first.source.contains("example"));
        let second = listed("git+https://Example.com/one.git?branch=main#4567").unwrap();
        assert_eq!(second.source, first.source);
        assert_eq!(second.content, "4567");
        let other = listed("git+https://example.com/one?branch=other#0a1b").unwrap();
        assert_ne!(other.source, first.source);
    }

    #[test]
    fn crates_with_a_known_state_are_left_out() {
        for source in [
            "registry+https://github.com/rust-lang/crates.io-index",
            "sparse+https://example.com/index/",
            "git+https://example.com/bevy?branch=main#0a1b2c3d4e5f",
        ] {
            assert_eq!(listed(source), None, "{source}");
        }
        let other_commit = "git+https://example.com/bevy?branch=main#4e5f0a1b2c3d";
        assert!(listed(other_commit).is_some());
    }

    #[test]
    fn a_crate_in_a_folder_has_a_hash_of_its_files() {
        let folder = TestFolder::new("sources");
        let one = folder.0.join("one");
        let bevy = folder.0.join("bevy");
        folder.write("one/src/lib.rs", "f32");
        folder.write("bevy/tools/two/src/lib.rs", "f32");
        let metadata = metadata(&[
            ("hello", &folder.0.join("hello"), None),
            ("one", &one, None),
            ("two", &bevy.join("tools/two"), None),
            ("bevy", &bevy, None),
            ("bevy_math", &bevy.join("crates/bevy_math"), None),
        ]);
        let list = || {
            let bevy = bevy.to_str().unwrap();
            crates(&metadata, &folder.0.join("hello"), bevy).unwrap()
        };
        let first = list();
        let names: Vec<_> = first.iter().map(|found| &*found.name).collect();
        assert_eq!(names, ["one", "two"]);

        folder.write("one/.git/HEAD", "main");
        folder.write("one/target/CACHEDIR.TAG", "");
        folder.write("one/target/file", "");
        assert_eq!(list(), first);

        let mut seen = vec![first[0].content.clone()];
        for (file, text) in [("one/src/lib.rs", "f64"), ("one/src/new.rs", "")] {
            folder.write(file, text);
            let found = list().swap_remove(0);
            assert_eq!(found.source, first[0].source);
            assert!(!seen.contains(&found.content), "{file}");
            seen.push(found.content);
        }
        fs::rename(one.join("src/new.rs"), one.join("src/other.rs")).unwrap();
        assert!(!seen.contains(&list()[0].content));
    }
}
