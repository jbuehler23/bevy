//! The tools over the viewport and the buttons for them.

use alloc::{format, string::String, vec::Vec};

use bevy_app::App;
use bevy_asset::AssetServer;
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut},
    component::Component,
    entity::Entity,
    hierarchy::Children,
    query::{Has, With},
    resource::Resource,
    system::{Commands, InRef, Query, Res, ResMut},
};
use bevy_feathers::{
    constants::size,
    controls::{
        ButtonVariant, FeathersIconButton, FeathersMenu, FeathersMenuDivider,
        FeathersMenuIconButton, FeathersMenuItemCheckbox, FeathersMenuPopup,
    },
    display::{caption, SvgIcon},
};
use bevy_gizmos::transform_gizmo::{TransformGizmoMode, TransformGizmoSpace};
use bevy_inspector::{
    icons::{self, panel_icon},
    operation_tooltip::{described_tooltip, menu_item_tooltip, operation_tooltip, TooltipParts},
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
use bevy_ui::{px, Checked, Node};
use bevy_ui_widgets::popover::PopoverSide;

use super::{
    operations::{
        viewport_not_shown, viewport_shown, EditorGrid, SetGridCell, SetGridDistance, ToggleGrid,
    },
    overlays::{EditorOverlays, OverlayMenu, ToggleOverlays},
    snapping::{
        EditorSnapping, SetMoveStep, SetScaleStep, SetTurnStep, ToggleNormalAlignment,
        ToggleSnapping, ToggleSurfaceSnapping,
    },
    EditorViewportCamera,
};
use crate::{EditorShellAppExt, ScenePaneTool, ScenePaneTools};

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
    for size in grid_cells() {
        app.add_palette_entry(
            PaletteEntry::of::<SetGridCell>(format!("Grid Cell: {}", cell_label(size)))
                .with_args(SetGridCell::args(size)),
        );
    }
    for distance in EditorGrid::DISTANCES {
        app.add_palette_entry(
            PaletteEntry::of::<SetGridDistance>(format!("Grid Distance: {}", move_label(distance)))
                .with_args(SetGridDistance::args(distance)),
        );
    }
    let tools = [
        (
            ScenePaneTools::SELECT,
            ScenePaneTool::new(0, || {
                tool_button::<SelectTool>(icons::SELECT, ToolChoice::Tool(EditorTool::Select))
            })
            .in_group(ScenePaneTools::TOOLS),
        ),
        (
            ScenePaneTools::MOVE,
            ScenePaneTool::new(10, || {
                tool_button::<MoveTool>(icons::MOVE, ToolChoice::Tool(EditorTool::Move))
            })
            .in_group(ScenePaneTools::TOOLS),
        ),
        (
            ScenePaneTools::ROTATE,
            ScenePaneTool::new(20, || {
                tool_button::<RotateTool>(icons::ROTATE, ToolChoice::Tool(EditorTool::Rotate))
            })
            .in_group(ScenePaneTools::TOOLS),
        ),
        (
            ScenePaneTools::SCALE,
            ScenePaneTool::new(30, || {
                tool_button::<ScaleTool>(icons::SCALE, ToolChoice::Tool(EditorTool::Scale))
            })
            .in_group(ScenePaneTools::TOOLS),
        ),
        (ScenePaneTools::SPACE, ScenePaneTool::new(40, space_menu)),
        (
            ScenePaneTools::SNAPPING,
            ScenePaneTool::new(50, || {
                tool_button::<ToggleSnapping>(icons::SNAP, ToolChoice::Snapping)
            })
            .in_group(ScenePaneTools::STEPS),
        ),
        (
            ScenePaneTools::STEPS,
            ScenePaneTool::new(60, step_menu).in_group(ScenePaneTools::STEPS),
        ),
        (
            ScenePaneTools::OVERLAYS,
            ScenePaneTool::right(70, || {
                tool_button::<ToggleOverlays>(icons::OVERLAYS, ToolChoice::Overlays)
            })
            .in_group(ScenePaneTools::OVERLAY_MENU),
        ),
        (
            ScenePaneTools::OVERLAY_MENU,
            ScenePaneTool::right(75, overlay_menu).in_group(ScenePaneTools::OVERLAY_MENU),
        ),
        (
            ScenePaneTools::GRID,
            ScenePaneTool::right(80, || {
                tool_button::<ToggleGrid>(icons::GROUND_PLANE, ToolChoice::Grid)
            })
            .in_group(ScenePaneTools::GRID_MENU),
        ),
        (
            ScenePaneTools::GRID_MENU,
            ScenePaneTool::right(85, grid_menu).in_group(ScenePaneTools::GRID_MENU),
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
    Surface,
    Align,
    MoveStep(f32),
    TurnStep(f32),
    ScaleStep(f32),
    Grid,
    GridCell(Option<f32>),
    GridDistance(f32),
    Overlays,
    Overlay(&'static str),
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
        overlays: &EditorOverlays,
    ) -> bool {
        match self {
            Self::Tool(tool) => handles.tool == tool,
            Self::Space(space) => handles.space == space,
            Self::Pivot(pivot) => handles.pivot == pivot,
            Self::Snapping => snapping.enabled,
            Self::Surface => snapping.surface,
            Self::Align => snapping.align,
            Self::MoveStep(step) => snapping.move_step == step,
            Self::TurnStep(step) => snapping.turn_step == step,
            Self::ScaleStep(step) => snapping.scale_step == step,
            Self::Grid => grid.shown,
            Self::GridCell(None) => grid.follows_step,
            Self::GridCell(Some(size)) => !grid.follows_step && grid.cell == size,
            Self::GridDistance(distance) => grid.distance == distance,
            Self::Overlays => overlays.shown,
            Self::Overlay(key) => overlays.is_chosen(key),
        }
    }
}

const CHEVRON_WIDTH: f32 = 12.0;

/// The icon of the menu with the axes, which shows those that are chosen.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct SpaceIcon;

pub(super) fn space_icon(space: TransformGizmoSpace) -> &'static str {
    match space {
        TransformGizmoSpace::World => icons::ORIENTATION_GLOBAL,
        TransformGizmoSpace::Local => icons::ORIENTATION_LOCAL,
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

/// What the tooltip of the menu with the steps says.
pub(super) fn steps_text(snapping: &EditorSnapping) -> String {
    let surface = match (snapping.surface, snapping.align) {
        (true, true) => ", follows surfaces and their normals",
        (true, false) => ", follows surfaces",
        (false, _) => "",
    };
    format!(
        "Moves by {}, rotates by {}, scales by {}{surface}",
        move_label(snapping.move_step),
        turn_label(snapping.turn_step),
        scale_label(snapping.scale_step),
    )
}

/// The step for moving and the sizes that can be chosen for a cell.
fn grid_cells() -> impl Iterator<Item = Option<f32>> {
    core::iter::once(None).chain(EditorGrid::CELLS.map(Some))
}

fn cell_label(size: Option<f32>) -> String {
    size.map_or("Move Step".into(), move_label)
}

fn grid_text(grid: &EditorGrid) -> String {
    let size = match grid.follows_step {
        true => "the step for moving".into(),
        false => move_label(grid.cell),
    };
    let distance = move_label(grid.distance);
    format!("Cells of {size}, seen up to {distance} away")
}

fn space_text(handles: &EditorHandles) -> String {
    let space = match handles.space {
        TransformGizmoSpace::World => "the world",
        TransformGizmoSpace::Local => "the last selected",
    };
    let pivot = match handles.pivot {
        EditorPivot::Primary => "the last selected",
        EditorPivot::Middle => "the middle",
    };
    format!("Axes of {space}, turning around {pivot}")
}

fn tool_button<O: Operation>(svg: &'static str, choice: ToolChoice) -> impl Scene {
    let run = RunOperation::new::<O>();
    bsn! {
        @FeathersIconButton {
            @caption: bsn! { @panel_icon(svg) },
        }
        choice
        run
        @operation_tooltip(PopoverSide::Bottom)
    }
}

fn menu_tooltip<R: Resource>(label: &'static str, text: fn(&R) -> String) -> impl Scene {
    described_tooltip(PopoverSide::Bottom, move |_, world| TooltipParts {
        label: Some(label.into()),
        description: world.get_resource::<R>().map(text),
        ..Default::default()
    })
}

pub(super) fn item<O: Operation>(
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
        Node { height: size::ICON_BUTTON }
        Children [
            @FeathersMenuIconButton {
                @caption: bsn! {
                    @panel_icon(space_icon(TransformGizmoSpace::default()))
                    SpaceIcon
                },
            }
            @menu_tooltip("Axes and Pivot", space_text)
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

/// The narrow button beside a toggle that opens its menu.
fn chevron() -> impl Scene {
    bsn! {
        @FeathersMenuIconButton
        Node {
            width: px(CHEVRON_WIDTH),
            min_width: px(CHEVRON_WIDTH),
        }
    }
}

fn overlay_menu() -> impl Scene {
    bsn! {
        @FeathersMenu
        Node { height: size::ICON_BUTTON }
        Children [
            @chevron()
            @menu_tooltip("Overlays", |_: &EditorOverlays| "What is drawn over the scene".into())
            --
            @FeathersMenuPopup
            OverlayMenu
        ]
    }
}

fn grid_menu() -> impl Scene {
    let cells = grid_cells()
        .map(|size| {
            let text = format!("Cell {}", cell_label(size));
            item::<SetGridCell>(text, ToolChoice::GridCell(size), SetGridCell::args(size))
        })
        .collect::<Vec<_>>();
    let distances = EditorGrid::DISTANCES
        .map(|distance| {
            let text = format!("Visible up to {}", move_label(distance));
            let args = SetGridDistance::args(distance);
            item::<SetGridDistance>(text, ToolChoice::GridDistance(distance), args)
        })
        .into_iter()
        .collect::<Vec<_>>();
    bsn! {
        @FeathersMenu
        Node { height: size::ICON_BUTTON }
        Children [
            @chevron()
            @menu_tooltip("Grid", grid_text)
            --
            @FeathersMenuPopup
            Children [
                {cells}
                --
                @FeathersMenuDivider
                --
                {distances}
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
    let surface =
        item::<ToggleSurfaceSnapping>("Snap to Surface", ToolChoice::Surface, OperationArgs::new());
    let align =
        item::<ToggleNormalAlignment>("Align to Normal", ToolChoice::Align, OperationArgs::new());
    bsn! {
        @FeathersMenu
        Node { height: size::ICON_BUTTON }
        Children [
            @FeathersMenuIconButton {
                @caption: bsn! { @panel_icon(icons::MEASURE) },
            }
            @menu_tooltip("Snapping Steps", steps_text)
            --
            @FeathersMenuPopup
            Children [
                {alloc::vec![surface]}
                --
                {alloc::vec![align]}
                --
                @FeathersMenuDivider
                --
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
    overlays: Res<EditorOverlays>,
    handles: Res<EditorHandles>,
    snapping: Res<EditorSnapping>,
    cameras: Query<(), With<EditorViewportCamera>>,
    mut buttons: Query<(&ToolChoice, &mut ButtonVariant)>,
    items: Query<(Entity, &ToolChoice, Has<Checked>), With<FeathersMenuItemCheckbox>>,
    mut icons: Query<&mut SvgIcon, With<SpaceIcon>>,
    asset_server: Res<AssetServer>,
    mut commands: Commands,
) {
    let is_chosen = |choice: &ToolChoice| choice.is_chosen(&handles, &snapping, &grid, &overlays);
    for (choice, mut variant) in &mut buttons {
        let selected = !cameras.is_empty() && is_chosen(choice);
        variant.set_if_neq(ButtonVariant::toggled(selected));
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
    for mut icon in &mut icons {
        if handles.is_changed() || icon.is_added() {
            icon.svg = asset_server.load(space_icon(handles.space));
        }
    }
}
