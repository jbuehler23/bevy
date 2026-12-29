//! What the editor remembers between runs.

use bevy::{
    prelude::*,
    settings::{ReflectSettingsGroup, SettingsGroup},
};
use std::path::{Path, PathBuf};

const LONGEST_LIST: usize = 10;

/// The folders of the projects opened last, the latest first.
#[derive(Resource, SettingsGroup, Reflect, Default, Clone, Debug, PartialEq)]
#[reflect(Resource, SettingsGroup, Default)]
#[settings_group(group = "projects", file = "projects")]
pub struct RecentProjects {
    /// The folders, as text.
    pub folders: Vec<String>,
}

impl RecentProjects {
    /// Puts `folder` first.
    pub fn add(&mut self, folder: &Path) {
        let folder = folder.to_string_lossy().into_owned();
        self.folders.retain(|known| *known != folder);
        self.folders.insert(0, folder);
        self.folders.truncate(LONGEST_LIST);
    }

    /// The folders that still exist, except `open`.
    pub fn others(&self, open: Option<&Path>) -> Vec<PathBuf> {
        self.folders
            .iter()
            .map(PathBuf::from)
            .filter(|folder| Some(folder.as_path()) != open && folder.is_dir())
            .collect()
    }
}
