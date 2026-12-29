//! Shows the inspector as an editor, with a menu bar across the top, the inspector's panels in a
//! dock around a viewport, and a status bar along the bottom. F12 hides and shows it, and the
//! dropdown at the right of the menu bar switches to the other presentations of the inspector.
//!
//! The viewport shows the scene through a camera of the editor. Drag with the right button to orbit
//! and with the middle button to pan, and scroll to zoom. Click an object to select it and drag its
//! handles to move it. W, E and R choose between moving, rotating and scaling, F frames the
//! selection and G hides the grid. Preview in the menu bar shows the camera of the app.
//!
//! The app adds a "Spin" panel below the scene, an entry to the Debug menu that turns the cube
//! back, and an item at the right of the status bar that shows the cube's angle.
//!
//! The presentation, the closed panels and changed key bindings are saved between runs.
//!
//! Run with the `bevy_editor` and `bevy_settings` features enabled:
//! ```bash
//! cargo run --example editor --features="bevy_editor bevy_settings"
//! ```

use bevy::{
    diagnostic::FrameTimeDiagnosticsPlugin,
    editor::{
        EditorMenuAppExt, EditorMenuEntry, EditorMenus, EditorPlugin, EditorShellAppExt,
        EditorStatusItem,
    },
    feathers::display::{caption, label},
    inspector::overlay::{
        InspectorOverlayPlugin, InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement,
    },
    operations::{prelude::*, settings::KeyBindingSettingsPlugin},
    prelude::*,
    settings::SettingsPlugin,
    ui_widgets::DockEdge,
};

fn main() {
    App::new()
        .add_plugins((
            DefaultPlugins.set(InspectorOverlayPlugin {
                presentation: EditorPlugin::PRESENTATION,
                show_at_startup: true,
                ..default()
            }),
            FrameTimeDiagnosticsPlugin::default(),
            KeyBindingSettingsPlugin,
            SettingsPlugin::new("org.bevy.examples.editor"),
        ))
        .register_inspector_panel(
            "example.spin",
            InspectorPanel::new(
                "Spin",
                InspectorPanelPlacement::edge(DockEdge::Bottom),
                spin_panel,
            ),
        )
        .register_operation::<ResetCube>()
        .add_editor_menu_entry(EditorMenus::DEBUG, EditorMenuEntry::Separator)
        .add_editor_menu_entry(
            EditorMenus::DEBUG,
            EditorMenuEntry::operation::<ResetCube>(),
        )
        .add_editor_status_item("example.angle", EditorStatusItem::right(0, angle_status))
        .add_systems(Startup, setup)
        .add_systems(Update, (spin, show_angle).chain())
        .run();
}

#[derive(Component)]
struct Spinner;

#[derive(Component, Default, Clone)]
struct AngleText;

/// Turns the spinning cube back to its starting rotation.
struct ResetCube;

impl Operation for ResetCube {
    const ID: &'static str = "example.cube.reset";
    const LABEL: &'static str = "Reset Rotation";
    const DESCRIPTION: &'static str = "Turns the cube back to its starting rotation";

    fn system() -> OperationSystem {
        OperationSystem::new(
            |_: InRef<OperationArgs>, mut cubes: Query<&mut Transform, With<Spinner>>| {
                for mut transform in &mut cubes {
                    transform.rotation = Quat::IDENTITY;
                }
                OperationOutcome::Finished
            },
        )
    }
}

fn spin_panel() -> impl Scene {
    bsn! {
        Node {
            padding: UiRect::all(px(8)),
        }
        Children [
            @label("")
            AngleText
        ]
    }
}

fn angle_status() -> impl Scene {
    bsn! {
        @caption("")
        AngleText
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
        MeshMaterial3d(materials.add(Color::srgb(0.8, 0.5, 0.3))),
        Transform::from_xyz(0.0, 0.5, 0.0),
    ));
    commands.spawn((
        Name::new("Ball"),
        Mesh3d(meshes.add(Sphere::new(0.6))),
        MeshMaterial3d(materials.add(Color::srgb(0.3, 0.6, 0.8))),
        Transform::from_xyz(-2.0, 0.6, -0.5),
    ));
    let wood = materials.add(Color::srgb(0.55, 0.4, 0.25));
    commands.spawn((
        Name::new("Table"),
        Transform::from_xyz(2.2, 0.0, -0.8),
        Visibility::default(),
        children![
            (
                Name::new("Top"),
                Mesh3d(meshes.add(Cuboid::new(1.6, 0.1, 1.0))),
                MeshMaterial3d(wood.clone()),
                Transform::from_xyz(0.0, 0.8, 0.0),
            ),
            (
                Name::new("Leg"),
                Mesh3d(meshes.add(Cylinder::new(0.1, 0.75))),
                MeshMaterial3d(wood),
                Transform::from_xyz(0.0, 0.375, 0.0),
            ),
            (
                Name::new("Cone"),
                Mesh3d(meshes.add(Cone::new(0.2, 0.5))),
                MeshMaterial3d(materials.add(Color::srgb(0.4, 0.7, 0.4))),
                Transform::from_xyz(0.4, 1.1, 0.0),
            ),
        ],
    ));
}

fn spin(time: Res<Time>, mut cubes: Query<&mut Transform, With<Spinner>>) {
    for mut transform in &mut cubes {
        transform.rotate_y(time.delta_secs());
    }
}

fn show_angle(
    cubes: Query<&Transform, With<Spinner>>,
    mut texts: Query<&mut Text, With<AngleText>>,
) {
    let Ok(cube) = cubes.single() else {
        return;
    };
    let (angle, ..) = cube.rotation.to_euler(EulerRot::YXZ);
    for mut text in &mut texts {
        text.0 = format!("Cube angle: {:.0} degrees", angle.to_degrees());
    }
}
