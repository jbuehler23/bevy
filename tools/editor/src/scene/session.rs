//! Remembers which scenes of each project are open, which were opened last and what is hidden and
//! locked in them.

use bevy::{
    editor::{
        activate_document,
        scene_document::{AssetDocument, SceneNode},
        EditorDocuments, EditorMenuEntry, EditorMenus, SceneMarks,
    },
    inspector::{InspectorHidden, InspectorLocked},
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
    /// The scenes with hidden or locked entities.
    pub marks: Vec<MarksOfScene>,
}

/// What is hidden and locked in a scene, see [`SceneMarks`].
#[derive(Reflect, Default, Clone, Debug, PartialEq)]
#[reflect(Default)]
pub struct MarksOfScene {
    /// The path of the scene file.
    pub scene: String,
    /// The paths of the hidden entities in the scene.
    pub hidden: Vec<String>,
    /// The paths of the locked entities in the scene.
    pub locked: Vec<String>,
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

/// Hides and locks what was hidden and locked in the scene when it was last open.
pub fn restore_marks(world: &mut World, scene: Entity, path: &str) {
    let folder = &world.resource::<Project>().folder;
    let known = world.resource::<ProjectScenes>().of(folder);
    let mut marks = known.into_iter().flat_map(|scenes| &scenes.marks);
    if let Some(marks) = marks.find(|marks| marks.scene == path) {
        let marks = SceneMarks {
            hidden: marks.hidden.clone(),
            locked: marks.locked.clone(),
        };
        marks.apply(world, scene);
    }
}

type MarkChanged = Or<(
    Changed<SceneFile>,
    Changed<SceneNode>,
    Changed<Children>,
    Added<InspectorHidden>,
    Added<InspectorLocked>,
)>;

pub fn remember_marks(
    world: &World,
    files: Query<(Entity, &SceneFile), Without<AssetDocument>>,
    changed: Query<(), (With<SceneNode>, MarkChanged)>,
    mut shown: RemovedComponents<InspectorHidden>,
    mut unlocked: RemovedComponents<InspectorLocked>,
    mut commands: Commands,
) {
    if changed.is_empty() && shown.read().count() + unlocked.read().count() == 0 {
        return;
    }
    let folder = &world.resource::<Project>().folder;
    let known = world.resource::<ProjectScenes>().of(folder);
    let mut all = known.map(|scenes| scenes.marks.clone()).unwrap_or_default();
    for (scene, file) in &files {
        let SceneMarks { hidden, locked } = SceneMarks::of(world, scene);
        let place = all.iter().position(|marks| marks.scene == file.path);
        let marks = MarksOfScene {
            scene: file.path.clone(),
            hidden,
            locked,
        };
        match (place, marks.hidden.is_empty() && marks.locked.is_empty()) {
            (Some(index), true) => drop(all.remove(index)),
            (Some(index), false) => all[index] = marks,
            (None, true) => {}
            (None, false) => all.push(marks),
        }
    }
    if known.map_or(!all.is_empty(), |known| known.marks != all) {
        let folder = folder.clone();
        commands.queue(move |world: &mut World| {
            let mut scenes = world.resource_mut::<ProjectScenes>();
            scenes.change(&folder, |scenes| scenes.marks = all);
        });
    }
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
    files: Query<&SceneFile, Without<AssetDocument>>,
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
