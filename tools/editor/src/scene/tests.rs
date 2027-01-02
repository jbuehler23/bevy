use bevy::{
    editor::{
        leave_all_documents, recovery_copies,
        scene_document::{
            children_list, edit_component, edit_scene, paste_scene_text, preview_of,
            rename_scene_entity, undo_scene_edit, RefusedEdit, SceneEdit, ScenePlace,
        },
        ApplyToFile, CloseDocument, MaterialFiles, OpenFile, OpenPlacedScene, PlaceFile,
        ProjectFilesPlugin, Quit, RecoverySettings, SaveAsScene, SaveDocument, Unattended,
        UndoSceneEdit,
    },
    input_focus::InputFocus,
    inspector::{
        details_panel::{FieldEdit, FieldValue},
        overlay::{
            InspectorOverlay, InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement,
        },
        InspectableEntity, InspectorAlsoSelected, InspectorHidden, InspectorLocked,
        InspectorSelection, InspectorSource,
    },
    operations::OperationsPlugin,
    reflect::TypePath,
    scene::UnresolvedEntries,
    text::EditableText,
    ui_widgets::{Activate, DockEdge, ModalDialog, NumericValue, RequestClose},
    window::{PrimaryWindow, WindowCloseRequested},
    world_serialization::WorldAsset,
};
use core::{any::TypeId, time::Duration};
use std::{path::PathBuf, sync::PoisonError};

use super::{
    dialogs::{accept_path, ChangeDialog, SaveAsDialog, SavePathInput},
    session::ScenesOfProject,
    *,
};
use crate::{
    open::{take_next_project, OpenProject, OpenProjectPlugin},
    project_assets,
    settings::RecentProjects,
    shell::ProjectShellPlugin,
    tests::{TestFolder, OPENS_PROJECT},
};

const ROOM: &str = "// A room.
#Room
game::Door { open: true }
Transform { translation: Vec3 { x: 1.0 } }
Children [
    :\"parts/lamp.bsn\"
    #Lamp
]
";

fn project_folder() -> TestFolder {
    let folder = TestFolder::new();
    folder
        .write(
            "Cargo.toml",
            "[package]\nname = \"game\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .write("src/main.rs", "")
        .write("assets/room.bsn", ROOM)
        .write("assets/parts/lamp.bsn", "game::Glow Transform")
        .write(
            "assets/broken.bsn",
            "#Broken\nTransform { translation 1 }\n",
        )
        .write("assets/.hidden/old.bsn", "")
        .write("other.bsn", "#Other");
    folder
}

fn scene_app() -> (App, TestFolder) {
    let folder = project_folder();
    (
        app_in(&folder, Duration::MAX, ProjectScenes::default()),
        folder,
    )
}

fn watching_app() -> (App, TestFolder) {
    let folder = project_folder();
    (
        app_in(&folder, Duration::ZERO, ProjectScenes::default()),
        folder,
    )
}

fn app_in(folder: &TestFolder, interval: Duration, scenes: ProjectScenes) -> App {
    app_with(folder, interval, scenes, |_| {})
}

fn app_with(
    folder: &TestFolder,
    interval: Duration,
    scenes: ProjectScenes,
    build: impl FnOnce(&mut App),
) -> App {
    let mut project = Project::open(&folder.0).unwrap();
    project.target = folder.0.join("target");
    let mut app = App::new();
    app.insert_resource(UnresolvedEntries::LeaveOut)
        .add_plugins((
            TaskPoolPlugin::default(),
            project_assets(&project),
            bevy::scene::ScenePlugin,
            OperationsPlugin,
            SceneFilePlugin,
        ))
        .init_asset::<Image>()
        .init_asset::<bevy::image::Svg>()
        .init_asset::<Font>()
        .register_type::<Transform>()
        .register_type::<Children>()
        .register_inspector_panel(
            PROBLEMS_PANEL,
            InspectorPanel::new(
                "Problems",
                InspectorPanelPlacement::edge(DockEdge::Bottom),
                || bsn! { Node },
            ),
        )
        .init_resource::<InspectorSelection>()
        .init_resource::<InspectorAlsoSelected>()
        .init_resource::<InputFocus>()
        .insert_resource(scenes)
        .insert_resource(project);
    app.world_mut().spawn((Node::default(), InspectorOverlay));
    app.insert_resource(DiskCheckInterval(interval));
    build(&mut app);
    app.finish();
    app.cleanup();
    update(&mut app);
    app
}

fn update(app: &mut App) {
    for _ in 0..20 {
        app.update();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn open(app: &mut App, path: &str) {
    app.world_mut()
        .run_operation_with::<OpenScene>(OpenScene::args(path))
        .unwrap();
    update(app);
}

fn save(app: &mut App) {
    app.world_mut().run_operation::<SaveDocument>().unwrap();
    update(app);
}

fn scene(app: &mut App) -> Option<Entity> {
    active_scene(app.world())
}

fn move_to(app: &mut App, x: f32) {
    write_position(app, x);
    update(app);
}

fn write_position(app: &mut App, x: f32) {
    let scene = scene(app).unwrap();
    edit_scene(app.world_mut(), scene, SceneEdit::new("Move"), |world| {
        edit_component(world, scene, TypeId::of::<Transform>(), |value| {
            value.downcast_mut::<Transform>().unwrap().translation.x = x;
        })
    })
    .unwrap();
}

fn undo(app: &mut App) {
    let scene = scene(app).unwrap();
    undo_scene_edit(app.world_mut(), scene).unwrap();
    update(app);
}

fn is_unsaved(app: &App, scene: Entity) -> bool {
    is_document_unsaved(app.world(), scene)
}

fn documents(app: &App) -> Vec<String> {
    let documents = app.world().resource::<EditorDocuments>().iter();
    documents
        .map(|scene| app.world().get::<EditorDocument>(scene).unwrap())
        .map(|document| document.name.clone())
        .collect()
}

fn note(app: &App, scene: Entity) -> &str {
    &app.world().get::<EditorDocument>(scene).unwrap().note
}

fn current_text(app: &App, scene: Entity) -> String {
    scene_text(app.world(), scene).unwrap().unwrap()
}

fn select(app: &mut App, entity: Entity) {
    app.world_mut().resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(entity, InspectorSource::Local));
}

fn selected(app: &App) -> Option<Entity> {
    let selection = app.world().resource::<InspectorSelection>();
    selection.0.as_ref().map(|selected| selected.entity)
}

fn dialogs<C: Component>(app: &mut App) -> Vec<Entity> {
    let world = app.world_mut();
    let mut dialogs = world.query_filtered::<Entity, With<C>>();
    dialogs.iter(world).collect()
}

fn press(app: &mut App, button: &str) {
    let world = app.world_mut();
    let mut buttons = world.query::<(Entity, &Children)>();
    let mut texts = world.query::<&Text>();
    let buttons = buttons.iter(world).filter(|(_, children)| {
        let mut texts = children
            .iter()
            .filter_map(|child| texts.get(world, child).ok());
        texts.any(|text| text.0 == button)
    });
    let entity = buttons.map(|(entity, _)| entity).last().unwrap();
    world.trigger(Activate { entity });
    world.flush();
    update(app);
}

fn enter_path(app: &mut App, path: &str) {
    let world = app.world_mut();
    let mut inputs = world.query_filtered::<&mut EditableText, With<SavePathInput>>();
    let mut input = inputs.single_mut(world).unwrap();
    *input = EditableText::new(path);
    accept_path(app.world_mut());
    update(app);
}

fn exits(app: &App) -> bool {
    !app.world().resource::<Messages<AppExit>>().is_empty()
}

fn on_disk(folder: &TestFolder, file: &str) -> String {
    fs::read_to_string(folder.0.join(file)).unwrap()
}

fn file_problem(app: &App) -> Option<&Problem> {
    app.world()
        .resource::<SceneFileProblems>()
        .files
        .last()
        .map(|(_, problem)| problem)
}

#[test]
fn a_scene_is_opened_edited_and_saved() {
    let (mut app, folder) = scene_app();
    assert!(app.world_mut().run_operation::<SaveDocument>().is_err());
    open(&mut app, "room.bsn");
    save(&mut app);
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);

    move_to(&mut app, 2.5);
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);
    save(&mut app);
    let saved = ROOM.replace("1.0", "2.5");
    assert_eq!(on_disk(&folder, "assets/room.bsn"), saved);
    assert_eq!(file_problem(&app), None);
    assert!(!folder.0.join("assets/room.bsn.new").exists());

    let problems = &app.world().resource::<SceneFileProblems>().entries;
    assert_eq!(problems.len(), 1);
    assert!(problems[0].message.starts_with("Room: "));
    let place = problems[0].place.as_ref().unwrap();
    assert_eq!((place.file.as_str(), place.line), ("room.bsn", 3));
}

#[test]
fn an_included_file_with_unknown_types_is_previewed() {
    let (mut app, _folder) = scene_app();
    open(&mut app, "room.bsn");
    let root = scene(&mut app).unwrap();
    let lamp = app.world().get::<Children>(root).unwrap()[0];
    let preview = preview_of(app.world(), lamp).unwrap();
    assert!(app.world().entity(preview).contains::<Transform>());
}

#[test]
fn a_file_that_cannot_be_opened_leaves_the_open_scene() {
    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    move_to(&mut app, 2.5);
    let root = scene(&mut app);

    open(&mut app, "broken.bsn");
    let problem = file_problem(&app).unwrap();
    let place = problem.place.as_ref().unwrap();
    assert_eq!((place.file.as_str(), place.line), ("broken.bsn", 2));
    assert_eq!(place.column, 25);
    let panels = app.world().resource::<InspectorPanels>();
    assert!(panels.is_open(PROBLEMS_PANEL));
    let outside = folder.0.join("other.bsn").to_string_lossy().into_owned();
    for path in ["gone.bsn", "../other.bsn", outside.as_str()] {
        open(&mut app, path);
        assert!(file_problem(&app).is_some());
    }

    assert_eq!(scene(&mut app), root);
    save(&mut app);
    assert_eq!(file_problem(&app), None);
    let saved = ROOM.replace("1.0", "2.5");
    assert_eq!(on_disk(&folder, "assets/room.bsn"), saved);
}

#[test]
fn the_dialog_lists_the_scene_files() {
    let (mut app, folder) = scene_app();
    let files = scene_files(&folder.0.join("assets"));
    assert_eq!(files, ["broken.bsn", "parts/lamp.bsn", "room.bsn"]);
    app.world_mut().run_operation::<OpenScene>().unwrap();
    update(&mut app);
    let world = app.world_mut();
    let mut texts = world.query::<&Text>();
    assert!(texts.iter(world).any(|text| text.0 == "parts/lamp.bsn"));
    open(&mut app, "room.bsn");
    let world = app.world_mut();
    let mut dialogs = world.query_filtered::<(), With<OpenSceneDialog>>();
    assert_eq!(dialogs.iter(world).count(), 0);
}

#[test]
fn an_edit_marks_a_scene_unsaved_and_saving_clears_the_mark() {
    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    assert!(!is_unsaved(&app, room));
    move_to(&mut app, 2.5);
    assert!(is_unsaved(&app, room));
    save(&mut app);
    assert!(!is_unsaved(&app, room));
    undo(&mut app);
    assert!(is_unsaved(&app, room));
    save(&mut app);
    assert!(!is_unsaved(&app, room));
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);
}

#[test]
fn each_scene_opens_in_its_own_tab_once() {
    let (mut app, _folder) = scene_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app);
    open(&mut app, "parts/lamp.bsn");
    let lamp = scene(&mut app);
    assert_ne!(room, lamp);
    assert_eq!(documents(&app), ["room.bsn", "lamp.bsn"]);
    open(&mut app, "./room.bsn");
    assert_eq!(scene(&mut app), room);
    assert_eq!(documents(&app), ["room.bsn", "lamp.bsn"]);
}

#[test]
fn undo_in_one_scene_leaves_the_other() {
    let (mut app, _folder) = scene_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    move_to(&mut app, 2.5);
    let moved = current_text(&app, room);
    open(&mut app, "parts/lamp.bsn");
    let lamp = scene(&mut app).unwrap();
    move_to(&mut app, 4.0);
    undo(&mut app);
    assert!(!is_unsaved(&app, lamp));
    assert!(is_unsaved(&app, room));
    assert_eq!(current_text(&app, room), moved);
}

#[test]
fn a_new_scene_asks_for_its_name_when_it_is_saved() {
    let (mut app, folder) = scene_app();
    app.world_mut().run_operation::<NewScene>().unwrap();
    app.world_mut().run_operation::<NewScene>().unwrap();
    update(&mut app);
    assert_eq!(documents(&app), ["Untitled", "Untitled 2"]);
    let new = scene(&mut app).unwrap();
    let preview = preview_of(app.world(), new).unwrap();
    assert!(app.world().entity(preview).contains::<Transform>());
    assert!(app.world().entity(preview).contains::<Visibility>());

    save(&mut app);
    assert_eq!(dialogs::<SaveAsDialog>(&mut app).len(), 1);
    enter_path(&mut app, "room");
    assert_eq!(dialogs::<SaveAsDialog>(&mut app).len(), 1);
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);
    enter_path(&mut app, "../outside.bsn");
    assert_eq!(dialogs::<SaveAsDialog>(&mut app).len(), 1);
    assert!(!folder.0.join("outside.bsn").exists());
    enter_path(&mut app, "new/hall");
    assert!(dialogs::<SaveAsDialog>(&mut app).is_empty());
    assert_eq!(on_disk(&folder, "assets/new/hall.bsn"), NEW_SCENE);
    assert_eq!(documents(&app), ["Untitled", "hall.bsn"]);

    app.world_mut().run_operation::<SaveSceneAs>().unwrap();
    update(&mut app);
    enter_path(&mut app, "room.bsn");
    enter_path(&mut app, "room.bsn");
    assert!(dialogs::<SaveAsDialog>(&mut app).is_empty());
    assert_eq!(on_disk(&folder, "assets/room.bsn"), NEW_SCENE);
}

#[test]
fn a_scene_is_not_saved_over_one_in_another_tab() {
    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    open(&mut app, "parts/lamp.bsn");
    let args = OperationArgs::new()
        .with("path", "room.bsn".to_owned())
        .with("replace", true);
    let world = app.world_mut();
    let _ = world.run_operation_with::<SaveSceneAs>(args);
    update(&mut app);
    assert!(file_problem(&app).is_some());
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);
}

#[test]
fn closing_and_quitting_ask_before_edits_are_lost() {
    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    move_to(&mut app, 2.5);
    app.world_mut().run_operation::<CloseDocument>().unwrap();
    update(&mut app);
    press(&mut app, "Cancel");
    assert_eq!(scene(&mut app), Some(room));
    assert!(is_unsaved(&app, room));

    app.world_mut().run_operation::<NewScene>().unwrap();
    move_to(&mut app, 1.0);
    let quit = |app: &mut App| {
        leave_all_documents(app.world_mut(), |world| {
            world.write_message(AppExit::Success);
        });
        update(app);
    };
    quit(&mut app);
    assert_eq!(dialogs::<ModalDialog>(&mut app).len(), 1);
    press(&mut app, "Cancel");
    assert!(!exits(&app));
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);

    quit(&mut app);
    press(&mut app, "Save");
    let asking = dialogs::<SaveAsDialog>(&mut app);
    assert_eq!(asking.len(), 1);
    app.world_mut().trigger(RequestClose { source: asking[0] });
    update(&mut app);
    assert!(!exits(&app));
    assert_eq!(documents(&app).len(), 2);
}

#[cfg(unix)]
#[test]
fn a_failed_save_keeps_the_file_and_the_unsaved_mark() {
    use std::os::unix::fs::PermissionsExt;

    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    move_to(&mut app, 2.5);
    let assets = folder.0.join("assets");
    let set_mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    for (path, locked, open) in [
        (assets.clone(), 0o555, 0o755),
        (assets.join("room.bsn"), 0o444, 0o644),
    ] {
        set_mode(&path, locked);
        save(&mut app);
        set_mode(&path, open);
        assert!(file_problem(&app).is_some());
        assert!(is_unsaved(&app, room));
        assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);
    }
    save(&mut app);
    assert!(!is_unsaved(&app, room));
    assert_eq!(file_problem(&app), None);
}

#[cfg(unix)]
#[test]
fn saving_keeps_permissions_and_links() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let (mut app, folder) = scene_app();
    let assets = folder.0.join("assets");
    fs::set_permissions(assets.join("room.bsn"), fs::Permissions::from_mode(0o640)).unwrap();
    symlink("../room.bsn", assets.join("parts/link.bsn")).unwrap();
    open(&mut app, "parts/link.bsn");
    move_to(&mut app, 2.5);
    save(&mut app);
    assert!(assets.join("parts/link.bsn").is_symlink());
    assert!(on_disk(&folder, "assets/room.bsn").contains("2.5"));
    let mode = fs::metadata(assets.join("room.bsn"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o640);
    let left = fs::read_dir(assets.join("parts")).unwrap().count();
    assert_eq!(left, 2);
    assert!(!fs::read_dir(&assets).unwrap().any(|file| {
        file.unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".new")
    }));
}

#[test]
fn a_file_changed_on_disk_is_read_again_and_the_selection_stays() {
    let (mut app, folder) = watching_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    let lamp = app.world().get::<Children>(room).unwrap()[0];
    select(&mut app, lamp);
    folder.write(
        "assets/room.bsn",
        "#Room\nTransform\nChildren [\n    #Chair\n    --\n    #Lamp Transform\n]\n",
    );
    update(&mut app);
    assert!(!is_unsaved(&app, room));
    let kept = selected(&app).unwrap();
    assert_eq!(
        app.world().get::<SceneNode>(kept).unwrap().name(),
        Some("Lamp")
    );
    assert!(current_text(&app, room).contains("Chair"));
    assert_eq!(note(&app, room), "");

    folder.write("assets/room.bsn", "#Room {{\n");
    update(&mut app);
    assert!(file_problem(&app).is_some());
    assert!(current_text(&app, room).contains("Chair"));
}

#[test]
fn a_change_on_disk_asks_when_there_are_unsaved_edits() {
    let (mut app, folder) = watching_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    move_to(&mut app, 2.5);
    open(&mut app, "parts/lamp.bsn");
    folder.write("assets/room.bsn", "#Changed\nTransform\n");
    update(&mut app);
    assert_eq!(note(&app, room), "changed on disk");
    assert!(dialogs::<ChangeDialog>(&mut app).is_empty());

    activate_document(app.world_mut(), room);
    update(&mut app);
    let asking = dialogs::<ChangeDialog>(&mut app);
    assert_eq!(asking.len(), 1);
    app.world_mut().trigger(RequestClose { source: asking[0] });
    update(&mut app);
    assert!(dialogs::<ChangeDialog>(&mut app).is_empty());
    assert_eq!(note(&app, room), "changed on disk");

    save(&mut app);
    assert_eq!(on_disk(&folder, "assets/room.bsn"), "#Changed\nTransform\n");
    press(&mut app, "Keep Mine");
    assert!(on_disk(&folder, "assets/room.bsn").contains("2.5"));
    assert!(!is_unsaved(&app, room));
    assert_eq!(note(&app, room), "");

    move_to(&mut app, 3.5);
    let mine = current_text(&app, room);
    folder.write("assets/room.bsn", "#Again\nTransform\n");
    update(&mut app);
    press(&mut app, "Reload");
    assert!(!is_unsaved(&app, room));
    assert!(current_text(&app, room).contains("#Again"));
    undo(&mut app);
    assert_eq!(current_text(&app, room), mine);
}

#[test]
fn reloading_while_quitting_does_not_quit() {
    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    move_to(&mut app, 2.5);
    folder.write("assets/room.bsn", "#Changed\nTransform\n");
    leave_all_documents(app.world_mut(), |world| {
        world.write_message(AppExit::Success);
    });
    update(&mut app);
    press(&mut app, "Save");
    press(&mut app, "Reload");
    assert!(!exits(&app));
    undo(&mut app);
    let room = scene(&mut app).unwrap();
    assert!(current_text(&app, room).contains("2.5"));
}

#[test]
fn a_file_that_is_gone_is_written_again_by_saving() {
    let (mut app, folder) = watching_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    fs::remove_file(folder.0.join("assets/room.bsn")).unwrap();
    update(&mut app);
    assert_eq!(note(&app, room), "not on disk");
    save(&mut app);
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);
    assert_eq!(note(&app, room), "");
}

#[test]
fn open_scenes_come_back_at_the_next_start() {
    let folder = project_folder();
    let mut app = app_in(&folder, Duration::MAX, ProjectScenes::default());
    open(&mut app, "room.bsn");
    open(&mut app, "parts/lamp.bsn");
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    let text = current_text(&app, room);
    let scenes = app.world().resource::<ProjectScenes>().clone();
    let known = scenes.of(&folder.0).unwrap();
    assert_eq!(known.open, ["room.bsn", "parts/lamp.bsn"]);
    assert_eq!(known.recent, ["room.bsn", "parts/lamp.bsn"]);
    assert_eq!(known.active, "room.bsn");
    drop(app);

    let mut app = app_in(&folder, Duration::MAX, scenes.clone());
    assert_eq!(documents(&app), ["room.bsn", "lamp.bsn"]);
    let room = scene(&mut app).unwrap();
    assert_eq!(documents(&app)[0], "room.bsn");
    assert_eq!(current_text(&app, room), text);
    assert_eq!(file_problem(&app), None);
    drop(app);

    folder.write("assets/parts/lamp.bsn", "Transform { translation 1 }");
    let app = app_with(&folder, Duration::MAX, scenes, close_problems);
    assert_eq!(documents(&app), ["room.bsn"]);
    let message = &file_problem(&app).unwrap().message;
    assert_eq!(message, "parts/lamp.bsn is not a scene");
    let panels = app.world().resource::<InspectorPanels>();
    assert!(panels.is_open(PROBLEMS_PANEL));
}

fn close_problems(app: &mut App) {
    let mut panels = app.world_mut().resource_mut::<InspectorPanels>();
    panels.set_open(PROBLEMS_PANEL, false);
}

#[test]
fn an_open_scene_whose_file_is_gone_is_skipped_at_the_next_start() {
    let folder = project_folder();
    let scenes = ProjectScenes {
        projects: vec![ScenesOfProject {
            folder: folder.0.to_string_lossy().into_owned(),
            open: vec!["gone/hall.bsn".to_owned(), "room.bsn".to_owned()],
            active: "gone/hall.bsn".to_owned(),
            ..default()
        }],
    };
    let mut app = app_with(&folder, Duration::MAX, scenes, close_problems);
    assert_eq!(documents(&app), ["room.bsn"]);
    assert!(dialogs::<ModalDialog>(&mut app).is_empty());
    let panels = app.world().resource::<InspectorPanels>();
    assert!(!panels.is_open(PROBLEMS_PANEL));
    let problems = &app.world().resource::<SceneFileProblems>().files;
    let paths = problems.iter().map(|(path, _)| path.as_str());
    assert_eq!(paths.collect::<Vec<_>>(), ["gone/hall.bsn"]);
    let scenes = app.world().resource::<ProjectScenes>();
    let known = scenes.of(&folder.0).unwrap();
    assert_eq!(known.open, ["room.bsn"]);
    assert_eq!(known.active, "room.bsn");
}

#[test]
fn hidden_and_locked_entities_are_remembered_for_each_scene() {
    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    let lamp = app.world().get::<Children>(room).unwrap()[0];
    app.world_mut()
        .entity_mut(lamp)
        .insert((InspectorHidden, InspectorLocked));
    update(&mut app);
    let marks = |app: &App| {
        let scenes = app.world().resource::<ProjectScenes>();
        scenes.of(&folder.0).unwrap().marks.clone()
    };
    let [remembered] = &marks(&app)[..] else {
        panic!("{:?}", marks(&app));
    };
    assert_eq!(remembered.scene, "room.bsn");
    assert_eq!(remembered.hidden, ["/Lamp"]);
    assert_eq!(remembered.locked, ["/Lamp"]);
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);

    rename_scene_entity(app.world_mut(), lamp, "Lantern").unwrap();
    app.world_mut().entity_mut(lamp).remove::<InspectorLocked>();
    update(&mut app);
    assert_eq!(marks(&app)[0].hidden, ["/Lantern"]);
    assert!(marks(&app)[0].locked.is_empty());
    app.world_mut()
        .run_operation_with::<SaveDocument>(OperationArgs::new())
        .unwrap();

    let scenes = app.world().resource::<ProjectScenes>().clone();
    let mut app = app_in(&folder, Duration::MAX, scenes);
    let room = scene(&mut app).unwrap();
    let lamp = app.world().get::<Children>(room).unwrap()[0];
    assert!(app.world().get::<InspectorHidden>(lamp).is_some());
    assert!(app.world().get::<InspectorLocked>(lamp).is_none());
    assert_eq!(marks(&app)[0].hidden, ["/Lantern"]);
    app.world_mut().entity_mut(lamp).remove::<InspectorHidden>();
    update(&mut app);
    assert!(marks(&app).is_empty());
}

#[test]
fn scenes_are_remembered_for_each_project() {
    let folder = project_folder();
    let other = ScenesOfProject {
        folder: "/other".to_owned(),
        open: vec!["room.bsn".to_owned()],
        ..default()
    };
    let scenes = ProjectScenes {
        projects: vec![other.clone()],
    };
    let mut app = app_in(&folder, Duration::MAX, scenes);
    assert!(documents(&app).is_empty());
    open(&mut app, "parts/lamp.bsn");
    let scenes = app.world().resource::<ProjectScenes>();
    assert_eq!(scenes.of(Path::new("/other")), Some(&other));
    assert_eq!(scenes.of(&folder.0).unwrap().open, ["parts/lamp.bsn"]);
}

#[test]
fn every_way_out_asks_about_unsaved_edits_first() {
    let _guard = OPENS_PROJECT.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = project_folder();
    let other = project_folder();
    let mut app = app_with(&folder, Duration::MAX, ProjectScenes::default(), |app| {
        app.init_resource::<RecentProjects>()
            .add_message::<WindowCloseRequested>()
            .register_operation::<Quit>()
            .add_plugins((OpenProjectPlugin, ProjectShellPlugin));
    });
    let window = app.world_mut().spawn(PrimaryWindow).id();
    let second = app.world_mut().spawn_empty().id();
    open(&mut app, "room.bsn");
    move_to(&mut app, 2.5);

    let asks = |app: &mut App| {
        update(app);
        assert_eq!(dialogs::<ModalDialog>(app).len(), 1);
        assert!(!exits(app));
        press(app, "Cancel");
        assert!(dialogs::<ModalDialog>(app).is_empty());
        assert!(!exits(app));
        assert_eq!(documents(app), ["room.bsn"]);
    };
    app.world_mut().run_operation::<Quit>().unwrap();
    asks(&mut app);
    app.world_mut().run_operation::<CloseDocument>().unwrap();
    asks(&mut app);
    let other_folder = other.0.to_string_lossy().into_owned();
    app.world_mut()
        .run_operation_with::<OpenProject>(OpenProject::args(other_folder))
        .unwrap();
    asks(&mut app);
    assert_eq!(take_next_project(), None);
    app.world_mut()
        .write_message(WindowCloseRequested { window: second });
    app.world_mut()
        .write_message(WindowCloseRequested { window });
    asks(&mut app);
    assert!(app.world().get_entity(second).is_err());
    assert!(app.world().get_entity(window).is_ok());
}

#[test]
fn a_scene_that_would_not_open_again_is_not_saved() {
    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    let world = app.world_mut();
    let mut parent = room;
    for _ in 0..50 {
        let list = children_list(world, parent).unwrap();
        let place = ScenePlace {
            parent,
            list,
            index: 0,
        };
        parent = paste_scene_text(world, "#Deep", place).unwrap();
    }
    save(&mut app);
    let problem = file_problem(&app).unwrap();
    assert_eq!(problem.message, "room.bsn cannot be saved");
    assert!(problem.details.contains("48 levels"));
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);
    assert!(is_unsaved(&app, room));
}

#[test]
fn a_file_that_is_no_longer_text_is_replaced_only_when_the_user_wants_it() {
    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    move_to(&mut app, 2.5);
    let file = folder.0.join("assets/room.bsn");
    let other = [0xff, 0xfe, 0x00];
    fs::write(&file, other).unwrap();
    save(&mut app);
    assert_eq!(fs::read(&file).unwrap(), other);
    press(&mut app, "Reload");
    assert!(file_problem(&app).is_some());
    assert!(current_text(&app, room).contains("2.5"));
    save(&mut app);
    assert_eq!(fs::read(&file).unwrap(), other);
    press(&mut app, "Keep Mine");
    assert!(on_disk(&folder, "assets/room.bsn").contains("2.5"));
    assert!(!is_unsaved(&app, room));
}

#[test]
fn saving_leaves_other_files_in_the_folder() {
    let (mut app, folder) = scene_app();
    folder.write("assets/room.bsn.new", "mine");
    let own = format!("assets/.room.bsn.{}-0.new", std::process::id());
    folder.write(&own, "mine too");
    open(&mut app, "room.bsn");
    move_to(&mut app, 2.5);
    save(&mut app);
    assert!(on_disk(&folder, "assets/room.bsn").contains("2.5"));
    assert_eq!(on_disk(&folder, "assets/room.bsn.new"), "mine");
    assert_eq!(on_disk(&folder, &own), "mine too");
}

#[cfg(unix)]
#[test]
fn a_link_without_its_file_stays_a_link() {
    use std::os::unix::fs::symlink;

    let (mut app, folder) = scene_app();
    let link = folder.0.join("assets/link.bsn");
    folder.write("shared/hall.bsn", "#Hall\nTransform\n");
    symlink("../shared/hall.bsn", &link).unwrap();
    open(&mut app, "link.bsn");
    move_to(&mut app, 2.5);
    fs::remove_file(folder.0.join("shared/hall.bsn")).unwrap();
    save(&mut app);
    assert!(link.is_symlink());
    assert!(on_disk(&folder, "shared/hall.bsn").contains("2.5"));

    move_to(&mut app, 3.5);
    fs::rename(folder.0.join("shared"), folder.0.join("away")).unwrap();
    save(&mut app);
    assert!(link.is_symlink());
    assert!(file_problem(&app).is_some());
    let hall = scene(&mut app).unwrap();
    assert!(is_unsaved(&app, hall));
}

#[test]
fn files_of_the_project_are_opened_and_placed() {
    let folder = project_folder();
    folder.write("assets/models/rock.glb", "");
    let mut app = app_with(&folder, Duration::MAX, ProjectScenes::default(), |app| {
        app.init_asset::<WorldAsset>()
            .add_plugins(ProjectFilesPlugin::new(folder.0.join("assets")));
    });
    let world = app.world_mut();
    world
        .run_operation_with::<PlaceFile>(PlaceFile::args("models/rock.glb"))
        .unwrap();
    update(&mut app);
    assert_eq!(documents(&app), ["Untitled"]);
    let untitled = scene(&mut app).unwrap();
    let rock = app.world().get::<Children>(untitled).unwrap()[0];
    let text = scene_text(app.world(), rock).unwrap().unwrap();
    assert!(text.contains("WorldAssetRoot(\"models/rock.glb#Scene0\")"));

    let world = app.world_mut();
    world
        .run_operation_with::<OpenFile>(OpenFile::args("room.bsn"))
        .unwrap();
    update(&mut app);
    assert_eq!(documents(&app), ["Untitled", "room.bsn"]);
    let world = app.world_mut();
    let itself = world.run_operation_with::<PlaceFile>(PlaceFile::args("room.bsn"));
    assert!(itself.is_err());
}

#[test]
fn a_script_gets_the_scene_or_the_reason() {
    let folder = project_folder();
    let mut app = app_with(&folder, Duration::MAX, ProjectScenes::default(), |app| {
        app.init_asset::<WorldAsset>()
            .add_plugins(ProjectFilesPlugin::new(folder.0.join("assets")));
    });
    app.init_resource::<Unattended>();
    let run = |app: &mut App, id: &str, args: OperationArgs| {
        let ran = app.world_mut().run_operation_for_reply(id, args).unwrap();
        update(app);
        let scene = ran.1.value;
        let scene = scene.and_then(|value| value.downcast_ref::<Entity>().copied());
        (scene, ran.1.problem.unwrap_or_default())
    };
    let (room, _) = run(&mut app, OpenScene::ID, OpenScene::args("room.bsn"));
    assert_eq!(room, active_scene(app.world()));
    let (_, problem) = run(&mut app, OpenScene::ID, OpenScene::args("broken.bsn"));
    assert!(problem.contains("broken.bsn:2"), "{problem}");
    let (_, problem) = run(&mut app, OpenScene::ID, OpenScene::args("../other.bsn"));
    assert!(problem.contains("not a file of the project"), "{problem}");
    let (_, problem) = run(
        &mut app,
        OpenFile::ID,
        OperationArgs::new().with("path", "gone.bsn".to_owned()),
    );
    assert!(problem.contains("cannot be read"), "{problem}");

    let problems = &app.world().resource::<SceneFileProblems>().files;
    assert!(problems.is_empty(), "{problems:?}");

    let (new, _) = run(&mut app, NewScene::ID, OperationArgs::new());
    assert_eq!(new, active_scene(app.world()));
    let (_, problem) = run(&mut app, SaveDocument::ID, OperationArgs::new());
    assert!(problem.contains(SaveSceneAs::ID), "{problem}");
    let save_as = |path: &str| OperationArgs::new().with("path", path.to_owned());
    let (_, problem) = run(&mut app, SaveSceneAs::ID, save_as("room.bsn"));
    assert!(problem.contains("another tab"), "{problem}");
    let (_, problem) = run(&mut app, SaveSceneAs::ID, save_as("parts/lamp.bsn"));
    assert!(problem.contains("there already"), "{problem}");
    let (_, problem) = run(&mut app, SaveSceneAs::ID, save_as("/tmp/new.bsn"));
    assert!(problem.contains("not a file of the project"), "{problem}");
    let (_, problem) = run(&mut app, SaveSceneAs::ID, save_as("new/hall.bsn"));
    assert_eq!(problem, "");
    assert!(folder.0.join("assets/new/hall.bsn").is_file());
}

/// Opens a scene with two lamps of which the first is brighter than its file.
fn lamps_app() -> (App, TestFolder, Entity, Entity) {
    let folder = project_folder();
    let lamp = "// A lamp.\n#Lamp\nVisibility::Inherited\nTransform\n";
    folder.write("assets/parts/lamp.bsn", lamp).write(
        "assets/hall.bsn",
        "#Hall\nChildren [\n    :\"parts/lamp.bsn\"\n    #A\n    Visibility::Hidden\n    --\n    \
         :\"parts/lamp.bsn\"\n    #B\n]\n",
    );
    let mut app = app_with(&folder, Duration::MAX, ProjectScenes::default(), |app| {
        app.register_type::<Visibility>();
    });
    open(&mut app, "hall.bsn");
    let hall = scene(&mut app).unwrap();
    for _ in 0..50 {
        update(&mut app);
        std::thread::sleep(Duration::from_millis(2));
    }
    let lamp = app.world().get::<Children>(hall).unwrap()[0];
    (app, folder, hall, lamp)
}

fn run_on(app: &mut App, id: &str, entity: Entity) -> String {
    let args = OperationArgs::new().with("entity", entity);
    let ran = app.world_mut().run_operation_for_reply(id, args).unwrap();
    update(app);
    ran.1.problem.unwrap_or_default()
}

#[test]
fn a_change_is_applied_to_a_file_that_is_not_open() {
    let (mut app, folder, hall, lamp) = lamps_app();
    assert_eq!(run_on(&mut app, ApplyToFile::ID, lamp), "");
    assert_eq!(
        on_disk(&folder, "assets/parts/lamp.bsn"),
        "// A lamp.\n#Lamp\nVisibility::Hidden\nTransform\n"
    );
    assert!(!current_text(&app, hall).contains("Hidden"));
    assert_eq!(documents(&app), ["hall.bsn"]);

    app.world_mut().run_operation::<UndoSceneEdit>().unwrap();
    assert!(current_text(&app, hall).contains("Hidden"));
    assert_eq!(
        on_disk(&folder, "assets/parts/lamp.bsn"),
        "// A lamp.\n#Lamp\nVisibility::Inherited\nTransform\n"
    );
}

#[test]
fn a_change_is_applied_to_an_open_scene_unless_it_has_unsaved_changes() {
    let (mut app, folder, hall, lamp) = lamps_app();
    assert_eq!(run_on(&mut app, OpenPlacedScene::ID, lamp), "");
    assert_eq!(documents(&app), ["hall.bsn", "lamp.bsn"]);
    let opened = scene(&mut app).unwrap();
    edit_scene(app.world_mut(), opened, SceneEdit::new("Rename"), |world| {
        rename_scene_entity(world, opened, "Lantern").unwrap();
        Ok::<_, RefusedEdit>(())
    })
    .unwrap();
    activate_document(app.world_mut(), hall);
    update(&mut app);
    let problem = run_on(&mut app, ApplyToFile::ID, lamp);
    assert!(problem.contains("unsaved changes"), "{problem}");
    assert!(current_text(&app, hall).contains("Hidden"));

    undo_scene_edit(app.world_mut(), opened).unwrap();
    assert_eq!(run_on(&mut app, ApplyToFile::ID, lamp), "");
    assert!(on_disk(&folder, "assets/parts/lamp.bsn").contains("Visibility::Hidden"));
    assert!(current_text(&app, opened).contains("Visibility::Hidden"));
    assert!(!is_unsaved(&app, opened));
    app.world_mut().run_operation::<UndoSceneEdit>().unwrap();
    assert!(current_text(&app, hall).contains("Hidden"));
    assert!(current_text(&app, opened).contains("Visibility::Inherited"));
    assert!(!is_unsaved(&app, opened));
    assert!(on_disk(&folder, "assets/parts/lamp.bsn").contains("Visibility::Inherited"));
}

#[test]
fn a_part_of_a_scene_is_saved_to_a_new_file_only() {
    let (mut app, folder, hall, lamp) = lamps_app();
    let save = |app: &mut App, path: &str| {
        let args = OperationArgs::new()
            .with("entity", lamp)
            .with("path", path.to_owned());
        let world = app.world_mut();
        let ran = world.run_operation_for_reply(SaveAsScene::ID, args);
        update(app);
        ran.unwrap().1.problem.unwrap_or_default()
    };
    let before = current_text(&app, hall);
    for (path, reason) in [
        ("room.bsn", "already"),
        ("parts/lamp.bsn", "already"),
        ("../outside.bsn", "not a file of the project"),
    ] {
        let problem = save(&mut app, path);
        assert!(problem.contains(reason), "{problem}");
        assert_eq!(current_text(&app, hall), before);
    }
    fs::remove_file(folder.0.join("assets/hall.bsn")).unwrap();
    assert!(save(&mut app, "hall.bsn").contains("open in another tab"));
    assert_eq!(save(&mut app, "new/dark.bsn"), "");
    assert_eq!(
        on_disk(&folder, "assets/new/dark.bsn"),
        ":\"parts/lamp.bsn\"\n#A\nVisibility::Hidden\n"
    );
    assert!(current_text(&app, hall).contains(":\"new/dark.bsn\"\n    #A\n    --"));
}

#[cfg(unix)]
#[test]
fn a_script_cannot_write_through_a_link_out_of_the_project() {
    use std::os::unix::fs::symlink;
    let (mut app, folder) = scene_app();
    let outside = TestFolder::new();
    outside.write("old.bsn", "#Old\n");
    symlink(&outside.0, folder.0.join("assets/outside")).unwrap();
    symlink(
        outside.0.join("missing.bsn"),
        folder.0.join("assets/missing.bsn"),
    )
    .unwrap();
    app.init_resource::<Unattended>();
    app.world_mut().run_operation::<NewScene>().unwrap();
    for path in [
        "outside/new.bsn",
        "outside/deep/new.bsn",
        "outside/old.bsn",
        "missing.bsn",
    ] {
        let args = OperationArgs::new()
            .with("path", path.to_owned())
            .with("replace", true);
        let ran = app
            .world_mut()
            .run_operation_for_reply(SaveSceneAs::ID, args);
        let problem = ran.unwrap().1.problem.unwrap();
        assert!(problem.contains("out of the project"), "{problem}");
    }
    assert_eq!(
        fs::read_to_string(outside.0.join("old.bsn")).unwrap(),
        "#Old\n"
    );
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 1);
}

fn copying_app(folder: &TestFolder) -> App {
    let settings = RecoverySettings {
        enabled: true,
        interval: 0,
    };
    app_with(folder, Duration::MAX, ProjectScenes::default(), |app| {
        app.insert_resource(settings);
    })
}

fn copies(folder: &TestFolder) -> Vec<String> {
    let below = |folders: Vec<PathBuf>| {
        let files = folders
            .into_iter()
            .filter_map(|path| fs::read_dir(path).ok());
        let files = files.flatten().flatten().map(|file| file.path());
        files.collect::<Vec<_>>()
    };
    let projects = below(vec![folder.0.join("target/bevy-editor/recovery")]);
    let files = below(below(projects)).into_iter();
    files
        .filter(|file| file.extension().is_some_and(|end| end == "copy"))
        .map(|file| fs::read_to_string(file).unwrap())
        .collect()
}

#[test]
fn unsaved_changes_of_a_scene_survive_a_crash() {
    let folder = project_folder();
    let mut app = copying_app(&folder);
    open(&mut app, "room.bsn");
    assert_eq!(copies(&folder).len(), 0);
    move_to(&mut app, 2.5);
    update(&mut app);
    let changed = ROOM.replace("1.0", "2.5");
    let copy = copies(&folder).concat();
    let (header, text) = copy.split_once('\n').unwrap();
    assert!(header.contains("room.bsn"));
    assert_eq!(text, changed);
    drop(app);
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);

    let mut app = copying_app(&folder);
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    assert_eq!(current_text(&app, room), ROOM);
    press(&mut app, "Restore");
    assert_eq!(current_text(&app, room), changed);
    assert!(is_unsaved(&app, room));
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);

    undo(&mut app);
    assert_eq!(current_text(&app, room), ROOM);
    assert!(!is_unsaved(&app, room));
    update(&mut app);
    assert_eq!(copies(&folder), [copy]);
    drop(app);

    let mut app = copying_app(&folder);
    open(&mut app, "room.bsn");
    press(&mut app, "Restore");
    let room = scene(&mut app).unwrap();
    assert_eq!(current_text(&app, room), changed);
}

#[test]
fn a_move_right_before_a_discarding_quit_leaves_no_copy() {
    let folder = project_folder();
    let mut app = copying_app(&folder);
    app.register_operation::<Quit>();
    open(&mut app, "room.bsn");
    write_position(&mut app, 2.5);
    let discard = OperationArgs::new().with("discard", true);
    app.world_mut().run_operation_with::<Quit>(discard).unwrap();
    app.update();
    assert_eq!(copies(&folder).len(), 0);
}

#[test]
fn saving_a_restored_scene_removes_its_copy() {
    let folder = project_folder();
    let mut app = copying_app(&folder);
    open(&mut app, "room.bsn");
    move_to(&mut app, 2.5);
    drop(app);

    let mut app = copying_app(&folder);
    open(&mut app, "room.bsn");
    press(&mut app, "Restore");
    save(&mut app);
    let changed = ROOM.replace("1.0", "2.5");
    assert_eq!(on_disk(&folder, "assets/room.bsn"), changed);
    assert_eq!(copies(&folder).len(), 0);
    assert_eq!(recovery_copies(app.world_mut()), []);
}

#[test]
fn a_scene_without_a_file_is_restored_at_the_start() {
    let folder = project_folder();
    let mut app = copying_app(&folder);
    app.world_mut().run_operation::<NewScene>().unwrap();
    move_to(&mut app, 4.0);
    let lost = scene(&mut app).unwrap();
    let text = current_text(&app, lost);
    drop(app);

    let mut app = copying_app(&folder);
    press(&mut app, "Restore");
    assert_eq!(documents(&app), ["Untitled"]);
    let restored = scene(&mut app).unwrap();
    assert_eq!(current_text(&app, restored), text);
    assert!(is_unsaved(&app, restored));
}

#[test]
fn a_scene_whose_file_is_gone_is_restored_as_a_new_one() {
    let folder = project_folder();
    let mut app = copying_app(&folder);
    open(&mut app, "room.bsn");
    move_to(&mut app, 4.0);
    drop(app);
    fs::remove_file(folder.0.join("assets/room.bsn")).unwrap();

    let mut app = copying_app(&folder);
    press(&mut app, "Restore");
    let room = scene(&mut app).unwrap();
    assert_eq!(current_text(&app, room), ROOM.replace("1.0", "4.0"));
    assert!(app.world().get::<SceneFile>(room).is_none());
    assert!(!folder.0.join("assets/room.bsn").exists());
}

#[test]
fn a_restored_scene_whose_file_is_gone_is_saved_where_it_was() {
    let folder = project_folder();
    let hall = folder.0.join("assets/halls/hall.bsn");
    folder.write("assets/halls/hall.bsn", ROOM);
    let mut app = copying_app(&folder);
    open(&mut app, "halls/hall.bsn");
    move_to(&mut app, 4.0);
    drop(app);
    fs::remove_dir_all(hall.parent().unwrap()).unwrap();

    let mut app = copying_app(&folder);
    press(&mut app, "Restore");
    app.world_mut().run_operation::<SaveDocument>().unwrap();
    update(&mut app);
    let world = app.world_mut();
    let mut inputs = world.query::<&SavePathInput>();
    let path = inputs.single(world).unwrap().0.clone();
    assert_eq!(path, "halls/hall.bsn");
    enter_path(&mut app, &path);
    assert_eq!(documents(&app), ["hall.bsn"]);
    assert_eq!(
        fs::read_to_string(hall).unwrap(),
        ROOM.replace("1.0", "4.0")
    );
}

const STONE: &str = "// From the quarry.
StandardMaterial { perceptual_roughness: 0.9 }
";

fn add_materials(app: &mut App) {
    app.init_asset::<StandardMaterial>()
        .register_asset_reflect::<StandardMaterial>()
        .register_type::<MeshMaterial3d<StandardMaterial>>();
}

fn material_app(folder: &TestFolder, interval: Duration, interval_of_copies: Option<u32>) -> App {
    folder.write("assets/stone.bmat", STONE);
    app_with(folder, interval, ProjectScenes::default(), |app| {
        add_materials(app);
        if let Some(interval) = interval_of_copies {
            app.insert_resource(RecoverySettings {
                enabled: true,
                interval,
            });
        }
    })
}

fn open_stone(app: &mut App) -> Entity {
    let files = *app.world().resource::<MaterialFiles>();
    let stone = (files.open)(app.world_mut(), "stone.bmat").unwrap();
    update(app);
    stone
}

fn set_roughness(app: &mut App, material: Entity, value: f32) {
    app.world_mut().trigger(FieldEdit {
        entity: material,
        source: InspectorSource::Local,
        component: MeshMaterial3d::<StandardMaterial>::type_path().into(),
        path: "0.0.perceptual_roughness".into(),
        value: FieldValue::Number(NumericValue::F32(value)),
        others: Vec::new(),
        is_at_start: false,
        is_final: true,
    });
    update(app);
}

#[test]
fn a_material_is_opened_without_a_tab_and_saved_with_the_scene() {
    let folder = project_folder();
    let mut app = material_app(&folder, Duration::MAX, None);
    open(&mut app, "room.bsn");
    let stone = open_stone(&mut app);
    assert_eq!(open_stone(&mut app), stone);
    assert_eq!(documents(&app), ["room.bsn", "stone.bmat"]);
    assert_ne!(scene(&mut app), Some(stone));
    set_roughness(&mut app, stone, 0.5);
    move_to(&mut app, 2.0);
    assert!(is_unsaved(&app, stone));
    assert_eq!(on_disk(&folder, "assets/stone.bmat"), STONE);
    save(&mut app);
    assert!(!is_unsaved(&app, stone));
    assert_eq!(
        on_disk(&folder, "assets/stone.bmat"),
        STONE.replace("0.9", "0.5")
    );
    assert_eq!(
        on_disk(&folder, "assets/room.bsn"),
        ROOM.replace("1.0", "2.0")
    );
}

#[test]
fn a_material_changed_on_disk_is_read_again() {
    let folder = project_folder();
    let mut app = material_app(&folder, Duration::ZERO, None);
    let stone = open_stone(&mut app);
    let changed = STONE.replace("0.9", "0.25");
    folder.write("assets/stone.bmat", &changed);
    update(&mut app);
    assert_eq!(current_text(&app, stone), changed);
    assert!(!is_unsaved(&app, stone));
    let history = app.world().get::<SceneHistory>(stone).unwrap();
    assert_eq!(history.undo_label(), None);
}

#[test]
fn unsaved_changes_of_a_material_survive_a_crash() {
    let folder = project_folder();
    let mut app = material_app(&folder, Duration::MAX, Some(0));
    let stone = open_stone(&mut app);
    set_roughness(&mut app, stone, 0.5);
    update(&mut app);
    drop(app);
    assert_eq!(on_disk(&folder, "assets/stone.bmat"), STONE);

    let mut app = material_app(&folder, Duration::MAX, Some(0));
    let stone = open_stone(&mut app);
    press(&mut app, "Restore");
    assert_eq!(current_text(&app, stone), STONE.replace("0.9", "0.5"));
    assert!(is_unsaved(&app, stone));
}

#[test]
fn a_new_material_gets_a_free_name() {
    let folder = project_folder();
    let mut app = material_app(&folder, Duration::MAX, None);
    let files = *app.world().resource::<MaterialFiles>();
    let create =
        |app: &mut App, path: &str, text: &str| (files.create)(app.world_mut(), path, text);
    let made = create(&mut app, "stone", "StandardMaterial\n").unwrap();
    assert_eq!(made, "stone_2.bmat");
    let made = create(&mut app, "new/moss.bmat", "StandardMaterial\n").unwrap();
    assert_eq!(made, "new/moss.bmat");
    assert_eq!(
        on_disk(&folder, "assets/new/moss.bmat"),
        "StandardMaterial\n"
    );
    assert!(create(&mut app, "bad", "StandardMaterial {").is_err());
    assert!(create(&mut app, "../outside", "StandardMaterial\n").is_err());
    assert!(!folder.0.join("outside.bmat").exists());
}
