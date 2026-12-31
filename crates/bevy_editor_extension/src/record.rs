//! The record that a compiled extension carries: a JSON text that tools read without opening the library.

use alloc::{borrow::ToOwned, string::String, vec::Vec};

use serde::Deserialize;

use crate::{Build, ExtensionCrate, Profile};

/// What this crate was built from.
pub const BUILD: [&str; 11] = [
    env!("CARGO_PKG_VERSION"),
    env!("BEVY_BUILD_COMMIT"),
    env!("BEVY_BUILD_CHANGES"),
    env!("BEVY_BUILD_RUSTC"),
    env!("BEVY_BUILD_TARGET"),
    env!("BEVY_BUILD_OPT_LEVEL"),
    env!("BEVY_BUILD_DEBUG_INFO"),
    if cfg!(debug_assertions) { "on" } else { "off" },
    if cfg!(panic = "unwind") {
        "unwind"
    } else {
        "abort"
    },
    env!("BEVY_BUILD_RUSTFLAGS"),
    env!("BEVY_BUILD_TARGET_FEATURES"),
];

const START: &[u8] = b"\0bevy_editor_extension\x03";
const END: &[u8] = b"\0";

/// The JSON around the fields of [`BUILD`].
const JSON: [&str; BUILD.len() + 1] = [
    r#"","build":{"bevy_version":""#,
    r#"","bevy_commit":""#,
    r#"","bevy_changes":""#,
    r#"","rustc":""#,
    r#"","target":""#,
    r#"","profile":{"opt_level":""#,
    r#"","debug_info":""#,
    r#"","debug_assertions":""#,
    r#"","panic":""#,
    r#""},"rustflags":""#,
    r#"","target_features":""#,
    r#"","bevy_features":["#,
];

/// What an extension tells about itself, next to [`BUILD`].
pub struct About<'a> {
    /// The name of the Cargo package.
    pub name: &'a str,
    /// The version of the Cargo package.
    pub version: &'a str,
    /// The features of Bevy.
    pub features: &'a [&'a str],
    /// The JSON list of [`ExtensionCrate`]s that `bevy extension pack` gives the compiler.
    pub crates: Option<&'a str>,
}

/// The length of the record.
pub const fn length(about: &About) -> usize {
    text::<0>(about).length
}

/// Writes the record. `N` is its [`length`].
pub const fn write<const N: usize>(about: &About) -> [u8; N] {
    text(about).bytes
}

/// The content of the record.
#[derive(Deserialize, Debug, PartialEq)]
pub(crate) struct Record {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) build: Build,
    pub(crate) crates: Vec<ExtensionCrate>,
}

impl Record {
    /// Finds the record in the bytes of a library, unless there is none or more than one.
    pub(crate) fn find(library: &[u8]) -> Option<Self> {
        let windows = library.windows(START.len()).enumerate();
        let mut starts = windows.filter(|(_, bytes)| *bytes == START);
        let (Some((start, _)), None) = (starts.next(), starts.next()) else {
            return None;
        };
        let mut texts = library[start + START.len()..].split(|byte| *byte == END[0]);
        serde_json::from_slice(texts.next()?).ok()
    }
}

/// Text that is counted, and kept as far as it fits.
struct Text<const N: usize> {
    bytes: [u8; N],
    length: usize,
}

const fn text<const N: usize>(about: &About) -> Text<N> {
    let mut record = Text {
        bytes: [0; N],
        length: 0,
    };
    record.put(START);
    record.put(br#"{"name":""#);
    record.put_escaped(about.name.as_bytes());
    record.put(br#"","version":""#);
    record.put_escaped(about.version.as_bytes());
    let mut field = 0;
    while field < BUILD.len() {
        record.put(JSON[field].as_bytes());
        record.put_escaped(BUILD[field].as_bytes());
        field += 1;
    }
    record.put(JSON[field].as_bytes());
    let features = about.features;
    let mut feature = 0;
    while feature < features.len() {
        record.put(if feature == 0 { b"\"" } else { b",\"" });
        record.put_escaped(features[feature].as_bytes());
        record.put(b"\"");
        feature += 1;
    }
    record.put(br#"]},"crates":"#);
    record.put(match about.crates {
        Some(crates) => crates.as_bytes(),
        None => b"null",
    });
    record.put(b"}");
    record.put(END);
    record
}

impl<const N: usize> Text<N> {
    const fn put(&mut self, bytes: &[u8]) {
        let mut index = 0;
        while index < bytes.len() {
            if self.length < N {
                self.bytes[self.length] = bytes[index];
            }
            self.length += 1;
            index += 1;
        }
    }

    const fn put_escaped(&mut self, bytes: &[u8]) {
        let mut index = 0;
        while index < bytes.len() {
            if matches!(bytes[index], b'"' | b'\\') {
                self.put(b"\\");
            }
            self.put(&[bytes[index]]);
            index += 1;
        }
    }
}

impl Build {
    /// Reads the fields in the order of [`BUILD`].
    #[doc(hidden)]
    pub fn new(fields: &[&str; BUILD.len()], features: &[&str]) -> Self {
        let [version, commit, changes, rustc, target, opt_level, debug_info, debug_assertions, panic, flags, target_features] =
            fields.map(ToOwned::to_owned);
        Self {
            bevy_version: version,
            bevy_commit: commit,
            bevy_changes: changes,
            bevy_features: features.iter().map(|name| (*name).to_owned()).collect(),
            rustc,
            rustflags: flags,
            target,
            target_features,
            profile: Profile {
                opt_level,
                debug_info,
                debug_assertions,
                panic,
            },
            crates: Vec::new(),
        }
    }
}
