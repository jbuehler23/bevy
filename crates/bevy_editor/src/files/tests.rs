use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::{
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use std::{env, fs, path::PathBuf, process, thread};

use bevy_app::{App, PreUpdate};
use bevy_asset::{AssetApp, AssetPlugin};
use bevy_ecs::prelude::*;
use bevy_feathers::display::SvgIcon;
use bevy_input::{
    keyboard::{Key, KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::FocusedInput;
use bevy_inspector::{
    entity_tree::{InspectorEntityRow, TreeReveal},
    icons, InspectorSources,
};
use bevy_math::{Affine3A, Quat, Vec2, Vec3};
use bevy_operations::{args::OperationArgs, run::OperationsWorldExt};
use bevy_picking::{
    backend::{HitData, PointerHits},
    pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput},
    PickingSystems,
};
use bevy_reflect::prelude::*;
use bevy_scene_document::{
    free_scene_name, open_scene, preview_of, scene_text, spawn_scene_text, SceneHistory, SceneNode,
};
use bevy_text::{EditableText, TextEdit};
use bevy_transform::components::{GlobalTransform, Transform};
use bevy_ui::{prelude::AccessibleLabel, widget::ImageNode, ComputedNode, Node};
use bevy_ui_widgets::{VirtualList, VirtualListItem, VirtualListPlugin};
use bevy_window::{PrimaryWindow, WindowRef};
use bevy_world_serialization::{WorldAsset, WorldAssetRoot};

use super::{
    drag::FileDrag,
    listing::name_of,
    panel::{
        FileList, FileTile, FilesNote, FilesPanel, FilesSearch, FilledTile, FolderRow, ScopeSwitch,
        ShownFiles, ShownFolder, TypeMenuButton,
    },
    *,
};
use crate::{
    activate_document,
    scene::active_scene,
    tests::single,
    viewport::tests::{
        app_of, cube, point, select, selected, selection::screen, viewport_camera, CENTER,
    },
    EditorDocument, EditorScenePlugin, EditorSnapping, EditorViewportCamera, RedoSceneEdit,
    UndoSceneEdit,
};

mod fields;

/// A folder that is removed when the test ends.
pub(crate) struct TestFolder(pub(crate) PathBuf);

impl TestFolder {
    pub(crate) fn new(files: &[&str]) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("bevy_editor_files_{}_{count}", process::id());
        let folder = env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        let folder = Self(folder);
        for file in files {
            folder.write(file, "");
        }
        folder
    }

    pub(crate) fn write(&self, file: &str, text: &str) {
        let file = self.0.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
}

impl Drop for TestFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
struct Lamp {
    power: f32,
}

/// What the mouse is over.
#[derive(Resource, Default)]
struct Over(Vec<Entity>);

fn hit_what_is_over(over: Res<Over>, mut hits: MessageWriter<PointerHits>) {
    let picks = over.0.iter().map(|entity| {
        let hit = HitData::new(Entity::PLACEHOLDER, 0.0, None, None);
        (*entity, hit)
    });
    hits.write(PointerHits::new(PointerId::Mouse, picks.collect(), 1.0));
}

fn size_lists(mut lists: Query<&mut ComputedNode, With<VirtualList>>) {
    for mut node in &mut lists {
        node.bypass_change_detection().size = Vec2::new(400.0, 240.0);
    }
}

const SCENE: &str = "#Room\nTransform\nVisibility::Inherited\n";

pub(in crate::files) fn files_app(folder: &TestFolder, setup: impl FnOnce(&mut App)) -> App {
    app_with(ProjectFilesPlugin::new(&folder.0), setup)
}

fn app_with(files: ProjectFilesPlugin, setup: impl FnOnce(&mut App)) -> App {
    let assets = AssetPlugin {
        file_path: files.folder.to_str().unwrap().into(),
        ..Default::default()
    };
    let mut app = app_of(assets, |app| {
        app.add_plugins((EditorScenePlugin, VirtualListPlugin, files))
            .init_asset::<WorldAsset>()
            .register_type::<Name>()
            .register_type::<Children>()
            .register_type::<Transform>()
            .register_type::<Lamp>()
            .register_type::<WorldAssetRoot>()
            .init_resource::<Over>()
            .add_systems(
                PreUpdate,
                (hit_what_is_over.in_set(PickingSystems::Backend), size_lists),
            );
        app.world_mut().resource_mut::<FolderReader>().pause = Duration::ZERO;
        app.world_mut().spawn(PointerId::Mouse);
        setup(app);
    });
    wait_until(&mut app, |app| {
        app.world().resource::<FolderReader>().next.is_some()
    });
    app
}

pub(in crate::files) fn open(app: &mut App, text: &str, location: &str) -> Entity {
    let world = app.world_mut();
    let scene = open_scene(world, text).unwrap();
    let document = EditorDocument::new("room").with_location(location);
    world.entity_mut(scene).insert(document);
    activate_document(world, scene);
    for _ in 0..3 {
        app.update();
    }
    scene
}

pub(in crate::files) fn wait_until(app: &mut App, is_done: impl Fn(&mut App) -> bool) {
    for _ in 0..2000 {
        app.update();
        if is_done(app) {
            app.update();
            return;
        }
        thread::sleep(Duration::from_millis(1));
    }
    panic!("it did not happen");
}

pub(in crate::files) fn change_files(app: &mut App, change: impl FnOnce(&mut ProjectFiles)) {
    change(&mut app.world_mut().resource_mut::<ProjectFiles>());
    app.update();
    app.update();
}

fn search(app: &mut App, text: &str) {
    let search = single::<With<FilesSearch>>(app);
    let mut input = app.world_mut().get_mut::<EditableText>(search).unwrap();
    input.queue_edit(TextEdit::Insert(text.into()));
    app.update();
    app.update();
}

fn shown_files(app: &App) -> Vec<String> {
    let shown = app.world().resource::<ShownFiles>();
    shown.files.iter().map(|file| file.path.clone()).collect()
}

fn tiles(app: &mut App) -> Vec<(String, Entity)> {
    let world = app.world_mut();
    let mut tiles = world.query::<(&FileTile, Entity)>();
    let tiles = tiles.iter(world);
    tiles
        .map(|(tile, entity)| (tile.0.clone(), entity))
        .collect()
}

pub(in crate::files) fn tile(app: &mut App, path: &str) -> Entity {
    let found = tiles(app).into_iter().find(|(tile, _)| tile == path);
    found.unwrap_or_else(|| panic!("no tile for {path}")).1
}

fn mouse(app: &mut App, over: Entity, action: PointerAction) {
    let window = single::<With<PrimaryWindow>>(app);
    let target = WindowRef::Primary.normalize(Some(window)).unwrap();
    let world = app.world_mut();
    world.resource_mut::<Over>().0 = Vec::from([over]);
    world.write_message(PointerInput::new(
        PointerId::Mouse,
        Location {
            target: bevy_camera::NormalizedRenderTarget::Window(target),
            position: Vec2::ZERO,
        },
        action,
        Duration::ZERO,
    ));
    app.update();
}

const MOVE: PointerAction = PointerAction::Move {
    delta: Vec2::new(5.0, 0.0),
};
const PRESS: PointerAction = PointerAction::Press(PointerButton::Primary);
const RELEASE: PointerAction = PointerAction::Release(PointerButton::Primary);

fn viewport(app: &mut App) -> Entity {
    let camera = viewport_camera(app);
    let camera = app.world().get::<EditorViewportCamera>(camera).unwrap();
    camera.viewport
}

fn start_drag(app: &mut App, path: &str) {
    let tile = tile(app, path);
    mouse(app, tile, MOVE);
    mouse(app, tile, PRESS);
    mouse(app, tile, MOVE);
    assert!(app.world().contains_resource::<FileDrag>());
}

fn drag_over_viewport(app: &mut App, position: Vec2) {
    let viewport = viewport(app);
    point(app, position, MOVE);
    for _ in 0..3 {
        mouse(app, viewport, MOVE);
    }
}

/// The preview of the file that is shown while it is dragged.
fn shown_model(app: &mut App) -> Option<Entity> {
    let world = app.world_mut();
    let mut scenes = world.query_filtered::<Entity, (
        With<bevy_scene_document::PreviewScene>,
        Without<EditorDocument>,
    )>();
    let scene = scenes.iter(world).next()?;
    preview_of(app.world(), scene)
}

fn place_of(app: &App, preview: Entity) -> GlobalTransform {
    *app.world().get::<GlobalTransform>(preview).unwrap()
}

fn text(app: &App, scene: Entity) -> String {
    scene_text(app.world(), scene).unwrap().unwrap()
}

fn steps(app: &App, scene: Entity) -> Vec<String> {
    let history = app.world().get::<SceneHistory>(scene).unwrap();
    history.steps().0.map(ToString::to_string).collect()
}

fn is_near(a: &GlobalTransform, b: &GlobalTransform) -> bool {
    a.affine().abs_diff_eq(b.affine(), 1e-4)
}

fn press_key(app: &mut App, list: Entity, key: KeyCode) {
    let window = single::<With<PrimaryWindow>>(app);
    let input = KeyboardInput {
        key_code: key,
        logical_key: Key::Unidentified(bevy_input::keyboard::NativeKey::Unidentified),
        state: ButtonState::Pressed,
        text: None,
        repeat: false,
        window,
        timestamp: Default::default(),
    };
    let world = app.world_mut();
    world.write_message(input.clone());
    world.trigger(FocusedInput::new(list, input, window));
    app.update();
    app.update();
}

#[test]
fn a_dragged_model_is_shown_and_lands_under_the_pointer() {
    let folder = TestFolder::new(&["models/old rock.glb"]);
    let mut app = files_app(&folder, |_| {});
    let scene = open(&mut app, SCENE, "");
    change_files(&mut app, |files| files.open_folder("models"));
    let before = text(&app, scene);

    start_drag(&mut app, "models/old rock.glb");
    drag_over_viewport(&mut app, CENTER);
    let shown = shown_model(&mut app).unwrap();
    let place = place_of(&app, shown);
    assert!(
        place.translation().abs_diff_eq(Vec3::ZERO, 0.01),
        "{place:?}"
    );
    assert!(app.world().get::<WorldAssetRoot>(shown).is_some());
    drag_over_viewport(&mut app, CENTER + Vec2::new(60.0, 40.0));
    let place = place_of(&app, shown);
    assert!(place.translation().x > 0.1 && place.translation().y == 0.0);
    assert_eq!(text(&app, scene), before);
    assert_eq!(steps(&app, scene), [""; 0]);

    let viewport = viewport(&mut app);
    mouse(&mut app, viewport, RELEASE);
    app.update();
    assert_eq!(shown_model(&mut app), None);
    assert!(!app.world().contains_resource::<FileDrag>());
    assert_eq!(steps(&app, scene), ["Place old rock.glb"]);
    let rock = app.world().get::<Children>(scene).unwrap()[0];
    assert_eq!(selected(&app), Some(rock));
    let landed = place_of(&app, preview_of(app.world(), rock).unwrap());
    assert!(is_near(&landed, &place));
    let after = text(&app, scene);
    let entity = scene_text(app.world(), rock).unwrap().unwrap();
    assert!(entity.starts_with("#old_rock\nTransform {"), "{entity}");
    assert!(entity.contains("WorldAssetRoot(\"models/old rock.glb#Scene0\")"));

    let world = app.world_mut();
    let loaded = spawn_scene_text(world, &after).unwrap();
    assert_eq!(scene_text(world, loaded).unwrap().unwrap(), after);
    world.run_operation::<UndoSceneEdit>().unwrap();
    app.update();
    assert_eq!(text(&app, scene), before);
    app.world_mut().run_operation::<RedoSceneEdit>().unwrap();
    app.update();
    assert_eq!(text(&app, scene), after);
}

#[test]
fn a_dragged_model_snaps_on_the_ground_and_keeps_its_height() {
    let folder = TestFolder::new(&["rock.glb"]);
    let mut app = files_app(&folder, |_| {});
    let scene = open(&mut app, SCENE, "");
    let ground = cube(&mut app, Vec3::ZERO);
    let flat = Transform::from_xyz(0.0, 0.3, 0.0).with_scale(Vec3::new(20.0, 0.1, 20.0));
    app.world_mut().entity_mut(ground).insert(flat);
    app.world_mut().resource_mut::<EditorSnapping>().enabled = true;
    app.update();
    start_drag(&mut app, "rock.glb");
    for position in [
        CENTER,
        CENTER + Vec2::new(70.0, 30.0),
        CENTER - Vec2::new(90.0, 20.0),
    ] {
        drag_over_viewport(&mut app, position);
        let shown = shown_model(&mut app).unwrap();
        let place = place_of(&app, shown).translation();
        assert!((place.y - 0.35).abs() < 0.01, "{place}");
        assert_eq!(place.x, (place.x * 2.0).round() / 2.0);
        assert_eq!(place.z, (place.z * 2.0).round() / 2.0);
    }
    let viewport = viewport(&mut app);
    let shown = shown_model(&mut app).unwrap();
    let place = place_of(&app, shown);
    mouse(&mut app, viewport, RELEASE);
    app.update();
    let rock = app.world().get::<Children>(scene).unwrap()[0];
    assert!(is_near(
        &place_of(&app, preview_of(app.world(), rock).unwrap()),
        &place
    ));
}

#[test]
fn a_model_lands_on_what_is_drawn_under_the_pointer() {
    let folder = TestFolder::new(&["rock.glb"]);
    let mut app = files_app(&folder, |_| {});
    open(&mut app, SCENE, "");
    cube(&mut app, Vec3::ZERO);
    start_drag(&mut app, "rock.glb");
    drag_over_viewport(&mut app, CENTER);
    let shown = shown_model(&mut app).unwrap();
    let place = place_of(&app, shown).translation();
    assert!((place.abs().max_element() - 0.5).abs() < 0.01, "{place}");
}

#[test]
fn a_model_lands_where_it_was_shown_below_a_turned_and_scaled_parent() {
    let folder = TestFolder::new(&["rock.glb", "lamp.lamp"]);
    let mut app = files_app(&folder, |app| {
        app.register_file_type(
            "lamp",
            FileType::new("Lamp", ["lamp"]).placed_as(|_| {
                "Lamp { power: 2.0 }\nTransform { scale: Vec3 { x: 3.0, y: 3.0, z: 3.0 } }".into()
            }),
        );
    });
    let scene = open(&mut app, SCENE, "");
    let preview = preview_of(app.world(), scene).unwrap();
    let turned = Transform::from_xyz(1.0, 2.0, 3.0)
        .with_rotation(Quat::from_rotation_y(0.7) * Quat::from_rotation_x(0.3))
        .with_scale(Vec3::splat(2.0));
    app.world_mut().entity_mut(preview).insert(turned);
    app.update();
    app.update();

    for (index, (file, scale)) in [("rock.glb", 1.0), ("lamp.lamp", 3.0)].iter().enumerate() {
        start_drag(&mut app, file);
        drag_over_viewport(&mut app, CENTER);
        let shown = shown_model(&mut app).unwrap();
        let place = place_of(&app, shown);
        let expected = GlobalTransform::from_scale(Vec3::splat(*scale));
        assert!(
            place.affine().abs_diff_eq(expected.affine(), 0.01),
            "{file}: {place:?}"
        );
        let viewport = viewport(&mut app);
        mouse(&mut app, viewport, RELEASE);
        app.update();
        let entity = app.world().get::<Children>(scene).unwrap()[index];
        let landed = place_of(&app, preview_of(app.world(), entity).unwrap());
        assert!(is_near(&landed, &place), "{file}: {landed:?} {place:?}");
    }
}

const TREE: &str = "#Tree\nTransform {\n    translation: Vec3 { x: 5.0, y: 1.0 },\n    \
    rotation: Quat { x: 0.0, y: 0.6, z: 0.0, w: 0.8 },\n    \
    scale: Vec3 { x: 3.0, y: 3.0, z: 3.0 },\n}\nLamp { power: 4.0 }\n";

fn tree_at(point: Vec3) -> GlobalTransform {
    Transform::from_translation(point)
        .with_rotation(Quat::from_xyzw(0.0, 0.6, 0.0, 0.8))
        .with_scale(Vec3::splat(3.0))
        .into()
}

fn is_tree_loaded(app: &App, preview: Option<Entity>) -> bool {
    preview.is_some_and(|preview| app.world().get::<Lamp>(preview) == Some(&Lamp { power: 4.0 }))
}

#[test]
fn a_dragged_scene_lands_where_it_was_shown_as_it_is_in_its_file() {
    let folder = TestFolder::new(&[]);
    folder.write("tree.bsn", TREE);
    let mut app = files_app(&folder, |_| {});
    let scene = open(&mut app, SCENE, "");
    start_drag(&mut app, "tree.bsn");
    drag_over_viewport(&mut app, CENTER + Vec2::new(60.0, 40.0));
    wait_until(&mut app, |app| {
        let shown = shown_model(app);
        is_tree_loaded(app, shown)
    });
    let shown = shown_model(&mut app).unwrap();
    let shown = place_of(&app, shown);
    assert_eq!(shown.translation().y, 0.0);
    assert!(is_near(&shown, &tree_at(shown.translation())));

    let viewport = viewport(&mut app);
    mouse(&mut app, viewport, RELEASE);
    app.update();
    let tree = app.world().get::<Children>(scene).unwrap()[0];
    let preview = preview_of(app.world(), tree);
    assert!(is_tree_loaded(&app, preview));
    assert!(is_near(&place_of(&app, preview.unwrap()), &shown));
    let tree = text(&app, tree);
    assert!(
        !tree.contains("scale") && !tree.contains("rotation"),
        "{tree}"
    );
}

#[test]
fn a_dropped_file_stands_upright_on_a_slope_only_if_it_is_aligned() {
    let folder = TestFolder::new(&["rock.glb"]);
    folder.write("tree.bsn", TREE);
    let mut app = files_app(&folder, |_| {});
    let scene = open(&mut app, SCENE, "");
    let tilt = Quat::from_rotation_z(0.5);
    let slope = cube(&mut app, Vec3::ZERO);
    app.world_mut()
        .get_mut::<Transform>(slope)
        .unwrap()
        .rotation = tilt;
    app.update();

    for (align, up) in [(false, Vec3::Y), (true, tilt * Vec3::Y)] {
        app.world_mut().resource_mut::<EditorSnapping>().align = align;
        let on_top = screen(&mut app, tilt * Vec3::Y * 0.5);
        start_drag(&mut app, "rock.glb");
        drag_over_viewport(&mut app, on_top);
        let shown = shown_model(&mut app).unwrap();
        let shown = place_of(&app, shown);
        assert!(shown.up().abs_diff_eq(up, 1e-3), "{shown:?}");
        let viewport = viewport(&mut app);
        mouse(&mut app, viewport, RELEASE);
        app.update();
        let rock = *app.world().get::<Children>(scene).unwrap().last().unwrap();
        let landed = place_of(&app, preview_of(app.world(), rock).unwrap());
        assert!(is_near(&landed, &shown), "{landed:?} {shown:?}");
    }

    let args = PlaceFile::args("tree.bsn")
        .with("point", Vec3::X)
        .with("normal", Vec3::X);
    app.world_mut()
        .run_operation_with::<PlaceFile>(args)
        .unwrap();
    let tree = *app.world().get::<Children>(scene).unwrap().last().unwrap();
    wait_until(&mut app, |app| {
        is_tree_loaded(app, preview_of(app.world(), tree))
    });
    let landed = place_of(&app, preview_of(app.world(), tree).unwrap());
    assert!(landed.up().abs_diff_eq(Vec3::X, 1e-3), "{landed:?}");
    assert!(landed.translation().abs_diff_eq(Vec3::X, 1e-3));
}

#[test]
fn a_file_placed_below_a_stretched_parent_stands_along_the_normal() {
    let folder = TestFolder::new(&["rock.glb"]);
    let mut app = files_app(&folder, |_| {});
    let room = "#Room\nTransform { scale: Vec3 { x: 3.0, y: 1.0, z: 0.5 } }\n";
    let scene = open(&mut app, room, "");
    app.update();
    let normal = Vec3::new(0.6, 0.64, 0.48);
    let args = PlaceFile::args("rock.glb")
        .with("point", Vec3::X)
        .with("normal", normal);
    app.world_mut()
        .run_operation_with::<PlaceFile>(args)
        .unwrap();
    app.update();
    let rock = app.world().get::<Children>(scene).unwrap()[0];
    let landed = place_of(&app, preview_of(app.world(), rock).unwrap());
    let up = landed.affine().transform_vector3(Vec3::Y).normalize();
    assert!(up.abs_diff_eq(normal, 1e-3), "{landed:?}");
    assert!(landed.translation().abs_diff_eq(Vec3::X, 1e-3));
}

#[test]
fn a_scene_that_is_not_loaded_yet_is_placed_as_it_is_in_its_file() {
    let folder = TestFolder::new(&[]);
    folder.write("tree.bsn", TREE);
    for scale in [1.0, 2.0] {
        let mut app = files_app(&folder, |_| {});
        let room = format!(
            "#Room\nTransform {{ translation: Vec3 {{ y: -1.0 }}, \
            scale: Vec3 {{ x: {scale:?}, y: {scale:?}, z: {scale:?} }} }}\n"
        );
        let scene = open(&mut app, &room, "");
        app.world_mut()
            .run_operation_with::<PlaceFile>(PlaceFile::args("tree.bsn"))
            .unwrap();
        wait_until(&mut app, |app| {
            let tree = app.world().get::<Children>(scene);
            let tree = tree.map(|children| children[0]);
            is_tree_loaded(app, tree.and_then(|tree| preview_of(app.world(), tree)))
        });
        let tree = app.world().get::<Children>(scene).unwrap()[0];
        let landed = place_of(&app, preview_of(app.world(), tree).unwrap());
        let expected = tree_at(Vec3::ZERO).affine() * Affine3A::from_scale(Vec3::splat(scale));
        let expected = GlobalTransform::from(expected);
        assert!(is_near(&landed, &expected), "{scale}: {landed:?}");
        assert_eq!(steps(&app, scene), ["Place tree.bsn"]);
        assert_eq!(selected(&app), Some(tree));
    }
}

#[test]
fn a_given_transform_takes_the_place_of_the_one_in_the_file() {
    let folder = TestFolder::new(&[]);
    folder.write("tree.bsn", TREE);
    let mut app = files_app(&folder, |_| {});
    let scene = open(&mut app, SCENE, "");
    let place = Transform::from_xyz(2.0, 0.0, 0.0);
    let args = PlaceFile::args("tree.bsn").with("transform", place);
    app.world_mut()
        .run_operation_with::<PlaceFile>(args)
        .unwrap();
    let tree = app.world().get::<Children>(scene).unwrap()[0];
    wait_until(&mut app, |app| {
        is_tree_loaded(app, preview_of(app.world(), tree))
    });
    let landed = place_of(&app, preview_of(app.world(), tree).unwrap());
    assert!(is_near(&landed, &place.into()), "{landed:?}");
}

#[test]
fn an_interrupted_drag_changes_nothing() {
    let folder = TestFolder::new(&["rock.glb"]);
    let mut app = files_app(&folder, |_| {});
    let scene = open(&mut app, SCENE, "");
    let before = text(&app, scene);
    let panel = single::<With<FilesPanel>>(&mut app);
    let viewport = viewport(&mut app);

    start_drag(&mut app, "rock.glb");
    drag_over_viewport(&mut app, CENTER);
    assert!(shown_model(&mut app).is_some());
    mouse(&mut app, panel, MOVE);
    assert_eq!(shown_model(&mut app), None);
    mouse(&mut app, viewport, MOVE);
    app.update();
    assert!(shown_model(&mut app).is_some());
    press_key(&mut app, panel, KeyCode::Escape);
    assert_eq!(shown_model(&mut app), None);
    assert!(!app.world().contains_resource::<FileDrag>());
    mouse(&mut app, viewport, RELEASE);

    start_drag(&mut app, "rock.glb");
    mouse(&mut app, viewport, MOVE);
    mouse(&mut app, viewport, PointerAction::Cancel);
    assert!(!app.world().contains_resource::<FileDrag>());

    start_drag(&mut app, "rock.glb");
    mouse(&mut app, viewport, MOVE);
    mouse(&mut app, panel, RELEASE);
    app.update();
    assert_eq!(shown_model(&mut app), None);
    assert_eq!(text(&app, scene), before);
    assert_eq!(steps(&app, scene), [""; 0]);
}

#[test]
fn a_drop_on_a_row_of_the_tree_adds_a_child() {
    let folder = TestFolder::new(&["rock.glb"]);
    let mut app = files_app(&folder, |_| {});
    let scene = open(
        &mut app,
        "#Room\nChildren [\n    #Table\n    Transform { translation: Vec3 { x: 4.0 } }\n]\n",
        "",
    );
    let table = app.world().get::<Children>(scene).unwrap()[0];
    select(&mut app, table);
    app.world_mut().resource_mut::<TreeReveal>().0 = Some(table);
    let row_of = |app: &mut App| {
        let world = app.world_mut();
        let mut rows = world.query::<(Entity, &InspectorEntityRow)>();
        let row = rows.iter(world).find(|(_, row)| row.inspected == table);
        row.map(|(entity, _)| entity)
    };
    wait_until(&mut app, |app| row_of(app).is_some());
    let row = row_of(&mut app).unwrap();

    start_drag(&mut app, "rock.glb");
    mouse(&mut app, row, MOVE);
    assert_eq!(shown_model(&mut app), None);
    mouse(&mut app, row, RELEASE);
    app.update();
    let rock = app.world().get::<Children>(table).unwrap()[0];
    let rock_text = scene_text(app.world(), rock).unwrap().unwrap();
    assert_eq!(
        rock_text.trim_end(),
        "#rock\nTransform\nWorldAssetRoot(\"rock.glb#Scene0\")"
    );
    assert_eq!(steps(&app, scene), ["Place rock.glb"]);
}

#[test]
fn placed_files_get_free_names() {
    let folder = TestFolder::new(&["rock.glb", "2 rocks.glb"]);
    let mut app = files_app(&folder, |_| {});
    let scene = open(&mut app, SCENE, "");
    for file in ["rock.glb", "rock.glb", "2 rocks.glb"] {
        let world = app.world_mut();
        world
            .run_operation_with::<PlaceFile>(PlaceFile::args(file))
            .unwrap();
    }
    let world = app.world();
    let children = world.get::<Children>(scene).unwrap().iter();
    let names = children.map(|child| world.get::<SceneNode>(child).unwrap().name().unwrap());
    assert_eq!(names.collect::<Vec<_>>(), ["rock", "rock2", "_2_rocks"]);
    assert_eq!(free_scene_name(world, scene, "rock"), "rock3");
}

#[test]
fn a_scene_cannot_include_itself() {
    let folder = TestFolder::new(&[]);
    folder.write("room.bsn", SCENE);
    folder.write("house.bsn", "#House\nChildren [ :\"sub/floor.bsn\" ]\n");
    folder.write("sub/floor.bsn", ":\"room.bsn\"\n");
    folder.write("tree.bsn", "#Tree\nTransform\n");
    folder.write("loop.bsn", ":\"loop.bsn\"\n");
    folder.write("broken.bsn", "#Tree {{{\n");
    let mut app = files_app(&folder, |app| {
        app.insert_resource(StartScene(|_| None));
    });
    let scene = open(&mut app, SCENE, "room.bsn");
    let problem = |app: &App, path| place::placing_problem(app.world(), path, Some(scene));
    assert!(problem(&app, "room.bsn").unwrap().contains("itself"));
    assert!(problem(&app, "house.bsn").unwrap().contains("house.bsn"));
    assert!(problem(&app, "broken.bsn").unwrap().contains("not a scene"));
    assert_eq!(problem(&app, "tree.bsn"), None);
    assert_eq!(problem(&app, "loop.bsn"), None);
    assert_eq!(place::placing_problem(app.world(), "house.bsn", None), None);

    start_drag(&mut app, "house.bsn");
    drag_over_viewport(&mut app, CENTER);
    assert_eq!(shown_model(&mut app), None);
    let viewport = viewport(&mut app);
    mouse(&mut app, viewport, RELEASE);
    assert_eq!(steps(&app, scene), [""; 0]);
    assert!(refusal(&app).unwrap().contains("house.bsn includes"));

    app.world_mut()
        .run_operation_with::<PlaceFile>(PlaceFile::args("tree.bsn"))
        .unwrap();
    let tree = app.world().get::<Children>(scene).unwrap()[0];
    let tree = scene_text(app.world(), tree).unwrap().unwrap();
    assert!(tree.starts_with(":\"tree.bsn\"\n#tree"), "{tree}");

    let house = open(&mut app, "#House\nTransform\n", "house.bsn");
    assert_eq!(
        place::placing_problem(app.world(), "room.bsn", Some(house)),
        None
    );
    let children = ":\"house.bsn\"\n";
    let room = spawn_scene_text(app.world_mut(), children).unwrap();
    app.world_mut().entity_mut(room).insert((
        bevy_scene_document::SceneDocument,
        EditorDocument::new("room").with_location("sub/../tree.bsn"),
    ));
    let problem = place::placing_problem(app.world(), "tree.bsn", Some(house));
    assert!(problem.is_some(), "the unsaved scene includes the house");
}

#[test]
fn nothing_is_placed_in_a_scene_that_the_panels_do_not_show() {
    let folder = TestFolder::new(&["rock.glb"]);
    let mut app = files_app(&folder, |_| {});
    let scene = open(&mut app, SCENE, "room.bsn");
    let text = scene_text(app.world(), scene).unwrap();
    app.world_mut().insert_resource(InspectorSources {
        sources: Default::default(),
    });
    let world = app.world_mut();
    let problem = place::placing_problem(world, "rock.glb", Some(scene));
    assert_eq!(problem.as_deref(), Some("The panels do not show the scene"));
    for id in [OpenFile::ID, PlaceFile::ID] {
        let args = OperationArgs::new().with("path", String::from("rock.glb"));
        let reason = world.operation_unavailable_reason(id, args).unwrap();
        assert_eq!(reason, problem, "{id}");
    }
    assert_eq!(scene_text(world, scene).unwrap(), text);
}

#[test]
fn a_drop_that_the_scene_refuses_shows_why() {
    let folder = TestFolder::new(&["rock.glb"]);
    let mut app = files_app(&folder, |_| {});
    let nested = format!("{}{}", "#A\nChildren [ ".repeat(47), "#Last");
    let scene = open(
        &mut app,
        &format!("{nested}{}", " ]".repeat(47)),
        "deep.bsn",
    );
    let mut last = scene;
    while let Some(children) = app.world().get::<Children>(last) {
        last = children[0];
    }
    let text = scene_text(app.world(), scene).unwrap();
    let args = PlaceFile::args("rock.glb").with("parent", last);
    let world = app.world_mut();
    let placed = world.run_operation_with::<PlaceFile>(args).unwrap();
    assert_eq!(placed, OperationOutcome::Canceled);
    assert!(refusal(&app).unwrap().starts_with("rock.glb: "));
    assert_eq!(scene_text(app.world(), scene).unwrap(), text);
    assert_eq!(steps(&app, scene), [""; 0]);

    app.world_mut()
        .run_operation_with::<PlaceFile>(PlaceFile::args("rock.glb"))
        .unwrap();
    assert_eq!(refusal(&app), None);
}

fn refusal(app: &App) -> Option<&str> {
    app.world().resource::<ProjectFiles>().refusal.as_deref()
}

#[test]
fn a_plugin_adds_a_type_with_its_own_drop() {
    let folder = TestFolder::new(&["night.mood", "bad.mood", "readme"]);
    let mut app = files_app(&folder, |app| {
        app.register_file_type(
            "mood",
            FileType::new("Mood", ["mood"])
                .with_badge("Mood")
                .on_drop(|world, drop| {
                    assert!(drop.transform.is_some());
                    let name = drop.path.trim_end_matches(".mood");
                    bevy_scene_document::rename_scene_entity(world, drop.parent, name)
                        .map_err(|error| error.to_string())?;
                    match name {
                        "bad" => Err("it is bad".to_owned()),
                        _ => Ok(Some(drop.parent)),
                    }
                })
                .on_open(|world, path| {
                    world.spawn(Name::new(path.to_owned()));
                }),
        );
    });
    let scene = open(&mut app, SCENE, "");
    let night = tile(&mut app, "night.mood");
    assert!(crate::tests::text_under(app.world(), night).contains("Mood"));

    let viewport = viewport(&mut app);
    for file in ["bad.mood", "night.mood"] {
        start_drag(&mut app, file);
        drag_over_viewport(&mut app, CENTER);
        mouse(&mut app, viewport, RELEASE);
        app.update();
    }
    assert!(text(&app, scene).starts_with("#night"));
    assert_eq!(steps(&app, scene), ["Place night.mood"]);
    assert_eq!(selected(&app), Some(scene));

    app.world_mut()
        .run_operation_with::<OpenFile>(OpenFile::args("night.mood"))
        .unwrap();
    let world = app.world_mut();
    let mut names = world.query::<&Name>();
    assert!(names.iter(world).any(|name| name.as_str() == "night.mood"));

    start_drag(&mut app, "readme");
    drag_over_viewport(&mut app, CENTER);
    mouse(&mut app, viewport, RELEASE);
    assert_eq!(steps(&app, scene).len(), 1);
}

#[test]
fn a_double_click_and_enter_place_a_model_in_front_of_the_camera() {
    let folder = TestFolder::new(&["rock.glb", "stone.glb"]);
    let mut app = files_app(&folder, |_| {});
    let scene = open(&mut app, SCENE, "");
    let rock = tile(&mut app, "rock.glb");
    for _ in 0..2 {
        mouse(&mut app, rock, PRESS);
        mouse(&mut app, rock, RELEASE);
    }
    app.update();
    assert_eq!(steps(&app, scene), ["Place rock.glb"]);
    let entity = app.world().get::<Children>(scene).unwrap()[0];
    let place = place_of(&app, preview_of(app.world(), entity).unwrap());
    assert!(place.translation().abs_diff_eq(Vec3::ZERO, 0.01));

    let list = single::<With<FileList>>(&mut app);
    press_key(&mut app, list, KeyCode::ArrowRight);
    let files = app.world().resource::<ProjectFiles>();
    assert_eq!(files.selected(), Some("stone.glb"));
    press_key(&mut app, list, KeyCode::Enter);
    assert_eq!(steps(&app, scene).len(), 2);
}

#[test]
fn a_file_dropped_without_a_scene_starts_one_that_is_seen_from_the_same_place() {
    fn start(world: &mut World) -> Option<Entity> {
        let scene = open_scene(world, SCENE).ok()?;
        world
            .entity_mut(scene)
            .insert(EditorDocument::new("Untitled"));
        activate_document(world, scene);
        Some(scene)
    }
    let folder = TestFolder::new(&["rock.glb"]);
    let mut app = files_app(&folder, |app| {
        app.insert_resource(StartScene(start));
    });
    let camera = viewport_camera(&mut app);
    let place = Transform::from_xyz(0.0, 9.0, 1.0).looking_at(Vec3::ZERO, Vec3::Y);
    app.world_mut().entity_mut(camera).insert(place);
    app.update();

    start_drag(&mut app, "rock.glb");
    drag_over_viewport(&mut app, CENTER);
    let shown = shown_model(&mut app).unwrap();
    let shown = place_of(&app, shown);
    assert_eq!(active_scene(app.world()), None);
    let viewport = viewport(&mut app);
    mouse(&mut app, viewport, RELEASE);
    app.update();
    let scene = active_scene(app.world()).unwrap();
    assert_eq!(steps(&app, scene), ["Place rock.glb"]);
    let rock = app.world().get::<Children>(scene).unwrap()[0];
    let landed = place_of(&app, preview_of(app.world(), rock).unwrap());
    assert!(is_near(&landed, &shown));
    let camera = viewport_camera(&mut app);
    assert_eq!(app.world().get::<Transform>(camera), Some(&place));
}

#[test]
fn the_panel_lists_searches_and_filters() {
    let folder = TestFolder::new(&[
        "a.glb",
        "a.glb.meta",
        ".hidden/b.glb",
        "models/Big Rock.glb",
        "models/small/rock.bsn",
        "models/notes.md",
    ]);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&folder.0, folder.0.join("models/loop")).unwrap();
    let mut app = files_app(&folder, |_| {});
    assert_eq!(shown_files(&app), ["a.glb"]);
    let files = app.world().resource::<ProjectFiles>().files();
    let files = files.map(|file| file.path.as_str()).collect::<Vec<_>>();
    assert_eq!(
        files,
        [
            "a.glb",
            "models/Big Rock.glb",
            "models/notes.md",
            "models/small/rock.bsn"
        ]
    );

    change_files(&mut app, |files| files.open_folder("models/small"));
    assert_eq!(shown_files(&app), ["models/small/rock.bsn"]);
    let world = app.world_mut();
    let mut rows = world.query::<&FolderRow>();
    assert_eq!(rows.iter(world).count(), 3);

    search(&mut app, "ROCK");
    assert_eq!(
        shown_files(&app),
        ["models/Big Rock.glb", "models/small/rock.bsn"]
    );
    let toggle = |app: &mut App, key| {
        app.world_mut()
            .run_operation_with::<ToggleFileType>(ToggleFileType::args(key))
            .unwrap();
        app.update();
    };
    toggle(&mut app, FileTypes::SCENE);
    assert_eq!(shown_files(&app), ["models/small/rock.bsn"]);
    toggle(&mut app, FileTypes::SCENE);
    assert_eq!(shown_files(&app).len(), 2);
}

#[test]
fn the_panel_follows_changes_on_disk() {
    let folder = TestFolder::new(&["models/a.glb", "models/b.glb"]);
    let mut app = files_app(&folder, |_| {});
    change_files(&mut app, |files| {
        files.open_folder("models");
        files.select(Some("models/b.glb".into()));
    });
    folder.write("models/c.glb", "");
    wait_until(&mut app, |app| shown_files(app).len() == 3);
    fs::rename(folder.0.join("models/b.glb"), folder.0.join("models/d.glb")).unwrap();
    wait_until(&mut app, |app| {
        shown_files(app) == ["models/a.glb", "models/c.glb", "models/d.glb"]
    });
    let mut shown = tiles(&mut app);
    shown.sort();
    let shown = shown.iter().map(|(path, _)| path.as_str());
    assert_eq!(
        shown.collect::<Vec<_>>(),
        ["models/a.glb", "models/c.glb", "models/d.glb"]
    );
    assert_eq!(app.world().resource::<ProjectFiles>().selected(), None);
    fs::remove_dir_all(folder.0.join("models")).unwrap();
    wait_until(&mut app, |app| shown_files(app).is_empty());
    let files = app.world().resource::<ProjectFiles>();
    assert_eq!(files.open_folder, "");
}

#[test]
#[cfg(unix)]
fn a_folder_that_cannot_be_read_says_so() {
    use std::os::unix::fs::PermissionsExt;

    let folder = TestFolder::new(&["locked/a.glb", "b.glb"]);
    let locked = folder.0.join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&locked).is_ok() {
        return;
    }
    let mut app = files_app(&folder, |_| {});
    assert_eq!(shown_files(&app), ["b.glb"]);
    change_files(&mut app, |files| files.open_folder("locked"));
    let note = single::<With<FilesNote>>(&mut app);
    let text = crate::tests::text_under(app.world(), note);
    assert!(text.contains("This folder cannot be read"), "{text}");

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    wait_until(&mut app, |app| shown_files(app) == ["locked/a.glb"]);
}

#[test]
#[cfg(unix)]
fn folders_that_link_to_each_other_are_not_read_without_end() {
    let folder = TestFolder::new(&["rock.glb"]);
    for own in 0..8 {
        let own_folder = folder.0.join(format!("folder{own}"));
        fs::create_dir(&own_folder).unwrap();
        for other in (0..8).filter(|other| *other != own) {
            let target = format!("../folder{other}");
            std::os::unix::fs::symlink(target, own_folder.join(format!("to{other}"))).unwrap();
        }
    }
    let listing = Listing::read(&folder.0, None, &[]);
    assert!(listing.is_cut_off);
    assert!(listing.open_folders("", |_| true).len() <= listing::MOST_FOLDERS);
    assert!(listing.file("rock.glb").is_some());
}

#[test]
fn only_the_files_in_view_have_tiles() {
    let names = (0..3000).map(|number| format!("rock{number}.glb"));
    let names = names.collect::<Vec<_>>();
    let names = names.iter().map(String::as_str).collect::<Vec<_>>();
    let folder = TestFolder::new(&names);
    let mut app = files_app(&folder, |_| {});
    assert_eq!(shown_files(&app).len(), 3000);
    assert_eq!(shown_files(&app)[10], "rock10.glb");
    let count = tiles(&mut app).len();
    assert!((8..40).contains(&count), "{count}");
    let list = single::<With<FileList>>(&mut app);
    press_key(&mut app, list, KeyCode::End);
    app.update();
    let world = app.world_mut();
    let mut items = world.query::<&VirtualListItem>();
    let items = items.iter(world).filter(|item| item.list == list).count();
    assert!(items < 40, "{items}");
    tile(&mut app, "rock2999.glb");

    app.world_mut()
        .run_operation_with::<SetFilesView>(SetFilesView::args(FilesView::List))
        .unwrap();
    app.update();
    app.update();
    let count = tiles(&mut app).len();
    assert!((8..40).contains(&count), "{count}");
}

#[test]
fn images_are_loaded_only_while_they_can_be_seen() {
    let folder = TestFolder::new(&["notes.md"]);
    let image = bevy_image::Image::new_fill(
        bevy_render::render_resource::Extent3d {
            width: 300,
            height: 150,
            depth_or_array_layers: 1,
        },
        bevy_render::render_resource::TextureDimension::D2,
        &[255, 0, 0, 255],
        bevy_render::render_resource::TextureFormat::Rgba8UnormSrgb,
        bevy_asset::RenderAssetUsages::MAIN_WORLD,
    );
    let image = image.try_into_dynamic().unwrap();
    fs::create_dir(folder.0.join("images")).unwrap();
    image.save(folder.0.join("images/red.png")).unwrap();
    folder.write("images/broken.png", "no image");
    let mut app = files_app(&folder, |_| {});
    let images = |app: &App| {
        app.world()
            .resource::<bevy_asset::Assets<bevy_image::Image>>()
            .len()
    };
    let before = images(&app);
    change_files(&mut app, |files| files.open_folder("images"));
    wait_until(&mut app, |app| {
        let world = app.world_mut();
        let mut shown = world.query::<(&ImageThumbnail, &ImageNode)>();
        let shown = shown
            .iter(world)
            .map(|(thumbnail, _)| thumbnail.path.clone());
        shown.collect::<Vec<_>>() == ["images/red.png"]
    });
    assert_eq!(images(&app), before + 1);
    let world = app.world();
    let thumbnails = world.resource::<bevy_asset::Assets<bevy_image::Image>>();
    assert!(thumbnails.iter().any(|(_, image)| image.size().x == 128));
    let broken = tile(&mut app, "images/broken.png");
    assert!(crate::tests::text_under(app.world(), broken).contains("PNG"));

    change_files(&mut app, |files| files.open_folder(""));
    wait_until(&mut app, |app| images(app) == before);
}

#[test]
fn thumbnails_wait_for_images_that_are_still_read() {
    let folder = TestFolder::new(&["images/notes.md"]);
    let image = bevy_image::Image::default().try_into_dynamic().unwrap();
    image.save(folder.0.join("images/small.png")).unwrap();
    let mut app = files_app(&folder, |_| {});
    let reads = app
        .world()
        .resource::<thumbnail::ThumbnailReads>()
        .0
        .clone();
    let others = [reads.clone(), reads];
    change_files(&mut app, |files| files.open_folder("images"));
    let is_shown = |app: &mut App| {
        let world = app.world_mut();
        let mut shown = world.query::<(&ImageThumbnail, &ImageNode)>();
        shown.iter(world).next().is_some()
    };
    for _ in 0..50 {
        app.update();
        thread::sleep(Duration::from_millis(2));
    }
    assert!(!is_shown(&mut app));
    drop(others);
    wait_until(&mut app, is_shown);
}

#[test]
fn an_image_with_too_many_pixels_has_no_thumbnail() {
    let folder = TestFolder::new(&[]);
    for (width, is_shown) in [(4096, true), (4097, false)] {
        let image = bevy_image::Image::new_fill(
            bevy_render::render_resource::Extent3d {
                width,
                height: 4096,
                depth_or_array_layers: 1,
            },
            bevy_render::render_resource::TextureDimension::D2,
            &[90],
            bevy_render::render_resource::TextureFormat::R8Unorm,
            bevy_asset::RenderAssetUsages::MAIN_WORLD,
        );
        let file = folder.0.join(format!("{width}.png"));
        image.try_into_dynamic().unwrap().save(&file).unwrap();
        assert_eq!(thumbnail::read_small(&file).is_some(), is_shown);
    }
}

fn project_app(folder: &TestFolder, setup: impl FnOnce(&mut App)) -> App {
    let files = ProjectFilesPlugin::new(folder.0.join("assets"))
        .with_project_folder(&folder.0, [folder.0.join("build")]);
    app_with(files, setup)
}

fn show(app: &mut App, scope: FilesScope) {
    app.world_mut()
        .run_operation_with::<SetFilesScope>(SetFilesScope::args(scope))
        .unwrap();
    wait_until(app, |app| {
        let has_project = app.world().resource::<ProjectFiles>().listing.has_project();
        has_project == (scope == FilesScope::Project)
    });
}

fn shown_folders(app: &App) -> Vec<(String, usize)> {
    let shown = app.world().resource::<ShownFiles>();
    shown
        .folders
        .iter()
        .map(ShownFolder::name_and_depth)
        .collect()
}

fn note(app: &mut App) -> String {
    let note = single::<With<FilesNote>>(app);
    crate::tests::text_under(app.world(), note)
}

const PROJECT_FILES: [&str; 13] = [
    "Cargo.toml",
    "room.bsn",
    "src/main.rs",
    "src/ui/menu.rs",
    "docs/plan.md",
    ".git/config",
    "build/debug/a.rs",
    "tools/build/CACHEDIR.TAG",
    "tools/build/b.rs",
    "assets/room.bsn",
    "assets/rock.glb",
    "assets/models/tree.glb",
    "assets/models/tree.glb.meta",
];

#[test]
fn the_whole_project_can_be_shown() {
    let folder = TestFolder::new(&PROJECT_FILES);
    let mut app = project_app(&folder, |_| {});
    assert_eq!(shown_files(&app), ["rock.glb", "room.bsn"]);
    assert_eq!(shown_folders(&app)[0], ("assets".into(), 0));
    change_files(&mut app, |files| {
        files.open_folder("models");
        files.select(Some("models/tree.glb".into()));
    });

    show(&mut app, FilesScope::Project);
    let name = name_of(folder.0.to_str().unwrap()).to_string();
    let folders = [
        (name.as_str(), 0),
        ("assets", 1),
        ("models", 2),
        ("docs", 1),
        ("src", 1),
        ("tools", 1),
    ];
    let shown = shown_folders(&app);
    let shown = shown.iter().map(|(name, depth)| (name.as_str(), *depth));
    assert_eq!(shown.collect::<Vec<_>>(), folders);
    assert_eq!(shown_files(&app), ["models/tree.glb"]);
    assert_eq!(note(&mut app), "1 file, assets/models/tree.glb is selected");

    change_files(&mut app, |files| files.open_folder("/"));
    assert_eq!(shown_files(&app), ["/Cargo.toml", "/room.bsn"]);
    change_files(&mut app, |files| files.open_folder("/src/ui"));
    assert_eq!(shown_files(&app), ["/src/ui/menu.rs"]);
    let menu = tile(&mut app, "/src/ui/menu.rs");
    assert!(crate::tests::text_under(app.world(), menu).contains("RS"));
    change_files(&mut app, |files| {
        files.select(Some("/src/ui/menu.rs".into()));
    });
    assert_eq!(note(&mut app), "1 file, src/ui/menu.rs is selected");

    show(&mut app, FilesScope::Assets);
    let files = app.world().resource::<ProjectFiles>();
    assert_eq!((files.open_folder.as_str(), files.selected()), ("", None));
    assert_eq!(shown_files(&app), ["rock.glb", "room.bsn"]);
    show(&mut app, FilesScope::Project);
    let shown = shown_folders(&app);
    assert!(shown.contains(&("ui".into(), 2)), "{shown:?}");
}

#[cfg(feature = "bevy_settings")]
#[test]
fn the_panel_is_shown_as_it_was_left() {
    use super::settings::FilesPanelSettings;
    use bevy_settings::ReflectSettingsGroup;

    let folder = TestFolder::new(&PROJECT_FILES);
    let mut app = project_app(&folder, |_| {});
    let left = |app: &App| *app.world().resource::<FilesPanelSettings>();
    assert_eq!(left(&app), FilesPanelSettings::default());
    let args = SetFilesView::args(FilesView::List);
    app.world_mut()
        .run_operation_with::<SetFilesView>(args)
        .unwrap();
    show(&mut app, FilesScope::Project);
    app.update();
    let settings = FilesPanelSettings {
        view: FilesView::List,
        scope: FilesScope::Project,
    };
    assert_eq!(left(&app), settings);
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let ty = core::any::TypeId::of::<FilesPanelSettings>();
    let group = registry.get_type_data::<ReflectSettingsGroup>(ty).unwrap();
    assert_eq!(group.settings_group_name(), "files");
    assert_eq!(group.settings_source(), Some("editor"));

    let mut app = project_app(&folder, |app| {
        app.insert_resource(settings);
    });
    let files = app.world().resource::<ProjectFiles>();
    assert_eq!(files.view(), FilesView::List);
    assert_eq!(files.scope(), FilesScope::Project);
    wait_until(&mut app, |app| {
        app.world().resource::<ProjectFiles>().listing.has_project()
    });
    assert_eq!(shown_folders(&app)[1], ("assets".into(), 1));

    let mut app = files_app(&folder, |app| {
        app.insert_resource(settings);
    });
    app.update();
    let files = app.world().resource::<ProjectFiles>();
    assert_eq!(files.scope(), FilesScope::Assets);
    assert_eq!(left(&app), settings);
}

#[test]
fn search_and_types_are_kept_when_the_whole_project_is_shown() {
    let folder = TestFolder::new(&PROJECT_FILES);
    let mut app = project_app(&folder, |_| {});
    search(&mut app, "r");
    change_files(&mut app, |files| {
        files.shown_types.insert(FileTypes::SCENE.into());
    });
    assert_eq!(shown_files(&app), ["room.bsn"]);
    show(&mut app, FilesScope::Project);
    assert_eq!(shown_files(&app), ["/room.bsn", "room.bsn"]);
    change_files(&mut app, |files| {
        files.view = FilesView::List;
        files.shown_types.clear();
    });
    let folders = |app: &mut App| {
        let world = app.world_mut();
        let mut filled = world.query::<&FilledTile>();
        let filled = filled.iter(world);
        filled.map(FilledTile::path_and_folder).collect::<Vec<_>>()
    };
    let shown = [
        ("/src/ui/menu.rs", "src/ui"),
        ("models/tree.glb", "assets/models"),
    ];
    let shown = shown.map(|(path, folder)| (path.to_string(), folder.to_string()));
    let found = folders(&mut app);
    for file in shown {
        assert!(found.contains(&file), "{found:?}");
    }
}

#[test]
fn a_type_can_open_files_outside_the_asset_folder() {
    let folder = TestFolder::new(&PROJECT_FILES);
    folder.write("tool.bext", "");
    folder.write("assets/tool.bext", "");
    let mut app = project_app(&folder, |app| {
        let ty = FileType::new("Extensions", ["bext"]).on_open(|world, path| {
            let place = world.resource::<ProjectFiles>().place(path);
            world.insert_resource(Opened(place.display().to_string()));
        });
        let mut types = app.world_mut().resource_mut::<FileTypes>();
        types.register("extension", ty.with_files_outside_assets());
    });
    show(&mut app, FilesScope::Project);
    for (path, file) in [
        ("/tool.bext", "tool.bext"),
        ("tool.bext", "assets/tool.bext"),
    ] {
        app.world_mut()
            .run_operation_with::<OpenFile>(OpenFile::args(path))
            .unwrap();
        app.update();
        let expected = folder.0.join(file).display().to_string();
        assert_eq!(app.world().resource::<Opened>().0, expected);
    }
}

#[test]
fn a_file_outside_the_asset_folder_is_refused_with_a_reason() {
    let folder = TestFolder::new(&PROJECT_FILES);
    folder.write("assets/room.bsn", "#Inside");
    folder.write("room.bsn", "#Outside");
    let mut app = project_app(&folder, |app| {
        let open = |world: &mut World, path: &str| {
            world.insert_resource(Opened(path.to_string()));
        };
        let mut types = app.world_mut().resource_mut::<FileTypes>();
        types.update(FileTypes::SCENE, |ty| ty.on_open(open));
    });
    let scene = open(&mut app, SCENE, "hall.bsn");
    let before = text(&app, scene);
    show(&mut app, FilesScope::Project);
    change_files(&mut app, |files| files.open_folder("/"));

    let twice = |app: &mut App, path: &str| {
        let tile = tile(app, path);
        for action in [MOVE, PRESS, RELEASE, PRESS, RELEASE] {
            mouse(app, tile, action);
        }
        app.update();
    };
    twice(&mut app, "/room.bsn");
    let why = "room.bsn: Only files in the asset folder can be used in a scene";
    assert_eq!(refusal(&app), Some(why));
    assert_eq!(note(&mut app), why);
    assert!(!app.world().contains_resource::<Opened>());

    change_files(&mut app, |files| files.select(None));
    start_drag(&mut app, "/room.bsn");
    drag_over_viewport(&mut app, Vec2::new(150.0, 150.0));
    assert_eq!(shown_model(&mut app), None);
    let viewport = viewport(&mut app);
    mouse(&mut app, viewport, RELEASE);
    assert_eq!(refusal(&app), Some(why));
    for args in [
        PlaceFile::args("/room.bsn"),
        PlaceFile::args("/src/main.rs"),
    ] {
        assert!(app
            .world_mut()
            .run_operation_with::<PlaceFile>(args)
            .is_err());
    }
    assert_eq!(text(&app, scene), before);

    change_files(&mut app, |files| files.open_folder(""));
    twice(&mut app, "room.bsn");
    assert_eq!(app.world().resource::<Opened>().0, "room.bsn");
    assert_eq!(refusal(&app), None);
}

#[derive(Resource)]
struct Opened(String);

#[test]
fn files_with_the_same_path_in_both_folders_are_told_apart() {
    let folder = TestFolder::new(&["models/tree.glb", "assets/models/tree.glb"]);
    let save = |path: &str, color: [u8; 4]| {
        let image = image::RgbaImage::from_pixel(4, 4, image::Rgba(color));
        image.save(folder.0.join(path)).unwrap();
    };
    save("models/a.png", [255, 0, 0, 255]);
    save("assets/models/a.png", [0, 0, 255, 255]);
    let mut app = project_app(&folder, |_| {});
    show(&mut app, FilesScope::Project);
    search(&mut app, "tree");
    let trees = ["/models/tree.glb", "models/tree.glb"];
    let mut shown = shown_files(&app);
    shown.sort();
    assert_eq!(shown, trees);
    let with_picture = trees.map(|path| {
        let tile = tile(&mut app, path);
        let parts = crate::tests::descendants(app.world(), tile);
        parts
            .into_iter()
            .any(|part| app.world().get::<PictureNode>(part).is_some())
    });
    assert_eq!(with_picture, [false, true]);
    let selected = tile(&mut app, trees[0]);
    mouse(&mut app, selected, MOVE);
    mouse(&mut app, selected, PRESS);
    mouse(&mut app, selected, RELEASE);
    let files = app.world().resource::<ProjectFiles>();
    assert_eq!(files.selected(), Some(trees[0]));

    let files = app.world().resource::<ProjectFiles>();
    let color = |path: &str| {
        let image = thumbnail::read_small(&files.place(path)).unwrap();
        image.data.unwrap()[0]
    };
    assert_eq!([color("/models/a.png"), color("models/a.png")], [255, 0]);
    let assets = files.files().map(|file| file.path.as_str());
    assert_eq!(assets.collect::<Vec<_>>(), ["models/a.png", trees[1]]);
}

#[test]
fn there_is_no_switch_without_a_project_folder() {
    let folder = TestFolder::new(&PROJECT_FILES);
    let display = |app: &mut App| {
        let switch = single::<With<ScopeSwitch>>(app);
        app.world().get::<Node>(switch).unwrap().display
    };
    let mut app = files_app(&folder, |_| {});
    assert_eq!(display(&mut app), bevy_ui::Display::None);
    let args = SetFilesScope::args(FilesScope::Project);
    let world = app.world_mut();
    assert!(world.run_operation_with::<SetFilesScope>(args).is_err());
    change_files(&mut app, |files| files.open_folder("/src"));
    let files = app.world().resource::<ProjectFiles>();
    assert_eq!(
        (files.scope(), files.open_folder.as_str()),
        (FilesScope::Assets, "")
    );

    let same = ProjectFilesPlugin::new(&folder.0).with_project_folder(&folder.0, []);
    let mut app = app_with(same, |_| {});
    assert_eq!(display(&mut app), bevy_ui::Display::None);
    let mut app = project_app(&folder, |_| {});
    assert_eq!(display(&mut app), bevy_ui::Display::Flex);
}

#[test]
#[cfg(unix)]
fn links_do_not_lead_out_of_the_project() {
    use std::os::unix::fs::symlink;

    let elsewhere = TestFolder::new(&["art/lamp.glb", "secret.md"]);
    let folder = TestFolder::new(&["src/main.rs"]);
    symlink(elsewhere.0.join("art"), folder.0.join("assets")).unwrap();
    symlink(&elsewhere.0, folder.0.join("elsewhere")).unwrap();
    symlink(folder.0.join("assets"), folder.0.join("src/art")).unwrap();
    symlink(elsewhere.0.join("secret.md"), folder.0.join("linked.md")).unwrap();
    let assets = folder.0.join("assets");
    let project = ProjectFolder::new(&folder.0, &assets).unwrap();
    let listing = Listing::read(&assets, Some(&project), &[]);
    let files = listing.files("/").map(|file| file.path.as_str());
    assert_eq!(
        files.collect::<Vec<_>>(),
        ["/linked.md", "lamp.glb", "/src/main.rs"]
    );
}

#[test]
fn an_asset_folder_deep_in_the_project_is_shown_where_it_is() {
    let folder = TestFolder::new(&["game/data/assets/rock.glb", "game/Cargo.toml"]);
    let assets = folder.0.join("game/data/assets");
    let project = ProjectFolder::new(&folder.0, &assets).unwrap();
    let listing = Listing::read(&assets, Some(&project), &[]);
    let folders = listing.open_folders("/", |_| true);
    let folders = folders
        .iter()
        .map(|(folder, depth)| (folder.path.as_str(), *depth));
    assert_eq!(
        folders.collect::<Vec<_>>(),
        [("/", 0), ("/game", 1), ("/game/data", 2), ("", 3)]
    );
}

#[test]
fn a_type_can_have_a_fixed_image() {
    let folder = TestFolder::new(&["draft.bsn", "assets/room.bsn", "assets/wind.sky"]);
    let mut app = project_app(&folder, |app| {
        app.register_file_type("sky", FileType::new("Sky", ["sky"]).with_image("sky.png"));
    });
    let image = |app: &mut App, path: &str| {
        let tile = tile(app, path);
        let world = app.world();
        assert_eq!(crate::tests::text_under(world, tile), name_of(path));
        let parts = crate::tests::descendants(world, tile);
        assert!(!parts
            .iter()
            .any(|part| world.get::<PictureNode>(*part).is_some()));
        let mut images = parts
            .into_iter()
            .filter_map(|part| Some((world.get::<ImageNode>(part)?, world.get::<Node>(part)?)));
        let (image, node) = images.next().unwrap();
        assert!(images.next().is_none());
        let path = image.image.path().unwrap().to_string();
        (path, node.height, image.color.alpha() < 1.0)
    };
    let bird = "embedded://bevy_editor/assets/bevy_bird.svg".to_string();
    for (view, height) in [(FilesView::Grid, 64.0), (FilesView::List, 18.0)] {
        show(&mut app, FilesScope::Assets);
        change_files(&mut app, |files| files.view = view);
        let height = bevy_ui::px(height);
        let scene = (bird.clone(), height, false);
        assert_eq!(image(&mut app, "room.bsn"), scene);
        assert_eq!(
            image(&mut app, "wind.sky"),
            ("sky.png".into(), height, false)
        );
        show(&mut app, FilesScope::Project);
        assert_eq!(image(&mut app, "room.bsn"), scene);
        change_files(&mut app, |files| files.open_folder("/"));
        assert_eq!(image(&mut app, "/draft.bsn"), (bird.clone(), height, true));
        change_files(&mut app, |files| files.open_folder(""));
    }
}

#[test]
fn a_type_can_have_an_icon() {
    let folder = TestFolder::new(&["assets/wind.ogg", "assets/notes.md", "assets/a.rock"]);
    let mut app = project_app(&folder, |app| {
        app.register_file_type(
            "rock",
            FileType::new("Rock", ["rock"]).with_icon("rock.png"),
        );
    });
    for view in [FilesView::Grid, FilesView::List] {
        change_files(&mut app, |files| files.view = view);
        let icon = |app: &mut App, path: &str| {
            let tile = tile(app, path);
            let world = app.world();
            let mut parts = crate::tests::descendants(world, tile).into_iter();
            parts.find_map(|part| {
                let svg = world.get::<SvgIcon>(part).and_then(|icon| icon.svg.path());
                let image = world.get::<ImageNode>(part);
                let image = image.and_then(|image| image.image.path());
                svg.or(image).map(ToString::to_string)
            })
        };
        let sound = icons::AUDIO_SOURCE.to_string();
        assert_eq!(icon(&mut app, "wind.ogg"), Some(sound));
        assert_eq!(icon(&mut app, "a.rock"), Some("rock.png".to_string()));
        assert_eq!(icon(&mut app, "notes.md"), None);
    }
}

#[test]
fn the_filter_button_is_named_after_the_chosen_types() {
    let folder = TestFolder::new(&["assets/wind.ogg"]);
    let mut app = project_app(&folder, |_| {});
    let name = |app: &mut App| {
        app.update();
        let mut buttons = app
            .world_mut()
            .query_filtered::<&AccessibleLabel, With<TypeMenuButton>>();
        buttons.single(app.world()).unwrap().0.to_string()
    };
    assert_eq!(name(&mut app), "All Types");
    for (key, shown) in [(FileTypes::AUDIO, "Audio"), (FileTypes::IMAGE, "2 Types")] {
        change_files(&mut app, |files| {
            files.shown_types.insert(key.to_string());
        });
        assert_eq!(name(&mut app), shown);
    }
}

#[test]
fn the_guide_along_the_open_folder_is_marked() {
    let folder = TestFolder::new(&["assets/a/b/x.md", "assets/a/c/x.md", "assets/d/x.md"]);
    let mut app = project_app(&folder, |_| {});
    change_files(&mut app, |files| {
        files.expanded.extend(["".to_string(), "a".to_string()]);
        files.open_folder("a/b");
    });
    app.update();
    let guides = app
        .world()
        .resource::<ShownFiles>()
        .folders
        .iter()
        .map(|folder| (folder.name_and_depth().0, folder.guides().to_vec()));
    assert_eq!(
        guides.collect::<Vec<_>>(),
        [
            ("assets".to_string(), vec![]),
            ("a".to_string(), vec![false]),
            ("b".to_string(), vec![false, true]),
            ("c".to_string(), vec![false, true]),
            ("d".to_string(), vec![false]),
        ]
    );
}
