use alloc::sync::Arc;
use bevy::{
    ecs::reflect::AppTypeRegistry,
    editor::{
        scene_document::{
            edit_scene, move_scene_entity, preview_of, remove_scene_entity,
            replace_described_field, scene_entities, scene_place, scene_text, undo_scene_edit,
            SceneEdit, SceneHistory, ScenePlace,
        },
        CloseDocument,
    },
    input_focus::InputFocus,
    inspector::{
        details_panel::ComponentKey,
        entity_tree::EntityTreeSync,
        overlay::{
            InspectorOverlay, InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement,
        },
        remote::{poll_remote_connections, RemoteSnapshots},
    },
    operations::{prelude::*, run::OperationError, OperationsPlugin},
    reflect::{ParsedPath, PartialReflect, TypeRegistry, TypeRegistryArc},
    remote::{
        http::{HostPort, RemoteHttpPlugin},
        schemas::{index::SchemaRegistry, SchemaTypesMetadata},
        time_methods::{time_status, BRP_TIME_STATUS},
        RemotePlugin,
    },
    scene::{CachedSceneAsset, RecordSceneOrigins, UnresolvedEntries},
    time::TimePlugin,
    ui_widgets::DockEdge,
};
use bevy_remote::schemas::dynamic::{replace_dynamic, OpaqueJson};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command, thread};

use super::{
    operations::{
        CompareGameEntity, RevertComponent, SelectGameEntity, SetGameComponent, ShowGame,
        WriteToScene,
    },
    *,
};
use crate::{
    play::{launch::Launch, link::GameLink, PlayPlugin, PlayState},
    project::Project,
    project_assets,
    scene::{OpenScene, SceneFilePlugin},
    tests::TestFolder,
    types::PROBLEMS_PANEL,
};

mod builds;
mod changes;
mod values;

const LIMIT: Duration = Duration::from_secs(20);

#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default)]
struct Spring {
    stiffness: f32,
    damping: f32,
    rest: Vec3,
    steps: Vec<f32>,
    kind: Kind,
    target: Option<Entity>,
    #[reflect(skip_serializing)]
    heat: f32,
}

#[derive(Reflect, Clone, Debug, Default)]
#[reflect(Default)]
enum Kind {
    #[default]
    Soft,
    Hard {
        limit: f32,
    },
}

impl Default for Spring {
    fn default() -> Self {
        Self {
            stiffness: 10.0,
            damping: 0.1,
            rest: Vec3::ZERO,
            steps: vec![0.1, 0.2],
            kind: Kind::Soft,
            target: None,
            heat: 0.0,
        }
    }
}

#[derive(Component, Reflect, Clone, Debug, Default)]
#[reflect(Component, Default)]
struct Mark(f32);

#[derive(Asset, Reflect, Clone, Debug, Default)]
#[reflect(Default)]
struct Sketch {
    width: f32,
}

#[derive(Component, Reflect, Clone, Debug, Default)]
#[reflect(Component, Default)]
struct Easel {
    sketches: Vec<Handle<Sketch>>,
    height: f32,
}

const ROOM: &str = r#"// The room.
#Room
Transform
Children [
    #Lamp
    Spring { stiffness: 20.0 }
    --
    // The same name.
    #Lamp
    Spring { stiffness: 30.0, damping: 0.3 }
    Mark(1.0)
    Transform { translation: Vec3 { x: 0.1 } }
    --
    :"door.bsn"
    #Door
    --
    Spring
]
"#;

const DOOR: &str = r#"#Door
Spring { stiffness: 5.0 }
Children [
    #Handle
    Spring { stiffness: 1.5 }
    Transform
]
"#;

/// An editor with a project, and its game in the same process.
struct Live {
    editor: App,
    game: App,
    folder: TestFolder,
}

impl Live {
    fn new(open: &[&str]) -> Self {
        Self::with(&[("room.bsn", ROOM), ("door.bsn", DOOR)], open)
    }

    fn with(files: &[(&str, &str)], open: &[&str]) -> Self {
        let folder = TestFolder::new();
        folder
            .write(
                "game/Cargo.toml",
                "[package]\nname = \"game\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            )
            .write("game/src/main.rs", "");
        for (path, text) in files {
            folder.write(&format!("game/assets/{path}"), text);
        }
        let mut project = Project::open(&folder.0.join("game")).unwrap();
        project.target = folder.0.join("target");
        let mut editor = editor(project);
        for path in open {
            let world = editor.world_mut();
            world
                .run_operation_with::<OpenScene>(OpenScene::args(*path))
                .unwrap();
            editor.update();
        }
        Self {
            editor,
            game: App::new(),
            folder,
        }
    }

    /// Starts a game that spawns `scene` as often as `count` says, and shows it.
    fn play(&mut self, scene: &str, count: usize) {
        self.start(scene, count, |_| {});
        self.show();
    }

    fn start(&mut self, scene: &str, count: usize, setup: impl FnOnce(&mut World)) {
        let mut launch = Launch::new(self.editor.world_mut()).unwrap();
        let assets = self.folder.0.join("played");
        copy(&self.folder.0.join("game/assets"), &assets);
        copy(&launch.folder.scenes(), &assets);
        let mut game = App::new();
        game.insert_resource(RecordSceneOrigins)
            .insert_resource(UnresolvedEntries::Fail)
            .add_plugins((
                TaskPoolPlugin::default(),
                AssetPlugin {
                    file_path: assets.to_string_lossy().into_owned(),
                    ..default()
                },
                bevy::scene::ScenePlugin,
                TimePlugin,
                RemotePlugin::default().with_method_main(BRP_TIME_STATUS, time_status),
                RemoteHttpPlugin::default().with_port(0),
            ));
        game.init_asset::<Sketch>()
            .register_asset_reflect::<Sketch>();
        game.finish();
        game.cleanup();
        for _ in 0..count {
            let scene = CachedSceneAsset::from(scene.to_owned());
            game.world_mut().queue_spawn_scene(scene);
        }
        setup(game.world_mut());
        let started = Instant::now();
        while game
            .world_mut()
            .query::<&Spring>()
            .iter(game.world())
            .count()
            < count
            || !game
                .world()
                .iter_entities()
                .any(|entity| entity.contains::<SceneOrigin>())
        {
            assert!(started.elapsed() < LIMIT);
            game.update();
            thread::sleep(Duration::from_millis(1));
        }
        let port = game.world().resource::<HostPort>().0;
        let address = launch.folder.address_file();
        let link = GameLink::new(&mut Command::new("game"), &address).unwrap();
        fs::write(address, format!("127.0.0.1:{port}")).unwrap();
        self.game = game;

        let types = self.types();
        let world = self.editor.world_mut();
        world.insert_resource(SceneTypes::new(types.clone()));
        world.resource_mut::<ProjectTypes>().types = Some(types.clone());
        launch.types = Some(types);
        let mut play = world.resource_mut::<Play>();
        play.state = PlayState::Playing;
        play.link = Some(link);
        play.launch = Some(launch);
    }

    /// The types of the game.
    fn types(&self) -> Arc<SchemaRegistry> {
        let world = self.game.world();
        let registry = world.resource::<AppTypeRegistry>().read();
        let metadata = SchemaTypesMetadata::default();
        let types = SchemaRegistry::from_type_registry(&registry, &metadata, world.components());
        Arc::new(types)
    }

    fn show(&mut self) {
        self.wait("the game answers", |live| {
            show_problem(live.world().resource::<Play>()).is_none()
        });
        self.run::<ShowGame>(ShowGame::args(true)).unwrap();
        self.wait("the entities", |live| {
            game(live.world())
                .iter_entities()
                .any(|entity| entity.contains::<Name>())
        });
    }

    fn world(&self) -> &World {
        self.editor.world()
    }

    fn update(&mut self) {
        self.editor.update();
        self.game.update();
    }

    fn wait(&mut self, what: &str, is_done: impl Fn(&Self) -> bool) {
        let started = Instant::now();
        while !is_done(self) {
            assert!(started.elapsed() < LIMIT, "waiting for {what}");
            self.update();
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn run<O: Operation>(&mut self, args: OperationArgs) -> Result<Option<Value>, String> {
        let world = self.editor.world_mut();
        let reason = world.operation_unavailable_reason(O::ID, args.clone());
        match world.run_operation_for_reply(O::ID, args) {
            Ok((OperationOutcome::Finished, reply)) => Ok(reply.value.and_then(|value| {
                let json = value.downcast_ref::<OpaqueJson>()?;
                json.0.clone()
            })),
            Ok((_, reply)) => Err(reply.problem.unwrap_or_default()),
            Err(OperationError::Unavailable(_)) => Err(reason.unwrap().unwrap()),
            Err(error) => panic!("{error}"),
        }
    }

    /// The entity of the open scene with this position in it.
    fn in_scene(&self, index: usize) -> Entity {
        let root = active_scene(self.world()).unwrap();
        scene_entities(self.world(), root)[index]
    }

    /// The entities of the game with this name, in the order they were spawned.
    fn in_game(&mut self, name: &str) -> Vec<Entity> {
        let world = self.game.world_mut();
        let mut names = world.query::<(Entity, &Name)>();
        let found = names.iter(world).filter(|(_, own)| own.as_str() == name);
        let mut found = found.map(|(entity, _)| entity).collect::<Vec<_>>();
        found.sort_by_key(|entity| {
            let origin = world.get::<SceneOrigin>(*entity);
            origin.map(|origin| origin.index)
        });
        found
    }

    fn spring(&self, entity: Entity) -> Spring {
        self.game.world().get::<Spring>(entity).unwrap().clone()
    }

    fn select(&mut self, entity: Entity) {
        self.wait("the entity", |live| {
            game(live.world()).get_entity(entity).is_ok()
        });
        let args = OperationArgs::new().with("entity", entity.to_string());
        self.run::<SelectGameEntity>(args).unwrap();
        self.wait("its values", |live| {
            let compared = live.world().resource::<GameComparison>().0.as_ref();
            compared.is_some_and(|compared| compared.game == entity)
        });
    }

    /// Changes the component of the selected entity in the game itself.
    fn change<C: Component<Mutability = bevy::ecs::component::Mutable>>(
        &mut self,
        entity: Entity,
        change: impl FnOnce(&mut C),
    ) {
        let before = self.values();
        change(&mut self.game.world_mut().get_mut::<C>(entity).unwrap());
        self.wait("the new value", |live| live.values() != before);
    }

    fn values(&self) -> RemoteValues {
        self.world().resource::<RemoteValues>().clone()
    }

    fn write(&mut self, component: &str) -> Result<(), String> {
        self.run::<WriteToScene>(OperationArgs::new().with("component", component.to_owned()))
            .map(|_| ())
    }

    fn revert(&mut self, component: &str) -> Result<(), String> {
        self.run::<RevertComponent>(OperationArgs::new().with("component", component.to_owned()))
            .map(|_| ())
    }

    /// Changes a field of a component of the scene, as the panels do.
    fn edit<C: TypePath>(&mut self, entity: Entity, path: &str, value: &dyn PartialReflect) {
        let world = self.editor.world_mut();
        edit_scene(world, entity, SceneEdit::new("Edit"), |world| {
            let accesses = ParsedPath::parse(path).unwrap().0;
            let accesses = accesses.into_iter().map(|access| access.access);
            let accesses = accesses.collect::<Vec<_>>();
            replace_described_field(world, entity, C::type_path(), path, |old| {
                replace_dynamic(old, &accesses, value)
            })
        })
        .unwrap();
        self.editor.update();
    }

    /// The path, the kind and the reason of each difference.
    fn differences(&mut self, component: &str) -> Vec<(String, String, String)> {
        let compared = self.compare(component);
        let differences = compared["differences"].as_array().unwrap().iter();
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        differences
            .map(|found| {
                (
                    text(&found["path"]),
                    text(&found["note"]),
                    text(&found["reason"]),
                )
            })
            .collect()
    }

    /// Checks that nothing is offered for the component, and returns why.
    fn refusal(&mut self, component: &str) -> String {
        let text = self.text();
        let written = self.write(component).unwrap_err();
        assert_eq!(self.revert(component).unwrap_err(), written);
        assert_eq!(self.text(), text);
        written
    }

    fn compare(&mut self, component: &str) -> Value {
        let answer = self.run::<CompareGameEntity>(OperationArgs::new());
        let answer = answer.unwrap().unwrap();
        let mut components = answer["components"].as_array().unwrap().iter();
        let found = components.find(|found| {
            let path = found["component"].as_str().unwrap();
            path.rsplit("::").next() == Some(component)
        });
        found.unwrap().clone()
    }

    fn text(&self) -> String {
        let root = active_scene(self.world()).unwrap();
        scene_text(self.world(), root).unwrap().unwrap()
    }

    fn selected(&self) -> Vec<Entity> {
        scene_selection(self.world())
    }

    fn select_in_scene(&mut self, entities: Vec<Entity>) {
        select(self.editor.world_mut(), InspectorSource::Local, entities);
        self.update();
    }

    fn is_shown(&self) -> bool {
        self.world().resource::<GameView>().is_shown()
    }
}

fn editor(project: Project) -> App {
    let mut types = TypeRegistry::new();
    types.register::<Transform>();
    types.register::<Children>();
    types.register::<ChildOf>();
    types.register::<Name>();
    let mut app = App::new();
    app.insert_resource(AppTypeRegistry(TypeRegistryArc {
        internal: Arc::new(std::sync::RwLock::new(types)),
    }))
    .insert_resource(UnresolvedEntries::LeaveOut)
    .add_plugins((
        TaskPoolPlugin::default(),
        project_assets(&project),
        bevy::scene::ScenePlugin,
        OperationsPlugin,
        SceneFilePlugin,
        TimePlugin,
    ))
    .init_asset::<Image>()
    .init_asset::<bevy::image::Svg>()
    .init_asset::<Font>()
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
    .init_resource::<InspectorSources>()
    .init_resource::<RemoteConnections>()
    .init_resource::<RemoteSnapshots>()
    .init_resource::<RemoteWorlds>()
    .init_resource::<RemoteValues>()
    .init_resource::<ComponentNotes>()
    .init_resource::<TreeReveal>()
    .init_resource::<EntityTreeSync>()
    .init_resource::<DetailsPanelSync>()
    .init_resource::<InputFocus>()
    .init_resource::<ProjectTypes>()
    .insert_resource(project)
    .add_plugins(PlayPlugin)
    .add_systems(
        PostUpdate,
        (
            sync_remote_sources,
            poll_remote_connections,
            sync_remote_worlds,
        )
            .chain(),
    );
    app.world_mut().spawn((Node::default(), InspectorOverlay));
    app.finish();
    app.cleanup();
    app.update();
    app
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for file in fs::read_dir(from).into_iter().flatten().flatten() {
        fs::copy(file.path(), to.join(file.file_name())).unwrap();
    }
}

fn unsaved(live: &Live) -> bool {
    let root = active_scene(live.world()).unwrap();
    let history = live.world().get::<SceneHistory>(root).unwrap();
    history.is_unsaved()
}

#[test]
fn a_changed_value_is_written_as_one_step_that_can_be_undone() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let lamps = live.in_game("Lamp");
    live.select(lamps[1]);
    assert_eq!(
        live.refusal("Mark"),
        "The game has the same values as the scene"
    );
    let reason = live.refusal("Spring");
    assert!(
        reason.contains("are the same") && reason.contains("heat is left out"),
        "{reason}"
    );
    let before = live.text();
    live.change::<Spring>(lamps[1], |spring| {
        spring.stiffness = 42.5;
        spring.rest.y = 0.1;
        spring.steps.push(0.3);
        spring.kind = Kind::Hard { limit: 7.0 };
    });
    let notes = live.world().resource::<ComponentNotes>();
    let notes = notes.notes.clone();
    assert_eq!(notes.len(), 1);
    let note = &notes[&ComponentKey::from(Spring::type_path())];
    assert!(
        note.description
            .contains("stiffness: 30.0 in the scene, 42.5 in the game"),
        "{note:?}"
    );
    assert_eq!(live.text(), before);

    live.write("Spring").unwrap();
    assert!(unsaved(&live));
    let text = live.text();
    let expected = before.replace(
        "Spring { stiffness: 30.0, damping: 0.3 }",
        "Spring { stiffness: 42.5, damping: 0.3, rest: Vec3 { y: 0.1 }, steps: [0.1, 0.2, 0.3], kind: Kind::Hard { limit: 7.0 } }",
    );
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(
        words(&text).replace(", }", " }").replace(", ]", "]"),
        words(&expected)
    );
    assert_eq!(live.spring(lamps[1]).stiffness, 42.5);
    assert!(live.refusal("Spring").contains("are the same"));
    assert!(live.world().resource::<ComponentNotes>().notes.is_empty());

    let root = active_scene(live.world()).unwrap();
    let step = undo_scene_edit(live.editor.world_mut(), root);
    assert!(step.is_some());
    assert_eq!(live.text(), before);
    assert!(undo_scene_edit(live.editor.world_mut(), root).is_none());
    live.update();
    assert_eq!(
        live.compare("Spring")["differences"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[test]
fn a_component_of_the_game_gets_the_values_of_the_scene_back() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let lamp = live.in_game("Lamp")[1];
    live.select(lamp);
    let text = live.text();
    live.change::<Spring>(lamp, |spring| {
        spring.stiffness = 1.0;
        spring.steps.clear();
        spring.kind = Kind::Hard { limit: 7.0 };
        spring.heat = 3.0;
    });
    live.change::<Mark>(lamp, |mark| mark.0 = 9.0);
    live.revert("Spring").unwrap();
    live.revert("Mark").unwrap();
    live.wait("the game takes them", |live| {
        live.spring(lamp).stiffness == 30.0
            && live.game.world().get::<Mark>(lamp).unwrap().0 == 1.0
            && matches!(live.spring(lamp).kind, Kind::Soft)
    });
    assert_eq!(live.spring(lamp).steps, [0.1, 0.2]);
    assert_eq!(live.spring(lamp).heat, 3.0);
    assert_eq!(live.text(), text);
    assert!(!unsaved(&live));
}

#[test]
fn a_value_that_is_set_in_the_game_does_not_change_the_scene() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let lamp = live.in_game("Lamp")[0];
    live.select(lamp);
    let text = live.text();
    let args = OperationArgs::new()
        .with("component", "Spring".to_owned())
        .with(
            "value",
            OpaqueJson(Some(json!({ "stiffness": 3.5, "rest": { "x": 2.0 } }))),
        );
    live.run::<SetGameComponent>(args).unwrap();
    live.wait("the game takes it", |live| {
        live.spring(lamp).stiffness == 3.5
    });
    assert_eq!(live.spring(lamp).rest, Vec3::new(2.0, 0.0, 0.0));
    assert_eq!(live.text(), text);
    let compared = live.compare("Spring");
    let paths = compared["differences"].as_array().unwrap().iter();
    let paths = paths.map(|difference| difference["path"].as_str().unwrap().to_owned());
    assert_eq!(paths.collect::<Vec<_>>(), ["stiffness", "rest.x"]);
}

#[test]
fn entities_with_the_same_name_or_none_are_told_apart() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    for (index, stiffness) in [(1, 20.0), (2, 30.0), (4, 10.0)] {
        let world = live.game.world_mut();
        let mut springs = world.query::<(Entity, &Spring)>();
        let found = springs
            .iter(world)
            .find(|(_, spring)| spring.stiffness == stiffness);
        let entity = found.unwrap().0;
        live.select(entity);
        live.change::<Spring>(entity, |spring| spring.damping = 0.7);
        live.write("Spring").unwrap();
        let written = live.in_scene(index);
        let text = scene_text(live.world(), written).unwrap().unwrap();
        assert!(text.contains("damping: 0.7"), "{index}: {text}");
    }
    assert_eq!(live.text().matches("damping: 0.7").count(), 3);
}

#[test]
fn an_entity_is_found_after_the_scene_was_edited() {
    let mut live = Live::new(&["room.bsn"]);
    live.start("room.bsn", 1, |_| {});
    let [root, second] = [0, 2].map(|index| live.in_scene(index));
    let place = ScenePlace {
        parent: root,
        list: 0,
        index: 0,
    };
    edit_scene(
        live.editor.world_mut(),
        root,
        SceneEdit::new("Move"),
        |world| {
            move_scene_entity(world, second, place).unwrap();
            Ok::<_, bevy::editor::scene_document::RefusedEdit>(())
        },
    )
    .unwrap();
    assert_eq!(live.in_scene(1), second);
    live.show();
    let lamp = live.in_game("Lamp")[1];
    live.select(lamp);
    live.change::<Spring>(lamp, |spring| spring.stiffness = 31.0);
    live.write("Spring").unwrap();
    let text = scene_text(live.world(), second).unwrap().unwrap();
    assert!(text.contains("stiffness: 31.0"), "{text}");
}

#[test]
fn an_entity_that_the_game_made_or_copied_has_no_place_in_the_scene() {
    let mut live = Live::new(&["room.bsn"]);
    live.start("room.bsn", 1, |world| {
        world.spawn((Name::new("Lamp"), Spring::default()));
    });
    live.show();
    let lamp = live.in_game("Lamp")[1];
    let copy = live.game.world_mut().entity_mut(lamp).clone_and_spawn();
    let made = live.in_game("Lamp");
    let made = made
        .into_iter()
        .find(|entity| {
            let world = live.game.world();
            world.get::<SceneOrigin>(*entity).is_none()
        })
        .unwrap();
    for entity in [made, copy] {
        live.select(entity);
        let reason = live.refusal("Spring");
        assert!(reason.contains("It made the entity itself"), "{reason}");
    }
}

#[test]
fn a_scene_that_is_spawned_twice_is_not_written() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 2);
    let lamp = live.in_game("Lamp")[0];
    live.select(lamp);
    let reason = live.refusal("Spring");
    assert!(reason.contains("more than once"), "{reason}");
}

#[test]
fn an_entity_of_an_included_scene_belongs_to_its_own_file() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let handle = live.in_game("Handle")[0];
    live.select(handle);
    let reason = live.refusal("Spring");
    assert!(reason.contains("door.bsn, which was not open"), "{reason}");

    let door = live.in_game("Door")[0];
    live.select(door);
    live.change::<Spring>(door, |spring| spring.stiffness = 6.0);
    live.wait("the included scene", |live| {
        let compared = live.world().resource::<GameComparison>().0.as_ref();
        compared.is_some_and(|compared| {
            let mut components = compared.components.iter();
            components.any(|(path, result)| {
                path == Spring::type_path()
                    && result
                        .as_ref()
                        .is_ok_and(|fields| !fields.differences.is_empty())
            })
        })
    });
    live.write("Spring").unwrap();
    let text = scene_text(live.world(), live.in_scene(3)).unwrap().unwrap();
    assert!(text.contains("Spring { stiffness: 6.0 }"), "{text}");
}

#[test]
fn an_included_scene_is_written_in_its_own_tab() {
    let mut live = Live::new(&["door.bsn", "room.bsn"]);
    live.play("room.bsn", 1);
    let handle = live.in_game("Handle")[0];
    live.select(handle);
    let reason = live.refusal("Spring");
    assert!(reason.contains("part of door.bsn"), "{reason}");

    let args = OpenScene::args("door.bsn");
    live.editor
        .world_mut()
        .run_operation_with::<OpenScene>(args)
        .unwrap();
    live.update();
    assert!(!live.is_shown());
    live.show();
    live.select(handle);
    live.change::<Spring>(handle, |spring| spring.stiffness = 2.5);
    live.write("Spring").unwrap();
    assert!(live.text().contains("stiffness: 2.5"));
    live.change::<Transform>(handle, |transform| transform.translation.x = 1.0);
    live.write("Transform").unwrap();
    assert!(live.text().contains("x: 1.0"));
}

#[test]
fn a_scene_that_is_included_twice_is_not_written() {
    let room = "#Room Spring Children [ :\"door.bsn\" -- :\"door.bsn\" ]";
    let files = [("room.bsn", room), ("door.bsn", DOOR)];
    let mut live = Live::with(&files, &["room.bsn", "door.bsn"]);
    live.play("room.bsn", 1);
    let handle = live.in_game("Handle")[0];
    live.select(handle);
    let reason = live.refusal("Spring");
    assert!(reason.contains("more than once"), "{reason}");
}

#[test]
fn a_moved_entity_keeps_its_transform_in_the_scene() {
    let mut live = Live::new(&["room.bsn"]);
    live.start("room.bsn", 1, |_| {});
    let lamps = live.in_game("Lamp");
    live.game
        .world_mut()
        .entity_mut(lamps[1])
        .insert(ChildOf(lamps[0]));
    live.show();
    live.select(lamps[1]);
    live.change::<Transform>(lamps[1], |transform| transform.translation.x = 4.0);
    let reason = live.refusal("Transform");
    assert!(reason.contains("another parent"), "{reason}");
    live.change::<Spring>(lamps[1], |spring| spring.stiffness = 4.0);
    live.write("Spring").unwrap();
}

#[test]
fn a_deleted_or_closed_or_reloaded_scene_is_not_written() {
    let mut live = Live::new(&["door.bsn", "room.bsn"]);
    live.play("room.bsn", 1);
    let lamps = live.in_game("Lamp");
    live.select(lamps[0]);
    let entity = live.in_scene(1);
    edit_scene(
        live.editor.world_mut(),
        entity,
        SceneEdit::new("Delete"),
        |world| {
            remove_scene_entity(world, entity).unwrap();
            Ok::<_, bevy::editor::scene_document::RefusedEdit>(())
        },
    )
    .unwrap();
    live.update();
    let reason = live.refusal("Spring");
    assert!(reason.contains("no longer in room.bsn"), "{reason}");

    let root = active_scene(live.world()).unwrap();
    crate::scene::disk::replace_scene(
        live.editor.world_mut(),
        root,
        "room.bsn",
        "#Room Children [ #Lamp Spring -- #Lamp Spring ]",
        "Reload".to_owned(),
    )
    .unwrap();
    live.select(lamps[1]);
    let reason = live.refusal("Spring");
    assert!(reason.contains("not open as the game reads it"), "{reason}");
}

#[test]
fn a_closed_scene_is_not_written() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    live.editor
        .world_mut()
        .run_operation::<CloseDocument>()
        .unwrap();
    live.update();
    assert!(!live.is_shown());
    live.editor
        .world_mut()
        .run_operation_with::<OpenScene>(OpenScene::args("room.bsn"))
        .unwrap();
    live.update();
    live.show();
    let lamp = live.in_game("Lamp")[0];
    live.select(lamp);
    let reason = live.refusal("Spring");
    assert!(reason.contains("was closed"), "{reason}");
}

#[test]
fn a_game_that_reads_another_text_is_not_compared() {
    let mut live = Live::new(&["room.bsn"]);
    live.folder
        .write("game/assets/room.bsn", &ROOM.replace("20.0", "21.0"));
    live.play("room.bsn", 1);
    let lamp = live.in_game("Lamp")[0];
    live.select(lamp);
    let reason = live.refusal("Spring");
    assert!(reason.contains("another text of room.bsn"), "{reason}");
}

#[test]
fn unsaved_changes_that_the_game_was_started_with_count() {
    let mut live = Live::new(&["room.bsn"]);
    let lamp = live.in_scene(1);
    let root = live.in_scene(0);
    let world = live.editor.world_mut();
    edit_scene(world, root, SceneEdit::new("Delete"), |world| {
        remove_scene_entity(world, lamp).unwrap();
        Ok::<_, bevy::editor::scene_document::RefusedEdit>(())
    })
    .unwrap();
    live.play("room.bsn", 1);
    let lamps = live.in_game("Lamp");
    assert_eq!(lamps.len(), 1);
    live.select(lamps[0]);
    live.change::<Spring>(lamps[0], |spring| spring.stiffness = 33.0);
    live.write("Spring").unwrap();
    let place = scene_place(live.world(), live.in_scene(1)).unwrap();
    assert_eq!(place.index, 0);
    let text = scene_text(live.world(), live.in_scene(1)).unwrap();
    assert!(text.unwrap().contains("stiffness: 33.0"));
}

#[test]
fn an_asset_that_is_written_in_the_scene_is_not_a_difference() {
    let text =
        "#Easel\nSpring\nEasel { sketches: [asset_value(Sketch { width: 2.0 })], height: 1.0 }\n";
    let mut live = Live::with(&[("room.bsn", text)], &["room.bsn"]);
    live.play("room.bsn", 1);
    let easel = live.in_game("Easel")[0];
    let sketch = &live.game.world().get::<Easel>(easel).unwrap().sketches[0];
    let sketches = live.game.world().resource::<Assets<Sketch>>();
    assert_eq!(sketches.get(sketch).unwrap().width, 2.0);
    live.select(easel);
    assert_eq!(live.differences("Easel"), []);
    let reason = live.refusal("Easel");
    assert!(
        reason.contains("The asset is written in the scene"),
        "{reason}"
    );

    live.change::<Easel>(easel, |easel| {
        easel.sketches.clear();
        easel.height = 4.0;
    });
    let compared = live.compare("Easel");
    let left_out = &compared["left_out"][0];
    assert_eq!(left_out["path"], "sketches");
    assert_eq!(left_out["reason"], reason);
    live.write("Easel").unwrap();
    assert_eq!(live.text(), text.replace("1.0", "4.0"));
}

#[test]
fn fields_without_a_text_are_left_out_and_named() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let lamps = live.in_game("Lamp");
    live.select(lamps[0]);
    live.change::<Spring>(lamps[0], |spring| {
        spring.target = Some(lamps[1]);
        spring.heat = 5.0;
        spring.steps = vec![1.0];
    });
    let compared = live.compare("Spring");
    let left_out = compared["left_out"].as_array().unwrap();
    let left_out = left_out.iter().map(|field| field["path"].as_str().unwrap());
    assert_eq!(left_out.collect::<Vec<_>>(), ["target", "heat"]);
    live.write("Spring").unwrap();
    let text = scene_text(live.world(), live.in_scene(1)).unwrap().unwrap();
    assert!(text.contains("steps: [") && !text.contains("target") && !text.contains("heat"));
    let reason = live.refusal("Spring");
    assert!(
        reason.contains("target is left out: A reference to an entity"),
        "{reason}"
    );
}

#[test]
fn a_component_that_the_scene_lacks_is_not_added() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    let lamp = live.in_game("Lamp")[0];
    live.game.world_mut().entity_mut(lamp).insert(Mark(2.0));
    live.select(lamp);
    let reason = live.refusal("Mark");
    assert_eq!(reason, "The scene does not have this component");
    let reason = live.refusal("Missing");
    assert!(reason.contains("no component"), "{reason}");
}

#[test]
fn the_selection_goes_to_the_game_and_back() {
    let mut live = Live::new(&["room.bsn"]);
    live.start("room.bsn", 1, |world| {
        world.spawn(Name::new("Made"));
    });
    let [first, second] = [1, 2].map(|index| live.in_scene(index));
    let lamps = live.in_game("Lamp");
    live.select_in_scene(vec![first, second]);
    live.show();
    live.wait("the counterpart", |live| {
        selected_in_game(live.world()) == Some(lamps[1])
    });
    live.run::<ShowGame>(OperationArgs::new()).unwrap();
    assert!(!live.is_shown());
    assert_eq!(live.selected(), [first, second]);

    live.show();
    live.select(lamps[0]);
    live.run::<ShowGame>(ShowGame::args(false)).unwrap();
    assert_eq!(live.selected(), [first]);

    live.show();
    let made = live.in_game("Made")[0];
    live.select(made);
    live.run::<ShowGame>(ShowGame::args(false)).unwrap();
    assert_eq!(live.selected(), [first]);

    live.show();
    live.select_in_scene(vec![second]);
    live.wait("the counterpart", |live| {
        selected_in_game(live.world()) == Some(lamps[1])
    });
}

#[test]
fn each_tab_keeps_its_selection_while_the_game_is_shown() {
    let mut live = Live::new(&["door.bsn", "room.bsn"]);
    live.start("room.bsn", 1, |_| {});
    let lamp = live.in_scene(2);
    live.select_in_scene(vec![lamp]);
    let open = |live: &mut Live, path: &str| {
        let world = live.editor.world_mut();
        world
            .run_operation_with::<OpenScene>(OpenScene::args(path.to_owned()))
            .unwrap();
        live.update();
    };
    open(&mut live, "door.bsn");
    let handle = live.in_scene(1);
    live.select_in_scene(vec![handle]);
    open(&mut live, "room.bsn");
    live.show();
    let other = live.in_game("Lamp")[0];
    live.select(other);
    open(&mut live, "door.bsn");
    assert!(!live.is_shown());
    assert_eq!(live.selected(), [handle]);
    open(&mut live, "room.bsn");
    assert_eq!(live.selected(), [lamp]);
}

#[test]
fn the_scene_is_shown_again_when_the_game_ends_or_hangs() {
    for hangs in [false, true] {
        let mut live = Live::new(&["room.bsn"]);
        live.start("room.bsn", 1, |_| {});
        let second = live.in_scene(2);
        live.select_in_scene(vec![second]);
        live.show();
        let lamp = live.in_game("Lamp")[0];
        live.select(lamp);
        let started = Instant::now();
        if !hangs {
            let mut play = live.editor.world_mut().resource_mut::<Play>();
            play.state = PlayState::Stopped;
            play.link = None;
            play.launch = None;
        }
        while live.is_shown() {
            assert!(started.elapsed() < LIMIT);
            live.editor.update();
            thread::sleep(Duration::from_millis(1));
        }
        live.editor.update();
        assert_eq!(live.selected(), [second]);
        let connections = live.world().resource::<RemoteConnections>();
        assert!(connections.get(WorldKind::Main).source().is_none());
        assert!(live.world().resource::<ComponentNotes>().notes.is_empty());
        let reason = live.refusal("Spring");
        assert!(reason.contains("show the scene"), "{reason}");
    }
}

#[test]
fn only_the_time_is_asked_for_while_the_scene_is_shown() {
    let mut live = Live::new(&["room.bsn"]);
    live.play("room.bsn", 1);
    live.run::<ShowGame>(ShowGame::args(false)).unwrap();
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(1500) {
        live.update();
        let connection = live.world().resource::<RemoteConnections>();
        assert!(!connection.get(WorldKind::Main).is_polling());
        thread::sleep(Duration::from_millis(1));
    }
}
