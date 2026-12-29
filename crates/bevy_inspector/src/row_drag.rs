//! Dragging the rows of the entity tree onto each other.

use bevy_app::App;
use bevy_camera::Camera;
use bevy_ecs::{
    bundle::Bundle,
    component::Component,
    entity::Entity,
    event::Event,
    hierarchy::{ChildOf, Children},
    observer::{ObserverSystemExt, On},
    query::{Has, With},
    resource::Resource,
    schedule::common_conditions::resource_exists,
    system::{Commands, Query, Res, ResMut, SystemParam},
    world::World,
};
use bevy_feathers::{controls::FeathersTreeItemHeader, theme::ThemeBorderColor, tokens};
use bevy_math::Vec2;
use bevy_picking::{
    events::{PointerCancel, PointerDragDrop, PointerDragEnd, PointerDragOver, PointerDragStart},
    pointer::PointerButton,
    Pickable,
};
use bevy_ui::{
    px, ComputedNode, Expanded, Node, PositionType, UiGlobalTransform, UiRect, UiScale, Val,
};

use crate::{entity_tree::InspectorEntityRow, InspectorSource};

/// Lets the rows of the local world in the entity tree be dragged. Nothing is moved by that. An
/// observer of [`EntityRowDropped`] decides what a drop does.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct DraggableEntityRows;

/// Triggered when a row of the entity tree is dropped on another one. See [`DraggableEntityRows`].
#[derive(Event, Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntityRowDropped {
    /// The entity of the dragged row.
    pub dragged: Entity,
    /// The entity of the row it was dropped on. It is not below the dragged one.
    pub target: Entity,
    /// Which part of the row it was dropped on.
    pub place: EntityRowPlace,
}

/// The part of a row that another one is dropped on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityRowPlace {
    /// The upper edge, to be placed before the entity.
    Before,
    /// The middle, to be placed below the entity in the hierarchy.
    Inside,
    /// The lower edge, to be placed after the entity.
    After,
}

/// Marks where the dragged row would go.
#[derive(Component, Clone, Copy, Debug)]
pub struct EntityRowDropMarker;

#[derive(Resource, Default)]
pub(crate) struct RowDrag {
    dragged: Option<Entity>,
    over: Option<(Entity, EntityRowPlace)>,
}

const EDGE: f32 = 0.25;
const LINE: f32 = 2.0;

pub(crate) fn add_row_drag(app: &mut App) {
    app.init_resource::<RowDrag>()
        .add_observer(start.run_if(resource_exists::<DraggableEntityRows>))
        .add_observer(drag_over)
        .add_observer(drop_row)
        .add_observer(end)
        .add_observer(cancel);
}

#[derive(SystemParam)]
struct Rows<'w, 's> {
    rows: Query<'w, 's, (&'static InspectorEntityRow, Has<Expanded>)>,
    parents: Query<'w, 's, &'static ChildOf>,
    children: Query<'w, 's, &'static Children>,
    headers: Query<
        'w,
        's,
        (&'static ComputedNode, &'static UiGlobalTransform),
        With<FeathersTreeItemHeader>,
    >,
}

impl Rows<'_, '_> {
    fn around(&self, entity: Entity) -> Option<(Entity, Entity, bool)> {
        core::iter::once(entity)
            .chain(self.parents.iter_ancestors(entity))
            .find_map(|row| {
                let (inspected, expanded) = self.rows.get(row).ok()?;
                (inspected.source == InspectorSource::Local).then_some((
                    row,
                    inspected.inspected,
                    expanded,
                ))
            })
    }

    fn header(&self, row: Entity) -> Option<Entity> {
        let children = self.children.get(row).ok()?;
        children
            .iter()
            .copied()
            .find(|child| self.headers.contains(*child))
    }
}

fn start(drag: On<PointerDragStart>, rows: Rows, mut state: ResMut<RowDrag>) {
    if drag.button != PointerButton::Primary || drag.entity != drag.original_event_target() {
        return;
    }
    state.dragged = rows.around(drag.entity).map(|(_, entity, _)| entity);
    state.over = None;
}

fn drag_over(
    over: On<PointerDragOver>,
    rows: Rows,
    cameras: Query<&Camera>,
    scale: Option<Res<UiScale>>,
    markers: Query<Entity, With<EntityRowDropMarker>>,
    mut state: ResMut<RowDrag>,
    mut commands: Commands,
) {
    let Some(dragged) = state.dragged else {
        return;
    };
    if over.entity != over.original_event_target() {
        return;
    }
    let target = rows.around(over.entity).filter(|(_, target, _)| {
        *target != dragged && !rows.parents.iter_ancestors(*target).any(|e| e == dragged)
    });
    let header = target.and_then(|(row, ..)| rows.header(row));
    let place = target
        .zip(header)
        .and_then(|((_, target, expanded), header)| {
            let (node, transform) = rows.headers.get(header).ok()?;
            let viewport = cameras.get(over.hit.camera).ok();
            let origin = viewport
                .and_then(Camera::logical_viewport_rect)
                .map_or(Vec2::ZERO, |viewport| viewport.min);
            let pointer = (over.pointer.position - origin) / scale.map_or(1.0, |scale| scale.0);
            let height = node.size().y * node.inverse_scale_factor();
            let top = transform.translation.y * node.inverse_scale_factor() - height / 2.0;
            let is_root = !rows.parents.contains(target);
            Some((
                target,
                place_at((pointer.y - top) / height, is_root, expanded),
            ))
        });
    if state.over == place {
        return;
    }
    state.over = place;
    for marker in &markers {
        commands.entity(marker).despawn();
    }
    if let (Some(header), Some((_, place))) = (header, place) {
        commands.spawn((drop_marker(place), ChildOf(header)));
    }
}

/// A root has no place next to it, and what is behind an expanded row is its first child.
fn place_at(height: f32, is_root: bool, expanded: bool) -> EntityRowPlace {
    if is_root {
        EntityRowPlace::Inside
    } else if height < EDGE {
        EntityRowPlace::Before
    } else if height > 1.0 - EDGE && !expanded {
        EntityRowPlace::After
    } else {
        EntityRowPlace::Inside
    }
}

/// Marks a place at `row`, the entity with an [`InspectorEntityRow`], as an [`EntityRowDropMarker`]
/// does. Returns the marker, which is there until it is despawned.
pub fn mark_row(world: &mut World, row: Entity, place: EntityRowPlace) -> Option<Entity> {
    let mut children = world.get::<Children>(row)?.iter().copied();
    let header = children.find(|child| world.get::<FeathersTreeItemHeader>(*child).is_some())?;
    Some(world.spawn((drop_marker(place), ChildOf(header))).id())
}

fn drop_marker(place: EntityRowPlace) -> impl Bundle {
    let (top, bottom, border) = match place {
        EntityRowPlace::Before => (px(-LINE), Val::Auto, UiRect::top(px(LINE))),
        EntityRowPlace::Inside => (px(0), px(0), UiRect::all(px(1))),
        EntityRowPlace::After => (Val::Auto, px(-LINE), UiRect::bottom(px(LINE))),
    };
    (
        EntityRowDropMarker,
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            right: px(0),
            top,
            bottom,
            border,
            ..Default::default()
        },
        ThemeBorderColor(tokens::TEXT_ACCENT),
        Pickable::IGNORE,
    )
}

fn drop_row(drop: On<PointerDragDrop>, mut state: ResMut<RowDrag>, mut commands: Commands) {
    if drop.entity == drop.original_event_target()
        && let Some(dragged) = state.dragged.take()
        && let Some((target, place)) = state.over
    {
        commands.trigger(EntityRowDropped {
            dragged,
            target,
            place,
        });
    }
}

fn end(
    end: On<PointerDragEnd>,
    state: ResMut<RowDrag>,
    markers: Query<Entity, With<EntityRowDropMarker>>,
    commands: Commands,
) {
    if end.entity == end.original_event_target() {
        clear(state, markers, commands);
    }
}

fn cancel(
    _: On<PointerCancel>,
    state: ResMut<RowDrag>,
    markers: Query<Entity, With<EntityRowDropMarker>>,
    commands: Commands,
) {
    clear(state, markers, commands);
}

fn clear(
    mut state: ResMut<RowDrag>,
    markers: Query<Entity, With<EntityRowDropMarker>>,
    mut commands: Commands,
) {
    *state = RowDrag::default();
    for marker in &markers {
        commands.entity(marker).despawn();
    }
}
