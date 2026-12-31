use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use zip::{read::ZipFile, result::ZipError, ZipArchive};

use crate::{
    cache::{is_checksum, Cache},
    record::{Record, BUILD},
    Build, EditorExtensions, ExtensionError, ExtensionInfo,
};

/// The number that is raised when the package or the entry point of extensions changes.
const FORMAT: u32 = 1;

const MOST_FILES: usize = 1000;
const LARGEST_METADATA: u64 = 1 << 20;
const LARGEST_LIBRARY: u64 = 1 << 29;

/// The start of the metadata, which stays readable in later formats.
#[derive(Deserialize)]
struct Format {
    format: u32,
}

/// The `.bext` file of an extension, a zip file with its metadata and libraries. Nothing in it is
/// trusted.
pub(crate) struct Package {
    file: PathBuf,
    archive: ZipArchive<File>,
    pub(crate) info: ExtensionInfo,
}

/// An editor whose program and shared Bevy library belong together, with the extensions in it.
pub(crate) struct CheckedEditor<'a> {
    build: &'a Build,
    extensions: Vec<&'a ExtensionInfo>,
}

impl<'a> CheckedEditor<'a> {
    /// Checks that `build`, which is compiled into the program, is that of the shared library.
    pub(crate) fn new(
        build: Option<&'a Build>,
        extensions: &'a EditorExtensions,
    ) -> Result<Self, ExtensionError> {
        let build = build.ok_or(ExtensionError::NoSharedBevy)?;
        if cfg!(feature = "shared") && !build.has_source() {
            return Err(ExtensionError::UnknownBevy);
        }
        let features: Vec<_> = build.bevy_features.iter().map(String::as_str).collect();
        let differences = build.differences(&Build::new(&BUILD, &features));
        if !differences.is_empty() {
            return Err(ExtensionError::OtherSharedBevy(differences));
        }
        Ok(Self {
            build,
            extensions: extensions.opened().collect(),
        })
    }

    /// Checks that the editor has no extension that keeps the one with `info` out.
    fn check_others(&self, info: &ExtensionInfo) -> Result<(), ExtensionError> {
        for other in &self.extensions {
            if other.name == info.name {
                return Err(ExtensionError::LoadedTwice);
            }
            if let Some(found) = info.conflict(other, &self.build.target) {
                return Err(ExtensionError::OtherCrate {
                    name: found.name.clone(),
                    version: found.version.clone(),
                    extension: other.name.clone(),
                });
            }
        }
        Ok(())
    }
}

/// A library that can be opened in the editor it was checked for. It is the one that the metadata of its
/// package describes. The record inside it says that it was built from the same Bevy with the same
/// compiler and settings as the editor. No extension in the editor has one of its crates in another
/// state.
#[cfg_attr(
    not(feature = "shared"),
    expect(dead_code, reason = "Only the `shared` feature opens libraries.")
)]
pub(crate) struct CheckedLibrary {
    path: PathBuf,
    /// Keeps the file until the library is open.
    _cache: Cache,
}

#[cfg(feature = "shared")]
impl CheckedLibrary {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Package {
    /// Checks the list of files in the package and reads its metadata.
    pub(crate) fn open(file: &Path) -> Result<Self, ExtensionError> {
        let damaged = |error: String| ExtensionError::Damaged {
            file: file.to_owned(),
            error,
        };
        let opened = File::open(file).map_err(|error| ExtensionError::NoPackage {
            file: file.to_owned(),
            error: error.to_string(),
        })?;
        let mut archive = ZipArchive::new(opened).map_err(|error| damaged(error.to_string()))?;
        check_files(&mut archive).map_err(damaged)?;

        let metadata = read(&mut archive, ExtensionInfo::FILE, LARGEST_METADATA);
        let metadata = metadata.map_err(damaged)?;
        let not_read = |error: serde_json::Error| damaged(error.to_string());
        let Format { format } = serde_json::from_slice(&metadata).map_err(not_read)?;
        if format != FORMAT {
            return Err(ExtensionError::OtherFormat {
                file: file.to_owned(),
                format,
            });
        }
        let info: ExtensionInfo = serde_json::from_slice(&metadata).map_err(not_read)?;
        check_info(&info, &archive).map_err(damaged)?;
        Ok(Self {
            file: file.to_owned(),
            archive,
            info,
        })
    }

    /// Checks the library for `editor` and puts it into a folder of `cache` that is named by its checksum,
    /// unless it is there already.
    pub(crate) fn unpack(
        &mut self,
        editor: &CheckedEditor,
        cache: Option<&Path>,
    ) -> Result<CheckedLibrary, ExtensionError> {
        let library = self.info.library_for(editor.build)?;
        editor.check_others(&self.info)?;

        let folder = cache.ok_or(ExtensionError::NoCacheFolder)?;
        let not_unpacked = |error: std::io::Error| ExtensionError::Unpack {
            folder: folder.to_owned(),
            error: error.to_string(),
        };
        let cache = Cache::open(folder).map_err(not_unpacked)?;
        let path = cache.path(&library.checksum, file_name(&library.library));
        let is_right = |bytes: &Vec<u8>| checksum(bytes) == library.checksum;
        let unpacked = cache.read(&path).filter(is_right);
        let is_new = unpacked.is_none();
        let damaged = |error: String| ExtensionError::Damaged {
            file: self.file.clone(),
            error,
        };
        let bytes = match unpacked {
            Some(bytes) => bytes,
            None => read(&mut self.archive, &library.library, LARGEST_LIBRARY).map_err(damaged)?,
        };
        let other_library = || ExtensionError::OtherLibrary {
            file: self.file.clone(),
        };
        if !is_right(&bytes) {
            return Err(other_library());
        }

        let record = Record::find(&bytes);
        let record = record.ok_or_else(|| damaged("its library has no build record".to_owned()))?;
        let differences = editor.build.differences(&record.build);
        if !differences.is_empty() {
            return Err(ExtensionError::OtherBuild(differences));
        }
        let described = Record {
            name: self.info.name.clone(),
            version: self.info.version.clone(),
            build: library.build.clone(),
            crates: library.crates.clone(),
        };
        if record != described {
            return Err(other_library());
        }
        if is_new {
            cache.write(&path, &bytes).map_err(not_unpacked)?;
        }
        Ok(CheckedLibrary {
            path,
            _cache: cache,
        })
    }
}

/// Checks that the files have harmless names, do not overlap and are neither links nor locked.
fn check_files(archive: &mut ZipArchive<File>) -> Result<(), String> {
    if archive.len() > MOST_FILES {
        return Err(format!("it has more than {MOST_FILES} files"));
    }
    let checked = archive.validate_header_consistency();
    checked.map_err(|error| error.to_string())?;
    for index in 0..archive.len() {
        let file = archive.by_index_raw(index);
        let file = file.map_err(|error| error.to_string())?;
        let Some(name) = str::from_utf8(file.name_raw())
            .ok()
            .filter(|name| is_inside(name))
        else {
            let name = String::from_utf8_lossy(file.name_raw());
            return Err(format!("{name:?} is not the name of a file in a package"));
        };
        if !is_plain(&file) {
            return Err(format!("{name:?} is not a plain file"));
        }
    }
    Ok(())
}

/// Whether `name` stays in the folder that it is unpacked in, on every system.
fn is_inside(name: &str) -> bool {
    let name = name.strip_suffix('/').unwrap_or(name);
    let is_part = |part: &str| !matches!(part, "" | "." | "..");
    name.split('/').all(is_part) && !name.contains(['\\', ':', '\0'])
}

/// Whether the file is not a link, a device or encrypted.
fn is_plain(file: &ZipFile<File>) -> bool {
    const KIND: u32 = 0o170_000;
    const FILE: u32 = 0o100_000;
    const FOLDER: u32 = 0o040_000;
    let kind = file.unix_mode().unwrap_or_default() & KIND;
    matches!(kind, 0 | FILE | FOLDER) && !file.is_symlink() && !file.encrypted()
}

/// Checks what the metadata says about the libraries.
fn check_info(info: &ExtensionInfo, archive: &ZipArchive<File>) -> Result<(), String> {
    for (platform, build) in &info.builds {
        let name = &build.library;
        if archive.index_for_name(name).is_none() || file_name(name).is_empty() {
            return Err(format!("it has no library {name:?}"));
        }
        if !is_checksum(&build.checksum) {
            return Err(format!("{:?} is not a checksum", build.checksum));
        }
        if build.build.target != *platform {
            return Err(format!(
                "its library for {platform:?} is for another platform"
            ));
        }
    }
    Ok(())
}

/// The part of the name after the folders.
fn file_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// Unpacks a file in memory, unless its header names a size above `largest` or it has more than that.
pub(crate) fn read(
    archive: &mut ZipArchive<File>,
    name: &str,
    largest: u64,
) -> Result<Vec<u8>, String> {
    let mut file = archive.by_name(name).map_err(|error| match error {
        ZipError::FileNotFound => format!("it has no file {name:?}"),
        error => format!("{name:?} cannot be read: {error}"),
    })?;
    if file.size() > largest {
        return Err(format!("{name:?} is larger than {largest} bytes"));
    }
    let mut bytes = Vec::new();
    let result = file.read_to_end(&mut bytes);
    result.map_err(|error| format!("{name:?} cannot be unpacked: {error}"))?;
    Ok(bytes)
}

fn checksum(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_string()
}
