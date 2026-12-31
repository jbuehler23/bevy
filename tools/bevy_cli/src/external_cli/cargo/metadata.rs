//! The parts of `cargo metadata` that are used here.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Deserialize;

use crate::external_cli::CommandExt;

#[derive(Deserialize, Debug)]
pub(crate) struct Metadata {
    pub(crate) packages: Vec<Package>,
    pub(crate) workspace_root: PathBuf,
    pub(crate) target_directory: PathBuf,
}

#[derive(Deserialize, Debug)]
pub(crate) struct Package {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) edition: String,
    pub(crate) authors: Vec<String>,
    pub(crate) description: Option<String>,
    pub(crate) homepage: Option<String>,
    pub(crate) documentation: Option<String>,
    pub(crate) repository: Option<String>,
    pub(crate) license: Option<String>,
    pub(crate) license_file: Option<PathBuf>,
    #[serde(default)]
    pub(crate) keywords: Vec<String>,
    #[serde(default)]
    pub(crate) categories: Vec<String>,
    pub(crate) rust_version: Option<String>,
    pub(crate) readme: Option<PathBuf>,
    pub(crate) links: Option<String>,
    /// The table for other tools.
    #[serde(default)]
    pub(crate) metadata: serde_json::Value,
    /// Where it is from, such as `git+https://example.com/repository?branch=main#0a1b`. A folder has none.
    pub(crate) source: Option<String>,
    pub(crate) manifest_path: PathBuf,
    pub(crate) targets: Vec<Target>,
    pub(crate) dependencies: Vec<Dependency>,
    pub(crate) features: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize, Debug)]
pub(crate) struct Target {
    pub(crate) name: String,
    pub(crate) kind: Vec<String>,
    pub(crate) src_path: PathBuf,
}

#[derive(Deserialize, Debug, Clone)]
pub(crate) struct Dependency {
    pub(crate) name: String,
    pub(crate) rename: Option<String>,
    pub(crate) req: String,
    /// Where it is from, such as `git+https://example.com/repository?branch=main`. A folder has none.
    pub(crate) source: Option<String>,
    pub(crate) path: Option<PathBuf>,
    /// The index of a registry other than crates.io.
    pub(crate) registry: Option<String>,
    /// `dev`, `build` or nothing.
    pub(crate) kind: Option<String>,
    /// The platforms it is for.
    pub(crate) target: Option<String>,
    pub(crate) optional: bool,
    pub(crate) uses_default_features: bool,
    pub(crate) features: Vec<String>,
}

/// Runs `command` as `cargo metadata` without the packages outside of the workspace.
pub(crate) fn metadata(command: &mut CommandExt) -> anyhow::Result<Metadata> {
    let output = command
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()?;
    serde_json::from_slice(&output).context("cannot read the answer of `cargo metadata`")
}

/// Runs `command` as `cargo metadata` with all packages that `manifest` needs on `platform`.
pub(crate) fn all_packages(
    command: &mut CommandExt,
    manifest: &Path,
    platform: &str,
) -> anyhow::Result<Metadata> {
    command.args(["metadata", "--format-version", "1"]);
    command.args(["--filter-platform", platform, "--manifest-path"]);
    let output = command.arg(manifest).output()?;
    serde_json::from_slice(&output).context("cannot read the answer of `cargo metadata`")
}
