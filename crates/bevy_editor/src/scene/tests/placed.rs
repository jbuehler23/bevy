use bevy_asset::AssetServer;
use bevy_inspector::details_panel::ComponentNotes;
use bevy_operations::prelude::*;
use bevy_scene_document::{entities_in_list, undo_scene_edit};
use std::fs;

use super::*;
use crate::{
    files::tests::{files_app, TestFolder},
    is_unattended,
    scene::{
        operations::{select_entities, whole_selection},
        placed::{placed_changes, save::accept},
    },
    ProjectFiles, Unattended,
};

#[derive(Component, Reflect, Default, Clone)]
#[reflect(Component, Default)]
struct Bulb {
    power: f32,
    label: String,
}

const ROOM: &str = "#Room
Transform
Visibility::Inherited
Children [
    #Crate
    Bulb { power: 0.5 }
    Transform { translation: Vec3 { x: 3.0 }, scale: Vec3 { y: 2.0 } }
    Children [
        #Lid
        Transform { translation: Vec3 { y: 1.0 } }
    ]
    --
    #Left
    Transform { translation: Vec3 { x: -4.0, y: 1.0 } }
    --
    #Right
    Transform { translation: Vec3 { x: -2.0, y: 2.0, z: 2.0 } }
]
";

const LAMP: &str = "#Lamp\nBulb { power: 0.5, label: \"desk\" }\nTransform\n";

fn files() -> SceneFiles {
    SceneFiles {
        open: |_, path| Err(format!("{path} was opened")),
        create: |world, path, text| {
            let file = world.resource::<ProjectFiles>().folder().join(path);
            if file.exists() {
                return Err(format!("{path} is there already"));
            }
            fs::write(file, text).map_err(|error| error.to_string())?;
            Ok(path.into())
        },
        change: |world, path, _, change| {
            let file = world.resource::<ProjectFiles>().folder().join(path);
            let before = fs::read_to_string(&file).unwrap();
            let scene = open_scene(world, &before).unwrap();
            let changed = change(world, scene);
            let text = scene_text(world, scene).unwrap().unwrap();
            world.despawn(scene);
            changed?;
            fs::write(file, &text).unwrap();
            world.resource::<AssetServer>().reload(path.to_string());
            Ok(SceneFileStep {
                path: path.into(),
                before,
                after: text,
            })
        },
        replace: |world, path, from, to| {
            let file = world.resource::<ProjectFiles>().folder().join(path);
            if fs::read_to_string(&file).unwrap() != from {
                return Err(format!("{path} was changed since"));
            }
            fs::write(file, to).unwrap();
            world.resource::<AssetServer>().reload(path.to_string());
            Ok(())
        },
    }
}

fn room_app(scene: &str) -> (App, TestFolder, Entity) {
    let folder = TestFolder::new(&[]);
    folder.write("lamp.bsn", LAMP);
    let mut app = files_app(&folder, |app| {
        app.register_type::<Bulb>();
    });
    app.insert_resource(files());
    let world = app.world_mut();
    let room = open_scene(world, scene).unwrap();
    world
        .entity_mut(room)
        .insert(EditorDocument::new("room.bsn"));
    activate_document(world, room);
    settle(&mut app);
    (app, folder, room)
}

fn settle(app: &mut App) {
    for _ in 0..20 {
        app.update();
        std::thread::sleep(core::time::Duration::from_millis(2));
    }
}

fn child(app: &App, parent: Entity, index: usize) -> Entity {
    entities_in_list(app.world(), parent, 0)[index]
}

fn run(app: &mut App, id: &str, args: OperationArgs) -> Result<OperationReply, String> {
    let ran = app.world_mut().run_operation_for_reply(id, args);
    settle(app);
    match ran {
        Ok((OperationOutcome::Canceled, reply)) => Err(reply.problem.unwrap_or_default()),
        Ok((_, reply)) => Ok(reply),
        Err(error) => Err(error.to_string()),
    }
}

fn on(entity: Entity) -> OperationArgs {
    OperationArgs::new().with("entity", entity)
}

fn on_disk(folder: &TestFolder, path: &str) -> String {
    fs::read_to_string(folder.0.join(path)).unwrap()
}

#[test]
fn an_entity_becomes_a_scene_that_is_placed_where_it_was() {
    let (mut app, folder, room) = room_app(ROOM);
    let entity = child(&app, room, 0);
    let args = on(entity).with("path", "crate".to_string());
    run(&mut app, SaveAsScene::ID, args.clone()).unwrap();
    assert_eq!(
        on_disk(&folder, "crate.bsn"),
        "#Crate
Bulb { power: 0.5 }
Transform { scale: Vec3 { y: 2.0 } }
Children [
    #Lid
    Transform { translation: Vec3 { y: 1.0 } }
]
"
    );
    let placed =
        "    :\"crate.bsn\"\n    #Crate\n    Transform { translation: Vec3 { x: 3.0 } }\n    --";
    assert!(text(&app, room).contains(placed), "{}", text(&app, room));
    assert_eq!(selected(&app), Some(entity));
    let preview = preview_of(app.world(), entity).unwrap();
    let transform = *app.world().get::<Transform>(preview).unwrap();
    assert_eq!(transform.translation, Vec3::new(3.0, 0.0, 0.0));
    assert_eq!(transform.scale, Vec3::new(1.0, 2.0, 1.0));
    assert_eq!(app.world().get::<Children>(preview).unwrap().len(), 1);
    assert_eq!(placed_changes(app.world(), entity), Some(Vec::new()));

    let problem = run(&mut app, SaveAsScene::ID, args).err();
    assert!(problem.unwrap().contains("already"));
    undo_scene_edit(app.world_mut(), room).unwrap();
    assert_eq!(text(&app, room), ROOM);
}

#[test]
fn several_entities_become_one_scene_around_their_middle() {
    let (mut app, folder, room) = room_app(ROOM);
    let entities = [child(&app, room, 1), child(&app, room, 2)];
    select_entities(app.world_mut(), entities);
    let args = whole_selection().with("path", "pair.bsn".to_string());
    let reply = run(&mut app, SaveAsScene::ID, args).unwrap();
    assert_eq!(
        on_disk(&folder, "pair.bsn"),
        "#pair
Transform
Visibility::Inherited
Children [
    #Left
    Transform { translation: Vec3 { x: -1.0, y: 0.0, z: -1.0 } }
    --
    #Right
    Transform { translation: Vec3 { x: 1.0, y: 1.0, z: 1.0 } }
]
"
    );
    let placed = child(&app, room, 1);
    let value = reply.value.unwrap();
    assert_eq!(value.downcast_ref::<Entity>(), Some(&placed));
    assert_eq!(entities_in_list(app.world(), room, 0).len(), 2);
    let preview = preview_of(app.world(), placed).unwrap();
    let transform = app.world().get::<Transform>(preview).unwrap();
    assert_eq!(transform.translation, Vec3::new(-3.0, 1.0, 1.0));
    undo_scene_edit(app.world_mut(), room).unwrap();
    assert_eq!(text(&app, room), ROOM);
}

#[test]
fn the_dialog_suggests_a_path_and_shows_why_it_is_refused() {
    let (mut app, folder, room) = room_app(ROOM);
    folder.write("crate.bsn", "");
    let entity = child(&app, room, 0);
    run(&mut app, SaveAsScene::ID, on(entity)).unwrap();
    folder.write("crate_2.bsn", "");
    accept(app.world_mut());
    settle(&mut app);
    assert_eq!(text(&app, room), ROOM);
    let world = app.world_mut();
    let mut texts = world.query::<&bevy_ui::widget::Text>();
    assert!(texts.iter(world).any(|text| text.0.contains("already")));
    fs::remove_file(folder.0.join("crate_2.bsn")).unwrap();
    accept(app.world_mut());
    settle(&mut app);
    assert!(text(&app, room).contains(":\"crate_2.bsn\""));
}

const TWO_LAMPS: &str = "#Room
Children [
    :\"lamp.bsn\"
    #A
    Transform { translation: Vec3 { x: 1.0 } }
    Bulb { power: 2.0 }
    --
    :\"lamp.bsn\"
    #B
]
";

fn power(app: &App, entity: Entity) -> f32 {
    let preview = preview_of(app.world(), entity).unwrap();
    app.world().get::<Bulb>(preview).unwrap().power
}

#[test]
fn a_change_is_reset_or_applied_to_every_place() {
    let (mut app, folder, room) = room_app(TWO_LAMPS);
    let (a, b) = (child(&app, room, 0), child(&app, room, 1));
    assert_eq!((power(&app, a), power(&app, b)), (2.0, 0.5));
    let changes = placed_changes(app.world(), a).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(run(&mut app, ResetToFile::ID, on(b)).is_err());

    let field = on(a)
        .with("component", Bulb::type_path().to_string())
        .with("field", "power".to_string());
    run(&mut app, ResetToFile::ID, field.clone()).unwrap();
    assert_eq!((power(&app, a), power(&app, b)), (0.5, 0.5));
    undo_scene_edit(app.world_mut(), room).unwrap();
    settle(&mut app);

    run(&mut app, ApplyToFile::ID, field).unwrap();
    assert_eq!(on_disk(&folder, "lamp.bsn"), LAMP.replace("0.5", "2.0"));
    assert_eq!((power(&app, a), power(&app, b)), (2.0, 2.0));
    let text = text(&app, room);
    assert!(!text.contains("Bulb {"), "{text}");
    assert!(text.contains("x: 1.0"), "{text}");
}

#[test]
fn undo_and_redo_of_an_applied_change_include_the_file() {
    let (mut app, folder, room) = room_app(TWO_LAMPS);
    let (a, b) = (child(&app, room, 0), child(&app, room, 1));
    let changed = LAMP.replace("0.5", "2.0");
    run(&mut app, ApplyToFile::ID, on(a)).unwrap();
    run(&mut app, UndoSceneEdit::ID, OperationArgs::new()).unwrap();
    assert_eq!(on_disk(&folder, "lamp.bsn"), LAMP);
    assert_eq!(text(&app, room), TWO_LAMPS);
    assert_eq!((power(&app, a), power(&app, b)), (2.0, 0.5));
    run(&mut app, RedoSceneEdit::ID, OperationArgs::new()).unwrap();
    assert_eq!(on_disk(&folder, "lamp.bsn"), changed);
    assert_eq!((power(&app, a), power(&app, b)), (2.0, 2.0));

    let other = changed.replace("desk", "shelf");
    folder.write("lamp.bsn", &other);
    let problem = run(&mut app, UndoSceneEdit::ID, OperationArgs::new()).err();
    assert!(problem.unwrap().contains("changed since. Undo again"));
    assert_ne!(text(&app, room), TWO_LAMPS);
    run(&mut app, UndoSceneEdit::ID, OperationArgs::new()).unwrap();
    assert_eq!(text(&app, room), TWO_LAMPS);
    assert_eq!(on_disk(&folder, "lamp.bsn"), other);
}

#[test]
fn a_path_that_a_scene_cannot_use_is_refused() {
    let (mut app, folder, room) = room_app(ROOM);
    let entity = child(&app, room, 0);
    for path in ["", " ", "parts/", ".bsn", "a#b", "other://a"] {
        let args = on(entity).with("path", path.to_string());
        assert!(run(&mut app, SaveAsScene::ID, args).is_err(), "{path}");
    }
    assert_eq!(text(&app, room), ROOM);
    let args = on(entity).with("path", "./crate".to_string());
    run(&mut app, SaveAsScene::ID, args).unwrap();
    assert!(on_disk(&folder, "crate.bsn").starts_with("#Crate"));
}

#[test]
fn an_entity_that_would_get_another_shape_is_not_grouped() {
    let scene = "#Room
Transform
Children [
    #A
    Transform
    --
    #Stretched
    Transform { scale: Vec3 { y: 3.0 } }
    Children [
        #B
        Transform { rotation: Quat { z: 0.38268343, w: 0.9238795 } }
    ]
]
";
    let (mut app, _folder, room) = room_app(scene);
    let b = child(&app, child(&app, room, 1), 0);
    let entities = [child(&app, room, 0), b];
    select_entities(app.world_mut(), entities);
    let args = whole_selection().with("path", "pair".to_string());
    let problem = run(&mut app, SaveAsScene::ID, args).err();
    assert!(problem.unwrap().contains("another shape"));
    assert_eq!(text(&app, room), scene);
}

#[test]
fn a_scale_is_a_change_of_a_file_without_a_transform() {
    let scene = TWO_LAMPS.replace("x: 1.0 }", "x: 1.0 }, scale: Vec3 { y: 2.0 }");
    let (mut app, folder, room) = room_app(&scene);
    folder.write("lamp.bsn", "#Lamp\nBulb\n");
    app.world().resource::<AssetServer>().reload("lamp.bsn");
    settle(&mut app);
    let (a, b) = (child(&app, room, 0), child(&app, room, 1));
    let changes = placed_changes(app.world(), a).unwrap();
    let paths = changes.iter().map(|change| &*change.path);
    assert_eq!(paths.collect::<Vec<_>>(), ["scale", "power"]);
    run(
        &mut app,
        ApplyToFile::ID,
        on(a).with("field", "scale".to_string()),
    )
    .unwrap();
    for (entity, x) in [(a, 1.0), (b, 0.0)] {
        let preview = preview_of(app.world(), entity).unwrap();
        let transform = app.world().get::<Transform>(preview).unwrap();
        assert_eq!(transform.scale, Vec3::new(1.0, 2.0, 1.0));
        assert_eq!(transform.translation.x, x);
    }
}

#[test]
fn values_of_the_file_are_listed_and_changes_are_noted() {
    let (mut app, _folder, room) = room_app(TWO_LAMPS);
    let (a, b) = (child(&app, room, 0), child(&app, room, 1));
    select(&mut app, b);
    settle(&mut app);
    let notes = |app: &App| app.world().resource::<ComponentNotes>().clone();
    assert!(notes(&app).notes.is_empty());
    let details = app.world().get::<InspectorDetails>(b).unwrap();
    let lamp = details.0.iter().find(|group| group.name == "Bulb").unwrap();
    assert_eq!(
        lamp.fields[0].value,
        FieldValue::Number(NumericValue::F32(0.5))
    );
    let value = FieldValue::Number(NumericValue::F32(0.75));
    edit(&mut app, b, Bulb::type_path(), "power", value);
    settle(&mut app);
    assert!(text(&app, room).ends_with("#B\n    Bulb { power: 0.75 }\n]\n"));
    let noted = notes(&app);
    let note = &noted.notes[Bulb::type_path()];
    assert_eq!(note.fields, ["power"]);
    assert!(note.description.contains("lamp.bsn"));
    assert!(note.description.contains("0.5 -> 0.75"));

    app.world_mut().trigger(FieldMarkEdit {
        entity: b,
        source: InspectorSource::Local,
        component: Bulb::type_path().into(),
        path: "power".into(),
        set: false,
        others: Vec::new(),
    });
    settle(&mut app);
    assert!(text(&app, room).ends_with("#B\n]\n"));
    assert!(notes(&app).notes.is_empty());

    select(&mut app, a);
    settle(&mut app);
    assert_eq!(notes(&app).notes.len(), 1);
    select(&mut app, room);
    settle(&mut app);
    assert_eq!(notes(&app), ComponentNotes::default());
}

#[test]
fn the_list_of_changes_follows_the_scene() {
    let (mut app, _folder, room) = room_app(TWO_LAMPS);
    let a = child(&app, room, 0);
    run(&mut app, ShowSceneChanges::ID, on(a)).unwrap();
    let shown = |app: &mut App, part: &str| {
        let world = app.world_mut();
        let mut texts = world.query::<&bevy_ui::widget::Text>();
        texts.iter(world).any(|text| text.0.contains(part))
    };
    assert!(shown(&mut app, "0.5 -> 2.0"));
    assert!(shown(&mut app, "in 2 places"));
    run(&mut app, ResetToFile::ID, on(a)).unwrap();
    assert!(!shown(&mut app, "0.5 -> 2.0"));
    assert!(shown(&mut app, "Nothing is changed"));
    run(&mut app, UnpackScene::ID, on(a)).unwrap();
    assert!(!shown(&mut app, "Nothing is changed"));
    let text = text(&app, room);
    assert!(
        text.contains("#A\n    Bulb { power: 0.5, label: \"desk\" }"),
        "{text}"
    );
    assert_eq!(text.matches("lamp.bsn").count(), 1);
}

#[test]
fn a_value_that_is_the_same_in_the_file_is_no_change() {
    let (mut app, _folder, room) = room_app(&TWO_LAMPS.replace("2.0", "0.5"));
    let a = child(&app, room, 0);
    assert_eq!(placed_changes(app.world(), a), Some(Vec::new()));
    assert!(run(&mut app, ResetToFile::ID, on(a)).is_err());
}

#[test]
fn a_script_gets_the_changes_as_text() {
    let (mut app, _folder, room) = room_app(TWO_LAMPS);
    app.init_resource::<Unattended>();
    assert!(is_unattended(app.world()));
    let a = child(&app, room, 0);
    let reply = run(&mut app, ShowSceneChanges::ID, on(a)).unwrap();
    let lines = reply.value.unwrap();
    let lines = lines.downcast_ref::<String>().unwrap();
    assert_eq!(lines, "Bulb power: 0.5 -> 2.0");
    let problem = run(&mut app, OpenPlacedScene::ID, on(a)).err();
    assert_eq!(problem.as_deref(), Some("lamp.bsn was opened"));
}
