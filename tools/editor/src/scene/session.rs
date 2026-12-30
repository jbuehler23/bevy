//! Remembers which scenes of each project are open and which were opened last.

use bevy::{
    editor::{activate_document, EditorDocuments, EditorMenuEntry, EditorMenus},
    prelude::*,
    settings::{ReflectSettingsGroup, SaveSettingsDeferred, SaveSettingsSync, SettingsGroup},
};
use std::path::Path;

use super::{open_file, show_problem, OpenScene, SceneFile, SceneFileProblems};
use crate::{project::Project, types::Problem};

const MOST_PROJECTS: usize = 20;
const MOST_RECENT: usize = 10;
const OPEN_RECENT: &str = "Open Recent";
/// The place of the submenu in the File menu, behind New Scene and Open Scene.
const RECENT_INDEX: usize = 2;

/// The scenes of the projects opened last, the latest project first.
#[derive(Resource, SettingsGroup, Reflect, Default, Clone, Debug, PartialEq)]
#[reflect(Resource, SettingsGroup, Default)]
#[settings_group(group = "scenes", file = "scenes")]
pub struct ProjectScenes {
    /// The scenes of each project.
    pub projects: Vec<ScenesOfProject>,
}

/// Paths of scene files in the asset folder of a project.
#[derive(Reflect, Default, Clone, Debug, PartialEq)]
#[reflect(Default)]
pub struct ScenesOfProject {
    /// The folder of the project, as text.
    pub folder: String,
    /// The scenes opened or saved last, the latest first.
    pub recent: Vec<String>,
    /// The open scenes, in the order of their tabs.
    pub open: Vec<String>,
    /// The scene in the active tab, or an empty text.
    pub active: String,
}

impl ProjectScenes {
    /// The scenes of the project in `folder`.
    pub fn of(&self, folder: &Path) -> Option<&ScenesOfProject> {
        let folder = folder.to_string_lossy();
        self.projects
            .iter()
            .find(|project| project.folder == folder)
    }

    fn change(&mut self, folder: &Path, change: impl FnOnce(&mut ScenesOfProject)) {
        let mut scenes = self.of(folder).cloned().unwrap_or_default();
        scenes.folder = folder.to_string_lossy().into_owned();
        change(&mut scenes);
        self.projects.retain(|other| other.folder != scenes.folder);
        self.projects.insert(0, scenes);
        self.projects.truncate(MOST_PROJECTS);
    }
}

/// Puts `path` first in the list of recent scenes.
pub fn add_recent(world: &mut World, path: &str) {
    let folder = world.resource::<Project>().folder.clone();
    world
        .resource_mut::<ProjectScenes>()
        .change(&folder, |scenes| {
            scenes.recent.retain(|known| known != path);
            scenes.recent.insert(0, path.to_owned());
            scenes.recent.truncate(MOST_RECENT);
        });
}

/// Opens the scenes that were open when the project was last closed. Those that cannot be opened are
/// left out and listed as problems. The Problems panel stays closed for files that do not exist.
pub fn restore_scenes(world: &mut World) {
    let folder = world.resource::<Project>().folder.clone();
    let Some(last) = world.resource::<ProjectScenes>().of(&folder).cloned() else {
        return;
    };
    let assets = world.resource::<Project>().assets();
    let mut active = None;
    let mut missing = Vec::new();
    let mut problems = Vec::new();
    for path in &last.open {
        if matches!(assets.join(path).try_exists(), Ok(false)) {
            missing.push(path);
            continue;
        }
        match open_file(world, path) {
            Ok(scene) if *path == last.active => active = Some(scene),
            Ok(_) => {}
            Err(problem) => problems.push((path, problem)),
        }
    }
    if let Some(active) = active {
        activate_document(world, active);
    }
    for (path, problem) in problems {
        show_problem(world, path, Some(problem));
    }
    for path in missing {
        warn!("{path} was open last time and does not exist any more");
        let problem = Problem::new(
            format!("{path} does not exist any more"),
            "It was open when the editor was closed.",
        );
        let mut problems = world.resource_mut::<SceneFileProblems>();
        problems.files.push((path.clone(), problem));
    }
    world
        .resource_mut::<ProjectScenes>()
        .change(&folder, |scenes| scenes.recent = last.recent);
}

pub fn remember_open_scenes(
    project: Res<Project>,
    documents: Res<EditorDocuments>,
    files: Query<&SceneFile>,
    changed: Query<(), Changed<SceneFile>>,
    mut scenes: ResMut<ProjectScenes>,
    mut commands: Commands,
) {
    if !documents.is_changed() && changed.is_empty() && !scenes.is_changed() {
        return;
    }
    let path = |scene| files.get(scene).ok().map(|file| file.path.clone());
    let open = documents.iter().filter_map(path).collect::<Vec<_>>();
    let active = documents.active().and_then(path).unwrap_or_default();
    let known = scenes.of(&project.folder);
    let is_known = match known {
        Some(known) => known.open == open && known.active == active,
        None => open.is_empty(),
    };
    if !is_known {
        scenes.change(&project.folder, |scenes| {
            scenes.open = open;
            scenes.active = active;
        });
    }
    if scenes.is_changed() {
        commands.queue(SaveSettingsDeferred::default());
    }
}

pub fn list_recent_scenes(
    project: Res<Project>,
    scenes: Res<ProjectScenes>,
    mut menus: ResMut<EditorMenus>,
) {
    if !scenes.is_changed() {
        return;
    }
    let assets = project.assets();
    let recent = scenes.of(&project.folder).map(|scenes| &scenes.recent);
    let entries = recent
        .into_iter()
        .flatten()
        .filter(|path| assets.join(path).is_file())
        .map(|path| {
            EditorMenuEntry::operation::<OpenScene>()
                .with_label(path.clone())
                .with_args(OpenScene::args(path.clone()))
        })
        .collect();
    menus
        .menu_mut(EditorMenus::FILE)
        .set_submenu(RECENT_INDEX, OPEN_RECENT, entries);
}

pub fn save_settings_on_exit(mut exits: MessageReader<AppExit>, mut commands: Commands) {
    if exits.read().count() > 0 {
        commands.queue(SaveSettingsSync::IfChanged);
    }
}
