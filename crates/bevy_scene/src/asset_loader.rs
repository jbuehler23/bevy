use crate::{
    convert_to_asset, hash_scene_text, scene_origin::record_origins, BsnConverter,
    DynamicSceneError, RecordSceneOrigins, ScenePatch,
};
use alloc::sync::Arc;
use bevy_asset::{io::Reader, AssetLoader, LoadContext, ReflectHandle};
use bevy_bsn::{
    parse_stream::{ParseError, ParseStream},
    span::Span,
    types::BsnRoot,
};
use bevy_ecs::{
    reflect::AppTypeRegistry,
    resource::Resource,
    world::{FromWorld, World},
};
use bevy_reflect::TypePath;
use core::{cell::Cell, str::Utf8Error};
use std::io::Error as IoError;
use thiserror::Error;
use tracing::warn;

/// What a [`BsnLoader`] does with an entry that does not match the types of the app.
///
/// Insert this before the [`ScenePlugin`](crate::ScenePlugin) is added.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnresolvedEntries {
    /// The scene fails to load.
    #[default]
    Fail,
    /// The entry is left out of the scene, with a warning. If only some of its fields are not part of the type, those are
    /// left out instead. This is for tools that load the scenes of an app without its types. All entries are kept in
    /// [`ScenePatch::bsn`].
    LeaveOut,
}

/// An [`AssetLoader`] that loads `.bsn` files as [`ScenePatch`] assets.
///
/// Included scenes are dependencies of the scene. Assets in the fields of components start loading together with the scene,
/// but the scene does not wait for them. If an included scene is loaded again, the scenes that include it are too.
#[derive(TypePath)]
pub struct BsnLoader {
    type_registry: AppTypeRegistry,
    unresolved_entries: UnresolvedEntries,
    records_origins: bool,
}

impl FromWorld for BsnLoader {
    fn from_world(world: &mut World) -> Self {
        Self {
            type_registry: world.resource::<AppTypeRegistry>().clone(),
            unresolved_entries: world
                .get_resource::<UnresolvedEntries>()
                .copied()
                .unwrap_or_default(),
            records_origins: world.contains_resource::<RecordSceneOrigins>(),
        }
    }
}

/// An error that occurs when loading a `.bsn` file or another file with BSN.
#[derive(Error, Debug)]
pub enum BsnLoaderError {
    /// The file cannot be read.
    #[error(transparent)]
    Io(#[from] IoError),
    /// The file is not text.
    #[error(transparent)]
    Utf8(#[from] Utf8Error),
    /// The text is not valid BSN.
    #[error(transparent)]
    Parse(#[from] ParseError),
    /// The BSN does not match the types of the app.
    #[error(transparent)]
    Scene(#[from] DynamicSceneError),
    /// The file is for an asset and has something else or several entries, see [`BsnAssetLoader`](crate::BsnAssetLoader).
    #[error("The file needs a single asset, such as `Cuboid {{ .. }}`")]
    NotAnAsset,
}

impl AssetLoader for BsnLoader {
    type Asset = ScenePatch;
    type Settings = ();
    type Error = BsnLoaderError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &Self::Settings,
        load_context: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = str::from_utf8(&bytes)?;
        let root = ParseStream::from(Span::from(text)).parse::<BsnRoot>()?;
        let type_registry = self.type_registry.read();
        let mut asset_server = load_context.asset_server();
        let is_whole = Cell::new(true);
        let mut on_unknown = |error| {
            warn!("Left out a field in '{}': {error}", load_context.path());
            is_whole.set(false);
        };
        let asset_values = load_context.asset_server();
        let mut add_asset_value = |handle: &ReflectHandle, value| {
            let asset = convert_to_asset(&type_registry, handle.asset_type_id(), value)?;
            handle.queue_add(asset_values, asset)
        };
        let mut converter = BsnConverter::new(&type_registry, &mut asset_server)
            .add_asset_values(&mut add_asset_value);
        if self.unresolved_entries == UnresolvedEntries::LeaveOut {
            converter = converter.leave_out_unknown_fields(&mut on_unknown);
        }
        let scene =
            converter.convert_scene_with(&root.0, &mut |_, error| match self.unresolved_entries {
                UnresolvedEntries::Fail => Err(error),
                UnresolvedEntries::LeaveOut => {
                    warn!("Left out an entry of '{}': {error}", load_context.path());
                    is_whole.set(false);
                    Ok(())
                }
            });
        let mut scene = scene?;
        if self.records_origins && is_whole.get() {
            record_origins(&mut scene, &load_context.path().to_string(), &bytes);
        }
        let mut patch = ScenePatch::load_with(load_context, scene);
        patch.text = Some(hash_scene_text(&bytes));
        if self.unresolved_entries == UnresolvedEntries::LeaveOut {
            patch.bsn = Some(Arc::new(root));
        }
        Ok(patch)
    }

    fn extensions(&self) -> &[&str] {
        &["bsn"]
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        self as bevy_scene, bsn, hash_scene_text, CachedSceneAsset, RecordSceneOrigins, Scene,
        SceneOrigin, ScenePatch, ScenePatchInstance, ScenePlugin, UnresolvedEntries, WorldSceneExt,
    };
    use bevy_app::{App, TaskPoolPlugin};
    use bevy_asset::{
        io::{
            memory::{Dir, MemoryAssetReader},
            AssetSourceBuilder, AssetSourceId,
        },
        Asset, AssetApp, AssetPlugin, AssetServer, Assets, Handle, HandleTemplate, LoadState,
    };
    use bevy_ecs::{prelude::*, reflect::ReflectComponentFns, template::TemplateContext};
    use bevy_reflect::{prelude::*, TypePath};
    use core::any::TypeId;
    use std::path::Path;

    #[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
    #[reflect(Component, Default)]
    struct Stats {
        health: f32,
        armor: u8,
        title: String,
        boss: bool,
        home: Spot,
        path: Vec<Spot>,
        tags: [u32; 2],
        corners: Vec<[Spot; 2]>,
        target: Option<f64>,
        mark: Option<Spot>,
        mood: Option<Mood>,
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
    struct Marker;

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
        Lost {
            need: Need,
        },
    }

    #[derive(Reflect, Clone, PartialEq, Debug)]
    struct Need {
        a: u32,
    }

    #[derive(Component, Reflect, Default, Debug)]
    #[reflect(Component, Default)]
    struct NotClone(Vec<u32>);

    #[derive(Component, Reflect, Clone, PartialEq, Debug)]
    #[reflect(Component)]
    struct NoDefault {
        a: u32,
        b: Spot,
    }

    #[derive(Asset, TypePath)]
    struct Picture;

    #[derive(Component, Reflect, Default, Clone)]
    #[reflect(Component, Default)]
    struct Frame {
        picture: Handle<Picture>,
        back: Option<Handle<Picture>>,
        more: Vec<Handle<Picture>>,
    }

    #[derive(Component, Reflect, FromTemplate)]
    #[reflect(Component)]
    struct Poster(Handle<Picture>, u32);

    #[derive(Asset, Reflect, Default, Clone)]
    #[reflect(Default)]
    struct Drawing {
        lines: u32,
        under: Option<Handle<Picture>>,
        spot: Spot,
    }

    #[derive(Reflect, Default)]
    #[reflect(Default)]
    struct Square {
        size: u32,
    }

    #[derive(Component, Reflect, Default, Clone)]
    #[reflect(Component, Default)]
    struct Wall {
        drawing: Handle<Drawing>,
        other: Option<Handle<Drawing>>,
    }

    #[derive(Component, Reflect)]
    #[reflect(Component, FromTemplate)]
    struct Board(Handle<Drawing>);

    #[derive(Reflect, Default)]
    #[reflect(Template, Default)]
    struct BoardTemplate(HandleTemplate<Drawing>);

    impl FromTemplate for Board {
        type Template = BoardTemplate;
    }

    impl Template for BoardTemplate {
        type Output = Board;

        fn build_template(&self, context: &mut TemplateContext) -> Result<Board> {
            Ok(Board(self.0.build_template(context)?))
        }

        fn clone_template(&self) -> Self {
            Self(self.0.clone_template())
        }
    }

    #[derive(Component, Reflect)]
    #[relationship(relationship_target = LikedBy)]
    #[reflect(Component)]
    struct Likes(Entity);

    #[derive(Component, Reflect, Default)]
    #[relationship_target(relationship = Likes)]
    #[reflect(Component, RelationshipTarget)]
    struct LikedBy(Vec<Entity>);

    #[derive(Component, Reflect, PartialEq, Debug)]
    #[reflect(Component, FromTemplate)]
    struct Doubled(u32);

    #[derive(Reflect, Default)]
    #[reflect(Template, Default)]
    struct DoubledTemplate {
        half: u32,
    }

    impl FromTemplate for Doubled {
        type Template = DoubledTemplate;
    }

    impl Template for DoubledTemplate {
        type Output = Doubled;

        fn build_template(&self, _context: &mut TemplateContext) -> Result<Doubled> {
            Ok(Doubled(self.half * 2))
        }

        fn clone_template(&self) -> Self {
            Self { half: self.half }
        }
    }

    #[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
    #[reflect(Component, Default)]
    struct Holder<T: Reflect + TypePath + Default + Clone + PartialEq> {
        value: T,
        other: Option<Wrap<T>>,
    }

    #[derive(Reflect, Default, Clone, PartialEq, Debug)]
    #[reflect(Default)]
    struct Wrap<T: Default>(T);

    mod other {
        use bevy_ecs::prelude::*;
        use bevy_reflect::prelude::*;

        #[derive(Component, Reflect, Default, Clone)]
        #[reflect(Component, Default)]
        pub struct Marker;
    }

    fn test_app(files: &[(&str, &str)]) -> (App, Dir) {
        test_app_with(files, UnresolvedEntries::Fail)
    }

    fn test_app_with(files: &[(&str, &str)], unresolved_entries: UnresolvedEntries) -> (App, Dir) {
        test_app_from(App::new(), files, unresolved_entries)
    }

    fn test_app_from(
        mut app: App,
        files: &[(&str, &str)],
        unresolved_entries: UnresolvedEntries,
    ) -> (App, Dir) {
        app.insert_resource(unresolved_entries);
        let dir = Dir::default();
        for (path, text) in files {
            dir.insert_asset_text(Path::new(path), text);
        }
        let root = dir.clone();
        app.register_asset_source(
            AssetSourceId::Default,
            AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: root.clone() })),
        )
        .add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin::default(),
            ScenePlugin,
        ))
        .init_asset::<Picture>()
        .init_asset::<Drawing>()
        .register_asset_reflect::<Drawing>()
        .register_type::<Square>()
        .register_type_conversion(|square: Square| match square.size {
            0 => Err(square),
            size => Ok(Drawing {
                lines: 4 * size,
                ..Default::default()
            }),
        })
        .register_type::<Wall>()
        .register_type::<Board>()
        .register_type::<BoardTemplate>()
        .register_type::<Stats>()
        .register_type::<Pair>()
        .register_type::<Marker>()
        .register_type::<Mood>()
        .register_type::<NotClone>()
        .register_type::<NoDefault>()
        .register_type::<Frame>()
        .register_type::<Poster>()
        .register_type::<Holder<f32>>()
        .register_type::<Holder<Spot>>()
        .register_type::<LikedBy>()
        .register_type::<Children>()
        .register_type::<Name>();
        app.finish();
        app.cleanup();
        (app, dir)
    }

    fn update(app: &mut App) {
        for _ in 0..20 {
            app.update();
            std::thread::sleep(core::time::Duration::from_millis(1));
        }
    }

    fn spawn(app: &mut App, scene: impl Scene) -> Entity {
        let entity = app.world_mut().queue_spawn_scene(scene).id();
        update(app);
        entity
    }

    fn spawn_text(text: &str) -> (App, Entity) {
        let (mut app, _) = test_app(&[("scene.bsn", text)]);
        let handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("scene.bsn");
        let entity = spawn(&mut app, CachedSceneAsset::from("scene.bsn"));
        let assets = app.world().resource::<AssetServer>();
        if let LoadState::Failed(error) = assets.load_state(&handle) {
            panic!("{error}");
        }
        (app, entity)
    }

    fn load_error(text: &str) -> String {
        let (mut app, _) = test_app(&[("scene.bsn", text)]);
        let handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("scene.bsn");
        update(&mut app);
        match app.world().resource::<AssetServer>().load_state(&handle) {
            LoadState::Failed(error) => error.to_string(),
            state => panic!("{state:?}"),
        }
    }

    #[test]
    fn components_can_have_generic_arguments() {
        let (app, entity) = spawn_text(
            "Holder<f32> { value: 1.0, other: Wrap<f32>(2.0) } Holder::<Spot> { value: Spot { x: 3.0 } }",
        );
        let entity = app.world().entity(entity);
        let number = entity.get::<Holder<f32>>().unwrap();
        assert_eq!((number.value, &number.other), (1.0, &Some(Wrap(2.0))));
        assert_eq!(entity.get::<Holder<Spot>>().unwrap().value.x, 3.0);
    }

    #[test]
    fn unresolved_entries_can_be_left_out() {
        let files = [
            ("scene.bsn", ":\"base.bsn\" Gone Pair(1, 2.0, 3)"),
            (
                "base.bsn",
                "Marker { a: 1 } Stats { health: true } Mood::Calm Children [ Gone ]",
            ),
        ];
        let (mut app, _) = test_app_with(&files, UnresolvedEntries::LeaveOut);
        let handle = app.world().resource::<AssetServer>().load("scene.bsn");
        let entity = spawn(&mut app, CachedSceneAsset::from("scene.bsn"));
        let entity = app.world().entity(entity);
        assert_eq!(entity.get::<Pair>(), Some(&Pair(1, 2.0)));
        assert_eq!(entity.get::<Mood>(), Some(&Mood::Calm));
        assert_eq!(entity.get::<Children>().unwrap().len(), 1);
        assert!(entity.contains::<Marker>());
        assert!(!entity.contains::<Stats>());

        let patches = app.world().resource::<Assets<ScenePatch>>();
        let bsn = patches.get(&handle).unwrap().bsn.as_ref().unwrap();
        assert_eq!(bsn.0.entries.len(), 3);
    }

    fn recording_app(files: &[(&str, &str)], unresolved_entries: UnresolvedEntries) -> App {
        let mut app = App::new();
        app.insert_resource(RecordSceneOrigins);
        test_app_from(app, files, unresolved_entries).0
    }

    fn origins(app: &mut App) -> Vec<(u32, String, u32)> {
        let world = app.world_mut();
        let mut origins = world
            .query::<(&Pair, &SceneOrigin)>()
            .iter(world)
            .map(|(pair, origin)| (pair.0, origin.scene.clone(), origin.index))
            .collect::<Vec<_>>();
        origins.sort();
        origins
    }

    #[test]
    fn entities_know_their_place_in_the_file() {
        let room = r#"Pair(0) Children [ #Same Pair(1) Children [ Pair(2) ] -- #Same Pair(3) ] LikedBy [ Pair(4) -- :"lamp.bsn" Pair(5) Children [ Pair(6) ] ]"#;
        let lamp = "Pair(50) Children [ Pair(51) ]";
        let files = [("room.bsn", room), ("lamp.bsn", lamp)];
        let mut app = recording_app(&files, UnresolvedEntries::Fail);
        let root = spawn(&mut app, CachedSceneAsset::from("room.bsn"));
        let expected = [
            (0, "room.bsn", 0),
            (1, "room.bsn", 1),
            (2, "room.bsn", 2),
            (3, "room.bsn", 3),
            (4, "room.bsn", 4),
            (5, "room.bsn", 5),
            (6, "room.bsn", 6),
            (51, "lamp.bsn", 1),
        ];
        assert_eq!(
            origins(&mut app),
            expected.map(|(pair, scene, index)| (pair, scene.to_string(), index))
        );
        let origin = app.world().get::<SceneOrigin>(root).unwrap().clone();
        assert_eq!(origin.text, hash_scene_text(room.as_bytes()));
        assert!(origin.included.is_empty());

        let clone = app.world_mut().entity_mut(root).clone_and_spawn();
        assert!(app.world().get::<Pair>(clone).is_some());
        assert!(app.world().get::<SceneOrigin>(clone).is_none());
    }

    #[test]
    fn entities_know_the_texts_that_they_include() {
        let room = r#"Pair(0) Children [ :"lamp.bsn" Pair(1) -- Pair(2) ]"#;
        let lamp = r#":"bulb.bsn" Pair(50) Children [ Pair(51) ]"#;
        let files = [
            ("room.bsn", room),
            ("lamp.bsn", lamp),
            ("bulb.bsn", "Pair(60)"),
        ];
        let mut app = recording_app(&files, UnresolvedEntries::Fail);
        let handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("lamp.bsn");
        spawn(&mut app, CachedSceneAsset::from("room.bsn"));
        let world = app.world_mut();
        let mut origins = world.query::<(&Pair, &SceneOrigin)>();
        for (pair, origin) in origins.iter(world) {
            let expected: &[&str] = match pair.0 {
                1 => &[lamp, "Pair(60)"],
                _ => &[],
            };
            let expected = expected.iter().map(|text| hash_scene_text(text.as_bytes()));
            assert_eq!(origin.included, expected.collect::<Vec<_>>(), "{pair:?}");
        }
        let patches = world.resource::<Assets<ScenePatch>>();
        let patch = patches.get(&handle).unwrap();
        assert_eq!(patch.text, Some(hash_scene_text(lamp.as_bytes())));
    }

    #[test]
    fn scenes_with_left_out_entries_have_no_origins() {
        let files = [("room.bsn", "Pair(0) Gone [ Pair(1) ] Children [ Pair(2) ]")];
        let mut app = recording_app(&files, UnresolvedEntries::LeaveOut);
        let root = spawn(&mut app, CachedSceneAsset::from("room.bsn"));
        assert!(app.world().get::<Pair>(root).is_some());
        assert!(origins(&mut app).is_empty());
    }

    #[test]
    fn origins_are_recorded_only_on_request() {
        let (app, root) = spawn_text("Pair(0)");
        assert!(app.world().get::<Pair>(root).is_some());
        assert!(app.world().get::<SceneOrigin>(root).is_none());
    }

    #[test]
    fn components_keep_the_defaults_of_fields_that_are_not_written() {
        let (app, entity) = spawn_text(
            r#"
            // a comment
            #Boss
            Stats {
                health: 1.5,
                title: "big",
                boss: true,
                home: Spot { y: 2.0 },
                path: [Spot { x: 1.0 }, Spot { x: 2.0, y: 3.0 }],
                tags: [4, 5],
                corners: [[Spot, Spot { x: 1.0 }]],
                target: Some(6.0),
            }
            Pair(7)
            bevy_scene::asset_loader::tests::Marker
            NotClone([1, 2])
            NoDefault { b: Spot { x: 1.0 }, a: 1 }
            "#,
        );
        let entity = app.world().entity(entity);
        assert_eq!(entity.get::<Name>().unwrap().as_str(), "Boss");
        let spot = |x, y| Spot { x, y };
        assert_eq!(
            entity.get::<Stats>().unwrap(),
            &Stats {
                health: 1.5,
                armor: 0,
                title: "big".into(),
                boss: true,
                home: spot(0.0, 2.0),
                path: vec![spot(1.0, 0.0), spot(2.0, 3.0)],
                tags: [4, 5],
                corners: vec![[spot(0.0, 0.0), spot(1.0, 0.0)]],
                target: Some(6.0),
                mark: None,
                mood: None,
            }
        );
        assert_eq!(entity.get::<Pair>(), Some(&Pair(7, 0.0)));
        assert!(entity.contains::<Marker>());
        assert_eq!(entity.get::<NotClone>().unwrap().0, [1, 2]);
        assert_eq!(
            entity.get::<NoDefault>(),
            Some(&NoDefault {
                a: 1,
                b: spot(1.0, 0.0)
            })
        );
    }

    #[test]
    fn enum_variants() {
        for (text, mood) in [
            ("Mood::Calm", Mood::Calm),
            (
                "bevy_scene::asset_loader::tests::Mood::Angry { at: Spot { y: 1.0 } }",
                Mood::Angry {
                    level: 0,
                    at: Spot { x: 0.0, y: 1.0 },
                },
            ),
            ("Mood::Tired(1.0)", Mood::Tired(1.0, 0)),
            ("Mood::Tired(1.0, 2) Mood::Tired(3.0)", Mood::Tired(3.0, 2)),
            (
                "Mood::Lost { need: Need { a: 1 } }",
                Mood::Lost {
                    need: Need { a: 1 },
                },
            ),
        ] {
            let (app, entity) = spawn_text(text);
            assert_eq!(app.world().get::<Mood>(entity), Some(&mood), "{text}");
        }
    }

    #[test]
    fn optional_structs_and_enums() {
        for text in [
            "Stats { mark: Spot { x: 1.0 }, mood: Mood::Tired(2.0) }",
            "Stats { mark: Some(Spot { x: 1.0 }), mood: Some(Mood::Tired(2.0)) }",
            "Stats { mark: Option::Some(Spot { x: 1.0 }), mood: Mood::Tired(2.0), target: None }",
        ] {
            let (app, entity) = spawn_text(text);
            let stats = app.world().get::<Stats>(entity).unwrap();
            assert_eq!(stats.mark, Some(Spot { x: 1.0, y: 0.0 }));
            assert_eq!(stats.mood, Some(Mood::Tired(2.0, 0)));
        }
    }

    #[test]
    fn optional_values_and_names_with_spaces() {
        let (app, entity) = spawn_text(r#"Stats { target: 1.0 } Name("Main Camera")"#);
        assert_eq!(app.world().get::<Stats>(entity).unwrap().target, Some(1.0));
        assert_eq!(
            app.world().get::<Name>(entity),
            Some(&Name::new("Main Camera"))
        );
        let (app, entity) = spawn_text("Stats { target: Some(1.0) } Stats { target: None }");
        assert_eq!(app.world().get::<Stats>(entity).unwrap().target, None);
    }

    #[test]
    fn related_entities() {
        let (app, entity) =
            spawn_text("Children [ #A Pair(1) Children [ #C ] -- #A Pair(2) ] LikedBy [ Marker ]");
        let world = app.world();
        let children = world.get::<Children>(entity).unwrap();
        assert_eq!(children.len(), 2);
        for (child, value) in children.iter().zip([1, 2]) {
            assert_eq!(world.get::<Name>(child).unwrap().as_str(), "A");
            assert_eq!(world.get::<Pair>(child).unwrap().0, value);
        }
        let grandchildren = world.get::<Children>(children[0]).unwrap();
        assert_eq!(world.get::<Name>(grandchildren[0]).unwrap().as_str(), "C");
        let liked_by = &world.get::<LikedBy>(entity).unwrap().0;
        assert!(world.get::<Marker>(liked_by[0]).is_some());
        assert_eq!(world.get::<Likes>(liked_by[0]).unwrap().0, entity);
    }

    #[test]
    fn asset_paths_become_handles() {
        let (app, entity) = spawn_text(
            r#"Frame { picture: "a.png", back: "b.png", more: ["a.png", "c.png#D"] } Poster("d.png", 1)"#,
        );
        let path = |handle: &Handle<Picture>| handle.path().unwrap().to_string();
        let frame = app.world().get::<Frame>(entity).unwrap();
        assert_eq!(path(&frame.picture), "a.png");
        assert_eq!(path(frame.back.as_ref().unwrap()), "b.png");
        assert_eq!(
            frame.more.iter().map(path).collect::<Vec<_>>(),
            ["a.png", "c.png#D"]
        );
        assert_eq!(path(&app.world().get::<Poster>(entity).unwrap().0), "d.png");
    }

    #[test]
    fn assets_can_be_written_in_a_scene() {
        let (app, entity) = spawn_text(
            r#"Wall {
                drawing: asset_value(Drawing { lines: 3, under: "a.png", spot: Spot { x: 1.0 } }),
                other: asset_value(Square { size: 2 }),
            }
            Board(asset_value(Square { size: 3 }))"#,
        );
        let drawings = app.world().resource::<Assets<Drawing>>();
        let wall = app.world().get::<Wall>(entity).unwrap();
        let drawing = drawings.get(&wall.drawing).unwrap();
        assert_eq!((drawing.lines, drawing.spot.x), (3, 1.0));
        let under = drawing.under.as_ref().unwrap();
        assert_eq!(under.path().unwrap().to_string(), "a.png");
        let other = drawings.get(wall.other.as_ref().unwrap()).unwrap();
        assert_eq!(other.lines, 8);
        let board = app.world().get::<Board>(entity).unwrap();
        assert_eq!(drawings.get(&board.0).unwrap().lines, 12);
    }

    #[test]
    fn a_short_name_in_an_asset_stands_for_the_type_that_can_become_it() {
        mod other {
            use bevy_reflect::prelude::*;

            #[derive(Reflect, Default)]
            #[reflect(Default)]
            pub struct Square;
        }
        let text = "Board(asset_value(Square { size: 3 }))";
        let (mut app, _) = test_app(&[("scene.bsn", text)]);
        app.register_type::<other::Square>();
        let entity = spawn(&mut app, CachedSceneAsset::from("scene.bsn"));
        let drawings = app.world().resource::<Assets<Drawing>>();
        let board = app.world().get::<Board>(entity).unwrap();
        assert_eq!(drawings.get(&board.0).unwrap().lines, 12);
    }

    #[test]
    fn written_assets_are_shared_by_the_entities_of_a_scene_and_dropped_with_them() {
        let text = "Wall { drawing: asset_value(Square { size: 1 }) }";
        let (mut app, _) = test_app(&[("scene.bsn", text)]);
        let handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("scene.bsn");
        let entities = [(); 2].map(|()| spawn(&mut app, CachedSceneAsset::from("scene.bsn")));
        let drawings = entities.map(|entity| {
            let wall = app.world().get::<Wall>(entity).unwrap();
            wall.drawing.id()
        });
        assert_eq!(drawings[0], drawings[1]);
        assert_eq!(app.world().resource::<Assets<Drawing>>().len(), 1);

        app.world_mut().despawn(entities[0]);
        drop(handle);
        update(&mut app);
        assert_eq!(app.world().resource::<Assets<Drawing>>().len(), 1);
        app.world_mut().despawn(entities[1]);
        update(&mut app);
        assert!(app.world().resource::<Assets<Drawing>>().is_empty());
    }

    #[test]
    fn a_file_scene_can_be_patched_like_any_other_scene() {
        let (mut app, _) = test_app(&[(
            "scene.bsn",
            r#"#A Stats { health: 1.0, armor: 2 } Poster("a.png", 3) Children [ Marker ]"#,
        )]);
        let entity = spawn(
            &mut app,
            bsn! {
                :"scene.bsn"
                Stats { armor: 4 }
                Poster("b.png")
                Children [ Pair(1, 2.0) ]
            },
        );
        let world = app.world();
        let stats = world.get::<Stats>(entity).unwrap();
        assert_eq!((stats.health, stats.armor), (1.0, 4));
        let poster = world.get::<Poster>(entity).unwrap();
        assert_eq!(poster.0.path().unwrap().to_string(), "b.png");
        assert_eq!(poster.1, 0);
        assert_eq!(world.get::<Children>(entity).unwrap().len(), 2);
    }

    #[test]
    fn included_scenes_are_patched_through_every_file() {
        let (mut app, _) = test_app(&[
            (
                "c.bsn",
                "#C Stats { health: 1.0, armor: 1, title: \"c\" } Marker Children [ #FromC ]",
            ),
            (
                "b.bsn",
                ":\"c.bsn\" Stats { armor: 2 } Pair(2) Children [ #FromB Pair(9) ]",
            ),
            (
                "a.bsn",
                ":\"b.bsn\" Stats { boss: true } Children [ #FromA Stats { armor: 3 } -- :\"c.bsn\" ]",
            ),
        ]);
        let entity = spawn(&mut app, CachedSceneAsset::from("a.bsn"));
        let world = app.world();
        let stats = world.get::<Stats>(entity).unwrap();
        assert_eq!(
            (stats.health, stats.armor, stats.title.as_str(), stats.boss),
            (1.0, 2, "c", true)
        );
        assert_eq!(world.get::<Name>(entity).unwrap().as_str(), "C");
        assert!(world.get::<Marker>(entity).is_some());
        assert_eq!(world.get::<Pair>(entity).unwrap().0, 2);
        let children = world.get::<Children>(entity).unwrap();
        let names = children
            .iter()
            .map(|child| world.get::<Name>(child).unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(names, ["FromC", "FromB", "FromA", "C"]);
        assert_eq!(world.get::<Stats>(children[2]).unwrap().health, 0.0);
    }

    #[test]
    fn templates_that_differ_from_their_component_can_be_reflected() {
        let (mut app, _) = test_app(&[("scene.bsn", "Doubled { half: 4 }")]);
        app.register_type::<Doubled>()
            .register_type::<DoubledTemplate>();
        let entity = spawn(&mut app, CachedSceneAsset::from("scene.bsn"));
        assert_eq!(app.world().get::<Doubled>(entity), Some(&Doubled(8)));
    }

    #[test]
    fn changed_files_are_loaded_again() {
        let (mut app, dir) = test_app(&[("scene.bsn", "Pair(1)")]);
        let before = spawn(&mut app, CachedSceneAsset::from("scene.bsn"));
        dir.insert_asset_text(Path::new("scene.bsn"), "Pair(2)");
        app.world().resource::<AssetServer>().reload("scene.bsn");
        update(&mut app);
        let after = spawn(&mut app, CachedSceneAsset::from("scene.bsn"));
        assert_eq!(app.world().get::<Pair>(before).unwrap().0, 1);
        assert_eq!(app.world().get::<Pair>(after).unwrap().0, 2);
    }

    fn set(dir: &Dir, app: &App, path: &'static str, text: &str) {
        dir.insert_asset_text(Path::new(path), text);
        app.world().resource::<AssetServer>().reload(path);
    }

    /// Spawns `a.bsn` and returns its [`Pair`] and whether it has a [`Marker`].
    fn spawn_a(app: &mut App) -> (Option<Pair>, bool) {
        let entity = spawn(app, CachedSceneAsset::from("a.bsn"));
        let entity = app.world().entity(entity);
        (entity.get::<Pair>().cloned(), entity.contains::<Marker>())
    }

    #[test]
    fn scenes_are_loaded_again_when_an_included_file_changes() {
        let (mut app, dir) = test_app(&[
            ("c.bsn", "Pair(1, 1.0)"),
            ("b.bsn", ":\"c.bsn\""),
            ("a.bsn", ":\"b.bsn\" Pair(2)"),
        ]);
        let _handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("a.bsn");
        assert_eq!(spawn_a(&mut app), (Some(Pair(2, 1.0)), false));
        set(&dir, &app, "c.bsn", "Pair(1, 9.0) Marker");
        update(&mut app);
        assert_eq!(spawn_a(&mut app), (Some(Pair(2, 9.0)), true));
        set(&dir, &app, "c.bsn", "Marker");
        update(&mut app);
        assert_eq!(spawn_a(&mut app), (Some(Pair(2, 0.0)), true));

        for (value, paths) in [
            (3, ["a.bsn", "c.bsn"]),
            (4, ["c.bsn", "a.bsn"]),
            (5, ["c.bsn", "b.bsn"]),
        ] {
            let c = format!("Pair(0, {value}.0)");
            let a = format!(":\"b.bsn\" Pair({value})");
            dir.insert_asset_text(Path::new("a.bsn"), &a);
            dir.insert_asset_text(Path::new("c.bsn"), &c);
            for path in paths {
                app.world().resource::<AssetServer>().reload(path);
            }
            update(&mut app);
            assert_eq!(spawn_a(&mut app), (Some(Pair(value, value as f32)), false));
        }
    }

    #[test]
    fn a_scene_is_not_mixed_with_a_file_that_is_loading() {
        let (mut app, dir) = test_app(&[
            ("b.bsn", "Pair(1, 1.0) Mood::Tired(1.0, 1)"),
            ("a.bsn", ":\"b.bsn\" Pair(0)"),
        ]);
        let _handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("a.bsn");
        update(&mut app);
        set(&dir, &app, "b.bsn", "Pair(1, 2.0) Mood::Tired(2.0, 2)");
        let mut entities = Vec::new();
        for _ in 0..20 {
            app.update();
            std::thread::sleep(core::time::Duration::from_millis(1));
            let scene = CachedSceneAsset::from("a.bsn");
            entities.push(app.world_mut().queue_spawn_scene(scene).id());
        }
        update(&mut app);
        for entity in &entities {
            let pair = app.world().get::<Pair>(*entity).unwrap();
            let mood = app.world().get::<Mood>(*entity).unwrap();
            assert_eq!(mood, &Mood::Tired(pair.1, pair.1 as u32));
        }
        let last = app.world().get::<Pair>(*entities.last().unwrap());
        assert_eq!(last, Some(&Pair(0, 2.0)));
    }

    #[test]
    fn a_broken_included_file_can_be_repaired() {
        let (mut app, dir) = test_app(&[("b.bsn", "Pair("), ("a.bsn", ":\"b.bsn\" Marker")]);
        let _handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("a.bsn");
        update(&mut app);
        set(&dir, &app, "b.bsn", "Pair(1)");
        update(&mut app);
        assert_eq!(spawn_a(&mut app), (Some(Pair(1, 0.0)), true));
        set(&dir, &app, "b.bsn", "Pair(");
        update(&mut app);
        assert_eq!(spawn_a(&mut app), (Some(Pair(1, 0.0)), true));
    }

    #[test]
    fn files_that_include_themselves_are_not_resolved() {
        for files in [
            [("a.bsn", ":\"a.bsn\" Pair(1)"), ("b.bsn", "Marker")],
            [
                ("a.bsn", "Pair(1) Children [ :\"a.bsn\" ]"),
                ("b.bsn", "Marker"),
            ],
            [("a.bsn", ":\"b.bsn\" Pair(1)"), ("b.bsn", ":\"a.bsn\"")],
        ] {
            let (mut app, dir) = test_app(&files);
            let handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("a.bsn");
            assert_eq!(spawn_a(&mut app), (None, false));
            let patches = app.world().resource::<Assets<ScenePatch>>();
            assert!(patches.get(&handle).unwrap().resolved.is_none());
            set(&dir, &app, "a.bsn", "Pair(2)");
            update(&mut app);
            assert_eq!(spawn_a(&mut app), (Some(Pair(2, 0.0)), false));
        }
    }

    #[test]
    fn a_changed_file_can_start_or_stop_including_itself() {
        let (mut app, dir) = test_app(&[("b.bsn", "Marker"), ("a.bsn", ":\"b.bsn\" Pair(1)")]);
        let assets = app.world().resource::<AssetServer>();
        let _handles: [Handle<ScenePatch>; 2] = [assets.load("a.bsn"), assets.load("b.bsn")];
        update(&mut app);
        set(&dir, &app, "b.bsn", ":\"a.bsn\"");
        update(&mut app);
        assert_eq!(spawn_a(&mut app), (Some(Pair(1, 0.0)), true));
        let error = app
            .world_mut()
            .spawn_scene(CachedSceneAsset::from("b.bsn"))
            .err()
            .unwrap();
        assert!(
            error
                .to_string()
                .contains("the asset dependency b.bsn is not present"),
            "{error}"
        );
        set(&dir, &app, "a.bsn", "Pair(3)");
        update(&mut app);
        let entity = app.world_mut().spawn_scene(CachedSceneAsset::from("b.bsn"));
        assert_eq!(entity.unwrap().get::<Pair>(), Some(&Pair(3, 0.0)));
    }

    #[test]
    fn variants_replace_the_value_of_a_file() {
        let (mut app, _) = test_app(&[("scene.bsn", "Mood::Tired(1.0) Pair(1)")]);
        let entity = spawn(
            &mut app,
            bsn! { :"scene.bsn" Mood::Angry { level: 2, at: Spot { x: 1.0 } } },
        );
        assert_eq!(
            app.world().get::<Mood>(entity),
            Some(&Mood::Angry {
                level: 2,
                at: Spot { x: 1.0, y: 0.0 }
            })
        );
        assert_eq!(app.world().get::<Pair>(entity), Some(&Pair(1, 0.0)));
    }

    #[test]
    fn deep_files_can_be_spawned() {
        let levels = 47;
        let text = format!(
            "{}Pair(1){}",
            "Children [".repeat(levels),
            "]".repeat(levels)
        );
        let (mut app, mut entity) = spawn_text(&text);
        for _ in 0..levels {
            entity = app.world().get::<Children>(entity).unwrap()[0];
        }
        assert!(app.world_mut().get::<Pair>(entity).is_some());
    }

    #[test]
    fn an_entity_can_move_while_its_components_are_registered() {
        #[derive(Component, Default)]
        struct Extra;

        let (mut app, _) = test_app(&[("scene.bsn", "Marker Pair(1)")]);
        let registry = app.world().resource::<AppTypeRegistry>().clone();
        let mut functions = ReflectComponentFns::new::<Pair>();
        functions.register_component = |world| {
            let entities = world
                .query_filtered::<Entity, With<ScenePatchInstance>>()
                .iter(world)
                .collect::<Vec<_>>();
            for entity in entities {
                world.entity_mut(entity).insert(Extra);
            }
            world.register_component::<Pair>()
        };
        registry
            .write()
            .get_mut(TypeId::of::<Pair>())
            .unwrap()
            .insert(ReflectComponent::new(functions));
        let handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("scene.bsn");
        let entities = [(); 3].map(|_| {
            app.world_mut()
                .spawn(ScenePatchInstance(handle.clone()))
                .id()
        });
        update(&mut app);
        for entity in entities {
            let entity = app.world().entity(entity);
            assert_eq!(entity.get::<Pair>(), Some(&Pair(1, 0.0)));
            assert!(entity.contains::<Marker>() && entity.contains::<Extra>());
        }
    }

    #[test]
    fn load_errors_name_the_file_and_the_place() {
        const TESTS: &str = "bevy_scene::asset_loader::tests";
        for (text, message) in [
            ("Marker\nPair(1", "Unexpected end of input."),
            ("Marker\nPair(1]", "Unexpected Token RBracket. Line 2, column 7: ]"),
            (
                "Marker\nChildren [\n  #A Gone { a: 1 }\n]",
                "The type `Gone` is not registered. Line 3, column 6",
            ),
            (
                "bevy::prelude::Pair",
                "The type `bevy::prelude::Pair` is not registered. Registered types with that name: `{TESTS}::Pair`. Line 1, column 1",
            ),
            (
                "Stats {\n  health: 1.0,\n  helth: 2.0,\n}",
                "The type `{TESTS}::Stats` has no field `helth`. Line 3, column 3",
            ),
            (
                "Stats {\n  home: Spot { x: true }\n}",
                "In the field `home` of `{TESTS}::Stats`: In the field `x` of `{TESTS}::Spot`: Expected `f32`, found `true`. Line 2, column 16",
            ),
            (
                "Stats { home: Pair(1) }",
                "In the field `home` of `{TESTS}::Stats`: Expected `{TESTS}::Spot`, found the path `Pair`. Line 1, column 9",
            ),
            (
                "Stats { armor: 256 }",
                "In the field `armor` of `{TESTS}::Stats`: Expected `u8`, found the integer `256`. Line 1, column 9",
            ),
            (
                "Stats { tags: [1] }",
                "In the field `tags` of `{TESTS}::Stats`: Expected 2 items for `[u32; 2]`, found 1. Line 1, column 9",
            ),
            (
                "Stats { path: [\n  Spot,\n  2,\n] }",
                "In the field `path` of `{TESTS}::Stats`: In the field `1` of `alloc::vec::Vec<{TESTS}::Spot>`: Expected `{TESTS}::Spot`, found the integer `2`. Line 3, column 3",
            ),
            ("Pair { a: 1 }", "The type `{TESTS}::Pair` has unnamed fields. Line 1, column 1"),
            (
                "Pair(1, 2.0, 3)",
                "The type `{TESTS}::Pair` has no field `2`. Line 1, column 14",
            ),
            ("Mood", "The enum `{TESTS}::Mood` needs a variant. Line 1, column 1"),
            (
                "Mood::Happy",
                "The type `{TESTS}::Mood` has no variant `Happy`. Line 1, column 1",
            ),
            (
                "NoDefault { a: 1 }",
                "The field `b` of `{TESTS}::NoDefault` is missing and has no reflected `Default`. Line 1, column 1",
            ),
            (
                "Spot { x: 1.0 }",
                "The type `{TESTS}::Spot` is registered without `ReflectComponent`. Line 1, column 1",
            ),
            (
                "Marker [ Marker ]",
                "The type `{TESTS}::Marker` is registered without `ReflectRelationshipTarget`. Line 1, column 1",
            ),
            (
                "Marker\n:\"b.bsn\"",
                "The scene \"b.bsn\" must be included before all other entries of the entity. Line 2, column 1",
            ),
            (
                "Stats { armor: 1, title: \"a\", armor: 2 }",
                "The field `armor` of `{TESTS}::Stats` is written twice. Line 1, column 31",
            ),
            (
                "Stats { health: 1e39 }",
                "In the field `health` of `{TESTS}::Stats`: Expected `f32`, found the number `1e39`. Line 1, column 9",
            ),
            (
                "Stats { health: 1.0e-60 }",
                "In the field `health` of `{TESTS}::Stats`: Expected `f32`, found the number `1e-60`. Line 1, column 9",
            ),
            (
                "Stats { armor: u8 }",
                "In the field `armor` of `{TESTS}::Stats`: Expected `u8`, found the path `u8`. Line 1, column 9",
            ),
            (
                "Stats { title: String }",
                "In the field `title` of `{TESTS}::Stats`: Expected `alloc::string::String`, found the path `String`. Line 1, column 9",
            ),
            (
                "Stats { path: Vec }",
                "In the field `path` of `{TESTS}::Stats`: Expected `alloc::vec::Vec<{TESTS}::Spot>`, found the path `Vec`. Line 1, column 9",
            ),
            (
                "Stats { mark: Pair }",
                "In the field `mark` of `{TESTS}::Stats`: Expected `{TESTS}::Spot`, found the path `Pair`. Line 1, column 9",
            ),
            (
                "Mood::Lost",
                "The field `Lost.need` of `{TESTS}::Mood` is missing and has no reflected `Default`. Line 1, column 1",
            ),
            (
                "Mood::Lost { need: Need }",
                "In the field `Lost.need` of `{TESTS}::Mood`: The field `a` of `{TESTS}::Need` is missing and has no reflected `Default`. Line 1, column 14",
            ),
            (
                "Children Children [ Marker ]",
                "`Children` needs a list of related entities, such as `Children [ #Name ]`. Line 1, column 1",
            ),
            (
                "Poster(\"a.png#\")",
                "In the field `0` of `{TESTS}::Poster`: Invalid asset path \"a.png#\": Asset label must be at least one character. Either specify the label after the '#' or remove the '#'. Line 1, column 8",
            ),
            (
                "Poster(picture(\"a.png\"))",
                "In the field `0` of `{TESTS}::Poster`: There is no function `picture`. A handle can be an asset path or `asset_value(..)`. Line 1, column 8",
            ),
            (
                "Stats { armor: asset_value(1) }",
                "In the field `armor` of `{TESTS}::Stats`: Expected `u8`, found the function `asset_value`. Line 1, column 9",
            ),
            (
                "Board(asset_value())",
                "In the field `0` of `{TESTS}::BoardTemplate`: `asset_value` needs a single value, found 0. Line 1, column 7",
            ),
            (
                "Board(asset_value(Pair(1)))",
                "In the field `0` of `{TESTS}::BoardTemplate`: The value `{TESTS}::Pair` cannot become the asset of a `bevy_asset::handle::Handle<{TESTS}::Drawing>`. Line 1, column 19",
            ),
            (
                "Board(asset_value(Square { size: 0 }))",
                "In the field `0` of `{TESTS}::BoardTemplate`: The value `{TESTS}::Square` cannot become the asset of a `bevy_asset::handle::Handle<{TESTS}::Drawing>`. Line 1, column 19",
            ),
            (
                "Board(asset_value(Square { width: 1 }))",
                "In the field `0` of `{TESTS}::BoardTemplate`: The type `{TESTS}::Square` has no field `width`. Line 1, column 28",
            ),
            (
                "Board(asset_value(Gone))",
                "In the field `0` of `{TESTS}::BoardTemplate`: The type `Gone` is not registered. Line 1, column 19",
            ),
        ] {
            let error = load_error(text);
            let message = message.replace("{TESTS}", TESTS);
            assert!(error.contains("scene.bsn"), "{error}");
            assert!(error.ends_with(&message), "\n{error}\n{message}");
        }
    }

    #[test]
    fn ambiguous_short_paths_are_errors() {
        let (mut app, _) = test_app(&[
            ("a.bsn", "\nMarker"),
            ("b.bsn", "bevy_scene::asset_loader::tests::other::Marker"),
        ]);
        app.register_type::<other::Marker>();
        let handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("a.bsn");
        let entity = spawn(&mut app, CachedSceneAsset::from("b.bsn"));
        assert!(app.world().get::<other::Marker>(entity).is_some());
        let LoadState::Failed(error) = app.world().resource::<AssetServer>().load_state(&handle)
        else {
            panic!("an ambiguous type should not load");
        };
        assert!(error.to_string().ends_with(
            "The type `Marker` is ambiguous. Use one of the full paths: \
            `bevy_scene::asset_loader::tests::Marker`, \
            `bevy_scene::asset_loader::tests::other::Marker`. Line 2, column 1"
        ));
    }
}
