//! Operations for the inspector's time controls, mode, panels and presentations.
//!
//! [`InspectorPlugin`](crate::InspectorPlugin) registers the time and mode operations, and
//! [`InspectorOverlayPlugin`](crate::overlay::InspectorOverlayPlugin) registers the others and
//! their default key bindings.

use alloc::string::String;

use bevy_app::App;
use bevy_ecs::{
    change_detection::DetectChangesMut,
    entity::Entity,
    system::{InRef, Res, ResMut},
};
use bevy_operations::{
    args::OperationArgs,
    keys::OperationKeymap,
    menu::{OperationContextMenuAppExt, OperationMenuEntry},
    operation::{
        AvailabilitySystem, Operation, OperationOutcome, OperationParam, OperationSystem,
        ReasonSystem,
    },
    run::OperationsAppExt,
};
use bevy_time::{Time, Virtual};

use crate::{
    details_panel::{
        AddItem, CopyTypePath, MoveItem, RemoveItem, COMPONENT_CONTEXT_MENU, ITEM_CONTEXT_MENU,
        REMOTE_COMPONENT_CONTEXT_MENU,
    },
    overlay::{self, InspectorPresentation, InspectorPresentations, OverlayToggle},
    palette,
    time_controls::{apply_time_control, is_paused, FrameStep, TimeControl},
    InspectorMode,
};

pub(crate) fn register_inspector_operations(app: &mut App) {
    app.register_operation::<PlayTime>()
        .register_operation::<PauseTime>()
        .register_operation::<StepTime>()
        .register_operation::<SetInspectorMode>()
        .register_operation::<CopyTypePath>()
        .register_operation::<AddItem>()
        .register_operation::<RemoveItem>()
        .register_operation::<MoveItem>()
        .add_context_menu_entry(ITEM_CONTEXT_MENU, move_item("Move Up", -1))
        .add_context_menu_entry(ITEM_CONTEXT_MENU, move_item("Move Down", 1))
        .add_context_menu_entry(ITEM_CONTEXT_MENU, OperationMenuEntry::Separator)
        .add_context_menu_entry(
            ITEM_CONTEXT_MENU,
            OperationMenuEntry::operation::<RemoveItem>(),
        )
        .add_context_menu_entry(
            COMPONENT_CONTEXT_MENU,
            OperationMenuEntry::operation::<CopyTypePath>(),
        )
        .add_context_menu_entry(
            REMOTE_COMPONENT_CONTEXT_MENU,
            OperationMenuEntry::operation::<CopyTypePath>(),
        );
}

fn move_item(label: &str, by: i64) -> OperationMenuEntry {
    OperationMenuEntry::operation::<MoveItem>()
        .with_args(OperationArgs::new().with("by", by))
        .with_label(label)
}

pub(crate) fn register_overlay_operations(app: &mut App) {
    app.register_operation::<ToggleInspector>()
        .register_operation::<SetPresentation>()
        .register_operation::<OpenPanel>()
        .register_operation::<ClosePanel>()
        .register_operation::<TogglePanel>()
        .register_operation::<ResetLayout>()
        .register_operation::<ResetKeyBindings>()
        .register_operation::<ToggleCommandPalette>();
}

fn finished(done: bool) -> OperationOutcome {
    match done {
        true => OperationOutcome::Finished,
        false => OperationOutcome::Canceled,
    }
}

fn time_control_system(control: TimeControl) -> OperationSystem {
    OperationSystem::new(
        move |_: InRef<OperationArgs>,
              time: Option<ResMut<Time<Virtual>>>,
              step: Option<ResMut<FrameStep>>| {
            finished(
                time.map(|time| apply_time_control(control, time, step))
                    .is_some(),
            )
        },
    )
}

fn has_virtual_time() -> AvailabilitySystem {
    AvailabilitySystem::new(
        |_: InRef<OperationArgs>, time: Option<Res<Time<Virtual>>>| time.is_some(),
    )
}

const NO_TIME: &str = "The app has no virtual time";

fn no_virtual_time() -> ReasonSystem {
    ReasonSystem::new(|_: InRef<OperationArgs>| Some(NO_TIME.into()))
}

/// Resumes paused virtual time, raising a relative speed of zero to normal speed. Does nothing
/// while it runs.
pub struct PlayTime;

impl Operation for PlayTime {
    const ID: &'static str = "inspector.time.play";
    const LABEL: &'static str = "Play";
    const DESCRIPTION: &'static str = "Resumes paused virtual time";

    fn system() -> OperationSystem {
        time_control_system(TimeControl::Play)
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(has_virtual_time())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_virtual_time())
    }
}

/// Pauses virtual time. Does nothing while it is paused or its relative speed is zero.
pub struct PauseTime;

impl Operation for PauseTime {
    const ID: &'static str = "inspector.time.pause";
    const LABEL: &'static str = "Pause";
    const DESCRIPTION: &'static str = "Pauses virtual time";

    fn system() -> OperationSystem {
        time_control_system(TimeControl::Pause)
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(has_virtual_time())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_virtual_time())
    }
}

/// Runs one frame of paused virtual time. Available only while virtual time is paused or its
/// relative speed is zero.
pub struct StepTime;

impl Operation for StepTime {
    const ID: &'static str = "inspector.time.step";
    const LABEL: &'static str = "Step";
    const DESCRIPTION: &'static str = "Runs one frame of paused virtual time";

    fn system() -> OperationSystem {
        time_control_system(TimeControl::Step)
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>,
             time: Option<Res<Time<Virtual>>>,
             step: Option<Res<FrameStep>>| {
                time.is_some_and(|time| is_paused(&time, step.as_deref()))
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>, time: Option<Res<Time<Virtual>>>| {
                Some(match time {
                    Some(_) => "Time is not paused".into(),
                    None => NO_TIME.into(),
                })
            },
        ))
    }
}

/// Sets the [`InspectorMode`] to its `mode` argument.
pub struct SetInspectorMode;

impl SetInspectorMode {
    /// The arguments that set `mode`.
    pub fn args(mode: InspectorMode) -> OperationArgs {
        OperationArgs::new().with("mode", mode)
    }
}

impl Operation for SetInspectorMode {
    const ID: &'static str = "inspector.mode.set";
    const LABEL: &'static str = "Set Mode";
    const DESCRIPTION: &'static str = "Switches the inspector between Edit and Preview";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<InspectorMode>(
        "mode",
        "The mode to switch to",
    )];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>, mut mode: ResMut<InspectorMode>| {
                finished(mode.set_if_neq(*args.required::<InspectorMode>("mode")))
            },
        )
    }
}

const PANEL_KEY_PARAM: OperationParam =
    OperationParam::new::<String>("key", "The key the panel is registered under");

fn panel_args(key: impl Into<String>) -> OperationArgs {
    OperationArgs::new().with("key", key.into())
}

/// Opens the panel under the `key` argument and makes its tab active, in the dock group given by
/// the optional `group` argument. Unavailable when no panel is registered under `key` or `group`
/// is not a group of the overlay's dock.
pub struct OpenPanel;

impl OpenPanel {
    /// The arguments that open the panel under `key`.
    pub fn args(key: impl Into<String>) -> OperationArgs {
        panel_args(key)
    }

    /// The arguments that open the panel under `key` in the dock group `group`, an entity with a
    /// [`DockNodeBinding`](bevy_ui_widgets::DockNodeBinding).
    pub fn args_in_group(key: impl Into<String>, group: Entity) -> OperationArgs {
        panel_args(key).with("group", group)
    }
}

impl Operation for OpenPanel {
    const ID: &'static str = "inspector.panel.open";
    const LABEL: &'static str = "Open Panel";
    const DESCRIPTION: &'static str = "Opens an inspector panel and makes it the active tab";
    const PARAMETERS: &'static [OperationParam] = &[
        PANEL_KEY_PARAM,
        OperationParam::new::<Entity>("group", "The dock group to show the panel in").optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(overlay::open_panel)
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(overlay::open_panel_available))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(overlay::open_panel_unavailable_reason))
    }
}

/// Closes the panel under the `key` argument. It stays closed until it is opened again.
pub struct ClosePanel;

impl ClosePanel {
    /// The arguments that close the panel under `key`.
    pub fn args(key: impl Into<String>) -> OperationArgs {
        panel_args(key)
    }
}

impl Operation for ClosePanel {
    const ID: &'static str = "inspector.panel.close";
    const LABEL: &'static str = "Close Panel";
    const DESCRIPTION: &'static str = "Closes an inspector panel";
    const PARAMETERS: &'static [OperationParam] = &[PANEL_KEY_PARAM];

    fn system() -> OperationSystem {
        OperationSystem::new(overlay::close_panel)
    }
}

/// Opens the panel under the `key` argument if it is closed, and closes it otherwise.
pub struct TogglePanel;

impl TogglePanel {
    /// The arguments that toggle the panel under `key`.
    pub fn args(key: impl Into<String>) -> OperationArgs {
        panel_args(key)
    }
}

impl Operation for TogglePanel {
    const ID: &'static str = "inspector.panel.toggle";
    const LABEL: &'static str = "Toggle Panel";
    const DESCRIPTION: &'static str = "Opens a closed inspector panel or closes an open one";
    const PARAMETERS: &'static [OperationParam] = &[PANEL_KEY_PARAM];

    fn system() -> OperationSystem {
        OperationSystem::new(overlay::toggle_panel)
    }
}

/// Shows or hides the inspector overlay, spawning it the first time.
pub struct ToggleInspector;

impl Operation for ToggleInspector {
    const ID: &'static str = "inspector.toggle";
    const LABEL: &'static str = "Toggle Inspector";
    const DESCRIPTION: &'static str = "Shows or hides the inspector";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, mut overlay: OverlayToggle| {
            overlay.toggle();
            OperationOutcome::Finished
        })
    }
}

/// Opens the command palette, a search box that lists the operations and runs the chosen one,
/// or closes it when it is open. Available while the inspector overlay is shown.
pub struct ToggleCommandPalette;

impl Operation for ToggleCommandPalette {
    const ID: &'static str = "inspector.palette.toggle";
    const LABEL: &'static str = "Command Palette";
    const DESCRIPTION: &'static str = "Searches the operations and runs one";

    fn system() -> OperationSystem {
        OperationSystem::new(palette::toggle_palette)
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(palette::palette_available))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some("The inspector is hidden".into())
        }))
    }
}

/// Sets the [`InspectorPresentation`] to the one with the `key` argument, see
/// [`InspectorPresentation::key`]. Canceled when it is already shown or `key` is not registered.
pub struct SetPresentation;

impl SetPresentation {
    /// The arguments that switch to `presentation`.
    pub fn args(presentation: InspectorPresentation) -> OperationArgs {
        OperationArgs::new().with("key", String::from(presentation.key()))
    }
}

impl Operation for SetPresentation {
    const ID: &'static str = "inspector.presentation.set";
    const LABEL: &'static str = "Set Presentation";
    const DESCRIPTION: &'static str = "Switches how the inspector presents its panels";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<String>(
        "key",
        "The key of the presentation, such as \"docked\" or \"floating\"",
    )];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>,
             presentations: Res<InspectorPresentations>,
             mut current: ResMut<InspectorPresentation>| {
                finished(
                    presentations
                        .find(args.required::<String>("key"))
                        .is_some_and(|presentation| current.set_if_neq(presentation)),
                )
            },
        )
    }
}

/// Restores the default layout of the overlay's dock and opens every closed panel.
pub struct ResetLayout;

impl Operation for ResetLayout {
    const ID: &'static str = "inspector.layout.reset";
    const LABEL: &'static str = "Reset Layout";
    const DESCRIPTION: &'static str = "Restores the default panel layout and opens every panel";

    fn system() -> OperationSystem {
        OperationSystem::new(overlay::reset_layout)
    }
}

/// Restores the default key bindings of the [`OperationKeymap`].
pub struct ResetKeyBindings;

impl Operation for ResetKeyBindings {
    const ID: &'static str = "inspector.keys.reset";
    const LABEL: &'static str = "Reset Key Bindings";
    const DESCRIPTION: &'static str = "Restores the default key bindings";

    fn system() -> OperationSystem {
        OperationSystem::new(
            |_: InRef<OperationArgs>, mut keymap: ResMut<OperationKeymap>| {
                keymap.reset();
                OperationOutcome::Finished
            },
        )
    }
}
