//! What a project is played with.

use bevy::{
    prelude::*,
    settings::{ReflectSettingsGroup, SettingsGroup},
};
use std::path::Path;

const MOST_PROJECTS: usize = 20;

/// What the game starts with.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[reflect(Default, Clone, PartialEq)]
pub enum PlayStart {
    /// The scene in the active tab.
    #[default]
    OpenScene,
    /// The scene chosen as [`PlayOfProject::scene`].
    StartScene,
    /// Whatever the game starts with by itself.
    Game,
}

/// How the projects opened last are played, the latest change first.
#[derive(Resource, SettingsGroup, Reflect, Default, Clone, Debug, PartialEq)]
#[reflect(Resource, SettingsGroup, Default)]
#[settings_group(group = "play", file = "play")]
pub struct PlaySettings {
    /// The choices for each project.
    pub projects: Vec<PlayOfProject>,
}

/// How a project is played.
#[derive(Reflect, Default, Clone, Debug, PartialEq)]
#[reflect(Default)]
pub struct PlayOfProject {
    /// The folder of the project, as text.
    pub folder: String,
    /// What the game starts with.
    pub start: PlayStart,
    /// The path of the start scene in the asset folder, or an empty text.
    pub scene: String,
}

impl PlaySettings {
    /// The choices for the project in `folder`.
    pub fn of(&self, folder: &Path) -> PlayOfProject {
        let folder = folder.to_string_lossy();
        let known = self
            .projects
            .iter()
            .find(|project| project.folder == folder);
        known.cloned().unwrap_or_else(|| PlayOfProject {
            folder: folder.into_owned(),
            ..default()
        })
    }

    /// Changes the choices for the project in `folder`.
    pub fn change(&mut self, folder: &Path, change: impl FnOnce(&mut PlayOfProject)) {
        let mut project = self.of(folder);
        change(&mut project);
        self.projects.retain(|other| other.folder != project.folder);
        self.projects.insert(0, project);
        self.projects.truncate(MOST_PROJECTS);
    }
}
