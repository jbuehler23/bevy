use alloc::collections::BTreeMap;
use bevy::{
    editor::{
        activate_document,
        scene_document::{
            children_list, edit_component, edit_scene, paste_scene_text, SceneEdit, SceneHistory,
            ScenePlace,
        },
        EditorDocuments, SaveDocument,
    },
    input_focus::InputFocus,
    inspector::{
        overlay::{
            InspectorOverlay, InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement,
        },
        InspectorSelection,
    },
    operations::OperationsPlugin,
    scene::UnresolvedEntries,
    ui_widgets::DockEdge,
};
use core::any::TypeId;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Instant,
};

use super::{output::Level, *};
use crate::{
    project_assets,
    scene::{NewScene, OpenScene, SceneFilePlugin},
    tests::{fake_game, TestFolder},
};

/// Prints the scene it is given with the ones it includes, and then does what the file `do` in its
/// folder says.
const GAME: &str = r##"
use std::{
    env, fs,
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    process, thread,
    time::Duration,
};

fn read(path: &str) -> String {
    let overlay = env::var("BEVY_ASSET_OVERLAY").map(|folder| Path::new(&folder).join(path));
    let text = overlay.ok().and_then(|file| fs::read_to_string(file).ok());
    let text = text.or_else(|| fs::read_to_string(Path::new("assets").join(path)).ok());
    text.unwrap_or_else(|| format!("{path} is missing"))
}

fn show(path: &str) {
    let text = read(path);
    println!("{path} = {}", text.split_whitespace().collect::<Vec<_>>().join(" "));
    for part in text.split(":\"").skip(1) {
        show(part.split('"').next().unwrap());
    }
}

/// Answers the time methods. It pauses itself when it finds the file `pause`.
fn answer_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let file = env::var("BEVY_LAUNCH_REMOTE").unwrap();
    fs::write(format!("{file}.new"), address).unwrap();
    fs::rename(format!("{file}.new"), file).unwrap();
    let token = format!("Bearer {}", env::var("BEVY_LAUNCH_REMOTE_TOKEN").unwrap());
    let (mut paused, mut frames) = (false, 0);
    for client in listener.incoming() {
        let mut client = client.unwrap();
        let mut request = String::new();
        while !request.ends_with('}') {
            let mut part = [0; 1024];
            let read = client.read(&mut part).unwrap();
            request.push_str(std::str::from_utf8(&part[..read]).unwrap());
        }
        assert!(request.contains(&token));
        let has = |method: &str| request.contains(&format!("\"{method}\""));
        if has("time.pause") || fs::remove_file("pause").is_ok() {
            paused = true;
        }
        if has("time.resume") {
            paused = false;
        }
        if has("time.step") {
            frames += 1;
            println!("frame {frames}");
        }
        let state = format!("{{\"paused\":{paused},\"relative_speed\":1,\"elapsed\":{frames}}}");
        let body = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{state}}}");
        let length = body.len();
        write!(client, "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{body}").unwrap();
    }
}

fn main() {
    if let Ok(path) = env::var("BEVY_SCHEMA_EXPORT") {
        if fs::exists("slow").unwrap() {
            thread::sleep(Duration::from_secs(60));
        }
        fs::write(path, "{\"$id\": \"x\"}").unwrap();
        return;
    }
    println!("version 1, process {}", process::id());
    match env::var("BEVY_LAUNCH_SCENE") {
        Ok(scene) => show(&scene),
        Err(_) => println!("no scene"),
    }
    let task = fs::read_to_string("do").unwrap_or_default();
    match task.as_str() {
        "end" => {}
        "panic" => panic!("the lamp is broken"),
        "abort" => process::abort(),
        "exit" => process::exit(3),
        "remote" => answer_requests(),
        "child" => {
            let child = process::Command::new("sleep").arg("60").spawn().unwrap();
            println!("child {}", child.id());
            thread::sleep(Duration::from_secs(60));
        }
        _ => thread::sleep(Duration::from_secs(60)),
    }
}
"##;

const LIMIT: Duration = Duration::from_secs(60);

struct Editor {
    app: App,
    folder: TestFolder,
    project: Project,
}

fn editor(task: &str) -> Editor {
    editor_with(task, |_| {})
}

fn editor_with(task: &str, change: impl FnOnce(&TestFolder)) -> Editor {
    let folder = TestFolder::new();
    let mut project = fake_game(&folder, GAME);
    folder
        .write("game/do", task)
        .write(
            "game/assets/room.bsn",
            "#Room\nTransform\nChildren [\n    :\"parts/lamp.bsn\"\n]\n",
        )
        .write("game/assets/parts/lamp.bsn", "#Lamp\nTransform\n");
    change(&folder);
    let target = project.target.clone();
    project = Project::open(&project.folder).unwrap();
    project.target = target;
    let panel = |title| {
        InspectorPanel::new(
            title,
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            || bsn! { Node },
        )
    };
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
        .register_inspector_panel(PROBLEMS_PANEL, panel("Problems"))
        .init_resource::<InspectorSelection>()
        .init_resource::<InputFocus>()
        .insert_resource(project.clone())
        .add_plugins(PlayPlugin)
        .insert_resource(Worker::start(project.clone()))
        .insert_resource(Patience(Duration::from_secs(4)))
        .add_plugins(crate::types::read_reports_plugin);
    app.world_mut().spawn((Node::default(), InspectorOverlay));
    app.finish();
    app.cleanup();
    app.update();
    app.world_mut()
        .resource_mut::<InspectorPanels>()
        .set_open(PROBLEMS_PANEL, false);
    Editor {
        app,
        folder,
        project,
    }
}

impl Editor {
    fn wait(&mut self, what: &str, is_done: impl Fn(&World) -> bool) {
        let started = Instant::now();
        while !is_done(self.app.world()) {
            assert!(started.elapsed() < LIMIT, "{what}: {:?}", self.state());
            self.app.update();
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_for(&mut self, state: PlayState) {
        let what = format!("waiting for {state:?}");
        self.wait(&what, |world| world.resource::<Play>().state == state);
    }

    fn wait_for_text(&mut self, text: &str) {
        self.wait(text, |world| {
            let lines = world.resource::<Play>().output.lines();
            lines.kept.iter().any(|line| line.text.contains(text))
        });
    }

    fn wait_for_types(&mut self) {
        self.wait("types", |world| {
            world.resource::<ProjectTypes>().revision > 0
        });
    }

    fn state(&self) -> PlayState {
        self.app.world().resource::<Play>().state
    }

    fn play(&mut self) {
        self.app.world_mut().run_operation::<PlayGame>().unwrap();
    }

    fn stop(&mut self) {
        self.app.world_mut().run_operation::<StopGame>().unwrap();
    }

    fn open(&mut self, path: &str) -> Entity {
        let world = self.app.world_mut();
        world
            .run_operation_with::<OpenScene>(OpenScene::args(path))
            .unwrap();
        self.app.update();
        active_scene(self.app.world()).unwrap()
    }

    fn move_to(&mut self, scene: Entity, x: f32) {
        let step = SceneEdit::new("Move");
        edit_scene(self.app.world_mut(), scene, step, |world| {
            edit_component(world, scene, TypeId::of::<Transform>(), |value| {
                value.downcast_mut::<Transform>().unwrap().translation.x = x;
            })
        })
        .unwrap();
    }

    /// The line of the output that starts with `start`.
    fn line(&self, start: &str) -> Option<String> {
        let lines = self.app.world().resource::<Play>().output.lines();
        let line = lines.kept.iter().find(|line| line.text.starts_with(start));
        line.map(|line| line.text.to_string())
    }

    fn game_id(&self) -> u32 {
        let play = self.app.world().resource::<Play>();
        play.game.as_ref().unwrap().id
    }

    fn game_problem(&self) -> Option<Problem> {
        self.app.world().resource::<GameProblem>().0.clone()
    }

    fn is_open(&self, panel: &str) -> bool {
        self.app
            .world()
            .resource::<InspectorPanels>()
            .is_open(panel)
    }

    fn launch_folders(&self) -> Vec<PathBuf> {
        let files = fs::read_dir(self.project.editor_files()).unwrap();
        let files = files.map(|file| file.unwrap().path());
        files.filter(|file| file.is_dir()).collect()
    }
}

fn runs(process: u32) -> bool {
    let status = Command::new("kill")
        .args(["-0", &process.to_string()])
        .stderr(Stdio::null())
        .status();
    status.unwrap().success()
}

fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.append(&mut self::files(&path));
        } else {
            let content = fs::read(&path).unwrap();
            files.insert(path, content);
        }
    }
    files
}

#[test]
fn the_open_scene_is_played_and_stopped() {
    let mut editor = editor("");
    editor.open("room.bsn");
    editor.play();
    assert_eq!(editor.state(), PlayState::Building);
    assert!(editor.is_open(OUTPUT_PANEL));
    editor.wait_for(PlayState::Playing);
    editor.wait_for_text("parts/lamp.bsn = #Lamp Transform");
    assert!(editor.line("room.bsn = #Room").is_some());
    let world = editor.app.world_mut();
    assert!(world.run_operation::<PlayGame>().is_err());

    let game = editor.game_id();
    assert!(runs(game));
    editor.stop();
    assert_eq!(editor.state(), PlayState::Stopping);
    editor.wait_for(PlayState::Stopped);
    assert!(!runs(game));
    assert!(editor.game_problem().is_none());
    assert!(editor.line("The game was stopped").is_some());
    assert!(editor.launch_folders().is_empty());
}

#[test]
fn unsaved_changes_are_played_and_no_file_is_changed() {
    let mut editor = editor("");
    let assets = files(&editor.project.assets());
    let lamp = editor.open("parts/lamp.bsn");
    editor.move_to(lamp, 7.5);
    let room = editor.open("room.bsn");
    editor.play();
    editor.wait_for_text("parts/lamp.bsn =");
    assert!(editor
        .line("room.bsn =")
        .unwrap()
        .contains("parts/lamp.bsn"));
    assert!(editor.line("parts/lamp.bsn =").unwrap().contains("7.5"));

    editor.move_to(room, 8.5);
    editor.stop();
    editor.wait_for(PlayState::Stopped);
    editor.play();
    editor.wait_for_text("parts/lamp.bsn =");
    assert!(editor.line("room.bsn =").unwrap().contains("8.5"));

    let world = editor.app.world();
    let history = |scene| world.get::<SceneHistory>(scene).unwrap().is_unsaved();
    assert!(history(lamp) && history(room));
    let documents = world.resource::<EditorDocuments>();
    assert_eq!(documents.iter().collect::<Vec<_>>(), [lamp, room]);
    assert_eq!(documents.active(), Some(room));
    assert_eq!(files(&editor.project.assets()), assets);
}

#[test]
fn a_new_scene_is_played_without_a_file() {
    let mut editor = editor_with("", |folder| {
        folder.write("game/assets/Untitled.bsn", "#Other\nTransform\n");
    });
    editor.app.world_mut().run_operation::<NewScene>().unwrap();
    editor.play();
    editor.wait_for_text("Untitled 2.bsn = #Scene");
}

#[test]
fn the_choice_decides_what_the_game_starts_with() {
    let mut editor = editor("end");
    let choose = |editor: &mut Editor, start| {
        let args = SetPlayStart::args(start);
        let world = editor.app.world_mut();
        world.run_operation_with::<SetPlayStart>(args).is_ok()
    };
    assert!(!choose(&mut editor, PlayStart::StartScene));
    editor.open("parts/lamp.bsn");
    let world = editor.app.world_mut();
    world.run_operation::<SetStartScene>().unwrap();
    editor.open("room.bsn");
    let first_line = |editor: &mut Editor, text: &str| {
        editor.play();
        editor.wait_for(PlayState::Stopped);
        assert!(editor.line(text).is_some(), "{text}");
    };
    first_line(&mut editor, "parts/lamp.bsn =");
    assert!(choose(&mut editor, PlayStart::Game));
    first_line(&mut editor, "no scene");
    assert!(choose(&mut editor, PlayStart::OpenScene));
    first_line(&mut editor, "room.bsn =");

    assert!(choose(&mut editor, PlayStart::StartScene));
    fs::remove_file(editor.project.assets().join("parts/lamp.bsn")).unwrap();
    let scene = editor.app.world().resource::<EditorDocuments>().iter();
    let lamp = scene.collect::<Vec<_>>()[0];
    let world = editor.app.world_mut();
    activate_document(world, lamp);
    world.entity_mut(lamp).despawn();
    world.run_operation::<PlayGame>().ok();
    assert_eq!(editor.state(), PlayState::Stopped);
    let problem = editor.game_problem().unwrap();
    assert_eq!(problem.message, "The start scene parts/lamp.bsn is missing");
    assert!(editor.is_open(PROBLEMS_PANEL));
}

#[test]
fn a_game_that_ignores_interrupts_is_stopped() {
    let mut editor = editor_with("", |folder| {
        let source = GAME.replace(
            "fn main() {",
            "fn main() {
            if env::args().count() == 1 && env::var_os(\"BEVY_SCHEMA_EXPORT\").is_none() {
                let program = env::current_exe().unwrap();
                let script = format!(\"trap '' INT; exec '{}' again\", program.display());
                use std::os::unix::process::CommandExt;
                panic!(\"{}\", process::Command::new(\"sh\").args([\"-c\", &script]).exec());
            }",
        );
        folder.write("game/src/main.rs", &source);
    });
    editor.play();
    editor.wait_for_text("version 1");
    editor.stop();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("The game was stopped").is_some());
}

#[test]
fn a_game_that_does_not_end_when_asked_is_killed() {
    let stubborn = GAME.replace(
        "    let task =",
        "    let _ = process::Command::new(\"sh\")
            .args([\"-c\", \"trap '' INT TERM; echo ready; while :; do sleep 1; done\"])
            .status();
        let task =",
    );
    let mut editor = editor_with("", |folder| {
        let source = stubborn.replace(
            "fn main() {",
            "fn main() {
            if env::args().count() == 1 && env::var_os(\"BEVY_SCHEMA_EXPORT\").is_none() {
                let program = env::current_exe().unwrap();
                let script = format!(\"trap '' INT TERM; exec '{}' again\", program.display());
                use std::os::unix::process::CommandExt;
                panic!(\"{}\", process::Command::new(\"sh\").args([\"-c\", &script]).exec());
            }",
        );
        folder.write("game/src/main.rs", &source);
    });
    let patience = Duration::from_millis(400);
    editor.app.insert_resource(Patience(patience));
    editor.play();
    editor.wait_for_text("ready");
    let game = editor.game_id();
    let started = Instant::now();
    editor.stop();
    editor.wait_for(PlayState::Stopped);
    assert!(started.elapsed() > patience);
    assert!(editor
        .line("The game did not end when it was asked to")
        .is_some());
    assert!(!runs(game));
    assert!(editor.game_problem().is_none());
}

#[test]
fn a_crash_is_a_problem_with_the_last_lines() {
    for (task, status, line) in [
        ("panic", "exit status: 101", "the lamp is broken"),
        ("abort", "SIGABRT", "version 1"),
        ("exit", "exit status: 3", "version 1"),
    ] {
        let mut editor = editor(task);
        let scene = editor.open("room.bsn");
        editor.move_to(scene, 2.0);
        editor.play();
        editor.wait_for(PlayState::Crashed);
        let problem = editor.game_problem().unwrap();
        assert!(problem.message.contains(status), "{}", problem.message);
        assert!(problem.details.contains(line), "{}", problem.details);
        assert!(editor.is_open(PROBLEMS_PANEL));
        if task == "panic" {
            let lines = editor.app.world().resource::<Play>().output.lines();
            let marked = lines.kept.iter().find(|line| line.text.contains("lamp is"));
            assert_eq!(marked.unwrap().level, Level::Error);
        }
        let history = editor.app.world().get::<SceneHistory>(scene).unwrap();
        assert!(history.is_unsaved());

        editor.folder.write("game/do", "end");
        editor.play();
        assert!(editor.game_problem().is_none());
        assert!(!editor.is_open(PROBLEMS_PANEL));
        editor.wait_for(PlayState::Stopped);
        assert!(editor.line("The game has ended").is_some());
    }
}

#[test]
fn a_changed_program_is_built_before_it_is_played() {
    let mut editor = editor("end");
    editor.wait_for_types();
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("version 1").is_some());
    let source = GAME.replace("version 1", "version 2");
    editor.folder.write("game/src/main.rs", &source);
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("version 2").is_some());
}

#[test]
fn a_build_that_fails_starts_nothing_and_opens_the_problems() {
    let mut editor = editor("end");
    editor.wait_for_types();
    editor
        .folder
        .write("game/src/main.rs", "fn main() { broken }");
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("The project does not build").is_some());
    assert!(editor.line("version").is_none());
    assert!(editor.is_open(PROBLEMS_PANEL));
    let types = editor.app.world().resource::<ProjectTypes>();
    assert!(types.problems[0].message.contains("broken"));
}

#[test]
fn a_game_is_not_started_after_it_was_stopped_while_building() {
    let mut editor = editor("");
    editor.play();
    editor.stop();
    assert_eq!(editor.state(), PlayState::Stopped);
    assert!(editor.launch_folders().is_empty());
    editor.wait_for_types();
    for _ in 0..20 {
        editor.app.update();
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(editor.state(), PlayState::Stopped);
    assert!(editor.line("version").is_none());
}

#[test]
fn a_game_does_not_wait_until_its_types_are_read() {
    let mut editor = editor_with("end", |folder| {
        folder.write("game/slow", "");
    });
    editor.wait("asking", |world| {
        world.resource::<ProjectTypes>().activity == crate::types::Activity::Asking
    });
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("version 1").is_some());

    let source = GAME.replace("version 1", "version 2");
    editor.folder.write("game/src/main.rs", &source);
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("version 2").is_some());
    assert_eq!(editor.app.world().resource::<ProjectTypes>().revision, 0);
}

#[test]
fn a_project_without_the_feature_starts_by_itself() {
    let mut editor = editor_with("end", |folder| {
        folder.write(
            "bevy/Cargo.toml",
            "[package]\nname = \"bevy\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
    });
    editor.open("room.bsn");
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("The editor cannot give a scene").is_some());
    assert!(editor.line("no scene").is_some());
    let types = editor.app.world().resource::<ProjectTypes>();
    assert!(types.problems[0].message.contains("cannot describe"));
}

fn pause_reason(editor: &mut Editor) -> Option<String> {
    let world = editor.app.world_mut();
    world
        .operation_unavailable_reason(PauseGame::ID, OperationArgs::new())
        .unwrap()
}

#[test]
fn the_game_is_paused_stepped_and_resumed() {
    let mut editor = editor("remote");
    assert_eq!(
        pause_reason(&mut editor).as_deref(),
        Some("No game is running")
    );
    editor.play();
    editor.wait("the game answers", |world| {
        let link = world.resource::<Play>().link.as_ref();
        link.is_some_and(|link| link.is_paused() == Some(false))
    });
    let world = editor.app.world_mut();
    assert!(world.run_operation::<StepGame>().is_err());

    world.run_operation::<PauseGame>().unwrap();
    assert!(world.resource::<Play>().is_paused());
    world.run_operation::<StepGame>().unwrap();
    world.run_operation::<StepGame>().unwrap();
    editor.wait_for_text("frame 2");
    assert!(editor.app.world().resource::<Play>().is_paused());

    let world = editor.app.world_mut();
    let args = OperationArgs::new().with("paused", true);
    world.run_operation_with::<PauseGame>(args).unwrap();
    assert!(world.resource::<Play>().is_paused());
    world.run_operation::<PauseGame>().unwrap();
    assert!(!world.resource::<Play>().is_paused());
    for _ in 0..100 {
        editor.app.update();
        thread::sleep(Duration::from_millis(5));
        assert!(!editor.app.world().resource::<Play>().is_paused());
    }

    editor.stop();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.launch_folders().is_empty());
    assert!(pause_reason(&mut editor).is_some());
}

#[test]
fn a_game_that_pauses_itself_is_shown_as_paused_until_it_ends() {
    let mut editor = editor("remote");
    editor.play();
    editor.wait_for(PlayState::Playing);
    editor.folder.write("game/pause", "");
    editor.wait("the game pauses", |world| {
        world.resource::<Play>().is_paused()
    });
    editor.stop();
    editor.wait_for(PlayState::Stopped);
    assert!(!editor.app.world().resource::<Play>().is_paused());
}

#[test]
fn a_game_that_does_not_answer_cannot_be_paused() {
    let mut editor = editor("");
    editor.play();
    editor.wait_for(PlayState::Playing);
    let world = editor.app.world_mut();
    assert!(world.run_operation::<PauseGame>().is_err());
    assert_eq!(
        pause_reason(&mut editor).as_deref(),
        Some("The game is starting")
    );
}

#[test]
fn a_bevy_that_cannot_be_reached_is_named_as_the_reason() {
    let mut editor = editor_with("", |folder| {
        folder.write(
            "bevy/Cargo.toml",
            "[package]\nname = \"bevy\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
            [features]\nschema_export = []\nlaunch_scene = []\n",
        );
    });
    editor.open("room.bsn");
    editor.play();
    editor.wait_for_text("room.bsn = #Room");
    let reason = pause_reason(&mut editor).unwrap();
    assert!(reason.contains("launch_remote"), "{reason}");
}

#[test]
fn a_bevy_that_only_describes_types_still_does_so() {
    let mut editor = editor_with("end", |folder| {
        folder.write(
            "bevy/Cargo.toml",
            "[package]\nname = \"bevy\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
            [features]\nschema_export = []\n",
        );
    });
    editor.wait_for_types();
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("no scene").is_some());
}

#[test]
fn no_process_is_left_when_the_editor_closes() {
    let mut editor = editor("child");
    editor.play();
    editor.wait_for_text("child ");
    let game = editor.game_id();
    let child = editor.line("child ").unwrap();
    let child = child.strip_prefix("child ").unwrap().to_owned();
    assert!(runs(game));
    drop(editor.app);
    assert!(!runs(game));
    let status = Command::new("kill")
        .args(["-0", &child])
        .stderr(Stdio::null())
        .status();
    assert!(!status.unwrap().success());
}

#[test]
fn a_saved_scene_is_read_from_its_file() {
    let mut editor = editor("end");
    let room = editor.open("room.bsn");
    editor.move_to(room, 3.5);
    editor
        .app
        .world_mut()
        .run_operation::<SaveDocument>()
        .unwrap();
    let launch = Launch::new(editor.app.world_mut()).unwrap();
    assert!(!launch.has_scenes);
    drop(launch);
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("room.bsn =").unwrap().contains("3.5"));
}

const NO_FEATURES: &str = "[package]\nname = \"bevy\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";

#[test]
fn a_library_that_a_build_script_made_is_found() {
    let mut editor = editor_with("end", |folder| {
        let build = "fn main() {
            let out = std::env::var(\"OUT_DIR\").unwrap();
            std::fs::write(format!(\"{out}/lamp.c\"), \"int lamp(void) { return 42; }\").unwrap();
            let status = std::process::Command::new(\"cc\")
                .args([\"-shared\", \"-fPIC\", \"-o\", \"liblamp.so\", \"lamp.c\"])
                .current_dir(&out)
                .status();
            assert!(status.unwrap().success());
            println!(\"cargo:rustc-link-search=native={out}\");
            println!(\"cargo:rustc-link-lib=dylib=lamp\");
        }";
        let source = GAME.replace(
            "fn main() {",
            "unsafe extern \"C\" {
                fn lamp() -> i32;
            }
            fn main() {
                println!(\"lamp {}\", unsafe { lamp() });",
        );
        folder
            .write("game/build.rs", build)
            .write("game/src/main.rs", &source);
    });
    editor.wait_for_types();
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("lamp 42").is_some());
}

#[test]
fn a_file_beside_the_program_is_found_and_kept() {
    let mut editor = editor_with("end", |folder| {
        let source = GAME.replace(
            "    let task =",
            "    let beside = env::current_exe().unwrap().parent().unwrap().to_owned();
            println!(\"names: {:?}\", fs::read_to_string(beside.join(\"names.txt\")).ok());
            println!(\"saved: {}\", beside.join(\"save.txt\").exists());
            fs::write(beside.join(\"save.txt\"), \"\").unwrap();
            let task =",
        );
        folder
            .write("game/src/main.rs", &source)
            .write("target/debug/names.txt", "Ada");
    });
    for saved in ["saved: false", "saved: true"] {
        editor.play();
        editor.wait_for(PlayState::Stopped);
        assert!(editor.line("names: Some(\"Ada\")").is_some());
        assert!(editor.line(saved).is_some(), "{saved}");
    }
}

#[test]
fn a_program_can_be_named_scenes() {
    let mut editor = editor_with("end", |folder| {
        let manifest = fs::read_to_string(folder.0.join("game/Cargo.toml")).unwrap();
        let manifest = manifest.replace("name = \"game\"", "name = \"scenes\"");
        folder.write("game/Cargo.toml", &manifest);
    });
    editor.open("room.bsn");
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("room.bsn =").is_some());
}

#[test]
fn a_program_that_a_build_of_the_user_replaced_is_built_again() {
    let mut editor = editor_with("end", |folder| {
        let source = GAME.replace(
            "    let task =",
            "    println!(\"features: {}\", bevy::EXPORTS);
            let task =",
        );
        folder.write("game/src/main.rs", &source);
    });
    editor.wait_for_types();
    let status = Command::new("cargo")
        .args(["build", "--quiet", "--offline"])
        .current_dir(&editor.project.folder)
        .env("CARGO_TARGET_DIR", &editor.project.target)
        .status();
    assert!(status.unwrap().success());
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("features: true").is_some());
}

#[test]
fn the_program_can_be_built_again_while_it_runs() {
    let mut editor = editor("");
    editor.wait_for_types();
    editor.play();
    editor.wait_for_text("no scene");
    let game = editor.game_id();
    let before = editor.app.world().resource::<ProjectTypes>().revision;
    let source = GAME.replace("version 1", "version 2");
    editor.folder.write("game/src/main.rs", &source);
    editor.wait("new types", |world| {
        world.resource::<ProjectTypes>().revision > before
    });
    assert_eq!(editor.state(), PlayState::Playing);
    assert!(runs(game));
    editor.stop();
    editor.wait_for(PlayState::Stopped);
    editor.play();
    editor.wait_for_text("version 2");
}

#[test]
fn play_works_right_after_a_build_was_stopped() {
    let mut editor = editor_with("end", |folder| {
        folder.write("bevy/Cargo.toml", NO_FEATURES).write(
            "game/build.rs",
            "fn main() { std::thread::sleep(std::time::Duration::from_secs(3)); }",
        );
    });
    editor.play();
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(1500) {
        editor.app.update();
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(editor.state(), PlayState::Building);
    editor.stop();
    editor.play();
    editor.wait_for(PlayState::Stopped);
    assert!(editor.line("version 1").is_some());
}

#[test]
fn a_scene_whose_name_is_not_an_asset_path_is_a_problem() {
    let mut editor = editor_with("end", |folder| {
        folder.write("game/assets/room#2.bsn", "#Room\nTransform\n");
    });
    editor.open("room#2.bsn");
    let problem = Launch::new(editor.app.world_mut()).err().unwrap();
    assert_eq!(problem.message, "room#2.bsn cannot be played");
}

#[test]
fn a_scene_that_cannot_be_written_blocks_only_the_games_that_use_it() {
    let mut editor = editor("end");
    let lamp = editor.open("parts/lamp.bsn");
    editor.move_to(lamp, 2.0);
    let world = editor.app.world_mut();
    let mut parent = lamp;
    for _ in 0..50 {
        let list = children_list(world, parent).unwrap();
        let place = ScenePlace {
            parent,
            list,
            index: 0,
        };
        parent = paste_scene_text(world, "#Deep", place).unwrap();
    }

    editor.open("room.bsn");
    let problem = Launch::new(editor.app.world_mut()).err().unwrap();
    assert_eq!(problem.message, "lamp.bsn cannot be played");

    editor
        .folder
        .write("game/assets/hall.bsn", "#Hall\nTransform\n");
    editor.open("hall.bsn");
    let launch = Launch::new(editor.app.world_mut()).unwrap();
    assert_eq!(launch.scene.as_deref(), Some("hall.bsn"));
    assert!(launch.notes[0].contains("lamp.bsn"));
}

#[test]
fn only_folders_that_no_editor_uses_are_removed() {
    let mut editor = editor("end");
    let launch = Launch::new(editor.app.world_mut()).unwrap();
    let left = editor.project.editor_files().join("play-1-0");
    fs::create_dir_all(left.join("scenes")).unwrap();
    let old = std::time::SystemTime::now() - Duration::from_hours(48);
    for folder in editor.launch_folders() {
        let folder = fs::File::open(folder).unwrap();
        folder.set_modified(old).unwrap();
    }
    let world = editor.app.world_mut();
    world.run_system_cached(launch::remove_old_folders).unwrap();
    assert!(!left.exists());
    assert!(launch.folder.scenes().exists());
}
