use crate::*;
use alloc::{
    string::{String, ToString},
    vec,
    vec::Vec,
};
use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{
    io::{
        memory::{Dir, MemoryAssetReader},
        AssetSourceBuilder, AssetSourceId,
    },
    AssetApp, AssetPlugin, AssetServer,
};
use bevy_bsn::types::{BsnEntry, BsnType, BsnValue, Location};
use bevy_ecs::{prelude::*, reflect::AppTypeRegistry};
use bevy_reflect::{prelude::*, Reflect};
use bevy_scene::{ScenePlugin, UnresolvedEntries};
use core::any::TypeId;
use std::{collections::HashMap, path::Path};

mod assets;
mod described;
mod history;
mod included;
mod preview;
mod random;
mod text;
mod update;

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
struct Stats {
    health: f32,
    armor: u8,
    title: String,
    home: Spot,
    path: Vec<Spot>,
    mark: Option<Spot>,
    lookup: HashMap<u32, u32>,
}

#[derive(Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Default)]
struct Spot {
    x: f32,
    y: f32,
}

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
struct Pair(u32, f32);

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
enum Mood {
    #[default]
    Calm,
    Angry {
        level: u32,
        at: Spot,
    },
    Tired(f32, u32),
}

#[derive(Component, Reflect)]
#[relationship(relationship_target = LikedBy)]
#[reflect(Component)]
struct Likes(Entity);

#[derive(Component, Reflect, Default)]
#[relationship_target(relationship = Likes)]
#[reflect(Component, RelationshipTarget)]
struct LikedBy(Vec<Entity>);

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Sealed {
    secret: Secret,
    size: u32,
}

#[derive(Reflect, Default, Clone)]
#[reflect(opaque, Default, Clone)]
struct Secret(u32);

mod one {
    use bevy_reflect::prelude::*;

    #[derive(Reflect, Default)]
    #[reflect(Default)]
    pub struct Square {
        side: f32,
    }
}

const SCENE: &str = r#"// The village.
#Village
Stats {
    // Half of the usual.
    health: 0.5,
    home: Spot { x: 1.0 },
}
// Not known here.
game::Patrol { speed: 2.5, points: [Point(1, 2)] }
Children [
    // The gate.
    #Gate
    Pair(1, 2.0)
    --
    #Well
    Mood::Calm
    Children [
        #Bucket
        Pair(3)
    ]
]
"#;

struct Fixture {
    app: App,
    files: Dir,
}

impl Fixture {
    fn new(files: &[(&'static str, &str)]) -> Self {
        Self::from_app(App::new(), files)
    }

    /// An app that loads the scenes of `files` without the types it does not have.
    fn leaving_out(files: &[(&'static str, &str)]) -> Self {
        let mut app = App::new();
        app.insert_resource(UnresolvedEntries::LeaveOut);
        Self::from_app(app, files)
    }

    fn from_app(mut app: App, files: &[(&'static str, &str)]) -> Self {
        let dir = Dir::default();
        for (path, text) in files {
            dir.insert_asset_text(Path::new(path), text);
        }
        let root = dir.clone();
        app.register_asset_source(
            AssetSourceId::Default,
            AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: root.clone() })),
        );
        app.add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin::default(),
            ScenePlugin,
            SceneDocumentPlugin,
        ))
        .register_type::<Name>()
        .register_type::<Children>()
        .register_type::<Stats>()
        .register_type::<Pair>()
        .register_type::<Mood>()
        .register_type::<Sealed>()
        .register_type::<LikedBy>();
        app.finish();
        app.cleanup();
        Self { app, files: dir }
    }

    fn open(&mut self, text: &str) -> Entity {
        let root = open_scene(self.app.world_mut(), text).unwrap();
        self.app.world_mut().entity_mut(root).insert(PreviewScene);
        self.update();
        root
    }

    fn update(&mut self) {
        for _ in 0..20 {
            self.app.update();
            std::thread::sleep(core::time::Duration::from_millis(1));
        }
    }

    fn write(&mut self, path: &'static str, text: &str) {
        self.files.insert_asset_text(Path::new(path), text);
        self.app.world().resource::<AssetServer>().reload(path);
        self.update();
    }

    fn world(&mut self) -> &mut World {
        self.app.world_mut()
    }

    fn scene(&mut self, name: &str) -> Entity {
        let world = self.app.world_mut();
        let mut nodes = world.query_filtered::<(Entity, &Name), With<SceneNode>>();
        let found = nodes.iter(world).find(|(_, own)| own.as_str() == name);
        found.unwrap().0
    }

    fn preview(&mut self, name: &str) -> Entity {
        let scene = self.scene(name);
        preview_of(self.app.world(), scene).unwrap()
    }

    fn get<C: Component + Clone>(&mut self, name: &str) -> Option<C> {
        let preview = self.preview(name);
        self.app.world().get::<C>(preview).cloned()
    }

    fn children(&mut self, name: &str) -> Vec<String> {
        let preview = self.preview(name);
        let world = self.app.world();
        let Some(children) = world.get::<Children>(preview) else {
            return Vec::new();
        };
        children
            .iter()
            .map(|child| {
                world
                    .get::<Name>(child)
                    .map_or("-".into(), ToString::to_string)
            })
            .collect()
    }

    fn text(&self, root: Entity) -> String {
        scene_text(self.app.world(), root).unwrap().unwrap()
    }

    fn edit<C: Reflect>(
        &mut self,
        name: &str,
        change: impl FnOnce(&mut C),
    ) -> Result<bool, EditSceneError> {
        let entity = self.scene(name);
        let edited = edit_component(self.world(), entity, TypeId::of::<C>(), |value| {
            change(value.downcast_mut::<C>().unwrap());
        });
        self.update();
        edited
    }

    /// The entity and the change tick of [`Name`] for each entity of the preview.
    fn snapshot(&mut self) -> Vec<(String, Entity, u32)> {
        let world = self.app.world_mut();
        let mut previews = world.query_filtered::<(Entity, Ref<Name>), With<PreviewOf>>();
        let mut previews = previews
            .iter(world)
            .map(|(entity, name)| (name.to_string(), entity, name.last_changed().get()))
            .collect::<Vec<_>>();
        previews.sort();
        previews
    }

    fn count<C: Component>(&mut self) -> usize {
        let world = self.app.world_mut();
        world.query::<&C>().iter(world).count()
    }
}

#[test]
fn an_unedited_scene_is_printed_as_it_was() {
    let mut world = World::new();
    let root = open_scene(&mut world, SCENE).unwrap();
    assert_eq!(scene_text(&world, root).unwrap().unwrap(), SCENE);
    let mut names = world.query_filtered::<&Name, With<SceneNode>>();
    let mut names = names.iter(&world).map(Name::as_str).collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["Bucket", "Gate", "Village", "Well"]);
    assert_eq!(scene_root(&world, root), Some(root));
}

#[test]
fn a_broken_scene_has_a_place_and_spawns_nothing() {
    let mut world = World::new();
    open_scene(&mut world, SCENE).unwrap();
    let count = world.entities().count_spawned();
    let error = |world: &mut World, text| open_scene(world, text).unwrap_err().location;
    let place = |line, column| Location { line, column };
    assert_eq!(error(&mut world, "#A\nPair(1, }"), place(2, 9));
    assert_eq!(error(&mut world, "#A\n  ?"), place(2, 3));
    assert_eq!(error(&mut world, "#A\nPair(1"), place(2, 7));
    assert_eq!(world.entities().count_spawned(), count);
}

#[test]
fn the_preview_has_what_can_be_resolved() {
    let mut fixture = Fixture::new(&[]);
    fixture.open(SCENE);
    let stats = fixture.get::<Stats>("Village").unwrap();
    assert_eq!((stats.health, stats.home.x), (0.5, 1.0));
    assert_eq!(fixture.children("Village"), ["Gate", "Well"]);
    assert_eq!(fixture.children("Well"), ["Bucket"]);
    assert_eq!(fixture.get::<Pair>("Bucket"), Some(Pair(3, 0.0)));
    let village = fixture.scene("Village");
    let problems = fixture.world().get::<SceneProblems>(village).unwrap();
    assert_eq!(problems.0.len(), 1);
    assert_eq!(problems.0[0].entry, 2);
    assert!(problems.0[0].message.contains("game::Patrol"));
    assert_eq!(problems.0[0].location.unwrap().line, 9);
    assert!(!fixture.world().entity(village).contains::<Stats>());
    let bucket = fixture.preview("Bucket");
    assert_eq!(
        previewed_entity(fixture.app.world(), bucket),
        Some(fixture.scene("Bucket"))
    );
}

#[test]
fn an_edit_keeps_comments_and_unknown_types() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    assert_eq!(
        fixture.edit::<Stats>("Village", |stats| {
            stats.health = 0.7;
            stats.home.y = 2.0;
        }),
        Ok(true)
    );
    let expected = SCENE
        .replace("0.5", "0.7")
        .replace("Spot { x: 1.0 }", "Spot { x: 1.0, y: 2.0 }");
    assert_eq!(fixture.text(root), expected);
    let stats = fixture.get::<Stats>("Village").unwrap();
    assert_eq!((stats.health, stats.home), (0.7, Spot { x: 1.0, y: 2.0 }));
}

#[test]
fn an_edit_leaves_the_rest_of_the_preview_alone() {
    let mut fixture = Fixture::new(&[]);
    fixture.open(SCENE);
    let before = fixture.snapshot();
    let gate = fixture.preview("Gate");
    let bucket = fixture.preview("Bucket");
    let tick = |fixture: &mut Fixture, entity: Entity| {
        let entity = fixture.world().entity(entity);
        entity.get_ref::<Pair>().unwrap().last_changed()
    };
    let (gate_tick, bucket_tick) = (tick(&mut fixture, gate), tick(&mut fixture, bucket));
    fixture.edit::<Pair>("Gate", |pair| pair.0 = 9).unwrap();
    assert_eq!(fixture.get::<Pair>("Gate"), Some(Pair(9, 2.0)));
    assert_eq!(fixture.snapshot(), before);
    assert_ne!(tick(&mut fixture, gate), gate_tick);
    assert_eq!(tick(&mut fixture, bucket), bucket_tick);
}

#[test]
fn an_edit_without_a_change_writes_nothing() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    assert_eq!(fixture.edit::<Pair>("Gate", |_| {}), Ok(false));
    assert_eq!(fixture.edit::<Pair>("Village", |_| {}), Ok(false));
    assert_eq!(fixture.text(root), SCENE);
}

#[test]
fn edits_write_every_kind_of_value() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A Stats { path: [Spot { x: 1.0 }] } Mood::Angry { level: 1 }");
    let edit = |fixture: &mut Fixture, change: fn(&mut Stats)| fixture.edit("A", change).unwrap();
    edit(&mut fixture, |stats| {
        stats.mark = Some(Spot { x: 0.1, y: 0.0 });
    });
    edit(&mut fixture, |stats| stats.path[0].y = 3.0);
    edit(&mut fixture, |stats| stats.path.push(Spot::default()));
    edit(&mut fixture, |stats| stats.title = "a \"b\"".into());
    let stats = fixture.get::<Stats>("A").unwrap();
    assert_eq!(stats.mark, Some(Spot { x: 0.1, y: 0.0 }));
    assert_eq!(stats.path, [Spot { x: 1.0, y: 3.0 }, Spot::default()]);
    assert_eq!(stats.title, "a \"b\"");
    edit(&mut fixture, |stats| stats.mark = None);
    assert_eq!(fixture.get::<Stats>("A").unwrap().mark, None);

    let mut mood = |mood: Mood| {
        let new = mood.clone();
        fixture.edit::<Mood>("A", |value| *value = new).unwrap();
        assert_eq!(fixture.get::<Mood>("A"), Some(mood));
    };
    mood(Mood::Angry {
        level: 2,
        at: Spot { x: 1.0, y: 0.0 },
    });
    mood(Mood::Tired(1.5, 2));
    mood(Mood::Calm);
    assert!(fixture.text(root).ends_with("Mood::Calm\n"));
}

#[test]
fn list_items_that_stay_keep_their_text() {
    let mut fixture = Fixture::new(&[]);
    let list = |items: &[&str]| {
        let items = items.iter().map(|item| match *item {
            "gate" => "        // The gate.\n        Spot { x: 1.0 },\n".to_string(),
            item => format!("        {item},\n"),
        });
        let items = items.collect::<String>();
        format!("#A\nStats {{\n    path: [\n{items}    ],\n}}\n")
    };
    let root = fixture.open(&list(&["gate", "Spot { y: 2.0 }"]));
    let mut change = |change: fn(&mut Vec<Spot>), expected: &[&str]| {
        let changed = fixture.edit::<Stats>("A", |stats| change(&mut stats.path));
        assert_eq!(changed, Ok(true));
        assert_eq!(fixture.text(root), list(expected));
    };
    let new = "Spot { x: 0.0, y: 0.0 }";
    change(
        |path| path.push(Spot::default()),
        &["gate", "Spot { y: 2.0 }", new],
    );
    change(|path| path.swap(0, 1), &["Spot { y: 2.0 }", "gate", new]);
    change(
        |path| {
            path.remove(0);
        },
        &["gate", new],
    );
}

#[test]
fn a_value_without_text_is_refused() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let edits: [fn(&mut Stats); 2] = [
        |stats| {
            stats.lookup.insert(1, 2);
        },
        |stats| stats.health = f32::NAN,
    ];
    for edit in edits {
        assert!(matches!(
            fixture.edit("Village", edit),
            Err(EditSceneError::Unwritable(_))
        ));
        assert_eq!(fixture.text(root), SCENE);
    }
}

#[test]
fn a_change_that_cannot_be_compared_is_refused() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A\nSealed\n");
    assert!(matches!(
        fixture.edit::<Sealed>("A", |sealed| sealed.secret.0 = 1),
        Err(EditSceneError::NotKept(_))
    ));
    assert_eq!(
        fixture.edit::<Sealed>("A", |sealed| sealed.size = 1),
        Ok(true)
    );
    assert_eq!(fixture.text(root), "#A\nSealed { size: 1 }\n");
}

#[test]
fn an_edit_goes_to_the_entry_that_sets_the_field() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A\nStats { health: 1.0 }\nStats { armor: 2 }\n");
    fixture
        .edit::<Stats>("A", |stats| {
            stats.health = 3.0;
            stats.home.x = 4.0;
        })
        .unwrap();
    assert_eq!(
        fixture.text(root),
        "#A\nStats { health: 3.0 }\nStats { armor: 2, home: Spot { x: 4.0 } }\n"
    );
}

#[test]
fn an_edit_of_a_missing_component_adds_an_entry() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A\nChildren [\n    #B\n]\n");
    fixture.edit::<Pair>("A", |pair| pair.1 = 2.0).unwrap();
    assert_eq!(
        fixture.text(root),
        "#A\nPair(0, 2.0)\nChildren [\n    #B\n]\n"
    );
    assert_eq!(fixture.get::<Pair>("A"), Some(Pair(0, 2.0)));
}

#[test]
fn added_and_removed_entries_reach_the_preview() {
    let mut fixture = Fixture::new(&[]);
    fixture.open(SCENE);
    let gate = fixture.scene("Gate");
    let well = fixture.scene("Well");
    let before = fixture.snapshot();
    let entry = BsnEntry::FromTemplatePatch(BsnType::path(["Mood", "Calm"]));
    assert!(insert_entry(fixture.world(), gate, 9, entry.into()));
    fixture.update();
    assert_eq!(fixture.get::<Mood>("Gate"), Some(Mood::Calm));
    assert_eq!(fixture.snapshot(), before);

    remove_entry(fixture.world(), well, 1).unwrap();
    fixture.update();
    assert_eq!(fixture.get::<Mood>("Well"), None);
    assert_eq!(fixture.children("Village"), ["Gate", "Well"]);
    assert_eq!(fixture.children("Well"), ["Bucket"]);
    let unchanged = |snapshot: Vec<(String, Entity, u32)>| {
        let others = snapshot.into_iter().filter(|(name, ..)| name != "Well");
        others.collect::<Vec<_>>()
    };
    assert_eq!(unchanged(fixture.snapshot()), unchanged(before));
}

#[test]
fn an_entity_is_renamed() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("Pair(1)");
    assert_eq!(fixture.scene("Pair"), root);
    rename_scene_entity(fixture.world(), root, "Two").unwrap();
    rename_scene_entity(fixture.world(), root, "Three").unwrap();
    assert!(rename_scene_entity(fixture.world(), root, "two words").is_err());
    fixture.update();
    assert_eq!(fixture.scene("Three"), root);
    assert_eq!(fixture.get::<Name>("Three").unwrap().as_str(), "Three");
    assert_eq!(fixture.text(root), "#Three\nPair(1)\n");
}

#[test]
fn a_list_with_entities_is_not_removed() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A LikedBy [] Children [#B]");
    assert!(remove_entry(fixture.world(), root, 2).is_none());
    assert!(remove_entry(fixture.world(), root, 1).is_some());
    fixture.update();
    assert_eq!(fixture.children("A"), ["B"]);
    assert_eq!(fixture.text(root), "#A\nChildren [\n    #B\n]\n");
}

#[test]
fn added_moved_and_removed_entities_reach_the_preview() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let before = fixture.snapshot();
    let (gate, well) = (fixture.scene("Gate"), fixture.scene("Well"));

    let new = Vec::from([BsnEntry::Name("Tree".into()).into()]);
    let tree = spawn_scene_entity(
        fixture.world(),
        bevy_bsn::types::Bsn { entries: new }.into(),
    );
    let place = |parent, index| ScenePlace {
        parent,
        list: 0,
        index,
    };
    move_scene_entity(fixture.world(), tree, place(root, 1)).unwrap();
    fixture.update();
    assert_eq!(fixture.children("Village"), ["Gate", "Tree", "Well"]);

    move_scene_entity(fixture.world(), gate, place(well, 0)).unwrap();
    fixture.update();
    assert_eq!(fixture.children("Village"), ["Tree", "Well"]);
    assert_eq!(fixture.children("Well"), ["Gate", "Bucket"]);

    assert_eq!(
        move_scene_entity(fixture.world(), well, place(gate, 0)),
        Err(PlaceError::MissingList(0))
    );
    let list = children_list(fixture.world(), gate).unwrap();
    assert_eq!(
        move_scene_entity(fixture.world(), well, place(gate, list)),
        Err(PlaceError::BelowItself)
    );

    let moved = detach_scene_entity(fixture.world(), tree).unwrap();
    assert_eq!(moved, place(root, 0));
    fixture.update();
    assert_eq!(fixture.children("Village"), ["Well"]);
    assert_eq!(fixture.snapshot(), before);

    fixture.world().despawn(well);
    fixture.update();
    assert_eq!(fixture.children("Village"), Vec::<String>::new());
    assert_eq!(fixture.count::<PreviewOf>(), 1);
}

#[test]
fn an_entity_is_not_moved_into_another_scene() {
    let mut fixture = Fixture::new(&[]);
    let first = fixture.open("#First\nChildren [\n    #Kept\n]\n");
    let second = open_scene(fixture.world(), "#Second\nChildren [\n    #Other\n]\n").unwrap();
    let texts = [first, second].map(|root| fixture.text(root));
    let kept = fixture.scene("Kept");
    let place = ScenePlace {
        parent: second,
        list: 0,
        index: 0,
    };
    let moved = move_scene_entity(fixture.world(), kept, place);
    assert_eq!(moved, Err(PlaceError::OtherScene));
    assert_eq!([first, second].map(|root| fixture.text(root)), texts);
}

#[test]
fn other_relationships_are_previewed() {
    let mut fixture = Fixture::new(&[]);
    fixture.open("#A LikedBy [#B -- #C] Children [#D]");
    let a = fixture.preview("A");
    let b = fixture.preview("B");
    let d = fixture.preview("D");
    let world = fixture.world();
    assert_eq!(world.get::<Likes>(b).unwrap().0, a);
    assert!(!world.entity(b).contains::<ChildOf>());
    assert_eq!(world.get::<ChildOf>(d).unwrap().parent(), a);

    let (a, b) = (fixture.scene("A"), fixture.scene("B"));
    let place = ScenePlace {
        parent: a,
        list: 1,
        index: 0,
    };
    move_scene_entity(fixture.world(), b, place).unwrap();
    fixture.update();
    assert_eq!(fixture.children("A"), ["B", "D"]);
    let b = fixture.preview("B");
    assert!(!fixture.world().entity(b).contains::<Likes>());
}

#[test]
fn an_included_scene_is_updated_when_its_file_changes() {
    let mut fixture = Fixture::new(&[("base.bsn", "#Base Pair(1, 5.0) Children [#Inner]")]);
    let root = fixture.open("#A Children [:\"base.bsn\" #House Pair(2) Children [#Own] -- #Other]");
    assert_eq!(fixture.get::<Pair>("House"), Some(Pair(2, 5.0)));
    assert_eq!(fixture.children("House"), ["Inner", "Own"]);
    let own = fixture.preview("Own");
    let other = fixture.preview("Other");
    let text = fixture.text(root);

    fixture.write(
        "base.bsn",
        "Pair(1, 6.0) Mood::Calm Children [#Inner -- #Second]",
    );
    assert_eq!(fixture.get::<Pair>("House"), Some(Pair(2, 6.0)));
    assert_eq!(fixture.get::<Mood>("House"), Some(Mood::Calm));
    assert_eq!(fixture.children("House"), ["Inner", "Second", "Own"]);
    assert_eq!(fixture.children("A"), ["House", "Other"]);
    assert_eq!(fixture.preview("Own"), own);
    assert_eq!(fixture.preview("Other"), other);
    assert_eq!(fixture.text(root), text);

    let house = fixture.preview("House");
    fixture.write("base.bsn", "Pair(");
    assert_eq!(fixture.preview("House"), house);
    let scene = fixture.scene("House");
    let problems = fixture.world().get::<SceneProblems>(scene).unwrap();
    assert_eq!(problems.0[0].entry, 0);
    fixture.write("base.bsn", "Pair(1, 7.0)");
    assert_eq!(fixture.get::<Pair>("House"), Some(Pair(2, 7.0)));
    assert!(!fixture.world().entity(scene).contains::<SceneProblems>());
}

#[test]
fn an_edit_over_an_included_scene_writes_only_the_change() {
    let mut fixture = Fixture::new(&[("base.bsn", "Stats { health: 1.0, armor: 2 }")]);
    let root = fixture.open(":\"base.bsn\"\n#A\n");
    fixture.edit::<Stats>("A", |stats| stats.armor = 3).unwrap();
    assert_eq!(
        fixture.text(root),
        ":\"base.bsn\"\n#A\nStats { armor: 3 }\n"
    );
    let stats = fixture.get::<Stats>("A").unwrap();
    assert_eq!((stats.health, stats.armor), (1.0, 3));
}

#[test]
fn a_missing_included_scene_is_a_problem() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(":\"gone.bsn\" #A Pair(1)");
    assert_eq!(fixture.get::<Pair>("A"), Some(Pair(1, 0.0)));
    let problems = fixture.world().get::<SceneProblems>(root).unwrap();
    assert!(problems.0[0].message.contains("gone.bsn"));
}

#[test]
fn a_change_to_the_preview_never_reaches_the_scene() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let gate = fixture.preview("Gate");
    let bucket = fixture.preview("Bucket");
    fixture
        .world()
        .entity_mut(gate)
        .insert((Pair(7, 7.0), Mood::Calm, Name::new("X")));
    fixture.world().despawn(bucket);
    fixture.update();
    assert_eq!(fixture.text(root), SCENE);
    assert_ne!(fixture.preview("Bucket"), bucket);
    assert_eq!(fixture.children("Well"), ["Bucket"]);
}

#[test]
fn closing_a_scene_or_its_preview_despawns_the_preview() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    fixture.world().entity_mut(root).remove::<PreviewScene>();
    fixture.update();
    assert_eq!(fixture.count::<PreviewOf>(), 0);
    assert_eq!(fixture.count::<SceneProblems>(), 0);
    fixture.world().entity_mut(root).insert(PreviewScene);
    fixture.update();
    assert_eq!(fixture.count::<PreviewOf>(), 4);
    fixture.world().despawn(root);
    fixture.update();
    assert_eq!(fixture.count::<PreviewOf>(), 0);
    assert_eq!(fixture.count::<SceneNode>(), 0);
}

#[test]
fn only_the_entry_with_the_mistake_is_left_out() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A Stats { health: 1 } Stats { armor: 2 } Pair(1) Gone Name");
    assert_eq!(fixture.get::<Pair>("A"), Some(Pair(1, 0.0)));
    assert_eq!(fixture.get::<Stats>("A").unwrap().armor, 2);
    let problems = fixture.world().get::<SceneProblems>(root).unwrap();
    let entries = problems.0.iter().map(|problem| problem.entry);
    assert_eq!(entries.collect::<Vec<_>>()[..2], [1, 4]);
}

#[test]
fn parts_are_listed_in_order() {
    let mut fixture = Fixture::new(&[]);
    fixture.open(SCENE);
    let village = fixture.scene("Village");
    let parts = scene_parts(fixture.world(), village);
    let [ScenePart::Name { name, .. }, ScenePart::Component(stats), ScenePart::Unresolved {
        name: unknown,
        fields,
        ..
    }] = parts.as_slice()
    else {
        panic!("three parts")
    };
    assert_eq!(name, "Village");
    assert_eq!(
        stats.value().try_downcast_ref::<Stats>().unwrap().health,
        0.5
    );
    assert_eq!(unknown, "game::Patrol");
    let field = |name: &str, value: &str| (name.to_string(), value.to_string());
    assert_eq!(
        *fields,
        vec![field("speed", "2.5"), field("points", "[Point(1, 2)]")]
    );
}

#[test]
fn numbers_are_written_with_their_own_text() {
    let world = {
        let mut world = World::new();
        world.init_resource::<AppTypeRegistry>();
        world
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    assert_eq!(value_to_bsn(&0.1f32, &registry), Ok(BsnValue::Float(0.1)));
    assert_eq!(value_text(&BsnValue::Float(1.0)), "1.0");
    assert!(value_to_bsn(&(1, 2), &registry).is_err());
}

const TWINS: &str = "#A
Stats {
    path: [
        // First.
        Spot { x: 1.0 },
        // Second.
        Spot { x: 1.0 },
        Spot { y: 2.0 },
    ],
}
";

fn change_path(
    fixture: &mut Fixture,
    change: ListChange,
    edit: impl FnOnce(&mut Vec<Spot>),
) -> Result<bool, EditSceneError> {
    let entity = fixture.scene("A");
    let stats = SceneComponent::Own(TypeId::of::<Stats>());
    edit_scene_items(fixture.world(), entity, &stats, "path", |value| {
        edit(&mut value.try_downcast_mut::<Stats>().unwrap().path);
        Some(change)
    })
}

#[test]
fn equal_items_keep_their_own_comments_when_one_is_removed_or_moved() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(TWINS);
    let swap = ListChange::Move { from: 0, to: 1 };
    assert_eq!(
        change_path(&mut fixture, swap, |path| path.swap(0, 1)),
        Ok(true)
    );
    let swapped = TWINS
        .replace("First", "1")
        .replace("Second", "First")
        .replace('1', "Second")
        .replace("x: Second.0", "x: 1.0");
    assert_eq!(fixture.text(root), swapped);
    let back = change_path(&mut fixture, swap, |path| path.swap(0, 1));
    assert_eq!(back, Ok(true));
    assert_eq!(fixture.text(root), TWINS);

    let remove = ListChange::Remove(0);
    change_path(&mut fixture, remove, |path| {
        path.remove(0);
    })
    .unwrap();
    let left = TWINS.replace("        // First.\n        Spot { x: 1.0 },\n", "");
    assert_eq!(fixture.text(root), left);

    let twin = Spot { x: 1.0, y: 0.0 };
    let add = ListChange::Add(0);
    change_path(&mut fixture, add, |path| path.insert(0, twin)).unwrap();
    let added = left.replacen("[\n", "[\n        Spot { x: 1.0, y: 0.0 },\n", 1);
    assert_eq!(fixture.text(root), added);
}

#[test]
fn moving_equal_items_without_comments_changes_nothing() {
    for text in [
        "#A\nStats { path: [Spot { x: 1.0 }, Spot { x: 1.0 }] }\n",
        "#A\nStats\n",
    ] {
        let mut fixture = Fixture::new(&[]);
        let root = fixture.open(text);
        let moved = change_path(&mut fixture, ListChange::Move { from: 0, to: 1 }, |_| {});
        assert_eq!(moved, Ok(false));
        assert_eq!(fixture.text(root), text);
    }
}

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Readings(Vec<Reading>);

#[derive(Reflect)]
#[reflect(Default)]
struct Reading {
    value: f32,
    ranges: [f32; 2],
    day: u32,
}

impl Default for Reading {
    fn default() -> Self {
        Self {
            value: f32::NAN,
            ranges: [f32::NAN, 1.0],
            day: 0,
        }
    }
}

#[test]
fn items_that_are_not_equal_to_themselves_keep_their_text() {
    let text = |items: &[&str]| {
        let items = items.iter().map(|item| format!("        {item},\n"));
        format!(
            "#A\nReadings(\n    [\n{}    ],\n)\n",
            items.collect::<String>()
        )
    };
    let first = "// First.\n        Reading { day: 1 }";
    let second = "// Second.\n        Reading { day: 2 }";
    let mut app = App::new();
    app.register_type::<Readings>();
    let mut fixture = Fixture::from_app(app, &[]);
    let root = fixture.open(&text(&[first, second]));
    fixture
        .edit::<Readings>("A", |readings| {
            assert!(readings.0[0].value.is_nan());
            readings.0.remove(0);
        })
        .unwrap();
    assert_eq!(fixture.text(root), text(&[second]));

    let root = fixture.open(&text(&[first, second]).replace("#A", "#B"));
    let entity = fixture.scene("B");
    let readings = SceneComponent::Own(TypeId::of::<Readings>());
    edit_scene_items(fixture.world(), entity, &readings, "0", |value| {
        value.try_downcast_mut::<Readings>().unwrap().0.swap(0, 1);
        Some(ListChange::Move { from: 0, to: 1 })
    })
    .unwrap();
    let moved = text(&[second, first]).replace("#A", "#B");
    assert_eq!(fixture.text(root), moved);
}
