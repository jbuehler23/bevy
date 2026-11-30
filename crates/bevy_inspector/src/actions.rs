//! Editor actions for the inspector's time controls, mode, panels and overlay.
//!
//! [`InspectorPlugin`](crate::InspectorPlugin) registers the time and mode actions, and
//! [`InspectorOverlayPlugin`](crate::overlay::InspectorOverlayPlugin) registers the panel and
//! overlay actions. The toolbar's buttons and the Panel menu run them through `RunAction`.

use alloc::string::String;

use bevy_ecs::{
    change_detection::DetectChangesMut,
    system::{In, ResMut},
};
use bevy_editor_actions::{
    action_system, availability_system, ActionArgs, ActionParam, ActionResult, ActionSystem,
    ActionValueKind, AvailabilitySystem, EditorAction,
};
use bevy_log::warn;

use crate::{overlay, time_controls, InspectorMode};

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

const PANEL_KEY: &[ActionParam] = &[ActionParam::new(
    "key",
    ActionValueKind::String,
    "The key the panel is registered under",
)
.required()];

fn panel_args(key: impl Into<String>) -> ActionArgs {
    ActionArgs::new().with("key", key.into())
}

/// Opens the panel under the `key` argument, as [`OpenInspectorPanel`](overlay::OpenInspectorPanel)
/// does.
pub struct OpenPanel;

impl OpenPanel {
    /// The arguments that open the panel under `key`.
    pub fn args(key: impl Into<String>) -> ActionArgs {
        panel_args(key)
    }
}

impl EditorAction for OpenPanel {
    const ID: &'static str = "inspector.panel.open";
    const LABEL: &'static str = "Open Panel";
    const DESCRIPTION: &'static str = "Opens an inspector panel and makes it the active tab";
    const PARAMETERS: &'static [ActionParam] = PANEL_KEY;

    fn run() -> impl ActionSystem {
        action_system(overlay::open_panel)
    }
}

/// Closes the panel under the `key` argument, as
/// [`CloseInspectorPanel`](overlay::CloseInspectorPanel) does.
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
        action_system(overlay::close_panel)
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
        action_system(overlay::toggle_panel)
    }
}

/// Shows or hides the inspector overlay, spawning it the first time.
pub struct ToggleInspectorOverlay;

impl EditorAction for ToggleInspectorOverlay {
    const ID: &'static str = "inspector.overlay.toggle";
    const LABEL: &'static str = "Toggle Inspector";
    const DESCRIPTION: &'static str = "Shows or hides the inspector overlay";

    fn run() -> impl ActionSystem {
        action_system(overlay::toggle_overlay)
    }
}
