use bevy_ecs::component::Component;
use bevy_inspector::details_panel::{
    AddItem, FieldEntry, ItemChange, ItemKey, MoveItem, RemoveItem,
};
use bevy_operations::args::OperationArgs;
use bevy_scene_document::{redo_scene_edit, undo_scene_edit};

use super::{fields::describe, *};

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Path {
    points: Vec<Spot>,
    widths: Vec<f32>,
    ends: Vec<End>,
    pairs: Vec<(u8, u8)>,
    corners: [f32; 2],
    prices: std::collections::HashMap<String, u32>,
}

#[derive(Reflect, Default)]
#[reflect(Default)]
struct Spot {
    x: f32,
    y: f32,
}

#[derive(Reflect)]
struct End(u8, u8);

const PATH: &str = "#Way
Path {
    points: [
        // The gate.
        Spot { x: 1.0 },
        Spot { y: 2.0 },
    ],
}
";

fn path_app(is_own: bool) -> (App, Entity) {
    let mut app = app_with(|app| {
        app.add_plugins(EditorScenePlugin).register_type::<Name>();
        if is_own {
            app.register_type::<Path>();
        }
    });
    let world = app.world_mut();
    if !is_own {
        world.insert_resource(describe(|types| {
            types.register::<Path>();
        }));
    }
    let way = open_scene(world, PATH).unwrap();
    world.entity_mut(way).insert(PreviewScene);
    select(&mut app, way);
    fields::settle(&mut app);
    (app, way)
}

fn change(app: &mut App, entity: Entity, path: &str, change: ItemChange) {
    app.world_mut().trigger(ItemEdit {
        entity,
        source: InspectorSource::Local,
        component: Path::type_path().into(),
        path: path.into(),
        change,
        others: Vec::new(),
    });
    fields::settle(app);
}

fn row(app: &App, entity: Entity, path: &str) -> FieldEntry {
    let details = app.world().get::<InspectorDetails>(entity).unwrap();
    let mut groups = details.0.iter();
    let group = groups.find(|group| group.name == "Path").unwrap();
    let mut fields = group.fields.iter();
    fields.find(|field| field.path == path).unwrap().clone()
}

fn with_points(points: &[&str]) -> String {
    let points = points.iter().map(|point| format!("        {point},\n"));
    let points = points.collect::<String>();
    format!("#Way\nPath {{\n    points: [\n{points}    ],\n}}\n")
}

#[test]
fn list_changes_are_written_and_each_is_one_step() {
    const GATE: &str = "// The gate.\n        Spot { x: 1.0 }";
    const NEW: &str = "Spot { x: 0.0, y: 0.0 }";
    for is_own in [true, false] {
        let (mut app, way) = path_app(is_own);
        let mut texts = vec![PATH.to_string()];
        for (edit, points) in [
            (ItemChange::Add, vec![GATE, "Spot { y: 2.0 }", NEW]),
            (
                ItemChange::Move { from: 0, to: 1 },
                vec!["Spot { y: 2.0 }", GATE, NEW],
            ),
            (ItemChange::Remove(ItemKey::Index(0)), vec![GATE, NEW]),
        ] {
            change(&mut app, way, "points", edit);
            assert_eq!(text(&app, way), with_points(&points));
            texts.push(text(&app, way));
        }
        assert!(app.world().get::<SceneProblems>(way).is_none());
        let last = texts.pop().unwrap();
        for text_before in texts.iter().rev() {
            assert!(undo_scene_edit(app.world_mut(), way).is_some());
            assert_eq!(text(&app, way), *text_before);
        }
        assert!(undo_scene_edit(app.world_mut(), way).is_none());
        while redo_scene_edit(app.world_mut(), way).is_some() {}
        assert_eq!(text(&app, way), last);
    }
}

#[test]
fn a_list_that_is_not_written_starts_with_its_first_item() {
    let (mut app, way) = path_app(true);
    change(&mut app, way, "widths", ItemChange::Add);
    assert_eq!(
        text(&app, way),
        PATH.replace("    ],\n", "    ],\n    widths: [0.0],\n")
    );
}

#[test]
fn rows_tell_what_can_be_added() {
    for is_own in [true, false] {
        let (app, way) = path_app(is_own);
        let problem = |path: &str| row(&app, way, path).items.unwrap().problem;
        assert_eq!(problem("points"), None);
        assert_eq!(problem("widths"), None);
        assert_eq!(problem("ends").as_deref(), Some("End has no default"));
        let pairs = row(&app, way, "pairs");
        match is_own {
            true => assert!(pairs.items.unwrap().problem.is_some()),
            false => assert_eq!(pairs.items, None),
        }
        assert_eq!(row(&app, way, "corners").items, None);
        assert_eq!(row(&app, way, "corners[0]").item, None);
        assert_eq!(row(&app, way, "prices").items, None);
        assert_eq!(row(&app, way, "points[1]").item.unwrap().len, 2);
    }
}

#[test]
fn the_operations_of_the_panel_change_the_scene() {
    let (mut app, way) = path_app(true);
    let args = || {
        OperationArgs::new()
            .with("component", Path::type_path().to_string())
            .with("path", "points".to_string())
    };
    let world = app.world_mut();
    world.run_operation_with::<AddItem>(args()).unwrap();
    fields::settle(&mut app);
    let item = |item: &str| args().with("item", item.to_string());
    let world = app.world_mut();
    let up = item("2").with("by", -2_i64);
    world.run_operation_with::<MoveItem>(up).unwrap();
    fields::settle(&mut app);
    let world = app.world_mut();
    world.run_operation_with::<RemoveItem>(item("1")).unwrap();
    fields::settle(&mut app);
    assert_eq!(
        text(&app, way),
        "#Way\nPath { points: [Spot { x: 0.0, y: 0.0 }, Spot { y: 2.0 }] }\n"
    );
}

#[test]
fn an_item_added_to_a_long_list_of_a_scene_gets_rows() {
    for is_own in [true, false] {
        let (mut app, way) = path_app(is_own);
        for _ in 0..20 {
            change(&mut app, way, "points", ItemChange::Add);
        }
        let has_row = |app: &App, path: &str| {
            let details = app.world().get::<InspectorDetails>(way).unwrap();
            let mut fields = details.0.iter().flat_map(|group| &group.fields);
            fields.any(|field| field.path == path)
        };
        assert!(has_row(&app, "points[15].x"));
        assert!(!has_row(&app, "points[16].x"));
        let args = OperationArgs::new()
            .with("component", Path::type_path().to_string())
            .with("path", "points".to_string());
        let world = app.world_mut();
        world.run_operation_with::<AddItem>(args).unwrap();
        fields::settle(&mut app);
        assert!(has_row(&app, "points[0].x"));
        assert!(has_row(&app, "points[22].x"));
        assert_eq!(row(&app, way, "points").items.unwrap().len, 23);
    }
}
