//! The tools over the viewport and the buttons for them.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::App;
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    entity::Entity,
    hierarchy::Children,
    query::{Has, With},
    resource::Resource,
    system::{Commands, InRef, Query, Res, ResMut},
};
use bevy_feathers::{
    controls::{
        ButtonVariant, FeathersMenu, FeathersMenuDivider, FeathersMenuItemCheckbox,
        FeathersMenuPopup, FeathersMenuToolButton, FeathersToolButton,
    },
    display::caption,
};
use bevy_gizmos::transform_gizmo::{TransformGizmoMode, TransformGizmoSpace};
use bevy_inspector::operation_tooltip::{
    described_tooltip, menu_item_tooltip, operation_tooltip, TooltipParts,
};
use bevy_operations::{
    args::OperationArgs,
    operation::{
        AvailabilitySystem, Operation, OperationOutcome, OperationParam, OperationSystem,
        ReasonSystem,
    },
    palette::{OperationPaletteAppExt, PaletteEntry},
    run::OperationsAppExt,
    ui::RunOperation,
};
use bevy_reflect::Reflect;
use bevy_scene::prelude::*;
use bevy_text::{LineBreak, TextLayout};
use bevy_ui::{widget::Text, Checked};
use bevy_ui_widgets::popover::PopoverSide;

use super::{
    markers::{EditorMarkers, ToggleMarkers},
    operations::{viewport_not_shown, viewport_shown, EditorGrid, ToggleGrid},
    snapping::{EditorSnapping, SetMoveStep, SetScaleStep, SetTurnStep, ToggleSnapping},
    EditorViewportCamera,
};
use crate::{EditorShellAppExt, HeaderBreakpoint, ScenePaneTool, ScenePaneTools};

/// The width of the scene pane header from which on each tool has a button of its own.
const WIDE_HEADER: f32 = 720.0;

/// The width of the scene pane header from which on there is a button for the markers. It is always in
/// the View menu.
const MARKERS_HEADER: f32 = 520.0;

/// What a drag in a viewport does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum EditorTool {
    /// It selects. There are no handles.
    Select,
    /// The handles move the selected entities.
    #[default]
    Move,
    /// The handles rotate the selected entities.
    Rotate,
    /// The handles scale the selected entities.
    Scale,
}

impl EditorTool {
    pub(super) fn mode(self) -> Option<TransformGizmoMode> {
        match self {
            Self::Select => None,
            Self::Move => Some(TransformGizmoMode::Translate),
            Self::Rotate => Some(TransformGizmoMode::Rotate),
            Self::Scale => Some(TransformGizmoMode::Scale),
        }
    }
}

/// The point that several selected entities turn around and are scaled from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum EditorPivot {
    /// The origin of the primary entity, the one that was selected last.
    #[default]
    Primary,
    /// The middle of the origins of the selected entities.
    Middle,
}

/// The handles in the viewports of the editor.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub struct EditorHandles {
    /// What the handles do.
    pub tool: EditorTool,
    /// Whether they follow the axes of the world or those of the primary entity.
    pub space: TransformGizmoSpace,
    /// Where they are when several entities are selected.
    pub pivot: EditorPivot,
}

macro_rules! tool {
    ($(#[$doc:meta])* $name:ident, $id:literal, $label:literal, $description:literal, $tool:ident) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const ID: &'static str = $id;
            const LABEL: &'static str = $label;
            const DESCRIPTION: &'static str = $description;

            fn system() -> OperationSystem {
                OperationSystem::new(
                    |_: InRef<OperationArgs>, mut handles: ResMut<EditorHandles>| {
                        handles.tool = EditorTool::$tool;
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
    /// Shows no handles, so that a drag always selects.
    SelectTool,
    "editor.tool.select",
    "Select",
    "Hides the handles, for selecting only",
    Select
);
tool!(
    /// Shows the handles that move the selected entities.
    MoveTool,
    "editor.tool.move",
    "Move",
    "Shows handles that move the selected entities",
    Move
);
tool!(
    /// Shows the handles that rotate the selected entities.
    RotateTool,
    "editor.tool.rotate",
    "Rotate",
    "Shows handles that rotate the selected entities",
    Rotate
);
tool!(
    /// Shows the handles that scale the selected entities.
    ScaleTool,
    "editor.tool.scale",
    "Scale",
    "Shows handles that scale the selected entities",
    Scale
);

/// Lines the handles up with the world or with the primary entity.
pub struct SetTransformSpace;

impl SetTransformSpace {
    /// The arguments that choose `space`.
    pub fn args(space: TransformGizmoSpace) -> OperationArgs {
        OperationArgs::new().with("space", space)
    }
}

impl Operation for SetTransformSpace {
    const ID: &'static str = "editor.tool.set_space";
    const LABEL: &'static str = "Set Transform Space";
    const DESCRIPTION: &'static str =
        "Lines the handles up with the world or with the selected entity";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<TransformGizmoSpace>(
        "space",
        "The axes to use",
    )];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>, mut handles: ResMut<EditorHandles>| {
                handles.space = *args.required::<TransformGizmoSpace>("space");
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

/// Chooses the point that several selected entities turn around, see [`EditorPivot`].
pub struct SetPivot;

impl SetPivot {
    /// The arguments that choose `pivot`.
    pub fn args(pivot: EditorPivot) -> OperationArgs {
        OperationArgs::new().with("pivot", pivot)
    }
}

impl Operation for SetPivot {
    const ID: &'static str = "editor.tool.set_pivot";
    const LABEL: &'static str = "Set Pivot";
    const DESCRIPTION: &'static str = "Chooses the point the selected entities turn around";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<EditorPivot>(
        "pivot",
        "The point to turn around and scale from",
    )];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>, mut handles: ResMut<EditorHandles>| {
                handles.pivot = *args.required::<EditorPivot>("pivot");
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

const SPACES: [(TransformGizmoSpace, &str); 2] = [
    (TransformGizmoSpace::World, "World"),
    (TransformGizmoSpace::Local, "Local"),
];
const PIVOTS: [(EditorPivot, &str); 2] = [
    (EditorPivot::Primary, "Around the Last Selected"),
    (EditorPivot::Middle, "Around the Middle"),
];

pub(super) fn add_tools(app: &mut App) {
    app.init_resource::<EditorHandles>()
        .register_type::<EditorTool>()
        .register_type::<EditorPivot>()
        .register_type::<TransformGizmoSpace>()
        .register_operation::<SelectTool>()
        .register_operation::<MoveTool>()
        .register_operation::<RotateTool>()
        .register_operation::<ScaleTool>()
        .register_operation::<SetTransformSpace>()
        .register_operation::<SetPivot>();
    for (space, label) in SPACES {
        app.add_palette_entry(
            PaletteEntry::of::<SetTransformSpace>(format!("Transform Space: {label}"))
                .with_args(SetTransformSpace::args(space)),
        );
    }
    for (pivot, label) in PIVOTS {
        app.add_palette_entry(
            PaletteEntry::of::<SetPivot>(format!("Pivot: {label}"))
                .with_args(SetPivot::args(pivot)),
        );
    }
    let tools = [
        (
            ScenePaneTools::SELECT,
            ScenePaneTool::new(0, || mode_button::<SelectTool>(EditorTool::Select)),
        ),
        (
            ScenePaneTools::MOVE,
            ScenePaneTool::new(10, || mode_button::<MoveTool>(EditorTool::Move)),
        ),
        (
            ScenePaneTools::ROTATE,
            ScenePaneTool::new(20, || mode_button::<RotateTool>(EditorTool::Rotate)),
        ),
        (
            ScenePaneTools::SCALE,
            ScenePaneTool::new(30, || mode_button::<ScaleTool>(EditorTool::Scale)),
        ),
        (ScenePaneTools::TOOL_MENU, ScenePaneTool::new(40, mode_menu)),
        (ScenePaneTools::SPACE, ScenePaneTool::new(50, space_menu)),
        (
            ScenePaneTools::SNAPPING,
            ScenePaneTool::new(60, || {
                tool_button::<ToggleSnapping>("Snap", ToolChoice::Snapping)
            }),
        ),
        (ScenePaneTools::STEPS, ScenePaneTool::new(70, step_menu)),
        (
            ScenePaneTools::GRID,
            ScenePaneTool::new(80, || tool_button::<ToggleGrid>("Grid", ToolChoice::Grid)),
        ),
        (
            ScenePaneTools::MARKERS,
            ScenePaneTool::new(90, || {
                bsn! {
                    @tool_button::<ToggleMarkers>("Markers", ToolChoice::Markers)
                    HeaderBreakpoint {
                        min: MARKERS_HEADER,
                    }
                }
            }),
        ),
    ];
    for (key, tool) in tools {
        app.add_scene_pane_tool(key, tool);
    }
}

/// What a button or a menu item of the toolbar stands for. It looks selected while that is chosen.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub(super) enum ToolChoice {
    Tool(EditorTool),
    Space(TransformGizmoSpace),
    Pivot(EditorPivot),
    Snapping,
    MoveStep(f32),
    TurnStep(f32),
    ScaleStep(f32),
    Grid,
    Markers,
}

impl Default for ToolChoice {
    fn default() -> Self {
        Self::Tool(EditorTool::default())
    }
}

impl ToolChoice {
    fn is_chosen(
        self,
        handles: &EditorHandles,
        snapping: &EditorSnapping,
        grid: &EditorGrid,
        markers: &EditorMarkers,
    ) -> bool {
        match self {
            Self::Tool(tool) => handles.tool == tool,
            Self::Space(space) => handles.space == space,
            Self::Pivot(pivot) => handles.pivot == pivot,
            Self::Snapping => snapping.enabled,
            Self::MoveStep(step) => snapping.move_step == step,
            Self::TurnStep(step) => snapping.turn_step == step,
            Self::ScaleStep(step) => snapping.scale_step == step,
            Self::Grid => grid.shown,
            Self::Markers => markers.shown,
        }
    }
}

/// The text on the button of a menu, which says what is chosen in it.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ToolCaption {
    #[default]
    Tool,
    Space,
    Step,
}

impl ToolCaption {
    fn text(self, handles: &EditorHandles, snapping: &EditorSnapping) -> String {
        match self {
            Self::Tool => match handles.tool {
                EditorTool::Select => SelectTool::LABEL,
                EditorTool::Move => MoveTool::LABEL,
                EditorTool::Rotate => RotateTool::LABEL,
                EditorTool::Scale => ScaleTool::LABEL,
            }
            .to_string(),
            Self::Space => {
                let space = SPACES.iter().find(|(space, _)| *space == handles.space);
                space
                    .map(|(_, label)| *label)
                    .unwrap_or_default()
                    .to_string()
            }
            Self::Step => match handles.tool {
                EditorTool::Select | EditorTool::Move => move_label(snapping.move_step),
                EditorTool::Rotate => turn_label(snapping.turn_step),
                EditorTool::Scale => scale_label(snapping.scale_step),
            },
        }
    }
}

pub(super) fn move_label(step: f32) -> String {
    format!("{step} m")
}

pub(super) fn turn_label(step: f32) -> String {
    format!("{step} deg")
}

pub(super) fn scale_label(step: f32) -> String {
    format!("x{step}")
}

fn tool_button<O: Operation>(text: &'static str, choice: ToolChoice) -> impl Scene {
    let run = RunOperation::new::<O>();
    bsn! {
        @FeathersToolButton {
            @caption: bsn! { @caption(text) },
        }
        choice
        run
        @operation_tooltip(PopoverSide::Bottom)
    }
}

fn mode_button<O: Operation>(tool: EditorTool) -> impl Scene {
    bsn! {
        @tool_button::<O>(O::LABEL, ToolChoice::Tool(tool))
        HeaderBreakpoint {
            min: WIDE_HEADER,
        }
    }
}

fn menu_button(shown: ToolCaption, label: &'static str, description: &'static str) -> impl Scene {
    bsn! {
        @FeathersMenuToolButton {
            @caption: bsn! {
                shown
                @caption("")
                TextLayout { linebreak: LineBreak::NoWrap }
            },
        }
        @described_tooltip(PopoverSide::Bottom, move |_, _| TooltipParts {
            label: Some(label.into()),
            description: Some(description.into()),
            ..Default::default()
        })
    }
}

fn item<O: Operation>(
    text: impl Into<String>,
    choice: ToolChoice,
    args: OperationArgs,
) -> impl Scene {
    let text = text.into();
    let run = RunOperation::new::<O>().with_args(args);
    bsn! {
        @FeathersMenuItemCheckbox {
            @caption: bsn! { @caption(text) },
        }
        choice
        run
        @menu_item_tooltip()
    }
}

fn mode_menu() -> impl Scene {
    let none = OperationArgs::new;
    bsn! {
        @FeathersMenu
        HeaderBreakpoint {
            max: WIDE_HEADER,
        }
        Children [
            @menu_button(ToolCaption::Tool, "Tool", "What a drag in the view does")
            --
            @FeathersMenuPopup
            Children [
                @item::<SelectTool>(SelectTool::LABEL, ToolChoice::Tool(EditorTool::Select), none())
                --
                @item::<MoveTool>(MoveTool::LABEL, ToolChoice::Tool(EditorTool::Move), none())
                --
                @item::<RotateTool>(RotateTool::LABEL, ToolChoice::Tool(EditorTool::Rotate), none())
                --
                @item::<ScaleTool>(ScaleTool::LABEL, ToolChoice::Tool(EditorTool::Scale), none())
            ]
        ]
    }
}

fn space_menu() -> impl Scene {
    let spaces = SPACES
        .map(|(space, label)| {
            let args = SetTransformSpace::args(space);
            item::<SetTransformSpace>(label, ToolChoice::Space(space), args)
        })
        .into_iter()
        .collect::<Vec<_>>();
    let pivots = PIVOTS
        .map(|(pivot, label)| {
            item::<SetPivot>(label, ToolChoice::Pivot(pivot), SetPivot::args(pivot))
        })
        .into_iter()
        .collect::<Vec<_>>();
    bsn! {
        @FeathersMenu
        Children [
            @menu_button(
                ToolCaption::Space,
                "Axes and Pivot",
                "Whose axes the handles follow and what the selection turns around",
            )
            --
            @FeathersMenuPopup
            Children [
                {spaces}
                --
                @FeathersMenuDivider
                --
                {pivots}
            ]
        ]
    }
}

fn step_menu() -> impl Scene {
    let moves = EditorSnapping::MOVE_STEPS
        .map(|step| {
            let text = format!("Move {}", move_label(step));
            item::<SetMoveStep>(text, ToolChoice::MoveStep(step), SetMoveStep::args(step))
        })
        .into_iter()
        .collect::<Vec<_>>();
    let turns = EditorSnapping::TURN_STEPS
        .map(|step| {
            let text = format!("Rotate {}", turn_label(step));
            item::<SetTurnStep>(text, ToolChoice::TurnStep(step), SetTurnStep::args(step))
        })
        .into_iter()
        .collect::<Vec<_>>();
    let scales = EditorSnapping::SCALE_STEPS
        .map(|step| {
            let text = format!("Scale {}", scale_label(step));
            item::<SetScaleStep>(text, ToolChoice::ScaleStep(step), SetScaleStep::args(step))
        })
        .into_iter()
        .collect::<Vec<_>>();
    bsn! {
        @FeathersMenu
        Children [
            @menu_button(
                ToolCaption::Step,
                "Snapping Steps",
                "How far one step of the snapping goes",
            )
            --
            @FeathersMenuPopup
            Children [
                {moves}
                --
                @FeathersMenuDivider
                --
                {turns}
                --
                @FeathersMenuDivider
                --
                {scales}
            ]
        ]
    }
}

pub(super) fn sync_tool_buttons(
    grid: Res<EditorGrid>,
    markers: Res<EditorMarkers>,
    handles: Res<EditorHandles>,
    snapping: Res<EditorSnapping>,
    cameras: Query<(), With<EditorViewportCamera>>,
    mut buttons: Query<(&ToolChoice, &mut ButtonVariant)>,
    items: Query<(Entity, &ToolChoice, Has<Checked>), With<FeathersMenuItemCheckbox>>,
    mut captions: Query<(&ToolCaption, &mut Text)>,
    mut commands: Commands,
) {
    let is_chosen = |choice: &ToolChoice| choice.is_chosen(&handles, &snapping, &grid, &markers);
    for (choice, mut variant) in &mut buttons {
        let selected = !cameras.is_empty() && is_chosen(choice);
        variant.set_if_neq(ButtonVariant::selected(selected));
    }
    for (entity, choice, is_checked) in &items {
        match (is_chosen(choice), is_checked) {
            (true, false) => {
                commands.entity(entity).insert(Checked);
            }
            (false, true) => {
                commands.entity(entity).remove::<Checked>();
            }
            _ => {}
        }
    }
    for (caption, mut text) in &mut captions {
        let shown = caption.text(&handles, &snapping);
        if text.0 != shown {
            text.0 = shown;
        }
    }
}
