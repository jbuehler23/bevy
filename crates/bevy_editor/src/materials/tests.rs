use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use std::fs;

use bevy_app::App;
use bevy_asset::{AssetApp, Assets};
use bevy_ecs::prelude::*;
use bevy_image::Image;
use bevy_inspector::{
    details_panel::{FieldEdit, FieldValue},
    InspectorSource,
};
use bevy_mesh::Mesh3d;
use bevy_operations::prelude::*;
use bevy_pbr::{MeshMaterial3d, StandardMaterial};
use bevy_scene::{BsnAssetAppExt, WorldSceneExt};
use bevy_scene_document::{open_asset, preview_of, scene_text, PreviewScene, SceneHistory};
use bevy_ui_widgets::NumericValue;

use super::{
    live::SavedMaterials,
    operations::*,
    panel::{material_panel, users_of, Edited, MaterialPanel, Subject},
    rows::{change_transform, fields_at, reset},
    sections::{field_name, sections, transform_of, EnteredTransform, Row, TransformPart},
    value::held_materials,
    MaterialFiles, MaterialsPlugin,
};
use crate::{
    files::tests::{change_files, files_app, open, wait_until, TestFolder},
    scene::{details_groups, select_entities},
    DocumentSave, EditorDocument, ProjectFiles, RedoSceneEdit, UndoSceneEdit,
};

const STONE: &str = "StandardMaterial { perceptual_roughness: 0.9 }\n";
const MATERIAL: &str = "MeshMaterial3d";

fn open_file(world: &mut World, path: &str) -> Result<Entity, String> {
    let mut documents = world.query::<(Entity, &EditorDocument)>();
    let mut documents = documents.iter(world);
    if let Some((open, _)) = documents.find(|(_, open)| open.location == path) {
        return Ok(open);
    }
    let file = world.resource::<ProjectFiles>().place(path);
    let text = fs::read_to_string(file).map_err(|error| error.to_string())?;
    let root = open_asset(world, &text, MATERIAL).map_err(|error| error.to_string())?;
    let is_unsaved =
        |world: &World, root: Entity| world.get::<SceneHistory>(root).unwrap().is_unsaved();
    let document = EditorDocument::new(path)
        .with_location(path)
        .with_save(is_unsaved, |_, _| DocumentSave::Failed)
        .without_tab();
    world.entity_mut(root).insert((document, PreviewScene));
    Ok(root)
}

fn create_file(world: &mut World, path: &str, text: &str) -> Result<String, String> {
    let path = match path.ends_with(".bmat") {
        true => path.to_string(),
        false => format!("{path}.bmat"),
    };
    let file = world.resource::<ProjectFiles>().place(&path);
    fs::write(file, text).map_err(|error| error.to_string())?;
    Ok(path)
}

fn material_app(folder: &TestFolder) -> App {
    files_app(folder, |app| {
        app.add_plugins(MaterialsPlugin)
            .insert_resource(MaterialFiles {
                open: open_file,
                create: create_file,
            })
            .init_asset::<StandardMaterial>()
            .register_asset_reflect::<StandardMaterial>()
            .register_bsn_asset::<StandardMaterial>(&["bmat"])
            .register_type::<MeshMaterial3d<StandardMaterial>>()
            .register_type::<Mesh3d>()
            .register_type::<Option<bevy_asset::Handle<Image>>>();
    })
}

fn edit(app: &mut App, entity: Entity, path: &str, value: FieldValue) {
    let groups = details_groups(app.world(), entity);
    let component = groups[0].key.0.to_string();
    app.world_mut().trigger(FieldEdit {
        entity,
        source: InspectorSource::Local,
        component,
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

fn number(value: f32) -> FieldValue {
    FieldValue::Number(NumericValue::F32(value))
}

fn text(app: &App, root: Entity) -> String {
    scene_text(app.world(), root).unwrap().unwrap()
}

const SCENE: &str = "#Room
Transform
Children [
    #Wall
    Transform
    MeshMaterial3d<StandardMaterial>(\"stone.bmat\")
]
";

#[test]
fn an_edited_material_changes_what_uses_its_file() {
    let folder = TestFolder::new(&[]);
    folder.write("stone.bmat", STONE);
    let mut app = material_app(&folder);
    let room = open(&mut app, SCENE, "room.bsn");
    let wall = app.world().get::<Children>(room).unwrap()[0];
    let roughness = |app: &App| {
        let wall = preview_of(app.world(), wall).unwrap();
        let material = app.world().get::<MeshMaterial3d<StandardMaterial>>(wall);
        let materials = app.world().resource::<Assets<StandardMaterial>>();
        materials
            .get(&material?.0)
            .map(|it| it.perceptual_roughness)
    };
    wait_until(&mut app, |app| roughness(app) == Some(0.9));
    let stone = open_file(app.world_mut(), "stone.bmat").unwrap();
    app.update();
    edit(&mut app, stone, "0.0.perceptual_roughness", number(0.25));
    assert_eq!(roughness(&app), Some(0.25));
    assert!(text(&app, stone).contains("perceptual_roughness: 0.25"));
    assert!(text(&app, room).contains("stone.bmat"));

    let world = app.world_mut();
    world.run_operation::<UndoSceneEdit>().unwrap();
    app.update();
    app.update();
    assert_eq!(roughness(&app), Some(0.9));
    app.world_mut().run_operation::<RedoSceneEdit>().unwrap();
    app.update();
    app.update();
    assert_eq!(roughness(&app), Some(0.25));
}

/// A material app with the file `stone.bmat` open.
fn stone_app(folder: &TestFolder) -> (App, Entity) {
    folder.write("stone.bmat", STONE);
    let mut app = material_app(folder);
    open(&mut app, SCENE, "room.bsn");
    let stone = open_file(app.world_mut(), "stone.bmat").unwrap();
    app.update();
    (app, stone)
}

fn place(app: &App, entity: Entity) -> Edited {
    let component = details_groups(app.world(), entity)[0].key.0.to_string();
    Edited { entity, component }
}

fn find_row(app: &App, place: &Edited, label: &str) -> Row {
    let sections = sections(&fields_at(app.world(), place), "", None);
    let mut rows = sections.into_iter().flat_map(|section| section.rows);
    let row = rows.find(|row| row.label == label);
    row.unwrap_or_else(|| panic!("there is no row {label}"))
}

fn run(app: &mut App, id: &'static str, args: OperationArgs) -> OperationReply {
    let result = app.world_mut().run_operation_for_reply(id, args);
    let (outcome, reply) = result.unwrap();
    assert_eq!(outcome, OperationOutcome::Finished, "{:?}", reply.problem);
    app.update();
    app.update();
    reply
}

#[test]
fn settings_are_grouped_with_their_textures() {
    let folder = TestFolder::new(&[]);
    let (app, stone) = stone_app(&folder);
    let place = place(&app, stone);
    let entries = fields_at(app.world(), &place);
    let shown = sections(&entries, "", None);
    let names = shown.iter().map(|section| &*section.name);
    let names = names.take(6).collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "Surface",
            "Metallic and Roughness",
            "Normal",
            "Occlusion",
            "Emission",
            "Tiling"
        ]
    );
    for (label, texture) in [
        ("Base Color", "base_color_texture"),
        ("Emissive", "emissive_texture"),
        ("Normal Map", "normal_map_texture"),
        ("Occlusion", "occlusion_texture"),
    ] {
        let row = find_row(&app, &place, label);
        let field = &row.texture.expect(label).field;
        assert_eq!(field_name(&field.path), texture);
    }
    assert!(!shown.iter().any(|section| section.name == "Values"));
    let roughness = find_row(&app, &place, "Roughness");
    assert!(roughness.is_set());
    let filtered = sections(&entries, "rough", None);
    let names = filtered.iter().map(|section| &*section.name);
    assert_eq!(
        names.collect::<Vec<_>>(),
        ["Metallic and Roughness", "Clearcoat"]
    );
    assert!(sections(&entries, "nothing is called this", None).is_empty());
}

#[test]
fn tiling_is_written_as_a_matrix_and_can_be_reset() {
    let folder = TestFolder::new(&[]);
    let (mut app, stone) = stone_app(&folder);
    let place = place(&app, stone);
    for (part, axis, value) in [
        (TransformPart::Tiling, 0, 4.0),
        (TransformPart::Tiling, 1, 2.0),
        (TransformPart::Angle, 0, 90.0),
        (TransformPart::Offset, 1, 0.5),
    ] {
        change_transform(app.world_mut(), &place, part, |transform| {
            transform.set(part, axis, value);
        });
    }
    let transform = transform_of(&fields_at(app.world(), &place), None).unwrap();
    assert!((transform.tiling[0] - 4.0).abs() < 1e-4, "{transform:?}");
    assert!((transform.tiling[1] - 2.0).abs() < 1e-4, "{transform:?}");
    assert!((transform.part(TransformPart::Angle)[0] - 90.0).abs() < 1e-3);
    assert_eq!(transform.offset, [0.0, 0.5]);
    for label in ["Tiling", "Offset", "Rotation"] {
        let row = find_row(&app, &place, label);
        assert!(row.is_set(), "{label}");
        reset(app.world_mut(), &place, &row);
    }
    assert_eq!(text(&app, stone), STONE);
}

#[test]
fn a_drag_of_a_setting_is_one_step() {
    let folder = TestFolder::new(&[]);
    let (mut app, stone) = stone_app(&folder);
    let place = place(&app, stone);
    for value in [2.0, 3.0, 4.0] {
        change_transform(
            app.world_mut(),
            &place,
            TransformPart::Tiling,
            |transform| {
                transform.set(TransformPart::Tiling, 0, value);
            },
        );
    }
    app.world_mut().run_operation::<UndoSceneEdit>().unwrap();
    assert_eq!(text(&app, stone), STONE);
}

#[test]
fn a_set_of_images_fills_the_textures() {
    let folder = TestFolder::new(&[]);
    for name in ["albedo", "normal", "arm", "height"] {
        folder.write(&format!("rock/wall_{name}.png"), "");
    }
    folder.write("rock/other_normal.png", "");
    let (mut app, stone) = stone_app(&folder);
    let args = SetMaterialTextures::args("rock/wall_normal.png")
        .with("material", "stone.bmat".to_string());
    let reply = run(&mut app, SetMaterialTextures::ID, args);
    let left_out = reply
        .value
        .as_ref()
        .and_then(|value| value.downcast_ref::<Vec<String>>());
    assert_eq!(left_out.unwrap()[..], ["rock/wall_height.png"]);
    let text = text(&app, stone);
    for line in [
        "base_color_texture: Some(\"rock/wall_albedo.png\")",
        "normal_map_texture: Some(\"rock/wall_normal.png\")",
        "metallic_roughness_texture: Some(\"rock/wall_arm.png\")",
        "occlusion_texture: Some(\"rock/wall_arm.png\")",
        "metallic: 1",
    ] {
        assert!(text.contains(line), "{line} is not in\n{text}");
    }
    let settings = |name: &str| fs::read_to_string(folder.0.join(name));
    assert!(settings("rock/wall_normal.png.meta")
        .unwrap()
        .contains("is_srgb: false"));
    assert!(settings("rock/wall_arm.png.meta")
        .unwrap()
        .contains("is_srgb: false"));
    assert!(settings("rock/wall_albedo.png.meta").is_err());

    let place = place(&app, stone);
    change_transform(
        app.world_mut(),
        &place,
        TransformPart::Tiling,
        |transform| {
            transform.set(TransformPart::Tiling, 0, 4.0);
        },
    );
    assert!(settings("rock/wall_albedo.png.meta")
        .unwrap()
        .contains("Repeat"));
    let normal = settings("rock/wall_normal.png.meta").unwrap();
    assert!(normal.contains("Repeat") && normal.contains("is_srgb: false"));
}

#[test]
fn settings_that_an_image_has_are_kept() {
    let folder = TestFolder::new(&[]);
    let settings = |is_srgb: bool, sampler: &str| {
        format!(
            "(meta_format_version: \"1.0\", asset: Load(loader: \"bevy_image::image_loader::ImageLoader\", \
            settings: (format: FromExtension, texture_format: None, is_srgb: {is_srgb}, sampler: {sampler}, \
            asset_usage: (\"MAIN_WORLD | RENDER_WORLD\"), array_layout: None)))"
        )
    };
    let own = [
        ("color.png", settings(false, "Default")),
        (
            "other.png",
            "(meta_format_version: \"1.0\", asset: Ignore)".to_string(),
        ),
    ];
    for (image, text) in &own {
        folder.write(image, "");
        folder.write(&format!("{image}.meta"), text);
    }
    folder.write("mask.png", "");
    let (mut app, stone) = stone_app(&folder);
    let place = place(&app, stone);
    let image = |path: &str| FieldValue::Asset {
        asset_type: "bevy_image::image::Image".into(),
        path: Some(path.into()),
        value: None,
    };
    for (field, path) in [
        ("base_color_texture", "color.png"),
        ("emissive_texture", "mask.png"),
        ("metallic_roughness_texture", "mask.png"),
        ("depth_map", "other.png"),
    ] {
        edit(&mut app, stone, &format!("0.0.{field}"), image(path));
    }
    let fields = fields_at(app.world(), &place);
    let roughness = fields.iter().map(|field| field.path.clone());
    let roughness = roughness.filter(|path| path.ends_with("metallic_roughness_texture"));
    let roughness = roughness.collect::<Vec<_>>();
    super::settle_images(app.world(), &fields, &roughness);
    assert!(!folder.0.join("mask.png.meta").exists());

    change_transform(
        app.world_mut(),
        &place,
        TransformPart::Tiling,
        |transform| {
            transform.set(TransformPart::Tiling, 0, 4.0);
        },
    );
    let read = |image: &str| fs::read_to_string(folder.0.join(format!("{image}.meta"))).unwrap();
    assert!(read("color.png").contains("is_srgb: false"));
    assert!(read("color.png").contains("Repeat"));
    assert!(read("mask.png").contains("is_srgb: true"));
    assert_eq!(read("other.png"), own[1].1);

    let clamped = read("color.png").replace("Repeat", "ClampToEdge");
    folder.write("color.png.meta", &clamped);
    super::textures::repeat_images(app.world(), &fields_at(app.world(), &place));
    assert_eq!(read("color.png"), clamped);
}

#[test]
fn tiling_stays_as_it_was_entered() {
    let folder = TestFolder::new(&[]);
    let (mut app, stone) = stone_app(&folder);
    let place = place(&app, stone);
    let shown = |app: &App| {
        let known = app.world().resource::<EnteredTransform>().of(stone);
        let entries = fields_at(app.world(), &place);
        let transform = transform_of(&entries, known).unwrap();
        let angle = transform.part(TransformPart::Angle)[0];
        (transform.tiling, angle)
    };
    for (part, axis, value) in [
        (TransformPart::Angle, 0, 30.0),
        (TransformPart::Tiling, 1, -1.0),
        (TransformPart::Tiling, 1, 0.0),
        (TransformPart::Tiling, 0, 0.0),
        (TransformPart::Tiling, 1, -2.0),
        (TransformPart::Tiling, 0, -3.0),
    ] {
        change_transform(app.world_mut(), &place, part, |transform| {
            transform.set(part, axis, value);
        });
    }
    let (tiling, angle) = shown(&app);
    assert_eq!(tiling, [-3.0, -2.0]);
    assert!((angle - 30.0).abs() < 1e-3);

    change_transform(app.world_mut(), &place, TransformPart::Angle, |it| {
        it.angle = 0.0;
    });
    change_transform(app.world_mut(), &place, TransformPart::Tiling, |it| {
        it.tiling = [1.0, -1.0];
    });
    app.world_mut().resource_mut::<EnteredTransform>().0 = None;
    assert_eq!(shown(&app), ([1.0, -1.0], 0.0));
}

#[test]
fn a_file_that_is_loaded_again_does_not_hide_unsaved_changes() {
    let folder = TestFolder::new(&[]);
    let (mut app, stone) = stone_app(&folder);
    edit(&mut app, stone, "0.0.perceptual_roughness", number(0.25));
    let assets = app.world().resource::<bevy_asset::AssetServer>().clone();
    let file = assets.get_handle::<StandardMaterial>("stone.bmat").unwrap();
    let roughness = |app: &App| {
        let materials = app.world().resource::<Assets<StandardMaterial>>();
        materials.get(&file).unwrap().perceptual_roughness
    };
    wait_until(&mut app, |app| roughness(app) == 0.25);
    let mut materials = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
    materials
        .insert(&file, StandardMaterial::default())
        .unwrap();
    app.update();
    assert_eq!(roughness(&app), 0.25);

    let saved = app.world().resource::<SavedMaterials>().get(stone).unwrap();
    let saved = saved.get("0.0.perceptual_roughness");
    assert_eq!(saved, Some(&number(0.9)));
}

#[test]
fn a_new_material_is_used_by_the_entity_it_is_made_for() {
    let folder = TestFolder::new(&[]);
    let mut app = material_app(&folder);
    let room = open(&mut app, "#Room\nTransform\nMesh3d\n", "room.bsn");
    let args = OperationArgs::new().with("entity", room);
    run(&mut app, NewMaterial::ID, args);
    assert!(folder.0.join("room.bmat").exists());
    assert!(
        text(&app, room).contains("(\"room.bmat\")"),
        "{}",
        text(&app, room)
    );
    wait_until(&mut app, |app| users_of(app.world(), "room.bmat") == [room]);
}

#[test]
fn a_material_written_in_the_scene_becomes_a_file() {
    let folder = TestFolder::new(&[]);
    let mut app = material_app(&folder);
    let scene = "#RedWall\nMeshMaterial3d<StandardMaterial>(asset_value(StandardMaterial {\n    \
        perceptual_roughness: 0.75,\n}))\n";
    let wall = open(&mut app, scene, "wall.bsn");
    wait_until(&mut app, |app| {
        preview_of(app.world(), wall)
            .is_some_and(|wall| !held_materials(app.world(), wall).is_empty())
    });
    run(
        &mut app,
        SaveMaterialAsFile::ID,
        OperationArgs::new().with("entity", wall),
    );
    let saved = fs::read_to_string(folder.0.join("red_wall.bmat")).unwrap();
    assert_eq!(
        saved,
        "StandardMaterial {\n    perceptual_roughness: 0.75,\n}\n"
    );
    let scene = text(&app, wall);
    assert!(scene.contains("(\"red_wall.bmat\")"), "{scene}");
    assert!(!scene.contains("0.75"), "{scene}");
}

fn shown_file(app: &App) -> Option<&str> {
    match app.world().resource::<MaterialPanel>().subject() {
        Subject::File { path, .. } => Some(path),
        _ => None,
    }
}

#[test]
fn the_panel_shows_what_was_selected_last() {
    let folder = TestFolder::new(&[]);
    folder.write("moss.bmat", STONE);
    let (mut app, _) = stone_app(&folder);
    app.world_mut().spawn_scene(material_panel()).unwrap();
    let mut entities = app
        .world_mut()
        .query::<(Entity, &MeshMaterial3d<StandardMaterial>)>();
    assert!(entities.iter(app.world()).next().is_some());
    let room = crate::scene::active_scene(app.world()).unwrap();
    let wall = app.world().get::<Children>(room).unwrap()[0];
    let select = |app: &mut App, entity: Entity| {
        select_entities(app.world_mut(), []);
        select_entities(app.world_mut(), [entity]);
        app.update();
        app.update();
    };
    select(&mut app, wall);
    assert_eq!(shown_file(&app), Some("stone.bmat"));
    change_files(&mut app, |files| files.select(Some("moss.bmat".into())));
    assert_eq!(shown_file(&app), Some("moss.bmat"));
    select(&mut app, wall);
    assert_eq!(shown_file(&app), Some("stone.bmat"));
    select(&mut app, room);
    assert_eq!(shown_file(&app), None);
}

#[test]
fn a_material_stays_shown_when_what_uses_it_is_selected() {
    let folder = TestFolder::new(&[]);
    let (mut app, _) = stone_app(&folder);
    app.world_mut().spawn_scene(material_panel()).unwrap();
    change_files(&mut app, |files| files.select(Some("stone.bmat".into())));
    wait_until(&mut app, |app| {
        !users_of(app.world(), "stone.bmat").is_empty()
    });
    for _ in 0..2 {
        let args = OperationArgs::new().with("path", "stone.bmat".to_string());
        run(&mut app, SelectMaterialUsers::ID, args);
        assert_eq!(shown_file(&app), Some("stone.bmat"));
    }
    let room = crate::scene::active_scene(app.world()).unwrap();
    select_entities(app.world_mut(), [room]);
    app.update();
    app.update();
    assert_eq!(shown_file(&app), None);
}
