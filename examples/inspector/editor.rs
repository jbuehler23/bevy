//! Shows the inspector as an editor, with a menu bar across the top, the inspector's panels in a
//! dock around the app, and a status bar along the bottom. F12 hides and shows it, and the
//! dropdown at the right of the menu bar switches between the editor and the overlay.
//!
//! The app adds a "Spin" panel below the app, an entry to the Debug menu that runs an operation of
//! the app's own that resets the cube's rotation, and an item at the right of the status bar that
//! shows the cube's angle.
//!
//! The Observers tab below the app lists the app's observers: one on the event the reset
//! triggers, one on the cube for the removal of its `Spinner`, and one watching both the camera
//! and the light for their despawn. Add the `debug` feature to see their system and event names.
//!
//! The Archetypes tab next to it lists how the app's entities are stored. Of the four small
//! spheres below the cube, three share an archetype. The fourth also has the sparse-set `Glowing`
//! component, so it has an archetype of its own that shares their table. Clicking a row narrows
//! the Entities tab to that archetype's entities.
//!
//! The Schedules tab lists the app's schedules and their systems in run order. In `Update`,
//! `earn_points` and `spend_points` both change the points with no order between them, so they
//! conflict, and `announce_points` runs only every ten seconds, so its row says when it last ran.
//!
//! The Diagnostics tab lists the app's diagnostics: frame time, FPS and frame count from
//! `FrameTimeDiagnosticsPlugin`, and the entity count from `EntityCountDiagnosticsPlugin`, each with
//! a graph of its latest values. Right-click a row to disable or enable it.
//!
//! The Query tab lists the entities with a set of components. Type `Mesh3d Name` to list the cube
//! and the four spheres, and click a row to select its entity. Right-click a component's header in
//! the Details tab and choose "Query Entities With This" to start from that component.
//!
//! Select "Shelf" in the Entities tab to see its Relationships card in the Details tab: its parent
//! "Study", its two children, and the "Guard" whose custom `Targets` relationship points at it.
//! Click a row to select that entity. The Relationships tab below the app draws the same entities
//! as a graph, two steps out, so it also shows the "Bookmark" inside the book. Click a card to
//! center the graph on its entity. With the cube selected, type `mesh` in the box at the top of
//! the Details tab to show only the components whose names match.
//!
//! The editor remembers the presentation, the dock layout, the closed panels and changed key
//! bindings between runs, in the settings file of the app name it is given. The Panel menu's
//! "Reset Layout" restores the default layout.
//!
//! Run with the `inspector`, `bevy_editor` and `bevy_settings` features enabled:
//! ```bash
//! cargo run --example editor --features="inspector bevy_editor bevy_settings"
//! ```

use std::time::Duration;

use bevy::{
    diagnostic::{EntityCountDiagnosticsPlugin, FrameTimeDiagnosticsPlugin},
    editor::{
        operations::prelude::*, EditorMenuAppExt, EditorMenuEntry, EditorMenus, EditorPlugin,
        EditorShellAppExt, EditorStatusItem,
    },
    feathers::display::{caption, label},
    inspector::{
        InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement, InspectorPresentationPlugin,
    },
    prelude::*,
    time::common_conditions::on_timer,
    ui_widgets::DockEdge,
};

fn main() {
    App::new()
        .add_plugins((
            DefaultPlugins
                .set(InspectorPresentationPlugin {
                    presentation: EditorPlugin::KEY.into(),
                    show_at_startup: true,
                    ..default()
                })
                .set(EditorPlugin {
                    settings_app_name: Some("org.bevy.examples.editor".into()),
                }),
            FrameTimeDiagnosticsPlugin::default(),
            EntityCountDiagnosticsPlugin::default(),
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
        .add_observer(log_cube_reset)
        .add_systems(Startup, setup)
        .init_resource::<Points>()
        .add_systems(
            Update,
            (
                spin,
                show_angle,
                earn_points,
                spend_points,
                announce_points
                    .after(earn_points)
                    .after(spend_points)
                    .run_if(on_timer(Duration::from_secs(10))),
            ),
        )
        .run();
}

#[derive(Component)]
struct Spinner;

#[derive(Resource, Default)]
struct Points(u32);

#[derive(Component)]
struct Orbiter;

#[derive(Component)]
#[component(storage = "SparseSet")]
struct Glowing;

#[derive(Component)]
#[relationship(relationship_target = TargetedBy)]
struct Targets(Entity);

#[derive(Component)]
#[relationship_target(relationship = Targets)]
struct TargetedBy(Vec<Entity>);

/// Triggered when [`ResetCube`] turns the cube back.
#[derive(Event)]
struct CubeReset;

#[derive(Component, Default, Clone)]
struct AngleText;

/// Turns the spinning cube back to its starting rotation.
struct ResetCube;

impl Operation for ResetCube {
    const ID: &'static str = "example.cube.reset";
    const LABEL: &'static str = "Reset Rotation";
    const DESCRIPTION: &'static str = "Turns the cube back to its starting rotation";
    const UNDO: OperationUndo = OperationUndo::Recorded;

    fn run() -> impl OperationSystem {
        operation_system(
            |In(_): In<OperationArgs>,
             mut cubes: Query<&mut Transform, With<Spinner>>,
             mut commands: Commands| {
                for mut transform in &mut cubes {
                    transform.rotation = Quat::IDENTITY;
                }
                commands.trigger(CubeReset);
                OperationResult::Finished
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
    let camera = commands
        .spawn((
            Camera3d::default(),
            Transform::from_xyz(0.0, 2.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
        ))
        .id();
    let light = commands
        .spawn((
            DirectionalLight::default(),
            Transform::from_xyz(3.0, 6.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        ))
        .id();
    commands
        .spawn((
            Name::new("Cube"),
            Spinner,
            Mesh3d(meshes.add(Cuboid::new(1.0, 1.0, 1.0))),
            MeshMaterial3d(materials.add(Color::srgb(0.8, 0.5, 0.3))),
        ))
        .observe(log_spinner_removed);
    commands.spawn(Observer::new(warn_fixture_despawned).with_entities([camera, light]));

    let sphere = meshes.add(Sphere::new(0.15));
    let material = materials.add(Color::srgb(0.4, 0.6, 0.9));
    for i in 0..4 {
        let mut orbiter = commands.spawn((
            Name::new(format!("Orbiter {i}")),
            Orbiter,
            Mesh3d(sphere.clone()),
            MeshMaterial3d(material.clone()),
            Transform::from_xyz(i as f32 * 0.5 - 0.75, -0.9, 0.8),
        ));
        if i == 0 {
            orbiter.insert(Glowing);
        }
    }

    let study = commands.spawn(Name::new("Study")).id();
    let shelf = commands
        .spawn((
            Name::new("Shelf"),
            ChildOf(study),
            children![
                (Name::new("Book"), children![Name::new("Bookmark")]),
                Name::new("Candle")
            ],
        ))
        .id();
    commands.spawn((Name::new("Guard"), Targets(shelf)));
}

fn log_cube_reset(_: On<CubeReset>) {
    info!("The cube was turned back");
}

fn log_spinner_removed(remove: On<Remove<Spinner>>) {
    info!("{} stopped spinning", remove.entity);
}

fn warn_fixture_despawned(despawn: On<Despawn<Transform>>) {
    warn!("{} was despawned", despawn.entity);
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

fn earn_points(mut points: ResMut<Points>) {
    points.0 += 2;
}

fn spend_points(mut points: ResMut<Points>) {
    points.0 = points.0.saturating_sub(1);
}

fn announce_points(points: Res<Points>) {
    info!("{} points", points.0);
}
