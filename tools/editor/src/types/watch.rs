//! Finds out when the source files of a project change.

use alloc::collections::BTreeMap;
use bevy::platform::collections::HashSet;
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::project::Project;

/// The time and size of each source file and manifest.
pub type Snapshot = BTreeMap<PathBuf, (Option<SystemTime>, u64)>;

/// The packages whose files decide whether to build again.
pub struct Sources {
    packages: HashSet<PathBuf>,
    settings: Vec<PathBuf>,
    assets: PathBuf,
}

impl Sources {
    /// Watches the package of `project` and the files of its workspace that change a build.
    pub fn new(project: &Project) -> Self {
        let settings = [
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain",
            "rust-toolchain.toml",
            ".cargo/config.toml",
        ];
        Self {
            packages: [project.folder.clone()].into(),
            settings: settings
                .iter()
                .map(|file| project.workspace.join(file))
                .collect(),
            assets: project.assets(),
        }
    }

    /// Also watches the packages in `folders`.
    pub fn add_packages(&mut self, folders: Vec<PathBuf>) {
        self.packages.extend(folders);
    }

    /// Reads the time and size of every watched file.
    pub fn snapshot(&self) -> Snapshot {
        let mut files = Snapshot::new();
        for file in &self.settings {
            add_file(file.clone(), &mut files);
        }
        for package in &self.packages {
            self.add_folder(package, &mut files);
        }
        files
    }

    fn add_folder(&self, folder: &Path, files: &mut Snapshot) {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let skipped = name.starts_with('.')
                    || name == "target"
                    || path == self.assets
                    || path.join("Cargo.toml").exists();
                if !skipped {
                    self.add_folder(&path, files);
                }
            } else if name.ends_with(".rs") || name == "Cargo.toml" {
                add_file(path, files);
            }
        }
    }
}

fn add_file(path: PathBuf, files: &mut Snapshot) {
    if let Ok(metadata) = fs::metadata(&path) {
        files.insert(path, (metadata.modified().ok(), metadata.len()));
    }
}
