//! Finds a project's manifest, its program, its asset folder and the Bevy version it uses.

use alloc::fmt;
use bevy::prelude::Resource;
use serde::Deserialize;
use std::{
    env, error, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

/// The project the editor has open.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct Project {
    /// The name of the package.
    pub name: String,
    /// The folder that holds the package's `Cargo.toml`.
    pub folder: PathBuf,
    /// The folder that holds the `Cargo.lock`.
    pub workspace: PathBuf,
    /// The folder cargo builds into.
    pub target: PathBuf,
    /// The names of the crates in the project's workspace.
    pub crates: Vec<String>,
    /// The program to build, or `None` for a project that is only a library.
    pub program: Option<String>,
    /// The name the manifest gives to its dependency on Bevy, or `None` without one.
    pub bevy_dependency: Option<String>,
    /// The folder of a Bevy the manifest takes from disk.
    pub bevy_folder: Option<PathBuf>,
}

impl Project {
    /// Opens the project in `folder`, or the one `folder` is part of, without running anything in it. The
    /// toolchain and the configuration of Cargo that it names are not used, since both can name programs.
    pub fn open(folder: &Path) -> Result<Self, ProjectError> {
        let folder = real_folder(folder)?;
        let manifest = manifest_around(&folder).ok_or_else(|| {
            ProjectError::Cargo(format!(
                "there is no Cargo.toml in {} or in a folder around it",
                folder.display()
            ))
        })?;
        let mut cargo = cargo(&neutral_folder(&folder));
        cargo.args(["metadata", "--manifest-path"]).arg(manifest);
        let project = Self::describe(&folder, cargo);
        project.map_err(|error| match error {
            ProjectError::Cargo(message) if names_toolchain(&folder) => {
                ProjectError::Cargo(format!(
                    "{message}\nThe toolchain that the project names is only used for a project that you \
                    trust. `bevy-editor --trust-project` with its folder says that you do."
                ))
            }
            error => error,
        })
    }

    /// Opens a project whose code may run, with the toolchain and the configuration that it names.
    pub fn open_trusted(folder: &Path) -> Result<Self, ProjectError> {
        let folder = real_folder(folder)?;
        let mut cargo = cargo(&folder);
        cargo.arg("metadata");
        Self::describe(&folder, cargo)
    }

    /// The folder of the package around `folder`.
    pub fn package_folder(folder: &Path) -> Option<PathBuf> {
        let manifest = manifest_around(&real_folder(folder).ok()?)?;
        manifest.parent().map(Path::to_owned)
    }

    fn describe(folder: &Path, mut cargo: Command) -> Result<Self, ProjectError> {
        let output = cargo
            .args(["--no-deps", "--offline", "--format-version", "1"])
            .output()
            .map_err(ProjectError::NoCargo)?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(ProjectError::Cargo(message));
        }
        let metadata = serde_json::from_slice(&output.stdout)
            .map_err(|error| ProjectError::Cargo(error.to_string()))?;
        Self::from_metadata(folder, metadata)
    }

    fn from_metadata(folder: &Path, metadata: Metadata) -> Result<Self, ProjectError> {
        let package = choose_package(folder, &metadata.packages)?;
        let programs: Vec<&str> = package
            .targets
            .iter()
            .filter(|target| target.kind.iter().any(|kind| kind == "bin"))
            .map(|target| target.name.as_str())
            .collect();
        let program = package
            .default_run
            .as_deref()
            .or_else(|| programs.iter().copied().find(|name| *name == package.name))
            .or_else(|| programs.first().copied())
            .map(str::to_owned);
        let bevy = ["bevy", "bevy_internal"].iter().find_map(|name| {
            package
                .dependencies
                .iter()
                .find(|dependency| dependency.name == *name && dependency.kind.is_none())
        });
        let mut crates: Vec<String> = metadata
            .packages
            .iter()
            .flat_map(|package| &package.targets)
            .filter(|target| !target.kind.iter().any(|kind| kind == "custom-build"))
            .map(|target| target.name.replace('-', "_"))
            .collect();
        crates.sort();
        crates.dedup();
        Ok(Self {
            name: package.name.clone(),
            folder: package.folder().to_owned(),
            workspace: metadata.workspace_root,
            target: metadata.target_directory,
            crates,
            program,
            bevy_dependency: bevy
                .map(|bevy| bevy.rename.clone().unwrap_or_else(|| bevy.name.clone())),
            bevy_folder: bevy.and_then(|bevy| bevy.path.clone()),
        })
    }

    /// The folder that holds the project's assets.
    pub fn assets(&self) -> PathBuf {
        self.folder.join("assets")
    }

    /// The project's `Cargo.lock`.
    pub fn lock_file(&self) -> PathBuf {
        self.workspace.join("Cargo.lock")
    }

    /// The folder in the target folder where the editor keeps its files.
    pub fn editor_files(&self) -> PathBuf {
        self.target.join("bevy-editor")
    }

    /// Reads the Bevy version the project uses from its lock file. `None` when there is no lock
    /// file yet or it holds no Bevy. With `asks_git`, git tells the commit of a Bevy on disk.
    pub fn bevy_version(&self, asks_git: bool) -> Option<BevyVersion> {
        let lock = fs::read_to_string(self.lock_file()).ok()?;
        let mut version = BevyVersion::from_lock(&lock, &self.name)?;
        if asks_git
            && version.commit.is_none()
            && let Some(folder) = &self.bevy_folder
        {
            version.commit = checked_out_commit(folder);
        }
        Some(version)
    }
}

fn real_folder(folder: &Path) -> Result<PathBuf, ProjectError> {
    let folder =
        fs::canonicalize(folder).map_err(|error| ProjectError::Folder(folder.to_owned(), error))?;
    if !folder.is_dir() {
        let error = io::ErrorKind::NotADirectory.into();
        return Err(ProjectError::Folder(folder, error));
    }
    Ok(folder)
}

fn manifest_around(folder: &Path) -> Option<PathBuf> {
    let mut manifests = folder.ancestors().map(|folder| folder.join("Cargo.toml"));
    manifests.find(|manifest| manifest.is_file())
}

fn names_toolchain(folder: &Path) -> bool {
    let mut files = folder
        .ancestors()
        .flat_map(|folder| ["rust-toolchain.toml", "rust-toolchain"].map(|name| folder.join(name)));
    files.any(|file| file.is_file())
}

/// A folder that `project` is not in or around, so that Cargo finds no files of the project there: the
/// home folder, or the root of the disk.
fn neutral_folder(project: &Path) -> PathBuf {
    let home = env::home_dir().and_then(|home| fs::canonicalize(home).ok());
    let home = home.filter(|home| home.is_dir() && !home.starts_with(project));
    let root = project.ancestors().last().unwrap_or(project);
    home.unwrap_or_else(|| root.to_owned())
}

fn choose_package<'a>(folder: &Path, packages: &'a [Package]) -> Result<&'a Package, ProjectError> {
    let around = packages
        .iter()
        .filter(|package| {
            fs::canonicalize(package.folder()).is_ok_and(|package| folder.starts_with(package))
        })
        .max_by_key(|package| package.folder().components().count());
    if let Some(package) = around {
        return Ok(package);
    }
    let with_program: Vec<&Package> = packages
        .iter()
        .filter(|package| {
            let mut kinds = package.targets.iter().flat_map(|target| &target.kind);
            kinds.any(|kind| kind == "bin")
        })
        .collect();
    match (packages, with_program.as_slice()) {
        ([package], _) => Ok(package),
        (_, [package]) => Ok(package),
        (_, choices) => {
            let choices = if choices.is_empty() {
                packages.iter().collect()
            } else {
                choices.to_vec()
            };
            Err(ProjectError::SeveralPackages(
                choices
                    .into_iter()
                    .map(|package| (package.name.clone(), package.folder().to_owned()))
                    .collect(),
            ))
        }
    }
}

fn checked_out_commit(folder: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    let commit = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !commit.is_empty()).then_some(commit)
}

/// A `cargo` command that runs in `folder` with the toolchain chosen there.
pub fn cargo(folder: &Path) -> Command {
    let mut command = Command::new("cargo");
    command.current_dir(folder);
    forget_own_build(&mut command);
    command
}

/// Removes the variables `cargo run` sets for the editor itself.
pub fn forget_own_build(command: &mut Command) {
    if env::var_os("CARGO_MANIFEST_DIR").is_none() {
        return;
    }
    for (name, _) in env::vars_os() {
        let text = name.to_string_lossy();
        if text == "CARGO"
            || text == "RUSTUP_TOOLCHAIN"
            || text.starts_with("CARGO_PKG_")
            || text.starts_with("CARGO_BIN_")
            || text.starts_with("CARGO_MANIFEST_")
        {
            command.env_remove(name);
        }
    }
}

/// A version of Bevy, with its commit when it was taken from a git repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BevyVersion {
    /// The version in Bevy's manifest.
    pub version: String,
    /// The full commit hash.
    pub commit: Option<String>,
}

impl BevyVersion {
    /// The version the editor was built from.
    pub fn of_editor() -> Self {
        Self {
            version: env!("EDITOR_BEVY_VERSION").to_owned(),
            commit: option_env!("EDITOR_BEVY_COMMIT").map(str::to_owned),
        }
    }

    /// Whether both have the same version, and the same commit when both commits are known.
    pub fn matches(&self, other: &Self) -> bool {
        self.version == other.version
            && match (&self.commit, &other.commit) {
                (Some(own), Some(other)) => own == other,
                _ => true,
            }
    }

    fn from_lock(lock: &str, package: &str) -> Option<Self> {
        let lock: Lock = toml::from_str(lock).ok()?;
        let project = lock
            .package
            .iter()
            .find(|locked| locked.name == package && locked.source.is_none());
        let wanted = project.and_then(|project| {
            project.dependencies.iter().find(|dependency| {
                matches!(dependency.split(' ').next(), Some("bevy" | "bevy_internal"))
            })
        });
        let bevy = match wanted {
            Some(wanted) => {
                let mut parts = wanted.splitn(3, ' ');
                let name = parts.next()?;
                let version = parts.next();
                let source = parts.next().map(|source| source.trim_matches(['(', ')']));
                lock.package.iter().find(|locked| {
                    locked.name == name
                        && version.is_none_or(|version| locked.version == version)
                        && source.is_none_or(|source| {
                            locked
                                .source
                                .as_deref()
                                .is_some_and(|locked| locked.split('#').next() == Some(source))
                        })
                })?
            }
            None => ["bevy", "bevy_internal", "bevy_ecs"]
                .iter()
                .find_map(|name| lock.package.iter().find(|locked| locked.name == *name))?,
        };
        Some(Self {
            version: bevy.version.clone(),
            commit: bevy
                .source
                .as_deref()
                .filter(|source| source.starts_with("git+"))
                .and_then(|source| source.rsplit_once('#'))
                .map(|(_, commit)| commit.to_owned()),
        })
    }
}

impl fmt::Display for BevyVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.version)?;
        if let Some(commit) = &self.commit {
            write!(f, " ({})", commit.get(..9).unwrap_or(commit))?;
        }
        Ok(())
    }
}

/// Why a folder cannot be opened as a project.
#[derive(Debug)]
pub enum ProjectError {
    /// The folder cannot be read.
    Folder(PathBuf, io::Error),
    /// Cargo cannot be started.
    NoCargo(io::Error),
    /// Cargo found no manifest, or cannot read it.
    Cargo(String),
    /// The workspace holds several packages, listed with their folders.
    SeveralPackages(Vec<(String, PathBuf)>),
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Folder(folder, error) => {
                write!(f, "Cannot open {}: {error}", folder.display())
            }
            Self::NoCargo(error) => write!(f, "Cannot start cargo: {error}"),
            Self::Cargo(message) => write!(f, "Cargo cannot read the project: {message}"),
            Self::SeveralPackages(packages) => {
                write!(
                    f,
                    "This workspace holds several packages. Open the folder of one of them:"
                )?;
                for (name, folder) in packages {
                    write!(f, "\n  {name}: {}", folder.display())?;
                }
                Ok(())
            }
        }
    }
}

impl error::Error for ProjectError {}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_root: PathBuf,
    target_directory: PathBuf,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    default_run: Option<String>,
    targets: Vec<Target>,
    dependencies: Vec<Dependency>,
}

impl Package {
    fn folder(&self) -> &Path {
        self.manifest_path.parent().unwrap_or(Path::new(""))
    }
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    rename: Option<String>,
    kind: Option<String>,
    path: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Lock {
    #[serde(default)]
    package: Vec<LockedPackage>,
}

#[derive(Deserialize)]
struct LockedPackage {
    name: String,
    version: String,
    source: Option<String>,
    #[serde(default)]
    dependencies: Vec<String>,
}
