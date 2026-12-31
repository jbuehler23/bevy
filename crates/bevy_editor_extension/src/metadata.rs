use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{record, Build, ExtensionError};

/// The number that is raised when the metadata or the entry point of extensions changes.
const FORMAT: u32 = 1;

/// The metadata of an extension, stored as [`FILE`](Self::FILE) next to its library.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ExtensionInfo {
    /// The name of the package.
    pub name: String,
    /// The version of the package.
    pub version: String,
    /// Who wrote it.
    #[serde(default)]
    pub authors: Vec<String>,
    /// What it does.
    #[serde(default)]
    pub description: String,
    /// The file name of the library, in the folder of the metadata.
    pub library: String,
    /// The BLAKE3 hash of the library.
    pub checksum: String,
    /// The editor it fits.
    pub build: Build,
}

/// The start of the metadata, which stays readable in later formats.
#[derive(Deserialize)]
struct Format {
    format: u32,
}

#[derive(Serialize, Deserialize)]
struct Stored<T> {
    format: u32,
    #[serde(flatten)]
    info: T,
}

/// A library that was found to fit this editor and to be the one its metadata describes.
#[cfg_attr(
    not(feature = "shared"),
    expect(dead_code, reason = "Only the `shared` feature opens libraries.")
)]
pub(crate) struct CheckedLibrary(PathBuf);

#[cfg(feature = "shared")]
impl CheckedLibrary {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl ExtensionInfo {
    /// The name of the metadata file.
    pub const FILE: &'static str = "extension.json";

    /// Reads the metadata in `folder`.
    pub fn read(folder: &Path) -> Result<Self, ExtensionError> {
        let file = folder.join(Self::FILE);
        let text = fs::read(&file).map_err(|error| ExtensionError::NoMetadata {
            file: file.clone(),
            error: error.to_string(),
        })?;
        let damaged = |error: serde_json::Error| ExtensionError::DamagedMetadata {
            file: file.clone(),
            error: error.to_string(),
        };
        let Format { format } = serde_json::from_slice(&text).map_err(damaged)?;
        if format != FORMAT {
            return Err(ExtensionError::OtherFormat { file, format });
        }
        let Stored::<Self> { info, .. } = serde_json::from_slice(&text).map_err(damaged)?;
        if !is_file_name(&info.library) {
            return Err(ExtensionError::DamagedMetadata {
                file,
                error: format!("\"{}\" is not the name of a file", info.library),
            });
        }
        Ok(info)
    }

    /// Reads the metadata that is compiled into `library`, without opening it.
    pub fn of_library(library: &Path) -> Result<Self, ExtensionError> {
        let bytes = read_library(library)?;
        let name = library.file_name().unwrap_or_default().to_string_lossy();
        let info = record::read(&bytes).ok_or_else(|| ExtensionError::NoExtension {
            library: library.to_owned(),
        })?;
        Ok(Self {
            library: name.into_owned(),
            checksum: checksum(&bytes),
            ..info
        })
    }

    /// Copies a compiled `library` into `folder` and writes its metadata next to it.
    pub fn write(library: &Path, folder: &Path) -> Result<Self, ExtensionError> {
        let info = Self::of_library(library)?;
        let stored = Stored {
            format: FORMAT,
            info: &info,
        };
        let text = serde_json::to_string_pretty(&stored).map_err(io::Error::from);
        let write = |text: String| {
            fs::create_dir_all(folder)?;
            let target = folder.join(&info.library);
            if fs::canonicalize(&target).ok() != fs::canonicalize(library).ok() {
                let new = folder.join(format!("{}.new", info.library));
                fs::copy(library, &new)?;
                fs::rename(new, target)?;
            }
            fs::write(folder.join(Self::FILE), text + "\n")
        };
        text.and_then(write)
            .map_err(|error| ExtensionError::Write {
                folder: folder.to_owned(),
                error: error.to_string(),
            })?;
        Ok(info)
    }

    /// Checks that the library in `folder` fits an editor with the build `editor` and is the one described
    /// here.
    pub(crate) fn check(
        &self,
        folder: &Path,
        editor: &Build,
    ) -> Result<CheckedLibrary, ExtensionError> {
        let differences = editor.differences(&self.build);
        if !differences.is_empty() {
            return Err(ExtensionError::OtherBuild(differences));
        }
        let path = folder.join(&self.library);
        if checksum(&read_library(&path)?) != self.checksum {
            return Err(ExtensionError::OtherLibrary { library: path });
        }
        Ok(CheckedLibrary(path))
    }
}

fn is_file_name(name: &str) -> bool {
    Path::new(name)
        .file_name()
        .is_some_and(|file| file.to_str() == Some(name))
}

fn read_library(library: &Path) -> Result<Vec<u8>, ExtensionError> {
    fs::read(library).map_err(|error| ExtensionError::NoLibrary {
        library: library.to_owned(),
        error: error.to_string(),
    })
}

fn checksum(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_string()
}
