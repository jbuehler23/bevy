//! The text that a compiled extension carries, which is read without opening the library.

use alloc::{borrow::ToOwned, vec::Vec};

use crate::{Build, ExtensionInfo, Profile};

/// What this crate was built from.
pub const BUILD: [&str; 10] = [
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
];

const START: &[u8] = b"\0bevy_editor_extension\x02";
const SEPARATOR: u8 = 0x1f;
const END: u8 = 0;

/// The length of the record with these fields.
pub const fn length(groups: &[&[&str]]) -> usize {
    let mut length = START.len() + 1;
    let mut group = 0;
    while group < groups.len() {
        let mut field = 0;
        while field < groups[group].len() {
            length += groups[group][field].len() + 1;
            field += 1;
        }
        group += 1;
    }
    length
}

/// Writes the fields one after the other. `N` is their [`length`].
pub const fn write<const N: usize>(groups: &[&[&str]]) -> [u8; N] {
    let mut record = [END; N];
    let mut end = put(&mut record, 0, START);
    let mut group = 0;
    while group < groups.len() {
        let mut field = 0;
        while field < groups[group].len() {
            end = put(&mut record, end, groups[group][field].as_bytes());
            end = put(&mut record, end, &[SEPARATOR]);
            field += 1;
        }
        group += 1;
    }
    record
}

const fn put(record: &mut [u8], at: usize, bytes: &[u8]) -> usize {
    let mut index = 0;
    while index < bytes.len() {
        record[at + index] = bytes[index];
        index += 1;
    }
    at + bytes.len()
}

/// Finds the record in the bytes of a library. The library's file name and checksum are left empty.
pub(crate) fn read(library: &[u8]) -> Option<ExtensionInfo> {
    let start = library
        .windows(START.len())
        .position(|bytes| bytes == START)?;
    let record = library[start + START.len()..].split(|byte| *byte == END);
    let text = str::from_utf8(record.into_iter().next()?).ok()?;
    let mut fields = text.strip_suffix(char::from(SEPARATOR))?;
    let mut next = || {
        let (field, rest) = fields.split_once(char::from(SEPARATOR))?;
        fields = rest;
        Some(field)
    };
    let [name, version, authors, description] = [next()?, next()?, next()?, next()?];
    let mut build = [""; BUILD.len()];
    for field in &mut build[..BUILD.len() - 1] {
        *field = next()?;
    }
    let (flags, features) = fields
        .split_once(char::from(SEPARATOR))
        .unwrap_or((fields, ""));
    build[BUILD.len() - 1] = flags;
    let features = features.split(char::from(SEPARATOR));
    let features: Vec<_> = features.filter(|name| !name.is_empty()).collect();
    Some(ExtensionInfo {
        name: name.to_owned(),
        version: version.to_owned(),
        authors: authors
            .split(':')
            .filter(|author| !author.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        description: description.to_owned(),
        library: Default::default(),
        checksum: Default::default(),
        build: Build::new(&build, &features),
    })
}

impl Build {
    /// Reads the fields in the order of [`BUILD`].
    #[doc(hidden)]
    pub fn new(fields: &[&str; BUILD.len()], features: &[&str]) -> Self {
        let [version, commit, changes, rustc, target, opt_level, debug_info, debug_assertions, panic, flags] =
            fields.map(ToOwned::to_owned);
        Self {
            bevy_version: version,
            bevy_commit: Some(commit).filter(|commit| !commit.is_empty()),
            bevy_changes: Some(changes).filter(|changes| !changes.is_empty()),
            bevy_features: features.iter().map(|name| (*name).to_owned()).collect(),
            rustc,
            rustflags: flags,
            target,
            profile: Profile {
                opt_level,
                debug_info,
                debug_assertions,
                panic,
            },
        }
    }
}
