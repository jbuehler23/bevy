use bevy_camera::{
    visibility::{Visibility, VisibilityPlugin},
    Camera3d,
};
use bevy_inspector::{entity_tree::HiddenEdit, InspectorHidden, InspectorLocked};
use bevy_light::DirectionalLight;
use bevy_math::Vec2;
use bevy_mesh::skinning::SkinnedMeshInverseBindposes;
use bevy_operations::{
    args::OperationArgs,
    operation::{Operation, OperationOutcome},
};
use bevy_scene_document::{rename_scene_entity, SceneHistory};

use super::{
    operations::{is_available, letter, of, press, redo, run, steps, undo},
    several::named,
    *,
};
use crate::{
    is_document_unsaved,
    viewport::tests::{
        all_selected, drag_handles, select_all,
        selection::{drag_box, screen},
    },
    HideEntity, HideOthers, LockEntity, SceneMarks, ShowAll, ShowEntity, ShowHidden,
    ToggleOverlays, UnlockAll, UnlockEntity,
};

const ROOM: &str = "#Room
Transform
Children [
    #Wall
    Transform { translation: Vec3 { z: 1.5 } }
    Visibility::Inherited
    Children [
        #Picture
        Transform
        Visibility::Visible
        --
        #Nail
        Transform
        Visibility::Hidden
    ]
    --
    #Lamp
    Transform
    Visibility::Inherited
]
";

fn room_app() -> (App, Entity) {
    let mut app = app_with(|app| {
        app.init_asset::<SkinnedMeshInverseBindposes>()
            .add_plugins((EditorScenePlugin, VisibilityPlugin))
            .add_systems(AfterDrag, write_dragged_transforms)
            .register_type::<Name>()
            .register_type::<Children>()
            .register_type::<Transform>()
            .register_type::<Visibility>();
        app.world_mut()
            .spawn((Camera3d::default(), Transform::from_xyz(0.0, 0.0, 5.0)));
    });
    let world = app.world_mut();
    let room = open_scene(world, ROOM).unwrap();
    let is_unsaved = |world: &World, scene: Entity| {
        let history = world.get::<SceneHistory>(scene);
        history.is_some_and(SceneHistory::is_unsaved)
    };
    let document =
        EditorDocument::new("room.bsn").with_save(is_unsaved, |_, _| DocumentSave::Saved);
    world.entity_mut(room).insert(document);
    activate_document(world, room);
    app.update();
    let [wall, lamp] = named(&app, room, ["Wall", "Lamp"]);
    for (entity, size) in [(wall, 1.0), (lamp, 0.8)] {
        let mesh = Mesh::from(Cuboid::new(size, size, size));
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        let half = Vec3::splat(size / 2.0);
        let preview = preview_of(app.world(), entity).unwrap();
        app.world_mut().entity_mut(preview).insert((
            Mesh3d(mesh),
            Aabb::from_min_max(-half, half),
            bevy_camera::visibility::NoFrustumCulling,
        ));
    }
    settle(&mut app);
    (app, room)
}

fn settle(app: &mut App) {
    for _ in 0..3 {
        app.update();
    }
}

fn is_shown(app: &App, entity: Entity) -> bool {
    let preview = preview_of(app.world(), entity).unwrap();
    app.world()
        .get::<InheritedVisibility>(preview)
        .unwrap()
        .get()
}

fn is_hidden(app: &App, entity: Entity) -> bool {
    app.world().get::<InspectorHidden>(entity).is_some()
}

fn is_locked(app: &App, entity: Entity) -> bool {
    app.world().get::<InspectorLocked>(entity).is_some()
}

fn problem<O: Operation>(app: &mut App, args: OperationArgs) -> String {
    let reason = app.world_mut().operation_unavailable_reason(O::ID, args);
    reason.unwrap().unwrap()
}

#[test]
fn the_eye_hides_an_entity_and_its_children_in_the_view_and_not_in_the_scene() {
    let (mut app, room) = room_app();
    let [wall, picture, nail, lamp] = named(&app, room, ["Wall", "Picture", "Nail", "Lamp"]);
    let shown = |app: &App| [wall, picture, nail, lamp].map(|entity| is_shown(app, entity));
    assert_eq!(shown(&app), [true, true, false, true]);

    for (hidden, expected) in [
        (true, [false, false, false, true]),
        (false, [true, true, false, true]),
    ] {
        let entity = wall;
        app.world_mut().trigger(HiddenEdit { entity, hidden });
        settle(&mut app);
        assert_eq!(shown(&app), expected);
        assert_eq!(text(&app, room), ROOM);
        assert!(steps(&app, room).is_empty());
        assert!(!is_document_unsaved(app.world(), room));
        let preview = preview_of(app.world(), wall).unwrap();
        let value = app.world().get::<Visibility>(preview);
        assert_eq!(value, Some(&Visibility::Inherited));
    }
}

#[test]
fn a_hidden_entity_stays_hidden_while_its_scene_is_edited() {
    let (mut app, room) = room_app();
    let [wall, picture] = named(&app, room, ["Wall", "Picture"]);
    run::<HideEntity>(&mut app, of(wall));
    let args = of(wall).with("scene", "#New\nVisibility::Visible".to_string());
    run::<AddEntity>(&mut app, args);
    settle(&mut app);
    let [new] = named(&app, room, ["New"]);
    assert!(!is_shown(&app, new));
    run::<DeleteEntity>(&mut app, of(wall));
    undo(&mut app);
    settle(&mut app);
    assert!(is_hidden(&app, wall));
    assert!(!is_shown(&app, wall) && !is_shown(&app, picture));
    redo(&mut app);
    undo(&mut app);
    run::<ShowEntity>(&mut app, of(wall));
    settle(&mut app);
    assert!(is_shown(&app, wall) && is_shown(&app, picture));
}

#[test]
fn clicks_and_boxes_look_through_hidden_and_locked_entities() {
    let (mut app, room) = room_app();
    let [wall, lamp] = named(&app, room, ["Wall", "Lamp"]);
    run::<ToggleOverlays>(&mut app, OperationArgs::new());
    let everything = |app: &mut App| {
        drag_box(app, Vec2::new(2.0, 2.0), Vec2::new(398.0, 298.0));
        let mut selected = all_selected(app);
        selected.retain(|entity| [wall, lamp].contains(entity));
        selected
    };
    let at = screen(&mut app, Vec3::ZERO);
    let on_wall = |app: &mut App| {
        select_all(app, &[]);
        click(app, at);
        selected(app)
    };
    assert_eq!(on_wall(&mut app), Some(wall));
    assert_eq!(everything(&mut app), [wall, lamp]);

    run::<HideEntity>(&mut app, of(wall));
    settle(&mut app);
    assert_eq!(on_wall(&mut app), Some(lamp));
    assert_eq!(everything(&mut app), [lamp]);
    run::<ShowAll>(&mut app, OperationArgs::new());
    settle(&mut app);
    assert_eq!(on_wall(&mut app), Some(wall));

    run::<LockEntity>(&mut app, of(wall));
    settle(&mut app);
    assert!(is_shown(&app, wall));
    assert_eq!(on_wall(&mut app), Some(lamp));
    assert_eq!(everything(&mut app), [lamp]);
    run::<LockEntity>(&mut app, of(room));
    assert_eq!(on_wall(&mut app), None);
    run::<UnlockAll>(&mut app, OperationArgs::new());
    assert_eq!(on_wall(&mut app), Some(wall));
}

#[test]
fn a_locked_entity_is_not_moved_or_deleted_but_its_values_can_be_edited() {
    let (mut app, room) = room_app();
    let [wall, picture, lamp] = named(&app, room, ["Wall", "Picture", "Lamp"]);
    run::<LockEntity>(&mut app, of(wall));
    assert_eq!(text(&app, room), ROOM);
    assert!(steps(&app, room).is_empty());

    for locked in [wall, picture] {
        select_all(&mut app, &[locked]);
        assert_eq!(all_selected(&app), [locked]);
        assert!(!is_available::<DeleteEntity>(&mut app));
        let world = app.world_mut();
        let mut handles = world.query_filtered::<(), With<TransformGizmoFocus>>();
        assert_eq!(handles.iter(world).count(), 0);
    }
    assert!(problem::<DeleteEntity>(&mut app, of(picture)).contains("Picture is locked"));
    assert!(problem::<DeleteEntity>(&mut app, of(wall)).contains("Wall is locked"));

    select_all(&mut app, &[wall, lamp]);
    drag_handles(&mut app, TransformGizmoAxis::X, |at| {
        at.translation.x += 2.0;
    });
    assert_eq!(steps(&app, room), ["Move Lamp"]);

    let x = FieldValue::Number(NumericValue::F32(3.0));
    edit(&mut app, wall, Transform::type_path(), "translation.x", x);
    assert_eq!(steps(&app, room).len(), 2);
    assert!(text(&app, room).contains("x: 3.0"));

    run::<UnlockEntity>(&mut app, of(wall));
    assert_eq!(
        run::<DeleteEntity>(&mut app, of(wall)),
        OperationOutcome::Finished
    );
}

#[test]
fn an_entity_above_a_locked_one_is_not_deleted() {
    let (mut app, room) = room_app();
    let [wall, picture] = named(&app, room, ["Wall", "Picture"]);
    run::<LockEntity>(&mut app, of(picture));
    assert!(problem::<DeleteEntity>(&mut app, of(wall)).contains("Picture is locked"));
}

#[test]
fn hiding_the_others_leaves_the_selected_and_what_is_above_them() {
    let (mut app, room) = room_app();
    let [wall, picture, nail, lamp] = named(&app, room, ["Wall", "Picture", "Nail", "Lamp"]);
    let hidden = |app: &App| {
        let marked = [room, wall, picture, nail, lamp];
        marked.map(|entity| is_hidden(app, entity))
    };
    select_all(&mut app, &[picture]);
    run::<HideEntity>(&mut app, OperationArgs::new());
    run::<HideOthers>(&mut app, OperationArgs::new());
    assert_eq!(hidden(&app), [false, false, false, true, true]);
    select_all(&mut app, &[wall, lamp]);
    run::<HideOthers>(&mut app, OperationArgs::new());
    assert_eq!(hidden(&app), [false; 5]);
}

#[test]
fn keys_hide_the_selected_entities_and_show_them_again() {
    let (mut app, room) = room_app();
    let [wall, lamp] = named(&app, room, ["Wall", "Lamp"]);
    select_all(&mut app, &[wall]);
    letter(&mut app, &[], KeyCode::KeyH, "h");
    assert!(is_hidden(&app, wall) && !is_hidden(&app, lamp));
    letter(&mut app, &[KeyCode::AltLeft], KeyCode::KeyH, "h");
    assert!(!is_hidden(&app, wall));
    press(
        &mut app,
        &[KeyCode::ShiftLeft],
        KeyCode::KeyH,
        bevy_input::keyboard::Key::Character("H".into()),
    );
    assert!(!is_hidden(&app, wall) && is_hidden(&app, lamp));
}

#[test]
fn an_operation_that_would_show_or_unlock_nothing_says_why() {
    let (mut app, room) = room_app();
    let [wall, picture] = named(&app, room, ["Wall", "Picture"]);
    let none = OperationArgs::new;
    assert!(problem::<ShowAll>(&mut app, none()).contains("Nothing is hidden"));
    assert!(problem::<UnlockAll>(&mut app, none()).contains("Nothing is locked"));
    assert!(problem::<ShowEntity>(&mut app, of(wall)).contains("Wall is not hidden"));
    run::<HideEntity>(&mut app, of(wall));
    run::<LockEntity>(&mut app, of(wall));
    let hidden = problem::<ShowEntity>(&mut app, of(picture));
    assert!(hidden.contains("with Wall, which is above it"), "{hidden}");
    let locked = problem::<UnlockEntity>(&mut app, of(picture));
    assert!(locked.contains("with Wall, which is above it"), "{locked}");
}

#[test]
fn marks_are_found_again_by_the_path_of_the_entity() {
    let text = "#Room
Children [
    #Box
    --
    #Box
    Children [
        Transform
        --
        #Lid
    ]
    --
    Transform
    --
    Transform
]
";
    let (mut app, _) = room_app();
    let open = |app: &mut App| {
        let room = open_scene(app.world_mut(), text).unwrap();
        app.world_mut().flush();
        room
    };
    let below = |app: &App, entity: Entity, index: usize| {
        app.world().get::<Children>(entity).unwrap()[index]
    };
    let room = open(&mut app);
    let second = below(&app, room, 1);
    let hidden = [room, below(&app, second, 1), below(&app, room, 3)];
    for entity in hidden {
        app.world_mut().entity_mut(entity).insert(InspectorHidden);
    }
    let locked = [second, below(&app, second, 0)];
    for entity in locked {
        app.world_mut().entity_mut(entity).insert(InspectorLocked);
    }
    let marks = SceneMarks::of(app.world(), room);
    assert_eq!(marks.hidden, ["/", "/Box:1/Lid", "/:1"]);
    assert_eq!(marks.locked, ["/Box:1", "/Box:1/:0"]);

    let again = open(&mut app);
    marks.apply(app.world_mut(), again);
    assert_eq!(SceneMarks::of(app.world(), again), marks);
    let lid = below(&app, below(&app, again, 1), 1);
    assert!(is_hidden(&app, lid) && !is_locked(&app, lid));

    let second = below(&app, again, 1);
    rename_scene_entity(app.world_mut(), second, "Crate").unwrap();
    let renamed = SceneMarks::of(app.world(), again);
    assert_eq!(renamed.hidden, ["/", "/Crate/Lid", "/:1"]);

    let gone = SceneMarks {
        hidden: ["/Gone".into(), "/Box/Gone".into()].into(),
        locked: Vec::new(),
    };
    gone.apply(app.world_mut(), again);
    assert!(SceneMarks::of(app.world(), again).is_empty());
}

#[test]
fn what_is_hidden_is_shown_while_something_asks_for_it() {
    let (mut app, room) = room_app();
    let [wall, nail] = named(&app, room, ["Wall", "Nail"]);
    run::<HideEntity>(&mut app, of(wall));
    let asks = app.world_mut().spawn(ShowHidden).id();
    settle(&mut app);
    assert!(is_shown(&app, wall) && !is_shown(&app, nail));
    app.world_mut().despawn(asks);
    settle(&mut app);
    assert!(!is_shown(&app, wall));
}

#[test]
fn a_scene_whose_lights_are_all_hidden_is_lit_for_the_editor_camera() {
    let (mut app, room) = room_app();
    let [lamp] = named(&app, room, ["Lamp"]);
    let preview = preview_of(app.world(), lamp).unwrap();
    app.world_mut()
        .spawn((DirectionalLight::default(), ChildOf(preview)));
    settle(&mut app);
    let lights = |app: &mut App| {
        let world = app.world_mut();
        world.query::<&DirectionalLight>().iter(world).count()
    };
    assert_eq!(lights(&mut app), 1);
    run::<HideEntity>(&mut app, of(lamp));
    settle(&mut app);
    assert_eq!(lights(&mut app), 2);
}

#[test]
fn what_changes_below_a_hidden_entity_stays_hidden() {
    let (mut app, room) = room_app();
    let [wall, picture, lamp] = named(&app, room, ["Wall", "Picture", "Lamp"]);
    let [wall_preview, picture_preview, lamp_preview] =
        [wall, picture, lamp].map(|entity| preview_of(app.world(), entity).unwrap());
    run::<HideEntity>(&mut app, of(wall));
    settle(&mut app);
    let is_shown = |app: &App, entity: Entity| {
        app.world()
            .get::<InheritedVisibility>(entity)
            .unwrap()
            .get()
    };

    app.world_mut()
        .entity_mut(picture_preview)
        .insert(Visibility::Hidden);
    app.update();
    app.world_mut()
        .entity_mut(picture_preview)
        .insert(Visibility::Visible);
    app.update();
    assert!(!is_shown(&app, picture_preview));

    let parent = ChildOf(picture_preview);
    let added = app.world_mut().spawn((Visibility::Visible, parent)).id();
    app.update();
    assert!(!is_shown(&app, added));

    app.world_mut()
        .entity_mut(added)
        .insert(ChildOf(lamp_preview));
    settle(&mut app);
    assert!(is_shown(&app, added));

    app.world_mut()
        .entity_mut(added)
        .insert(ChildOf(wall_preview));
    app.update();
    assert!(!is_shown(&app, added));

    app.world_mut().entity_mut(added).remove::<ChildOf>();
    settle(&mut app);
    assert!(is_shown(&app, added));
}
