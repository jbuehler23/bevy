//! The `.bext` file, a zip file with the metadata in [`METADATA`] and a library for each platform.

use alloc::collections::{BTreeMap, BTreeSet};
use std::io::{self, Cursor, Write};

use anyhow::Context;
use serde::Serialize;
use serde_json::Value;
use zip::{write::SimpleFileOptions, DateTime, ZipWriter};

const METADATA: &str = "extension.json";

/// The number that is raised when the package changes.
const FORMAT: u32 = 1;

/// What the build record in a library starts and ends with.
const RECORD_START: &[u8] = b"\0bevy_editor_extension\x03";
const RECORD_END: u8 = 0;

/// What the metadata says about an extension.
#[derive(Serialize)]
pub(super) struct About<'a> {
    pub(super) name: &'a str,
    pub(super) version: &'a str,
    pub(super) authors: &'a [String],
    pub(super) description: &'a str,
}

#[derive(Serialize)]
struct Metadata<'a> {
    format: u32,
    #[serde(flatten)]
    about: &'a About<'a>,
    /// The library for each platform.
    builds: BTreeMap<&'a str, Library>,
}

#[derive(Serialize)]
struct Library {
    /// Its name in the package.
    library: String,
    /// Its BLAKE3 hash.
    checksum: String,
    /// The editor it fits.
    build: Value,
    /// The crates in it that are not told apart by their version.
    crates: Value,
}

/// Reads the record in the bytes of a library, without opening the library.
pub(super) fn read_record(library: &[u8]) -> Option<Value> {
    let start = library
        .windows(RECORD_START.len())
        .position(|bytes| bytes == RECORD_START)?;
    let record = library[start + RECORD_START.len()..].split(|byte| *byte == RECORD_END);
    serde_json::from_slice(record.into_iter().next()?).ok()
}

/// Lists the parts of two build records that are not the same.
pub(super) fn differences(editor: &Value, extension: &Value) -> Vec<String> {
    fn flat<'a>(name: String, value: &'a Value, parts: &mut BTreeMap<String, &'a Value>) {
        match value {
            Value::Object(fields) => {
                for (field, value) in fields {
                    flat(format!("{name}/{field}"), value, parts);
                }
            }
            Value::Array(items) => {
                for item in items {
                    parts.insert(format!("{name}/{item}"), item);
                }
            }
            value => _ = parts.insert(name, value),
        }
    }
    let parts = |record| {
        let mut parts = BTreeMap::new();
        flat(String::new(), record, &mut parts);
        parts
    };
    let (editor, extension) = (parts(editor), parts(extension));
    let names: BTreeSet<_> = editor.keys().chain(extension.keys()).collect();
    let text = |value: Option<&&Value>| value.map_or("nothing".to_owned(), ToString::to_string);
    names
        .into_iter()
        .map(|name| (name, editor.get(name), extension.get(name)))
        .filter(|(_, editor, extension)| editor != extension)
        .map(|(name, editor, extension)| {
            let name = name.trim_start_matches('/');
            let (editor, extension) = (text(editor), text(extension));
            format!("{name}: {editor} in the editor, {extension} in the extension")
        })
        .collect()
}

/// Names the files of the package for a library with the record `record`.
pub(super) fn files(
    about: &About,
    target: &str,
    library_name: &str,
    library: Vec<u8>,
    mut record: Value,
) -> anyhow::Result<BTreeMap<String, Vec<u8>>> {
    let place = format!("libraries/{target}/{library_name}");
    let entry = Library {
        library: place.clone(),
        checksum: blake3::hash(&library).to_string(),
        build: record["build"].take(),
        crates: record["crates"].take(),
    };
    let metadata = Metadata {
        format: FORMAT,
        about,
        builds: BTreeMap::from([(target, entry)]),
    };
    let text = serde_json::to_string_pretty(&metadata).context("cannot write the metadata")? + "\n";
    Ok(BTreeMap::from([
        (METADATA.to_owned(), text.into_bytes()),
        (place, library),
    ]))
}

/// Writes a zip file that is the same for the same files.
pub(super) fn zip(files: BTreeMap<String, Vec<u8>>) -> io::Result<Vec<u8>> {
    let options = SimpleFileOptions::default()
        .last_modified_time(DateTime::default())
        .unix_permissions(0o644);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        writer.start_file(name, options)?;
        writer.write_all(&bytes)?;
    }
    Ok(writer.finish()?.into_inner())
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use serde_json::json;
    use zip::ZipArchive;

    use super::*;

    const ABOUT: About = About {
        name: "hello",
        version: "1.2.0",
        authors: &[],
        description: "Says \"hello\"",
    };

    fn library() -> Vec<u8> {
        let text = br#"{"name": "hello", "build": {"rustc": "1"}, "crates": []}"#;
        let record = [RECORD_START, text, &[RECORD_END]].concat();
        [b"\x7fELF before".as_slice(), &record, b"after\0"].concat()
    }

    #[test]
    fn reads_the_record_in_a_library() {
        let record = read_record(&library()).unwrap();
        assert_eq!(record["build"], json!({"rustc": "1"}));
        assert_eq!(read_record(b"\x7fELF nothing"), None);
        assert_eq!(read_record(&[RECORD_START, b"{"].concat()), None);
        assert_eq!(read_record(RECORD_START), None);
    }

    #[test]
    fn names_the_parts_of_the_record_that_differ() {
        let editor = json!({"rustc": "1", "profile": {"panic": "abort", "debug": "0"}});
        let extension = json!({"rustc": "1", "profile": {"panic": "unwind", "debug": "0"}});
        assert_eq!(
            differences(&editor, &extension),
            ["profile/panic: \"abort\" in the editor, \"unwind\" in the extension"]
        );
        assert!(differences(&editor, &editor).is_empty());

        let editor = json!({"features": ["png", "std"]});
        let extension = json!({"features": ["std", "webp", "png"]});
        assert_eq!(
            differences(&editor, &extension),
            ["features/\"webp\": nothing in the editor, \"webp\" in the extension"]
        );
    }

    #[test]
    fn writes_the_same_package_with_the_metadata_and_the_library() {
        let write = || {
            let record = read_record(&library()).unwrap();
            let files = files(&ABOUT, "x86_64-linux", "libhello.so", library(), record);
            zip(files.unwrap()).unwrap()
        };
        let package = write();
        assert_eq!(package, write());

        let mut package = ZipArchive::new(Cursor::new(package)).unwrap();
        let mut read = |name: &str| {
            let mut bytes = Vec::new();
            package
                .by_name(name)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            bytes
        };
        let metadata: Value = serde_json::from_slice(&read("extension.json")).unwrap();
        assert_eq!(metadata["format"], 1);
        assert_eq!(metadata["name"], "hello");
        assert_eq!(metadata["description"], "Says \"hello\"");
        let build = &metadata["builds"]["x86_64-linux"];
        assert_eq!(build["library"], "libraries/x86_64-linux/libhello.so");
        assert_eq!(build["checksum"], blake3::hash(&library()).to_string());
        assert_eq!(build["build"], json!({"rustc": "1"}));
        assert_eq!(build["crates"], json!([]));
        assert_eq!(read("libraries/x86_64-linux/libhello.so"), library());
    }
}
