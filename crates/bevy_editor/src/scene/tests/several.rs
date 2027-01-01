use core::f32::consts::FRAC_PI_2;

use bevy_camera::{
    primitives::Aabb,
    visibility::{InheritedVisibility, Visibility},
    Camera3d,
};
use bevy_clipboard::Clipboard;
use bevy_input::keyboard::Key;
use bevy_input_focus::{FocusCause, InputFocus};
use bevy_inspector::row_drag::{EntityRowDropped, EntityRowPlace};
use bevy_light::{DirectionalLight, PointLight, RectLight, SpotLight};
use bevy_math::{DVec3, Quat, Vec2};
use bevy_operations::{
    args::OperationArgs,
    operation::{Operation, OperationOutcome},
    palette::OperationPalette,
};
use bevy_picking::pointer::PointerButton;
use bevy_scene_document::{scene_text, spawn_scene_text, SceneHistory};
use bevy_transform::{components::GlobalTransform, helper::TransformHelper};
use bevy_ui_widgets::{MenuPopup, ModalDialog, TextInput};

use super::{
    operations::{is_available, letter, of, press, redo, run, send, steps, undo, CTRL},
    shapes::shapes_app,
    *,
};
use crate::{
    viewport::{
        tests::{
            all_selected, drag_handles, hold_handles, release_handles, select_all,
            selection::drag_box, viewport_camera,
        },
        CameraDrag,
    },
    EditorHandles, EditorPivot, EditorSnapping, RotateTool, ScaleTool,
};

pub(super) const ROOM: &str = "#Room
Transform
Children [
    #A
    Transform
    --
    #B
    Transform { translation: Vec3 { x: 2.0 } }
    Children [
        #Below
        Transform { translation: Vec3 { y: 1.0 } }
    ]
    --
    #C
    Transform { translation: Vec3 { x: 5.0 } }
    --
    #Turned
    Transform {
        translation: Vec3 { z: -3.0 },
        rotation: Quat { y: 0.70710677, w: 0.70710677 },
        scale: Vec3 { x: 2.0, y: 2.0, z: 2.0 },
    }
    Children [
        #D
        Transform { translation: Vec3 { x: 1.0 } }
        --
        #E
        Transform { translation: Vec3 { y: 1.0, z: 1.0 } }
    ]
]
";

pub(super) fn open_room(app: &mut App, text: &str, location: &str) -> Entity {
    let world = app.world_mut();
    let room = open_scene(world, text).unwrap();
    let document = EditorDocument::new(location);
    world.entity_mut(room).insert(document);
    activate_document(world, room);
    for _ in 0..3 {
        app.update();
    }
    room
}

pub(super) fn room_app() -> (App, Entity) {
    room_app_with(|_| {})
}

pub(super) fn room_app_with(setup: impl FnOnce(&mut App)) -> (App, Entity) {
    let mut app = app_with(|app| {
        setup(app);
        app.add_plugins(EditorScenePlugin)
            .add_systems(AfterDrag, write_dragged_transforms)
            .register_type::<Name>()
            .register_type::<Children>()
            .register_type::<Transform>();
    });
    let room = open_room(&mut app, ROOM, "room.bsn");
    (app, room)
}

pub(super) fn named<const N: usize>(app: &App, root: Entity, names: [&str; N]) -> [Entity; N] {
    names.map(|name| find(app, root, name).unwrap())
}

pub(super) fn find(app: &App, root: Entity, name: &str) -> Option<Entity> {
    let world = app.world();
    let children = world.get::<Children>(root).into_iter().flatten();
    if label_of(world, root) == name {
        return Some(root);
    }
    children.copied().find_map(|child| find(app, child, name))
}

pub(super) fn names(app: &App, entities: impl IntoIterator<Item = Entity>) -> Vec<String> {
    let entities = entities.into_iter();
    entities
        .map(|entity| label_of(app.world(), entity))
        .collect()
}

pub(super) fn names_below(app: &App, parent: Entity) -> Vec<String> {
    let children = app.world().get::<Children>(parent);
    names(app, children.into_iter().flatten().copied())
}

/// Where the preview of an entity is in the world.
pub(super) fn place(app: &mut App, entity: Entity) -> GlobalTransform {
    let preview = preview_of(app.world(), entity).unwrap();
    app.world_mut()
        .run_system_cached_with(
            |In(entity): In<Entity>, helper: TransformHelper| {
                helper.compute_global_transform(entity).unwrap()
            },
            preview,
        )
        .unwrap()
}

pub(super) fn assert_near(actual: Vec3, expected: Vec3) {
    assert!(
        actual.abs_diff_eq(expected, 1e-4),
        "{actual} is not {expected}"
    );
}

#[test]
fn ten_pieces_in_a_box_are_moved_together_and_undone_in_one_step() {
    let (mut app, _) = room_app();
    let pieces = (0..10)
        .map(|index| {
            let x = f64::from(index) * 0.5 - 2.25;
            format!("    #Piece{index}\n    Transform {{ translation: Vec3 {{ x: {x:?} }} }}\n")
        })
        .collect::<Vec<_>>()
        .join("    --\n");
    let wall = format!("#Wall\nTransform\nChildren [\n{pieces}]\n");
    let room = open_room(&mut app, &wall, "wall.bsn");
    let pieces = app.world().get::<Children>(room).unwrap().to_vec();
    for piece in &pieces {
        let preview = preview_of(app.world(), *piece).unwrap();
        let bounds = Aabb::from_min_max(Vec3::splat(-0.2), Vec3::splat(0.2));
        let mut preview = app.world_mut().entity_mut(preview);
        preview.insert((bounds, InheritedVisibility::VISIBLE));
    }
    let camera = viewport_camera(&mut app);
    let front = Transform::from_xyz(0.0, 0.0, 10.0);
    app.world_mut().entity_mut(camera).insert(front);
    app.world_mut().resource_mut::<EditorSnapping>().enabled = true;
    app.update();

    drag_box(&mut app, Vec2::new(5.0, 5.0), Vec2::new(395.0, 295.0));
    assert_eq!(all_selected(&app), pieces);
    drag_handles(&mut app, TransformGizmoAxis::X, |at| {
        at.translation.x += 1.4;
    });
    for (index, piece) in pieces.iter().enumerate() {
        let x = 1.25 + index as f32 * 0.5 - 2.25;
        assert_near(place(&mut app, *piece).translation(), Vec3::X * x);
    }
    assert_eq!(steps(&app, room), ["Move 10 Entities"]);
    undo(&mut app);
    assert_eq!(text(&app, room), wall);
    assert_eq!(all_selected(&app), pieces);
}

#[test]
fn a_child_moves_with_its_selected_parent_only() {
    let (mut app, room) = room_app();
    let [a, b, below, c] = named(&app, room, ["A", "B", "Below", "C"]);
    for order in [[b, below, c], [c, below, b], [c, b, below]] {
        select_all(&mut app, &order);
        let before = [a, b, below, c].map(|entity| place(&mut app, entity).translation());
        drag_handles(&mut app, TransformGizmoAxis::X, |at| {
            at.translation.x += 1.5;
        });
        let after = [a, b, below, c].map(|entity| place(&mut app, entity).translation());
        assert_near(after[0], before[0]);
        for index in 1..4 {
            assert_near(after[index], before[index] + Vec3::X * 1.5);
        }
        assert_eq!(steps(&app, room), ["Move 2 Entities"]);
        undo(&mut app);
        assert_eq!(text(&app, room), ROOM);
        assert_eq!(all_selected(&app), order);
        redo(&mut app);
        assert_near(place(&mut app, below).translation(), after[2]);
        undo(&mut app);
    }
}

#[test]
fn entities_below_turned_and_scaled_parents_go_where_the_handles_go() {
    let (mut app, room) = room_app();
    let [a, d, e] = named(&app, room, ["A", "D", "E"]);
    select_all(&mut app, &[d, e, a]);
    let before = [d, e].map(|entity| place(&mut app, entity).translation());
    drag_handles(&mut app, TransformGizmoAxis::View, |at| {
        at.translation += Vec3::new(1.0, -2.0, 0.5);
    });
    for (entity, before) in [d, e].into_iter().zip(before) {
        let after = place(&mut app, entity).translation();
        assert_near(after, before + Vec3::new(1.0, -2.0, 0.5));
    }

    for primary in [a, d, e] {
        let mut order = Vec::from([a, d, e]);
        order.retain(|entity| *entity != primary);
        order.push(primary);
        select_all(&mut app, &order);
        let before = order
            .iter()
            .map(|entity| place(&mut app, *entity))
            .collect::<Vec<_>>();
        let center = before[2].translation();

        run::<RotateTool>(&mut app, OperationArgs::new());
        let turn = Quat::from_rotation_z(FRAC_PI_2);
        drag_handles(&mut app, TransformGizmoAxis::Z, |at| {
            at.rotation = turn * at.rotation;
        });
        for (entity, before) in order.iter().zip(&before) {
            let after = place(&mut app, *entity);
            assert_near(
                after.translation(),
                center + turn * (before.translation() - center),
            );
            let expected = turn * before.rotation();
            assert!(after.rotation().angle_between(expected) < 1e-2);
        }
        undo(&mut app);

        run::<ScaleTool>(&mut app, OperationArgs::new());
        drag_handles(&mut app, TransformGizmoAxis::View, |at| at.scale *= 3.0);
        for (entity, before) in order.iter().zip(&before) {
            let after = place(&mut app, *entity);
            assert_near(
                after.translation(),
                center + 3.0 * (before.translation() - center),
            );
            assert_near(after.scale(), before.scale() * 3.0);
        }
        undo(&mut app);
    }
}

#[test]
fn a_drag_of_several_that_is_cut_off_is_one_step_with_all_of_them() {
    let (mut app, room) = room_app();
    let [a, c] = named(&app, room, ["A", "C"]);
    let other = open_room(&mut app, "#Other\nTransform\n", "other.bsn");
    activate_document(app.world_mut(), room);
    app.update();
    app.update();
    select_all(&mut app, &[a, c]);
    hold_handles(&mut app, TransformGizmoAxis::X, |at| {
        at.translation.x += 1.0;
    });
    assert!(text(&app, room).contains("x: 6.0"));
    activate_document(app.world_mut(), other);
    release_handles(&mut app);
    let moved = text(&app, room);
    assert!(moved.contains("x: 1.0") && moved.contains("x: 6.0"));
    assert_eq!(steps(&app, room), ["Move 2 Entities"]);
    assert_eq!(text(&app, other), "#Other\nTransform\n");

    activate_document(app.world_mut(), room);
    app.update();
    app.update();
    undo(&mut app);
    assert_eq!(text(&app, room), ROOM);
    select_all(&mut app, &[a, c]);
    hold_handles(&mut app, TransformGizmoAxis::X, |at| {
        at.translation.x += 2.0;
    });
    app.world_mut().despawn(a);
    release_handles(&mut app);
    assert!(text(&app, room).contains("x: 7.0"));
}

#[test]
fn a_dragged_number_moves_each_entity_in_one_step_and_back_to_where_it_was() {
    let (mut app, room) = room_app();
    let [a, b, turned] = named(&app, room, ["A", "B", "Turned"]);
    select_all(&mut app, &[a, b, turned]);
    let drag = |app: &mut App, path: &str, values: [FieldValue; 3], is_at_start, is_final| {
        let [own, first, second] = values;
        app.world_mut().trigger(FieldEdit {
            entity: turned,
            source: InspectorSource::Local,
            component: Transform::type_path().into(),
            path: path.into(),
            value: own,
            others: vec![(a, first), (b, second)],
            is_at_start,
            is_final,
        });
        app.update();
    };
    let x = |values: [f32; 3]| values.map(|x| FieldValue::Number(NumericValue::F32(x)));
    drag(&mut app, "translation.x", x([1.0, 1.0, 3.0]), false, false);
    drag(&mut app, "translation.x", x([0.0, 0.0, 2.0]), true, false);
    assert_eq!(text(&app, room), ROOM);
    drag(&mut app, "translation.x", x([2.0, 2.0, 4.0]), false, false);
    drag(&mut app, "translation.x", x([3.0, 3.0, 5.0]), false, true);
    assert_eq!(steps(&app, room).len(), 1);
    let moved = [a, b, turned].map(|entity| {
        let preview = preview_of(app.world(), entity).unwrap();
        app.world().get::<Transform>(preview).unwrap().translation.x
    });
    assert_eq!(moved, [3.0, 5.0, 3.0]);
    undo(&mut app);
    assert_eq!(text(&app, room), ROOM);

    let turn = |y: [f64; 3]| y.map(|y| FieldValue::Rotation(DVec3::new(0.0, y, 0.0)));
    drag(
        &mut app,
        "rotation",
        turn([100.0, 10.0, 10.0]),
        false,
        false,
    );
    assert_ne!(text(&app, room), ROOM);
    drag(&mut app, "rotation", turn([90.0, 0.0, 0.0]), true, true);
    assert_eq!(text(&app, room), ROOM);
    assert!(steps(&app, room).is_empty());
    let history = app.world().get::<SceneHistory>(room).unwrap();
    assert!(!history.is_unsaved());
}

#[test]
fn a_selection_can_turn_around_its_middle() {
    let (mut app, room) = room_app();
    let [a, c] = named(&app, room, ["A", "C"]);
    select_all(&mut app, &[a, c]);
    app.world_mut().resource_mut::<EditorHandles>().pivot = EditorPivot::Middle;
    run::<RotateTool>(&mut app, OperationArgs::new());
    drag_handles(&mut app, TransformGizmoAxis::Y, |at| {
        assert_near(at.translation, Vec3::X * 2.5);
        at.rotation = Quat::from_rotation_y(core::f32::consts::PI);
    });
    assert_near(place(&mut app, a).translation(), Vec3::X * 5.0);
    assert_near(place(&mut app, c).translation(), Vec3::ZERO);
    assert_eq!(steps(&app, room), ["Rotate 2 Entities"]);
}

#[test]
fn a_scale_on_one_axis_keeps_the_others() {
    let (mut app, room) = room_app();
    let [a, turned] = named(&app, room, ["A", "Turned"]);
    select_all(&mut app, &[turned, a]);
    run::<ScaleTool>(&mut app, OperationArgs::new());
    drag_handles(&mut app, TransformGizmoAxis::X, |at| at.scale.x = 2.0);
    assert_near(place(&mut app, a).scale(), Vec3::new(2.0, 1.0, 1.0));
    let after = place(&mut app, turned);
    assert_near(after.scale(), Vec3::new(2.0, 2.0, 4.0));
    assert_near(after.translation(), Vec3::Z * -3.0);
}

#[test]
fn several_entities_are_duplicated_moved_and_deleted_in_one_step() {
    let (mut app, room) = room_app();
    let [a, b, below, c, d, turned] = named(&app, room, ["A", "B", "Below", "C", "D", "Turned"]);
    select_all(&mut app, &[b, d, below, a]);
    run::<DuplicateEntity>(&mut app, OperationArgs::new());
    assert_eq!(
        names_below(&app, room),
        ["A", "B", "A2", "B2", "C", "Turned"]
    );
    assert_eq!(names_below(&app, turned), ["D", "D2", "E"]);
    assert_eq!(names(&app, all_selected(&app)), ["A2", "B2", "D2"]);
    assert_eq!(steps(&app, room), ["Duplicate 3 Entities"]);
    undo(&mut app);
    assert_eq!(text(&app, room), ROOM);
    assert_eq!(all_selected(&app), [b, d, below, a]);

    run::<DeleteEntity>(&mut app, OperationArgs::new());
    assert_eq!(names_below(&app, room), ["C", "Turned"]);
    assert_eq!(names_below(&app, turned), ["E"]);
    assert_eq!(all_selected(&app), []);
    undo(&mut app);
    assert_eq!(text(&app, room), ROOM);
    assert_eq!(all_selected(&app), [b, d, below, a]);

    let to_c = OperationArgs::new().with("parent", c);
    run::<MoveEntity>(&mut app, to_c);
    assert_eq!(names_below(&app, room), ["C", "Turned"]);
    assert_eq!(names_below(&app, c), ["A", "B", "D"]);
    assert_eq!(all_selected(&app), [b, d, below, a]);
    undo(&mut app);
    assert_eq!(text(&app, room), ROOM);

    run::<DeleteEntity>(&mut app, of(a));
    assert_eq!(names_below(&app, room), ["B", "C", "Turned"]);
    assert_eq!(all_selected(&app), [b, d, below]);
}

#[test]
fn a_dropped_row_takes_the_selection_along() {
    let (mut app, room) = room_app();
    let [a, b, c, turned, d] = named(&app, room, ["A", "B", "C", "Turned", "D"]);
    let mut drop = |selected: &[Entity], dragged, target, place| {
        select_all(&mut app, selected);
        app.world_mut().trigger(EntityRowDropped {
            dragged,
            target,
            place,
        });
        app.world_mut().flush();
        app.update();
        app.update();
        let below = names_below(&app, room);
        let count = app
            .world()
            .get::<SceneHistory>(room)
            .unwrap()
            .undo_label()
            .iter()
            .count();
        if count > 0 {
            undo(&mut app);
        }
        assert_eq!(text(&app, room), ROOM);
        (below, count)
    };
    let (order, count) = drop(&[a, b], b, turned, EntityRowPlace::Before);
    assert_eq!(order, ["C", "A", "B", "Turned"]);
    assert_eq!(count, 1);
    let (order, _) = drop(&[a, turned], turned, b, EntityRowPlace::After);
    assert_eq!(order, ["B", "A", "Turned", "C"]);
    let (order, _) = drop(&[c, d], d, a, EntityRowPlace::Before);
    assert_eq!(order, ["C", "D", "A", "B", "Turned"]);
    let (order, _) = drop(&[a, b], c, a, EntityRowPlace::Before);
    assert_eq!(order, ["C", "A", "B", "Turned"]);
    let (order, _) = drop(&[a, b], a, b, EntityRowPlace::After);
    assert_eq!(order, ["A", "B", "C", "Turned"]);
    let (order, count) = drop(&[a, turned], a, d, EntityRowPlace::Inside);
    assert_eq!(order, ["A", "B", "C", "Turned"]);
    assert_eq!(count, 0);
}

#[test]
fn several_entities_are_copied_and_pasted_in_one_step() {
    let (mut app, room) = room_app();
    app.init_resource::<Clipboard>();
    let [a, b, below, c, d] = named(&app, room, ["A", "B", "Below", "C", "D"]);
    select_all(&mut app, &[d, below, b, a]);
    letter(&mut app, CTRL, KeyCode::KeyC, "c");
    select(&mut app, c);
    letter(&mut app, CTRL, KeyCode::KeyV, "v");
    assert_eq!(
        names_below(&app, room),
        ["A", "B", "C", "A2", "B2", "D2", "Turned"]
    );
    let pasted = all_selected(&app);
    assert_eq!(names(&app, pasted.iter().copied()), ["A2", "B2", "D2"]);
    assert_eq!(names_below(&app, pasted[1]), ["Below"]);
    assert_eq!(steps(&app, room), ["Paste"]);
    undo(&mut app);
    assert_eq!(text(&app, room), ROOM);
    assert_eq!(all_selected(&app), [c]);
}

#[test]
fn an_entity_with_nothing_but_children_is_copied_as_it_is() {
    let (mut app, _) = room_app();
    let group = "#Room\nChildren [\n    Children [\n        #A\n        --\n        #B\n    ]\n]\n";
    let room = open_room(&mut app, group, "group.bsn");
    app.init_resource::<Clipboard>();
    let group = app.world().get::<Children>(room).unwrap()[0];
    select(&mut app, group);
    letter(&mut app, CTRL, KeyCode::KeyC, "c");
    letter(&mut app, CTRL, KeyCode::KeyV, "v");
    let children = app.world().get::<Children>(room).unwrap();
    assert_eq!(children.len(), 2);
    assert_eq!(names_below(&app, children[1]), ["A", "B"]);
}

#[test]
fn an_entity_that_undo_takes_away_leaves_the_selection() {
    let (mut app, room) = room_app();
    let [a, c] = named(&app, room, ["A", "C"]);
    run::<AddEntity>(&mut app, of(room));
    let added = all_selected(&app)[0];
    select_all(&mut app, &[a, added, c]);
    bevy_scene_document::undo_scene_edit(app.world_mut(), room).unwrap();
    app.update();
    app.update();
    assert_eq!(all_selected(&app), [a, c]);
    select_all(&mut app, &[a, c]);
    run::<DeleteEntity>(&mut app, OperationArgs::new());
    undo(&mut app);
    assert_eq!(all_selected(&app), [a, c]);
}

#[test]
fn each_scene_keeps_its_whole_selection() {
    let (mut app, room) = room_app();
    let [a, b, c] = named(&app, room, ["A", "B", "C"]);
    select_all(&mut app, &[c, a]);
    let other = open_room(&mut app, ROOM, "other.bsn");
    assert_eq!(all_selected(&app), []);
    let [other_b, other_c] = named(&app, other, ["B", "C"]);
    select_all(&mut app, &[other_b, other_c]);
    activate_document(app.world_mut(), room);
    app.update();
    assert_eq!(all_selected(&app), [c, a]);
    app.world_mut().despawn(b);
    app.world_mut().despawn(c);
    activate_document(app.world_mut(), other);
    app.update();
    assert_eq!(all_selected(&app), [other_b, other_c]);
    activate_document(app.world_mut(), room);
    app.update();
    assert_eq!(all_selected(&app), [a]);
}

#[test]
fn the_siblings_of_the_primary_entity_are_selected() {
    let (mut app, room) = room_app();
    let [a, b, c, d, e, turned] = named(&app, room, ["A", "B", "C", "D", "E", "Turned"]);
    letter(&mut app, CTRL, KeyCode::KeyA, "a");
    assert_eq!(all_selected(&app), [a, b, c, turned]);
    select_all(&mut app, &[a, d]);
    letter(&mut app, CTRL, KeyCode::KeyA, "a");
    assert_eq!(all_selected(&app), [e, d]);
    select(&mut app, room);
    letter(&mut app, CTRL, KeyCode::KeyA, "a");
    assert_eq!(all_selected(&app), [a, b, c, turned]);
}

#[test]
fn escape_clears_the_selection_unless_something_else_uses_it() {
    let (mut app, room) = room_app();
    let both = named(&app, room, ["A", "C"]);
    let escape = |app: &mut App| {
        select_all(app, &both);
        press(app, &[], KeyCode::Escape, Key::Escape);
        all_selected(app).is_empty()
    };
    assert!(escape(&mut app));
    let dialog = app.world_mut().spawn(ModalDialog).id();
    assert!(!escape(&mut app));
    app.world_mut().despawn(dialog);

    let world = app.world_mut();
    let menu = world.spawn(MenuPopup::default()).id();
    let item = world.spawn(ChildOf(menu)).id();
    let input = world.spawn(TextInput).id();
    for focused in [item, input] {
        let mut focus = app.world_mut().resource_mut::<InputFocus>();
        focus.set(focused, FocusCause::Navigated);
        assert!(!escape(&mut app));
    }
    app.world_mut().despawn(menu);
    app.world_mut().despawn(input);
    app.world_mut().resource_mut::<InputFocus>().clear();
    assert!(escape(&mut app));
    assert!(!is_available::<ClearSelection>(&mut app));
}

#[test]
fn an_added_entity_is_placed_in_front_of_the_view() {
    let (mut app, room) = room_app();
    let [turned] = named(&app, room, ["Turned"]);
    let camera = viewport_camera(&mut app);
    let at = Transform::from_xyz(3.3, 4.0, 4.0).looking_at(Vec3::new(3.3, 0.0, 0.2), Vec3::Y);
    app.world_mut().entity_mut(camera).insert(at);
    app.update();
    app.world_mut().resource_mut::<EditorSnapping>().enabled = true;
    for parent in [None, Some(turned)] {
        select_all(&mut app, parent.as_slice());
        let outcome = run::<AddEntity>(&mut app, OperationArgs::new());
        assert_eq!(outcome, OperationOutcome::Finished);
        let added = all_selected(&app)[0];
        let expected = parent.unwrap_or(room);
        assert_eq!(
            app.world().get::<ChildOf>(added).unwrap().parent(),
            expected
        );
        assert_near(
            place(&mut app, added).translation(),
            Vec3::new(3.5, 0.0, 0.0),
        );
    }
    run::<AddEntity>(&mut app, of(turned));
    let added = all_selected(&app)[0];
    let origin = place(&mut app, turned).translation();
    assert_near(place(&mut app, added).translation(), origin);
}

#[test]
fn the_add_menu_offers_scenes_that_load() {
    let (mut app, room) = shapes_app();
    app.register_type::<Visibility>()
        .register_type::<Camera3d>()
        .register_type::<DirectionalLight>()
        .register_type::<PointLight>()
        .register_type::<SpotLight>()
        .register_type::<RectLight>();
    let world = app.world_mut();
    let entries = OperationPalette::list(world);
    let entries = entries
        .iter()
        .filter(|entry| entry.operation == AddEntity::ID);
    let added = entries.map(|entry| entry.args.clone()).collect::<Vec<_>>();
    assert_eq!(added.len(), 13);
    for (count, args) in added.into_iter().enumerate() {
        app.world_mut().run_operation::<ClearSelection>().ok();
        run::<AddEntity>(&mut app, args);
        let added = all_selected(&app)[0];
        let world = app.world();
        let problems = world.get::<SceneProblems>(added);
        assert!(
            problems.is_none_or(|problems| problems.0.is_empty()),
            "{problems:?}"
        );
        assert_eq!(names_below(&app, room).len(), 5 + count);
    }
    let world = app.world_mut();
    assert_eq!(world.query::<&PointLight>().iter(world).count(), 1);
    assert_eq!(world.query::<&RectLight>().iter(world).count(), 1);
    let added = text(&app, room);
    let world = app.world_mut();
    let loaded = spawn_scene_text(world, &added).unwrap();
    assert_eq!(scene_text(world, loaded).unwrap().unwrap(), added);
}

#[test]
fn nothing_reacts_to_a_key_while_the_camera_is_moved() {
    let (mut app, room) = room_app();
    let [a] = named(&app, room, ["A"]);
    select(&mut app, a);
    let camera = viewport_camera(&mut app);
    for (code, key) in [
        (KeyCode::Delete, Key::Delete),
        (KeyCode::Escape, Key::Escape),
        (KeyCode::KeyR, Key::Character("r".into())),
        (KeyCode::KeyQ, Key::Character("q".into())),
    ] {
        let camera_drag = CameraDrag(PointerButton::Secondary);
        app.world_mut().entity_mut(camera).insert(camera_drag);
        send(&mut app, code, key, ButtonState::Pressed);
        app.update();
    }
    assert_eq!(text(&app, room), ROOM);
    assert_eq!(all_selected(&app), [a]);
    assert_eq!(
        *app.world().resource::<EditorHandles>(),
        EditorHandles::default()
    );
}
