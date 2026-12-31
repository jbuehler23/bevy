use alloc::{
    borrow::ToOwned,
    collections::BTreeSet,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt;

use serde::{Deserialize, Serialize};

/// What a library is built from and how. An extension fits an editor only when this is the same.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Build {
    /// The version of Bevy.
    pub bevy_version: String,
    /// The commit of Bevy, when it is known.
    pub bevy_commit: Option<String>,
    /// A hash of the files of Bevy that differ from its commit.
    pub bevy_changes: Option<String>,
    /// The features of Bevy that are turned on.
    pub bevy_features: BTreeSet<String>,
    /// The version of the compiler, with its commit.
    pub rustc: String,
    /// The flags given to the compiler.
    pub rustflags: String,
    /// The platform it runs on.
    pub target: String,
    /// The settings of the Cargo profile.
    pub profile: Profile,
}

/// The settings of a Cargo profile in a [`Build`].
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// How much the code is optimized.
    pub opt_level: String,
    /// How much debug info there is.
    pub debug_info: String,
    /// Whether debug assertions are `on` or `off`.
    pub debug_assertions: String,
    /// What a panic does.
    pub panic: String,
}

/// A part of two [`Build`]s that is not the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    /// What differs.
    pub what: &'static str,
    /// What the editor has.
    pub editor: String,
    /// What the extension has.
    pub extension: String,
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} in the editor, {} in the extension",
            self.what, self.editor, self.extension
        )
    }
}

impl Build {
    /// Lists what `extension` has different from this build of the editor.
    pub fn differences(&self, extension: &Self) -> Vec<Difference> {
        let optional = |text: &Option<String>| text.clone().unwrap_or_else(|| "none".to_owned());
        let only_in = |one: &Self, other: &Self| {
            let names: Vec<_> = one.bevy_features.difference(&other.bevy_features).collect();
            match names.as_slice() {
                [] => "no others".to_owned(),
                names => format!("also {}", join(names)),
            }
        };
        let parts = [
            (
                "Bevy version",
                self.bevy_version.clone(),
                extension.bevy_version.clone(),
            ),
            (
                "Bevy commit",
                optional(&self.bevy_commit),
                optional(&extension.bevy_commit),
            ),
            (
                "Uncommitted changes in Bevy",
                optional(&self.bevy_changes),
                optional(&extension.bevy_changes),
            ),
            (
                "Bevy features",
                only_in(self, extension),
                only_in(extension, self),
            ),
            ("Compiler", self.rustc.clone(), extension.rustc.clone()),
            (
                "Compiler flags",
                quoted(&self.rustflags),
                quoted(&extension.rustflags),
            ),
            ("Platform", self.target.clone(), extension.target.clone()),
            (
                "Optimization level",
                self.profile.opt_level.clone(),
                extension.profile.opt_level.clone(),
            ),
            (
                "Debug info",
                self.profile.debug_info.clone(),
                extension.profile.debug_info.clone(),
            ),
            (
                "Debug assertions",
                self.profile.debug_assertions.clone(),
                extension.profile.debug_assertions.clone(),
            ),
            (
                "Panic setting",
                self.profile.panic.clone(),
                extension.profile.panic.clone(),
            ),
        ];
        parts
            .into_iter()
            .filter(|(_, editor, extension)| editor != extension)
            .map(|(what, editor, extension)| Difference {
                what,
                editor,
                extension,
            })
            .collect()
    }
}

fn join(names: &[&String]) -> String {
    let names: Vec<&str> = names.iter().map(|name| name.as_str()).collect();
    names.join(", ")
}

fn quoted(flags: &str) -> String {
    match flags {
        "" => "none".to_owned(),
        flags => format!("\"{flags}\"").to_string(),
    }
}
