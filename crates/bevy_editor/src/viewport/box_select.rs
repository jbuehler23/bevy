//! Selects everything in a box that is drawn over a viewport.

use alloc::vec::Vec;

use bevy_camera::{
    primitives::Aabb,
    visibility::{InheritedVisibility, RenderLayers},
    Camera, Projection,
};
use bevy_ecs::{
    component::Component,
    entity::{Entity, EntityHashSet},
    hierarchy::{ChildOf, Children},
    message::MessageReader,
    query::{Has, With, Without},
    resource::Resource,
    system::{Commands, Query, Res, ResMut, SystemParam},
};
use bevy_feathers::{
    theme::{ThemeBackgroundColor, ThemeBorderColor},
    tokens,
};
use bevy_gizmos::transform_gizmo::TransformGizmoState;
use bevy_input::keyboard::{KeyCode, KeyboardInput};
use bevy_inspector::{
    entity_tree::{InspectorUi, TreeReveal},
    InspectableEntity, InspectorAlsoSelected, InspectorSelection, InspectorSource, NoInspectorPick,
    StandIns,
};
use bevy_math::{Rect, Vec2};
use bevy_picking::{
    mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings},
    pointer::{PointerAction, PointerButton, PointerId, PointerInput, PointerLocation},
    Pickable,
};
use bevy_transform::components::GlobalTransform;
use bevy_ui::{px, Node, PositionType, UiRect};

use super::{
    bounds::{corners, is_in_area},
    camera::CameraDrag,
    snapping::HeldModifiers,
    EditorViewport, EditorViewportCamera,
};

/// How far the pointer moves before a press on empty space becomes a box, in logical pixels.
const DRAG_DISTANCE: f32 = 4.0;

/// The box that is drawn now.
#[derive(Resource, Default)]
pub(super) struct BoxSelect(Option<SelectionBox>);

/// Marker for the node of the box.
#[derive(Component)]
pub(super) struct BoxNode;

struct SelectionBox {
    camera: Entity,
    pointer: PointerId,
    from: Vec2,
    to: Vec2,
    adds: bool,
    node: Option<Entity>,
}

impl BoxSelect {
    /// Takes the box away. Returns whether it was drawn.
    fn close(&mut self, commands: &mut Commands) -> bool {
        let node = self.0.take().and_then(|shown| shown.node);
        if let Some(node) = node {
            commands.entity(node).try_despawn();
        }
        node.is_some()
    }
}

type ViewportCamera = (
    Entity,
    &'static EditorViewportCamera,
    &'static Camera,
    &'static GlobalTransform,
    &'static Projection,
    &'static RenderLayers,
    Has<CameraDrag>,
);

#[derive(SystemParam)]
pub(super) struct Drawn<'w, 's> {
    entities: Query<
        'w,
        's,
        (
            Entity,
            &'static Aabb,
            &'static GlobalTransform,
            &'static InheritedVisibility,
        ),
        Without<InspectorUi>,
    >,
    layers: Query<'w, 's, &'static RenderLayers>,
    parents: Query<'w, 's, &'static ChildOf>,
    children: Query<'w, 's, &'static Children>,
    inspector_ui: Query<'w, 's, (), With<InspectorUi>>,
    stand_ins: StandIns<'w, 's>,
}

impl Drawn<'_, '_> {
    /// The entities with something in `area`, in the order of the entity tree.
    fn in_area(
        &self,
        camera: &Camera,
        transform: &GlobalTransform,
        projection: &Projection,
        layers: &RenderLayers,
        area: Rect,
    ) -> Vec<Entity> {
        let Some(size) = camera.logical_viewport_size() else {
            return Vec::new();
        };
        let clip_from_world = camera.clip_from_view() * transform.affine().inverse();
        let near = match projection {
            Projection::Perspective(perspective) => Some(perspective.near),
            _ => None,
        };
        let entities = self
            .entities
            .iter()
            .filter(|(entity, _, _, visibility)| visibility.get() && self.is_seen(*entity, layers))
            .filter(|(_, aabb, at, _)| {
                is_in_area(corners(aabb, at), clip_from_world, near, size, area)
            })
            .map(|(entity, ..)| self.stand_ins.in_inspector(entity))
            .collect();
        self.in_tree_order(entities)
    }

    fn is_seen(&self, entity: Entity, layers: &RenderLayers) -> bool {
        layers.intersects(self.layers.get(entity).unwrap_or(&RenderLayers::default()))
            && !self
                .parents
                .iter_ancestors(entity)
                .any(|parent| self.inspector_ui.contains(parent))
    }

    fn in_tree_order(&self, entities: EntityHashSet) -> Vec<Entity> {
        let mut roots = entities
            .iter()
            .map(|entity| self.parents.root_ancestor(*entity))
            .collect::<EntityHashSet>()
            .into_iter()
            .collect::<Vec<_>>();
        roots.sort_unstable();
        roots
            .into_iter()
            .flat_map(|root| {
                core::iter::once(root).chain(self.children.iter_descendants_depth_first(root))
            })
            .filter(|entity| entities.contains(entity))
            .collect()
    }
}

#[derive(SystemParam)]
pub(super) struct Selected<'w> {
    selection: ResMut<'w, InspectorSelection>,
    also: ResMut<'w, InspectorAlsoSelected>,
    reveal: Option<ResMut<'w, TreeReveal>>,
}

impl Selected<'_> {
    fn select(&mut self, entities: Vec<Entity>, adds: bool) {
        if adds && entities.is_empty() {
            return;
        }
        let mut selected = Vec::new();
        if adds {
            selected.extend(self.also.all(&self.selection).cloned());
        }
        selected.extend(
            entities
                .into_iter()
                .map(|entity| InspectableEntity::new(entity, InspectorSource::Local)),
        );
        self.also.select(&mut self.selection, selected);
        if let Some(reveal) = &mut self.reveal {
            reveal.0 = self.selection.0.as_ref().map(|selected| selected.entity);
        }
    }
}

pub(super) fn draw_selection_box(
    mut shown: ResMut<BoxSelect>,
    held: Res<HeldModifiers>,
    gizmo: Option<Res<TransformGizmoState>>,
    viewports: Query<(&PointerId, &PointerLocation, Has<NoInspectorPick>), With<EditorViewport>>,
    cameras: Query<ViewportCamera>,
    drawn: Drawn,
    mut nodes: Query<&mut Node>,
    mut inputs: MessageReader<PointerInput>,
    mut keys: MessageReader<KeyboardInput>,
    mut selected: Selected,
    mut ray_cast: MeshRayCast,
    mut commands: Commands,
) {
    let adds = held.0.ctrl || held.0.shift || held.0.super_key;
    let is_canceled = keys
        .read()
        .any(|key| key.key_code == KeyCode::Escape && key.state.is_pressed());
    let on_handle = gizmo.is_some_and(|gizmo| gizmo.active || gizmo.hovered_axis.is_some());
    if is_canceled {
        shown.close(&mut commands);
    }

    for input in inputs.read() {
        let at = input.location.position;
        if let Some(open) = shown
            .0
            .as_mut()
            .filter(|open| open.pointer == input.pointer_id)
        {
            let Ok((_, viewport, camera, transform, projection, layers, _)) =
                cameras.get(open.camera)
            else {
                continue;
            };
            let size = camera.logical_viewport_size().unwrap_or(Vec2::MAX);
            open.to = at.clamp(Vec2::ZERO, size);
            let area = Rect::from_corners(open.from, open.to);
            match input.action {
                PointerAction::Move { .. } => {
                    if let Some(node) = open.node {
                        if let Ok(mut node) = nodes.get_mut(node) {
                            place_box(&mut node, area);
                        }
                    } else if open.from.distance(at) > DRAG_DISTANCE {
                        let mut node = Node {
                            position_type: PositionType::Absolute,
                            border: UiRect::all(px(1)),
                            ..Default::default()
                        };
                        place_box(&mut node, area);
                        let node = commands.spawn((
                            BoxNode,
                            node,
                            ThemeBackgroundColor(tokens::DOCK_DROP_PREVIEW),
                            ThemeBorderColor(tokens::FOCUS_RING),
                            Pickable::IGNORE,
                            ChildOf(viewport.viewport),
                        ));
                        open.node = Some(node.id());
                    }
                }
                PointerAction::Release(PointerButton::Primary) => {
                    let adds = adds || open.adds;
                    if shown.close(&mut commands) {
                        let entities = drawn.in_area(camera, transform, projection, layers, area);
                        selected.select(entities, adds);
                    }
                }
                PointerAction::Cancel => {
                    shown.close(&mut commands);
                }
                _ => {}
            }
            continue;
        }
        if !matches!(input.action, PointerAction::Press(PointerButton::Primary))
            || shown.0.is_some()
            || on_handle
        {
            continue;
        }
        let pressed = cameras.iter().find(|(_, camera, .., moves)| {
            !moves
                && viewports
                    .get(camera.viewport)
                    .is_ok_and(|(pointer, _, blocked)| *pointer == input.pointer_id && !blocked)
        });
        let Some((entity, _, camera, transform, _, layers, _)) = pressed else {
            continue;
        };
        let Ok(ray) = camera.viewport_to_world(transform, at) else {
            continue;
        };
        let is_seen = |entity: Entity| drawn.is_seen(entity, layers);
        let settings = MeshRayCastSettings::default().with_filter(&is_seen);
        if ray_cast.cast_ray(ray, &settings).is_empty() {
            shown.0 = Some(SelectionBox {
                camera: entity,
                pointer: input.pointer_id,
                from: at,
                to: at,
                adds,
                node: None,
            });
        }
    }

    let is_lost = shown.0.as_ref().is_some_and(|open| {
        cameras
            .get(open.camera)
            .map_or(true, |(_, camera, .., moves)| {
                moves
                    || viewports
                        .get(camera.viewport)
                        .is_ok_and(|(_, pointer, _)| pointer.location.is_none())
            })
    });
    if is_lost {
        shown.close(&mut commands);
    }
}

fn place_box(node: &mut Node, area: Rect) {
    node.left = px(area.min.x);
    node.top = px(area.min.y);
    node.width = px(area.width());
    node.height = px(area.height());
}
