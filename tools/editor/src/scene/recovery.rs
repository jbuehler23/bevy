//! Copies of scenes with unsaved changes.

use bevy::{
    editor::{
        activate_document, is_document_unsaved,
        scene_document::{scene_bsn, BsnRoot, SceneHistory},
        DocumentRecovery, EditorDocument, EditorDocuments, RecoveryContent, RecoveryCopy,
        RecoveryFolder,
    },
    prelude::*,
};
use std::fs;

use super::{
    asset_file, create_material, dialogs::LostPath, disk::replace_scene, is_material, new_scene,
    open_file, open_material, SceneFile, NO_SCENE,
};
use crate::{project::Project, types::Problem};

pub const KIND: &str = "scene";

const FOLDER: &str = "recovery";

pub const SCENES: DocumentRecovery = DocumentRecovery {
    version,
    content,
    saved,
    restore,
};

pub fn choose_folder(project: Res<Project>, mut commands: Commands) {
    let folder = project.editor_files().join(FOLDER);
    commands.insert_resource(RecoveryFolder::of_project(&folder, &project.folder));
}

fn version(world: &World, scene: Entity) -> u64 {
    let ticks = world.entity(scene).get_change_ticks::<SceneHistory>();
    ticks.map_or(0, |ticks| ticks.changed.get().into())
}

fn content(world: &World, scene: Entity) -> RecoveryContent {
    let bsn = scene_bsn(world, scene);
    RecoveryContent {
        saved: world
            .get::<SceneFile>(scene)
            .map(|file| file.content.clone()),
        text: Box::new(move || {
            let bsn = bsn.ok_or_else(|| NO_SCENE.to_owned())?;
            BsnRoot(bsn).to_text().map_err(|error| error.to_string())
        }),
    }
}

fn saved(world: &World, path: &str) -> Option<Vec<u8>> {
    let (_, file) = asset_file(world, path).ok()?;
    fs::read(file).ok()
}

/// A new scene that nothing was done to yet, so that no other tab is needed.
fn untouched_scene(world: &World) -> Option<Entity> {
    let mut documents = world.resource::<EditorDocuments>().iter();
    documents.find(|scene| {
        world.get::<SceneHistory>(*scene).is_some()
            && world.get::<SceneFile>(*scene).is_none()
            && !is_document_unsaved(world, *scene)
    })
}

fn restore(world: &mut World, copy: &RecoveryCopy, text: &str) -> Result<Entity, String> {
    let describe = |problem: Problem| match problem.details.is_empty() {
        true => problem.message,
        false => format!("{}. {}", problem.message, problem.details),
    };
    let label = format!("Restore {}", copy.name);
    if is_material(&copy.location) {
        if saved(world, &copy.location).is_none() {
            create_material(world, &copy.location, text).map_err(describe)?;
        }
        let material = open_material(world, &copy.location).map_err(describe)?;
        replace_scene(world, material, &copy.location, text, label).map_err(describe)?;
        return Ok(material);
    }
    if saved(world, &copy.location).is_some()
        && let Ok(scene) = open_file(world, &copy.location)
    {
        replace_scene(world, scene, &copy.location, text, label).map_err(describe)?;
        return Ok(scene);
    }
    let untouched = untouched_scene(world);
    let scene = untouched
        .or_else(|| new_scene(world))
        .ok_or("A new scene cannot be opened")?;
    if let Err(problem) = replace_scene(world, scene, &copy.name, text, label) {
        if untouched.is_none() {
            world.despawn(scene);
        }
        return Err(describe(problem));
    }
    if !copy.location.is_empty()
        && let Some(mut document) = world.get_mut::<EditorDocument>(scene)
    {
        document.name.clone_from(&copy.name);
        let lost = LostPath(copy.location.clone());
        world.entity_mut(scene).insert(lost);
    }
    activate_document(world, scene);
    Ok(scene)
}
