//! Writes what the handles did in the preview into the scene.

use core::any::TypeId;

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::{
    entity::Entity,
    resource::Resource,
    system::{Commands, Query, Res, ResMut},
    world::World,
};
use bevy_gizmos::transform_gizmo::TransformGizmoMode;
use bevy_log::warn;
use bevy_scene_document::{
    edit_component, edit_scene, end_scene_gesture, scene_root, PreviewOf, SceneEdit, SceneNode,
};
use bevy_transform::components::Transform;

use super::operations::label_of_all;
use crate::HandleDrag;

/// What the handles drag now and what of it is in the scene already.
#[derive(Resource, Default)]
pub(super) struct WrittenDrag(Option<Dragged>);

struct Dragged {
    root: Option<Entity>,
    mode: TransformGizmoMode,
    entities: Vec<DraggedNode>,
}

struct DraggedNode {
    entity: Entity,
    preview: Entity,
    is_primary: bool,
    now: Transform,
    written: Transform,
}

/// Follows the entities in the preview that are dragged by the handles. The [`Transform`] of the
/// primary one is written into the scene at once, for the details panel. The others are written when
/// the drag ends, because a thousand of them would take too long for one frame. The whole drag is
/// one step.
pub(super) fn write_dragged_transforms(
    drag: Res<HandleDrag>,
    previews: Query<(&PreviewOf, &Transform)>,
    mut written: ResMut<WrittenDrag>,
    mut commands: Commands,
) {
    let Some(drag) = &drag.0 else {
        if written.0.is_some() {
            commands.queue(finish_drag);
        }
        return;
    };
    let dragged = written.0.get_or_insert_with(|| {
        let entities = drag.entities.iter().filter_map(|dragged| {
            let (preview, _) = previews.get(dragged.entity).ok()?;
            Some(DraggedNode {
                entity: preview.0,
                preview: dragged.entity,
                is_primary: dragged.entity == drag.primary,
                now: dragged.start,
                written: dragged.start,
            })
        });
        Dragged {
            root: None,
            mode: drag.mode,
            entities: entities.collect(),
        }
    });
    for node in &mut dragged.entities {
        if let Ok((_, transform)) = previews.get(node.preview) {
            node.now = *transform;
        }
    }
    let is_moved = |node: &DraggedNode| node.is_primary && node.now != node.written;
    if dragged.entities.iter().any(is_moved) {
        commands.queue(|world: &mut World| write(world, |node| node.is_primary));
    }
}

/// Writes what is not in the scene yet and ends the step.
pub(super) fn finish_drag(world: &mut World) {
    write(world, |_| true);
    let dragged = world.resource_mut::<WrittenDrag>().0.take();
    if let Some(root) = dragged.and_then(|dragged| dragged.root) {
        end_scene_gesture(world, root);
    }
}

fn write(world: &mut World, is_written: fn(&DraggedNode) -> bool) {
    let Some(mut dragged) = world.resource_mut::<WrittenDrag>().0.take() else {
        return;
    };
    let entities = dragged.entities.iter().map(|node| node.entity);
    if dragged.root.is_none() {
        dragged.root = entities
            .clone()
            .find_map(|entity| scene_root(world, entity));
    }
    let entities = entities
        .filter(|entity| world.get::<SceneNode>(*entity).is_some())
        .collect::<Vec<_>>();
    let action = match dragged.mode {
        TransformGizmoMode::Translate => "Move",
        TransformGizmoMode::Rotate => "Rotate",
        TransformGizmoMode::Scale => "Scale",
    };
    let changed = dragged
        .entities
        .iter_mut()
        .filter(|node| is_written(node) && node.now != node.written)
        .filter_map(|node| {
            node.written = node.now;
            world.get::<SceneNode>(node.entity)?;
            Some((node.entity, node.now))
        })
        .collect::<Vec<_>>();
    if let Some(root) = dragged.root
        && !changed.is_empty()
    {
        let label = format!("{action} {}", label_of_all(world, &entities));
        let step = SceneEdit::new(label).in_gesture(root, "handles");
        let result = edit_scene(world, root, step, |world| {
            for (entity, transform) in changed {
                edit_component(world, entity, TypeId::of::<Transform>(), |value| {
                    if let Some(value) = value.downcast_mut::<Transform>() {
                        *value = transform;
                    }
                })
                .map_err(|error| error.to_string())?;
            }
            Ok::<_, String>(())
        });
        if let Err(error) = result {
            warn!("The entities were not moved: {error}");
        }
    }
    world.resource_mut::<WrittenDrag>().0 = Some(dragged);
}
