//! Moves everything that is selected together when the handles are dragged.

use alloc::vec::Vec;

use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    entity::{Entity, EntityHashSet},
    hierarchy::ChildOf,
    query::With,
    resource::Resource,
    system::{ParamSet, Query, Res, ResMut, SystemParam},
};
use bevy_gizmos::transform_gizmo::{
    TransformGizmoAxis, TransformGizmoMode, TransformGizmoSettings, TransformGizmoSpace,
    TransformGizmoState,
};
use bevy_inspector::{
    entity_tree::InspectorUi, InspectorAlsoSelected, InspectorSelection, InspectorSource,
    LockedEntities, StandIns,
};
use bevy_math::{Mat3, Quat, Vec3};
use bevy_transform::{
    components::{GlobalTransform, Transform},
    helper::TransformHelper,
};

use super::{
    snapping::{snap, Snapping},
    tools::{EditorHandles, EditorPivot},
};

/// The shortest way a drag has to go before it moves something to the grid.
const SHORTEST_MOVE: f32 = 1e-4;
/// The coordinates of something that was snapped are rounded to one over this.
const ROUNDING: f64 = 1e5;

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
    primary_position: Vec3,
}

pub(crate) struct DraggedEntity {
    pub(crate) entity: Entity,
    pub(crate) start: Transform,
    position: Vec3,
    axes: Mat3,
    world_to_parent: Mat3,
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
        let primary_position = self.global(primary)?.translation();
        let entities = self
            .topmost(&selected)
            .into_iter()
            .filter_map(|entity| {
                let global = self.global(entity)?;
                let parent = self.parents.get(entity).ok();
                let parent = parent
                    .and_then(|parent| self.global(parent.0))
                    .unwrap_or_default();
                let axes = Mat3::from(global.affine().matrix3);
                Some(DraggedEntity {
                    entity,
                    start: *self.transforms.get(entity).ok()?.0,
                    position: global.translation(),
                    axes: Mat3::from_cols(
                        axes.x_axis.normalize_or_zero(),
                        axes.y_axis.normalize_or_zero(),
                        axes.z_axis.normalize_or_zero(),
                    ),
                    world_to_parent: Mat3::from(parent.affine().matrix3)
                        .try_inverse()
                        .filter(Mat3::is_finite)
                        .unwrap_or(Mat3::IDENTITY),
                })
            })
            .collect();
        Some(DraggedEntities {
            mode,
            entities,
            primary,
            primary_position,
        })
    }
}

/// Moves the selected entities along with the handles, and the handles to where the selection snaps.
pub(super) fn drag_selection(
    state: Res<TransformGizmoState>,
    settings: Res<TransformGizmoSettings>,
    handles: Res<EditorHandles>,
    snapping: Snapping,
    mut drag: ResMut<HandleDrag>,
    mut entities: ParamSet<(
        MovableSelection,
        Query<&mut Transform>,
        Query<&mut Transform, With<HandlePivot>>,
    )>,
) {
    let handle = state.entity.filter(|_| state.active);
    let place = handle.and_then(|handle| entities.p2().get(handle).ok().copied());
    let (Some(handle), Some(mut pivot), Some(axis)) = (handle, place, state.axis) else {
        if drag.0.is_some() {
            drag.0 = None;
        }
        return;
    };
    let Some(dragged) = &drag.0 else {
        drag.0 = entities.p0().start_drag(settings.mode);
        return;
    };
    let start = state.start_transform;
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
    let mut transforms = entities.p1();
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
                let (axis, angle) = turn.to_axis_angle();
                let axis = (self.world_to_parent * axis).normalize_or_zero();
                if axis != Vec3::ZERO {
                    let angle = angle * self.world_to_parent.determinant().signum();
                    let turn = Quat::from_axis_angle(axis, angle);
                    transform.rotation = (turn * transform.rotation).normalize();
                }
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
            transform.translation += self.world_to_parent * distance;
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
        if self.world_to_parent.abs_diff_eq(Mat3::IDENTITY, 1e-6) {
            transform.translation =
                round(transform.translation, self.start.translation, |_| ROUNDING);
        }
        transform.scale = round(transform.scale, self.start.scale, digits_of_scale);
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
