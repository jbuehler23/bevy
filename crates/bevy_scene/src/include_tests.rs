use crate::{
    self as bevy_scene, prelude::*, CachedSceneAsset, EntityScene, PatchTemplate, ScenePatch,
    ScenePlugin,
};
use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{
    io::{
        memory::{Dir, MemoryAssetReader},
        AssetSourceBuilder, AssetSourceId, Reader,
    },
    AssetApp, AssetEvent, AssetLoader, AssetPlugin, AssetServer, Assets, Handle, LoadContext,
};
use bevy_ecs::{
    name::Name,
    prelude::*,
    template::{template, FnTemplate, TemplateContext},
};
use bevy_platform::collections::HashMap;
use bevy_reflect::TypePath;
use std::path::Path;

type SceneFn = fn() -> Box<dyn Scene>;

/// Loads scenes that are written in code, so that they can be included by their path.
#[derive(TypePath)]
struct CodeSceneLoader(HashMap<&'static str, SceneFn>);

impl AssetLoader for CodeSceneLoader {
    type Asset = ScenePatch;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(
        &self,
        _reader: &mut dyn Reader,
        _settings: &(),
        load_context: &mut LoadContext<'_>,
    ) -> Result<ScenePatch, std::io::Error> {
        let scene = self.0[load_context.path().to_string().as_str()]();
        Ok(ScenePatch::load_with(load_context, scene))
    }

    fn extensions(&self) -> &[&str] {
        &["scene"]
    }
}

/// Creates an app with the given scenes, and loads all of them.
fn test_app(scenes: &[(&'static str, SceneFn)]) -> (App, Vec<Handle<ScenePatch>>) {
    let mut app = App::new();
    let dir = Dir::default();
    for (path, _) in scenes {
        dir.insert_asset_text(Path::new(path), "");
    }
    app.register_asset_source(
        AssetSourceId::Default,
        AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: dir.clone() })),
    )
    .add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        ScenePlugin,
    ))
    .register_asset_loader(CodeSceneLoader(scenes.iter().copied().collect()));
    app.finish();
    app.cleanup();
    let assets = app.world().resource::<AssetServer>().clone();
    let handles = scenes
        .iter()
        .map(|(path, _)| assets.load(*path))
        .collect::<Vec<_>>();
    update(&mut app);
    (app, handles)
}

fn update(app: &mut App) {
    for _ in 0..20 {
        app.update();
        std::thread::sleep(core::time::Duration::from_millis(1));
    }
}

fn children(world: &World, entity: Entity) -> Vec<Entity> {
    world
        .get::<Children>(entity)
        .map(|children| children.to_vec())
        .unwrap_or_default()
}

#[derive(Component, Clone, Default, Debug, PartialEq)]
struct Size {
    x: u32,
    y: u32,
}

impl Size {
    fn square(x: u32) -> Self {
        Self { x, y: x }
    }
}

#[derive(Component, Clone, Default, Debug, PartialEq)]
struct Marker(u32);

fn base() -> Box<dyn Scene> {
    Box::new(bsn! {
        #Base
        Size { x: 1, y: 10 }
        Children [ Marker(100) ]
    })
}

#[test]
fn related_entities_do_not_share_an_included_scene() {
    let (mut app, _handles) = test_app(&[("base.scene", base)]);
    let world = app.world_mut();
    let entity = world
        .spawn_scene(bsn! {
            :"base.scene"
            Children [ Size { x: 3 } ]
        })
        .unwrap()
        .id();
    assert_eq!(world.get::<Size>(entity), Some(&Size { x: 1, y: 10 }));
    let related = children(world, entity);
    assert_eq!(world.get::<Marker>(related[0]), Some(&Marker(100)));
    assert_eq!(world.get::<Size>(related[1]), Some(&Size { x: 3, y: 0 }));

    let entity = world
        .spawn_scene(bsn! { Children [ :"base.scene" -- Size { x: 3 } ] })
        .unwrap()
        .id();
    let related = children(world, entity);
    assert_eq!(world.get::<Size>(related[0]), Some(&Size { x: 1, y: 10 }));
    assert_eq!(world.get::<Size>(related[1]), Some(&Size { x: 3, y: 0 }));
}

#[test]
fn an_included_scene_does_not_change_after_it_is_resolved() {
    let (mut app, handles) = test_app(&[("base.scene", base)]);
    let world = app.world_mut();
    let assets = world.resource::<AssetServer>();
    let mut patch = ScenePatch::load(assets, bsn! { :"base.scene" Marker(1) });
    patch
        .resolve(assets, world.resource::<Assets<ScenePatch>>())
        .unwrap();
    world
        .resource_mut::<Assets<ScenePatch>>()
        .get_mut(&handles[0])
        .unwrap()
        .resolved = None;
    let entity = patch.spawn(world).unwrap().id();
    assert_eq!(world.get::<Size>(entity), Some(&Size { x: 1, y: 10 }));
    assert_eq!(children(world, entity).len(), 1);

    let error = world
        .spawn_scene(bsn! { :"base.scene" })
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("the asset dependency base.scene is not present"),
        "{error}"
    );
}

fn middle() -> Box<dyn Scene> {
    Box::new(bsn! {
        :"base.scene"
        Size { x: 2 }
        Marker(2)
        Children [ Marker(200) ]
    })
}

#[test]
fn scenes_included_by_an_included_scene_are_applied() {
    let (mut app, _handles) = test_app(&[("base.scene", base), ("middle.scene", middle)]);
    let world = app.world_mut();
    let entity = world
        .spawn_scene(bsn! {
            :"middle.scene"
            Marker(3)
            Children [ Marker(300) ]
        })
        .unwrap()
        .id();
    assert_eq!(world.get::<Name>(entity).unwrap().as_str(), "Base");
    assert_eq!(world.get::<Size>(entity), Some(&Size { x: 2, y: 10 }));
    assert_eq!(world.get::<Marker>(entity), Some(&Marker(3)));
    let markers = children(world, entity)
        .iter()
        .map(|child| world.get::<Marker>(*child).unwrap().0)
        .collect::<Vec<_>>();
    assert_eq!(markers, [100, 200, 300]);

    let entity = world
        .spawn_scene(bsn! { :"middle.scene" Size { y: 5 } })
        .unwrap()
        .id();
    assert_eq!(world.get::<Size>(entity), Some(&Size { x: 2, y: 5 }));
}

#[derive(Component, Clone, Default, Debug, PartialEq)]
enum Team {
    #[default]
    Red,
    Blue,
}

/// Produces a [`Size`], which is also its own template.
#[derive(Default)]
struct DoubleSize(u32);

impl Template for DoubleSize {
    type Output = Size;

    fn build_template(&self, _context: &mut TemplateContext) -> Result<Size> {
        Ok(Size::square(self.0 * 2))
    }

    fn clone_template(&self) -> Self {
        Self(self.0)
    }
}

fn team() -> Box<dyn Scene> {
    Box::new(bsn! {
        Size { x: 1, y: 10 }
        Team::Red
    })
}

#[test]
fn values_replace_the_components_of_included_scenes() {
    let (mut app, _handles) = test_app(&[
        ("team.scene", team),
        ("outer.scene", || Box::new(bsn! { :"team.scene" Marker(1) })),
    ]);
    let world = app.world_mut();
    let entity = world
        .spawn_scene(bsn! { :"team.scene" Team::Blue })
        .unwrap()
        .id();
    assert_eq!(world.get::<Team>(entity), Some(&Team::Blue));
    assert_eq!(world.get::<Size>(entity), Some(&Size { x: 1, y: 10 }));

    let entity = world
        .spawn_scene(bsn! { :"outer.scene" Team::Blue Size::square(8) Marker(2) })
        .unwrap()
        .id();
    assert_eq!(world.get::<Team>(entity), Some(&Team::Blue));
    assert_eq!(world.get::<Size>(entity), Some(&Size::square(8)));
    assert_eq!(world.get::<Marker>(entity), Some(&Marker(2)));
}

#[test]
fn templates_replace_the_same_component_of_another_template() {
    let (mut app, _handles) = test_app(&[
        ("team.scene", team),
        ("double.scene", || {
            Box::new((
                DoubleSize::patch_template(|size, _| size.0 = 2),
                bsn! { Team::Blue },
            ))
        }),
    ]);
    let world = app.world_mut();
    let entity = world
        .spawn_scene((
            CachedSceneAsset::from("team.scene"),
            DoubleSize::patch_template(|size, _| size.0 = 3),
        ))
        .unwrap()
        .id();
    assert_eq!(world.get::<Size>(entity), Some(&Size::square(6)));

    let entity = world
        .spawn_scene((
            CachedSceneAsset::from("team.scene"),
            template(|_| Ok(Size::square(7))),
        ))
        .unwrap()
        .id();
    assert_eq!(world.get::<Size>(entity), Some(&Size::square(7)));

    let entity = world
        .spawn_scene(bsn! { :"double.scene" Size { x: 9 } })
        .unwrap()
        .id();
    assert_eq!(world.get::<Size>(entity), Some(&Size { x: 9, y: 0 }));
    assert_eq!(world.get::<Team>(entity), Some(&Team::Blue));
}

#[test]
fn values_that_an_included_scene_replaced_are_not_restored() {
    let (mut app, _handles) = test_app(&[
        ("base.scene", base),
        ("middle.scene", || {
            Box::new((
                CachedSceneAsset::from("base.scene"),
                template(|_| Ok(Size::square(7))),
            ))
        }),
        ("outer.scene", || {
            Box::new(bsn! { :"middle.scene" Marker(1) })
        }),
    ]);
    let world = app.world_mut();
    let entity = world.spawn_scene(bsn! { :"outer.scene" }).unwrap().id();
    assert_eq!(world.get::<Size>(entity), Some(&Size::square(7)));
    for scene in ["middle.scene", "outer.scene"] {
        let entity = world
            .spawn_scene((CachedSceneAsset::from(scene), bsn! { Size { x: 2 } }))
            .unwrap()
            .id();
        assert_eq!(world.get::<Size>(entity), Some(&Size { x: 2, y: 0 }));
    }
}

#[test]
fn observers_of_included_scenes_are_kept() {
    #[derive(EntityEvent)]
    struct Hit(Entity);

    #[derive(Resource, Default)]
    struct Hits(u32);

    fn count(_: On<Hit>, mut hits: ResMut<Hits>) {
        hits.0 += 1;
    }

    let (mut app, _handles) =
        test_app(&[("observed.scene", || Box::new(bsn! { Marker(1) on(count) }))]);
    let world = app.world_mut();
    world.init_resource::<Hits>();
    let entity = world
        .spawn_scene(bsn! { :"observed.scene" Marker(2) on(count) })
        .unwrap()
        .id();
    world.trigger(Hit(entity));
    assert_eq!(world.resource::<Hits>().0, 2);
}

fn fail(_: &mut TemplateContext) -> Result<Marker> {
    Err("no marker".into())
}

/// Refers to an entity of the scene.
#[derive(Component, FromTemplate)]
struct Target(#[expect(dead_code, reason = "only creates the entity")] Entity);

fn entity_count(world: &mut World) -> usize {
    world.query::<Entity>().iter(world).count()
}

#[test]
fn a_scene_that_cannot_be_applied_leaves_no_related_entities() {
    let failing = || {
        bsn! {
            Size { x: 1 }
            Target(#Last)
            Children [
                #First Marker(1)
                --
                Children [ Marker(2) -- { EntityScene(FnTemplate(fail)) } ]
                --
                #Last
            ]
        }
    };
    let (mut app, _handles) = test_app(&[]);
    let world = app.world_mut();
    let root = world.spawn_empty().id();
    let count = entity_count(world);

    let error = world.spawn_scene(failing()).err().unwrap().to_string();
    assert!(error.contains("no marker"), "{error}");
    assert_eq!(entity_count(world), count);

    assert!(world.entity_mut(root).apply_scene(failing()).is_err());
    assert_eq!(entity_count(world), count);
    assert!(children(world, root).is_empty());

    let error = world.spawn_scene_list((EntityScene(bsn! { Marker(1) }), EntityScene(failing())));
    assert!(error.is_err());
    assert_eq!(entity_count(world), count);
}

#[derive(Component, FromTemplate)]
#[relationship(relationship_target = HeldBy)]
struct Holds(Entity);

#[derive(Component)]
#[relationship_target(relationship = Holds, linked_spawn)]
struct HeldBy(Vec<Entity>);

#[test]
fn entities_that_hold_a_related_entity_remain() {
    let failing = || {
        bsn! {
            Marker(1)
            Holds(#Kid)
            Children [
                #Kid Marker(2)
                --
                { EntityScene(FnTemplate(fail)) }
            ]
        }
    };
    let (mut app, _handles) = test_app(&[]);
    let world = app.world_mut();
    let parent = world.spawn_empty().id();
    let root = world.spawn((Size::square(3), ChildOf(parent))).id();
    let count = entity_count(world);
    assert!(world.entity_mut(root).apply_scene(failing()).is_err());
    assert_eq!(entity_count(world), count);
    let entity = world.entity(root);
    assert_eq!(entity.get::<Size>(), Some(&Size::square(3)));
    assert_eq!(entity.get::<Marker>(), Some(&Marker(1)));
    assert_eq!(entity.get::<ChildOf>(), Some(&ChildOf(parent)));
    assert!(!entity.contains::<Holds>());

    assert!(world.spawn_scene(failing()).is_err());
    assert_eq!(entity_count(world), count);
}

#[test]
fn entities_that_hold_a_child_of_a_related_entity_remain() {
    let (mut app, _handles) = test_app(&[]);
    let world = app.world_mut();
    let root = world.spawn_empty().id();
    world.add_observer(move |add: On<Add<Marker>>, mut commands: Commands| {
        let child = commands.spawn(ChildOf(add.entity)).id();
        commands.entity(root).insert(Holds(child));
    });
    let count = entity_count(world);
    let failing = bsn! { Children [ Marker(1) -- { EntityScene(FnTemplate(fail)) } ] };
    assert!(world.entity_mut(root).apply_scene(failing).is_err());
    assert_eq!(entity_count(world), count);
    assert!(!world.entity(root).contains::<Holds>());
}

#[test]
fn queued_scenes_that_cannot_be_applied_are_skipped() {
    let (mut app, _handles) = test_app(&[("team.scene", team)]);
    let world = app.world_mut();
    let failed = world.queue_spawn_scene(FnTemplate(fail)).id();
    let despawned = world.queue_spawn_scene(bsn! { :"team.scene" }).id();
    let spawned = world.queue_spawn_scene(bsn! { :"team.scene" }).id();
    world.despawn(despawned);
    update(&mut app);
    let world = app.world();
    assert!(world.get_entity(failed).is_ok());
    assert!(world.get_entity(despawned).is_err());
    assert_eq!(world.get::<Team>(spawned), Some(&Team::Red));
}

#[test]
fn scenes_that_include_themselves_are_not_spawned() {
    let (mut app, handles) = test_app(&[
        ("itself.scene", || {
            Box::new(bsn! { Marker(1) Children [ :"itself.scene" ] })
        }),
        ("first.scene", || {
            Box::new(bsn! { :"second.scene" Marker(1) })
        }),
        ("second.scene", || {
            Box::new(bsn! { :"first.scene" Marker(2) })
        }),
    ]);
    let world = app.world_mut();
    for handle in &handles {
        let patches = world.resource::<Assets<ScenePatch>>();
        assert!(patches.get(handle).unwrap().resolved.is_none());
    }
    let error = world
        .spawn_scene(bsn! { :"first.scene" })
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("the asset dependency first.scene is not present"),
        "{error}"
    );
    let queued = world.queue_spawn_scene(bsn! { :"itself.scene" }).id();
    update(&mut app);
    assert!(app.world().get::<Marker>(queued).is_none());
}

#[test]
fn a_loaded_scene_that_starts_to_include_itself_is_not_resolved_again() {
    let (mut app, handles) = test_app(&[("base.scene", base), ("middle.scene", middle)]);
    let world = app.world_mut();
    let assets = world.resource::<AssetServer>().clone();
    let cyclic = ScenePatch::load(&assets, bsn! { :"middle.scene" });
    world
        .resource_mut::<Assets<ScenePatch>>()
        .insert(&handles[0], cyclic)
        .unwrap();
    world.write_message(AssetEvent::LoadedWithDependencies {
        id: handles[0].id(),
    });
    update(&mut app);
    let world = app.world_mut();
    let patch = world
        .resource::<Assets<ScenePatch>>()
        .get(&handles[0])
        .unwrap();
    assert!(patch.scene.is_none() && patch.resolved.is_none());
    let entity = world.spawn_scene(bsn! { :"middle.scene" }).unwrap().id();
    assert_eq!(world.get::<Size>(entity), Some(&Size { x: 2, y: 10 }));
}
