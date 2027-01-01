use crate::{
    tree::{parse_scene, take_lists},
    AssetDocument, InSceneList, OpenSceneError, SceneNode,
};
use alloc::vec::Vec;
use bevy_bsn::types::{Bsn, Commented};
use bevy_ecs::prelude::*;

/// Changes the scene that `root` is the root of to the one in `text`.
///
/// An entity stays the same if `text` has one with the same [`SceneNode::label`] in the same list of
/// the same parent. The others are taken out like with
/// [`detach_scene_entity`](crate::detach_scene_entity). Inside of [`edit_scene`](crate::edit_scene)
/// this is a step that can be undone.
pub fn update_scene_text(
    world: &mut World,
    root: Entity,
    text: &str,
) -> Result<(), OpenSceneError> {
    let bsn = match world.get::<AssetDocument>(root) {
        Some(asset) => asset.parse(text)?,
        None => parse_scene(text)?,
    };
    update_scene_entity(world, root, bsn);
    Ok(())
}

fn update_scene_entity(world: &mut World, entity: Entity, mut bsn: Commented<Bsn>) {
    let lists = take_lists(&mut bsn);
    let children = world.get::<Children>(entity).into_iter().flatten();
    let mut old = children
        .filter_map(|child| {
            let list = world.get::<InSceneList>(*child)?.0;
            Some((*child, list, world.get::<SceneNode>(*child)?.label()))
        })
        .collect::<Vec<_>>();
    let mut order = Vec::new();
    for (list, scenes) in lists.into_iter().enumerate() {
        for scene in scenes {
            let scene = SceneNode(scene);
            let label = scene.label();
            let known = old
                .iter()
                .position(|(_, old_list, old_label)| *old_list == list && *old_label == label);
            let child = match known {
                Some(index) => {
                    let (child, ..) = old.remove(index);
                    update_scene_entity(world, child, scene.0);
                    child
                }
                None => {
                    let child = crate::spawn_scene_entity(world, scene.0);
                    world
                        .entity_mut(child)
                        .insert((InSceneList(list), ChildOf(entity)));
                    child
                }
            };
            order.push(child);
        }
    }
    for (child, ..) in old {
        world.entity_mut(child).remove::<(ChildOf, InSceneList)>();
    }
    world.entity_mut(entity).insert(SceneNode(bsn));
    let place = |child: Entity| order.iter().position(|other| *other == child);
    if let Some(mut children) = world.get_mut::<Children>(entity)
        && !children.iter().map(place).is_sorted()
    {
        children.sort_by_cached_key(|child| place(*child));
    }
}
