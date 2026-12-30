//! Selects everything in a box that is drawn over a viewport.

use alloc::vec::Vec;

use bevy_camera::{
    primitives::Aabb,
    visibility::{InheritedVisibility, RenderLayers},
    Camera,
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
    InspectableEntity, InspectorAlsoSelected, InspectorSelection, InspectorSource, LockedEntities,
    NoInspectorPick, StandIns,
};
use bevy_math::{Rect, Vec2};
use bevy_picking::{
    mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings},
    pointer::{PointerAction, PointerButton, PointerId, PointerInput, PointerLocation},
    Pickable,
};
use bevy_transform::components::GlobalTransform;
use bevy_ui::{percent, px, Node, PositionType, UiRect};

use super::{
    bounds::{corners, Silhouette},
    camera::CameraDrag,
    markers::ShownMarkers,
    snapping::HeldModifiers,
    EditorViewport, EditorViewportCamera,
};

/// How far the pointer moves before a press becomes a box and is no click, in logical pixels.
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
    /// What the pointer was on when the box was started.
    on: Option<Entity>,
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
    locked: LockedEntities<'w, 's>,
    markers: ShownMarkers<'w, 's>,
}

impl Drawn<'_, '_> {
    /// The entities with something in `area`, in the order of the entity tree.
    ///
    /// The box can start on the ground or on a wall behind other things, so the entity `on` is only one of
    /// them if most of it is in `area`.
    fn in_area(
        &self,
        camera: &Camera,
        transform: &GlobalTransform,
        layers: &RenderLayers,
        area: Rect,
        on: Option<Entity>,
    ) -> Vec<Entity> {
        let Some(screen) = camera.logical_viewport_rect() else {
            return Vec::new();
        };
        let clip_from_world = camera.clip_from_view() * transform.affine().inverse();
        let on = on.map(|entity| self.stand_ins.in_inspector(entity));
        let mut around_on = Rect::EMPTY;
        let mut found = EntityHashSet::default();
        for (entity, aabb, at, visibility) in &self.entities {
            if !visibility.get() || !self.is_seen(entity, layers) {
                continue;
            }
            let Some(seen) = Silhouette::new(corners(aabb, at), clip_from_world, screen) else {
                continue;
            };
            let entity = self.stand_ins.in_inspector(entity);
            if Some(entity) == on {
                around_on = around_on.union(seen.rect());
            } else if seen.touches(area) {
                found.insert(entity);
            }
        }
        found.extend(self.markers.in_area(camera, transform, area));
        let size = |rect: Rect| rect.width() * rect.height();
        if let Some(on) = on
            && !around_on.is_empty()
            && size(around_on.intersect(area)) * 2.0 > size(around_on)
        {
            found.insert(on);
        }
        self.in_tree_order(found)
    }

    fn is_seen(&self, entity: Entity, layers: &RenderLayers) -> bool {
        layers.intersects(self.layers.get(entity).unwrap_or(&RenderLayers::default()))
            && !self
                .parents
                .iter_ancestors(entity)
                .any(|parent| self.inspector_ui.contains(parent))
            && !self.locked.contains(entity)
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
            let Ok((_, viewport, camera, transform, layers, _)) = cameras.get(open.camera) else {
                continue;
            };
            let (Some(screen), Some(image)) =
                (camera.logical_viewport_rect(), camera.logical_target_size())
            else {
                continue;
            };
            open.to = at.clamp(screen.min, screen.max);
            let area = Rect::from_corners(open.from, open.to);
            match input.action {
                PointerAction::Move { .. } => {
                    if let Some(node) = open.node {
                        if let Ok(mut node) = nodes.get_mut(node) {
                            place_box(&mut node, area, image);
                        }
                    } else if open.from.distance(at) > DRAG_DISTANCE {
                        let mut node = Node {
                            position_type: PositionType::Absolute,
                            border: UiRect::all(px(1)),
                            ..Default::default()
                        };
                        place_box(&mut node, area, image);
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
                    let (adds, on) = (adds || open.adds, open.on);
                    if shown.close(&mut commands) {
                        let entities = drawn.in_area(camera, transform, layers, area, on);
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
        let Some((entity, _, camera, transform, layers, _)) = pressed else {
            continue;
        };
        if !camera
            .logical_viewport_rect()
            .is_some_and(|screen| screen.contains(at))
        {
            continue;
        }
        let Ok(ray) = camera.viewport_to_world(transform, at) else {
            continue;
        };
        let is_seen = |entity: Entity| drawn.is_seen(entity, layers);
        let settings = MeshRayCastSettings::default().with_filter(&is_seen);
        let hit = ray_cast.cast_ray(ray, &settings).first();
        shown.0 = Some(SelectionBox {
            camera: entity,
            pointer: input.pointer_id,
            on: hit.map(|(entity, _)| *entity),
            from: at,
            to: at,
            adds,
            node: None,
        });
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

/// Places the box in the viewport, which shows an image of the given `size`.
fn place_box(node: &mut Node, area: Rect, size: Vec2) {
    let [min, extent] = [area.min, area.size()].map(|part| part / size * 100.0);
    node.left = percent(min.x);
    node.top = percent(min.y);
    node.width = percent(extent.x);
    node.height = percent(extent.y);
}
