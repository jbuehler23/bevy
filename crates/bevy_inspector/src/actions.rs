//! Editor actions for the inspector's time controls, mode, panels and presentations.
//!
//! [`InspectorPlugin`](crate::InspectorPlugin) registers the time and mode actions, and
//! [`InspectorPresentationPlugin`](crate::presentation::InspectorPresentationPlugin) registers the
//! panel and presentation actions. The toolbar's buttons and the Panel and View menus run them
//! through `RunAction`.

use alloc::string::String;

use bevy_ecs::{
    change_detection::DetectChangesMut,
    entity::Entity,
    system::{In, ResMut},
};
use bevy_editor_actions::{
    action_system, availability_system, ActionArgs, ActionParam, ActionResult, ActionSystem,
    ActionValueKind, AvailabilitySystem, EditorAction,
};
use bevy_log::warn;

use crate::{dock, presentation, time_controls, InspectorMode};

/// Resumes paused virtual time. Does nothing while it runs.
pub struct PlayTime;

impl EditorAction for PlayTime {
    const ID: &'static str = "inspector.time.play";
    const LABEL: &'static str = "Play";
    const DESCRIPTION: &'static str = "Resumes paused virtual time";

    fn run() -> impl ActionSystem {
        action_system(time_controls::play)
    }
}

/// Pauses virtual time. Does nothing while it is paused.
pub struct PauseTime;

impl EditorAction for PauseTime {
    const ID: &'static str = "inspector.time.pause";
    const LABEL: &'static str = "Pause";
    const DESCRIPTION: &'static str = "Pauses virtual time";

    fn run() -> impl ActionSystem {
        action_system(time_controls::pause)
    }
}

/// Runs one frame of paused virtual time. Available only while virtual time is paused.
pub struct StepTime;

impl EditorAction for StepTime {
    const ID: &'static str = "inspector.time.step";
    const LABEL: &'static str = "Step";
    const DESCRIPTION: &'static str = "Runs one frame of paused virtual time";

    fn run() -> impl ActionSystem {
        action_system(time_controls::step)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(time_controls::step_available)
    }
}

/// Sets the [`InspectorMode`] from its `mode` argument, `"edit"` or `"preview"`.
pub struct SetInspectorMode;

impl SetInspectorMode {
    /// The arguments that set `mode`.
    pub fn args(mode: InspectorMode) -> ActionArgs {
        let name = match mode {
            InspectorMode::Edit => "edit",
            InspectorMode::Preview => "preview",
        };
        ActionArgs::new().with("mode", name)
    }
}

impl EditorAction for SetInspectorMode {
    const ID: &'static str = "inspector.mode.set";
    const LABEL: &'static str = "Set Mode";
    const DESCRIPTION: &'static str = "Switches the inspector between Edit and Preview";
    const PARAMETERS: &'static [ActionParam] =
        &[ActionParam::new("mode", ActionValueKind::String, "\"edit\" or \"preview\"").required()];

    fn run() -> impl ActionSystem {
        action_system(
            |In(args): In<ActionArgs>, mut mode: ResMut<InspectorMode>| {
                let new_mode = match args.get_str("mode") {
                    Some("edit") => InspectorMode::Edit,
                    Some("preview") => InspectorMode::Preview,
                    other => {
                        warn!("Unknown inspector mode {other:?}, expected \"edit\" or \"preview\"");
                        return ActionResult::Canceled;
                    }
                };
                if mode.set_if_neq(new_mode) {
                    ActionResult::Finished
                } else {
                    ActionResult::Canceled
                }
            },
        )
    }
}

const PANEL_KEY_PARAM: ActionParam = ActionParam::new(
    "key",
    ActionValueKind::String,
    "The key the panel is registered under",
)
.required();

const PANEL_KEY: &[ActionParam] = &[PANEL_KEY_PARAM];

fn panel_args(key: impl Into<String>) -> ActionArgs {
    ActionArgs::new().with("key", key.into())
}

/// Opens the panel under the `key` argument, as [`OpenInspectorPanel`](dock::OpenInspectorPanel)
/// does, in the dock group given by the optional `group` argument.
pub struct OpenPanel;

impl OpenPanel {
    /// The arguments that open the panel under `key`.
    pub fn args(key: impl Into<String>) -> ActionArgs {
        panel_args(key)
    }

    /// The arguments that open the panel under `key` in the dock group `group`.
    pub fn args_in_group(key: impl Into<String>, group: Entity) -> ActionArgs {
        panel_args(key).with("group", group)
    }
}

impl EditorAction for OpenPanel {
    const ID: &'static str = "inspector.panel.open";
    const LABEL: &'static str = "Open Panel";
    const DESCRIPTION: &'static str = "Opens an inspector panel and makes it the active tab";
    const PARAMETERS: &'static [ActionParam] = &[
        PANEL_KEY_PARAM,
        ActionParam::new(
            "group",
            ActionValueKind::Entity,
            "The dock group to show the panel in",
        ),
    ];

    fn run() -> impl ActionSystem {
        action_system(dock::open_panel)
    }
}

/// Closes the panel under the `key` argument, as
/// [`CloseInspectorPanel`](dock::CloseInspectorPanel) does.
pub struct ClosePanel;

impl ClosePanel {
    /// The arguments that close the panel under `key`.
    pub fn args(key: impl Into<String>) -> ActionArgs {
        panel_args(key)
    }
}

impl EditorAction for ClosePanel {
    const ID: &'static str = "inspector.panel.close";
    const LABEL: &'static str = "Close Panel";
    const DESCRIPTION: &'static str = "Closes an inspector panel";
    const PARAMETERS: &'static [ActionParam] = PANEL_KEY;

    fn run() -> impl ActionSystem {
        action_system(dock::close_panel)
    }
}

/// Opens the panel under the `key` argument if it is closed, and closes it otherwise.
pub struct TogglePanel;

impl TogglePanel {
    /// The arguments that toggle the panel under `key`.
    pub fn args(key: impl Into<String>) -> ActionArgs {
        panel_args(key)
    }
}

impl EditorAction for TogglePanel {
    const ID: &'static str = "inspector.panel.toggle";
    const LABEL: &'static str = "Toggle Panel";
    const DESCRIPTION: &'static str = "Opens a closed inspector panel or closes an open one";
    const PARAMETERS: &'static [ActionParam] = PANEL_KEY;

    fn run() -> impl ActionSystem {
        action_system(dock::toggle_panel)
    }
}

/// Shows or hides the [current presentation](presentation::CurrentPresentation) of the
/// inspector, spawning it when it is not spawned. Canceled when no presentation is registered
/// under its key.
pub struct ToggleInspector;

impl EditorAction for ToggleInspector {
    const ID: &'static str = "inspector.toggle";
    const LABEL: &'static str = "Toggle Inspector";
    const DESCRIPTION: &'static str = "Shows or hides the inspector";

    fn run() -> impl ActionSystem {
        action_system(presentation::toggle_presentation)
    }
}

/// Makes the presentation registered under the `key` argument the current one.
///
/// The spawned presentation is despawned and its dock layout kept. If it was shown, the new one is
/// spawned in the same frame. Canceled when `key` is not registered or is already current.
pub struct SetPresentation;

impl SetPresentation {
    /// The arguments that switch to the presentation under `key`.
    pub fn args(key: impl Into<String>) -> ActionArgs {
        ActionArgs::new().with("key", key.into())
    }
}

impl EditorAction for SetPresentation {
    const ID: &'static str = "inspector.presentation.set";
    const LABEL: &'static str = "Set Presentation";
    const DESCRIPTION: &'static str = "Switches how the inspector presents its panels";
    const PARAMETERS: &'static [ActionParam] = &[ActionParam::new(
        "key",
        ActionValueKind::String,
        "The key the presentation is registered under",
    )
    .required()];

    fn run() -> impl ActionSystem {
        action_system(presentation::set_presentation)
    }
}
