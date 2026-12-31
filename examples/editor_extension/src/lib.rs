//! An extension of the editor. It draws a cross at the origin of each object, and adds a panel that
//! counts them and an operation that changes the size of the crosses.
//!
//! From the folder of the Bevy repository, build the editor that loads extensions, pack this one for it
//! and start the editor with the file:
//!
//! ```bash
//! cargo build --release --manifest-path tools/editor/shared/Cargo.toml
//! editor=tools/editor/shared/target/release/bevy-editor
//! cargo run -p bevy_cli -- extension pack examples/editor_extension --editor $editor
//! $editor --extension examples/editor_extension/target/object_origins-0.1.0.bext path/to/project
//! ```

#![forbid(unsafe_code)]

use bevy::{
    ecs::system::SystemParam,
    editor::{EditorMenuAppExt, EditorMenuEntry, EditorMenus, EditorOverlayAppExt, EditorOverlays},
    feathers::display::label,
    inspector::{
        entity_tree::InspectorUi,
        overlay::{InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement},
    },
    operations::prelude::*,
    prelude::*,
    ui_widgets::DockEdge,
};

const OVERLAY: &str = "origins.crosses";

struct ObjectOriginsPlugin;

bevy::editor_extension!(ObjectOriginsPlugin);

impl Plugin for ObjectOriginsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OriginSize>()
            .insert_gizmo_config(
                OriginGizmos,
                GizmoConfig {
                    depth_bias: -1.0,
                    ..default()
                },
            )
            .register_viewport_overlay(OVERLAY, "Object Origins")
            .register_inspector_panel(
                "origins.panel",
                InspectorPanel::new(
                    "Origins",
                    InspectorPanelPlacement::edge(DockEdge::Bottom),
                    origins_panel,
                ),
            )
            .register_operation::<GrowOrigins>()
            .add_editor_menu_entry(
                EditorMenus::DEBUG,
                EditorMenuEntry::operation::<GrowOrigins>(),
            )
            .add_systems(Update, (draw_origins, show_count));
    }
}

/// The length of the lines of a cross, in meters.
#[derive(Resource, Reflect)]
#[reflect(Resource, Default)]
struct OriginSize(f32);

impl Default for OriginSize {
    fn default() -> Self {
        Self(0.5)
    }
}

#[derive(Default, Reflect, GizmoConfigGroup)]
struct OriginGizmos;

#[derive(Component, Default, Clone)]
struct CountText;

/// The entities with a mesh, without the ones the editor draws, such as its handles.
#[derive(SystemParam)]
struct Objects<'w, 's> {
    meshes: Query<'w, 's, (Entity, &'static GlobalTransform), With<Mesh3d>>,
    parents: Query<'w, 's, &'static ChildOf>,
    own: Query<'w, 's, (), With<InspectorUi>>,
}

impl Objects<'_, '_> {
    fn iter(&self) -> impl Iterator<Item = &GlobalTransform> {
        let objects = self.meshes.iter();
        let objects =
            objects.filter(|(entity, _)| !self.own.contains(self.parents.root_ancestor(*entity)));
        objects.map(|(_, place)| place)
    }
}

/// Doubles the crosses, and starts again with small ones after the largest.
struct GrowOrigins;

impl Operation for GrowOrigins {
    const ID: &'static str = "origins.grow";
    const LABEL: &'static str = "Larger Origins";
    const DESCRIPTION: &'static str = "Doubles the crosses at the origins of objects";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, mut size: ResMut<OriginSize>| {
            size.0 = if size.0 < 4.0 { size.0 * 2.0 } else { 0.5 };
            OperationOutcome::Finished
        })
    }
}

fn origins_panel() -> impl Scene {
    bsn! {
        Node {
            padding: UiRect::all(px(8)),
        }
        Children [
            @label("")
            CountText
        ]
    }
}

fn draw_origins(
    overlays: Res<EditorOverlays>,
    size: Res<OriginSize>,
    objects: Objects,
    mut gizmos: Gizmos<OriginGizmos>,
) {
    if overlays.is_shown(OVERLAY) {
        for object in objects.iter() {
            let place = Isometry3d::from_translation(object.translation());
            gizmos.cross(place, size.0 / 2.0, Color::srgb(1.0, 0.3, 0.9));
        }
    }
}

fn show_count(
    objects: Objects,
    size: Res<OriginSize>,
    mut texts: Query<&mut Text, With<CountText>>,
) {
    let count = objects.iter().count();
    let shown = format!("Marked objects: {count}. Size of a cross: {} m", size.0);
    for mut text in &mut texts {
        if text.0 != shown {
            text.0.clone_from(&shown);
        }
    }
}
