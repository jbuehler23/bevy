//! Writes what the handles did in the preview into the scene.

use core::any::TypeId;

use alloc::{format, string::String, vec::Vec};

use bevy_ecs::{
    entity::Entity,
    resource::Resource,
    system::{Commands, Query, Res, ResMut},
    world::World,
};
use bevy_gizmos::transform_gizmo::TransformGizmoMode;
use bevy_log::warn;
use bevy_scene_document::{
    edit_component, edit_scene, end_scene_gesture, restore_scene_gesture, scene_root, PreviewOf,
    SceneEdit,
};
use bevy_transform::components::Transform;

use super::{
    fields::component_in_scene,
    operations::{label_of, label_of_all},
};
use crate::HandleDrag;

const GESTURE: &str = "handles";

/// What the handles drag now and what of it is in the scene already.
#[derive(Resource, Default)]
pub(crate) struct WrittenDrag(Option<Dragged>);

struct Dragged {
    root: Option<Entity>,
    mode: TransformGizmoMode,
    entities: Vec<DraggedNode>,
}

struct DraggedNode {
    entity: Entity,
    preview: Entity,
    is_primary: bool,
    start: Transform,
    now: Transform,
    written: Transform,
}

impl DraggedNode {
    /// Whether the scene can have another place for it than the preview. If `all` is not set, only the
    /// primary entity counts, and only what the drag did since it was written.
    fn is_outdated(&self, all: bool) -> bool {
        match all {
            true => self.now != self.start || self.written != self.start,
            false => self.is_primary && self.now != self.written,
        }
    }
}

/// Follows the entities in the preview that are dragged by the handles. The [`Transform`] of the
/// primary one is written into the scene at once, for the details panel. The others are written when
/// the drag ends, because a thousand of them would take too long for one frame. The whole drag is
/// one step.
pub(crate) fn write_dragged_transforms(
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
    if drag.is_canceled {
        if written.0.is_some() {
            commands.queue(cancel_drag);
        }
        return;
    }
    let dragged = written.0.get_or_insert_with(|| {
        let entities = drag.entities.iter().filter_map(|dragged| {
            let (preview, _) = previews.get(dragged.entity).ok()?;
            Some(DraggedNode {
                entity: preview.0,
                preview: dragged.entity,
                is_primary: dragged.entity == drag.primary,
                start: dragged.start,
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
    if dragged.entities.iter().any(|node| node.is_outdated(false)) {
        commands.queue(|world: &mut World| write(world, false));
    }
}

/// Writes where everything is that the handles drag now into the scene. Something that reads the scene
/// calls this before, because during a drag only the primary entity is written at once.
pub fn write_handle_drag(world: &mut World) {
    write(world, true);
}

/// Writes what is not in the scene yet and ends the step.
pub(super) fn finish_drag(world: &mut World) {
    write_handle_drag(world);
    let dragged = world.resource_mut::<WrittenDrag>().0.take();
    if let Some(root) = dragged.and_then(|dragged| dragged.root) {
        end_scene_gesture(world, root);
    }
}

/// Takes back what the drag wrote, and its step. What is part of an earlier step gets its start again.
fn cancel_drag(world: &mut World) {
    let Some(mut dragged) = world.resource_mut::<WrittenDrag>().0.take() else {
        return;
    };
    let Some(root) = dragged.root else {
        return;
    };
    restore_scene_gesture(world, root, GESTURE);
    for node in &mut dragged.entities {
        node.now = node.start;
        node.written = component_in_scene(world, node.entity).unwrap_or(node.start);
    }
    write_nodes(world, &mut dragged, true);
    end_scene_gesture(world, root);
}

/// Writes the entities that are not in the scene as they are seen, only the primary one unless `all` is
/// set.
fn write(world: &mut World, all: bool) {
    let written = world.get_resource_mut::<WrittenDrag>();
    let Some(mut dragged) = written.and_then(|mut written| written.0.take()) else {
        return;
    };
    if let Some(root) = write_nodes(world, &mut dragged, all) {
        dragged.root = Some(root);
    }
    world.resource_mut::<WrittenDrag>().0 = Some(dragged);
}

fn write_nodes(world: &mut World, dragged: &mut Dragged, all: bool) -> Option<Entity> {
    if !dragged.entities.iter().any(|node| node.is_outdated(all)) {
        return None;
    }
    let root = dragged
        .entities
        .iter()
        .find_map(|node| scene_root(world, node.entity))?;
    let mut entities = Vec::with_capacity(dragged.entities.len());
    let mut changed = Vec::new();
    for node in &mut dragged.entities {
        if scene_root(world, node.entity) != Some(root) {
            continue;
        }
        entities.push(node.entity);
        if node.is_outdated(all) {
            node.written = node.now;
            changed.push((node.entity, node.preview, node.start, node.now));
        }
    }
    let action = match dragged.mode {
        TransformGizmoMode::Translate => "Move",
        TransformGizmoMode::Rotate => "Rotate",
        TransformGizmoMode::Scale => "Scale",
    };
    let label = format!("{action} {}", label_of_all(world, &entities));
    let step = SceneEdit::new(label).in_gesture(root, GESTURE);
    let result = edit_scene(world, root, step, |world| {
        for (entity, preview, start, now) in changed {
            let written = edit_component(world, entity, TypeId::of::<Transform>(), |value| {
                if let Some(value) = value.downcast_mut::<Transform>() {
                    *value = now;
                }
            });
            if all && let Err(error) = written {
                warn!("{} was not moved: {error}", label_of(world, entity));
                if let Some(mut transform) = world.get_mut::<Transform>(preview) {
                    *transform = start;
                }
            }
        }
        Ok::<_, String>(())
    });
    if let Err(error) = result {
        warn!("The entities were not moved: {error}");
    }
    Some(root)
}
