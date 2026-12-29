use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};
use std::{fs, path::PathBuf};

use bevy_asset::{io::AssetSourceId, AssetPath};
use bevy_bsn::types::{BsnEntry, BsnScene};
use bevy_ecs::prelude::*;
use bevy_platform::collections::HashSet;
use bevy_scene_document::{spawn_scene_text, SceneDocument, SceneNode};

use super::{listing::name_of, ProjectFiles};
use crate::EditorDocument;

/// Why the entity in `text` cannot be added to `scene`: a scene it includes does not fit its path, or
/// leads back to `scene`.
pub(super) fn include_problem(world: &World, text: &str, scene: Option<Entity>) -> Option<String> {
    let included = match includes_of_text(text) {
        Ok(included) => included,
        Err(error) => return Some(error),
    };
    if included.is_empty() {
        return None;
    }
    let own = scene
        .and_then(|scene| world.get::<EditorDocument>(scene))
        .map(|document| document.location.as_str())
        .filter(|location| !location.is_empty());
    let own_file = own.and_then(|own| file_of(world, own));

    let mut seen = HashSet::<PathBuf>::default();
    let mut waiting = included
        .iter()
        .map(|path| (path.clone(), path.clone()))
        .collect::<Vec<_>>();
    let direct = waiting.len();
    let mut checked = 0;
    while checked < waiting.len() {
        let (path, start) = waiting[checked].clone();
        let is_direct = checked < direct;
        checked += 1;
        let Some(path) = path_in_folder(&path) else {
            if is_direct {
                return Some(format!("The name of {} has a # in it", name_of(&path)));
            }
            continue;
        };
        let Some(file) = file_of(world, &path) else {
            if is_direct {
                return Some(format!("{path} cannot be read"));
            }
            continue;
        };
        if own_file.as_ref() == Some(&file) {
            let name = name_of(&start);
            return Some(match is_direct {
                true => "A scene cannot be placed into itself".to_owned(),
                false => format!("{name} includes the scene it would be placed in"),
            });
        }
        if !seen.insert(file.clone()) {
            continue;
        }
        match fs::read_to_string(&file)
            .map_err(|error| error.to_string())
            .and_then(|text| includes_of_text(&text))
        {
            Ok(found) => waiting.extend(found.into_iter().map(|path| (path, start.clone()))),
            Err(error) if is_direct => return Some(format!("{path} is not a scene: {error}")),
            Err(_) => {}
        }
        let open = open_scene_of(world, &file);
        let found = open
            .into_iter()
            .flat_map(|open| includes_below(world, open));
        waiting.extend(found.map(|path| (path, start.clone())));
    }
    None
}

fn path_in_folder(path: &str) -> Option<String> {
    let path = AssetPath::try_parse(path).ok()?;
    let is_plain = path.label().is_none() && *path.source() == AssetSourceId::Default;
    is_plain.then(|| path.path().to_string_lossy().into_owned())
}

fn file_of(world: &World, path: &str) -> Option<PathBuf> {
    let folder = world.get_resource::<ProjectFiles>()?.folder();
    fs::canonicalize(folder.join(path)).ok()
}

/// The scene in a tab that was read from `file`. It can have changes that are not in the file yet.
fn open_scene_of(world: &World, file: &PathBuf) -> Option<Entity> {
    let documents = world.get_resource::<crate::EditorDocuments>()?;
    documents.iter().find(|document| {
        let open = world.get::<EditorDocument>(*document);
        world.get::<SceneDocument>(*document).is_some()
            && open
                .filter(|open| !open.location.is_empty())
                .and_then(|open| file_of(world, &open.location))
                .is_some_and(|open| open == *file)
    })
}

fn includes_of_text(text: &str) -> Result<Vec<String>, String> {
    let mut world = World::new();
    let scene = spawn_scene_text(&mut world, text).map_err(|error| error.to_string())?;
    Ok(includes_below(&world, scene))
}

fn includes_below(world: &World, scene: Entity) -> Vec<String> {
    let mut found = Vec::new();
    let mut waiting = Vec::from([scene]);
    while let Some(entity) = waiting.pop() {
        if let Some(node) = world.get::<SceneNode>(entity) {
            let paths = node.entries.iter().filter_map(|entry| match &entry.node {
                BsnEntry::CachedScene(BsnScene::Asset(path)) => Some(path.0.clone()),
                _ => None,
            });
            found.extend(paths);
            waiting.extend(world.get::<Children>(entity).into_iter().flatten());
        }
    }
    found
}
