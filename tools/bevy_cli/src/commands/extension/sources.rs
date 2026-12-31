//! Lists the crates in an extension whose version does not tell what is in them.

use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};

use super::state::state;
use crate::external_cli::cargo::metadata::Metadata;

/// A crate from a folder or a repository. Extensions with the same one in different states do not fit
/// together.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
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
        let folder = package.folder()?;
        if folder == project {
            continue;
        }
        let state = state(package.source.as_deref(), folder, bevy)
            .with_context(|| format!("cannot read {}", folder.display()))?;
        found.extend(state.map(|(source, content)| ExtensionCrate {
            name: package.name.clone(),
            version: package.version.clone(),
            source,
            content,
        }));
    }
    found.sort();
    Ok(found)
}

/// Checks that `extension` has no crate in another state than `editor`.
pub(super) fn check(editor: &[ExtensionCrate], extension: &[ExtensionCrate]) -> anyhow::Result<()> {
    let is_other = |own: &&ExtensionCrate| {
        let is_same = |other: &ExtensionCrate| {
            (&own.name, &own.version, &own.source) == (&other.name, &other.version, &other.source)
        };
        editor
            .iter()
            .any(|other| is_same(other) && own.content != other.content)
    };
    let others: Vec<_> = extension
        .iter()
        .filter(is_other)
        .map(|found| format!("`{} {}`", found.name, found.version))
        .collect();
    anyhow::ensure!(
        others.is_empty(),
        "the editor was built with other files of {} than the extension would be. Build the editor again, or \
        go back to the files it was built with",
        others.join(", ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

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
    fn a_crate_that_the_editor_has_in_another_state_is_an_error() {
        let one = listed("git+https://example.com/one?branch=main#0a1b").unwrap();
        let two = listed("git+https://example.com/two?branch=main#0a1b").unwrap();
        let changed = ExtensionCrate {
            content: "4567".to_owned(),
            ..one.clone()
        };
        let editor = [one.clone(), two];
        check(&editor, &[one]).unwrap();
        check(&[], core::slice::from_ref(&changed)).unwrap();
        let error = check(&editor, &[changed]).unwrap_err().to_string();
        assert!(error.contains("other files of `one 0.1.0`"), "{error}");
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
