//! Puts what the game starts with into a folder of its own.

use alloc::sync::Arc;
use bevy::{
    asset::AssetPath,
    editor::{
        scene_document::{included_scenes, spawn_scene_text, AssetDocument},
        write_handle_drag, EditorDocuments,
    },
    platform::collections::HashSet,
    prelude::*,
};
use bevy_remote::schemas::index::SchemaRegistry;
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use super::{
    live::origin::PlayedScenes,
    settings::{PlaySettings, PlayStart},
};
use crate::{
    project::Project,
    scene::{active_scene, asset_file, edited_scenes, EditedScene, SceneFile},
    types::{Built, Problem},
};

const FOLDER: &str = "play-";
const SCENES: &str = "scenes";
const LOCK: &str = "lock";
const ADDRESS: &str = "address";
/// Folders older than this were left behind by an editor that crashed.
const OLD: Duration = Duration::from_hours(24);

/// What the game starts with.
pub struct Launch {
    /// The asset path of the scene, or `None` if the game starts by itself.
    pub scene: Option<String>,
    /// Whether [`LaunchFolder::scenes`] holds scenes.
    pub has_scenes: bool,
    /// What the user should know about it.
    pub notes: Vec<String>,
    pub folder: LaunchFolder,
    /// The open scenes as the game reads them.
    pub played: PlayedScenes,
    /// The program that runs, once it is started.
    pub program: Option<Built>,
    /// The types of the program that runs, once they are known.
    pub types: Option<Arc<SchemaRegistry>>,
}

impl Launch {
    /// Copies the open scenes that are not in the project's files as they are in the editor.
    pub fn new(world: &mut World) -> Result<Self, Problem> {
        write_handle_drag(world);
        let project = world.resource::<Project>().clone();
        let settings = world.resource::<PlaySettings>().of(&project.folder);
        let active = active_scene(world);
        let edited = edited_scenes(world);
        let mut notes = Vec::new();
        let scene = match (settings.start, active) {
            (PlayStart::OpenScene, Some(scene)) => Some(match world.get::<SceneFile>(scene) {
                Some(file) => file.path.clone(),
                None => free_name(&project.assets(), &edited),
            }),
            (PlayStart::OpenScene, None) => {
                notes.push("No scene is open, so the game starts by itself".to_owned());
                None
            }
            (PlayStart::StartScene, _) => {
                let (path, file) = asset_file(world, &settings.scene)?;
                let is_open = edited
                    .iter()
                    .any(|scene| scene.path.as_ref() == Some(&path));
                if !is_open && !file.is_file() {
                    let message = format!("The start scene {path} is missing");
                    return Err(Problem::new(message, "Choose another one next to Play"));
                }
                Some(path)
            }
            (PlayStart::Game, _) => None,
        };
        if let Some(path) = &scene {
            check_path(path)?;
        }
        let used = match edited.iter().all(|scene| scene.text.is_ok()) {
            true => HashSet::default(),
            false => used_scenes(world, scene.as_deref(), &edited),
        };
        let failed = |error: io::Error| {
            Problem::new("The scenes to play cannot be copied", error.to_string())
        };
        let folder = LaunchFolder::new(&project).map_err(failed)?;
        let mut has_scenes = false;
        let mut played = PlayedScenes::default();
        let is_edited = |scene| edited.iter().any(|edited| edited.scene == scene);
        for scene in world.resource::<EditorDocuments>().iter() {
            if !is_edited(scene)
                && world.get::<AssetDocument>(scene).is_none()
                && let Some(file) = world.get::<SceneFile>(scene)
            {
                played.add(world, scene, &file.path, file.content());
            }
        }
        for edited in edited {
            let path = match edited.path {
                Some(path) => path,
                None if settings.start == PlayStart::OpenScene && Some(edited.scene) == active => {
                    scene.clone().unwrap_or_default()
                }
                None => continue,
            };
            let text = match edited.text {
                Ok(text) => text,
                Err(problem) if used.contains(&path) => return Err(problem),
                Err(problem) => {
                    notes.push(format!(
                        "{}, so the game reads {path} as it was saved: {}",
                        problem.message, problem.details
                    ));
                    continue;
                }
            };
            if world.get::<AssetDocument>(edited.scene).is_none() {
                played.add(world, edited.scene, &path, text.as_bytes());
            }
            let file = folder.scenes().join(path);
            fs::create_dir_all(file.parent().unwrap_or(Path::new(""))).map_err(failed)?;
            fs::write(file, text).map_err(failed)?;
            has_scenes = true;
        }
        Ok(Self {
            scene,
            has_scenes,
            notes,
            folder,
            played,
            program: None,
            types: None,
        })
    }
}

/// The game loads the scene by its path, in which some letters have a meaning.
fn check_path(path: &str) -> Result<(), Problem> {
    let is_plain =
        AssetPath::try_parse(path).is_ok_and(|parsed| parsed.path().to_str() == Some(path));
    if is_plain {
        return Ok(());
    }
    let details = "Its path cannot be loaded as an asset. Save it with a name without # and ://";
    Err(Problem::new(format!("{path} cannot be played"), details))
}

/// The paths of `scene` and of all the scenes it includes, as they are in the editor.
fn used_scenes(world: &World, scene: Option<&str>, edited: &[EditedScene]) -> HashSet<String> {
    let assets = world.resource::<Project>().assets();
    let mut used = HashSet::default();
    let mut waiting = scene.map(str::to_owned).into_iter().collect::<Vec<_>>();
    while let Some(path) = waiting.pop() {
        if used.contains(&path) {
            continue;
        }
        let open = edited.iter().find(|open| match &open.path {
            Some(open) => *open == path,
            None => Some(&*path) == scene && active_scene(world) == Some(open.scene),
        });
        let included = match open {
            Some(open) => included_scenes(world, open.scene),
            None => {
                let mut read = World::new();
                let text = fs::read_to_string(assets.join(&path)).unwrap_or_default();
                let root = spawn_scene_text(&mut read, &text);
                root.map_or_else(|_| Vec::new(), |root| included_scenes(&read, root))
            }
        };
        let included = included.iter().filter_map(|path| {
            let path = AssetPath::try_parse(path).ok()?;
            Some(path.path().to_str()?.to_owned())
        });
        waiting.extend(included);
        used.insert(path);
    }
    used
}

/// A path for a scene without a file that hides no file of the project.
fn free_name(assets: &Path, edited: &[EditedScene]) -> String {
    let mut name = "Untitled.bsn".to_owned();
    let mut number = 2;
    let is_open = |name: &String| edited.iter().any(|scene| scene.path.as_ref() == Some(name));
    while assets.join(&name).exists() || is_open(&name) {
        name = format!("Untitled {number}.bsn");
        number += 1;
    }
    name
}

/// A folder outside of the project's assets that is removed when it is dropped.
pub struct LaunchFolder {
    folder: PathBuf,
    /// Is locked while the folder is in use.
    lock: Option<File>,
}

impl LaunchFolder {
    fn new(project: &Project) -> io::Result<Self> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{FOLDER}{}-{number}", process::id());
        let folder = project.editor_files().join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join(SCENES))?;
        let lock = File::create(folder.join(LOCK))?;
        let _ = lock.try_lock();
        Ok(Self {
            folder,
            lock: Some(lock),
        })
    }

    /// The folder with the scenes, at their asset paths.
    pub fn scenes(&self) -> PathBuf {
        self.folder.join(SCENES)
    }

    /// The file that the game writes its address to.
    pub fn address_file(&self) -> PathBuf {
        self.folder.join(ADDRESS)
    }
}

impl Drop for LaunchFolder {
    fn drop(&mut self) {
        self.lock = None;
        remove_folder(&self.folder);
    }
}

/// Removes a folder of [`LaunchFolder`] with what the editor wrote into it.
fn remove_folder(folder: &Path) {
    let _ = fs::remove_dir_all(folder.join(SCENES));
    let _ = fs::remove_file(folder.join(LOCK));
    let _ = fs::remove_file(folder.join(ADDRESS));
    let _ = fs::remove_dir(folder);
}

/// Removes the folders of editors that crashed.
pub fn remove_old_folders(project: Res<Project>) {
    let folders = fs::read_dir(project.editor_files());
    for folder in folders.into_iter().flatten().flatten() {
        if !folder.file_name().to_string_lossy().starts_with(FOLDER) {
            continue;
        }
        let folder = folder.path();
        let changed = fs::metadata(&folder).and_then(|folder| folder.modified());
        let age = changed.ok().and_then(|changed| changed.elapsed().ok());
        let is_in_use = File::open(folder.join(LOCK)).is_ok_and(|lock| lock.try_lock().is_err());
        if age.is_some_and(|age| age > OLD) && !is_in_use {
            remove_folder(&folder);
        }
    }
}
