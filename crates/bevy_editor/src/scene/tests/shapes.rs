use bevy_color::Color;
use bevy_mesh::MeshPlugin;
use bevy_operations::{
    args::OperationArgs, operation::OperationOutcome, palette::OperationPalette,
    run::OperationsAppExt,
};
use bevy_pbr::{MeshMaterial3d, StandardMaterial};
use bevy_scene_document::{SceneHistory, SceneProblems};
use bevy_shape::{Plane3d, Sphere};
use serde_json::json;

use super::{
    components::names,
    fields::{describe, settle},
    operations::{of, run, undo},
    replies::set,
    several::{assert_near, place, room_app_with},
    *,
};
use crate::{
    files::{FileTypes, SetAsset},
    scene::components::AddComponent,
    viewport::tests::{all_selected, select_all},
    EditorMenuEntry, ScenePaneMenus,
};

const MATERIAL: &str =
    "bevy_pbr::mesh_material::MeshMaterial3d<bevy_pbr::pbr_material::StandardMaterial>";

/// The labels and the arguments of the entries below Add > Shapes.
fn shapes(app: &App) -> Vec<(String, OperationArgs)> {
    let menus = app.world().resource::<ScenePaneMenus>();
    let entries = menus.get(ScenePaneMenus::ADD).unwrap().entries().iter();
    let mut submenus = entries.filter_map(|entry| match entry {
        EditorMenuEntry::Submenu { title, entries } if title == "Shapes" => Some(entries),
        _ => None,
    });
    let entries = submenus.next().unwrap().iter();
    let entries = entries.map(|entry| match entry {
        EditorMenuEntry::Operation { label, args, .. } => (label.clone().unwrap(), args.clone()),
        _ => panic!("a shape is an operation"),
    });
    entries.collect()
}

pub(super) fn shapes_app() -> (App, Entity) {
    room_app_with(|app| {
        app.add_plugins(MeshPlugin)
            .init_asset::<StandardMaterial>()
            .register_asset_reflect::<StandardMaterial>()
            .init_resource::<FileTypes>()
            .register_operation::<SetAsset>()
            .register_type::<Mesh3d>()
            .register_type::<bevy_camera::primitives::Sphere>()
            .register_type::<MeshMaterial3d<StandardMaterial>>()
            .register_type_conversion(|color: Color| Ok(StandardMaterial::from(color)));
    })
}

fn mesh(app: &App, entity: Entity) -> &Mesh {
    let preview = preview_of(app.world(), entity).unwrap();
    let mesh = app.world().get::<Mesh3d>(preview).unwrap();
    app.world().resource::<Assets<Mesh>>().get(&mesh.0).unwrap()
}

fn size(app: &App, entity: Entity) -> Vec3 {
    let positions = mesh(app, entity).attribute(Mesh::ATTRIBUTE_POSITION);
    let points = positions.unwrap().as_float3().unwrap();
    let points = points.iter().map(|point| Vec3::from_array(*point));
    let (min, max) = points.fold((Vec3::MAX, Vec3::MIN), |(min, max), point| {
        (min.min(point), max.max(point))
    });
    max - min
}

fn add(app: &mut App, name: &str) -> Entity {
    let (_, args) = shapes(app).into_iter().find(|it| it.0 == name).unwrap();
    assert_eq!(run::<AddEntity>(app, args), OperationOutcome::Finished);
    settle(app);
    all_selected(app)[0]
}

#[test]
fn each_shape_stands_on_the_ground_with_a_material() {
    let (mut app, room) = shapes_app();
    let before = text(&app, room);
    let expected = [
        ("Cuboid", Vec3::ONE, 0.5),
        ("Sphere", Vec3::ONE, 0.5),
        ("Plane", Vec3::new(10.0, 0.0, 10.0), 0.0),
        ("Cylinder", Vec3::ONE, 0.5),
        ("Capsule", Vec3::new(1.0, 2.0, 1.0), 1.0),
        ("Cone", Vec3::ONE, 0.5),
        ("Torus", Vec3::new(2.0, 0.5, 2.0), 0.25),
    ];
    let names = shapes(&app).into_iter().map(|shape| shape.0);
    assert!(names.eq(expected.map(|shape| shape.0)));
    for (name, dimensions, height) in expected {
        app.world_mut().run_operation::<ClearSelection>().ok();
        let added = add(&mut app, name);
        let problems = app.world().get::<SceneProblems>(added);
        assert!(problems.is_none(), "{problems:?}");
        assert!((size(&app, added) - dimensions).abs().max_element() < 0.02);
        let at = place(&mut app, added).translation();
        assert_near(at, at.with_y(height));
        let preview = preview_of(app.world(), added).unwrap();
        let material = app
            .world()
            .get::<MeshMaterial3d<StandardMaterial>>(preview)
            .unwrap();
        let materials = app.world().resource::<Assets<StandardMaterial>>();
        let color = materials.get(&material.0).unwrap().base_color;
        assert_eq!(color, Color::srgb(0.8, 0.8, 0.8));
        let written = text(&app, room);
        let world = app.world_mut();
        let loaded = open_scene(world, &written).unwrap();
        assert_eq!(scene_text(world, loaded).unwrap().unwrap(), written);
        undo(&mut app);
        settle(&mut app);
        assert_eq!(text(&app, room), before);
    }
    let world = app.world_mut();
    let listed = OperationPalette::list(world);
    assert!(listed.iter().any(|entry| entry.label == "Add Cuboid"));
}

#[test]
fn a_shape_below_a_turned_and_scaled_entity_stands_on_the_ground() {
    let (mut app, room) = shapes_app();
    let world = app.world_mut();
    let children = world.get::<Children>(room).unwrap().to_vec();
    let turned = children[3];
    select(&mut app, turned);
    let added = add(&mut app, "Cuboid");
    assert_eq!(app.world().get::<ChildOf>(added).unwrap().parent(), turned);
    let at = place(&mut app, added).translation();
    assert_near(at, at.with_y(1.0));
}

#[test]
fn the_size_of_a_shape_is_edited_in_full() {
    let (mut app, room) = shapes_app();
    app.world_mut().run_operation::<ClearSelection>().ok();
    let cuboid = add(&mut app, "Cuboid");
    let added = text(&app, room);
    let details = app.world().get::<InspectorDetails>(cuboid).unwrap();
    let group = details.0.iter().find(|group| group.name == "Mesh3d");
    let rows = group.unwrap().fields.iter();
    let rows = rows.map(|row| (row.path.as_str(), row.label.as_str()));
    let paths = [
        ("0", "value"),
        ("0.0.half_size", "size"),
        ("0.0.half_size.x", "x"),
        ("0.0.half_size.y", "y"),
        ("0.0.half_size.z", "z"),
    ];
    assert!(rows.eq(paths));
    let steps = |app: &App| {
        let history = app.world().get::<SceneHistory>(room).unwrap();
        history.undo_label().map(ToString::to_string)
    };
    let add_step = steps(&app);

    let path = "0.0.half_size.x";
    for (is_final, width) in [(false, 2.0f32), (false, 3.0), (true, 4.0)] {
        app.world_mut().trigger(FieldEdit {
            entity: cuboid,
            source: InspectorSource::Local,
            component: Mesh3d::type_path().into(),
            path: path.into(),
            value: FieldValue::Number(NumericValue::F32(width)),
            others: Vec::new(),
            is_at_start: false,
            is_final,
        });
        app.world_mut().flush();
        app.update();
        assert_eq!(size(&app, cuboid).x, width);
    }
    assert!(text(&app, room).contains("half_size: Vec3 { x: 2.0, y: 0.5, z: 0.5 }"));
    let negative = FieldValue::Number(NumericValue::F32(-1.0));
    edit(&mut app, cuboid, Mesh3d::type_path(), path, negative);
    assert!(text(&app, room).contains("half_size: Vec3 { x: 0.0, y: 0.5, z: 0.5 }"));
    undo(&mut app);
    undo(&mut app);
    settle(&mut app);
    assert_eq!(text(&app, room), added);
    assert_eq!(steps(&app), add_step);
    assert_eq!(size(&app, cuboid), Vec3::ONE);
    let meshes = app.world().resource::<Assets<Mesh>>();
    let count = meshes.iter().count();
    undo(&mut app);
    settle(&mut app);
    let meshes = app.world().resource::<Assets<Mesh>>();
    assert_eq!(meshes.iter().count() + 1, count);
}

#[test]
fn the_kind_of_a_shape_is_changed() {
    let (mut app, room) = shapes_app();
    app.world_mut().run_operation::<ClearSelection>().ok();
    let shape = add(&mut app, "Cuboid");
    let added = text(&app, room);
    let sphere = SetAsset::args("Mesh3d", "0")
        .with("entity", shape)
        .with("value", String::from("Sphere"));
    assert_eq!(
        run::<SetAsset>(&mut app, sphere),
        OperationOutcome::Finished
    );
    settle(&mut app);
    let cuboid = "asset_value(Cuboid { half_size: Vec3 { x: 0.5, y: 0.5, z: 0.5 } })";
    let sphere = added.replace(cuboid, "asset_value(Sphere)");
    assert_ne!(sphere, added);
    assert_eq!(text(&app, room), sphere);
    undo(&mut app);
    assert_eq!(text(&app, room), added);

    let wrong = SetAsset::args("Mesh3d", "0")
        .with("entity", shape)
        .with("value", String::from("Lamp"));
    assert_eq!(run::<SetAsset>(&mut app, wrong), OperationOutcome::Canceled);

    let file = SetAsset::args("Mesh3d", "0")
        .with("entity", shape)
        .with("path", String::from("rock.glb#Mesh0/Primitive0"));
    assert_eq!(run::<SetAsset>(&mut app, file), OperationOutcome::Finished);
    assert!(text(&app, room).contains("Mesh3d(\"rock.glb#Mesh0/Primitive0\")"));
    let plane = SetAsset::args("Mesh3d", "0")
        .with("entity", shape)
        .with("value", String::from(Plane3d::type_path()));
    assert_eq!(run::<SetAsset>(&mut app, plane), OperationOutcome::Finished);
    let written = text(&app, room);
    assert!(
        written.contains("Mesh3d(asset_value(Plane3d))"),
        "{written}"
    );
}

#[test]
fn a_shape_keeps_its_size_when_its_own_kind_is_chosen() {
    let (mut app, room) = shapes_app();
    app.world_mut().run_operation::<ClearSelection>().ok();
    let cuboid = add(&mut app, "Cuboid");
    let value = json!({ "asset_value": { "Cuboid": { "half_size": { "y": 2 } } } });
    set(&mut app, cuboid, "Mesh3d", value).unwrap();
    app.world_mut().run_operation::<ClearSelection>().ok();
    let sphere = add(&mut app, "Sphere");
    let before = text(&app, room);
    let steps = |app: &App| {
        let history = app.world().get::<SceneHistory>(room).unwrap();
        history.undo_label().map(ToString::to_string)
    };
    let step = steps(&app);

    let choice = || SetAsset::args("Mesh3d", "0").with("value", String::from("Cuboid"));
    let same = choice().with("entity", cuboid);
    assert_eq!(run::<SetAsset>(&mut app, same), OperationOutcome::Finished);
    assert_eq!(text(&app, room), before);
    assert_eq!(steps(&app), step);

    select_all(&mut app, &[cuboid, sphere]);
    let both = choice().with("entity", sphere).with(WITH_SELECTION, true);
    assert_eq!(run::<SetAsset>(&mut app, both), OperationOutcome::Finished);
    let after = before.replace("Sphere { radius: 0.5 }", "Cuboid");
    assert_eq!(text(&app, room), after);
    undo(&mut app);
    assert_eq!(text(&app, room), before);
}

#[test]
fn a_shape_is_set_as_json() {
    let (mut app, room) = shapes_app();
    app.world_mut().run_operation::<ClearSelection>().ok();
    let shape = add(&mut app, "Cuboid");
    let added = text(&app, room);
    let size = json!({ "asset_value": { "Cuboid": { "half_size": { "y": 2 } } } });
    set(&mut app, shape, "Mesh3d", size).unwrap();
    assert_eq!(text(&app, room), added.replace("y: 0.5, z", "y: 2.0, z"));
    let sphere = json!({ "asset_value": { "Sphere": { "radius": 3 } } });
    set(&mut app, shape, "Mesh3d", sphere).unwrap();
    assert!(text(&app, room).contains("Mesh3d(asset_value(Sphere { radius: 3.0 }))"));
    let red = json!({ "asset_value": { "StandardMaterial": {
        "metallic": 1,
        "base_color": { "Srgba": { "red": 1, "green": 0, "blue": 0, "alpha": 1 } },
    } } });
    set(&mut app, shape, "MeshMaterial3d<StandardMaterial>", red).unwrap();
    settle(&mut app);
    let preview = preview_of(app.world(), shape).unwrap();
    let world = app.world();
    let material = world.get::<MeshMaterial3d<StandardMaterial>>(preview);
    let materials = world.resource::<Assets<StandardMaterial>>();
    let material = materials.get(&material.unwrap().0).unwrap();
    assert_eq!(material.metallic, 1.0);
    assert_eq!(material.base_color, Color::srgb(1.0, 0.0, 0.0));
    let problem = set(
        &mut app,
        shape,
        "Mesh3d",
        json!({ "asset_value": { "Sphere": { "size": 3 } } }),
    );
    assert!(problem.unwrap_err().contains("no field `size`"));
}

#[test]
fn components_with_parameters_are_listed() {
    let (mut app, room) = shapes_app();
    let name = String::from("MeshMaterial3d<StandardMaterial>");
    assert!(names(&mut app, room).contains(&name));
    assert_eq!(MeshMaterial3d::<StandardMaterial>::type_path(), MATERIAL);
    let types = describe(|types| {
        types.register::<MeshMaterial3d<StandardMaterial>>();
        types.register::<Mesh3d>();
        types.register::<Sphere>();
    });
    app.world_mut().insert_resource(types);
    assert_eq!(names(&mut app, room), ["Mesh3d", name.as_str()]);
    let args = of(room).with("component", String::from(MATERIAL));
    run::<AddComponent>(&mut app, args);
    assert!(text(&app, room).contains("\nMeshMaterial3d<StandardMaterial>\n"));
    assert_eq!(names(&mut app, room), ["Mesh3d"]);
}
