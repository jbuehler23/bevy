use std::{
    fs,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use bevy::{
    ecs::reflect::AppTypeRegistry,
    editor::scene_document::SceneTypes,
    prelude::*,
    remote::{
        builtin_methods::BrpJsonSchemaResponse,
        schemas::{export::write_schema, index::SchemaRegistry},
    },
    ui::Expanded,
    ui_widgets::{TreeItem, TreeItemChildren, TreeItemExpandChange, TreeView},
};

use super::{
    answer::{ask, kept_answer, read_answer},
    build::{build, Built, Place, Problem},
    panel::{list_components, ListedField},
    process::{low_priority, Processes},
    watch::Sources,
    worker::{Report, Worker},
};
use crate::{
    project::Project,
    tests::{fake_game, TestFolder},
    trust::{ProjectTrust, NOT_TRUSTED},
    types::{describe_scene_types, panel, problems, Activity, ProjectTypes},
};

/// Prints lines that look like an answer, then writes the types of a crate named `game`.
const ANSWERS: &str = r##"
fn main() {
    println!("{{\"noise\": true}}");
    assert!(bevy::EXPORTS);
    let path = std::env::var("BEVY_SCHEMA_EXPORT").unwrap();
    let answer = r#"{"$id": "x", "game::Bench": {
        "shortPath": "Bench", "typePath": "game::Bench", "crateName": "game",
        "kind": "Struct", "reflectTypes": ["Component"]}}"#;
    std::fs::write(path, answer).unwrap();
    println!("}} more noise");
}
"##;

const LIMIT: Duration = Duration::from_secs(20);

fn build_and_ask(project: &Project, limit: Duration) -> Result<SchemaRegistry, Vec<Problem>> {
    let processes = Processes::default();
    let built = build(project, &processes, |_, _| {}).built?;
    ask(project, &built, &processes, limit, || true).map_err(|problem| vec![problem])
}

#[test]
fn printed_text_does_not_spoil_the_answer() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, ANSWERS);
    let types = build_and_ask(&project, LIMIT).unwrap();
    assert!(types.get("game::Bench").is_some());
    let kept = read_answer(&kept_answer(&project)).unwrap();
    assert!(kept.get("game::Bench").is_some());
}

#[test]
fn a_build_reports_the_packages_on_disk() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, ANSWERS);
    let mut packages = build(&project, &Processes::default(), |_, _| {}).packages;
    packages.sort();
    assert_eq!(packages, [folder.0.join("bevy"), folder.0.join("game")]);
}

#[test]
fn a_compiler_error_has_its_file_and_line() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, "fn main() {\n    let x: u32 = \"\";\n}\n");
    let problems = build_and_ask(&project, LIMIT).err().unwrap();
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].message, "mismatched types [E0308]");
    assert_eq!(
        problems[0].place,
        Some(Place {
            file: "src/main.rs".to_owned(),
            line: 2,
            column: 18
        })
    );
    assert!(problems[0].details.contains("expected `u32`"));
}

#[test]
fn a_bevy_without_the_feature_is_named_as_the_reason() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, ANSWERS);
    folder.write(
        "bevy/Cargo.toml",
        "[package]\nname = \"bevy\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    let problems = build_and_ask(&project, LIMIT).err().unwrap();
    assert_eq!(
        problems[0].message,
        "The project's Bevy version cannot describe its types"
    );
}

#[test]
fn an_error_of_cargo_itself_is_shown() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, ANSWERS);
    folder.write("game/Cargo.toml", "[package]\nname = ");
    let problems = build_and_ask(&project, LIMIT).err().unwrap();
    assert!(!problems[0].message.is_empty());
    assert!(problems[0].details.contains("Cargo.toml"));
}

#[test]
fn a_program_that_hangs_is_ended_after_the_limit() {
    let folder = TestFolder::new();
    let source = "fn main() { println!(\"loading\"); loop { std::thread::park(); } }";
    let project = fake_game(&folder, source);
    let processes = Processes::default();
    let built = build(&project, &processes, |_, _| {}).built.unwrap();
    let started = Instant::now();
    let problem = ask(
        &project,
        &built,
        &processes,
        Duration::from_millis(500),
        || true,
    )
    .err()
    .unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(problem.message.contains("within 0.5 seconds"));
    assert!(problem.details.contains("loading"));
}

#[test]
fn a_program_that_crashes_shows_what_it_printed() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, "fn main() { panic!(\"no save file\") }");
    let problems = build_and_ask(&project, LIMIT).err().unwrap();
    assert!(problems[0].message.contains("without describing its types"));
    assert!(problems[0].details.contains("no save file"));
}

#[test]
fn a_program_that_ends_silently_or_writes_nonsense_is_a_problem() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, "fn main() {}");
    let problems = build_and_ask(&project, LIMIT).err().unwrap();
    assert!(problems[0].details.contains("printed nothing"));

    let nonsense = "fn main() { \
        std::fs::write(std::env::var(\"BEVY_SCHEMA_EXPORT\").unwrap(), \"{\").unwrap() }";
    folder.write("game/src/main.rs", nonsense);
    let problems = build_and_ask(&project, LIMIT).err().unwrap();
    assert!(problems[0].message.contains("cannot be read"));
    assert!(!kept_answer(&project).exists());
}

#[test]
fn a_program_that_is_missing_is_a_problem() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, "");
    let built = Built {
        executable: folder.0.join("missing"),
        written: None,
        program: folder.0.join("missing"),
        libraries: Vec::new(),
        takes_scene: false,
        takes_remote: false,
    };
    let problem = ask(&project, &built, &Processes::default(), LIMIT, || true)
        .err()
        .unwrap();
    assert!(problem.message.contains("does not start"));
}

#[cfg(unix)]
#[test]
fn stopping_ends_the_running_child_and_its_children() {
    let folder = TestFolder::new();
    let alive = folder.0.join("alive");
    let processes = Processes::default();
    let mut command = low_priority("sh");
    command.args([
        "-c",
        &format!("(sleep 1; touch {}) & sleep 60", alive.display()),
    ]);
    let mut child = processes.spawn(command).unwrap();
    processes.stop();
    assert!(!child.wait().unwrap().success());
    thread::sleep(Duration::from_millis(1500));
    assert!(!alive.exists());
    assert!(processes.spawn(Command::new("true")).is_err());
}

#[test]
fn source_files_and_manifests_are_watched_and_built_files_are_not() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, "");
    let mut sources = Sources::new(&project);
    let before = sources.snapshot();
    folder
        .write("game/target/debug/made.rs", "")
        .write("game/assets/script.rs", "")
        .write("game/.git/hook.rs", "")
        .write("game/other/Cargo.toml", "")
        .write("game/other/main.rs", "")
        .write("game/notes.txt", "");
    assert_eq!(sources.snapshot(), before);

    for file in ["game/src/new.rs", "game/Cargo.toml", "game/Cargo.lock"] {
        let before = sources.snapshot();
        folder.write(file, "changed");
        assert_ne!(sources.snapshot(), before, "{file}");
    }

    let before = sources.snapshot();
    folder.write("bevy/src/lib.rs", "changed");
    assert_eq!(sources.snapshot(), before);
    sources.add_packages(vec![folder.0.join("bevy")]);
    assert!(sources
        .snapshot()
        .contains_key(&folder.0.join("bevy/src/lib.rs")));
}

/// Waits for the next report that ends a build.
fn next_result(worker: &Worker) -> Result<SchemaRegistry, Vec<Problem>> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(60) {
        for report in worker.reports() {
            match report {
                Report::Types { types, .. } => return Ok(types),
                Report::Failed(problems) => return Err(problems),
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("no build ended");
}

#[test]
fn a_changed_source_file_is_built_and_the_last_answer_is_kept() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, ANSWERS);
    let worker = Worker::start(project.clone());
    assert!(next_result(&worker).unwrap().get("game::Bench").is_some());

    folder.write("game/src/main.rs", &ANSWERS.replace("Bench", "Lamp"));
    assert!(next_result(&worker).unwrap().get("game::Lamp").is_some());

    folder.write("game/src/main.rs", "fn main() { broken }");
    assert!(next_result(&worker).is_err());
    drop(worker);

    let worker = Worker::start(project);
    let started = Instant::now();
    let kept = loop {
        match worker.reports().into_iter().next() {
            Some(Report::Kept(types)) => break types,
            Some(_) => panic!("the kept answer comes first"),
            None => assert!(started.elapsed() < LIMIT),
        }
    };
    assert!(kept.get("game::Lamp").is_some());
}

#[test]
fn a_project_that_did_not_change_is_built_once() {
    let folder = TestFolder::new();
    let project = fake_game(&folder, ANSWERS);
    let worker = Worker::start(project);
    assert!(next_result(&worker).is_ok());
    thread::sleep(Duration::from_millis(3500));
    assert!(worker.reports().is_empty());
    worker.build_again();
    assert!(next_result(&worker).is_ok());
}

#[derive(Component, Reflect)]
#[reflect(Component, Default)]
struct Bench {
    stand: Vec3,
    seats: u32,
}

impl Default for Bench {
    fn default() -> Self {
        Self {
            stand: Vec3::X,
            seats: 2,
        }
    }
}

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Weight(f32);

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
enum Door {
    #[default]
    Closed,
    Open {
        angle: f32,
    },
}

#[derive(Resource, Reflect, Default)]
#[reflect(Resource, Default)]
struct Score(u32);

#[derive(Reflect, Default)]
struct NotAComponent;

pub(super) fn described_types() -> SchemaRegistry {
    let mut world = World::new();
    let registry = AppTypeRegistry::default();
    {
        let mut registry = registry.write();
        registry.register::<Bench>();
        registry.register::<Weight>();
        registry.register::<Door>();
        registry.register::<Score>();
        registry.register::<NotAComponent>();
        registry.register::<Transform>();
    }
    world.insert_resource(registry);
    let folder = TestFolder::new();
    let path = folder.0.join("types.json");
    write_schema(&world, &path).unwrap();
    let answer: BrpJsonSchemaResponse = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    SchemaRegistry::from_schemas(answer.schema)
}

#[test]
fn components_are_listed_by_crate_with_fields_and_defaults() {
    let own = module_path!().split("::").next().unwrap().to_owned();
    let crates = list_components(&described_types(), core::slice::from_ref(&own), |_| false);
    assert_eq!(crates[0].name, own);
    assert!(crates[0].own && !crates[1].own);
    assert_eq!(crates[1].components[0].name, "Transform");

    let names: Vec<_> = crates[0].components.iter().map(|c| &c.name).collect();
    assert_eq!(names, ["Bench", "Door", "Weight"]);
    let line = |name: &str, detail: &str| ListedField {
        name: name.to_owned(),
        detail: detail.to_owned(),
    };
    assert_eq!(
        crates[0].components[0].lines,
        [
            line("stand", "Vec3 = [1.0,0.0,0.0]"),
            line("seats", "u32 = 2")
        ]
    );
    assert_eq!(crates[0].components[1].value, "\"Closed\"");
    assert_eq!(
        crates[0].components[1].lines,
        [line("Closed", ""), line("Open", "angle: f32")]
    );
    assert_eq!(crates[0].components[2].lines, [line("0", "f32 = 0.0")]);
}

#[test]
fn components_the_editor_has_itself_are_left_out() {
    let crates = list_components(&described_types(), &[], |path| {
        path.ends_with("::Transform")
    });
    assert_eq!(crates.len(), 1);
}

fn panel_app<S: Scene>(scene: S, build: fn(&mut App)) -> App {
    let folder = TestFolder::new();
    let mut project = fake_game(&folder, "");
    project.crates = vec![module_path!().split("::").next().unwrap().to_owned()];
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        bevy::scene::ScenePlugin,
        bevy::ui_widgets::TreePlugin,
    ))
    .init_asset::<Image>()
    .init_asset::<bevy::image::Svg>()
    .init_asset::<Font>()
    .insert_resource(project)
    .insert_resource(AppTypeRegistry::default())
    .insert_resource(ProjectTrust::TRUSTED)
    .init_resource::<ProjectTypes>();
    build(&mut app);
    app.world_mut().queue_spawn_scene(scene);
    update(&mut app);
    app
}

/// Runs enough frames for queued scenes to spawn and to be filled in.
fn update(app: &mut App) {
    for _ in 0..3 {
        app.update();
    }
}

/// The texts that are not in a collapsed row, from top to bottom.
fn texts(app: &mut App) -> Vec<String> {
    let world = app.world_mut();
    let roots: Vec<Entity> = world
        .query_filtered::<Entity, Without<ChildOf>>()
        .iter(world)
        .collect();
    let mut stack = roots;
    let mut texts = Vec::new();
    while let Some(entity) = stack.pop() {
        let collapsed = world.get::<TreeItemChildren>(entity).is_some()
            && world
                .get::<ChildOf>(entity)
                .map(ChildOf::parent)
                .is_some_and(|row| {
                    world.get::<TreeItem>(row).is_some() && world.get::<Expanded>(row).is_none()
                });
        if collapsed {
            continue;
        }
        if let Some(text) = world.get::<Text>(entity)
            && !text.0.is_empty()
        {
            texts.push(text.0.clone());
        }
        let children = world.get::<Children>(entity).into_iter().flatten();
        stack.extend(children.copied().collect::<Vec<_>>().into_iter().rev());
    }
    texts
}

fn row(app: &mut App, name: &str) -> (Entity, Entity) {
    let world = app.world_mut();
    let mut entity = world
        .query::<(Entity, &Text)>()
        .iter(world)
        .find(|(_, text)| text.0 == name)
        .map(|(entity, _)| entity)
        .unwrap();
    let mut row = None;
    loop {
        if world.get::<TreeItem>(entity).is_some() {
            row = row.or(Some(entity));
        }
        if world.get::<TreeView>(entity).is_some() {
            return (entity, row.unwrap());
        }
        entity = world.get::<ChildOf>(entity).unwrap().parent();
    }
}

fn expand(app: &mut App, name: &str) {
    let (tree, item) = row(app, name);
    app.world_mut().trigger(TreeItemExpandChange {
        tree,
        item,
        expanded: true,
    });
    app.update();
}

#[test]
fn the_types_panel_lists_components_and_shows_fields_when_a_row_is_expanded() {
    let mut app = panel_app(panel::types_panel(), panel::build);
    assert!(texts(&mut app)[0].contains("built once"));
    let trust = app.world_mut().remove_resource::<ProjectTrust>().unwrap();
    app.update();
    assert_eq!(texts(&mut app)[0], NOT_TRUSTED);
    app.insert_resource(trust);

    {
        let mut types = app.world_mut().resource_mut::<ProjectTypes>();
        types.set_types(described_types());
        types.activity = Activity::Ready;
    }
    update(&mut app);
    let shown = texts(&mut app);
    assert!(shown.contains(&"Bench".to_owned()) && shown.contains(&"Weight".to_owned()));
    assert!(!shown.contains(&"seats".to_owned()));

    expand(&mut app, "Bench");
    let shown = texts(&mut app);
    let seats = shown.iter().position(|text| text == "seats").unwrap();
    assert_eq!(shown[seats + 1], "u32 = 2");
}

#[test]
fn an_expanded_row_stays_expanded_after_a_new_answer() {
    let mut app = panel_app(panel::types_panel(), panel::build);
    let answer = |app: &mut App, types: SchemaRegistry| {
        app.world_mut()
            .resource_mut::<ProjectTypes>()
            .set_types(types);
        update(app);
    };
    answer(&mut app, described_types());
    expand(&mut app, "Bench");
    answer(&mut app, SchemaRegistry::default());
    assert!(!texts(&mut app).contains(&"Bench".to_owned()));
    answer(&mut app, described_types());
    assert!(texts(&mut app).contains(&"seats".to_owned()));
}

#[test]
fn the_problems_panel_shows_errors_and_is_open_only_after_a_failure() {
    let mut app = panel_app(problems::problems_panel(), problems::build);
    let open = |app: &App| {
        app.world()
            .resource::<bevy::inspector::overlay::InspectorPanels>()
            .is_open(problems::PROBLEMS_PANEL)
    };
    assert!(!open(&app));

    {
        let mut types = app.world_mut().resource_mut::<ProjectTypes>();
        types.activity = Activity::Failed;
        types.problems = vec![Problem {
            message: "mismatched types [E0308]".to_owned(),
            place: Some(Place {
                file: "src/rest.rs".to_owned(),
                line: 28,
                column: 5,
            }),
            details: "error[E0308]: mismatched types\n  --> src/rest.rs:28:5\n".to_owned(),
        }];
    }
    update(&mut app);
    assert!(open(&app));
    let shown = texts(&mut app);
    assert!(shown.contains(&"src/rest.rs:28:5".to_owned()));
    assert!(shown.contains(&"mismatched types [E0308]".to_owned()));

    {
        let mut types = app.world_mut().resource_mut::<ProjectTypes>();
        types.activity = Activity::Ready;
        types.problems.clear();
    }
    update(&mut app);
    assert!(!open(&app));
    assert!(texts(&mut app).is_empty());
}

#[test]
fn an_open_scene_gets_the_types_of_each_answer() {
    let mut app = App::new();
    app.init_resource::<ProjectTypes>()
        .add_systems(Update, describe_scene_types);
    app.update();
    assert!(!app.world().contains_resource::<SceneTypes>());
    for types in [described_types(), SchemaRegistry::default()] {
        let has_types = types.get(Bench::type_path()).is_some();
        app.world_mut()
            .resource_mut::<ProjectTypes>()
            .set_types(types);
        app.update();
        let shared = app.world().resource::<SceneTypes>();
        assert_eq!(shared.get(Bench::type_path()).is_some(), has_types);
    }
}
