use alloc::{string::String, vec::Vec};

use bevy_asset::{AssetEvent, AssetServer, UntypedAssetId};
use bevy_ecs::{
    change_detection::{DetectChanges, Tick},
    entity::EntityHashMap,
    message::MessageCursor,
    prelude::*,
};
use bevy_image::Image;
use bevy_inspector::details_panel::FieldValue;
use bevy_pbr::ShaderSetting;
use bevy_platform::collections::HashMap;
use bevy_scene_document::{preview_of, AssetDocument, SceneNode};

use super::{
    panel::material_place,
    rows::fields_at,
    settings::settings_at,
    value::{has_image, held_materials},
};
use crate::{is_document_unsaved, EditorDocument};

/// The fields of each open material file as they were saved, and the change of the document they are from.
#[derive(Resource, Default)]
pub(super) struct SavedMaterials(EntityHashMap<(Tick, SavedMaterial)>);

#[derive(Default)]
pub(super) struct SavedMaterial {
    pub(super) fields: HashMap<String, FieldValue>,
    /// Those of a shader.
    pub(super) settings: Vec<ShaderSetting>,
}

impl SavedMaterials {
    pub(super) fn get(&self, root: Entity) -> Option<&SavedMaterial> {
        self.0.get(&root).map(|(_, saved)| saved)
    }
}

/// Remembers the values of a material file right after it is opened.
pub(super) fn remember_opened(opened: On<Insert<EditorDocument>>, mut commands: Commands) {
    let root = opened.entity;
    commands.queue(move |world: &mut World| {
        if world.get::<AssetDocument>(root).is_some() {
            remember(world, root);
        }
    });
}

/// Remembers the values of the open material files that have no unsaved changes.
pub(super) fn remember_saved(
    world: &mut World,
    documents: &mut QueryState<Entity, (With<AssetDocument>, With<EditorDocument>)>,
) {
    let open = documents.iter(world).collect::<Vec<_>>();
    let mut saved = world.resource_mut::<SavedMaterials>();
    saved.0.retain(|root, _| open.contains(root));
    for root in open {
        remember(world, root);
    }
}

fn remember(world: &mut World, root: Entity) {
    let Some(changed) = world.entity(root).get_ref::<SceneNode>() else {
        return;
    };
    let changed = changed.last_changed();
    let known = world.resource::<SavedMaterials>().0.get(&root);
    if known.is_some_and(|(known, _)| *known == changed) || is_document_unsaved(world, root) {
        return;
    }
    let Some(place) = material_place(world, root) else {
        return;
    };
    let fields = fields_at(world, &place).into_iter();
    let material = SavedMaterial {
        fields: fields.map(|entry| (entry.path, entry.value)).collect(),
        settings: settings_at(world, &place).unwrap_or_default(),
    };
    let mut saved = world.resource_mut::<SavedMaterials>();
    saved.0.insert(root, (changed, material));
}

/// The material of an open document that was copied last, for each place it was copied to.
#[derive(Default)]
pub(super) struct Copied(EntityHashMap<HashMap<UntypedAssetId, UntypedAssetId>>);

/// Gives everything that uses a material file the material as it is in the editor, also before it is saved and
/// after the file is loaded again. An image that is loaded again only shows in a material that changes, so those
/// that use it are copied again then.
pub(super) fn show_open_materials(
    world: &mut World,
    documents: &mut QueryState<(Entity, &EditorDocument), With<AssetDocument>>,
    mut copied: Local<Copied>,
    mut images: Local<MessageCursor<AssetEvent<Image>>>,
) {
    let events = world.get_resource::<Messages<AssetEvent<Image>>>();
    let changed = events.map_or_else(Vec::new, |events| {
        let events = images.read(events);
        let changed = events.filter_map(|event| match event {
            AssetEvent::Modified { id } => Some(*id),
            _ => None,
        });
        changed.collect()
    });
    let Some(assets) = world.get_resource::<AssetServer>().cloned() else {
        return;
    };
    let open = documents.iter(world);
    let open = open.map(|(root, document)| (root, document.location.clone()));
    let open = open.collect::<Vec<_>>();
    copied
        .0
        .retain(|root, _| open.iter().any(|(open, _)| open == root));
    for (root, path) in open {
        let Some(preview) = preview_of(world, root) else {
            continue;
        };
        for material in held_materials(world, preview) {
            let Some(value) = material.get(world) else {
                continue;
            };
            let can_compare = value.reflect_partial_eq(value) == Some(true);
            if !changed.is_empty() && has_image(value, &changed) {
                copied.0.remove(&root);
                material.copy_to(world, &material.handle);
            }
            let known = copied.0.entry(root).or_default();
            let mut users = assets.get_handles_untyped(&path);
            users.retain(|user| user.type_id() == material.handle.type_id());
            known.retain(|user, _| users.iter().any(|known| known.id() == *user));
            for user in users {
                if !assets.load_state(&user).is_loaded() {
                    known.remove(&user.id());
                    continue;
                }
                let source = material.handle.id();
                let is_other = can_compare && !material.is_same(world, &user);
                if (is_other || known.get(&user.id()) != Some(&source))
                    && material.copy_to(world, &user)
                {
                    known.insert(user.id(), source);
                }
            }
        }
    }
}
