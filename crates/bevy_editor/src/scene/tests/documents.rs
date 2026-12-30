use bevy_camera_controller::pan_orbit_camera::prelude::PanOrbitCamera;
use bevy_scene_document::{undo_scene_edit, SceneHistory};

use super::*;
use crate::{is_document_unsaved, EditorDocuments, EditorViewportCamera};

fn is_unsaved(world: &World, scene: Entity) -> bool {
    world.get::<SceneHistory>(scene).unwrap().is_unsaved()
}

pub(super) fn open(app: &mut App, name: &str, text: &str) -> Entity {
    let world = app.world_mut();
    let scene = open_scene(world, text).unwrap();
    let document = EditorDocument::new(name).with_save(is_unsaved, |_, _| DocumentSave::Failed);
    world.entity_mut(scene).insert(document);
    show(app, scene);
    scene
}

pub(super) fn show(app: &mut App, scene: Entity) {
    assert!(activate_document(app.world_mut(), scene));
    app.update();
    app.update();
}

fn power(app: &mut App, entity: Entity, value: f32) {
    let value = FieldValue::Number(NumericValue::F32(value));
    edit(app, entity, Lamp::type_path(), "power", value);
}

fn previewed(app: &mut App) -> Vec<Entity> {
    let world = app.world_mut();
    let mut previews = world.query::<&PreviewOf>();
    let mut previewed = previews.iter(world).map(|of| of.0).collect::<Vec<_>>();
    previewed.sort_unstable();
    previewed
}

#[test]
fn scenes_keep_their_history_and_selection_while_another_tab_is_active() {
    let (mut app, room, lamp) = scene_app();
    let hall = open(&mut app, "hall.bsn", "#Hall\nLamp { power: 1.0 }\n");
    assert_eq!(previewed(&mut app), [hall]);
    assert_eq!(selected(&app), None);
    let hall_text = text(&app, hall);

    show(&mut app, room);
    let mut scene = Vec::from([room, lamp]);
    scene.sort_unstable();
    assert_eq!(previewed(&mut app), scene);
    select(&mut app, lamp);
    power(&mut app, lamp, 2.0);
    let room_text = text(&app, room);
    assert_ne!(room_text, SCENE);

    show(&mut app, hall);
    assert_eq!(selected(&app), None);
    select(&mut app, hall);
    power(&mut app, hall, 3.0);
    let run_undo = |app: &mut App| app.world_mut().run_operation::<UndoSceneEdit>();
    run_undo(&mut app).unwrap();
    assert_eq!(text(&app, hall), hall_text);
    assert!(run_undo(&mut app).is_err());
    assert_eq!(text(&app, room), room_text);

    for _ in 0..3 {
        show(&mut app, room);
        assert_eq!(selected(&app), Some(lamp));
        assert!(is_unsaved(app.world(), room));
        show(&mut app, hall);
        assert_eq!(selected(&app), Some(hall));
        assert!(!is_document_unsaved(app.world(), hall));
    }
    show(&mut app, room);
    run_undo(&mut app).unwrap();
    assert_eq!(text(&app, room), SCENE);
    assert!(!is_unsaved(app.world(), room));

    app.world_mut().despawn(room);
    app.update();
    app.update();
    assert_eq!(
        app.world().resource::<EditorDocuments>().active(),
        Some(hall)
    );
    assert_eq!(selected(&app), Some(hall));
    assert_eq!(previewed(&mut app), [hall]);
}

#[test]
fn a_selected_entity_that_is_gone_is_not_selected_again() {
    let (mut app, room, lamp) = scene_app();
    let other = open(&mut app, "other.bsn", "#Other");
    show(&mut app, room);
    power(&mut app, lamp, 2.0);
    let added = bevy_scene_document::duplicate_scene_entity(app.world_mut(), lamp).unwrap();
    select(&mut app, added);
    show(&mut app, other);
    undo_scene_edit(app.world_mut(), room).unwrap();
    show(&mut app, room);
    assert_eq!(selected(&app), None);
}

#[test]
fn each_scene_has_its_own_view() {
    let (mut app, room, _) = scene_app();
    let world = app.world_mut();
    let mut cameras = world.query_filtered::<Entity, With<EditorViewportCamera>>();
    let camera = cameras.single(world).unwrap();
    let position = |app: &App| app.world().get::<Transform>(camera).unwrap().translation;
    let start = position(&app);
    let look_from = |app: &mut App, at: Vec3| {
        let mut camera = app.world_mut().entity_mut(camera);
        camera.insert(Transform::from_translation(at));
        camera
            .get_mut::<PanOrbitCamera>()
            .unwrap()
            .last_anchor_depth = -f64::from(at.x);
        camera.get_mut::<EditorViewportCamera>().unwrap().moved = true;
        app.update();
    };
    let (first, second) = (Vec3::new(7.0, 0.0, 0.0), Vec3::new(9.0, 0.0, 0.0));
    look_from(&mut app, first);
    let other = open(&mut app, "other.bsn", "#Other");
    assert_eq!(position(&app), start);
    look_from(&mut app, second);
    show(&mut app, room);
    assert_eq!(position(&app), first);
    let orbit = app.world().get::<PanOrbitCamera>(camera).unwrap();
    assert_eq!(orbit.last_anchor_depth, -7.0);
    show(&mut app, other);
    assert_eq!(position(&app), second);
}
