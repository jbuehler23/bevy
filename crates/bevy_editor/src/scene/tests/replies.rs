use bevy_operations::prelude::*;
use bevy_remote::schemas::dynamic::OpaqueJson;
use bevy_scene_document::{undo_scene_edit, SceneHistory};
use serde_json::{json, Value};

use super::{
    fields::{door_app, settle},
    *,
};
use crate::{scene::selected_entities, ShowDocument, Unattended};

fn run(app: &mut App, id: &str, args: OperationArgs) -> Result<Vec<Entity>, String> {
    let ran = app.world_mut().run_operation_for_reply(id, args);
    let (outcome, reply) = ran.map_err(|error| error.to_string())?;
    if outcome == OperationOutcome::Canceled {
        return Err(reply.problem.unwrap_or_default());
    }
    let Some(value) = reply.value else {
        return Ok(Vec::new());
    };
    Ok(match value.downcast_ref::<Entity>() {
        Some(entity) => Vec::from([*entity]),
        None => value.downcast_ref::<Vec<Entity>>().unwrap().clone(),
    })
}

pub(super) fn set(
    app: &mut App,
    entity: Entity,
    component: &str,
    value: Value,
) -> Result<(), String> {
    let args = OperationArgs::new()
        .with("entity", entity)
        .with("component", String::from(component))
        .with("value", OpaqueJson(Some(value)));
    run(app, SetComponent::ID, args).map(|_| ())
}

#[test]
fn an_operation_replies_with_the_entities_it_made() {
    let (mut app, room, lamp) = scene_app();
    let args = AddEntity::args("#Table").with("entity", room);
    let table = run(&mut app, AddEntity::ID, args).unwrap();
    let children = |app: &App| app.world().get::<Children>(room).unwrap().to_vec();
    assert_eq!(children(&app), [lamp, table[0]]);
    let args = OperationArgs::new().with("entity", lamp);
    let copy = run(&mut app, DuplicateEntity::ID, args).unwrap();
    assert_eq!(children(&app), [lamp, copy[0], table[0]]);
    let args = OperationArgs::new()
        .with("entity", lamp)
        .with("text", String::from("#Chair"));
    let pasted = run(&mut app, PasteEntity::ID, args).unwrap();
    assert_eq!(children(&app)[1], pasted[0]);

    let args = OperationArgs::new()
        .with("entity", lamp)
        .with("name", String::from("no name"));
    let problem = run(&mut app, RenameEntity::ID, args).unwrap_err();
    assert!(problem.contains("no name"), "{problem}");
}

#[test]
fn chosen_entities_are_selected_without_a_step() {
    let (mut app, room, lamp) = scene_app();
    let table = run(&mut app, AddEntity::ID, AddEntity::args("#Table")).unwrap()[0];
    let label = |app: &App| {
        let history = app.world().get::<SceneHistory>(room).unwrap();
        history.undo_label().map(ToString::to_string)
    };
    let last = label(&app);
    let outside = app.world_mut().spawn_empty().id();
    let before = selected_entities(app.world()).collect::<Vec<_>>();
    for wrong in [outside, Entity::PLACEHOLDER] {
        let args = SelectEntities::args([lamp, wrong]);
        let problem = run(&mut app, SelectEntities::ID, args).unwrap_err();
        assert!(problem.contains(&wrong.to_string()), "{problem}");
        assert!(selected_entities(app.world()).eq(before.iter().copied()));
    }
    for (chosen, expected) in [
        (vec![lamp], vec![lamp]),
        (vec![lamp, table, room], vec![lamp, table, room]),
        (vec![table, lamp, table], vec![lamp, table]),
        (vec![], vec![]),
    ] {
        run(&mut app, SelectEntities::ID, SelectEntities::args(chosen)).unwrap();
        app.update();
        let selected = selected_entities(app.world()).collect::<Vec<_>>();
        assert_eq!(selected, expected);
        assert_eq!(label(&app), last);
    }
}

#[test]
fn a_component_is_set_from_a_part_of_its_value() {
    let (mut app, room, lamp) = scene_app();
    set(
        &mut app,
        lamp,
        "Lamp",
        json!({ "power": 2, "label": "Oak" }),
    )
    .unwrap();
    set(
        &mut app,
        lamp,
        "Transform",
        json!({ "translation": [1, 0.25, 0], "scale": { "x": 2 } }),
    )
    .unwrap();
    let written = text(&app, room);
    for part in [
        "Lamp { power: 2.0, label: \"Oak\" }",
        "translation: Vec3 { y: 0.25, x: 1.0 }",
        "scale: Vec3 { x: 2.0 }",
        "// Above the table.",
    ] {
        assert!(written.contains(part), "{part} in {written}");
    }
    set(&mut app, room, Lamp::type_path(), json!({ "power": 3 })).unwrap();
    assert!(text(&app, room).contains("Lamp { power: 3.0 }"));
    undo_scene_edit(app.world_mut(), room).unwrap();
    assert_eq!(text(&app, room), written);

    for (component, value, part) in [
        ("Lamp", json!({ "power": 1, "size": 2 }), "no field `size`"),
        ("Lamp", json!({ "power": "much" }), "`power`"),
        ("Lamp", json!(3), "Expected an object"),
        ("Lantern", json!({}), "`Lantern`"),
    ] {
        let problem = set(&mut app, lamp, component, value).unwrap_err();
        assert!(problem.contains(part), "{problem}");
        assert_eq!(text(&app, room), written);
    }
}

#[test]
fn a_component_that_only_the_project_has_is_set() {
    let (mut app, hall) = door_app("#Hall\n");
    let door = "Door";
    set(&mut app, hall, door, json!({ "width": 3 })).unwrap();
    settle(&mut app);
    assert!(
        text(&app, hall).contains("width: 3.0"),
        "{}",
        text(&app, hall)
    );
    let written = text(&app, hall);
    let problem = set(&mut app, hall, door, json!({ "wings": 3 })).unwrap_err();
    assert!(problem.contains("no field `wings`"), "{problem}");
    assert_eq!(text(&app, hall), written);
}

#[test]
fn nothing_is_asked_while_nobody_is_there_to_answer() {
    let (mut app, room, lamp) = scene_app();
    app.init_resource::<Unattended>();
    let args = || OperationArgs::new().with("entity", lamp);
    for (id, missing) in [
        (RenameEntity::ID, "`name`"),
        (AddComponent::ID, "`component`"),
        (PasteEntity::ID, "`text`"),
    ] {
        let problem = run(&mut app, id, args()).unwrap_err();
        assert!(problem.contains(missing), "{problem}");
    }
    let copied = app
        .world_mut()
        .run_operation_for_reply(CopyEntity::ID, args());
    let copied = copied.unwrap().1.value.unwrap();
    assert!(copied.downcast_ref::<String>().unwrap().contains("#Lamp"));

    let problem = run(&mut app, ShowDocument::ID, ShowDocument::args(lamp)).unwrap_err();
    assert!(problem.contains("not open"), "{problem}");
    run(&mut app, ShowDocument::ID, ShowDocument::args(room)).unwrap();
}
