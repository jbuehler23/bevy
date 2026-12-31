use bevy_clipboard::Clipboard;
use bevy_input::keyboard::Key;
use bevy_operations::{
    args::OperationArgs,
    operation::{Operation, OperationOutcome},
};
use bevy_scene_document::{mark_scene_saved, SceneHistory};

use super::{
    operations::{run, steps, undo},
    several::{named, names, names_below, open_room, room_app, ROOM},
    *,
};
use crate::{
    is_document_unsaved,
    viewport::tests::{all_selected, hold_handles, release_handles, select_all},
    CloseDocument, SaveAllDocuments, SaveDocument, ScaleTool,
};

#[derive(Resource, Default)]
struct Saved(Vec<String>);

fn save_in_memory(app: &mut App, room: Entity) {
    let is_unsaved = |world: &World, scene: Entity| {
        world
            .get::<SceneHistory>(scene)
            .is_some_and(SceneHistory::is_unsaved)
    };
    let document = EditorDocument::new("room.bsn").with_save(is_unsaved, |world, scene| {
        let text = scene_text(world, scene).unwrap().unwrap();
        world.resource_mut::<Saved>().0.push(text);
        mark_scene_saved(world, scene);
        DocumentSave::Saved
    });
    app.init_resource::<Saved>();
    *app.world_mut().get_mut::<EditorDocument>(room).unwrap() = document;
}

fn hold(app: &mut App, entities: &[Entity], x: f32) {
    select_all(app, entities);
    hold_handles(app, TransformGizmoAxis::X, |at| at.translation.x += x);
}

fn press_escape(app: &mut App) {
    let world = app.world_mut();
    let window = world
        .query_filtered::<Entity, With<bevy_window::PrimaryWindow>>()
        .single(world)
        .unwrap();
    world.write_message(KeyboardInput {
        key_code: KeyCode::Escape,
        logical_key: Key::Escape,
        state: ButtonState::Pressed,
        text: None,
        repeat: false,
        window,
        timestamp: core::time::Duration::ZERO,
    });
}

#[test]
fn a_scene_saved_during_a_drag_has_every_entity_where_it_is_seen() {
    let (mut app, room) = room_app();
    save_in_memory(&mut app, room);
    let [a, b, below, c] = named(&app, room, ["A", "B", "Below", "C"]);
    for selected in [vec![a, c], vec![c, b, below]] {
        for saves_all in [false, true] {
            hold(&mut app, &selected, 1.0);
            match saves_all {
                true => run::<SaveAllDocuments>(&mut app, OperationArgs::new()),
                false => run::<SaveDocument>(&mut app, OperationArgs::new()),
            };
            release_handles(&mut app);
            let saved = app.world_mut().resource_mut::<Saved>().0.pop().unwrap();
            assert!(saved.contains("x: 6.0"));
            assert_eq!(saved, text(&app, room));
            assert!(!is_document_unsaved(app.world(), room));
            assert_eq!(steps(&app, room), ["Move 2 Entities"]);
            undo(&mut app);
            assert_eq!(text(&app, room), ROOM);
        }
    }
}

#[test]
fn a_scene_closed_during_a_drag_is_unsaved() {
    let (mut app, room) = room_app();
    save_in_memory(&mut app, room);
    let [b, below] = named(&app, room, ["B", "Below"]);
    hold(&mut app, &[b, below], 1.0);
    run::<CloseDocument>(&mut app, OperationArgs::new());
    assert!(app.world().get_entity(room).is_ok());
    assert!(is_document_unsaved(app.world(), room));
}

#[test]
fn an_entity_copied_during_a_drag_is_where_it_is_seen() {
    let (mut app, room) = room_app();
    app.init_resource::<Clipboard>();
    let [a, c] = named(&app, room, ["A", "C"]);
    hold(&mut app, &[a, c], 1.5);
    run::<CopyEntity>(&mut app, OperationArgs::new());
    release_handles(&mut app);
    let mut clipboard = app.world_mut().resource_mut::<Clipboard>();
    let copied = clipboard.fetch_text().poll_result().unwrap().unwrap();
    assert!(copied.contains("x: 1.5") && copied.contains("x: 6.5"));
}

#[test]
fn the_scene_is_not_changed_by_operations_during_a_drag() {
    let (mut app, room) = room_app();
    let [a, c] = named(&app, room, ["A", "C"]);
    for id in [DeleteEntity::ID, DuplicateEntity::ID, AddEntity::ID] {
        hold(&mut app, &[a, c], 1.5);
        let world = app.world_mut();
        let (outcome, reply) = world
            .run_operation_for_reply(id, OperationArgs::new())
            .unwrap();
        assert_eq!(outcome, OperationOutcome::Canceled, "{id}");
        let problem = "The handles are being dragged";
        assert_eq!(reply.problem.as_deref(), Some(problem), "{id}");
        release_handles(&mut app);
        assert_eq!(steps(&app, room), ["Move 2 Entities"], "{id}");
        assert!(text(&app, room).contains("x: 1.5"));
        undo(&mut app);
        assert_eq!(text(&app, room), ROOM);
    }
}

#[test]
fn escape_brings_everything_back_after_other_steps_during_the_drag() {
    let (mut app, room) = room_app();
    save_in_memory(&mut app, room);
    let [a, c] = named(&app, room, ["A", "C"]);
    let places = |app: &App| text(app, room).replace(" { translation: Vec3 { x: 0.0 } }", "");
    let drag = |app: &mut App, x: f32| {
        hold_handles(app, TransformGizmoAxis::X, |at| at.translation.x += x);
    };
    for selected in [vec![c], vec![a, c]] {
        for is_moved_again in [false, true] {
            hold(&mut app, &selected, 1.0);
            let saved = app.world_mut().run_operation::<SaveDocument>();
            assert_eq!(saved.unwrap(), OperationOutcome::Finished);
            assert!(text(&app, room).contains("x: 6.0"));
            if is_moved_again {
                drag(&mut app, 2.0);
            }
            press_escape(&mut app);
            drag(&mut app, 3.0);
            release_handles(&mut app);
            assert_eq!(places(&app), ROOM);
            undo(&mut app);
            assert!(text(&app, room).contains("x: 6.0"));
            undo(&mut app);
            assert_eq!(text(&app, room), ROOM);
        }
    }

    hold(&mut app, &[a, c], 1.0);
    let rename = SceneEdit::new("Rename");
    edit_scene(app.world_mut(), room, rename, |world| {
        rename_scene_entity(world, c, "D").map_err(|error| error.to_string())
    })
    .unwrap();
    press_escape(&mut app);
    drag(&mut app, 3.0);
    release_handles(&mut app);
    assert_eq!(places(&app), ROOM.replace("#C", "#D"));
}

#[test]
fn a_drag_ends_the_same_way_after_a_step_was_undone_during_it() {
    let (mut app, room) = room_app();
    let [a, c] = named(&app, room, ["A", "C"]);
    hold(&mut app, &[a, c], 1.5);
    bevy_scene_document::undo_scene_edit(app.world_mut(), room).unwrap();
    assert_eq!(text(&app, room), ROOM);
    release_handles(&mut app);
    let moved = text(&app, room);
    assert!(
        moved.contains("x: 1.5") && moved.contains("x: 6.5"),
        "{moved}"
    );
}

#[test]
fn an_entity_taken_out_of_the_scene_during_a_drag_is_not_counted() {
    let (mut app, room) = room_app();
    let [a, b, c] = named(&app, room, ["A", "B", "C"]);
    select_all(&mut app, &[a, b, c]);
    hold_handles(&mut app, TransformGizmoAxis::X, |_| {});
    let taken = SceneEdit::new("Take");
    edit_scene(app.world_mut(), room, taken, |world| {
        bevy_scene_document::remove_scene_entity(world, b);
        Ok::<_, String>(())
    })
    .unwrap();
    hold_handles(&mut app, TransformGizmoAxis::X, |at| {
        at.translation.x += 1.0;
    });
    release_handles(&mut app);
    assert_eq!(steps(&app, room), ["Take", "Move 2 Entities"]);
    undo(&mut app);
    undo(&mut app);
    assert_eq!(text(&app, room), ROOM);
}

#[test]
fn an_entity_that_a_script_despawns_leaves_the_selection() {
    let (mut app, room) = room_app();
    let [a, b, c] = named(&app, room, ["A", "B", "C"]);
    select_all(&mut app, &[a, b, c]);
    app.world_mut().despawn(b);
    app.update();
    app.update();
    assert_eq!(all_selected(&app), [a, c]);
    app.world_mut().despawn(c);
    app.update();
    app.update();
    assert_eq!(all_selected(&app), [a]);
}

#[test]
fn a_scale_keeps_what_is_below_a_flat_parent() {
    let (mut app, _) = room_app();
    let flat = "#Room
Transform
Children [
    #A
    Transform
    --
    #Flat
    Transform { scale: Vec3 { y: 0.0 } }
    Children [
        #On
        Transform { scale: Vec3 { x: 2.0, y: 2.0, z: 2.0 } }
    ]
]
";
    let room = open_room(&mut app, flat, "flat.bsn");
    let [a, on] = named(&app, room, ["A", "On"]);
    select_all(&mut app, &[on, a]);
    run::<ScaleTool>(&mut app, OperationArgs::new());
    hold_handles(&mut app, TransformGizmoAxis::View, |at| at.scale *= 2.0);
    release_handles(&mut app);
    let preview = preview_of(app.world(), on).unwrap();
    let scale = app.world().get::<Transform>(preview).unwrap().scale;
    assert_eq!((scale.x, scale.z), (4.0, 4.0));
    assert!(scale.y >= 2.0, "{scale}");
}

#[test]
fn copies_of_one_list_stay_together() {
    let (mut app, room) = room_app();
    let [a, below, c] = named(&app, room, ["A", "Below", "C"]);
    select_all(&mut app, &[a, below, c]);
    run::<DuplicateEntity>(&mut app, OperationArgs::new());
    assert_eq!(
        names_below(&app, room),
        ["A", "B", "C", "A2", "C2", "Turned"]
    );
    assert_eq!(names(&app, all_selected(&app)), ["A2", "C2", "Below2"]);
}

#[test]
fn an_entity_that_cannot_be_written_does_not_keep_the_others_back() {
    let (mut app, _) = room_app();
    app.register_type::<bevy_light::PointLight>();
    let broken = "#Room
Transform
Children [
    #A
    Transform
    --
    #Broken
    PointLight
    Transform { wrong: 1.0 }
    --
    #C
    Transform { translation: Vec3 { x: 5.0 } }
]
";
    let room = open_room(&mut app, broken, "broken.bsn");
    let [a, lamp, c] = named(&app, room, ["A", "Broken", "C"]);
    for selected in [[a, lamp, c], [a, c, lamp]] {
        select_all(&mut app, &selected);
        hold_handles(&mut app, TransformGizmoAxis::X, |at| {
            at.translation.x += 1.5;
        });
        release_handles(&mut app);
        let moved = text(&app, room);
        assert!(moved.contains("x: 1.5") && moved.contains("x: 6.5"));
        let preview = preview_of(app.world(), lamp).unwrap();
        let shown = app.world().get::<Transform>(preview).unwrap();
        assert_eq!(*shown, Transform::IDENTITY);
        undo(&mut app);
        assert_eq!(text(&app, room), broken);
    }
}

#[test]
fn a_drag_ended_by_escape_leaves_no_step_and_the_next_one_does() {
    let (mut app, room) = room_app();
    let [a, c] = named(&app, room, ["A", "C"]);
    let drag = |app: &mut App, x: f32| {
        hold_handles(app, TransformGizmoAxis::X, |at| at.translation.x += x);
    };
    select_all(&mut app, &[a, c]);
    drag(&mut app, 1.0);
    assert_eq!(steps(&app, room), ["Move 2 Entities"]);
    press_escape(&mut app);
    drag(&mut app, 2.0);
    assert_eq!(text(&app, room), ROOM);
    assert!(steps(&app, room).is_empty());
    drag(&mut app, 3.0);
    release_handles(&mut app);
    assert_eq!(text(&app, room), ROOM);
    assert!(steps(&app, room).is_empty());

    select_all(&mut app, &[a, c]);
    drag(&mut app, 1.5);
    release_handles(&mut app);
    assert_eq!(steps(&app, room), ["Move 2 Entities"]);
    undo(&mut app);
    assert_eq!(text(&app, room), ROOM);
}
