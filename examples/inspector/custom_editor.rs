//! Builds an editor from parts: the inspector's entity tree and details without its resource and
//! observer lists, a panel of the app's own, a toolbar row under the menu bar with two buttons that run the app's
//! operations, a menu bar without the Project menu, and a status bar item that shows whether the cube
//! spins.
//!
//! Run with the `inspector` and `bevy_editor` features enabled:
//! ```bash
//! cargo run --example custom_editor --features="inspector bevy_editor"
//! ```

use bevy::{
    editor::{
        operations::prelude::*, EditorMenuAppExt, EditorMenus, EditorPlugin, EditorRow,
        EditorShellAppExt, EditorStatusItem,
    },
    feathers::{
        controls::{ButtonVariant, FeathersButton},
        display::{caption, label},
        theme::{ThemeBackgroundColor, ThemeBorderColor},
        tokens,
    },
    inspector::{
        InspectorArchetypesPlugin, InspectorDefaultPanelsPlugin, InspectorDiagnosticsPlugin,
        InspectorObserversPlugin, InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement,
        InspectorPanels, InspectorPresentationPlugin, InspectorQueryPlugin,
        InspectorRelationshipGraphPlugin, InspectorSchedulesPlugin,
    },
    prelude::*,
    ui_widgets::DockEdge,
};

fn main() {
    App::new()
        .add_plugins(
            DefaultPlugins
                .set(InspectorPresentationPlugin {
                    presentation: EditorPlugin::KEY.into(),
                    show_at_startup: true,
                    ..default()
                })
                .disable::<InspectorDefaultPanelsPlugin>()
                .disable::<InspectorObserversPlugin>()
                .disable::<InspectorArchetypesPlugin>()
                .disable::<InspectorSchedulesPlugin>()
                .disable::<InspectorDiagnosticsPlugin>()
                .disable::<InspectorQueryPlugin>()
                .disable::<InspectorRelationshipGraphPlugin>(),
        )
        .init_resource::<Spinning>()
        .register_inspector_panel(InspectorPanels::ENTITIES, InspectorPanel::entities())
        .register_inspector_panel(InspectorPanels::DETAILS, InspectorPanel::details())
        .register_inspector_panel(
            "example.notes",
            InspectorPanel::new(
                "Notes",
                InspectorPanelPlacement::edge(DockEdge::Bottom),
                notes_panel,
            ),
        )
        .register_operation::<ToggleSpin>()
        .register_operation::<ResetCube>()
        .add_editor_row("example.toolbar", EditorRow::above(10, toolbar))
        .remove_editor_menu(EditorMenus::PROJECT)
        .add_editor_status_item("example.spin", EditorStatusItem::left(5, spin_status))
        .add_systems(Startup, setup)
        .add_systems(Update, (spin, show_spin_state))
        .run();
}

#[derive(Resource)]
struct Spinning(bool);

impl Default for Spinning {
    fn default() -> Self {
        Self(true)
    }
}

#[derive(Component)]
struct Spinner;

#[derive(Component, Default, Clone)]
struct SpinStatus;

/// Starts or stops the cube's spin.
struct ToggleSpin;

impl Operation for ToggleSpin {
    const ID: &'static str = "example.spin.toggle";
    const LABEL: &'static str = "Start or Stop";
    const DESCRIPTION: &'static str = "Starts or stops the cube's spin";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(|In(_): In<OperationArgs>, mut spinning: ResMut<Spinning>| {
            spinning.0 = !spinning.0;
            OperationResult::Finished
        })
    }
}

/// Turns the cube back to its starting rotation.
struct ResetCube;

impl Operation for ResetCube {
    const ID: &'static str = "example.cube.reset";
    const LABEL: &'static str = "Reset Rotation";
    const DESCRIPTION: &'static str = "Turns the cube back to its starting rotation";
    const UNDO: OperationUndo = OperationUndo::Recorded;

    fn run() -> impl OperationSystem {
        operation_system(
            |In(_): In<OperationArgs>, mut cubes: Query<&mut Transform, With<Spinner>>| {
                for mut transform in &mut cubes {
                    transform.rotation = Quat::IDENTITY;
                }
                OperationResult::Finished
            },
        )
    }
}

fn toolbar() -> impl Scene {
    let toggle = RunOperation::new::<ToggleSpin>();
    let reset = RunOperation::new::<ResetCube>();
    bsn! {
        Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(6),
            padding: UiRect::axes(px(8), px(4)),
            border: UiRect::bottom(px(1)),
        }
        ThemeBackgroundColor(tokens::PANE_HEADER_BG)
        ThemeBorderColor(tokens::PANE_HEADER_BORDER)
        Children [
            @FeathersButton toggle ButtonVariant::Normal Children [ @caption(ToggleSpin::LABEL) ]
            --
            @FeathersButton reset ButtonVariant::Normal Children [ @caption(ResetCube::LABEL) ]
        ]
    }
}

fn notes_panel() -> impl Scene {
    bsn! {
        Node {
            padding: UiRect::all(px(8)),
        }
        Children [
            @label("The toolbar above the dock runs this app's operations.")
        ]
    }
}

fn spin_status() -> impl Scene {
    bsn! {
        @caption("")
        SpinStatus
    }
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(0.0, 2.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        DirectionalLight::default(),
        Transform::from_xyz(3.0, 6.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        Name::new("Cube"),
        Spinner,
        Mesh3d(meshes.add(Cuboid::new(1.0, 1.0, 1.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.3, 0.6, 0.8))),
    ));
}

fn spin(time: Res<Time>, spinning: Res<Spinning>, mut cubes: Query<&mut Transform, With<Spinner>>) {
    if !spinning.0 {
        return;
    }
    for mut transform in &mut cubes {
        transform.rotate_y(time.delta_secs());
    }
}

fn show_spin_state(spinning: Res<Spinning>, mut texts: Query<&mut Text, With<SpinStatus>>) {
    let state = if spinning.0 {
        "Cube spinning"
    } else {
        "Cube stopped"
    };
    for mut text in &mut texts {
        if text.0 != state {
            text.0 = state.into();
        }
    }
}
