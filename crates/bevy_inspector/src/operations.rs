//! Operations for the inspector's time controls, mode, entities, components, panels and
//! presentations, and the context menus that run them.
//!
//! [`InspectorPlugin`](crate::InspectorPlugin) registers the time, mode, entity and component
//! operations and the context menus [`ENTITY_CONTEXT`], [`COMPONENT_CONTEXT`] and
//! [`RELATIONSHIPS_CONTEXT`], and
//! [`InspectorPresentationPlugin`](crate::presentation::InspectorPresentationPlugin) registers the
//! panel, layout, key binding and presentation operations and the context menu [`PANEL_CONTEXT`]. The toolbar's buttons,
//! the Panel and View menus and the context menus run them through `RunOperation`.
//!
//! The entity operations take an `entity` of the world the inspector runs in. Rows of entities read
//! from a remote app have no context menu.

use alloc::string::String;

use bevy_app::App;
use bevy_ecs::{
    change_detection::DetectChangesMut,
    entity::Entity,
    system::{In, Res, ResMut},
};
use bevy_log::warn;
use bevy_operations::{
    availability_system, operation_system, reason_system, AvailabilitySystem, Operation,
    OperationArgs, OperationContextMenuAppExt, OperationMenuEntry, OperationParam, OperationResult,
    OperationSystem, OperationUndo, OperationValueKind, OperationsAppExt, ReasonSystem,
};
use bevy_ui_widgets::DockEdge;

use crate::{
    details_panel::{
        all_collapse_available, all_collapse_unavailable_reason, component_collapse_available,
        component_collapse_blocker, set_all_collapsed, set_component_collapsed, DetailsCollapsed,
        DetailsIndex, DetailsPanelSync,
    },
    dock::{self, edge_name},
    entity_tree, palette, presentation, time_controls, InspectorMode,
};

/// The context menu of a row of the entity tree. Its target argument is `entity`.
pub const ENTITY_CONTEXT: &str = "inspector.entity";
/// The context menu of a panel's tab. Its target argument is `key`, the panel's key.
pub const PANEL_CONTEXT: &str = "inspector.panel";
/// The context menu of a component in the details panel. Its target argument is `component`,
/// the component's type path.
pub const COMPONENT_CONTEXT: &str = "inspector.component";
/// The context menu of the Relationships card of the details panel. Its target argument is
/// `component`, the card's key.
pub const RELATIONSHIPS_CONTEXT: &str = "inspector.component.relationships";

/// Resumes paused virtual time, raising a relative speed of zero to normal speed. Does nothing
/// while it runs.
pub struct PlayTime;

impl Operation for PlayTime {
    const ID: &'static str = "inspector.time.play";
    const LABEL: &'static str = "Play";
    const DESCRIPTION: &'static str = "Resumes paused virtual time";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(time_controls::play)
    }
}

/// Pauses virtual time. Does nothing while it is paused or its relative speed is zero.
pub struct PauseTime;

impl Operation for PauseTime {
    const ID: &'static str = "inspector.time.pause";
    const LABEL: &'static str = "Pause";
    const DESCRIPTION: &'static str = "Pauses virtual time";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(time_controls::pause)
    }
}

/// Runs one frame of paused virtual time. Available only while virtual time is paused or its
/// relative speed is zero.
pub struct StepTime;

impl Operation for StepTime {
    const ID: &'static str = "inspector.time.step";
    const LABEL: &'static str = "Step";
    const DESCRIPTION: &'static str = "Runs one frame of paused virtual time";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(time_controls::step)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(time_controls::step_available)
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(time_controls::step_unavailable_reason)
    }
}

/// Sets the [`InspectorMode`] from its `mode` argument, `"edit"` or `"preview"`.
pub struct SetInspectorMode;

impl SetInspectorMode {
    /// The arguments that set `mode`.
    pub fn args(mode: InspectorMode) -> OperationArgs {
        let name = match mode {
            InspectorMode::Edit => "edit",
            InspectorMode::Preview => "preview",
        };
        OperationArgs::new().with("mode", name)
    }
}

impl Operation for SetInspectorMode {
    const ID: &'static str = "inspector.mode.set";
    const LABEL: &'static str = "Set Mode";
    const DESCRIPTION: &'static str = "Switches the inspector between Edit and Preview";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new(
        "mode",
        OperationValueKind::String,
        "\"edit\" or \"preview\"",
    )
    .required()];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(
            |In(args): In<OperationArgs>, mut mode: ResMut<InspectorMode>| {
                let new_mode = match args.get_str("mode") {
                    Some("edit") => InspectorMode::Edit,
                    Some("preview") => InspectorMode::Preview,
                    other => {
                        warn!("Unknown inspector mode {other:?}, expected \"edit\" or \"preview\"");
                        return OperationResult::Canceled;
                    }
                };
                if mode.set_if_neq(new_mode) {
                    OperationResult::Finished
                } else {
                    OperationResult::Canceled
                }
            },
        )
    }
}

const PANEL_KEY_PARAM: OperationParam = OperationParam::new(
    "key",
    OperationValueKind::String,
    "The key the panel is registered under",
)
.required();

const PANEL_KEY: &[OperationParam] = &[PANEL_KEY_PARAM];

fn panel_args(key: impl Into<String>) -> OperationArgs {
    OperationArgs::new().with("key", key.into())
}

/// Opens the panel under the `key` argument, as [`OpenInspectorPanel`](dock::OpenInspectorPanel)
/// does, in the dock group given by the optional `group` argument. Unavailable when `group` is
/// not a group of an [`InspectorDock`](dock::InspectorDock).
pub struct OpenPanel;

impl OpenPanel {
    /// The arguments that open the panel under `key`.
    pub fn args(key: impl Into<String>) -> OperationArgs {
        panel_args(key)
    }

    /// The arguments that open the panel under `key` in the dock group `group`.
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
        OperationParam::new(
            "group",
            OperationValueKind::Entity,
            "The dock group to show the panel in",
        ),
    ];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(dock::open_panel)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(dock::open_panel_available)
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(dock::open_panel_unavailable_reason)
    }
}

/// Closes the panel under the `key` argument, as
/// [`CloseInspectorPanel`](dock::CloseInspectorPanel) does.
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
    const PARAMETERS: &'static [OperationParam] = PANEL_KEY;
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(dock::close_panel)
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
    const PARAMETERS: &'static [OperationParam] = PANEL_KEY;
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(dock::toggle_panel)
    }
}

/// Shows or hides the [current presentation](presentation::CurrentPresentation) of the
/// inspector, spawning it when it is not spawned. Canceled when no presentation is registered
/// under its key.
pub struct ToggleInspector;

impl Operation for ToggleInspector {
    const ID: &'static str = "inspector.toggle";
    const LABEL: &'static str = "Toggle Inspector";
    const DESCRIPTION: &'static str = "Shows or hides the inspector";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(presentation::toggle_presentation)
    }
}

/// Opens the command palette, a search box that lists the operations and runs the chosen one,
/// or closes it when it is open. Available while an inspector presentation is shown.
pub struct ToggleCommandPalette;

impl Operation for ToggleCommandPalette {
    const ID: &'static str = "inspector.palette.toggle";
    const LABEL: &'static str = "Command Palette";
    const DESCRIPTION: &'static str = "Searches the operations and runs one";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(palette::toggle_palette)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(palette::palette_available)
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(palette::palette_unavailable_reason)
    }
}

/// Makes the presentation registered under the `key` argument the current one.
///
/// The spawned presentation is despawned and its dock layout kept. If it was shown, the new one is
/// spawned in the same frame. Canceled when `key` is not registered or is already current.
pub struct SetPresentation;

impl SetPresentation {
    /// The arguments that switch to the presentation under `key`.
    pub fn args(key: impl Into<String>) -> OperationArgs {
        OperationArgs::new().with("key", key.into())
    }
}

impl Operation for SetPresentation {
    const ID: &'static str = "inspector.presentation.set";
    const LABEL: &'static str = "Set Presentation";
    const DESCRIPTION: &'static str = "Switches how the inspector presents its panels";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new(
        "key",
        OperationValueKind::String,
        "The key the presentation is registered under",
    )
    .required()];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(presentation::set_presentation)
    }
}

/// Restores the default layout of the [current presentation](presentation::CurrentPresentation)
/// and opens every closed panel. Another presentation's layout is kept.
pub struct ResetLayout;

impl Operation for ResetLayout {
    const ID: &'static str = "inspector.layout.reset";
    const LABEL: &'static str = "Reset Layout";
    const DESCRIPTION: &'static str = "Restores the default panel layout and opens every panel";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(presentation::reset_layout)
    }
}

/// Restores the default key bindings of the [`OperationKeymap`](bevy_operations::OperationKeymap).
pub struct ResetKeyBindings;

impl Operation for ResetKeyBindings {
    const ID: &'static str = "inspector.keys.reset";
    const LABEL: &'static str = "Reset Keybindings";
    const DESCRIPTION: &'static str = "Restores the default key bindings";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(
            |In(_): In<OperationArgs>, mut keymap: ResMut<bevy_operations::OperationKeymap>| {
                keymap.reset();
                OperationResult::Finished
            },
        )
    }
}

const ENTITY_PARAM: &[OperationParam] = &[OperationParam::new(
    "entity",
    OperationValueKind::Entity,
    "An entity of the world the inspector runs in",
)
.required()];

/// Selects the entity of the `entity` argument and scrolls its row into view. Unavailable when it
/// does not exist or is already selected.
pub struct SelectEntity;

impl Operation for SelectEntity {
    const ID: &'static str = "inspector.entity.select";
    const LABEL: &'static str = "Select";
    const DESCRIPTION: &'static str = "Selects an entity in the inspector";
    const PARAMETERS: &'static [OperationParam] = ENTITY_PARAM;
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(entity_tree::select_entity)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(entity_tree::select_available)
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(entity_tree::select_unavailable_reason)
    }
}

/// Hides the entity of the `entity` argument, or shows it when it is hidden, as its eye in the
/// entity tree does. Unavailable when it has no `Visibility`.
pub struct ToggleEntityVisibility;

impl Operation for ToggleEntityVisibility {
    const ID: &'static str = "inspector.entity.visibility.toggle";
    const LABEL: &'static str = "Toggle Visibility";
    const DESCRIPTION: &'static str = "Hides a visible entity or shows a hidden one";
    const PARAMETERS: &'static [OperationParam] = ENTITY_PARAM;
    const UNDO: OperationUndo = OperationUndo::Recorded;

    fn run() -> impl OperationSystem {
        operation_system(entity_tree::toggle_entity_visibility)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(entity_tree::toggle_visibility_available)
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(entity_tree::toggle_visibility_unavailable_reason)
    }
}

/// Expands the entity tree row of the entity of the `entity` argument and every row below it.
/// Unavailable when the row has no rows below it.
pub struct ExpandEntityRows;

impl Operation for ExpandEntityRows {
    const ID: &'static str = "inspector.tree.expand_all";
    const LABEL: &'static str = "Expand All";
    const DESCRIPTION: &'static str = "Expands an entity's row and every row below it";
    const PARAMETERS: &'static [OperationParam] = ENTITY_PARAM;
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(entity_tree::expand_subtree)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(entity_tree::expand_subtree_available)
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(entity_tree::expand_subtree_unavailable_reason)
    }
}

/// Collapses the entity tree row of the entity of the `entity` argument and every row below it.
/// Unavailable when the row has no rows below it or none of them is expanded.
pub struct CollapseEntityRows;

impl Operation for CollapseEntityRows {
    const ID: &'static str = "inspector.tree.collapse_all";
    const LABEL: &'static str = "Collapse All";
    const DESCRIPTION: &'static str = "Collapses an entity's row and every row below it";
    const PARAMETERS: &'static [OperationParam] = ENTITY_PARAM;
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(entity_tree::collapse_subtree)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(entity_tree::collapse_subtree_available)
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(entity_tree::collapse_subtree_unavailable_reason)
    }
}

const COMPONENT_PARAM: &[OperationParam] = &[OperationParam::new(
    "component",
    OperationValueKind::String,
    "The type path of a component the details panel shows",
)
.required()];

/// Collapses the fields of the component of the `component` argument in the details panel.
/// Unavailable when they are collapsed.
pub struct CollapseComponent;

impl Operation for CollapseComponent {
    const ID: &'static str = "inspector.details.collapse";
    const LABEL: &'static str = "Collapse";
    const DESCRIPTION: &'static str = "Hides the fields of a component in the details panel";
    const PARAMETERS: &'static [OperationParam] = COMPONENT_PARAM;
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(
            |In(args): In<OperationArgs>,
             mut collapsed: ResMut<DetailsCollapsed>,
             mut sync: ResMut<DetailsPanelSync>| {
                set_component_collapsed(&args, true, &mut collapsed, &mut sync)
            },
        )
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(
            |In(args): In<OperationArgs>, collapsed: Res<DetailsCollapsed>| {
                component_collapse_available(&args, true, &collapsed)
            },
        )
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(
            |In(args): In<OperationArgs>, collapsed: Res<DetailsCollapsed>| {
                component_collapse_blocker(&args, true, &collapsed).map(Into::into)
            },
        )
    }
}

/// Expands the fields of the component of the `component` argument in the details panel.
/// Unavailable when they are expanded.
pub struct ExpandComponent;

impl Operation for ExpandComponent {
    const ID: &'static str = "inspector.details.expand";
    const LABEL: &'static str = "Expand";
    const DESCRIPTION: &'static str = "Shows the fields of a component in the details panel";
    const PARAMETERS: &'static [OperationParam] = COMPONENT_PARAM;
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(
            |In(args): In<OperationArgs>,
             mut collapsed: ResMut<DetailsCollapsed>,
             mut sync: ResMut<DetailsPanelSync>| {
                set_component_collapsed(&args, false, &mut collapsed, &mut sync)
            },
        )
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(
            |In(args): In<OperationArgs>, collapsed: Res<DetailsCollapsed>| {
                component_collapse_available(&args, false, &collapsed)
            },
        )
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(
            |In(args): In<OperationArgs>, collapsed: Res<DetailsCollapsed>| {
                component_collapse_blocker(&args, false, &collapsed).map(Into::into)
            },
        )
    }
}

/// Collapses the fields of every component the details panel shows. Unavailable when they are
/// all collapsed.
pub struct CollapseAllComponents;

impl Operation for CollapseAllComponents {
    const ID: &'static str = "inspector.details.collapse_all";
    const LABEL: &'static str = "Collapse All";
    const DESCRIPTION: &'static str = "Hides the fields of every component in the details panel";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(
            |In(_): In<OperationArgs>,
             index: Res<DetailsIndex>,
             mut collapsed: ResMut<DetailsCollapsed>,
             mut sync: ResMut<DetailsPanelSync>| {
                set_all_collapsed(true, &index, &mut collapsed, &mut sync)
            },
        )
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(
            |_: In<OperationArgs>, index: Res<DetailsIndex>, collapsed: Res<DetailsCollapsed>| {
                all_collapse_available(true, &index, &collapsed)
            },
        )
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|_: In<OperationArgs>, index: Res<DetailsIndex>| {
            Some(all_collapse_unavailable_reason(true, &index))
        })
    }
}

/// Expands the fields of every component the details panel shows. Unavailable when they are all
/// expanded.
pub struct ExpandAllComponents;

impl Operation for ExpandAllComponents {
    const ID: &'static str = "inspector.details.expand_all";
    const LABEL: &'static str = "Expand All";
    const DESCRIPTION: &'static str = "Shows the fields of every component in the details panel";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(
            |In(_): In<OperationArgs>,
             index: Res<DetailsIndex>,
             mut collapsed: ResMut<DetailsCollapsed>,
             mut sync: ResMut<DetailsPanelSync>| {
                set_all_collapsed(false, &index, &mut collapsed, &mut sync)
            },
        )
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(
            |_: In<OperationArgs>, index: Res<DetailsIndex>, collapsed: Res<DetailsCollapsed>| {
                all_collapse_available(false, &index, &collapsed)
            },
        )
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|_: In<OperationArgs>, index: Res<DetailsIndex>| {
            Some(all_collapse_unavailable_reason(false, &index))
        })
    }
}

/// Moves the open panel under the `key` argument to the group at the dock edge of the
/// `placement` argument, as for a panel placed at that edge with
/// [`InspectorPanelPlacement::Edge`](crate::InspectorPanelPlacement::Edge). Unavailable when it
/// is closed or already there.
pub struct MovePanel;

impl MovePanel {
    /// The arguments that move the panel under `key` to the group at `edge` of the dock.
    pub fn args(key: impl Into<String>, edge: DockEdge) -> OperationArgs {
        panel_args(key).with("placement", edge_name(edge))
    }
}

impl Operation for MovePanel {
    const ID: &'static str = "inspector.panel.move";
    const LABEL: &'static str = "Move Panel";
    const DESCRIPTION: &'static str =
        "Moves an inspector panel to the group at an edge of the dock";
    const PARAMETERS: &'static [OperationParam] = &[
        PANEL_KEY_PARAM,
        OperationParam::new(
            "placement",
            OperationValueKind::String,
            "\"left\", \"right\", \"top\" or \"bottom\"",
        )
        .required(),
    ];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(dock::move_panel)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(dock::move_panel_available)
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(dock::move_panel_unavailable_reason)
    }
}

/// Registers the entity and component operations and their context menus.
pub(crate) fn register_inspector_operations(app: &mut App) {
    app.register_operation::<SelectEntity>()
        .register_operation::<ToggleEntityVisibility>()
        .register_operation::<ExpandEntityRows>()
        .register_operation::<CollapseEntityRows>()
        .register_operation::<CollapseComponent>()
        .register_operation::<ExpandComponent>()
        .register_operation::<CollapseAllComponents>()
        .register_operation::<ExpandAllComponents>()
        .add_context_menu_entry(
            ENTITY_CONTEXT,
            OperationMenuEntry::operation::<SelectEntity>(),
        )
        .add_context_menu_entry(
            ENTITY_CONTEXT,
            OperationMenuEntry::operation::<ToggleEntityVisibility>(),
        )
        .add_context_menu_entry(ENTITY_CONTEXT, OperationMenuEntry::Separator)
        .add_context_menu_entry(
            ENTITY_CONTEXT,
            OperationMenuEntry::operation::<ExpandEntityRows>(),
        )
        .add_context_menu_entry(
            ENTITY_CONTEXT,
            OperationMenuEntry::operation::<CollapseEntityRows>(),
        );
    for context in [COMPONENT_CONTEXT, RELATIONSHIPS_CONTEXT] {
        app.add_context_menu_entry(
            context,
            OperationMenuEntry::operation::<CollapseComponent>(),
        )
        .add_context_menu_entry(context, OperationMenuEntry::operation::<ExpandComponent>())
        .add_context_menu_entry(context, OperationMenuEntry::Separator)
        .add_context_menu_entry(
            context,
            OperationMenuEntry::operation::<CollapseAllComponents>(),
        )
        .add_context_menu_entry(
            context,
            OperationMenuEntry::operation::<ExpandAllComponents>(),
        );
    }
}

/// Adds the entries of the context menu of a panel's tab.
pub(crate) fn add_panel_context_menu(app: &mut App) {
    let move_to = |label: &str, edge| {
        OperationMenuEntry::operation::<MovePanel>()
            .with_args(OperationArgs::new().with("placement", edge_name(edge)))
            .with_label(label)
    };
    app.add_context_menu_entry(
        PANEL_CONTEXT,
        OperationMenuEntry::operation::<ClosePanel>().with_label("Close"),
    )
    .add_context_menu_entry(
        PANEL_CONTEXT,
        OperationMenuEntry::submenu(
            "Move To",
            [
                move_to("Left", DockEdge::Left),
                move_to("Right", DockEdge::Right),
                move_to("Bottom", DockEdge::Bottom),
            ],
        ),
    );
}
