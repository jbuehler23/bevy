//! Puts what the game starts with into a folder of its own.

use bevy::prelude::*;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use super::settings::{PlaySettings, PlayStart};
use crate::{
    project::Project,
    scene::{active_scene, asset_file, edited_scenes, EditedScene, SceneFile},
    types::Problem,
};

const FOLDER: &str = "play-";
/// Folders older than this were left behind by an editor that crashed.
const OLD: Duration = Duration::from_hours(24);

/// What the game starts with.
pub struct Launch {
    /// The asset path of the scene, or `None` if the game starts by itself.
    pub scene: Option<String>,
    /// Whether [`LaunchFolder::scenes`] holds scenes.
    pub has_scenes: bool,
    /// What the user should know about it.
    pub note: Option<&'static str>,
    pub folder: LaunchFolder,
}

impl Launch {
    /// Copies the open scenes that are not in the project's files as they are in the editor.
    pub fn new(world: &mut World) -> Result<Self, Problem> {
        let project = world.resource::<Project>().clone();
        let settings = world.resource::<PlaySettings>().of(&project.folder);
        let active = active_scene(world);
        let edited = edited_scenes(world)?;
        let mut note = None;
        let scene = match (settings.start, active) {
            (PlayStart::OpenScene, Some(scene)) => Some(match world.get::<SceneFile>(scene) {
                Some(file) => file.path.clone(),
                None => free_name(&project.assets(), &edited),
            }),
            (PlayStart::OpenScene, None) => {
                note = Some("No scene is open, so the game starts by itself");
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
        let failed = |error: io::Error| {
            Problem::new("The scenes to play cannot be copied", error.to_string())
        };
        let folder = LaunchFolder::new(&project).map_err(failed)?;
        let mut has_scenes = false;
        for edited in edited {
            let path = match edited.path {
                Some(path) => path,
                None if settings.start == PlayStart::OpenScene && Some(edited.scene) == active => {
                    scene.clone().unwrap_or_default()
                }
                None => continue,
            };
            let file = folder.scenes().join(path);
            fs::create_dir_all(file.parent().unwrap_or(Path::new(""))).map_err(failed)?;
            fs::write(file, edited.text).map_err(failed)?;
            has_scenes = true;
        }
        Ok(Self {
            scene,
            has_scenes,
            note,
            folder,
        })
    }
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
pub struct LaunchFolder(PathBuf);

impl LaunchFolder {
    fn new(project: &Project) -> io::Result<Self> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{FOLDER}{}-{number}", process::id());
        let folder = Self(project.editor_files().join(name));
        let _ = fs::remove_dir_all(&folder.0);
        fs::create_dir_all(folder.scenes())?;
        Ok(folder)
    }

    /// The folder with the scenes, at their asset paths.
    pub fn scenes(&self) -> PathBuf {
        self.0.join("scenes")
    }

    /// Copies `program`, so that a later build can replace it while it runs.
    pub fn keep(&self, program: &Path) -> io::Result<PathBuf> {
        let kept = self.0.join(program.file_name().unwrap_or_default());
        if cfg!(windows) || fs::hard_link(program, &kept).is_err() {
            fs::copy(program, &kept)?;
        }
        Ok(kept)
    }
}

impl Drop for LaunchFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Removes the folders of editors that crashed.
pub fn remove_old_folders(project: Res<Project>) {
    let folders = fs::read_dir(project.editor_files());
    for folder in folders.into_iter().flatten().flatten() {
        let changed = folder.metadata().and_then(|folder| folder.modified());
        let age = changed.ok().and_then(|changed| changed.elapsed().ok());
        if folder.file_name().to_string_lossy().starts_with(FOLDER)
            && age.is_some_and(|age| age > OLD)
        {
            let _ = fs::remove_dir_all(folder.path());
        }
    }
}
