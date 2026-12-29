use bevy::{
    editor::scene_document::{
        edit_component, edit_scene, preview_of, undo_scene_edit, PreviewOf, SceneEdit,
        SceneHistory, SceneNode,
    },
    inspector::overlay::{InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement},
    operations::OperationsPlugin,
    scene::UnresolvedEntries,
    ui_widgets::DockEdge,
};
use core::any::TypeId;

use super::*;
use crate::{project_assets, tests::TestFolder};

const ROOM: &str = "// A room.
#Room
game::Door { open: true }
Transform { translation: Vec3 { x: 1.0 } }
Children [
    :\"parts/lamp.bsn\"
    #Lamp
]
";

fn scene_app() -> (App, TestFolder) {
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
    let project = Project::open(&folder.0).unwrap();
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
        .insert_resource(project);
    app.world_mut().spawn((Node::default(), InspectorOverlay));
    app.finish();
    app.cleanup();
    update(&mut app);
    (app, folder)
}

fn update(app: &mut App) {
    for _ in 0..20 {
        app.update();
        std::thread::sleep(core::time::Duration::from_millis(1));
    }
}

fn open(app: &mut App, path: &str) {
    app.world_mut()
        .run_operation_with::<OpenScene>(OpenScene::args(path))
        .unwrap();
    update(app);
}

fn save(app: &mut App) {
    app.world_mut().run_operation::<SaveScene>().unwrap();
    update(app);
}

fn scene(app: &mut App) -> Option<Entity> {
    let world = app.world_mut();
    let mut scenes = world.query_filtered::<Entity, With<SceneDocument>>();
    scenes.iter(world).next()
}

fn move_to(app: &mut App, x: f32) {
    let scene = scene(app).unwrap();
    let transform = TypeId::of::<Transform>();
    edit_component(app.world_mut(), scene, transform, |value| {
        value.downcast_mut::<Transform>().unwrap().translation.x = x;
    })
    .unwrap();
    update(app);
}

fn on_disk(folder: &TestFolder, file: &str) -> String {
    fs::read_to_string(folder.0.join(file)).unwrap()
}

fn file_problem(app: &App) -> Option<&Problem> {
    app.world().resource::<SceneFileProblems>().file.as_ref()
}

#[test]
fn a_scene_is_opened_edited_and_saved() {
    let (mut app, folder) = scene_app();
    assert!(app.world_mut().run_operation::<SaveScene>().is_err());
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
fn only_a_successful_save_makes_the_scene_saved() {
    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    let room = scene(&mut app).unwrap();
    let is_unsaved = |app: &App| {
        let history = app.world().get::<SceneHistory>(room).unwrap();
        history.is_unsaved()
    };
    assert!(!is_unsaved(&app));
    edit_scene(
        app.world_mut(),
        room,
        SceneEdit::new("Move Room"),
        |world| {
            edit_component(world, room, TypeId::of::<Transform>(), |value| {
                value.downcast_mut::<Transform>().unwrap().translation.x = 2.5;
            })
        },
    )
    .unwrap();
    folder.write("assets/room.bsn", "#Other");
    save(&mut app);
    assert!(is_unsaved(&app));
    save(&mut app);
    assert!(!is_unsaved(&app));
    undo_scene_edit(app.world_mut(), room).unwrap();
    assert!(is_unsaved(&app));
    save(&mut app);
    assert!(!is_unsaved(&app));
    assert_eq!(on_disk(&folder, "assets/room.bsn"), ROOM);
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
fn another_scene_replaces_the_open_one() {
    let (mut app, _folder) = scene_app();
    open(&mut app, "room.bsn");
    open(&mut app, "parts/lamp.bsn");
    let world = app.world_mut();
    assert_eq!(world.query::<&SceneNode>().iter(world).count(), 1);
    assert_eq!(world.query::<&PreviewOf>().iter(world).count(), 1);
    let root = scene(&mut app).unwrap();
    let title = app.world().get::<SceneTitle>(root).unwrap();
    assert_eq!(title.0, "parts/lamp.bsn");
}

#[test]
fn a_file_that_was_changed_by_another_program_is_not_replaced_at_once() {
    let (mut app, folder) = scene_app();
    open(&mut app, "room.bsn");
    move_to(&mut app, 2.5);
    folder.write("assets/room.bsn", "#Changed\n");
    save(&mut app);
    assert!(file_problem(&app).is_some());
    assert_eq!(on_disk(&folder, "assets/room.bsn"), "#Changed\n");
    save(&mut app);
    assert_eq!(file_problem(&app), None);
    assert!(on_disk(&folder, "assets/room.bsn").contains("2.5"));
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
