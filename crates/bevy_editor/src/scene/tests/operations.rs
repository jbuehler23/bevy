use alloc::string::{String, ToString};

use bevy_camera::visibility::Visibility;
use bevy_feathers::controls::NumberInputShift;
use bevy_input::keyboard::Key;
use bevy_input_focus::{FocusCause, InputFocus};
use bevy_inspector::{
    details_panel::{ComponentKey, InspectorField},
    row_drag::{EntityRowDropped, EntityRowPlace},
};
use bevy_operations::{
    args::OperationArgs,
    menu::{OperationContextMenu, OperationContextMenus},
    operation::{Operation, OperationOutcome},
    registry::Operations,
};
use bevy_picking::{
    events::{DragEntry, PointerState},
    pointer::{PointerButton, PointerId},
};
use bevy_scene_document::{
    insert_entry, mark_scene_saved, remove_scene_entity, scene_place, undo_scene_edit, SceneHistory,
};
use bevy_text::EditableText;
use bevy_ui::UiLayer;
use bevy_ui_widgets::{Activate, ContextMenu, ContextMenuRequest, TextInput};

use super::*;
use crate::{
    scene::rename::{RenameDialog, RenameInput},
    tests::{key_on_focus, menu_item, shortcut_of},
    viewport::tests::{all_selected, hold_handles, release_handles},
    EditorMenuEntry,
};
use bevy_gizmos::transform_gizmo::{TransformGizmoAxis, TransformGizmoState};

pub(super) fn run<O: Operation>(app: &mut App, args: OperationArgs) -> OperationOutcome {
    let outcome = app.world_mut().run_operation_with::<O>(args).unwrap();
    app.update();
    app.update();
    outcome
}

pub(super) fn undo(app: &mut App) {
    let outcome = run::<UndoSceneEdit>(app, OperationArgs::new());
    assert_eq!(outcome, OperationOutcome::Finished);
}

pub(super) fn redo(app: &mut App) {
    let outcome = run::<RedoSceneEdit>(app, OperationArgs::new());
    assert_eq!(outcome, OperationOutcome::Finished);
}

pub(super) fn is_available<O: Operation>(app: &mut App) -> bool {
    app.world_mut()
        .run_operation_with::<O>(OperationArgs::new())
        .is_ok()
}

pub(super) fn of(entity: Entity) -> OperationArgs {
    OperationArgs::new().with("entity", entity)
}

pub(super) fn steps(app: &App, root: Entity) -> Vec<String> {
    let history = app.world().get::<SceneHistory>(root).unwrap();
    history.steps().0.map(ToString::to_string).collect()
}

fn child(app: &App, parent: Entity, index: usize) -> Entity {
    app.world().get::<Children>(parent).unwrap()[index]
}

pub(super) fn send(app: &mut App, key_code: KeyCode, logical_key: Key, state: ButtonState) {
    app.world_mut().write_message(KeyboardInput {
        key_code,
        logical_key,
        state,
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
        timestamp: core::time::Duration::ZERO,
    });
}

pub(super) fn press(app: &mut App, modifiers: &[KeyCode], key_code: KeyCode, logical_key: Key) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        for modifier in modifiers {
            let key = match modifier {
                KeyCode::ControlLeft => Key::Control,
                _ => Key::Shift,
            };
            send(app, *modifier, key, state);
        }
        send(app, key_code, logical_key.clone(), state);
        app.update();
    }
    app.update();
}

pub(super) const CTRL: &[KeyCode] = &[KeyCode::ControlLeft];
const CTRL_SHIFT: &[KeyCode] = &[KeyCode::ControlLeft, KeyCode::ShiftLeft];

pub(super) fn letter(app: &mut App, modifiers: &[KeyCode], key_code: KeyCode, letter: &str) {
    press(app, modifiers, key_code, Key::Character(letter.into()));
}

fn number(value: f32) -> FieldValue {
    FieldValue::Number(NumericValue::F32(value))
}

fn type_number(app: &mut App, entity: Entity, value: f32, is_final: bool) {
    send_number(app, entity, value, false, is_final);
}

fn send_number(app: &mut App, entity: Entity, value: f32, is_at_start: bool, is_final: bool) {
    app.world_mut().trigger(FieldEdit {
        entity,
        source: InspectorSource::Local,
        component: Lamp::type_path().into(),
        path: "power".into(),
        value: number(value),
        others: Vec::new(),
        is_at_start,
        is_final,
    });
    app.world_mut().flush();
    app.update();
}

#[test]
fn a_field_edit_a_component_a_drag_and_a_delete_can_be_undone_and_redone() {
    let (mut app, room, lamp) = scene_app();
    select(&mut app, lamp);
    let mut texts = vec![text(&app, room)];
    edit(&mut app, lamp, Lamp::type_path(), "power", number(0.75));
    texts.push(text(&app, room));

    let step = SceneEdit::new("Add Visibility to Lamp");
    edit_scene(app.world_mut(), lamp, step, |world| {
        let entry = bevy_scene_document::spawn_scene_text(world, "Visibility::Hidden").unwrap();
        let bsn = world.get::<SceneNode>(entry).unwrap().0.clone();
        world.despawn(entry);
        let entry = bsn.node.entries.into_iter().next().unwrap();
        insert_entry(world, lamp, 0, entry)
            .then_some(())
            .ok_or("not added".to_string())
    })
    .unwrap();
    app.update();
    texts.push(text(&app, room));

    drag(&mut app, lamp, &[1.0, 2.0, 3.0]);
    texts.push(text(&app, room));
    run::<DeleteEntity>(&mut app, OperationArgs::new());
    texts.push(text(&app, room));

    assert_eq!(
        steps(&app, room),
        [
            "Edit Lamp of Lamp",
            "Add Visibility to Lamp",
            "Move Lamp",
            "Delete Lamp"
        ]
    );
    for pair in texts.windows(2) {
        assert_ne!(pair[0], pair[1]);
    }
    for expected in texts.iter().rev().skip(1) {
        undo(&mut app);
        assert_eq!(&text(&app, room), expected);
    }
    assert_eq!(texts[0], SCENE);
    assert!(!is_available::<UndoSceneEdit>(&mut app));
    for expected in &texts[1..] {
        redo(&mut app);
        assert_eq!(&text(&app, room), expected);
    }
    assert!(!is_available::<RedoSceneEdit>(&mut app));

    undo(&mut app);
    undo(&mut app);
    edit(&mut app, lamp, Lamp::type_path(), "power", number(0.1));
    assert!(!is_available::<RedoSceneEdit>(&mut app));
}

fn drag(app: &mut App, entity: Entity, positions: &[f32]) {
    for x in positions {
        hold(app, entity, *x);
    }
    release_handles(app);
}

fn hold(app: &mut App, entity: Entity, x: f32) {
    if all_selected(app) != [entity] {
        select(app, entity);
    }
    hold_handles(app, TransformGizmoAxis::X, |at| at.translation.x = x);
}

#[test]
fn a_drag_of_the_handles_is_one_step() {
    let (mut app, room, lamp) = scene_app();
    select(&mut app, lamp);
    let preview = preview_of(app.world(), lamp).unwrap();
    let positions: Vec<f32> = (1..60).map(|x| x as f32).collect();
    drag(&mut app, lamp, &positions);
    drag(&mut app, lamp, &[1.0, 0.5]);
    assert_eq!(steps(&app, room), ["Move Lamp", "Move Lamp"]);
    undo(&mut app);
    assert!(text(&app, room).contains("x: 59.0"));
    undo(&mut app);
    assert_eq!(text(&app, room), SCENE);
    assert_eq!(preview_of(app.world(), lamp), Some(preview));
    let transform = app.world().get::<Transform>(preview).unwrap();
    assert_eq!(transform.translation, Vec3::new(0.0, 0.25, 0.0));
}

#[test]
fn a_drag_ends_its_step_when_the_preview_is_replaced() {
    let (mut app, room, lamp) = scene_app();
    hold(&mut app, lamp, 1.0);
    let preview = preview_of(app.world(), lamp).unwrap();
    app.world_mut().despawn(preview);
    release_handles(&mut app);
    drag(&mut app, lamp, &[4.0, 5.0]);
    assert_eq!(steps(&app, room), ["Move Lamp", "Move Lamp"]);
    undo(&mut app);
    assert!(text(&app, room).contains("x: 1.0"));
}

#[test]
fn a_drag_ends_its_step_when_another_tab_is_shown() {
    let (mut app, room, lamp) = scene_app();
    let other = open_scene(app.world_mut(), "#Other\nTransform\n").unwrap();
    let document = EditorDocument::new("other.bsn");
    app.world_mut().entity_mut(other).insert(document);
    let text_of_other = text(&app, other);
    hold(&mut app, lamp, 1.0);
    activate_document(app.world_mut(), other);
    release_handles(&mut app);
    activate_document(app.world_mut(), room);
    app.update();
    app.update();
    drag(&mut app, lamp, &[4.0, 5.0]);
    assert_eq!(steps(&app, room), ["Move Lamp", "Move Lamp"]);
    assert_eq!(text(&app, other), text_of_other);
    undo(&mut app);
    assert!(text(&app, room).contains("x: 1.0"));
}

#[test]
fn a_drag_ends_when_its_entity_is_deleted_or_its_scene_is_closed() {
    let (mut app, room, lamp) = scene_app();
    hold(&mut app, lamp, 1.0);
    let deleted = SceneEdit::new("Delete");
    edit_scene(app.world_mut(), room, deleted, |world| {
        remove_scene_entity(world, lamp).ok_or(String::new())
    })
    .unwrap();
    release_handles(&mut app);
    undo(&mut app);
    drag(&mut app, lamp, &[4.0, 5.0]);
    assert_eq!(steps(&app, room), ["Move Lamp", "Move Lamp"]);

    hold(&mut app, lamp, 6.0);
    app.world_mut().despawn(room);
    release_handles(&mut app);
    assert!(active_scene(app.world()).is_none());
}

#[test]
fn undo_waits_for_the_end_of_a_drag() {
    let (mut app, _, lamp) = scene_app();
    edit(&mut app, lamp, Lamp::type_path(), "power", number(0.75));
    app.world_mut().resource_mut::<TransformGizmoState>().active = true;
    assert!(!is_available::<UndoSceneEdit>(&mut app));
}

#[test]
fn one_interaction_with_a_field_is_one_step() {
    let (mut app, room, lamp) = scene_app();
    for value in [0.6, 0.7, 0.8] {
        type_number(&mut app, lamp, value, false);
    }
    type_number(&mut app, lamp, 0.9, true);
    assert_eq!(steps(&app, room).len(), 1);
    type_number(&mut app, lamp, 0.4, false);
    assert_eq!(steps(&app, room).len(), 2);

    let field = InspectorField {
        component: Lamp::type_path().into(),
        path: "power".into(),
    };
    let field = app.world_mut().spawn(field).id();
    app.world_mut().trigger(FocusLost { entity: field });
    app.world_mut().flush();
    type_number(&mut app, lamp, 0.3, false);
    assert_eq!(steps(&app, room).len(), 3);
    undo(&mut app);
    assert!(text(&app, room).contains("power: 0.4"));
    undo(&mut app);
    assert!(text(&app, room).contains("power: 0.9"));
    undo(&mut app);
    assert_eq!(text(&app, room), SCENE);
}

#[test]
fn the_edit_menu_names_the_step() {
    let (mut app, _, lamp) = scene_app();
    menu_item(&mut app, "Undo");
    let name = FieldValue::Text("Guest".into());
    edit(&mut app, lamp, Name::type_path(), "", name);
    drag(&mut app, lamp, &[1.0, 2.0]);
    app.update();
    let item = menu_item(&mut app, "Undo Move Guest");
    assert_eq!(
        shortcut_of(&mut app, "Undo Move Guest").as_deref(),
        Some("Ctrl+Z")
    );
    app.world_mut().trigger(Activate { entity: item });
    app.update();
    app.update();
    menu_item(&mut app, "Undo Rename Lamp");
    menu_item(&mut app, "Redo Move Guest");
    assert_eq!(
        shortcut_of(&mut app, "Redo Move Guest").as_deref(),
        Some("Ctrl+Shift+Z")
    );
}

#[test]
fn the_keys_of_the_operations_belong_to_a_focused_text_input() {
    let (mut app, room, lamp) = scene_app();
    select(&mut app, lamp);
    edit(&mut app, lamp, Lamp::type_path(), "power", number(0.75));
    let edited = text(&app, room);
    letter(&mut app, CTRL, KeyCode::KeyZ, "z");
    assert_eq!(text(&app, room), SCENE);
    letter(&mut app, CTRL_SHIFT, KeyCode::KeyZ, "Z");
    assert_eq!(text(&app, room), edited);

    let input = app.world_mut().spawn(TextInput).id();
    let mut focus = app.world_mut().resource_mut::<InputFocus>();
    focus.set(input, FocusCause::Navigated);
    letter(&mut app, CTRL, KeyCode::KeyZ, "z");
    letter(&mut app, CTRL, KeyCode::KeyV, "v");
    press(&mut app, &[], KeyCode::Delete, Key::Delete);
    assert_eq!(text(&app, room), edited);

    app.world_mut().resource_mut::<InputFocus>().clear();
    letter(&mut app, CTRL, KeyCode::KeyD, "d");
    assert_eq!(app.world().get::<Children>(room).unwrap().len(), 2);
    press(&mut app, &[], KeyCode::Delete, Key::Delete);
    assert_eq!(text(&app, room), edited);
    letter(&mut app, CTRL_SHIFT, KeyCode::KeyN, "N");
    assert_eq!(app.world().get::<Children>(room).unwrap().len(), 2);
}

#[test]
fn an_entity_can_be_added_renamed_moved_duplicated_and_deleted() {
    let (mut app, room, lamp) = scene_app();
    let mut texts = vec![text(&app, room)];
    app.register_type::<Visibility>();
    run::<AddEntity>(&mut app, OperationArgs::new());
    let added = child(&app, room, 1);
    let problems = app.world().get::<SceneProblems>(added);
    assert!(problems.is_none_or(|problems| problems.0.is_empty()));
    assert_eq!(selected(&app), Some(added));
    texts.push(text(&app, room));
    assert!(texts[1].contains("\n    --\n    #Entity\n    Transform {"));
    assert!(texts[1].ends_with("\n    Visibility::Inherited\n]\n"));

    let name = OperationArgs::new().with("name", String::from("Shade"));
    run::<RenameEntity>(&mut app, name);
    texts.push(text(&app, room));
    run::<MoveEntity>(&mut app, OperationArgs::new().with("parent", lamp));
    assert_eq!(app.world().get::<ChildOf>(added).unwrap().parent(), lamp);
    texts.push(text(&app, room));
    run::<DuplicateEntity>(&mut app, of(lamp));
    let copy = child(&app, room, 1);
    assert_eq!(selected(&app), Some(copy));
    texts.push(text(&app, room));
    assert!(texts[4].contains("#Lamp2"));
    assert_eq!(texts[4].matches("// Above the table.").count(), 2);
    run::<DeleteEntity>(&mut app, of(lamp));
    assert_eq!(selected(&app), Some(copy));
    texts.push(text(&app, room));
    assert!(!texts[5].contains("#Lamp\n"));

    assert_eq!(
        steps(&app, room),
        [
            "Add to Room",
            "Rename Entity",
            "Move Shade",
            "Duplicate Lamp",
            "Delete Lamp"
        ]
    );
    for expected in texts.iter().rev().skip(1) {
        undo(&mut app);
        assert_eq!(&text(&app, room), expected);
    }
    for expected in &texts[1..] {
        redo(&mut app);
        assert_eq!(&text(&app, room), expected);
    }
}

#[test]
fn a_deleted_entity_comes_back_selected_with_its_children_and_older_steps() {
    let (mut app, room, lamp) = scene_app();
    run::<AddEntity>(&mut app, of(lamp));
    let shade = child(&app, lamp, 0);
    edit(&mut app, lamp, Lamp::type_path(), "power", number(0.75));
    let before = text(&app, room);
    select(&mut app, lamp);
    run::<DeleteEntity>(&mut app, OperationArgs::new());
    assert_eq!(selected(&app), None);
    assert_eq!(preview_of(app.world(), lamp), None);
    undo(&mut app);
    assert_eq!(text(&app, room), before);
    assert_eq!(selected(&app), Some(lamp));
    assert_eq!(child(&app, room, 0), lamp);
    assert_eq!(child(&app, lamp, 0), shade);
    let preview = preview_of(app.world(), lamp).unwrap();
    assert_eq!(app.world().get::<Lamp>(preview).unwrap().power, 0.75);
    undo(&mut app);
    undo(&mut app);
    assert_eq!(text(&app, room), SCENE);
}

#[test]
fn the_root_cannot_be_deleted_duplicated_or_moved() {
    let (mut app, room, lamp) = scene_app();
    select(&mut app, room);
    assert!(!is_available::<DeleteEntity>(&mut app));
    assert!(!is_available::<DuplicateEntity>(&mut app));
    let world = app.world_mut();
    assert!(world.run_operation_with::<DeleteEntity>(of(room)).is_err());
    let under = of(room).with("parent", lamp);
    assert!(world.run_operation_with::<MoveEntity>(under).is_err());
    press(&mut app, &[], KeyCode::Delete, Key::Delete);
    assert_eq!(text(&app, room), SCENE);
}

#[test]
fn a_failed_operation_leaves_no_step() {
    let (mut app, room, lamp) = scene_app();
    run::<AddEntity>(&mut app, of(lamp));
    let shade = child(&app, lamp, 0);
    let before = text(&app, room);
    let below_itself = of(lamp).with("parent", shade);
    let outcome = run::<MoveEntity>(&mut app, below_itself);
    assert_eq!(outcome, OperationOutcome::Canceled);
    let name = of(lamp).with("name", String::from("two words"));
    assert_eq!(
        run::<RenameEntity>(&mut app, name),
        OperationOutcome::Canceled
    );
    let broken = of(lamp).with("text", String::from("#A Children ["));
    assert_eq!(
        run::<PasteEntity>(&mut app, broken),
        OperationOutcome::Canceled
    );
    assert_eq!(text(&app, room), before);
    assert_eq!(steps(&app, room).len(), 1);
}

#[test]
fn a_copy_is_pasted_behind_the_selection() {
    let (mut app, room, lamp) = scene_app();
    app.init_resource::<bevy_clipboard::Clipboard>();
    run::<AddEntity>(&mut app, of(room));
    select(&mut app, lamp);
    letter(&mut app, CTRL, KeyCode::KeyC, "c");
    letter(&mut app, CTRL, KeyCode::KeyV, "v");
    let pasted = child(&app, room, 1);
    assert_eq!(selected(&app), Some(pasted));
    let name = |entity| label_of(app.world(), entity);
    assert_eq!(name(pasted), "Lamp2");
    assert_eq!(name(child(&app, room, 2)), "Entity");
    assert_eq!(text(&app, room).matches("// Above the table.").count(), 2);
    undo(&mut app);
    assert_eq!(app.world().get::<Children>(room).unwrap().len(), 2);
}

#[test]
fn a_dropped_row_moves_its_entity() {
    let (mut app, room, lamp) = scene_app();
    run::<AddEntity>(&mut app, of(room));
    run::<AddEntity>(&mut app, of(room));
    let [first, second] = [1, 2].map(|index| child(&app, room, index));
    let mut drop = |dragged, target, place| {
        app.world_mut().trigger(EntityRowDropped {
            dragged,
            target,
            place,
        });
        app.world_mut().flush();
        app.update();
        let world = app.world();
        [lamp, first, second].map(|entity| {
            let place = scene_place(world, entity).unwrap();
            (place.parent, place.index)
        })
    };
    assert_eq!(
        drop(lamp, first, EntityRowPlace::After),
        [(room, 1), (room, 0), (room, 2)]
    );
    assert_eq!(
        drop(second, first, EntityRowPlace::Before),
        [(room, 2), (room, 1), (room, 0)]
    );
    assert_eq!(
        drop(second, lamp, EntityRowPlace::Inside),
        [(room, 1), (room, 0), (lamp, 0)]
    );
    for _ in 0..5 {
        undo(&mut app);
    }
    assert_eq!(text(&app, room), SCENE);
}

#[test]
fn a_row_offers_the_operations_for_its_entity() {
    let (mut app, _, lamp) = scene_app();
    select_entities(app.world_mut(), Some(lamp));
    for _ in 0..3 {
        std::thread::sleep(core::time::Duration::from_millis(300));
        app.update();
    }
    let world = app.world_mut();
    let mut rows = world.query::<(Entity, &InspectorEntityRow, &OperationContextMenu)>();
    let (row, menu) = rows
        .iter(world)
        .find(|(_, row, _)| row.inspected == lamp)
        .map(|(entity, _, menu)| (entity, menu.clone()))
        .unwrap();
    assert_eq!(menu.args.get::<Entity>("entity"), Some(&lamp));
    let entries = world.resource::<OperationContextMenus>();
    let entries = entries.entries(&menu.context);
    let has = |id: &str| {
        entries.iter().any(|entry| match entry {
            EditorMenuEntry::Operation { id: entry, .. } => entry == id,
            _ => false,
        })
    };
    assert!([
        AddEntity::ID,
        RenameEntity::ID,
        DuplicateEntity::ID,
        CopyEntity::ID,
        PasteEntity::ID,
        DeleteEntity::ID,
    ]
    .into_iter()
    .all(has));

    world.trigger(ContextMenuRequest {
        entity: row,
        target: row,
        position: bevy_math::Vec2::ZERO,
        hit: None,
    });
    app.update();
    let world = app.world_mut();
    let mut menus = world.query_filtered::<&UiLayer, With<ContextMenu>>();
    assert_eq!(menus.single(world).unwrap(), &UiLayer::DEV_TOOLS);
}

#[test]
fn rename_asks_for_the_name() {
    let (mut app, room, lamp) = scene_app();
    select(&mut app, lamp);
    press(&mut app, &[], KeyCode::F2, Key::F2);
    let world = app.world_mut();
    let mut inputs = world.query_filtered::<Entity, With<RenameInput>>();
    let input = inputs.single(world).unwrap();
    assert_eq!(world.resource::<InputFocus>().get(), Some(input));
    let mut answer = |name: &str| {
        let world = app.world_mut();
        let mut editable = world.get_mut::<EditableText>(input).unwrap();
        *editable = EditableText::new(name);
        key_on_focus(&mut app, KeyCode::Enter, Key::Enter);
        let world = app.world_mut();
        let mut dialogs = world.query::<&RenameDialog>();
        let is_open = dialogs.iter(world).next().is_some();
        (is_open, text(&app, room))
    };
    assert_eq!(answer("two words"), (true, SCENE.to_string()));
    let renamed = SCENE.replace("#Lamp", "#Light");
    assert_eq!(answer("Light"), (false, renamed));
    undo(&mut app);
    assert_eq!(text(&app, room), SCENE);
}

#[test]
fn a_change_undone_to_the_saved_state_is_not_unsaved() {
    let (mut app, room, lamp) = scene_app();
    let is_unsaved = |app: &App| {
        let history = app.world().get::<SceneHistory>(room).unwrap();
        history.is_unsaved()
    };
    assert!(!is_unsaved(&app));
    run::<DuplicateEntity>(&mut app, of(lamp));
    assert!(is_unsaved(&app));
    mark_scene_saved(app.world_mut(), room);
    assert!(!is_unsaved(&app));
    undo(&mut app);
    assert!(is_unsaved(&app));
    redo(&mut app);
    assert!(!is_unsaved(&app));
}

#[test]
fn the_steps_of_a_plugin_are_undone_like_the_others() {
    let (mut app, room, lamp) = scene_app();
    let world = app.world_mut();
    edit_scene(world, lamp, SceneEdit::new("Two Lamps"), |world| {
        bevy_scene_document::duplicate_scene_entity(world, lamp).ok_or("no copy")?;
        rename_scene_entity(world, lamp, "First").map_err(|error| error.to_string())
    })
    .unwrap();
    app.update();
    let operations = app.world().resource::<Operations>();
    assert_eq!(
        operations.get(UndoSceneEdit::ID).unwrap().label(),
        "Undo Two Lamps"
    );
    assert!(undo_scene_edit(app.world_mut(), room).is_some());
    assert_eq!(text(&app, room), SCENE);
}

#[test]
fn a_move_within_another_list_adds_no_children() {
    let (mut app, _, _) = scene_app();
    let text_before = "#Panel\ngame::Wires [ #First -- #Second ]\n";
    let panel = open_scene(app.world_mut(), text_before).unwrap();
    let [first, second] = [0, 1].map(|index| child(&app, panel, index));
    app.world_mut().trigger(EntityRowDropped {
        dragged: second,
        target: first,
        place: EntityRowPlace::Before,
    });
    app.world_mut().flush();
    let moved = text(&app, panel);
    assert!(!moved.contains("Children"), "{moved}");
    assert!(moved.find("#Second") < moved.find("#First"), "{moved}");
}

#[test]
fn a_number_dragged_back_to_its_start_after_a_save_has_its_value_again() {
    let (mut app, room, lamp) = scene_app();
    type_number(&mut app, lamp, 0.7, false);
    mark_scene_saved(app.world_mut(), room);
    send_number(&mut app, lamp, 0.5, true, true);
    assert_eq!(text(&app, room), SCENE);
    undo(&mut app);
    assert!(text(&app, room).contains("power: 0.7"));

    type_number(&mut app, lamp, 0.8, false);
    mark_scene_saved(app.world_mut(), room);
    type_number(&mut app, lamp, 0.9, false);
    send_number(&mut app, lamp, 0.7, true, true);
    assert!(text(&app, room).contains("power: 0.7"));
}

#[test]
fn a_number_dragged_back_to_its_start_after_undo_has_its_value_again() {
    let (mut app, room, lamp) = scene_app();
    type_number(&mut app, lamp, 0.6, true);
    type_number(&mut app, lamp, 0.7, false);
    undo(&mut app);
    undo(&mut app);
    assert_eq!(text(&app, room), SCENE);
    type_number(&mut app, lamp, 0.8, false);
    send_number(&mut app, lamp, 0.6, true, true);
    assert!(text(&app, room).contains("power: 0.6"));
}

#[test]
fn a_number_that_is_already_at_its_start_adds_no_step() {
    let (mut app, room, lamp) = scene_app();
    send_number(&mut app, lamp, 0.5, true, true);
    assert_eq!(text(&app, room), SCENE);
    assert!(steps(&app, room).is_empty());
}

#[test]
fn undo_and_redo_wait_for_the_drag_of_a_field() {
    let (mut app, _, lamp) = scene_app();
    type_number(&mut app, lamp, 0.6, true);
    type_number(&mut app, lamp, 0.7, true);
    undo(&mut app);
    let world = app.world_mut();
    let field = InspectorField {
        component: ComponentKey::from(Lamp::type_path()),
        path: "power".into(),
    };
    let input = world.spawn(field).id();
    let scrubber = world.spawn(ChildOf(input)).id();
    let mut pointers = world.get_resource_or_init::<PointerState>();
    let button = pointers.get_mut(PointerId::Mouse, PointerButton::Primary);
    let entry = DragEntry {
        start_pos: bevy_math::Vec2::ZERO,
        latest_pos: bevy_math::Vec2::ZERO,
    };
    button.dragging.insert(scrubber, entry);
    for id in [UndoSceneEdit::ID, RedoSceneEdit::ID] {
        let world = app.world_mut();
        let reason = world.operation_unavailable_reason(id, OperationArgs::new());
        assert_eq!(reason.unwrap().as_deref(), Some("A value is being dragged"));
    }
    app.world_mut().despawn(input);
    assert!(is_available::<UndoSceneEdit>(&mut app));
    assert!(is_available::<RedoSceneEdit>(&mut app));
}

#[test]
fn a_number_input_that_goes_away_ends_the_step_of_its_drag() {
    let (mut app, room, lamp) = scene_app();
    let field = InspectorField {
        component: ComponentKey::from(Lamp::type_path()),
        path: "power".into(),
    };
    let value = NumericValue::F32(0.5);
    let shift = NumberInputShift {
        from: value,
        by: 0.0,
        is_at_start: true,
    };
    let input = app.world_mut().spawn((field, shift)).id();
    type_number(&mut app, lamp, 0.6, false);
    type_number(&mut app, lamp, 0.7, false);
    app.world_mut().despawn(input);
    app.update();
    type_number(&mut app, lamp, 0.8, true);
    assert_eq!(steps(&app, room).len(), 2);
    undo(&mut app);
    assert!(text(&app, room).contains("power: 0.7"));
}

#[test]
fn a_scene_that_the_panels_do_not_show_is_not_edited() {
    let (mut app, room, lamp) = scene_app();
    let power = |value| FieldValue::Number(NumericValue::F32(value));
    edit(&mut app, lamp, Lamp::type_path(), "power", power(0.75));
    let before = text(&app, room);
    let sources = InspectorSources {
        sources: Default::default(),
    };
    app.world_mut().insert_resource(sources);

    let world = app.world_mut();
    let ids = world.resource::<SceneEditOperations>().iter();
    let mut asked = Vec::new();
    for id in ids.collect::<Vec<_>>() {
        if let Ok(reason) = world.operation_unavailable_reason(id, OperationArgs::new()) {
            assert_eq!(
                reason.as_deref(),
                Some("The panels do not show the scene"),
                "{id}"
            );
            asked.push(id);
        }
    }
    for id in [AddEntity::ID, PasteEntity::ID, DeleteEntity::ID] {
        assert!(asked.contains(&id), "{id} in {asked:?}");
    }
    let pasted = OperationArgs::new().with("text", String::from("#Chair"));
    assert!(world.run_operation_with::<PasteEntity>(pasted).is_err());
    assert!(world.run_operation_with::<DeleteEntity>(of(lamp)).is_err());
    let added = crate::scene::operations::try_edit(world, room, "Add".into(), |world| {
        world.despawn(lamp);
        Ok(None)
    });
    assert!(added.is_err());
    edit(&mut app, lamp, Lamp::type_path(), "power", power(2.0));
    app.world_mut().trigger(FieldMarkEdit {
        entity: lamp,
        source: InspectorSource::Local,
        component: Lamp::type_path().into(),
        path: "power".into(),
        set: false,
        others: Vec::new(),
    });
    app.update();
    assert_eq!(text(&app, room), before);

    undo(&mut app);
    assert!(text(&app, room).contains("power: 0.5"));
    redo(&mut app);
    assert_eq!(text(&app, room), before);
    app.world_mut().insert_resource(InspectorSources::local());
    assert!(is_available::<AddEntity>(&mut app));
}
