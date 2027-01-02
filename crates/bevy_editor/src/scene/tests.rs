use bevy_asset::{AssetApp, Assets};
use bevy_camera::{
    primitives::Aabb,
    visibility::{InheritedVisibility, ViewVisibility},
};
use bevy_ecs::prelude::*;
use bevy_inspector::entity_tree::{InspectorEntityRow, InspectorRowLabel, InspectorTreeView};
use bevy_math::Vec3;
use bevy_mesh::{Mesh, Mesh3d};
use bevy_reflect::prelude::*;
use bevy_scene_document::{open_scene, preview_of, scene_text};
use bevy_shape::Cuboid;
use bevy_transform::components::Transform;
use bevy_ui_widgets::NumericValue;

use super::*;
use crate::{
    activate_document,
    operations::run::OperationsWorldExt,
    scene::operations::label_of,
    viewport::tests::{
        app_with, click, hold_handles, release_handles, select, selected, AfterDrag, CENTER,
    },
    DocumentSave, FrameSelection,
};
use bevy_gizmos::transform_gizmo::{TransformGizmoAxis, TransformGizmoFocus};

mod components;
mod documents;
mod fields;
mod held;
mod items;
mod light;
mod marks;
mod operations;
mod placed;
mod replies;
mod settings;
mod several;
mod shapes;
mod shared;
mod surface;
mod tree;

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
struct Lamp {
    power: f32,
    label: String,
}

const SCENE: &str = "#Room
// Not known here.
game::Door { open: true }
Children [
    #Lamp
    Lamp { power: 0.5 }
    Transform {
        // Above the table.
        translation: Vec3 { y: 0.25 },
    }
]
";

fn scene_app() -> (App, Entity, Entity) {
    let mut app = app_with(|app| {
        app.add_plugins((EditorScenePlugin, bevy_light::SceneRenderSettingsPlugin))
            .add_systems(AfterDrag, write_dragged_transforms)
            .register_type::<Name>()
            .register_type::<Children>()
            .register_type::<Lamp>()
            .register_type::<Transform>();
    });
    let world = app.world_mut();
    let room = open_scene(world, SCENE).unwrap();
    world
        .entity_mut(room)
        .insert(EditorDocument::new("room.bsn"));
    activate_document(world, room);
    app.update();
    let lamp = app.world().get::<Children>(room).unwrap()[0];
    let preview = preview_of(app.world(), lamp).unwrap();
    let mesh = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
    app.world_mut().entity_mut(preview).with_child((
        Mesh3d(mesh),
        Transform::default(),
        Aabb::from_min_max(Vec3::splat(-0.5), Vec3::splat(0.5)),
        InheritedVisibility::VISIBLE,
        ViewVisibility::VISIBLE,
    ));
    for _ in 0..3 {
        app.update();
    }
    (app, room, lamp)
}

fn text(app: &App, root: Entity) -> String {
    scene_text(app.world(), root).unwrap().unwrap()
}

fn edit(app: &mut App, entity: Entity, component: &str, path: &str, value: FieldValue) {
    app.world_mut().trigger(FieldEdit {
        entity,
        source: InspectorSource::Local,
        component: component.into(),
        path: path.into(),
        value,
        others: Vec::new(),
        is_at_start: false,
        is_final: true,
    });
    app.world_mut().flush();
    app.update();
    app.update();
}

fn labels(app: &mut App) -> Vec<String> {
    let world = app.world_mut();
    let tree = world
        .query_filtered::<Entity, With<InspectorTreeView>>()
        .single(world)
        .unwrap();
    let mut labels = world.query::<(Entity, &InspectorRowLabel)>();
    let mut parents = world.query::<&ChildOf>();
    let parents = parents.query(world);
    labels
        .iter(world)
        .filter(|(entity, _)| parents.iter_ancestors(*entity).any(|parent| parent == tree))
        .map(|(_, label)| label.text.clone())
        .collect()
}

#[test]
fn the_tree_shows_only_the_scene() {
    let (mut app, room, lamp) = scene_app();
    app.world_mut().spawn(Name::new("Program"));
    std::thread::sleep(core::time::Duration::from_millis(300));
    app.update();
    let shown = labels(&mut app);
    assert!(shown.contains(&"room.bsn".to_string()), "{shown:?}");
    assert!(shown.contains(&"Room".to_string()), "{shown:?}");
    assert!(!shown.contains(&"Program".to_string()), "{shown:?}");
    let world = app.world_mut();
    let mut rows = world.query::<&InspectorEntityRow>();
    assert!(rows
        .iter(world)
        .all(|row| [room, lamp].contains(&row.inspected)));

    world.despawn(room);
    app.update();
    let roots = app.world().resource::<InspectorTreeRoots>();
    assert_eq!(roots.label, NO_SCENE);
}

#[test]
fn a_click_on_the_preview_selects_the_scene_entity() {
    let (mut app, _, lamp) = scene_app();
    let preview = preview_of(app.world(), lamp).unwrap();
    click(&mut app, CENTER);
    assert_eq!(selected(&app), Some(lamp));
    app.update();
    let world = app.world_mut();
    let mut handles = world.query_filtered::<&Transform, With<TransformGizmoFocus>>();
    let expected = world.get::<Transform>(preview).unwrap().translation;
    assert_eq!(handles.single(world).unwrap().translation, expected);
    app.world_mut().run_operation::<FrameSelection>().unwrap();
}

#[test]
fn the_details_show_and_edit_the_entries() {
    let (mut app, room, lamp) = scene_app();
    select(&mut app, lamp);
    let groups = |app: &App, entity| {
        app.world()
            .get::<InspectorDetails>(entity)
            .unwrap()
            .0
            .clone()
    };
    let names = |app: &App, entity| {
        let names = groups(app, entity).into_iter().map(|group| group.name);
        names.collect::<Vec<_>>()
    };
    assert_eq!(names(&app, lamp), ["Name", "Lamp", "Transform"]);
    let number = |value| FieldValue::Number(NumericValue::F32(value));
    edit(&mut app, lamp, Lamp::type_path(), "power", number(0.75));
    let transform = Transform::type_path();
    edit(&mut app, lamp, transform, "translation.x", number(2.0));
    let name = FieldValue::Text("Light".into());
    edit(&mut app, lamp, Name::type_path(), "", name);
    assert_eq!(
        text(&app, room),
        SCENE
            .replace("#Lamp", "#Light")
            .replace("0.5", "0.75")
            .replace("y: 0.25", "y: 0.25, x: 2.0")
    );
    let preview = preview_of(app.world(), lamp).unwrap();
    assert_eq!(app.world().get::<Lamp>(preview).unwrap().power, 0.75);
    let lamp_group = groups(&app, lamp).remove(1);
    assert_eq!(lamp_group.fields[0].value, number(0.75));

    select(&mut app, room);
    assert!(!app.world().entity(lamp).contains::<InspectorDetails>());
    assert_eq!(names(&app, room), ["Name", "game::Door"]);
    let door = groups(&app, room).remove(1);
    let labels = door.fields.iter().map(|field| field.label.as_str());
    assert_eq!(labels.collect::<Vec<_>>(), ["problem", "open"]);
    assert!(door.fields.iter().all(|field| field.annotations.read_only));
}

#[test]
fn an_edit_that_cannot_be_written_changes_nothing() {
    let (mut app, room, lamp) = scene_app();
    select(&mut app, lamp);
    let name = FieldValue::Text("two words".into());
    edit(&mut app, lamp, Name::type_path(), "", name);
    let number = FieldValue::Number(NumericValue::F32(1.0));
    edit(&mut app, lamp, Lamp::type_path(), "label", number);
    assert_eq!(text(&app, room), SCENE);
}

#[test]
fn dragging_the_handles_moves_the_scene_entity() {
    let (mut app, room, lamp) = scene_app();
    select(&mut app, lamp);
    let preview = preview_of(app.world(), lamp).unwrap();
    hold_handles(&mut app, TransformGizmoAxis::X, |at| at.translation.x = 1.5);
    assert!(text(&app, room).contains("x: 1.5"));
    hold_handles(&mut app, TransformGizmoAxis::X, |at| at.translation.x = 2.5);
    release_handles(&mut app);
    app.world_mut()
        .get_mut::<Transform>(preview)
        .unwrap()
        .translation
        .x = 3.5;
    app.update();
    assert!(text(&app, room).contains("x: 2.5"));
    assert_eq!(preview_of(app.world(), lamp), Some(preview));
}

#[test]
fn a_handle_shows_its_asset_path() {
    let mut app = app_with(|app| {
        app.add_plugins(EditorScenePlugin)
            .register_type::<Mesh3d>()
            .register_asset_reflect::<Mesh>();
    });
    let world = app.world_mut();
    let room = open_scene(world, "Mesh3d(\"room.glb#Mesh0\")").unwrap();
    world.entity_mut(room).insert(PreviewScene);
    select(&mut app, room);
    app.update();
    app.update();
    let details = app.world().get::<InspectorDetails>(room).unwrap();
    assert_eq!(
        details.0[0].fields[0].value,
        FieldValue::Asset {
            asset_type: Mesh::type_path().into(),
            path: Some("room.glb#Mesh0".into()),
            value: None,
        }
    );
}
