use alloc::string::String;

use bevy_camera::{primitives::Aabb, visibility::RenderLayers, Projection};
use bevy_camera_controller::pan_orbit_camera::prelude::PanOrbitCamera;
use bevy_dev_tools::infinite_grid::InfiniteGrid;
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    entity::Entity,
    hierarchy::Children,
    name::Name,
    query::{With, Without},
    resource::Resource,
    system::{Commands, InRef, Query, Res, ResMut},
};
use bevy_feathers::{
    controls::{ButtonVariant, FeathersToolButton},
    display::caption,
};
use bevy_gizmos::transform_gizmo::{TransformGizmoMode, TransformGizmoSettings};
use bevy_inspector::{
    entity_tree::InspectorUi, operation_tooltip::operation_tooltip, InspectorSelection,
    InspectorSource, StandIns,
};
use bevy_math::Vec3;
use bevy_operations::{
    args::OperationArgs,
    operation::{AvailabilitySystem, Operation, OperationOutcome, OperationSystem, ReasonSystem},
    ui::RunOperation,
};
use bevy_scene::prelude::*;
use bevy_transform::components::{GlobalTransform, Transform};
use bevy_ui_widgets::popover::PopoverSide;

use super::{gizmo::EditorGizmo, EditorViewportCamera, GRID_LAYER};

/// Why the operations on the viewport are unavailable while there is none.
pub const NO_VIEWPORT: &str = "The viewport is not shown";

const NO_SELECTION: &str = "No entity with a transform is selected";

fn viewport_shown() -> AvailabilitySystem {
    AvailabilitySystem::new(
        |_: InRef<OperationArgs>, cameras: Query<(), With<EditorViewportCamera>>| {
            !cameras.is_empty()
        },
    )
}

fn viewport_not_shown() -> ReasonSystem {
    ReasonSystem::new(|_: InRef<OperationArgs>| Some(NO_VIEWPORT.into()))
}

fn selected(selection: &InspectorSelection, stand_ins: &StandIns) -> Option<Entity> {
    selection
        .0
        .as_ref()
        .filter(|selection| selection.source == InspectorSource::Local)
        .map(|selection| stand_ins.in_app(selection.entity))
}

/// Moves the camera of the viewport so that the selected entity and its descendants fill it. The
/// camera keeps its direction.
pub struct FrameSelection;

impl Operation for FrameSelection {
    const ID: &'static str = "editor.viewport.frame_selection";
    const LABEL: &'static str = "Frame Selection";
    const DESCRIPTION: &'static str = "Moves the camera so that the selected entity fills the view";

    fn system() -> OperationSystem {
        OperationSystem::new(frame_selection)
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>,
             cameras: Query<(), With<EditorViewportCamera>>,
             selection: Res<InspectorSelection>,
             stand_ins: StandIns,
             transforms: Query<(), With<GlobalTransform>>| {
                !cameras.is_empty()
                    && selected(&selection, &stand_ins)
                        .is_some_and(|entity| transforms.contains(entity))
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>,
             cameras: Query<(), With<EditorViewportCamera>>|
             -> Option<String> {
                Some(
                    if cameras.is_empty() {
                        NO_VIEWPORT
                    } else {
                        NO_SELECTION
                    }
                    .into(),
                )
            },
        ))
    }
}

/// The radius framed around an entity without bounds, such as a light.
const POINT_RADIUS: f32 = 1.0;
const FRAME_MARGIN: f32 = 1.2;

fn frame_selection(
    _: InRef<OperationArgs>,
    selection: Res<InspectorSelection>,
    stand_ins: StandIns,
    gizmo: Res<EditorGizmo>,
    bounds: Query<(&Aabb, &GlobalTransform)>,
    transforms: Query<&GlobalTransform>,
    children: Query<&Children>,
    mut cameras: Query<(
        Entity,
        &mut EditorViewportCamera,
        &mut PanOrbitCamera,
        &mut Transform,
        &Projection,
    )>,
) -> OperationOutcome {
    let Some(entity) = selected(&selection, &stand_ins) else {
        return OperationOutcome::Canceled;
    };
    let Ok(at) = transforms.get(entity) else {
        return OperationOutcome::Canceled;
    };
    let (min, max) = core::iter::once(entity)
        .chain(children.iter_descendants(entity))
        .filter_map(|entity| bounds.get(entity).ok())
        .flat_map(|(aabb, transform)| {
            (0..8).map(move |corner| {
                let sign = |bit: u32| if corner & bit == 0 { -1.0 } else { 1.0 };
                let offset = Vec3::new(sign(1), sign(2), sign(4)) * Vec3::from(aabb.half_extents);
                transform.transform_point(Vec3::from(aabb.center) + offset)
            })
        })
        .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(min, max), point| {
            (min.min(point), max.max(point))
        });
    let (center, radius) = if min.is_finite() && max.is_finite() {
        ((min + max) / 2.0, ((max - min).length() / 2.0).max(0.01))
    } else {
        (at.translation(), POINT_RADIUS)
    };
    let camera = gizmo
        .camera
        .filter(|camera| cameras.contains(*camera))
        .or_else(|| cameras.iter().next().map(|(camera, ..)| camera));
    let Some((_, mut camera, mut orbit, mut transform, projection)) =
        camera.and_then(|camera| cameras.get_mut(camera).ok())
    else {
        return OperationOutcome::Canceled;
    };
    let half_angle = match projection {
        Projection::Perspective(perspective) => {
            let vertical = perspective.fov / 2.0;
            let horizontal =
                bevy_math::ops::atan(bevy_math::ops::tan(vertical) * perspective.aspect_ratio);
            vertical.min(horizontal)
        }
        _ => core::f32::consts::FRAC_PI_8,
    };
    let distance = radius * FRAME_MARGIN / bevy_math::ops::sin(half_angle).max(0.01);
    transform.translation = center - *transform.forward() * distance;
    orbit.current_motion = Default::default();
    orbit.last_anchor_depth = -f64::from(distance);
    camera.moved = true;
    OperationOutcome::Finished
}

/// Whether the viewports show a grid on the ground.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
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

pub(super) fn sync_grid(
    settings: Res<EditorGrid>,
    cameras: Query<(), With<EditorViewportCamera>>,
    grids: Query<Entity, (With<InfiniteGrid>, With<InspectorUi>)>,
    mut commands: Commands,
) {
    let shown = settings.shown && !cameras.is_empty();
    if shown && grids.is_empty() {
        commands.spawn((
            Name::new("Editor Grid"),
            InfiniteGrid,
            InspectorUi,
            RenderLayers::layer(GRID_LAYER),
        ));
    } else if !shown {
        for grid in &grids {
            commands.entity(grid).despawn();
        }
    }
}

macro_rules! tool {
    ($(#[$doc:meta])* $name:ident, $id:literal, $label:literal, $description:literal, $mode:ident) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const ID: &'static str = $id;
            const LABEL: &'static str = $label;
            const DESCRIPTION: &'static str = $description;

            fn system() -> OperationSystem {
                OperationSystem::new(
                    |_: InRef<OperationArgs>, mut settings: ResMut<TransformGizmoSettings>| {
                        settings.mode = TransformGizmoMode::$mode;
                        OperationOutcome::Finished
                    },
                )
            }

            fn run_if() -> Option<AvailabilitySystem> {
                Some(viewport_shown())
            }

            fn unavailable_reason() -> Option<ReasonSystem> {
                Some(viewport_not_shown())
            }
        }
    };
}

tool!(
    /// Shows the handles that move the selected entity.
    MoveTool,
    "editor.tool.move",
    "Move",
    "Shows handles that move the selected entity",
    Translate
);
tool!(
    /// Shows the handles that rotate the selected entity.
    RotateTool,
    "editor.tool.rotate",
    "Rotate",
    "Shows handles that rotate the selected entity",
    Rotate
);
tool!(
    /// Shows the handles that scale the selected entity.
    ScaleTool,
    "editor.tool.scale",
    "Scale",
    "Shows handles that scale the selected entity",
    Scale
);

/// What makes a tool button of the editor look selected.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolButton {
    Mode(TransformGizmoMode),
    Grid,
}

impl Default for ToolButton {
    fn default() -> Self {
        Self::Mode(TransformGizmoMode::default())
    }
}

pub(super) fn tool_button<O: Operation>(button: ToolButton) -> impl Scene {
    let run = RunOperation::new::<O>();
    let text = match button {
        ToolButton::Mode(_) => O::LABEL,
        ToolButton::Grid => "Grid",
    };
    bsn! {
        @FeathersToolButton {
            @caption: bsn! { @caption(text) },
        }
        button
        run
        @operation_tooltip(PopoverSide::Bottom)
    }
}

pub(super) fn sync_tool_buttons(
    grid: Res<EditorGrid>,
    settings: Option<Res<TransformGizmoSettings>>,
    cameras: Query<(), With<EditorViewportCamera>>,
    mut buttons: Query<(&ToolButton, &mut ButtonVariant), Without<EditorViewportCamera>>,
) {
    for (button, mut variant) in &mut buttons {
        let selected = !cameras.is_empty()
            && match button {
                ToolButton::Mode(mode) => settings.as_ref().is_some_and(|s| s.mode == *mode),
                ToolButton::Grid => grid.shown,
            };
        variant.set_if_neq(ButtonVariant::selected(selected));
    }
}
