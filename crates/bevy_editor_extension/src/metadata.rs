use alloc::{collections::BTreeMap, string::String, vec::Vec};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{package::Package, Build, ExtensionError};

/// The metadata of an extension, stored as [`FILE`](Self::FILE) in its package.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ExtensionInfo {
    /// The name of the Cargo package.
    pub name: String,
    /// The version of the Cargo package.
    pub version: String,
    /// Who wrote it.
    #[serde(default)]
    pub authors: Vec<String>,
    /// What it does.
    #[serde(default)]
    pub description: String,
    /// The library for each platform.
    pub builds: BTreeMap<String, ExtensionLibrary>,
}

/// A library in the package of an extension.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ExtensionLibrary {
    /// Its name in the package, such as `libraries/x86_64-unknown-linux-gnu/libhello.so`.
    pub library: String,
    /// Its BLAKE3 hash.
    pub checksum: String,
    /// The editor it fits.
    pub build: Build,
    /// The crates in it that are not told apart by their version.
    pub crates: Vec<ExtensionCrate>,
}

/// A crate in the library of an extension that is from a folder or a repository. Two libraries with the
/// same one in different states disagree about its types without a sign of it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ExtensionCrate {
    /// The name of its Cargo package.
    pub name: String,
    /// The version of its Cargo package.
    pub version: String,
    /// A hash of the place it is from.
    pub source: String,
    /// The commit it is from, or a hash of its files.
    pub content: String,
}

impl ExtensionCrate {
    /// Whether `other` is the same crate in another state.
    fn is_in_conflict_with(&self, other: &Self) -> bool {
        let id = |found: &Self| {
            (
                found.name.clone(),
                found.version.clone(),
                found.source.clone(),
            )
        };
        id(self) == id(other) && self.content != other.content
    }
}

impl ExtensionLibrary {
    /// Finds a crate that is in `others` in another state.
    fn conflict(&self, others: &[ExtensionCrate]) -> Option<&ExtensionCrate> {
        let mut own = self.crates.iter();
        own.find(|found| others.iter().any(|other| found.is_in_conflict_with(other)))
    }
}

impl ExtensionInfo {
    /// The name of the metadata in the package.
    pub const FILE: &'static str = "extension.json";

    /// Reads the metadata of the package `file`.
    pub fn read(file: &Path) -> Result<Self, ExtensionError> {
        Package::open(file).map(|package| package.info)
    }

    /// Finds a crate that `other` has in another state, in the libraries for `platform`.
    pub(crate) fn conflict(&self, other: &Self, platform: &str) -> Option<&ExtensionCrate> {
        let others = &other.builds.get(platform)?.crates;
        self.builds.get(platform)?.conflict(others)
    }

    /// Finds the library that fits an editor with the build `editor`.
    pub fn library_for(&self, editor: &Build) -> Result<&ExtensionLibrary, ExtensionError> {
        let Some(library) = self.builds.get(&editor.target) else {
            return Err(ExtensionError::OtherPlatform {
                editor: editor.target.clone(),
                extension: self.builds.keys().cloned().collect(),
            });
        };
        let differences = editor.differences(&library.build);
        if !differences.is_empty() {
            return Err(ExtensionError::OtherBuild(differences));
        }
        match library.conflict(&editor.crates) {
            Some(found) => Err(ExtensionError::OtherCrateInEditor {
                name: found.name.clone(),
                version: found.version.clone(),
            }),
            None => Ok(library),
        }
    }
}
