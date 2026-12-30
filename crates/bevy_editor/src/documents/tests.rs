use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, AppExit};
use bevy_camera::visibility::Visibility;
use bevy_ecs::{message::Messages, prelude::*};
use bevy_inspector::{operations::ToggleInspector, overlay::InspectorOverlay};
use bevy_operations::prelude::*;
use bevy_picking::hover::Hovered;
use bevy_ui::{widget::Text, Display, Node};
use bevy_ui_widgets::{Activate, RequestClose, SelectedTab, ValueChange};

use super::{
    leave::LeaveDialog,
    tabs::{CloseButton, UnsavedDot},
    *,
};
use crate::{
    tests::{show_editor, single, test_app_with},
    Quit, Unattended,
};

#[derive(Component, Default)]
struct Note {
    is_changed: bool,
    is_broken: bool,
    asks: bool,
}

#[derive(Component)]
struct NoteDialog;

fn save_note(world: &mut World, note: Entity) -> DocumentSave {
    let mut state = world.get_mut::<Note>(note).unwrap();
    if state.asks {
        return DocumentSave::Asking(world.spawn(NoteDialog).id());
    }
    if state.is_broken {
        return DocumentSave::Failed;
    }
    state.is_changed = false;
    DocumentSave::Saved
}

fn app() -> App {
    let mut app = test_app_with(|app| {
        app.add_plugins(EditorDocumentsPlugin);
    });
    show_editor(&mut app);
    app.update();
    app
}

fn open(app: &mut App, name: &str, state: Note) -> Entity {
    let is_unsaved = |world: &World, note: Entity| world.get::<Note>(note).unwrap().is_changed;
    let document = EditorDocument::new(name)
        .with_location(format!("notes/{name}"))
        .with_save(is_unsaved, save_note);
    let note = app.world_mut().spawn((state, document)).id();
    activate_document(app.world_mut(), note);
    update(app);
    note
}

fn changed() -> Note {
    Note {
        is_changed: true,
        ..Default::default()
    }
}

pub(super) fn update(app: &mut App) {
    for _ in 0..3 {
        app.update();
    }
}

fn run<O: Operation>(app: &mut App) {
    app.world_mut().run_operation::<O>().unwrap();
    update(app);
}

pub(super) fn exits(app: &App) -> bool {
    !app.world().resource::<Messages<AppExit>>().is_empty()
}

fn dialogs(app: &mut App) -> Vec<Entity> {
    let world = app.world_mut();
    let mut dialogs = world.query_filtered::<Entity, With<LeaveDialog>>();
    dialogs.iter(world).collect()
}

fn below(app: &App, root: Entity) -> Vec<Entity> {
    let mut found = Vec::from([root]);
    let mut index = 0;
    while let Some(entity) = found.get(index) {
        let children = app.world().get::<Children>(*entity);
        found.extend(children.into_iter().flatten());
        index += 1;
    }
    found
}

pub(super) fn texts(app: &App, root: Entity) -> Vec<String> {
    let texts = below(app, root).into_iter();
    texts
        .filter_map(|entity| Some(app.world().get::<Text>(entity)?.0.clone()))
        .filter(|text| !text.is_empty())
        .collect()
}

pub(super) fn press(app: &mut App, root: Entity, button: &str) {
    let is_button = |entity: &Entity| {
        let children = app.world().get::<Children>(*entity);
        children.into_iter().flatten().any(|child| {
            let text = app.world().get::<Text>(*child);
            text.is_some_and(|text| text.0 == button)
        })
    };
    let entity = below(app, root).into_iter().find(is_button).unwrap();
    app.world_mut().trigger(Activate { entity });
    app.world_mut().flush();
    update(app);
}

fn strip(app: &mut App) -> Entity {
    single::<With<EditorDocumentTabs>>(app)
}

fn tabs(app: &mut App) -> Vec<Entity> {
    let strip = strip(app);
    let children = app.world().get::<Children>(strip);
    children.into_iter().flatten().copied().collect()
}

fn dots(app: &mut App) -> Vec<bool> {
    let tabs = tabs(app);
    let is_shown = |tab: Entity| {
        let dot = below(app, tab)
            .into_iter()
            .find(|part| app.world().get::<UnsavedDot>(*part).is_some());
        app.world().get::<Node>(dot.unwrap()).unwrap().display == Display::Flex
    };
    tabs.into_iter().map(is_shown).collect()
}

fn open_documents(app: &App) -> Vec<Entity> {
    app.world().resource::<EditorDocuments>().iter().collect()
}

fn active(app: &App) -> Option<Entity> {
    app.world().resource::<EditorDocuments>().active()
}

#[test]
fn the_cross_of_an_unsaved_document_is_shown_in_place_of_the_dot_under_the_pointer() {
    let mut app = app();
    open(&mut app, "first", changed());
    app.update();
    let tab = tabs(&mut app)[0];
    let cross = below(&app, tab)
        .into_iter()
        .find(|part| app.world().get::<CloseButton>(*part).is_some())
        .unwrap();
    let display = |app: &App| app.world().get::<Node>(cross).unwrap().display;
    assert_eq!((dots(&mut app), display(&app)), (vec![true], Display::None));
    app.world_mut().entity_mut(tab).insert(Hovered(true));
    app.update();
    assert_eq!(
        (dots(&mut app), display(&app)),
        (vec![false], Display::Flex)
    );
}

#[test]
fn each_document_has_a_tab_that_selects_and_closes_it() {
    let mut app = app();
    let strip = strip(&mut app);
    let display = |app: &App| app.world().get::<Node>(strip).unwrap().display;
    assert_eq!(display(&app), Display::None);
    let first = open(&mut app, "first", Note::default());
    let second = open(&mut app, "second", changed());
    assert_eq!(display(&app), Display::Flex);
    let shown = tabs(&mut app);
    assert_eq!(texts(&app, shown[0]), ["first"]);
    assert_eq!(texts(&app, shown[1]), ["second"]);
    assert_eq!(dots(&mut app), [false, true]);
    let selected = |app: &App| app.world().get::<SelectedTab>(strip).unwrap().0;
    assert_eq!(selected(&app), Some(shown[1]));

    app.world_mut().trigger(ValueChange {
        source: strip,
        value: Some(shown[0]),
        is_final: true,
    });
    update(&mut app);
    assert_eq!(active(&app), Some(first));
    assert_eq!(selected(&app), Some(shown[0]));

    app.world_mut().get_mut::<Note>(first).unwrap().is_changed = true;
    app.world_mut()
        .get_mut::<EditorDocument>(first)
        .unwrap()
        .note = "changed".into();
    update(&mut app);
    assert_eq!(dots(&mut app), [true, true]);
    assert_eq!(texts(&app, shown[0]), ["first", "changed"]);
    assert_eq!(tabs(&mut app), shown);

    app.world_mut().despawn(first);
    update(&mut app);
    assert_eq!(active(&app), Some(second));
    assert_eq!(tabs(&mut app), [shown[1]]);
    app.world_mut().despawn(second);
    update(&mut app);
    assert_eq!(active(&app), None);
    assert_eq!(display(&app), Display::None);
}

#[test]
fn documents_with_the_same_name_show_where_they_are() {
    let mut app = app();
    open(&mut app, "same", Note::default());
    let other = open(&mut app, "same", Note::default());
    app.world_mut()
        .get_mut::<EditorDocument>(other)
        .unwrap()
        .location = "other/same".into();
    update(&mut app);
    let shown = tabs(&mut app);
    assert_eq!(texts(&app, shown[0]), ["notes/same"]);
    assert_eq!(texts(&app, shown[1]), ["other/same"]);
}

#[test]
fn an_unsaved_document_is_closed_only_after_a_question() {
    let mut app = app();
    let note = open(&mut app, "note", changed());

    run::<CloseDocument>(&mut app);
    let dialog = dialogs(&mut app)[0];
    let question = "Save the changes to note?".to_string();
    assert!(texts(&app, dialog).contains(&question));
    press(&mut app, dialog, "Cancel");
    assert!(dialogs(&mut app).is_empty());
    assert_eq!(open_documents(&app), [note]);
    assert!(is_document_unsaved(app.world(), note));

    run::<CloseDocument>(&mut app);
    let dialog = dialogs(&mut app)[0];
    app.world_mut().trigger(RequestClose { source: dialog });
    update(&mut app);
    assert_eq!(open_documents(&app), [note]);

    app.world_mut().get_mut::<Note>(note).unwrap().is_broken = true;
    run::<CloseDocument>(&mut app);
    let dialog = dialogs(&mut app)[0];
    press(&mut app, dialog, "Save");
    assert_eq!(open_documents(&app), [note]);

    app.world_mut().get_mut::<Note>(note).unwrap().is_broken = false;
    run::<CloseDocument>(&mut app);
    let dialog = dialogs(&mut app)[0];
    press(&mut app, dialog, "Save");
    assert!(open_documents(&app).is_empty());

    open(&mut app, "note", changed());
    run::<CloseDocument>(&mut app);
    let dialog = dialogs(&mut app)[0];
    press(&mut app, dialog, "Don't Save");
    assert!(open_documents(&app).is_empty());
}

#[test]
fn quitting_asks_once_about_all_unsaved_documents() {
    let mut app = app();
    let first = open(&mut app, "first", changed());
    open(&mut app, "second", Note::default());
    let third = open(&mut app, "third", changed());
    run::<Quit>(&mut app);
    run::<Quit>(&mut app);
    let open = dialogs(&mut app);
    assert_eq!(open.len(), 1);
    let shown = texts(&app, open[0]);
    assert!(shown.contains(&"first".to_string()) && shown.contains(&"third".to_string()));
    assert!(!shown.contains(&"second".to_string()));
    press(&mut app, open[0], "Cancel");
    assert!(!exits(&app));

    app.world_mut().get_mut::<Note>(first).unwrap().is_broken = true;
    run::<Quit>(&mut app);
    let dialog = dialogs(&mut app)[0];
    press(&mut app, dialog, "Save");
    assert!(!exits(&app));
    assert_eq!(active(&app), Some(first));
    assert!(!is_document_unsaved(app.world(), third));

    app.world_mut().run_operation::<Quit>().unwrap();
    let dialog = dialogs(&mut app)[0];
    let button = "Don't Save";
    let is_button = |entity: &Entity| {
        let children = app.world().get::<Children>(*entity);
        let mut texts = children.into_iter().flatten();
        texts.any(|child| {
            app.world()
                .get::<Text>(*child)
                .is_some_and(|text| text.0 == button)
        })
    };
    let entity = below(&app, dialog).into_iter().find(is_button).unwrap();
    app.world_mut().trigger(Activate { entity });
    app.world_mut().flush();
    assert!(exits(&app));
}

#[test]
fn quitting_without_unsaved_documents_does_not_ask() {
    let mut app = app();
    open(&mut app, "note", Note::default());
    app.world_mut().run_operation::<Quit>().unwrap();
    assert!(exits(&app));
}

#[test]
fn the_question_brings_a_hidden_editor_back() {
    let mut app = app();
    open(&mut app, "note", changed());
    run::<ToggleInspector>(&mut app);
    let overlay = single::<With<InspectorOverlay>>(&mut app);
    let visibility = |app: &App| *app.world().get::<Visibility>(overlay).unwrap();
    assert_eq!(visibility(&app), Visibility::Hidden);
    leave_all_documents(app.world_mut(), |_| panic!("nobody answered"));
    update(&mut app);
    assert_eq!(visibility(&app), Visibility::Inherited);
}

#[test]
fn saving_waits_for_the_question_of_a_document() {
    let mut app = app();
    let first = open(
        &mut app,
        "first",
        Note {
            asks: true,
            ..changed()
        },
    );
    let second = open(&mut app, "second", changed());
    let close_dialog = |app: &mut App| {
        let dialog = single::<With<NoteDialog>>(app);
        app.world_mut().despawn(dialog);
        update(app);
    };

    run::<SaveAllDocuments>(&mut app);
    assert_eq!(active(&app), Some(first));
    assert!(is_document_unsaved(app.world(), second));
    close_dialog(&mut app);
    assert!(is_document_unsaved(app.world(), second));

    run::<SaveAllDocuments>(&mut app);
    app.world_mut().get_mut::<Note>(first).unwrap().is_changed = false;
    close_dialog(&mut app);
    assert!(!is_document_unsaved(app.world(), second));
}

#[test]
fn unsaved_changes_are_kept_while_nobody_is_there_to_answer() {
    let mut app = app();
    app.init_resource::<Unattended>();
    let first = open(&mut app, "first", changed());
    let run = |app: &mut App, id: &str, args: OperationArgs| {
        let ran = app.world_mut().run_operation_for_reply(id, args).unwrap();
        update(app);
        (ran.0, ran.1.problem.unwrap_or_default())
    };
    for id in [CloseDocument::ID, Quit::ID] {
        let (outcome, problem) = run(&mut app, id, OperationArgs::new());
        assert_eq!(outcome, OperationOutcome::Canceled);
        assert!(problem.contains("first") && problem.contains("`discard`"));
        assert!(dialogs(&mut app).is_empty() && !exits(&app));
        assert!(is_document_unsaved(app.world(), first));
    }
    app.world_mut().get_mut::<Note>(first).unwrap().is_broken = true;
    let (outcome, _) = run(&mut app, SaveDocument::ID, OperationArgs::new());
    assert_eq!(outcome, OperationOutcome::Canceled);

    let discard = || OperationArgs::new().with("discard", true);
    run(&mut app, CloseDocument::ID, discard());
    assert!(app.world().get_entity(first).is_err());
    open(&mut app, "second", changed());
    app.world_mut()
        .run_operation_with::<Quit>(discard())
        .unwrap();
    assert!(exits(&app));
}
