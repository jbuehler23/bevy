//! What an editor tells about itself.

use alloc::collections::BTreeMap;
use std::{path::Path, process::Command};

use anyhow::Context;
use serde::Deserialize;

use super::sources::ExtensionCrate;

/// The number of the description this program reads.
const FORMAT: u32 = 2;

/// The answer of `bevy-editor --build-info`.
#[derive(Deserialize, Debug)]
pub(super) struct Editor {
    /// Where Bevy is from, as Cargo writes it: a folder or a repository.
    pub(super) bevy: String,
    /// The record that the editor compares with the one in a library.
    pub(super) build: serde_json::Value,
    /// The name of the Cargo profile.
    pub(super) profile: String,
    /// The platform that was given to Cargo with `--target`, or nothing.
    pub(super) platform: String,
    /// The variables that change how Cargo builds.
    pub(super) environment: BTreeMap<String, String>,
    /// The settings of profiles and incremental builds in the configuration files of Cargo. Cargo prefers the
    /// later ones.
    pub(super) configuration: Vec<String>,
    /// The list of crates that `cargo tree` writes.
    pub(super) crates: String,
    /// The crates of the editor that are not told apart by their version.
    pub(super) states: Vec<ExtensionCrate>,
    /// The `Cargo.toml` of the editor.
    pub(super) manifest: String,
    /// The `Cargo.lock` of the editor.
    pub(super) lock_file: String,
}

#[derive(Deserialize)]
struct Start {
    format: u32,
    error: Option<String>,
}

impl Editor {
    /// Asks the editor `program`.
    pub(super) fn ask(program: &Path) -> anyhow::Result<Self> {
        let output = Command::new(program)
            .arg("--build-info")
            .output()
            .with_context(|| {
                format!(
                    "cannot run the editor `{}`. Name one with `--editor <path>` or the variable BEVY_EDITOR",
                    program.display()
                )
            })?;
        anyhow::ensure!(
            output.status.success(),
            "`{} --build-info` failed with {}. An editor for extensions has that option",
            program.display(),
            output.status
        );
        Self::read(&output.stdout)
            .with_context(|| format!("cannot build for the editor `{}`", program.display()))
    }

    fn read(text: &[u8]) -> anyhow::Result<Self> {
        let start: Start =
            serde_json::from_slice(text).context("it does not describe its build")?;
        anyhow::ensure!(
            start.format == FORMAT,
            "it describes its build in the format {}, and this program knows {FORMAT}. Update the older \
            of the two",
            start.format
        );
        if let Some(error) = start.error {
            anyhow::bail!(error);
        }
        serde_json::from_slice(text).context("it does not describe its build")
    }

    /// Has the editor `program` open a package, without a window and without adding its plugin.
    pub(super) fn check(program: &Path, package: &Path) -> anyhow::Result<()> {
        let output = Command::new(program)
            .arg("--check-extension")
            .arg(package)
            .output();
        let output = output.with_context(|| format!("cannot run `{}`", program.display()))?;
        let reason = String::from_utf8_lossy(&output.stderr);
        anyhow::ensure!(
            output.status.success(),
            "the extension was built, but the editor cannot load it ({}):\n{}",
            output.status,
            reason.trim()
        );
        Ok(())
    }

    /// A text in the build record, such as `/rustc`.
    pub(super) fn record(&self, pointer: &str) -> anyhow::Result<&str> {
        let value = self
            .build
            .pointer(pointer)
            .and_then(serde_json::Value::as_str);
        value.with_context(|| format!("the build record of the editor has no {pointer}"))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::json;

    use super::*;

    pub(crate) fn editor(crates: &str) -> Editor {
        let info = json!({
            "format": 2,
            "bevy": "/bevy",
            "build": {
                "bevy_commit": "0a1b",
                "bevy_features": ["png", "std"],
                "rustc": "rustc 1.99.0 (0a1b 2026-01-01), LLVM version: 30.0.0",
                "profile": {
                    "opt_level": "3",
                    "debug_info": "true",
                    "debug_assertions": "off",
                    "panic": "unwind",
                },
            },
            "profile": "release",
            "platform": "",
            "environment": {
                "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "8",
                "CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_OPT_LEVEL": "2",
                "CARGO_PROFILE_RELEASE_LTO_OPT_LEVEL": "1",
            },
            "configuration": [
                "[profile.release]\ndebug = 1\nstrip = true\n[profile.release.package.'*']\nopt-level = 1",
                "build.incremental = true\nprofile.release.debug = \"line-tables-only\"\n",
            ],
            "crates": crates,
            "states": [],
            "manifest": "[package]\nname = \"editor\"\n[profile.release]\nlto = \"off\"\n",
            "lock_file": "version = 4\n",
        });
        Editor::read(info.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn an_editor_that_takes_no_extensions_gives_its_reason() {
        let error = Editor::read(br#"{"format": 2, "error": "It is static."}"#).unwrap_err();
        assert_eq!(error.to_string(), "It is static.");
    }

    #[test]
    fn other_answers_are_errors() {
        for answer in ["", "usage: bevy-editor", "{}", r#"{"format": 2}"#] {
            assert!(Editor::read(answer.as_bytes()).is_err());
        }
        let error = Editor::read(br#"{"format": 3, "new": 1}"#).unwrap_err();
        assert!(error.to_string().contains("format 3"), "{error}");
    }
}
