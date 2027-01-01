use alloc::{
    format,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use core::{
    future::poll_fn,
    mem::take,
    sync::atomic::Ordering,
    task::{Context, Poll, Waker},
    time::Duration,
};
use std::{
    io::{Read, Write},
    net::TcpStream,
    sync::Mutex,
    thread::{self, JoinHandle},
    time::Instant,
};

use base64::{prelude::BASE64_STANDARD, Engine};
use bevy_app::{App, AppExit, Update};
use bevy_asset::{io::Reader, AssetApp, AssetLoader, AssetPlugin, LoadContext, RenderAssetUsages};
use bevy_camera::{visibility::RenderLayers, Camera, RenderTarget};
use bevy_dev_tools::infinite_grid::InfiniteGrid;
use bevy_ecs::{message::Messages, prelude::*};
use bevy_gizmos::transform_gizmo::{ShowTransformGizmo, TransformGizmoAxis};
use bevy_image::Image;
use bevy_input::keyboard::{Key, KeyCode};
use bevy_input_focus::InputFocus;
use bevy_inspector::InspectorHidden;
use bevy_math::{Vec2, Vec3};
use bevy_operations::prelude::*;
use bevy_picking::pointer::{PointerAction, PointerButton};
use bevy_reflect::prelude::*;
use bevy_render::{
    render_resource::{Extent3d, TextureDimension, TextureFormat},
    view::screenshot::{Screenshot, ScreenshotCaptured},
};
use bevy_scene_document::{open_scene, scene_text, SceneHistory, SceneNode};
use bevy_text::EditableText;
use bevy_transform::components::Transform;
use bevy_ui_widgets::ModalDialog;
use bevy_window::{PrimaryWindow, WindowRef};
use bevy_world_serialization::{WorldAsset, WorldAssetRoot};
use serde_json::{json, Value};

use super::{guard::Guard, picture::Picture, *};
use crate::{
    activate_document,
    files::tests::TestFolder,
    pipelines::WaitingPipelines,
    scene::{active_scene, select_entities, selected_entities, write_dragged_transforms},
    tests::key_on_focus,
    viewport::tests::{
        app_of, hold_handles, point, release_handles, select, selected, selection::screen,
        viewport_camera, AfterDrag, MOVE,
    },
    viewport::ShowMarkers,
    DocumentSave, EditorDocument, EditorScenePlugin, ProjectFilesPlugin, RenameEntity, ShowHidden,
};

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
struct Lamp {
    power: f32,
    label: String,
}

const ROOM: &str = "#Room
Transform
Children [
    #Lamp
    Lamp { power: 0.5 }
    --
    #Shelf
    Transform
    Children [
        #Book
        --
        #Book
    ]
]
";

/// Keeps the models from being loaded until it is opened.
#[derive(Default)]
struct Gate {
    is_open: bool,
    waiting: Vec<Waker>,
}

fn open_gate(gate: &Mutex<Gate>) {
    let mut gate = gate.lock().unwrap();
    gate.is_open = true;
    gate.waiting.drain(..).for_each(Waker::wake);
}

#[derive(Clone, Default, TypePath)]
struct ModelLoader(Arc<Mutex<Gate>>);

impl AssetLoader for ModelLoader {
    type Asset = WorldAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(
        &self,
        _: &mut dyn Reader,
        _: &(),
        context: &mut LoadContext<'_>,
    ) -> Result<WorldAsset, Self::Error> {
        let is_open = |context: &mut Context<'_>| {
            let mut gate = self.0.lock().unwrap();
            if gate.is_open {
                return Poll::Ready(());
            }
            gate.waiting.push(context.waker().clone());
            Poll::Pending
        };
        poll_fn(is_open).await;
        context.add_labeled_asset("Scene0", WorldAsset::new(World::new()));
        Ok(WorldAsset::new(World::new()))
    }

    fn extensions(&self) -> &[&str] {
        &["glb"]
    }
}

struct Editor {
    app: App,
    room: Entity,
    folder: TestFolder,
    address: Option<EditorRemoteAddress>,
    gate: Arc<Mutex<Gate>>,
}

const ADDRESS: &str = "target/remote.json";

fn editor() -> Editor {
    editor_with(|_| {})
}

fn editor_with(setup: impl FnOnce(&mut App)) -> Editor {
    let folder = TestFolder::new(&["models/crate.glb", "models/barrel.glb", "notes.txt"]);
    let assets = AssetPlugin {
        file_path: folder.0.to_str().unwrap().into(),
        ..Default::default()
    };
    let loader = ModelLoader::default();
    let gate = Arc::clone(&loader.0);
    let mut app = app_of(assets, |app| {
        app.add_plugins((
            EditorScenePlugin,
            ProjectFilesPlugin::new(&folder.0),
            EditorRemotePlugin::new(folder.0.join(ADDRESS)),
        ))
        .add_systems(AfterDrag, write_dragged_transforms)
        .init_asset::<WorldAsset>()
        .register_asset_loader(loader)
        .register_type::<Name>()
        .register_type::<Children>()
        .register_type::<Lamp>()
        .register_type::<Transform>()
        .register_type::<WorldAssetRoot>();
        setup(app);
    });
    let room = open(&mut app, ROOM, "room.bsn");
    let address = read_address(&folder.0.join(ADDRESS)).ok();
    Editor {
        app,
        room,
        folder,
        gate,
        address,
    }
}

fn open(app: &mut App, text: &str, location: &str) -> Entity {
    let world = app.world_mut();
    let scene = open_scene(world, text).unwrap();
    let is_unsaved = |world: &World, scene: Entity| {
        let history = world.get::<SceneHistory>(scene);
        history.is_some_and(SceneHistory::is_unsaved)
    };
    let document = EditorDocument::new(location)
        .with_location(location)
        .with_save(is_unsaved, |_, _| DocumentSave::Saved);
    world.entity_mut(scene).insert(document);
    activate_document(world, scene);
    for _ in 0..3 {
        app.update();
    }
    scene
}

type Client = JoinHandle<(u16, String)>;

impl Editor {
    fn address(&self) -> EditorRemoteAddress {
        self.address.clone().unwrap()
    }

    /// Sends a request with these headers from another thread.
    fn post(&self, headers: &str, body: String) -> Client {
        let host = self.address().url.replace("http://", "");
        let headers = String::from(headers);
        thread::spawn(move || {
            let mut stream = TcpStream::connect(host).unwrap();
            let limit = Some(Duration::from_secs(30));
            stream.set_read_timeout(limit).unwrap();
            let length = body.len();
            let head = format!("POST / HTTP/1.0\r\nContent-Length: {length}\r\n{headers}\r\n");
            let sent = stream.write_all(head.as_bytes());
            let _ = sent.and_then(|()| stream.write_all(body.as_bytes()));
            let mut answer = Vec::new();
            let _ = stream.read_to_end(&mut answer);
            let answer = String::from_utf8(answer).unwrap();
            let status = answer.split(' ').nth(1).unwrap_or("0").parse().unwrap();
            let body = answer.split_once("\r\n\r\n").map(|(_, body)| body);
            (status, body.unwrap_or_default().to_string())
        })
    }

    fn headers(&self) -> String {
        let address = self.address();
        let host = address.url.replace("http://", "");
        format!(
            "Host: {host}\r\nAuthorization: Bearer {}\r\n",
            address.token
        )
    }

    fn start(&self, method: &str, params: Value) -> Client {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        self.post(&self.headers(), body.to_string())
    }

    fn finish(&mut self, client: Client) -> (u16, String) {
        let started = Instant::now();
        while !client.is_finished() && started.elapsed() < Duration::from_secs(30) {
            self.app.update();
            thread::sleep(Duration::from_millis(1));
        }
        client.join().unwrap()
    }

    fn finish_call(&mut self, client: Client) -> Result<Value, Value> {
        let (status, body) = self.finish(client);
        assert_eq!(status, 200, "{body}");
        let mut answer = serde_json::from_str::<Value>(&body).unwrap();
        match answer.get_mut("result") {
            Some(result) => Ok(result.take()),
            None => Err(answer["error"].take()),
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let client = self.start(method, params);
        self.finish_call(client)
    }

    fn run(&mut self, operation: &str, parameters: Value) -> Result<Value, Value> {
        let params = json!({ "operation": operation, "parameters": parameters });
        let answer = self.call("operations.run", params)?;
        Ok(answer.get("value").cloned().unwrap_or_default())
    }

    fn run_list(&mut self, operations: Value) -> Result<Value, Value> {
        self.call("operations.run_list", json!({ "operations": operations }))
    }

    fn text(&self) -> String {
        scene_text(self.app.world(), self.room).unwrap().unwrap()
    }

    fn undo_label(&self) -> Option<String> {
        let history = self.app.world().get::<SceneHistory>(self.room).unwrap();
        history.undo_label().map(ToString::to_string)
    }

    fn find(&mut self, path: &str) -> String {
        let found = self.call("editor.scene.entity", json!({ "entity": path }));
        found.unwrap()["id"].as_str().unwrap().to_string()
    }
}

fn message(error: Result<Value, Value>) -> String {
    error.unwrap_err()["message"].as_str().unwrap().to_string()
}

#[test]
fn only_a_program_with_the_token_is_answered() {
    let mut editor = editor();
    let address = editor.address();
    let host = address.url.replace("http://", "");
    let port = host.split_once(':').unwrap().1.to_string();
    let token = format!("Authorization: Bearer {}\r\n", address.token);
    let host = format!("Host: {host}\r\n");
    let body = || json!({ "jsonrpc": "2.0", "id": 1, "method": "editor.status" }).to_string();
    for (headers, expected) in [
        (format!("{host}{token}"), 200),
        (format!("Host: localhost:{port}\r\n{token}"), 200),
        (host.clone(), 401),
        (format!("{host}Authorization: Bearer 1234\r\n"), 401),
        (
            format!("{host}Authorization: Bearer {}x\r\n", address.token),
            401,
        ),
        (format!("Host: example.com:{port}\r\n{token}"), 403),
        (format!("Host: localhost\r\n{token}"), 403),
        (token.clone(), 403),
        (format!("{host}{token}Origin: http://example.com\r\n"), 403),
        (
            format!("{host}{token}Origin: http://localhost:{port}\r\n"),
            403,
        ),
        (format!("{host}{token}Origin: null\r\n"), 403),
        (format!("{host}Host: example.com:{port}\r\n{token}"), 403),
        (format!("Host: example.com:{port}\r\n{host}{token}"), 403),
        (format!("{host}{token}origin: http://example.com\r\n"), 403),
    ] {
        let client = editor.post(&headers, body());
        let (status, answer) = editor.finish(client);
        assert_eq!(status, expected, "{headers}");
        assert_eq!(answer.contains("documents"), expected == 200, "{answer}");
    }

    let headers = editor.headers();
    let client = editor.post(&headers, "x".repeat(MAX_REQUEST_SIZE + 1));
    assert_eq!(editor.finish(client).0, 413);
    assert!(editor.call("editor.status", json!({})).is_ok());
}

#[test]
fn the_address_is_private_and_removed_at_exit() {
    let mut editor = editor();
    let file = editor.folder.0.join(ADDRESS);
    assert!(editor.address().url.starts_with("http://127.0.0.1:"));
    assert_eq!(editor.address().token.len(), 64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = file.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    editor.app.world_mut().write_message(AppExit::Success);
    editor.app.update();
    assert!(!file.exists());

    let editor = self::editor();
    let Editor { app, folder, .. } = editor;
    let file = folder.0.join(ADDRESS);
    assert!(file.exists());
    drop(app);
    assert!(!file.exists());
}

#[test]
fn an_address_of_another_editor_is_left_alone() {
    let mut editor = editor();
    let file = editor.folder.0.join(ADDRESS);
    let mut other = editor.address();
    other.token = "other".into();
    std::fs::write(&file, serde_json::to_string(&other).unwrap()).unwrap();
    editor.app.world_mut().write_message(AppExit::Success);
    editor.app.update();
    assert_eq!(read_address(&file).unwrap(), other);
}

#[test]
fn nothing_is_answered_while_the_setting_is_off() {
    let mut editor = editor();
    let file = editor.folder.0.join(ADDRESS);
    let settings = |editor: &mut Editor, enabled| {
        let world = editor.app.world_mut();
        world.resource_mut::<EditorRemoteSettings>().enabled = enabled;
        editor.app.update();
    };
    settings(&mut editor, false);
    assert!(!file.exists());
    let client = editor.start("editor.status", json!({}));
    assert_eq!(editor.finish(client).0, 503);
    settings(&mut editor, true);
    assert!(editor.call("editor.status", json!({})).is_ok());

    let editor = editor_with(|app| {
        app.insert_resource(EditorRemoteSettings { enabled: false });
    });
    assert!(!editor.folder.0.join(ADDRESS).exists());
    assert!(!editor.app.world().contains_resource::<Guard>());
}

#[test]
fn operations_are_listed_with_what_they_need() {
    let mut editor = editor();
    let params = json!({ "search": "scene.entity.add" });
    let listed = editor.call("operations.list", params).unwrap();
    let add = &listed["operations"][0];
    assert_eq!(add["id"], "scene.entity.add");
    assert_eq!(add["in_lists"], true);
    assert_eq!(add["available"], true);
    assert!(add["parameters"].as_array().unwrap().len() >= 2, "{add}");

    let search = |editor: &mut Editor, id: &str| {
        let listed = editor.call("operations.list", json!({ "search": id }));
        listed.unwrap()["operations"][0].take()
    };
    let undo = search(&mut editor, "scene.undo");
    assert_eq!(undo["available"], false);
    assert!(undo["reason"].is_string(), "{undo}");
    let palette = search(&mut editor, ToggleCommandPalette::ID);
    assert_eq!(palette["available"], false);
    assert!(palette["reason"]
        .as_str()
        .unwrap()
        .contains("operations.list"));
}

#[test]
fn an_operation_that_cannot_run_or_gets_wrong_parameters_says_why() {
    let mut editor = editor();
    let before = editor.text();
    for (operation, parameters, part) in [
        ("scene.undo", json!({}), "cannot run"),
        ("scene.nothing", json!({}), "scene.nothing"),
        (
            "scene.component.set",
            json!({ "entity": "/Lamp" }),
            "`component`",
        ),
        (
            "scene.entity.rename",
            json!({ "entity": 5, "name": "X" }),
            "`entity`",
        ),
        (
            "scene.entity.rename",
            json!({ "entity": "/Lamp", "title": "X" }),
            "`title`",
        ),
        (
            "scene.entity.rename",
            json!({ "entity": "/Lamp" }),
            "`name`",
        ),
        (
            "scene.entity.delete",
            json!({ "entity": "/Table" }),
            "`/Table`",
        ),
        ("scene.entity.delete", json!({ "entity": "900v0" }), "900v0"),
        ("inspector.palette.toggle", json!({}), "operations.list"),
    ] {
        let problem = message(editor.run(operation, parameters));
        assert!(problem.contains(part), "{operation}: {problem}");
        assert_eq!(editor.text(), before);
    }
    let problem = message(editor.call("operations.run", json!({ "name": "scene.undo" })));
    assert!(problem.contains("name"), "{problem}");
}

#[test]
fn a_list_is_one_step_and_its_entries_use_what_others_made() {
    let mut editor = editor();
    let before = editor.text();
    let answer = editor.run_list(json!([
        { "operation": "scene.entity.add", "as": "table",
          "parameters": { "entity": "/", "scene": "#Table\nTransform" } },
        { "operation": "scene.entity.add", "parameters": { "entity": "$table", "scene": "#Cup" } },
        { "operation": "scene.entity.rename", "parameters": { "entity": "$1", "name": "Mug" } },
        { "operation": "scene.component.set", "parameters": {
            "entity": "$table", "component": "Transform", "value": { "translation": [1, 0, 2] } } },
        { "operation": "files.place", "as": "crate",
          "parameters": { "path": "models/crate.glb", "parent": "$table" } },
        { "operation": "scene.entity.move", "parameters": { "entity": "$crate", "parent": "/Lamp" } },
    ]));
    let answer = answer.unwrap();
    let values = answer["values"].as_array().unwrap();
    assert_eq!(values.len(), 6);
    let table = values[0].as_str().unwrap().to_string();
    assert_eq!(editor.find("/Table"), table);
    assert_eq!(editor.find("/Table/Mug"), values[1].as_str().unwrap());
    assert_eq!(editor.find("/Lamp/crate"), values[4].as_str().unwrap());
    let after = editor.text();
    assert!(
        after.contains("translation: Vec3 { x: 1.0, z: 2.0 }"),
        "{after}"
    );
    assert_eq!(editor.undo_label().unwrap(), "Run 6 Operations");

    editor.run("scene.undo", json!({})).unwrap();
    assert_eq!(editor.text(), before);
    assert_eq!(editor.undo_label(), None);
    assert!(
        message(editor.run("scene.entity.delete", json!({ "entity": table }))).contains(&table)
    );

    editor.run("scene.redo", json!({})).unwrap();
    assert_eq!(editor.text(), after);
    assert_eq!(editor.find(&table), table);
    editor
        .run(
            "scene.entity.rename",
            json!({ "entity": table, "name": "Desk" }),
        )
        .unwrap();
    assert_eq!(editor.find("/Desk"), table);
}

#[test]
fn a_list_that_fails_leaves_the_scene_and_the_history_as_they_were() {
    let mut editor = editor();
    let lamp = editor.find("/Lamp").parse::<Entity>().unwrap();
    let rename = json!({ "entity": "/Lamp", "name": "Light" });
    editor.run("scene.entity.rename", rename).unwrap();
    let last = editor.undo_label();
    editor.run("scene.undo", json!({})).unwrap();
    select(&mut editor.app, lamp);
    let before = editor.text();
    let add = json!({ "operation": "scene.entity.add", "as": "new",
        "parameters": { "entity": "/", "scene": "#Table" } });
    let delete = json!({ "operation": "scene.entity.delete", "parameters": { "entity": "/Lamp" } });
    for (entry, part) in [
        (
            json!({ "operation": "scene.entity.delete", "parameters": { "entity": "/No" } }),
            "`/No`",
        ),
        (
            json!({ "operation": "scene.entity.delete", "parameters": { "entity": "$old" } }),
            "`$old`",
        ),
        (
            json!({ "operation": "scene.entity.rename",
            "parameters": { "entity": "$new", "name": "no name" } }),
            "no name",
        ),
        (
            json!({ "operation": "scene.component.set", "parameters": {
            "entity": "$new", "component": "Lamp", "value": { "size": 1 } } }),
            "`size`",
        ),
        (
            json!({ "operation": "files.place", "parameters": { "path": "../crate.glb" } }),
            "../crate.glb",
        ),
        (json!({ "operation": "scene.undo" }), "part of a list"),
        (
            json!({ "operation": "scene.entity.add", "as": "new" }),
            "`new`",
        ),
    ] {
        let error = editor.run_list(json!([add, delete, entry])).unwrap_err();
        let problem = error["message"].as_str().unwrap();
        assert!(problem.starts_with("Entry 2, "), "{problem}");
        assert!(problem.contains(part), "{problem}");
        assert_eq!(error["data"]["entry"], 2);
        assert_eq!(editor.text(), before);
        assert_eq!(editor.undo_label(), None);
        assert_eq!(selected(&editor.app), Some(lamp));
    }
    editor.run("scene.redo", json!({})).unwrap();
    assert_eq!(editor.undo_label(), last);
}

#[test]
fn an_ambiguous_path_lists_the_candidates() {
    let mut editor = editor();
    let error = editor
        .call("editor.scene.entity", json!({ "entity": "/Shelf/Book" }))
        .unwrap_err();
    let candidates = error["data"]["candidates"].as_array().unwrap().clone();
    assert_eq!(candidates.len(), 2);
    for candidate in &candidates {
        let id = candidate["id"].as_str().unwrap();
        assert!(error["message"].as_str().unwrap().contains(id));
        assert_eq!(candidate["path"], "/Shelf/Book");
        assert_eq!(editor.find(id), id);
    }
    let parameters = json!({ "entity": "Shelf/Book" });
    let problem = message(editor.run("scene.entity.delete", parameters));
    assert!(problem.contains("more than one"), "{problem}");
}

#[test]
fn a_scene_is_read_in_short_and_an_entity_in_full() {
    let mut editor = editor();
    let read = editor
        .call("editor.scene.tree", json!({ "depth": 1 }))
        .unwrap();
    let tree = &read["tree"];
    assert_eq!(read["location"], "room.bsn");
    assert_eq!(tree["name"], "Room");
    assert_eq!(tree["components"], json!(["Transform"]));
    assert_eq!(tree["children"][0]["name"], "Lamp");
    assert_eq!(tree["children"][1]["children_left_out"], 2);
    let params = json!({ "entity": "/Shelf" });
    let read = editor.call("editor.scene.tree", params).unwrap();
    assert_eq!(read["tree"]["children"][1]["name"], "Book");

    let lamp = editor
        .call("editor.scene.entity", json!({ "entity": "Lamp" }))
        .unwrap();
    assert_eq!(lamp["path"], "/Lamp");
    let component = &lamp["components"][0];
    assert_eq!(component["type"], Lamp::type_path());
    assert_eq!(component["value"], json!({ "power": 0.5, "label": "" }));
    assert_eq!(component["from"], json!({ "power": "written" }));

    let text = editor.call("editor.scene.text", json!({})).unwrap();
    assert_eq!(text["text"], editor.text());
    let files = json!({ "search": "CRATE" });
    let files = editor.call("editor.assets", files).unwrap();
    assert_eq!(files["found"], 1);
    assert_eq!(files["files"][0]["path"], "models/crate.glb");
    assert_eq!(files["files"][0]["placeable"], true);

    let types = editor
        .call("editor.types", json!({ "search": "lamp" }))
        .unwrap();
    assert_eq!(types["types"][0]["type"], Lamp::type_path());
    let lamp = editor
        .call("editor.types", json!({ "type": "Lamp" }))
        .unwrap();
    assert_eq!(lamp["fields"][0], json!({ "name": "power", "type": "f32" }));
    assert_eq!(lamp["default"], json!({ "power": 0.0, "label": "" }));

    let parameters = json!({ "entity": "/Lamp", "scene": "game::Missing" });
    editor.run("scene.entity.add", parameters).unwrap();
    let problems = editor.call("editor.problems", json!({})).unwrap();
    let problems = problems["problems"].as_array().unwrap().clone();
    let is_listed = |problem: &Value| {
        problem["kind"] == "scene" && problem["message"].as_str().unwrap().contains("Missing")
    };
    assert!(problems.iter().any(is_listed), "{problems:?}");
}

#[test]
fn two_callers_at_once_both_get_their_answers() {
    let mut editor = editor();
    let add = |name: &str| {
        let parameters = json!({ "entity": "/", "scene": format!("#{name}") });
        json!({ "operation": "scene.entity.add", "parameters": parameters })
    };
    let first = editor.start("operations.run", add("First"));
    let second = editor.start(
        "operations.run_list",
        json!({ "operations": [add("Second")] }),
    );
    let first = editor.finish_call(first).unwrap()["value"].take();
    let second = editor.finish_call(second).unwrap()["values"][0].take();
    assert_eq!(editor.find("/First"), first);
    assert_eq!(editor.find("/Second"), second);
}

#[test]
fn a_request_does_not_disturb_a_drag_or_a_text_field() {
    let mut editor = editor();
    let shelf = editor.find("/Shelf").parse::<Entity>().unwrap();
    select(&mut editor.app, shelf);
    hold_handles(&mut editor.app, TransformGizmoAxis::X, |at| {
        at.translation.x += 1.0;
    });
    let add = json!({ "operation": "scene.entity.add", "parameters": { "scene": "#Table" } });
    let world = editor.app.world_mut();
    let list = json!({ "operations": [add] });
    let undo = json!({ "operation": "scene.undo" });
    for answer in [
        run::run_operation(In(Some(add.clone())), world),
        run::run_list(In(Some(list)), world),
        run::run_operation(In(Some(undo)), world),
    ] {
        let problem = answer.unwrap_err().message;
        assert!(problem.contains("dragging"), "{problem}");
    }
    let status = read::status(In(None), world).unwrap();
    assert_eq!(status["dragging"], true);
    release_handles(&mut editor.app);
    assert!(editor.text().contains("x: 1.0"), "{}", editor.text());

    let world = editor.app.world_mut();
    let args = OperationArgs::new().with("entity", shelf);
    world.run_operation_with::<RenameEntity>(args).unwrap();
    editor.app.update();
    let input = editor.app.world().resource::<InputFocus>().get().unwrap();
    let draft = EditableText::new("Rack");
    editor.app.world_mut().entity_mut(input).insert(draft);
    editor.call("operations.run", add).unwrap();
    let parameters = json!({ "entity": "/Lamp", "component": "Lamp", "value": { "power": 2 } });
    editor.run("scene.component.set", parameters).unwrap();
    let status = editor.call("editor.status", json!({})).unwrap();
    assert_eq!(status["dialog"], true);
    let world = editor.app.world();
    assert_eq!(world.resource::<InputFocus>().get(), Some(input));
    key_on_focus(&mut editor.app, KeyCode::Enter, Key::Enter);
    assert!(editor.text().contains("#Rack"), "{}", editor.text());
    assert_eq!(selected(&editor.app), Some(shelf));
}

#[test]
fn a_scene_that_was_closed_is_no_longer_found() {
    let mut editor = editor();
    let lamp = editor.find("/Lamp");
    let hall = open(&mut editor.app, "#Hall\nChildren [ #Lamp ]\n", "hall.bsn");
    assert_ne!(editor.find("/Lamp"), lamp);
    assert_eq!(editor.find(&lamp), lamp);
    let params = json!({ "document": "room.bsn", "entity": "/Lamp" });
    let read = editor.call("editor.scene.entity", params).unwrap();
    assert_eq!(read["id"], lamp);
    let problem = message(editor.run("scene.entity.delete", json!({ "entity": lamp })));
    assert!(problem.contains("room.bsn"), "{problem}");

    editor
        .run("document.show", json!({ "document": "room.bsn" }))
        .unwrap();
    editor
        .run("scene.entity.delete", json!({ "entity": lamp }))
        .unwrap();
    let room = json!({ "document": "room.bsn" });
    let problem = message(editor.run("document.close", room));
    assert!(problem.contains("`discard`"), "{problem}");
    assert!(editor.app.world().get_entity(editor.room).is_ok());
    let room = json!({ "document": "room.bsn", "discard": true });
    editor.run("document.close", room).unwrap();
    assert!(message(editor.call("editor.scene.tree", json!({ "entity": lamp }))).contains(&lamp));
    let room = json!({ "document": "room.bsn" });
    assert!(message(editor.call("editor.scene.tree", room)).contains("room.bsn"));

    let hall = json!({ "document": hall });
    editor.run("document.close", hall).unwrap();
    assert_eq!(active_scene(editor.app.world()), None);
    let problem = message(editor.call("editor.scene.tree", json!({})));
    assert_eq!(problem, "No scene is open");
    let problem = message(editor.run_list(json!([])));
    assert_eq!(problem, "No scene is open");
}

struct Ask;

impl Operation for Ask {
    const ID: &'static str = "test.ask";
    const LABEL: &'static str = "Ask";
    const PARAMETERS: &'static [OperationParam] =
        &[OperationParam::new::<bool>("sure", "Whether it is right").optional()];

    fn system() -> OperationSystem {
        fn ask(_: InRef<OperationArgs>, world: &mut World) -> OperationOutcome {
            world.spawn(ModalDialog);
            OperationOutcome::Finished
        }
        OperationSystem::new(ask)
    }
}

#[test]
fn an_operation_that_asks_a_person_is_an_error() {
    let mut editor = editor_with(|app| {
        app.register_operation::<Ask>();
    });
    let problem = message(editor.run("test.ask", json!({})));
    assert!(problem.contains("`sure`"), "{problem}");
    let mut dialogs = editor.app.world_mut().query::<&ModalDialog>();
    assert_eq!(dialogs.iter(editor.app.world()).count(), 0);
}

#[test]
fn the_end_of_the_program_is_answered_first() {
    let mut editor = editor();
    let rename = json!({ "entity": "/Lamp", "name": "Light" });
    editor.run("scene.entity.rename", rename).unwrap();
    let problem = message(editor.run("editor.quit", json!({})));
    assert!(problem.contains("`discard`"), "{problem}");
    editor
        .run("editor.quit", json!({ "discard": true }))
        .unwrap();
    let started = Instant::now();
    while editor
        .app
        .world()
        .resource::<Messages<AppExit>>()
        .is_empty()
    {
        assert!(started.elapsed() < Duration::from_secs(5));
        editor.app.update();
    }
}

fn draw_pictures(added: Query<Entity, Added<Screenshot>>, mut commands: Commands) {
    for entity in &added {
        let size = Extent3d {
            width: 4,
            height: 2,
            ..Default::default()
        };
        let image = Image::new_fill(
            size,
            TextureDimension::D2,
            &[10, 20, 30, 255],
            TextureFormat::Bgra8UnormSrgb,
            RenderAssetUsages::default(),
        );
        commands.trigger(ScreenshotCaptured { entity, image });
    }
}

fn drawn_editor() -> Editor {
    editor_with(|app| {
        app.init_resource::<WaitingPipelines>()
            .add_systems(Update, draw_pictures);
    })
}

#[test]
fn a_picture_waits_for_what_is_loading() {
    let mut editor = drawn_editor();
    let camera = viewport_camera(&mut editor.app);
    let place = *editor.app.world().get::<Transform>(camera).unwrap();
    let before = editor.text();
    for file in ["models/crate.glb", "models/barrel.glb"] {
        editor.run("files.place", json!({ "path": file })).unwrap();
    }
    editor.run("scene.undo", json!({})).unwrap();
    let placed = editor.text();
    assert_ne!(placed, before);

    let params = json!({ "size": [4, 2], "wait": 0, "position": [0, 5, 9], "target": [0, 0, 0],
        "grid": true });
    let picture = editor.call("editor.picture", params).unwrap();
    assert_eq!(picture["complete"], false);
    let loading = picture["still_loading"].as_array().unwrap();
    assert!(
        loading[0].as_str().unwrap().contains("models/crate.glb"),
        "{loading:?}"
    );
    let png = BASE64_STANDARD
        .decode(picture["png"].as_str().unwrap())
        .unwrap();
    let png = image::load_from_memory(&png).unwrap().to_rgb8();
    assert_eq!((png.width(), png.height()), (4, 2));
    assert_eq!(png.get_pixel(0, 0).0, [30, 20, 10]);

    let client = editor.start("editor.picture", json!({ "wait": 20 }));
    for _ in 0..20 {
        editor.app.update();
        thread::sleep(Duration::from_millis(2));
    }
    assert!(!client.is_finished());
    open_gate(&editor.gate);
    let picture = editor.finish_call(client).unwrap();
    assert_eq!(picture["complete"], true);
    assert_eq!(picture["still_loading"], json!([]));
    assert_eq!(picture["failed"], json!({}));

    let world = editor.app.world_mut();
    assert_eq!(world.query::<&Picture>().iter(world).count(), 0);
    assert_eq!(world.query::<&Screenshot>().iter(world).count(), 0);
    assert_eq!(*world.get::<Transform>(camera).unwrap(), place);
    assert_eq!(editor.text(), placed);
}

#[test]
fn a_picture_of_the_window_shows_the_main_window() {
    let mut editor = drawn_editor();
    let problem = message(editor.call("editor.window.picture", json!({ "size": [4, 2] })));
    assert!(problem.contains("size"), "{problem}");
    let problem = message(editor.call("editor.window.picture", json!({ "wait": 1000 })));
    assert!(problem.contains("`wait`"), "{problem}");

    let world = editor.app.world_mut();
    let mut windows = world.query_filtered::<Entity, With<PrimaryWindow>>();
    let window = windows.single(world).unwrap();
    #[derive(Resource, Default)]
    struct Drawn(Vec<Option<Entity>>);
    world.init_resource::<Drawn>();
    world.add_observer(
        |added: On<Add<Screenshot>>, shots: Query<&Screenshot>, mut drawn: ResMut<Drawn>| {
            let target = &shots.get(added.entity).unwrap().0;
            drawn.0.push(match target {
                RenderTarget::Window(WindowRef::Entity(window)) => Some(*window),
                _ => None,
            });
        },
    );
    let picture = editor.call("editor.window.picture", json!({})).unwrap();
    assert_eq!(editor.app.world().resource::<Drawn>().0, [Some(window)]);
    assert_eq!(
        (&picture["width"], &picture["height"]),
        (&json!(4), &json!(2))
    );
    assert_eq!(picture["complete"], true);
    assert!(picture["png"].is_string());
    assert_eq!(pictures(&mut editor), 0);

    editor
        .app
        .world_mut()
        .entity_mut(window)
        .remove::<PrimaryWindow>();
    let problem = message(editor.call("editor.window.picture", json!({})));
    assert!(problem.contains("no window"), "{problem}");
}

#[test]
fn a_picture_shows_only_the_parts_of_the_editor_that_it_asks_for() {
    let mut editor = drawn_editor();
    let waiting = editor.app.world().resource::<WaitingPipelines>().clone();
    waiting.0.store(1, Ordering::Relaxed);
    let mut shown = |params: Value| {
        let client = editor.start("editor.picture", params);
        let started = Instant::now();
        loop {
            editor.app.update();
            let world = editor.app.world_mut();
            let mut pictures = world.query_filtered::<&RenderLayers, With<Picture>>();
            let layers = pictures.iter(world).next().cloned();
            let mut marked = world.query_filtered::<(), With<ShowMarkers>>();
            let has_markers = marked.iter(world).next().is_some();
            let mut with_handles =
                world.query_filtered::<Has<ShowTransformGizmo>, (With<Picture>, With<Camera>)>();
            let has_handles = with_handles.iter(world).any(|has_handles| has_handles);
            let mut grids = world.query::<(&InfiniteGrid, &RenderLayers)>();
            let grids = grids.iter(world).map(|(_, layers)| layers.clone());
            let grids = grids.collect::<Vec<_>>();
            let Some(layers) = layers else {
                assert!(started.elapsed() < Duration::from_secs(20));
                continue;
            };
            assert!(layers.intersects(&RenderLayers::default()));
            waiting.0.store(0, Ordering::Relaxed);
            editor.finish_call(client).unwrap();
            waiting.0.store(1, Ordering::Relaxed);
            let has_outlines =
                layers.intersects(&RenderLayers::layer(crate::viewport::OUTLINE_LAYER));
            let grids = grids.iter().filter(|grid| grid.intersects(&layers));
            return (grids.count(), has_outlines, has_markers, has_handles);
        }
    };
    assert_eq!(shown(json!({})), (0, false, false, false));
    assert_eq!(shown(json!({ "grid": true })), (1, false, false, false));
    assert_eq!(shown(json!({ "outlines": true })), (0, true, false, false));
    assert_eq!(shown(json!({ "markers": true })), (0, false, true, false));
    assert_eq!(shown(json!({ "handles": true })), (0, false, false, true));
}

#[test]
fn a_picture_shows_what_is_hidden_in_the_editor_unless_asked_otherwise() {
    #[derive(Resource, Default)]
    struct Shown(usize);

    let mut editor = drawn_editor();
    editor
        .app
        .init_resource::<Shown>()
        .add_observer(|_: On<Add<ShowHidden>>, mut shown: ResMut<Shown>| shown.0 += 1);
    let shown = |editor: &mut Editor, params: Value| {
        editor.call("editor.picture", params).unwrap();
        let world = editor.app.world_mut();
        let mut left = world.query_filtered::<(), With<ShowHidden>>();
        assert_eq!(left.iter(world).count(), 0);
        take(&mut world.resource_mut::<Shown>().0)
    };
    assert_eq!(shown(&mut editor, json!({})), 0);
    let world = editor.app.world_mut();
    let mut nodes = world.query_filtered::<Entity, (With<SceneNode>, With<ChildOf>)>();
    let entity = nodes.iter(world).next().unwrap();
    world.entity_mut(entity).insert(InspectorHidden);
    assert_eq!(shown(&mut editor, json!({})), 1);
    assert_eq!(shown(&mut editor, json!({ "wait": 0 })), 1);
    let left_out = json!({ "leave_out_hidden": true });
    assert_eq!(shown(&mut editor, left_out), 0);
}

#[test]
fn a_picture_names_the_models_that_do_not_exist() {
    let mut editor = drawn_editor();
    let text = "#Gone\nTransform\nWorldAssetRoot(\"models/gone.glb#Scene0\")";
    let parameters = json!({ "entity": "/", "scene": text });
    editor.run("scene.entity.add", parameters).unwrap();
    let picture = editor
        .call("editor.picture", json!({ "size": [4, 2] }))
        .unwrap();
    let failed = picture["failed"].as_object().unwrap();
    assert!(
        failed.keys().any(|path| path.contains("models/gone.glb")),
        "{failed:?}"
    );
    assert_eq!(picture["complete"], false);
    assert_eq!(picture["still_loading"], json!([]));
}

#[test]
fn a_picture_that_cannot_be_taken_is_an_error() {
    let mut editor = drawn_editor();
    for (params, part) in [
        (json!({ "size": [0, 5] }), "`size`"),
        (json!({ "size": [5000, 5] }), "`size`"),
        (json!({ "wait": 1000 }), "`wait`"),
        (json!({ "position": [0, 1, 0] }), "`target`"),
        (
            json!({ "position": [0, 1, 0], "target": [0, 1, 0] }),
            "same point",
        ),
        (json!({ "shadows": true }), "shadows"),
    ] {
        let problem = message(editor.call("editor.picture", params));
        assert!(problem.contains(part), "{problem}");
    }
    let world = editor.app.world_mut();
    let waiting = world.remove_resource::<WaitingPipelines>().unwrap();
    let problem = message(editor.call("editor.picture", json!({})));
    assert!(problem.contains("no renderer"), "{problem}");

    waiting.0.store(1, Ordering::Relaxed);
    editor.app.insert_resource(waiting);
    let client = editor.start("editor.picture", json!({ "wait": 0.1 }));
    assert!(editor.finish_call(client).is_ok());
}

#[test]
fn nothing_runs_while_the_handles_are_dragged() {
    let mut editor = editor();
    let hall = open(&mut editor.app, "#Hall\n", "hall.bsn");
    activate_document(editor.app.world_mut(), editor.room);
    let shelf = editor.find("/Shelf").parse::<Entity>().unwrap();
    select(&mut editor.app, shelf);
    let handle = screen(&mut editor.app, Vec3::Y * 0.4);
    let button = PointerButton::Primary;
    let drag_to = |editor: &mut Editor, up: f32, action: PointerAction| {
        point(&mut editor.app, handle - Vec2::new(0.0, up), action);
    };
    drag_to(&mut editor, 0.0, MOVE);
    editor.app.update();
    drag_to(&mut editor, 0.0, PointerAction::Press(button));
    drag_to(&mut editor, 30.0, MOVE);
    let status = editor.call("editor.status", json!({})).unwrap();
    assert_eq!(status["dragging"], true);
    let dragged = editor.text();

    let add = json!({ "operation": "scene.entity.add", "parameters": { "scene": "#Table" } });
    let problem = message(editor.run_list(json!([add])));
    assert!(problem.contains("dragging"), "{problem}");
    for (operation, parameters) in [
        ("scene.entity.add", json!({ "scene": "#Table" })),
        ("scene.undo", json!({})),
        ("document.show", json!({ "document": hall })),
        ("document.save", json!({})),
        ("document.close", json!({ "discard": true })),
        ("editor.quit", json!({ "discard": true })),
    ] {
        let answer = editor.run(operation, parameters);
        assert!(answer.is_err(), "{operation} ran: {answer:?}");
        let problem = message(answer);
        assert!(problem.contains("dragging"), "{operation}: {problem}");
    }
    assert_eq!(editor.text(), dragged);
    let status = editor.call("editor.status", json!({})).unwrap();
    assert_eq!(status["dragging"], true);

    drag_to(&mut editor, 60.0, MOVE);
    drag_to(&mut editor, 60.0, PointerAction::Release(button));
    editor.app.update();
    assert_eq!(active_scene(editor.app.world()), Some(editor.room));
    assert_ne!(editor.text(), dragged);
    assert_eq!(editor.undo_label().unwrap(), "Move Shelf");
    editor.run("scene.undo", json!({})).unwrap();
    assert_eq!(editor.undo_label(), None);
}

#[test]
fn a_server_of_the_app_does_not_answer_for_the_editor() {
    let mut editor = editor_with(|app| {
        app.add_plugins(
            RemoteHttpPlugin::default()
                .with_port(0)
                .with_render_port(None),
        );
    });
    assert_eq!(editor.address, None);
    let port = editor
        .app
        .world()
        .resource::<bevy_remote::http::HostPort>()
        .0;
    editor.address = Some(EditorRemoteAddress {
        url: format!("http://127.0.0.1:{port}"),
        token: String::new(),
        process: 0,
    });
    for method in ["editor.status", "operations.list"] {
        let problem = message(editor.call(method, json!({})));
        assert!(problem.contains(method), "{problem}");
    }
}

fn pictures(editor: &mut Editor) -> usize {
    let world = editor.app.world_mut();
    let mut pictures = world.query_filtered::<(), Or<(With<Picture>, With<Screenshot>)>>();
    let count = pictures.iter(world).count();
    let mut grids = world.query_filtered::<&Name, With<InfiniteGrid>>();
    let grids = grids
        .iter(world)
        .filter(|name| name.as_str() == "Picture Grid");
    count + grids.count()
}

fn wait_for_picture(editor: &mut Editor) {
    let started = Instant::now();
    while pictures(editor) == 0 {
        assert!(started.elapsed() < Duration::from_secs(20));
        editor.app.update();
    }
}

#[test]
fn a_picture_for_a_client_that_hung_up_is_not_taken() {
    let mut editor = drawn_editor();
    let waiting = editor.app.world().resource::<WaitingPipelines>().clone();
    waiting.0.store(1, Ordering::Relaxed);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "editor.picture",
        "params": { "wait": 60, "grid": true } })
    .to_string();
    let address = editor.address().url.replace("http://", "");
    let mut stream = TcpStream::connect(address).unwrap();
    let length = body.len();
    let headers = editor.headers();
    let request = format!("POST / HTTP/1.1\r\nContent-Length: {length}\r\n{headers}\r\n{body}");
    stream.write_all(request.as_bytes()).unwrap();
    wait_for_picture(&mut editor);
    drop(stream);
    let started = Instant::now();
    while pictures(&mut editor) > 0 {
        assert!(started.elapsed() < Duration::from_secs(5));
        editor.app.update();
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_picture_of_a_scene_that_is_no_longer_shown_is_an_error() {
    let mut editor = drawn_editor();
    let hall = open(&mut editor.app, "#Hall\n", "hall.bsn");
    let waiting = editor.app.world().resource::<WaitingPipelines>().clone();
    waiting.0.store(1, Ordering::Relaxed);
    for (operation, document) in [("document.show", editor.room), ("document.close", hall)] {
        let client = editor.start("editor.picture", json!({ "wait": 20, "grid": true }));
        wait_for_picture(&mut editor);
        editor
            .run(operation, json!({ "document": document }))
            .unwrap();
        editor.app.update();
        waiting.0.store(0, Ordering::Relaxed);
        let answer = editor.finish_call(client);
        waiting.0.store(1, Ordering::Relaxed);
        assert!(message(answer).contains("scene"));
        assert_eq!(pictures(&mut editor), 0);
        activate_document(editor.app.world_mut(), hall);
    }
}

#[test]
fn numbers_that_a_scene_cannot_have_are_refused() {
    let mut editor = editor();
    let before = editor.text();
    for value in [
        json!({ "power": 1e39 }),
        json!({ "power": -1e300 }),
        json!({ "power": "1" }),
        json!({ "power": null }),
        json!({ "power": [1] }),
        json!([]),
        json!(null),
    ] {
        let parameters = json!({ "entity": "/Lamp", "component": "Lamp", "value": value });
        let answer = editor.run("scene.component.set", parameters);
        assert!(answer.is_err(), "{value}: {answer:?} {}", editor.text());
        assert_eq!(editor.text(), before);
    }
    let deep = (0..200).fold("#A".to_string(), |text, _| {
        format!("#A Children [ {text} ]")
    });
    let parameters = json!({ "entity": "/", "scene": deep });
    let problem = message(editor.run("scene.entity.add", parameters));
    assert!(problem.contains("nested"), "{problem}");
    assert_eq!(editor.text(), before);
    let deep = "[".repeat(100_000);
    let client = editor.post(&editor.headers(), deep);
    assert_eq!(editor.finish(client).0, 200);
}

#[test]
fn a_long_list_is_checked_quickly() {
    let mut editor = editor();
    let entries = (0..60_000).map(|index| {
        let operation = if index == 59_999 {
            "scene.undo"
        } else {
            "scene.entity.copy"
        };
        json!({ "operation": operation, "as": format!("n{index}") })
    });
    let params = json!({ "operations": entries.collect::<Vec<_>>() });
    let started = Instant::now();
    let world = editor.app.world_mut();
    run::run_list(In(Some(params)), world).unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_list_that_fails_keeps_the_whole_selection() {
    let mut editor = editor();
    let [lamp, shelf] = ["/Lamp", "/Shelf"].map(|path| editor.find(path).parse::<Entity>());
    let (lamp, shelf) = (lamp.unwrap(), shelf.unwrap());
    select_entities(editor.app.world_mut(), [shelf, lamp]);
    editor.app.update();
    let before = editor.text();
    for operations in [
        json!([{ "operation": "scene.entity.delete" }, { "operation": "scene.select.siblings" },
            { "operation": "scene.entity.rename", "parameters": { "name": "not a name" } }]),
        json!([{ "operation": "scene.entity.delete", "parameters": { "entity": "/Shelf" } },
            { "operation": "scene.entity.delete", "parameters": { "entity": "/Shelf" } }]),
    ] {
        editor.run_list(operations).unwrap_err();
        assert_eq!(editor.text(), before);
        let selected = selected_entities(editor.app.world()).collect::<Vec<_>>();
        assert_eq!(selected, [shelf, lamp]);
    }
}

#[test]
fn a_script_selects_entities_by_id_and_by_path() {
    let mut editor = editor();
    let lamp = editor.find("/Lamp");
    let shelf = editor.find("/Shelf");
    let before = editor.text();
    let selected = |editor: &mut Editor| {
        let status = editor.call("editor.status", json!({})).unwrap();
        let selected = status["selected"].as_array().unwrap().iter();
        let paths = selected.map(|entity| entity["path"].as_str().unwrap().to_string());
        paths.collect::<Vec<_>>()
    };
    let select = |editor: &mut Editor, entities: Value| {
        editor.run("scene.select.entities", json!({ "entities": entities }))
    };
    select(&mut editor, json!([lamp, "/Shelf"])).unwrap();
    assert_eq!(selected(&mut editor), ["/Lamp", "/Shelf"]);
    for (wrong, part) in [
        (json!(["/Lamp", "/No"]), "`/No`"),
        (json!(["/Shelf/Book"]), "more than one"),
        (json!(["$0"]), "`$0`"),
        (json!(["/Lamp", 5]), "id of an entity"),
        (json!("/Lamp"), "a list of entities"),
    ] {
        let problem = message(select(&mut editor, wrong));
        assert!(problem.contains(part), "{problem}");
        assert_eq!(selected(&mut editor), ["/Lamp", "/Shelf"]);
    }
    select(&mut editor, json!([])).unwrap();
    assert!(selected(&mut editor).is_empty());
    assert_eq!(editor.undo_label(), None);

    let add = json!({ "operation": "scene.entity.add", "as": "table",
        "parameters": { "entity": "/", "scene": "#Table" } });
    let choose = json!({ "operation": "scene.select.entities",
        "parameters": { "entities": [shelf, "$table"] } });
    let fail = json!({ "operation": "scene.entity.delete", "parameters": { "entity": "/No" } });
    editor.run_list(json!([add, choose, fail])).unwrap_err();
    assert!(selected(&mut editor).is_empty());
    assert_eq!(editor.text(), before);
    editor.run_list(json!([add, choose])).unwrap();
    assert_eq!(selected(&mut editor), ["/Shelf", "/Table"]);
    editor.run_list(json!([choose_only(&lamp)])).unwrap();
    assert_eq!(selected(&mut editor), ["/Lamp"]);
    assert_eq!(editor.undo_label().unwrap(), "Run 2 Operations");
}

fn choose_only(entity: &str) -> Value {
    json!({ "operation": "scene.select.entities", "parameters": { "entities": [entity] } })
}
