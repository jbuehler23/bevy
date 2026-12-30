use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::prelude::*;
use bevy_operations::remote::invalid_params;
use bevy_remote::{error_codes, BrpError, BrpResult};
use bevy_scene_document::{scene_root, SceneDocument, SceneNode};
use serde_json::json;

use crate::{scene::active_scene, EditorDocument, EditorDocuments};

/// Which entities a text can name, see [`entity_named`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityScope {
    /// The entities of the scene with this root.
    Scene(Entity),
    /// The entities of any open scene by their id and those of the active one also by their path, and
    /// the documents, also by their name or location.
    Any,
}

/// Finds the entity that a script means with `text`: its id, or its path of names in the scene.
pub fn entity_named(world: &World, text: &str, scope: EntityScope) -> BrpResult<Entity> {
    if let Ok(entity) = text.parse::<Entity>() {
        return entity_with_id(world, entity, scope);
    }
    let root = match scope {
        EntityScope::Scene(root) => Some(root),
        EntityScope::Any => {
            if let Some(document) = document_named(world, text)? {
                return Ok(document);
            }
            active_scene(world)
        }
    };
    let root = root.ok_or_else(no_scene)?;
    entity_at(world, root, text)
}

fn entity_with_id(world: &World, entity: Entity, scope: EntityScope) -> BrpResult<Entity> {
    let root = scene_root(world, entity);
    let is_document = world.get::<EditorDocument>(entity).is_some();
    let problem = match (scope, root) {
        (EntityScope::Scene(scene), Some(root)) if root == scene => return Ok(entity),
        (EntityScope::Any, root) if root.is_some() || is_document => return Ok(entity),
        (EntityScope::Scene(_), Some(root)) => format!(
            "The entity {entity} is in {}, which is not the scene in the active tab",
            document_label(world, root)
        ),
        _ => format!("There is no entity {entity} in an open scene"),
    };
    Err(not_found(problem))
}

fn entity_at(world: &World, root: Entity, path: &str) -> BrpResult<Entity> {
    let names = path.trim_matches('/').split('/');
    let mut found = Vec::from([root]);
    for name in names.filter(|name| !name.is_empty()) {
        let below = found
            .iter()
            .filter_map(|entity| world.get::<Children>(*entity));
        found = below
            .flatten()
            .copied()
            .filter(|child| {
                let node = world.get::<SceneNode>(*child);
                node.is_some_and(|node| node.name() == Some(name))
            })
            .collect();
    }
    match found.as_slice() {
        [] => Err(not_found(format!(
            "There is no entity at `{path}` in the scene. A path is made of names below the root, such \
             as `/Room/Lamp`"
        ))),
        [entity] => Ok(*entity),
        _ => {
            let candidates = found.iter().map(|entity| {
                json!({ "id": entity, "path": path_of(world, *entity) })
            });
            let ids = found.iter().map(ToString::to_string).collect::<Vec<_>>();
            Err(BrpError {
                code: error_codes::INVALID_PARAMS,
                message: format!(
                    "`{path}` is the path of more than one entity. Use one of the ids {}",
                    ids.join(", ")
                ),
                data: Some(json!({ "candidates": candidates.collect::<Vec<_>>() })),
            })
        }
    }
}

/// The path of names below the root. An entity without a name is `?` in it.
pub(super) fn path_of(world: &World, entity: Entity) -> String {
    let mut names = Vec::new();
    let mut entity = entity;
    while world.get::<SceneDocument>(entity).is_none()
        && let Some(parent) = world.get::<ChildOf>(entity)
    {
        let node = world.get::<SceneNode>(entity);
        names.push(node.and_then(SceneNode::name).unwrap_or("?"));
        entity = parent.parent();
    }
    names.reverse();
    format!("/{}", names.join("/"))
}

/// The open document with the location or the name `text`.
fn document_named(world: &World, text: &str) -> BrpResult<Option<Entity>> {
    let documents = world.get_resource::<EditorDocuments>();
    let documents = documents.into_iter().flat_map(EditorDocuments::iter);
    let documents = documents
        .filter_map(|document| Some((document, world.get::<EditorDocument>(document)?)))
        .collect::<Vec<_>>();
    let mut located = documents.iter().filter(|(_, open)| open.location == text);
    if let Some((document, _)) = located.next() {
        return Ok(Some(*document));
    }
    let named = documents.iter().filter(|(_, open)| open.name == text);
    match named.map(|(document, _)| *document).collect::<Vec<_>>()[..] {
        [] => Ok(None),
        [document] => Ok(Some(document)),
        ref several => {
            let ids = several.iter().map(ToString::to_string).collect::<Vec<_>>();
            Err(invalid_params(format!(
                "`{text}` is the name of more than one document. Use one of the ids {}",
                ids.join(", ")
            )))
        }
    }
}

pub(super) fn document_label(world: &World, document: Entity) -> String {
    match world.get::<EditorDocument>(document) {
        Some(open) if !open.location.is_empty() => open.location.clone(),
        Some(open) => open.name.clone(),
        None => document.to_string(),
    }
}

/// The scene of the document that a script means with `text`, or the one in the active tab.
pub(super) fn scene_named(world: &World, text: Option<&str>) -> BrpResult<Entity> {
    let Some(text) = text else {
        return active_scene(world).ok_or_else(no_scene);
    };
    let document = match text.parse::<Entity>() {
        Ok(entity) => Some(entity),
        Err(_) => document_named(world, text)?,
    };
    document
        .filter(|document| world.get::<SceneDocument>(*document).is_some())
        .ok_or_else(|| not_found(format!("No scene `{text}` is open")))
}

pub(super) fn no_scene() -> BrpError {
    BrpError {
        code: bevy_operations::remote::OPERATION_UNAVAILABLE,
        message: "No scene is open".to_string(),
        data: None,
    }
}

fn not_found(message: String) -> BrpError {
    BrpError {
        code: error_codes::ENTITY_NOT_FOUND,
        message,
        data: None,
    }
}
