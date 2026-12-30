use alloc::string::String;

use bevy_camera::{
    primitives::Aabb,
    visibility::{InheritedVisibility, RenderLayers},
    Camera, Projection,
};
use bevy_camera_controller::pan_orbit_camera::prelude::PanOrbitCamera;
use bevy_dev_tools::infinite_grid::{InfiniteGrid, InfiniteGridSettings};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    hierarchy::{ChildOf, Children},
    name::Name,
    query::{With, Without},
    reflect::ReflectResource,
    resource::Resource,
    system::{Commands, InRef, Query, Res, ResMut, SystemParam},
};
use bevy_inspector::{
    entity_tree::InspectorUi, InspectorAlsoSelected, InspectorSelection, InspectorSource, StandIns,
};
use bevy_math::Vec3;
use bevy_operations::{
    args::OperationArgs,
    operation::{AvailabilitySystem, Operation, OperationOutcome, OperationSystem, ReasonSystem},
};
use bevy_reflect::{std_traits::ReflectDefault, Reflect};
#[cfg(feature = "bevy_settings")]
use bevy_settings::{ReflectSettingsGroup, SettingsGroup};
use bevy_transform::components::{GlobalTransform, Transform};

use super::{
    bounds::corners,
    gizmo::EditorGizmo,
    snapping::{is_step, EditorSnapping},
    EditorViewportCamera, GRID_LAYER,
};

/// Why the operations on the viewport are unavailable while there is none.
pub const NO_VIEWPORT: &str = "The viewport is not shown";

const NO_SELECTION: &str = "No entity with a transform is selected";
const NOTHING_DRAWN: &str = "Nothing is drawn in the scene";

pub(super) fn viewport_shown() -> AvailabilitySystem {
    AvailabilitySystem::new(
        |_: InRef<OperationArgs>, cameras: Query<(), With<EditorViewportCamera>>| {
            !cameras.is_empty()
        },
    )
}

pub(super) fn viewport_not_shown() -> ReasonSystem {
    ReasonSystem::new(|_: InRef<OperationArgs>| Some(NO_VIEWPORT.into()))
}

/// The selected entities of the app with a transform, or everything that is drawn if nothing is
/// selected.
#[derive(SystemParam)]
struct Framed<'w, 's> {
    selection: Res<'w, InspectorSelection>,
    also: Res<'w, InspectorAlsoSelected>,
    stand_ins: StandIns<'w, 's>,
    transforms: Query<'w, 's, &'static GlobalTransform>,
    bounds: Query<'w, 's, (&'static Aabb, &'static GlobalTransform)>,
    drawn:
        Query<'w, 's, (Entity, &'static InheritedVisibility), (With<Aabb>, Without<InspectorUi>)>,
    children: Query<'w, 's, &'static Children>,
    parents: Query<'w, 's, &'static ChildOf>,
    inspector_ui: Query<'w, 's, (), With<InspectorUi>>,
}

impl Framed<'_, '_> {
    fn is_empty(&self) -> bool {
        match self.selection.0 {
            Some(_) => self.selected().next().is_none(),
            None => self.all().next().is_none(),
        }
    }

    fn selected(&self) -> impl Iterator<Item = (Entity, &GlobalTransform)> {
        self.also
            .all(&self.selection)
            .filter(|selected| selected.source == InspectorSource::Local)
            .map(|selected| self.stand_ins.in_app(selected.entity))
            .filter_map(|entity| Some((entity, self.transforms.get(entity).ok()?)))
    }

    fn all(&self) -> impl Iterator<Item = Entity> {
        self.drawn
            .iter()
            .filter(|(entity, visibility)| {
                let mut parents = self.parents.iter_ancestors(*entity);
                visibility.get() && !parents.any(|parent| self.inspector_ui.contains(parent))
            })
            .map(|(entity, _)| entity)
    }

    fn bounds_of(&self, entities: impl Iterator<Item = Entity>) -> Option<(Vec3, Vec3)> {
        let (min, max) = entities
            .filter_map(|entity| self.bounds.get(entity).ok())
            .flat_map(|(aabb, transform)| corners(aabb, transform))
            .filter(|corner| corner.is_finite())
            .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(min, max), point| {
                (min.min(point), max.max(point))
            });
        (min.is_finite() && max.is_finite()).then_some((min, max))
    }

    /// The middle and the radius of what is framed.
    fn sphere(&self) -> Option<(Vec3, f32)> {
        let (min, max) = match self.selection.0 {
            Some(_) => self
                .selected()
                .map(|(entity, at)| {
                    let below = self.children.iter_descendants(entity);
                    self.bounds_of(core::iter::once(entity).chain(below))
                        .unwrap_or_else(|| {
                            let half = Vec3::splat(POINT_RADIUS / 3.0_f32.sqrt());
                            (at.translation() - half, at.translation() + half)
                        })
                })
                .reduce(|(min, max), (other_min, other_max)| {
                    (min.min(other_min), max.max(other_max))
                })?,
            None => self.bounds_of(self.all())?,
        };
        Some(((min + max) / 2.0, (max - min).length() / 2.0))
    }
}

/// Moves the camera of the viewport so that the selected entities and their descendants fill it, or
/// the whole scene if nothing is selected. The camera keeps its direction.
pub struct FrameSelection;

impl Operation for FrameSelection {
    const ID: &'static str = "editor.viewport.frame_selection";
    const LABEL: &'static str = "Frame Selection";
    const DESCRIPTION: &'static str =
        "Moves the camera so that the selected entities fill the view, or the whole scene";

    fn system() -> OperationSystem {
        OperationSystem::new(frame_selection)
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>,
             cameras: Query<(), With<EditorViewportCamera>>,
             framed: Framed| { !cameras.is_empty() && !framed.is_empty() },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>,
             cameras: Query<(), With<EditorViewportCamera>>,
             selection: Res<InspectorSelection>|
             -> Option<String> {
                let reason = match selection.0 {
                    _ if cameras.is_empty() => NO_VIEWPORT,
                    Some(_) => NO_SELECTION,
                    None => NOTHING_DRAWN,
                };
                Some(reason.into())
            },
        ))
    }
}

/// The radius framed around an entity without bounds, such as a light.
const POINT_RADIUS: f32 = 1.0;
/// The camera gets no nearer than this allows.
const SMALLEST_RADIUS: f32 = 1e-3;
const FRAME_MARGIN: f32 = 1.2;

fn frame_selection(
    _: InRef<OperationArgs>,
    framed: Framed,
    gizmo: Res<EditorGizmo>,
    mut cameras: Query<(
        Entity,
        &mut EditorViewportCamera,
        &mut PanOrbitCamera,
        &mut Transform,
        &mut Projection,
    )>,
) -> OperationOutcome {
    let Some((center, radius)) = framed.sphere() else {
        return OperationOutcome::Canceled;
    };
    let camera = gizmo
        .camera
        .filter(|camera| cameras.contains(*camera))
        .or_else(|| cameras.iter().next().map(|(camera, ..)| camera));
    let Some((_, mut camera, mut orbit, mut transform, mut projection)) =
        camera.and_then(|camera| cameras.get_mut(camera).ok())
    else {
        return OperationOutcome::Canceled;
    };
    let (half_angle, far) = match &*projection {
        Projection::Perspective(perspective) => {
            let vertical = perspective.fov / 2.0;
            let horizontal =
                bevy_math::ops::atan(bevy_math::ops::tan(vertical) * perspective.aspect_ratio);
            (vertical.min(horizontal), perspective.far)
        }
        _ => (core::f32::consts::FRAC_PI_8, f32::INFINITY),
    };
    let radius = radius.max(SMALLEST_RADIUS);
    let distance = radius * FRAME_MARGIN / bevy_math::ops::sin(half_angle).max(0.01);
    let farthest = (distance + radius) * 2.0;
    if farthest > far
        && let Projection::Perspective(perspective) = &mut *projection
    {
        perspective.far = farthest;
    }
    transform.translation = center - *transform.forward() * distance;
    orbit.current_motion = Default::default();
    orbit.last_anchor_depth = -f64::from(distance);
    camera.moved = true;
    OperationOutcome::Finished
}

/// Whether the viewports show a grid on the ground.
///
/// It is saved between runs with the `bevy_settings` feature and `SettingsPlugin`.
#[derive(Resource, Reflect, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Resource, Default, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "bevy_settings", derive(SettingsGroup))]
#[cfg_attr(feature = "bevy_settings", reflect(SettingsGroup))]
#[cfg_attr(
    feature = "bevy_settings",
    settings_group(group = "grid", file = "editor")
)]
pub struct EditorGrid {
    /// Shows the grid when `true`, the default.
    pub shown: bool,
}

impl Default for EditorGrid {
    fn default() -> Self {
        Self { shown: true }
    }
}

/// Shows or hides the grid of the viewports, see [`EditorGrid`].
pub struct ToggleGrid;

impl Operation for ToggleGrid {
    const ID: &'static str = "editor.viewport.toggle_grid";
    const LABEL: &'static str = "Toggle Grid";
    const DESCRIPTION: &'static str = "Shows or hides the grid on the ground";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, mut grid: ResMut<EditorGrid>| {
            grid.shown = !grid.shown;
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(viewport_shown())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(viewport_not_shown())
    }
}

/// The smallest size of a cell of the grid straight below the camera, in logical pixels.
const SMALLEST_CELL: f32 = 8.0;
/// How many cells of the grid are between two of its bold lines.
const CELLS_PER_LINE: f32 = 10.0;

/// The distance between two lines of the grid: `step`, or a multiple of it where the lines would be
/// too close to tell apart.
pub(super) fn grid_cell(step: f32, pixels_per_unit: f32) -> f32 {
    let mut cell = step;
    while cell * pixels_per_unit < SMALLEST_CELL && cell < f32::MAX / CELLS_PER_LINE {
        cell *= CELLS_PER_LINE;
    }
    cell
}

/// The scale of a grid with cells of the step for moving, or larger ones for a camera from which they
/// would be too small. `zoom` is the vertical scale of its projection, `place` is where it is and
/// `height` is the size of its picture in pixels.
pub(crate) fn grid_scale(snapping: &EditorSnapping, camera: Option<(f32, Vec3, f32)>) -> f32 {
    let pixels_per_unit = camera
        .map(|(zoom, place, height)| zoom * height / 2.0 / place.y.abs().max(f32::EPSILON))
        .filter(|pixels| pixels.is_finite() && *pixels > 0.0)
        .unwrap_or(f32::MAX);
    let step = match is_step(snapping.move_step) {
        true => snapping.move_step,
        false => EditorSnapping::default().move_step,
    };
    1.0 / grid_cell(step, pixels_per_unit)
}

/// The grid that the viewports show.
#[derive(Component)]
pub(super) struct ViewportGrid;

pub(super) fn sync_grid(
    settings: Res<EditorGrid>,
    snapping: Res<EditorSnapping>,
    gizmo: Res<EditorGizmo>,
    cameras: Query<(&Camera, &GlobalTransform), With<EditorViewportCamera>>,
    mut grids: Query<(Entity, &mut InfiniteGridSettings), With<ViewportGrid>>,
    mut commands: Commands,
) {
    let shown = settings.shown && !cameras.is_empty();
    if !shown {
        for (grid, _) in &grids {
            commands.entity(grid).despawn();
        }
        return;
    }
    let camera = gizmo.camera.and_then(|camera| cameras.get(camera).ok());
    let camera = camera
        .or_else(|| cameras.iter().next())
        .and_then(|(camera, transform)| {
            let size = camera.logical_viewport_size()?;
            let zoom = camera.clip_from_view().y_axis.y;
            Some((zoom, transform.translation(), size.y))
        });
    let scale = grid_scale(&snapping, camera);
    if grids.is_empty() {
        commands.spawn((
            Name::new("Editor Grid"),
            ViewportGrid,
            InfiniteGrid,
            InfiniteGridSettings {
                scale,
                ..Default::default()
            },
            InspectorUi,
            RenderLayers::layer(GRID_LAYER),
        ));
    }
    for (_, mut grid) in &mut grids {
        if grid.scale != scale {
            grid.scale = scale;
        }
    }
}
