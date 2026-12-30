use alloc::{
    boxed::Box,
    collections::BTreeMap,
    string::{String, ToString},
    vec::Vec,
};
use core::time::Duration;
use std::env;

use bevy_app::{App, AppExit};
use bevy_asset::uuid::Uuid;
use bevy_ecs::prelude::*;
use bevy_operations::prelude::*;
use bevy_ui::widget::Text;
use bevy_ui_widgets::RequestClose;

use super::{
    question::{age, RecoveryDialog, RecoveryStatus},
    *,
};
use crate::{
    documents::tests::{exits, press, texts, update},
    tests::{show_editor, single, test_app_with},
    CloseDocument, DocumentSave, EditorDocumentsPlugin, EditorMenuEntry, EditorMenus, Quit,
    SaveDocument, Unattended,
};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let name = format!("bevy_recovery_{}", Uuid::new_v4().simple());
        Self(env::temp_dir().join(name))
    }

    fn copies(&self) -> usize {
        let runs = fs::read_dir(&self.0).into_iter().flatten().flatten();
        let files = runs.filter_map(|run| fs::read_dir(run.path()).ok());
        let files = files.flatten().flatten();
        files
            .filter(|file| file.path().extension().is_some_and(|end| end == "copy"))
            .count()
    }

    fn runs(&self) -> usize {
        fs::read_dir(&self.0).into_iter().flatten().count()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Resource, Default)]
struct Files(BTreeMap<String, String>);

#[derive(Component)]
struct Draft {
    text: String,
    saved: Option<String>,
}

fn save_draft(world: &mut World, draft: Entity) -> DocumentSave {
    let location = world.get::<EditorDocument>(draft).unwrap().location.clone();
    let mut draft = world.get_mut::<Draft>(draft).unwrap();
    let text = draft.text.clone();
    draft.saved = Some(text.clone());
    world.resource_mut::<Files>().0.insert(location, text);
    DocumentSave::Saved
}

fn open(world: &mut World, name: &str, location: &str) -> Entity {
    let is_unsaved = |world: &World, draft: Entity| {
        let draft = world.get::<Draft>(draft).unwrap();
        draft.saved.as_ref() != Some(&draft.text)
    };
    let saved = world.resource::<Files>().0.get(location).cloned();
    let document = EditorDocument::new(name)
        .with_location(location)
        .with_save(is_unsaved, save_draft)
        .with_recovery("draft");
    let text = saved.clone().unwrap_or_default();
    world.spawn((Draft { text, saved }, document)).id()
}

fn version(world: &World, draft: Entity) -> u64 {
    let ticks = world.entity(draft).get_change_ticks::<Draft>().unwrap();
    ticks.changed.get().into()
}

fn content(world: &World, draft: Entity) -> RecoveryContent {
    let draft = world.get::<Draft>(draft).unwrap();
    let text = draft.text.clone();
    RecoveryContent {
        saved: draft.saved.clone().map(String::into_bytes),
        text: Box::new(move || Ok(text)),
    }
}

fn restore(world: &mut World, copy: &RecoveryCopy, text: &str) -> Result<Entity, String> {
    let mut drafts = world.query_filtered::<(Entity, &EditorDocument), With<Draft>>();
    let draft = drafts
        .iter(world)
        .find(|(_, open)| !copy.location.is_empty() && open.location == copy.location)
        .map(|(draft, _)| draft);
    let draft = draft.unwrap_or_else(|| open(world, &copy.name, &copy.location));
    world.get_mut::<Draft>(draft).unwrap().text = text.to_string();
    Ok(draft)
}

fn editor(folder: &Folder, files: &[(&str, &str)]) -> App {
    let mut app = test_app_with(|app| {
        app.add_plugins(EditorDocumentsPlugin)
            .insert_resource(RecoveryFolder(folder.0.clone()))
            .insert_resource(RecoverySettings {
                enabled: true,
                interval: 0,
            })
            .add_document_recovery(
                "draft",
                DocumentRecovery {
                    version,
                    content,
                    saved: |world, location| {
                        let file = world.resource::<Files>().0.get(location)?;
                        Some(file.clone().into_bytes())
                    },
                    restore,
                },
            );
    });
    let files = files.iter();
    let files = files.map(|(path, text)| (path.to_string(), text.to_string()));
    app.insert_resource(Files(files.collect()));
    show_editor(&mut app);
    update(&mut app);
    app
}

fn open_draft(app: &mut App, name: &str) -> Entity {
    let draft = open(app.world_mut(), name, name);
    activate_document(app.world_mut(), draft);
    update(app);
    draft
}

fn write(app: &mut App, draft: Entity, text: &str) {
    app.world_mut().get_mut::<Draft>(draft).unwrap().text = text.to_string();
    settle(app);
}

fn text(app: &App, draft: Entity) -> &str {
    &app.world().get::<Draft>(draft).unwrap().text
}

fn settle(app: &mut App) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        update(app);
        let recovery = app.world().resource::<Recovery>();
        let is_busy = |open: &OpenDocument| open.writing.is_some();
        if !recovery.documents.values().any(is_busy) {
            return;
        }
        assert!(Instant::now() < end, "the copy is not written");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn dialog(app: &mut App) -> Option<Entity> {
    let world = app.world_mut();
    let mut dialogs = world.query_filtered::<Entity, With<RecoveryDialog>>();
    dialogs.iter(world).next()
}

fn answer(app: &mut App, button: &str) {
    let dialog = dialog(app).unwrap();
    press(app, dialog, button);
}

/// The folder after an editor crashed with `text` in the draft `a`.
fn crashed(text: &str) -> Folder {
    let folder = Folder::new();
    let mut app = editor(&folder, &[("a", "old")]);
    let draft = open_draft(&mut app, "a");
    write(&mut app, draft, text);
    assert_eq!(folder.copies(), 1);
    folder
}

/// An editor in which the copy in the draft `a` was restored.
fn restored(folder: &Folder) -> (App, Entity) {
    let mut app = editor(folder, &[("a", "old")]);
    let draft = open_draft(&mut app, "a");
    answer(&mut app, "Restore");
    settle(&mut app);
    (app, draft)
}

#[test]
fn a_pause_or_the_interval_ends_the_wait_for_a_copy() {
    let start = Instant::now();
    let after = |seconds| start + Duration::from_secs(seconds);
    let interval = Duration::from_secs(60);
    let mut open = OpenDocument::new("draft");
    assert!(!open.is_due(after(100), interval));

    open.waiting = Some(start);
    open.changed = after(10);
    assert!(!open.is_due(after(12), interval));
    assert!(open.is_due(after(13), interval));

    open.changed = after(60);
    assert!(open.is_due(after(60), interval));
    open.not_before = Some(after(120));
    assert!(!open.is_due(after(100), interval));
    assert!(open.is_due(after(120), interval));
}

#[test]
fn a_copy_exists_only_while_there_are_unsaved_changes() {
    let folder = Folder::new();
    let mut app = editor(&folder, &[("a", "old")]);
    let draft = open_draft(&mut app, "a");
    assert_eq!(folder.copies(), 0);

    write(&mut app, draft, "one");
    write(&mut app, draft, "two");
    assert_eq!(folder.copies(), 1);
    app.world_mut().run_operation::<SaveDocument>().unwrap();
    update(&mut app);
    assert_eq!(folder.copies(), 0);

    write(&mut app, draft, "three");
    assert_eq!(folder.copies(), 1);
    write(&mut app, draft, "two");
    assert_eq!(folder.copies(), 0);
}

#[test]
fn closing_without_saving_removes_the_copy() {
    let folder = Folder::new();
    let mut app = editor(&folder, &[]);
    let draft = open_draft(&mut app, "a");
    write(&mut app, draft, "new");
    assert_eq!(folder.copies(), 1);
    app.world_mut().run_operation::<CloseDocument>().unwrap();
    update(&mut app);
    assert_eq!(folder.copies(), 1);
    let world = app.world_mut();
    let mut dialogs = world.query_filtered::<Entity, With<bevy_ui_widgets::ModalDialog>>();
    let dialog = dialogs.single(world).unwrap();
    press(&mut app, dialog, "Don't Save");
    assert_eq!(folder.copies(), 0);
}

#[test]
fn a_normal_exit_leaves_nothing_behind() {
    let folder = Folder::new();
    let mut app = editor(&folder, &[]);
    let draft = open_draft(&mut app, "a");
    write(&mut app, draft, "new");
    let discard = OperationArgs::new().with("discard", true);
    app.world_mut().run_operation_with::<Quit>(discard).unwrap();
    app.update();
    assert_eq!(folder.runs(), 0);
}

#[test]
fn an_exit_that_nobody_was_asked_about_keeps_the_last_changes() {
    let folder = Folder::new();
    let mut app = editor(&folder, &[("a", "old")]);
    let draft = open_draft(&mut app, "a");
    app.insert_resource(RecoverySettings::default());
    write(&mut app, draft, "new");
    assert_eq!(folder.copies(), 0);
    app.world_mut().write_message(AppExit::Success);
    app.update();
    assert!(exits(&app));
    drop(app);

    let mut app = editor(&folder, &[("a", "old")]);
    let copies = find_copies(app.world_mut());
    assert_eq!(copies[0].text().unwrap(), "new");
}

#[test]
fn the_changes_of_a_crashed_editor_can_be_restored() {
    let folder = crashed("new\nlines");
    let mut app = editor(&folder, &[("a", "old")]);
    assert_eq!(dialog(&mut app), None);
    let draft = open_draft(&mut app, "a");
    let question = dialog(&mut app).unwrap();
    let shown = texts(&app, question).join(" ");
    assert!(shown.contains("changes to a were"), "{shown}");
    assert!(shown.contains("less than a minute ago"), "{shown}");
    assert!(shown.contains("The file stays as it is"), "{shown}");
    assert_eq!(text(&app, draft), "old");

    answer(&mut app, "Restore");
    settle(&mut app);
    assert_eq!(text(&app, draft), "new\nlines");
    assert!(is_document_unsaved(app.world(), draft));
    assert_eq!(app.world().resource::<Files>().0["a"], "old");
    assert_eq!((folder.copies(), folder.runs()), (1, 1));

    app.world_mut().run_operation::<SaveDocument>().unwrap();
    update(&mut app);
    assert_eq!(folder.copies(), 0);
}

#[test]
fn a_restored_copy_stays_until_the_document_is_saved() {
    let folder = crashed("new");
    let (mut app, draft) = restored(&folder);
    assert_eq!(folder.copies(), 1);
    assert_eq!(recovery_copies(app.world_mut()), []);
    write(&mut app, draft, "newer");
    assert_eq!(folder.copies(), 2);
    drop(app);

    let (mut app, _) = restored(&folder);
    assert_eq!(recovery_copies(app.world_mut()).len(), 1);
    app.world_mut().run_operation::<SaveDocument>().unwrap();
    assert_eq!(folder.copies(), 1);
}

#[test]
fn undo_after_restoring_keeps_the_copy() {
    let folder = crashed("new");
    let (mut app, draft) = restored(&folder);
    write(&mut app, draft, "newer");
    write(&mut app, draft, "old");
    assert!(!is_document_unsaved(app.world(), draft));
    assert_eq!(folder.copies(), 1);
    drop(app);

    let (mut app, draft) = restored(&folder);
    write(&mut app, draft, "old");
    app.world_mut().run_operation::<CloseDocument>().unwrap();
    update(&mut app);
    assert!(app.world().get_entity(draft).is_err());
    assert_eq!(folder.copies(), 1);
    assert_eq!(recovery_copies(app.world_mut()).len(), 1);
    drop(app);

    let (mut app, draft) = restored(&folder);
    write(&mut app, draft, "old");
    app.world_mut().run_operation::<Quit>().unwrap();
    app.update();
    assert!(exits(&app));
    drop(app);
    assert_eq!(folder.copies(), 1);

    let (mut app, draft) = restored(&folder);
    write(&mut app, draft, "old");
    app.world_mut().run_operation::<SaveDocument>().unwrap();
    assert_eq!((folder.copies(), folder.runs()), (0, 0));
}

#[test]
fn discarding_restored_changes_removes_the_copy() {
    let folder = crashed("new");
    let (mut app, _) = restored(&folder);
    app.world_mut().run_operation::<CloseDocument>().unwrap();
    update(&mut app);
    assert_eq!(folder.copies(), 1);
    let world = app.world_mut();
    let mut dialogs = world.query_filtered::<Entity, With<bevy_ui_widgets::ModalDialog>>();
    let dialog = dialogs.single(world).unwrap();
    press(&mut app, dialog, "Don't Save");
    assert_eq!((folder.copies(), folder.runs()), (0, 0));

    let folder = crashed("new");
    let (mut app, _) = restored(&folder);
    let discard = OperationArgs::new().with("discard", true);
    app.world_mut().run_operation_with::<Quit>(discard).unwrap();
    app.update();
    assert_eq!((folder.copies(), folder.runs()), (0, 0));
}

#[test]
fn a_change_right_before_a_discarding_quit_leaves_no_copy() {
    let folder = Folder::new();
    let mut app = editor(&folder, &[("a", "old")]);
    let draft = open_draft(&mut app, "a");
    app.world_mut().get_mut::<Draft>(draft).unwrap().text = "new".into();
    let discard = OperationArgs::new().with("discard", true);
    app.world_mut().run_operation_with::<Quit>(discard).unwrap();
    app.update();
    assert!(exits(&app));
    assert_eq!(folder.copies(), 0);
}

#[test]
fn a_discarded_copy_is_gone() {
    let folder = crashed("new");
    let mut app = editor(&folder, &[("a", "old")]);
    let draft = open_draft(&mut app, "a");
    answer(&mut app, "Discard");
    assert_eq!(text(&app, draft), "old");
    assert_eq!((folder.copies(), folder.runs()), (0, 0));
    assert_eq!(dialog(&mut app), None);
}

#[test]
fn a_question_without_an_answer_comes_again() {
    let folder = crashed("new");
    let mut app = editor(&folder, &[("a", "old")]);
    open_draft(&mut app, "a");
    let source = dialog(&mut app).unwrap();
    app.world_mut().trigger(RequestClose { source });
    update(&mut app);
    assert_eq!(dialog(&mut app), None);
    assert_eq!(folder.copies(), 1);

    let world = app.world_mut();
    world.run_operation::<ListRecoveryCopies>().unwrap();
    update(&mut app);
    answer(&mut app, "Discard");
    let world = app.world_mut();
    let list = world.operation_unavailable_reason(ListRecoveryCopies::ID, OperationArgs::new());
    assert!(list.unwrap().is_some());
}

#[test]
fn the_question_says_whether_the_file_was_changed_since() {
    let folder = crashed("new");
    let mut app = editor(&folder, &[("a", "other")]);
    open_draft(&mut app, "a");
    let question = dialog(&mut app).unwrap();
    let shown = texts(&app, question).join(" ");
    assert!(shown.contains("The file was changed since"), "{shown}");
}

#[test]
fn a_copy_that_is_the_same_as_the_file_is_not_offered() {
    let folder = crashed("new");
    let mut app = editor(&folder, &[("a", "new")]);
    open_draft(&mut app, "a");
    assert_eq!(dialog(&mut app), None);
    assert_eq!(folder.copies(), 0);
}

#[test]
fn documents_without_a_file_are_offered_at_the_start() {
    let folder = Folder::new();
    let mut app = editor(&folder, &[]);
    let draft = open(app.world_mut(), "Untitled", "");
    write(&mut app, draft, "new");
    drop(app);

    let mut app = editor(&folder, &[]);
    let question = dialog(&mut app).unwrap();
    let shown = texts(&app, question).join(" ");
    assert!(shown.contains("changes to Untitled were"), "{shown}");
    answer(&mut app, "Restore");
    let draft = single::<With<Draft>>(&mut app);
    assert_eq!(text(&app, draft), "new");
    drop(app);

    let folder = crashed("new");
    let mut app = editor(&folder, &[]);
    let question = dialog(&mut app).unwrap();
    let shown = texts(&app, question).join(" ");
    assert!(shown.contains("does not exist any more"), "{shown}");
}

#[test]
fn an_editor_leaves_the_copies_of_a_running_one_alone() {
    let folder = Folder::new();
    let files = [("a", "old")];
    let mut first = editor(&folder, &files);
    let draft = open_draft(&mut first, "a");
    write(&mut first, draft, "new");

    let mut second = editor(&folder, &files);
    open_draft(&mut second, "a");
    assert_eq!(dialog(&mut second), None);
    assert_eq!(recovery_copies(second.world_mut()), []);
    drop(first);
    assert_eq!(recovery_copies(second.world_mut()).len(), 1);

    let mut third = editor(&folder, &files);
    open_draft(&mut third, "a");
    assert_eq!(dialog(&mut third), None);
    second.world_mut().write_message(AppExit::Success);
    second.update();
    drop(second);
    assert_eq!(recovery_copies(third.world_mut()).len(), 1);
}

#[test]
fn a_script_lists_restores_and_discards_copies_without_a_question() {
    let folder = crashed("new");
    let mut app = editor(&folder, &[("a", "old")]);
    let run = |app: &mut App, id: &'static str, args| {
        app.init_resource::<Unattended>();
        let reply = app.world_mut().run_operation_for_reply(id, args).unwrap().1;
        app.world_mut().remove_resource::<Unattended>();
        update(app);
        reply
    };
    app.init_resource::<Unattended>();
    let draft = open_draft(&mut app, "a");
    app.world_mut().remove_resource::<Unattended>();
    update(&mut app);
    assert_eq!(dialog(&mut app), None);

    let list = |app: &mut App| {
        let reply = run(app, ListRecoveryCopies::ID, OperationArgs::new());
        let copies = reply.value.unwrap();
        copies.downcast_ref::<Vec<RecoveryCopy>>().unwrap().clone()
    };
    let copies = list(&mut app);
    let [copy] = &copies[..] else {
        panic!("{copies:?}");
    };
    assert_eq!((&*copy.location, copy.base), ("a", RecoveryBase::Unchanged));
    let args = RestoreRecoveryCopy::args(&copy.id);
    run(&mut app, RestoreRecoveryCopy::ID, args.clone());
    assert_eq!(text(&app, draft), "new");
    assert_eq!(list(&mut app), []);
    let again = run(&mut app, RestoreRecoveryCopy::ID, args);
    assert!(again.problem.unwrap().contains("no recovery copy"));
    drop(app);

    let mut app = editor(&folder, &[("a", "old")]);
    let copies = list(&mut app);
    let args = DiscardRecoveryCopy::args(&copies[0].id);
    run(&mut app, DiscardRecoveryCopy::ID, args);
    assert_eq!(folder.copies(), 0);
}

#[test]
fn a_folder_that_cannot_be_written_is_reported_until_it_can() {
    let folder = Folder::new();
    fs::write(&folder.0, "").unwrap();
    let mut app = editor(&folder, &[]);
    let draft = open_draft(&mut app, "a");
    write(&mut app, draft, "new");
    let status = single::<With<RecoveryStatus>>(&mut app);
    let shown = |app: &App| app.world().get::<Text>(status).unwrap().0.clone();
    assert_eq!(shown(&app), "Unsaved changes cannot be copied");
    assert!(is_document_unsaved(app.world(), draft));

    fs::remove_file(&folder.0).unwrap();
    write(&mut app, draft, "newer");
    assert_eq!(shown(&app), "");
    assert_eq!(folder.copies(), 1);
}

#[test]
fn a_removed_folder_is_made_again() {
    let folder = Folder::new();
    let mut app = editor(&folder, &[]);
    let draft = open_draft(&mut app, "a");
    write(&mut app, draft, "new");
    fs::remove_dir_all(&folder.0).unwrap();
    write(&mut app, draft, "newer");
    assert_eq!(folder.copies(), 1);
    assert_eq!(app.world().resource::<RecoveryProblem>().0, None);
}

#[test]
fn projects_that_share_a_folder_do_not_share_copies() {
    let of = |project: &str| {
        let folder = RecoveryFolder::of_project(Path::new("target"), Path::new(project));
        folder.0.to_string_lossy().replace('\\', "/")
    };
    assert!(of("/one/game").starts_with("target/game-"));
    assert_eq!(of("/one/game"), of("/one/game"));
    assert_ne!(of("/one/game"), of("/two/game"));
}

#[test]
fn the_file_menu_offers_recovery_after_close_and_before_quit() {
    let app = editor(&Folder::new(), &[]);
    let menus = app.world().resource::<EditorMenus>();
    let entries = menus.get(EditorMenus::FILE).unwrap().entries();
    let place = |id: &str| {
        let is_it = |entry: &EditorMenuEntry| matches!(entry, EditorMenuEntry::Operation { id: known, .. } if known == id);
        entries.iter().position(is_it).unwrap()
    };
    let recover = place(ListRecoveryCopies::ID);
    assert_eq!(recover, place(CloseDocument::ID) + 1);
    assert!(recover < place(Quit::ID));
}

#[test]
fn copies_can_be_turned_off() {
    let folder = Folder::new();
    let mut app = editor(&folder, &[]);
    let draft = open_draft(&mut app, "a");
    write(&mut app, draft, "new");
    let world = app.world_mut();
    world.run_operation::<ToggleRecoveryCopies>().unwrap();
    write(&mut app, draft, "newer");
    assert_eq!(folder.copies(), 0);
    let world = app.world_mut();
    world.run_operation::<ToggleRecoveryCopies>().unwrap();
    settle(&mut app);
    assert_eq!(folder.copies(), 1);
}

#[test]
fn the_age_of_a_copy_is_told_in_words() {
    assert_eq!(age(100, 130), "less than a minute ago");
    assert_eq!(age(100, 170), "1 minute ago");
    assert_eq!(age(0, 59 * 60), "59 minutes ago");
    assert_eq!(age(0, 5 * 3600), "5 hours ago");
    assert_eq!(age(0, 49 * 3600), "2 days ago");
    assert_eq!(age(100, 0), "less than a minute ago");
}
