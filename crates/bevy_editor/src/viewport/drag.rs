//! Moves everything that is selected together when the handles are dragged.

use alloc::vec::Vec;

use bevy_camera::{primitives::Aabb, visibility::InheritedVisibility};
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    entity::{Entity, EntityHashSet},
    hierarchy::{ChildOf, Children},
    message::MessageReader,
    query::With,
    resource::Resource,
    system::{ParamSet, Query, Res, ResMut, SystemParam},
};
use bevy_gizmos::transform_gizmo::{
    TransformGizmoAxis, TransformGizmoMode, TransformGizmoSettings, TransformGizmoSpace,
    TransformGizmoState,
};
use bevy_input::keyboard::{KeyCode, KeyboardInput};
use bevy_inspector::{
    entity_tree::InspectorUi, InspectorAlsoSelected, InspectorSelection, InspectorSource,
    LockedEntities, StandIns,
};
use bevy_math::{Mat3, Quat, Vec2, Vec3};
use bevy_picking::pointer::PointerLocation;
use bevy_transform::{
    components::{GlobalTransform, Transform},
    helper::TransformHelper,
};

use super::{
    bounds::corners,
    gizmo::EditorGizmo,
    snapping::{snap, Snapping},
    surfaces::{rest_on, turn_to, Surfaces},
    tools::{EditorHandles, EditorPivot},
    EditorViewport, EditorViewportCamera,
};

/// The shortest way a drag has to go before it moves something to the grid.
const SHORTEST_MOVE: f32 = 1e-4;
/// The coordinates of something that was snapped are rounded to one over this.
const ROUNDING: f64 = 1e5;
/// How many parts of a unit the place of something on a surface is rounded to.
const SURFACE_ROUNDING: f32 = 1e3;

/// The entity the handles are on. It is at the point the selection turns around.
#[derive(Component)]
pub(super) struct HandlePivot;

/// What is dragged by the handles now.
#[derive(Resource, Default)]
pub(crate) struct HandleDrag(pub(crate) Option<DraggedEntities>);

/// The entities that are dragged and where they were before.
pub(crate) struct DraggedEntities {
    pub(crate) mode: TransformGizmoMode,
    pub(crate) entities: Vec<DraggedEntity>,
    pub(crate) primary: Entity,
    /// Whether everything is back where it was until the button is released.
    pub(crate) is_canceled: bool,
    primary_position: Vec3,
    primary_up: Vec3,
    /// The entities and all that are below them.
    all: EntityHashSet,
    /// Where the pointer was when the drag began.
    pointer: Option<Vec2>,
    /// The last place of the primary entity on a surface, and how all were turned.
    rested: Option<(Vec3, Quat)>,
}

pub(crate) struct DraggedEntity {
    pub(crate) entity: Entity,
    pub(crate) start: Transform,
    position: Vec3,
    axes: Mat3,
    parent: ParentAxes,
    /// The corners of the bounds of it and all below it, as seen from its origin.
    corners: Vec<Vec3>,
}

/// The selected entities of the app that the handles can move.
#[derive(SystemParam)]
pub(super) struct MovableSelection<'w, 's> {
    selection: Res<'w, InspectorSelection>,
    also: Res<'w, InspectorAlsoSelected>,
    stand_ins: StandIns<'w, 's>,
    locked: LockedEntities<'w, 's>,
    movable: Query<'w, 's, (), (With<Transform>, With<GlobalTransform>)>,
    inspector_ui: Query<'w, 's, (), With<InspectorUi>>,
    parents: Query<'w, 's, &'static ChildOf>,
    transforms: Query<'w, 's, (&'static Transform, &'static GlobalTransform)>,
    helper: TransformHelper<'w, 's>,
    children: Query<'w, 's, &'static Children>,
    bounds: Query<
        'w,
        's,
        (
            &'static Aabb,
            &'static GlobalTransform,
            &'static InheritedVisibility,
        ),
    >,
}

impl MovableSelection<'_, '_> {
    /// The entities in the order they were chosen, the primary one last.
    pub(super) fn entities(&self) -> Vec<Entity> {
        self.also
            .all(&self.selection)
            .filter(|selected| selected.source == InspectorSource::Local)
            .filter(|selected| !self.locked.contains(selected.entity))
            .map(|selected| self.stand_ins.in_app(selected.entity))
            .filter(|entity| {
                self.movable.contains(*entity)
                    && !core::iter::once(*entity)
                        .chain(self.parents.iter_ancestors(*entity))
                        .any(|entity| self.inspector_ui.contains(entity))
            })
            .collect()
    }

    /// Those of `entities` that have no parent among them.
    pub(super) fn topmost(&self, entities: &[Entity]) -> Vec<Entity> {
        let all: EntityHashSet = entities.iter().copied().collect();
        entities
            .iter()
            .copied()
            .filter(|entity| {
                !self
                    .parents
                    .iter_ancestors(*entity)
                    .any(|parent| all.contains(&parent))
            })
            .collect()
    }

    /// Where `entity` is now, before transforms were propagated.
    fn global(&self, entity: Entity) -> Option<GlobalTransform> {
        let computed = self.helper.compute_global_transform(entity).ok();
        computed.or_else(|| Some(*self.transforms.get(entity).ok()?.1))
    }

    /// Where the handles go: to the primary entity, or between all of them.
    pub(super) fn pivot(&self, pivot: EditorPivot) -> Option<Transform> {
        let selected = self.entities();
        let primary = *selected.last()?;
        let global = self.global(primary)?;
        let translation = match pivot {
            EditorPivot::Primary => global.translation(),
            EditorPivot::Middle => {
                let (min, max) = self
                    .topmost(&selected)
                    .into_iter()
                    .filter_map(|entity| Some(self.global(entity)?.translation()))
                    .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(min, max), at| {
                        (min.min(at), max.max(at))
                    });
                (min + max) / 2.0
            }
        };
        let (_, rotation, _) = global.to_scale_rotation_translation();
        Some(Transform {
            translation,
            rotation,
            scale: self.transforms.get(primary).ok()?.0.scale.abs(),
        })
    }

    fn start_drag(&self, mode: TransformGizmoMode) -> Option<DraggedEntities> {
        let selected = self.entities();
        let primary = *selected.last()?;
        let primary_place = self.global(primary)?;
        let primary_position = primary_place.translation();
        let topmost = self.topmost(&selected);
        let all = topmost
            .iter()
            .flat_map(|entity| {
                core::iter::once(*entity).chain(self.children.iter_descendants(*entity))
            })
            .collect::<EntityHashSet>();
        let entities = topmost
            .into_iter()
            .filter_map(|entity| {
                let global = self.global(entity)?;
                let parent = self.parents.get(entity).ok();
                let parent = parent
                    .and_then(|parent| self.global(parent.0))
                    .unwrap_or_default();
                let axes = Mat3::from(global.affine().matrix3);
                let corners = core::iter::once(entity)
                    .chain(self.children.iter_descendants(entity))
                    .filter_map(|entity| self.bounds.get(entity).ok())
                    .filter(|(.., visibility)| visibility.get())
                    .flat_map(|(aabb, transform, _)| corners(aabb, transform))
                    .filter(|corner| corner.is_finite())
                    .map(|corner| corner - global.translation());
                Some(DraggedEntity {
                    entity,
                    start: *self.transforms.get(entity).ok()?.0,
                    position: global.translation(),
                    axes: Mat3::from_cols(
                        axes.x_axis.normalize_or_zero(),
                        axes.y_axis.normalize_or_zero(),
                        axes.z_axis.normalize_or_zero(),
                    ),
                    parent: ParentAxes::new(&parent).unwrap_or(ParentAxes::IDENTITY),
                    corners: corners.collect(),
                })
            })
            .collect();
        Some(DraggedEntities {
            mode,
            entities,
            primary,
            is_canceled: false,
            primary_position,
            primary_up: primary_place
                .affine()
                .transform_vector3(Vec3::Y)
                .normalize_or_zero(),
            all,
            pointer: None,
            rested: None,
        })
    }
}

/// The surface under the pointer of the viewport with the handles.
#[derive(SystemParam)]
pub(super) struct PointedSurface<'w, 's> {
    gizmo: Res<'w, EditorGizmo>,
    cameras: Query<'w, 's, &'static EditorViewportCamera>,
    pointers: Query<'w, 's, &'static PointerLocation, With<EditorViewport>>,
    surfaces: Surfaces<'w, 's>,
}

impl PointedSurface<'_, '_> {
    fn pointer(&self) -> Option<Vec2> {
        let camera = self.cameras.get(self.gizmo.camera?).ok()?;
        let location = self.pointers.get(camera.viewport).ok()?.location.as_ref()?;
        Some(location.position)
    }

    /// Where the primary entity of `dragged` rests on the surface and how all are turned. This is where
    /// it was last if there is no surface.
    fn rest(
        &mut self,
        dragged: &DraggedEntities,
        align: bool,
        step: Option<f32>,
    ) -> Option<(Vec3, Quat)> {
        let pointer = self.pointer();
        if dragged.rested.is_none() && pointer == dragged.pointer {
            return None;
        }
        let mut place = || {
            let camera = self.gizmo.camera?;
            let mut surface = self.surfaces.seen(camera, Some(pointer?), &dragged.all)?;
            surface.normal?;
            if let Some(step) = step {
                let at = Vec2::new(snap(surface.point.x, step), snap(surface.point.z, step));
                let surfaces = &mut self.surfaces;
                surface = surfaces.beside(surface, at, step, camera, &dragged.all);
            }
            let normal = surface.normal?;
            let turn = match align {
                true => turn_to(dragged.primary_up, normal),
                false => Quat::IDENTITY,
            };
            let place = rest_on(surface.point, normal, align, dragged.turned_corners(turn));
            Some(((place * SURFACE_ROUNDING).round() / SURFACE_ROUNDING, turn))
        };
        place().or(dragged.rested)
    }
}

/// Moves the selected entities along with the handles or the surface under the pointer, and the handles
/// to where the selection snaps. Escape brings everything back.
pub(super) fn drag_selection(
    state: Res<TransformGizmoState>,
    settings: Res<TransformGizmoSettings>,
    handles: Res<EditorHandles>,
    snapping: Snapping,
    mut keys: MessageReader<KeyboardInput>,
    mut drag: ResMut<HandleDrag>,
    mut surface: PointedSurface,
    mut entities: ParamSet<(
        MovableSelection,
        Query<&mut Transform>,
        Query<&mut Transform, With<HandlePivot>>,
    )>,
) {
    let is_escaped = keys
        .read()
        .any(|key| key.key_code == KeyCode::Escape && key.state.is_pressed());
    let handle = state.entity.filter(|_| state.active);
    let place = handle.and_then(|handle| entities.p2().get(handle).ok().copied());
    let (Some(handle), Some(mut pivot), Some(axis)) = (handle, place, state.axis) else {
        if drag.0.is_some() {
            drag.0 = None;
        }
        return;
    };
    let Some(dragged) = &mut drag.0 else {
        drag.0 = entities.p0().start_drag(settings.mode);
        if let Some(dragged) = &mut drag.0 {
            dragged.pointer = surface.pointer();
        }
        return;
    };
    let start = state.start_transform;
    let mut transforms = entities.p1();
    dragged.is_canceled |= is_escaped;
    if dragged.is_canceled {
        let starts = dragged.entities.iter();
        let starts = starts.map(|entity| (entity.entity, entity.start));
        for (entity, start) in starts.chain([(handle, start)]) {
            if let Ok(mut transform) = transforms.get_mut(entity) {
                transform.set_if_neq(start);
            }
        }
        return;
    }

    let is_moved = dragged.mode == TransformGizmoMode::Translate;
    let rested = if is_moved && snapping.is_on_surface() {
        surface.rest(dragged, snapping.is_aligned(), snapping.move_step())
    } else {
        None
    };
    if dragged.rested != rested {
        dragged.rested = rested;
    }
    if let Some((place, turn)) = rested {
        let offset = start.translation - dragged.primary_position;
        pivot.translation = place + turn * offset;
        pivot.rotation = (turn * start.rotation).normalize();
        if let Ok(mut transform) = transforms.get_mut(handle) {
            transform.set_if_neq(pivot);
        }
        for entity in &dragged.entities {
            if let Ok(mut transform) = transforms.get_mut(entity.entity) {
                let offset = entity.position - dragged.primary_position;
                let mut moved = entity.start;
                entity.shift(&mut moved, place + turn * offset - entity.position);
                entity.parent.turn(&mut moved, turn);
                entity.round(&mut moved);
                transform.set_if_neq(moved);
            }
        }
        return;
    }

    let is_snapped = match dragged.mode {
        TransformGizmoMode::Translate => {
            let moved = pivot.translation - start.translation;
            let step = snapping.move_step();
            let moved = match step {
                Some(step) => {
                    dragged.snapped_move(moved, axis, handles.space, start.rotation, step)
                }
                None => moved,
            };
            pivot.translation = start.translation + moved;
            pivot.rotation = start.rotation;
            step.is_some()
        }
        TransformGizmoMode::Rotate => snapping.turn_step().is_some(),
        TransformGizmoMode::Scale => {
            let step = snapping.scale_step();
            if let Some(step) = step {
                pivot.scale = snapped_scale(start.scale, pivot.scale, axis, step);
            }
            step.is_some()
        }
    };
    if let Ok(mut transform) = transforms.get_mut(handle) {
        transform.set_if_neq(pivot);
    }
    for entity in &dragged.entities {
        if let Ok(mut transform) = transforms.get_mut(entity.entity) {
            let is_primary = entity.entity == dragged.primary;
            let mut moved = entity.follow(&start, &pivot, dragged.mode, is_primary);
            if is_snapped {
                entity.round(&mut moved);
            }
            transform.set_if_neq(moved);
        }
    }
}

impl DraggedEntities {
    /// The corners of the bounds of all entities as seen from the primary one, after `turn`.
    fn turned_corners(&self, turn: Quat) -> impl Iterator<Item = Vec3> {
        self.entities.iter().flat_map(move |entity| {
            let turned = entity.parent.turn(&mut entity.start.clone(), turn);
            let offset = turn * (entity.position - self.primary_position);
            let corners = entity.corners.iter();
            corners.map(move |corner| offset + turned * *corner)
        })
    }

    /// Changes `moved` so that the primary entity gets to the grid of the world, or goes in steps
    /// along its own axes.
    fn snapped_move(
        &self,
        moved: Vec3,
        axis: TransformGizmoAxis,
        space: TransformGizmoSpace,
        rotation: Quat,
        step: f32,
    ) -> Vec3 {
        if moved.length() < SHORTEST_MOVE {
            return Vec3::ZERO;
        }
        let on_axis = match axis {
            TransformGizmoAxis::X => Vec3::X,
            TransformGizmoAxis::Y => Vec3::Y,
            TransformGizmoAxis::Z => Vec3::Z,
            TransformGizmoAxis::View => Vec3::ONE,
        };
        match space {
            TransformGizmoSpace::World => {
                let at = self.primary_position;
                on_axis * ((at + moved).map(|value| snap(value, step)) - at)
            }
            TransformGizmoSpace::Local => {
                let along = rotation.inverse() * moved;
                rotation * (on_axis * along.map(|value| snap(value, step)))
            }
        }
    }
}

/// The scale nearest to `scale` that is a multiple of `step`. A scale in all directions keeps the
/// proportions, and the longest one gets to the step.
fn snapped_scale(start: Vec3, scale: Vec3, axis: TransformGizmoAxis, step: f32) -> Vec3 {
    let nearest = |value| snap(value, step).max(step);
    if scale == start {
        return start;
    }
    match axis {
        TransformGizmoAxis::X => scale.with_x(nearest(scale.x)),
        TransformGizmoAxis::Y => scale.with_y(nearest(scale.y)),
        TransformGizmoAxis::Z => scale.with_z(nearest(scale.z)),
        TransformGizmoAxis::View => {
            let longest = start.max_element();
            if longest > 0.0 {
                start * (nearest(scale.max_element()) / longest)
            } else {
                Vec3::splat(nearest(scale.max_element()))
            }
        }
    }
}

impl DraggedEntity {
    /// Where the entity is after the handles went from `start` to `pivot`.
    fn follow(
        &self,
        start: &Transform,
        pivot: &Transform,
        mode: TransformGizmoMode,
        is_primary: bool,
    ) -> Transform {
        let mut transform = self.start;
        let center = start.translation;
        let offset = self.position - center;
        match mode {
            TransformGizmoMode::Translate => self.shift(&mut transform, pivot.translation - center),
            TransformGizmoMode::Rotate => {
                if pivot.rotation == start.rotation {
                    return transform;
                }
                let turn = (pivot.rotation * start.rotation.inverse()).normalize();
                self.shift(&mut transform, turn * offset - offset);
                turn_in(&mut transform, &self.parent.to_parent, turn);
            }
            TransformGizmoMode::Scale => {
                if pivot.scale == start.scale {
                    return transform;
                }
                if is_primary {
                    transform.scale = Vec3::from_array(core::array::from_fn(|axis| {
                        match pivot.scale[axis] == start.scale[axis] {
                            true => self.start.scale[axis],
                            false => pivot.scale[axis].copysign(self.start.scale[axis]),
                        }
                    }));
                }
                let factor = Vec3::from_array(core::array::from_fn(|axis| {
                    if start.scale[axis] > 0.0 {
                        pivot.scale[axis] / start.scale[axis]
                    } else {
                        1.0
                    }
                }));
                let stretch =
                    |value: Vec3| start.rotation * (factor * (start.rotation.inverse() * value));
                self.shift(&mut transform, stretch(offset) - offset);
                if !is_primary {
                    let length = |axis: Vec3| match axis == Vec3::ZERO {
                        true => 1.0,
                        false => stretch(axis).length(),
                    };
                    transform.scale *= Vec3::new(
                        length(self.axes.x_axis),
                        length(self.axes.y_axis),
                        length(self.axes.z_axis),
                    );
                }
            }
        }
        transform
    }

    /// Moves `transform` by a distance in the world.
    fn shift(&self, transform: &mut Transform, distance: Vec3) {
        let is_zero = distance.length() <= f32::EPSILON * self.position.length().max(1.0) * 4.0;
        if !is_zero {
            transform.translation += self.parent.to_parent * distance;
        }
    }

    /// Takes the error of the calculation from what was snapped, so that a scene is written with
    /// short numbers. Below a parent with a rotation or a scale there are none.
    fn round(&self, transform: &mut Transform) {
        let round = |value: Vec3, start: Vec3, digits: fn(f64) -> f64| {
            Vec3::from_array(core::array::from_fn(|axis| {
                match value[axis] == start[axis] {
                    true => value[axis],
                    false => {
                        let value = f64::from(value[axis]);
                        let digits = digits(value);
                        ((value * digits).round() / digits) as f32
                    }
                }
            }))
        };
        let to_parent = self.parent.to_parent;
        if to_parent.abs_diff_eq(Mat3::IDENTITY, 1e-6) {
            transform.translation =
                round(transform.translation, self.start.translation, |_| ROUNDING);
        }
        transform.scale = round(transform.scale, self.start.scale, digits_of_scale);
    }
}

/// Brings directions below a parent to the world and back.
#[derive(Clone, Copy)]
pub(crate) struct ParentAxes {
    to_world: Mat3,
    pub(crate) to_parent: Mat3,
}

impl ParentAxes {
    const IDENTITY: Self = Self {
        to_world: Mat3::IDENTITY,
        to_parent: Mat3::IDENTITY,
    };

    /// Returns `None` if `parent` has a scale of zero.
    pub(crate) fn new(parent: &GlobalTransform) -> Option<Self> {
        let to_world = Mat3::from(parent.affine().matrix3);
        let to_parent = to_world.try_inverse().filter(Mat3::is_finite)?;
        Some(Self {
            to_world,
            to_parent,
        })
    }

    /// Turns `transform` so that its up axis has the direction `up` in the world.
    pub(crate) fn turn_up(&self, transform: &mut Transform, up: Vec3) {
        let turn = turn_to(transform.rotation * Vec3::Y, self.to_parent * up);
        if turn != Quat::IDENTITY {
            transform.rotation = (turn * transform.rotation).normalize();
        }
    }

    /// Turns `transform` around its origin so that its up axis gets where `turn` brings it in the world.
    /// Returns what this does to offsets from its origin, which a stretched parent also bends.
    pub(crate) fn turn(&self, transform: &mut Transform, turn: Quat) -> Mat3 {
        if turn == Quat::IDENTITY {
            return Mat3::IDENTITY;
        }
        let start = transform.rotation;
        let up = self.to_world * (start * Vec3::Y);
        turn_in(transform, &self.to_parent, turn);
        self.turn_up(transform, turn * up);
        let turned = Mat3::from_quat(transform.rotation * start.inverse());
        self.to_world * turned * self.to_parent
    }
}

/// Turns `transform` around its origin by a rotation in the world.
fn turn_in(transform: &mut Transform, world_to_parent: &Mat3, turn: Quat) {
    if turn == Quat::IDENTITY {
        return;
    }
    let (axis, angle) = turn.to_axis_angle();
    let axis = (*world_to_parent * axis).normalize_or_zero();
    if axis != Vec3::ZERO {
        let angle = angle * world_to_parent.determinant().signum();
        let turn = Quat::from_axis_angle(axis, angle);
        transform.rotation = (turn * transform.rotation).normalize();
    }
}

/// What a scale is multiplied with before it is rounded. It is higher for small ones.
fn digits_of_scale(scale: f64) -> f64 {
    let mut digits = ROUNDING;
    while scale != 0.0 && (scale * digits).abs() < ROUNDING / 10.0 {
        digits *= 10.0;
    }
    digits
}
