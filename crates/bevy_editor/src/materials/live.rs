use alloc::vec::Vec;

use bevy_asset::{AssetEvent, AssetServer, UntypedAssetId};
use bevy_ecs::{entity::EntityHashMap, message::MessageCursor, prelude::*};
use bevy_image::Image;
use bevy_platform::collections::HashMap;
use bevy_scene_document::{preview_of, AssetDocument};

use super::value::held_materials;
use crate::EditorDocument;

/// The material of an open document that was copied last, for each place it was copied to.
#[derive(Default)]
pub(super) struct Copied(EntityHashMap<HashMap<UntypedAssetId, UntypedAssetId>>);

/// Gives everything that uses a material file the material as it is in the editor, also before it is saved.
/// An image that is loaded again only shows in a material that changes, so all of them are copied again then.
pub(super) fn show_open_materials(
    world: &mut World,
    documents: &mut QueryState<(Entity, &EditorDocument), With<AssetDocument>>,
    mut copied: Local<Copied>,
    mut images: Local<MessageCursor<AssetEvent<Image>>>,
) {
    let events = world.get_resource::<Messages<AssetEvent<Image>>>();
    let is_image_changed = events.is_some_and(|events| {
        let mut events = images.read(events);
        events.any(|event| matches!(event, AssetEvent::Modified { .. }))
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
            if is_image_changed {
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
                if known.get(&user.id()) != Some(&source) && material.copy_to(world, &user) {
                    known.insert(user.id(), source);
                }
            }
        }
    }
}
