//! The steps that things are moved, turned and scaled in.

use alloc::format;

use bevy_app::App;
use bevy_ecs::{
    reflect::ReflectResource,
    resource::Resource,
    system::{InRef, Res, ResMut, SystemParam},
    world::World,
};
use bevy_input::{keyboard::KeyCode, ButtonInput};
use bevy_math::Vec3;
use bevy_operations::{
    args::OperationArgs,
    keys::KeyModifiers,
    operation::{
        AvailabilitySystem, Operation, OperationOutcome, OperationParam, OperationSystem,
        ReasonSystem,
    },
    palette::{OperationPaletteAppExt, PaletteEntry},
    run::OperationsAppExt,
};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
#[cfg(feature = "bevy_settings")]
use bevy_settings::{ReflectSettingsGroup, SettingsGroup};

use super::{
    operations::{viewport_not_shown, viewport_shown},
    tools::{move_label, scale_label, turn_label},
};
use crate::{EditorMenuAppExt, EditorMenuEntry, ScenePaneMenus};

/// The steps in which the handles of a viewport move, turn and scale, and in which something is placed.
///
/// Holding Ctrl during a drag turns [`enabled`](Self::enabled) the other way round, and holding Shift
/// does so for [`surface`](Self::surface).
///
/// It is saved between runs with the `bevy_settings` feature and `SettingsPlugin`.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Default, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "bevy_settings", derive(SettingsGroup))]
#[cfg_attr(feature = "bevy_settings", reflect(SettingsGroup))]
#[cfg_attr(
    feature = "bevy_settings",
    settings_group(group = "snapping", file = "editor")
)]
pub struct EditorSnapping {
    /// Whether the steps are used.
    pub enabled: bool,
    /// The distance between the lines of the grid things are moved to.
    pub move_step: f32,
    /// The step of a rotation in degrees.
    pub turn_step: f32,
    /// The step of a scale.
    pub scale_step: f32,
    /// Whether what the handles move follows the surface under the pointer.
    pub surface: bool,
    /// Whether something that is placed on a surface is turned so that its up axis is the normal.
    pub align: bool,
}

impl EditorSnapping {
    /// The steps the editor offers for moving.
    pub const MOVE_STEPS: [f32; 5] = [0.1, 0.25, 0.5, 1.0, 2.0];
    /// The steps the editor offers for turning, in degrees.
    pub const TURN_STEPS: [f32; 4] = [5.0, 15.0, 45.0, 90.0];
    /// The steps the editor offers for scaling.
    pub const SCALE_STEPS: [f32; 3] = [0.1, 0.25, 0.5];
}

impl Default for EditorSnapping {
    fn default() -> Self {
        Self {
            enabled: false,
            move_step: 0.5,
            turn_step: 15.0,
            scale_step: 0.1,
            surface: false,
            align: false,
        }
    }
}

/// The modifier keys that are held, which the inspector hides from the other systems in Edit mode.
#[derive(Resource, Default)]
pub(super) struct HeldModifiers(pub(super) KeyModifiers);

pub(super) fn read_modifiers(
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mut held: ResMut<HeldModifiers>,
) {
    let now = keys.map_or(KeyModifiers::NONE, |keys| KeyModifiers::held(&keys));
    if held.0 != now {
        held.0 = now;
    }
}

/// The steps that count at this moment.
#[derive(SystemParam)]
pub(super) struct Snapping<'w> {
    settings: Res<'w, EditorSnapping>,
    held: Res<'w, HeldModifiers>,
}

impl Snapping<'_> {
    fn step(&self, step: f32) -> Option<f32> {
        (self.settings.enabled != self.held.0.ctrl && is_step(step)).then_some(step)
    }

    pub(super) fn is_on_surface(&self) -> bool {
        self.settings.surface != self.held.0.shift
    }

    pub(super) fn is_aligned(&self) -> bool {
        self.settings.align
    }

    pub(super) fn move_step(&self) -> Option<f32> {
        self.step(self.settings.move_step)
    }

    pub(super) fn turn_step(&self) -> Option<f32> {
        self.step(self.settings.turn_step)
    }

    pub(super) fn scale_step(&self) -> Option<f32> {
        self.step(self.settings.scale_step)
    }
}

/// The point of the grid nearest to `point` at the same height, or `point` without snapping. Ctrl
/// counts only while something is dragged.
pub(crate) fn snap_on_ground(world: &World, point: Vec3, is_dragged: bool) -> Vec3 {
    let Some(settings) = world.get_resource::<EditorSnapping>() else {
        return point;
    };
    let held = world.get_resource::<HeldModifiers>();
    let is_reversed = is_dragged && held.is_some_and(|held| held.0.ctrl);
    let step = settings.move_step;
    if settings.enabled == is_reversed || !is_step(step) {
        return point;
    }
    Vec3::new(snap(point.x, step), point.y, snap(point.z, step))
}

/// Whether `step` is a distance something can be moved in. A saved one can be anything.
pub(super) fn is_step(step: f32) -> bool {
    step.is_finite() && step > 0.0
}

/// The multiple of `step` nearest to `value`.
pub(super) fn snap(value: f32, step: f32) -> f32 {
    let step = f64::from(step);
    let snapped = (f64::from(value) / step).round() * step;
    snapped as f32 + 0.0
}

macro_rules! toggle_operation {
    ($(#[$doc:meta])* $name:ident, $id:literal, $label:literal, $description:literal, $field:ident) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const ID: &'static str = $id;
            const LABEL: &'static str = $label;
            const DESCRIPTION: &'static str = $description;

            fn system() -> OperationSystem {
                OperationSystem::new(
                    |_: InRef<OperationArgs>, mut snapping: ResMut<EditorSnapping>| {
                        snapping.$field = !snapping.$field;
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

toggle_operation!(
    /// Turns [`EditorSnapping::enabled`] on or off.
    ToggleSnapping,
    "editor.snapping.toggle",
    "Toggle Snapping",
    "Moves, turns and scales in steps. Hold Ctrl while dragging for the opposite",
    enabled
);
toggle_operation!(
    /// Turns [`EditorSnapping::surface`] on or off.
    ToggleSurfaceSnapping,
    "editor.snapping.toggle_surface",
    "Snap to Surface",
    "Moves things over the surface under the pointer. Hold Shift while dragging for the opposite",
    surface
);
toggle_operation!(
    /// Turns [`EditorSnapping::align`] on or off.
    ToggleNormalAlignment,
    "editor.snapping.toggle_align",
    "Align to Normal",
    "Turns things that are placed on a surface so that they stand upright on it",
    align
);

macro_rules! step_operation {
    ($(#[$doc:meta])* $name:ident, $id:literal, $label:literal, $description:literal, $param:literal, $field:ident) => {
        $(#[$doc])*
        pub struct $name;

        impl $name {
            /// The arguments that choose `step`.
            pub fn args(step: f32) -> OperationArgs {
                OperationArgs::new().with("step", step)
            }
        }

        impl Operation for $name {
            const ID: &'static str = $id;
            const LABEL: &'static str = $label;
            const DESCRIPTION: &'static str = $description;
            const PARAMETERS: &'static [OperationParam] =
                &[OperationParam::new::<f32>("step", $param)];

            fn system() -> OperationSystem {
                OperationSystem::new(
                    |InRef(args): InRef<OperationArgs>, mut snapping: ResMut<EditorSnapping>| {
                        let step = *args.required::<f32>("step");
                        if !is_step(step) {
                            return OperationOutcome::Canceled;
                        }
                        snapping.$field = step;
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

step_operation!(
    /// Sets [`EditorSnapping::move_step`] to a number greater than zero.
    SetMoveStep,
    "editor.snapping.set_move_step",
    "Set Move Step",
    "Chooses the distance that things are moved in",
    "The distance in meters",
    move_step
);
step_operation!(
    /// Sets [`EditorSnapping::turn_step`] to a number greater than zero.
    SetTurnStep,
    "editor.snapping.set_turn_step",
    "Set Rotate Step",
    "Chooses the angle that things are turned in",
    "The angle in degrees",
    turn_step
);
step_operation!(
    /// Sets [`EditorSnapping::scale_step`] to a number greater than zero.
    SetScaleStep,
    "editor.snapping.set_scale_step",
    "Set Scale Step",
    "Chooses the step that things are scaled in",
    "The change of the scale",
    scale_step
);

pub(super) fn add_snapping(app: &mut App) {
    app.init_resource::<EditorSnapping>()
        .register_type::<EditorSnapping>()
        .init_resource::<HeldModifiers>()
        .register_operation::<ToggleSnapping>()
        .register_operation::<ToggleSurfaceSnapping>()
        .register_operation::<ToggleNormalAlignment>()
        .register_operation::<SetMoveStep>()
        .register_operation::<SetTurnStep>()
        .register_operation::<SetScaleStep>()
        .add_scene_pane_menu_entry(
            ScenePaneMenus::VIEW,
            EditorMenuEntry::operation::<ToggleSnapping>(),
        )
        .add_scene_pane_menu_entry(
            ScenePaneMenus::VIEW,
            EditorMenuEntry::operation::<ToggleSurfaceSnapping>(),
        )
        .add_scene_pane_menu_entry(
            ScenePaneMenus::VIEW,
            EditorMenuEntry::operation::<ToggleNormalAlignment>(),
        );
    for step in EditorSnapping::MOVE_STEPS {
        app.add_palette_entry(
            PaletteEntry::of::<SetMoveStep>(format!("Move Step: {}", move_label(step)))
                .with_args(SetMoveStep::args(step)),
        );
    }
    for step in EditorSnapping::TURN_STEPS {
        app.add_palette_entry(
            PaletteEntry::of::<SetTurnStep>(format!("Rotate Step: {}", turn_label(step)))
                .with_args(SetTurnStep::args(step)),
        );
    }
    for step in EditorSnapping::SCALE_STEPS {
        app.add_palette_entry(
            PaletteEntry::of::<SetScaleStep>(format!("Scale Step: {}", scale_label(step)))
                .with_args(SetScaleStep::args(step)),
        );
    }
    #[cfg(feature = "bevy_settings")]
    super::save_on_change::<EditorSnapping>(app);
}
