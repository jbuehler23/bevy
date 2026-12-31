use super::*;
use crate::types::Built;
use bevy::{ecs::template::TemplateContext, editor::scene_document::EntitySnapshot};

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Other(u8);

fn fields(live: &mut Live) -> Vec<(String, String)> {
    let differences = live.differences("Spring").into_iter();
    differences.map(|(path, note, _)| (path, note)).collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    let expected = expected.iter();
    expected
        .map(|(path, note)| (path.to_string(), note.to_string()))
        .collect()
}

/// Waits until the scene that the door of the room includes is loaded.
fn wait_for_door(live: &mut Live) {
    live.wait("the included scene", |live| {
        let door = EntitySnapshot::new(live.world(), live.in_scene(3)).unwrap();
        door.included_texts().iter().all(Option::is_some)
    });
}

fn tab(live: &mut Live, path: &str) {
    let world = live.editor.world_mut();
    world
        .run_operation_with::<OpenScene>(OpenScene::args(path.to_owned()))
        .unwrap();
    live.editor.update();
}

#[derive(Component, Reflect)]
#[reflect(Component, FromTemplate)]
struct Doubled(u32);

#[derive(Reflect, Default)]
#[reflect(Template, Default)]
struct DoubledTemplate {
    half: u32,
}

impl FromTemplate for Doubled {
    type Template = DoubledTemplate;
}

impl Template for DoubledTemplate {
    type Output = Doubled;

    fn build_template(&self, _: &mut TemplateContext) -> Result<Doubled> {
        Ok(Doubled(self.half * 2))
    }

    fn clone_template(&self) -> Self {
        Self { half: self.half }
    }
}

#[test]
fn only_what_was_changed_in_the_game_alone_is_written() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let lamp = live.in_game("Lamp")[1];
    let entity = live.in_scene(2);
    live.edit::<Spring>(entity, "damping", &0.75f32);
    live.edit::<Spring>(entity, "rest.x", &4.0f32);
    live.edit::<Spring>(entity, "rest.y", &5.0f32);
    live.select(lamp);
    live.change::<Spring>(lamp, |spring| {
        spring.stiffness = 42.5;
        spring.rest = Vec3::new(6.0, 5.0, 0.0);
    });
    assert_eq!(
        fields(&mut live),
        pairs(&[
            ("stiffness", "Differs"),
            ("damping", "Scene changed"),
            ("rest.x", "Both changed"),
        ])
    );
    let notes = live.world().resource::<ComponentNotes>().notes.clone();
    let note = &notes[&ComponentKey::from(Spring::type_path())];
    assert_eq!(note.text, "Differs, Scene changed, Both changed");
    assert!(
        note.description.contains(
            "rest.x: 4.0 in the scene, 6.0 in the game. It is not written: The scene was changed too"
        ),
        "{note:?}"
    );

    live.write("Spring").unwrap();
    let text = scene_text(live.world(), entity).unwrap().unwrap();
    for part in ["stiffness: 42.5", "damping: 0.75", "x: 4.0", "y: 5.0"] {
        assert!(text.contains(part), "{part} {text}");
    }
    let problem = live.write("Spring").unwrap_err();
    assert!(
        problem.contains("damping") && problem.contains("rest.x"),
        "{problem}"
    );

    live.revert("Spring").unwrap();
    live.wait("the game takes them", |live| {
        let spring = live.spring(lamp);
        spring.damping == 0.75 && spring.rest == Vec3::new(4.0, 5.0, 0.0)
    });
    assert_eq!(live.spring(lamp).stiffness, 42.5);
}

#[test]
fn a_written_field_can_be_tuned_and_written_again() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let lamp = live.in_game("Lamp")[1];
    let entity = live.in_scene(2);
    let root = live.in_scene(0);
    live.select(lamp);
    let start = live.text();
    live.change::<Spring>(lamp, |spring| spring.stiffness = 40.0);
    live.write("Spring").unwrap();
    let first = live.text();
    live.change::<Spring>(lamp, |spring| spring.stiffness = 41.0);
    live.write("Spring").unwrap();
    assert!(live.text().contains("stiffness: 41.0"));

    undo_scene_edit(live.editor.world_mut(), root).unwrap();
    assert_eq!(live.text(), first);
    live.editor.update();
    assert_eq!(fields(&mut live), pairs(&[("stiffness", "Differs")]));
    undo_scene_edit(live.editor.world_mut(), root).unwrap();
    assert_eq!(live.text(), start);
    live.editor.update();
    assert_eq!(fields(&mut live), pairs(&[("stiffness", "Differs")]));
    live.write("Spring").unwrap();
    assert!(live.text().contains("stiffness: 41.0"));

    live.edit::<Spring>(entity, "stiffness", &50.0f32);
    assert_eq!(fields(&mut live), pairs(&[("stiffness", "Scene changed")]));
    live.change::<Spring>(lamp, |spring| spring.stiffness = 60.0);
    assert_eq!(fields(&mut live), pairs(&[("stiffness", "Both changed")]));
    let text = live.text();
    live.write("Spring").unwrap_err();
    assert_eq!(live.text(), text);
}

#[test]
fn an_included_scene_that_is_saved_after_the_start_is_not_overwritten() {
    let mut live = Live::new(&["room.bsn"]);
    wait_for_door(&mut live);
    live.play("room.bsn", 1);
    let door = live.in_game("Door")[0];
    live.select(door);
    let path = live.folder.0.join("game/assets/door.bsn");
    let saved = DOOR.replace("stiffness: 5.0", "stiffness: 8.0, damping: 0.6");
    fs::write(path, saved).unwrap();
    live.world().resource::<AssetServer>().reload("door.bsn");
    live.wait("the included scene", |live| {
        let notes = live.world().resource::<ComponentNotes>();
        !notes.notes.is_empty()
    });
    let text = live.text();
    let both = [("stiffness", "Scene changed"), ("damping", "Scene changed")];
    assert_eq!(fields(&mut live), pairs(&both));
    live.write("Spring").unwrap_err();
    assert_eq!(live.text(), text);
    live.change::<Spring>(door, |spring| {
        spring.damping = 0.7;
        spring.rest.x = 1.0;
    });
    assert_eq!(
        fields(&mut live),
        pairs(&[
            ("stiffness", "Scene changed"),
            ("damping", "Both changed"),
            ("rest.x", "Differs"),
        ])
    );
    live.write("Spring").unwrap();
    let text = live.text();
    assert!(text.contains("x: 1.0"), "{text}");
    assert!(!text.contains("0.7") && !text.contains("5.0"), "{text}");
}

#[test]
fn values_of_an_included_scene_that_was_not_saved_are_not_certain() {
    let mut live = Live::new(&["door.bsn", "room.bsn"]);
    tab(&mut live, "door.bsn");
    let handle = live.in_scene(1);
    let world = live.editor.world_mut();
    edit_scene(world, handle, SceneEdit::new("Delete"), |world| {
        remove_scene_entity(world, handle).ok_or_else(String::new)
    })
    .unwrap();
    tab(&mut live, "room.bsn");
    wait_for_door(&mut live);
    live.play("room.bsn", 1);
    let door = live.in_game("Door")[0];
    live.select(door);
    live.change::<Spring>(door, |spring| spring.stiffness = 6.0);
    assert_eq!(fields(&mut live), pairs(&[("stiffness", "Not writable")]));
    let problem = live.write("Spring").unwrap_err();
    assert!(problem.contains("is not certain"), "{problem}");
    live.revert("Spring").unwrap();
    live.wait("the game takes them", |live| {
        live.spring(door).stiffness == 5.0
    });
}

#[test]
fn defaults_of_another_program_are_not_certain() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let lamp = live.in_game("Lamp")[0];
    live.select(lamp);
    live.change::<Spring>(lamp, |spring| {
        spring.stiffness = 21.0;
        spring.damping = 0.2;
    });
    let differ = pairs(&[("stiffness", "Differs"), ("damping", "Differs")]);
    assert_eq!(fields(&mut live), differ);

    let describe = |live: &mut Live, new: Arc<SchemaRegistry>| {
        let world = live.editor.world_mut();
        world.insert_resource(SceneTypes::new(new.clone()));
        world.resource_mut::<ProjectTypes>().types = Some(new);
        live.editor.update();
    };
    let same = live.types();
    describe(&mut live, same);
    assert_eq!(fields(&mut live), differ);

    live.game.register_type::<Other>();
    live.game.world_mut().register_component::<Other>();
    let other = live.types();
    describe(&mut live, other);
    assert_eq!(
        fields(&mut live),
        pairs(&[("stiffness", "Differs"), ("damping", "Not writable")])
    );
}

#[test]
fn a_scene_is_not_edited_by_other_operations_while_the_game_is_shown() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 2);
    let lamp = live.in_scene(1);
    live.select_in_scene(vec![lamp]);
    let text = live.text();
    for id in [
        "scene.entity.add",
        "scene.entity.paste",
        "scene.entity.delete",
        "scene.entity.duplicate",
    ] {
        let args = match id {
            "scene.entity.paste" => OperationArgs::new().with("text", "#Pasted".to_owned()),
            _ => OperationArgs::new(),
        };
        let world = live.editor.world_mut();
        let reason = world.operation_unavailable_reason(id, args.clone());
        assert_eq!(
            reason.unwrap().as_deref(),
            Some("The panels do not show the scene"),
            "{id}"
        );
        assert!(world.run_operation_for_reply(id, args).is_err(), "{id}");
    }
    assert_eq!(live.text(), text);
}

#[test]
fn a_change_that_the_game_cannot_take_is_not_written() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let lamp = live.in_game("Lamp")[1];
    live.select(lamp);
    let text = live.text();
    for (component, value) in [
        (
            "Transform",
            json!({ "scale": [9.0, 9.0, 9.0], "translation": "x" }),
        ),
        (
            "Transform",
            json!({ "translation": { "x": 9.0, "y": "x" } }),
        ),
        ("Spring", json!({ "damping": 9.0, "stiffness": "x" })),
    ] {
        let args = OperationArgs::new()
            .with("component", component.to_owned())
            .with("value", OpaqueJson(Some(value)));
        assert!(live.run::<SetGameComponent>(args).is_err());
        live.refusal(component);
        live.update();
        live.refusal(component);
    }
    assert_eq!(live.text(), text);
}

#[test]
fn a_component_with_a_mistake_in_the_scene_is_not_written() {
    let room = ROOM.replace("Mark(1.0)", "Mark(1.0, 2.0)");
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let lamp = live.in_game("Lamp")[1];
    live.select(lamp);
    live.change::<Mark>(lamp, |mark| mark.0 = 3.0);
    let entity = live.in_scene(2);
    let mut read = World::new();
    let wrong = bevy::editor::scene_document::spawn_scene_text(&mut read, &room).unwrap();
    let wrong = scene_entities(&read, wrong)[2];
    let wrong = read.get::<SceneNode>(wrong).unwrap().clone();
    live.editor.world_mut().entity_mut(entity).insert(wrong);
    live.editor.update();
    assert_eq!(
        live.refusal("Mark"),
        "The component has a mistake in the scene"
    );
}

#[test]
fn a_component_that_is_written_in_another_form_is_not_written() {
    let room = "#Room Doubled { half: 2 } Spring Children [ #Lamp Spring ]";
    let mut live = Live::with(&[("room.bsn", room)], &[]);
    live.editor
        .register_type::<Doubled>()
        .register_type::<DoubledTemplate>();
    tab(&mut live, "room.bsn");
    live.play("room.bsn", 1);
    let room = live.in_game("Room")[0];
    live.select(room);
    live.change::<Doubled>(room, |doubled| doubled.0 = 6);
    let reason = live.refusal("Doubled");
    assert!(reason.contains("written in another form"), "{reason}");
}

#[test]
fn values_from_a_scene_that_is_not_loaded_are_not_compared() {
    let room = ":\"door.bsn\" #Room Spring { stiffness: 1.0 } Children [ #Lamp Spring ]";
    let mut live = Live::with(&[("room.bsn", room)], &["room.bsn"]);
    live.wait("the failure", |live| {
        let root = live.in_scene(0);
        let node = live.world().get::<SceneNode>(root);
        node.is_some() && bevy::editor::scene_document::is_include_unknown(live.world(), root)
    });
    live.folder.write("played/door.bsn", DOOR);
    live.play("room.bsn", 1);
    let room = live.in_game("Room")[0];
    live.select(room);
    live.change::<Spring>(room, |spring| {
        spring.stiffness = 2.0;
        spring.damping = 0.9;
    });
    assert_eq!(fields(&mut live), pairs(&[("stiffness", "Differs")]));
    let compared = live.compare("Spring");
    let left_out = compared["left_out"].as_array().unwrap().iter();
    let mut damping = left_out.filter(|field| field["path"] == "damping");
    assert_eq!(
        damping.next().unwrap()["reason"],
        "The value in the scene is not known"
    );
    live.write("Spring").unwrap();
    let text = live.text();
    assert!(
        text.contains("stiffness: 2.0") && !text.contains("damping"),
        "{text}"
    );
}

#[test]
fn the_types_of_the_program_are_known_until_it_is_built_again() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let executable = live.folder.0.join("program");
    let metadata = || fs::metadata(&executable).unwrap();
    fs::write(&executable, "one").unwrap();
    let written = (metadata().modified().unwrap(), metadata().len());
    let built = Built {
        executable: executable.clone(),
        written: Some(written),
        program: executable.clone(),
        libraries: Vec::new(),
        takes_scene: true,
        takes_remote: true,
    };
    let mut is_known = |activity: Activity| {
        let world = live.editor.world_mut();
        world.resource_mut::<ProjectTypes>().activity = activity;
        let mut play = world.resource_mut::<Play>();
        let launch = play.launch.as_mut().unwrap();
        launch.types = None;
        launch.program = Some(built.clone());
        live.editor.update();
        has_program_types(live.world())
    };
    assert!(is_known(Activity::Ready));
    assert!(!is_known(Activity::Asking));
    fs::write(&executable, "another").unwrap();
    assert!(!is_known(Activity::Ready));
}
