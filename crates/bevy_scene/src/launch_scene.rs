use crate::{
    CachedSceneAsset, QueuedScenes, RecordSceneOrigins, ScenePatch, WorldSceneExt,
    RECORD_SCENE_ORIGINS_VAR,
};
use alloc::string::String;
use bevy_app::{App, Last, Plugin};
use bevy_asset::{
    io::{AssetSource, AssetSourceBuilders},
    AssetPath, AssetServer, RecursiveDependencyLoadState,
};
use bevy_ecs::{
    resource::Resource,
    schedule::{
        common_conditions::{resource_exists, run_once},
        IntoScheduleConfigs,
    },
    system::{Local, Res},
    world::World,
};
use std::{env, ffi::OsString};
use tracing::error;

/// The environment variable that names the scene in [`LaunchScene`], as an asset path.
pub const LAUNCH_SCENE_VAR: &str = "BEVY_LAUNCH_SCENE";

/// The environment variable that names a folder in which [`LaunchScenePlugin`] lets the app look for each
/// asset before the default asset source. An app that processes its assets while it runs does not use it.
pub const ASSET_OVERLAY_VAR: &str = "BEVY_ASSET_OVERLAY";

/// Starts an app with the scene in [`LAUNCH_SCENE_VAR`] and the files in [`ASSET_OVERLAY_VAR`], and records
/// where entities come from if [`RECORD_SCENE_ORIGINS_VAR`] is set. Without these variables the plugin does
/// nothing.
///
/// The app finds the scene in the [`LaunchScene`] resource and can spawn it where it wants. If it neither
/// takes nor [keeps](LaunchScene::keep) the scene in its first update, the plugin spawns it at the end of
/// that update.
///
/// `DefaultPlugins` and `MinimalPlugins` contain this plugin with the `launch_scene` feature of `bevy`. It
/// has to be added before `AssetPlugin`.
#[derive(Default)]
pub struct LaunchScenePlugin;

/// The scene the app was asked to start with. See [`LaunchScenePlugin`].
///
/// ```
/// # use bevy_ecs::prelude::*;
/// # use bevy_scene::{prelude::*, CachedSceneAsset, LaunchScene};
/// fn spawn_level(launch: Option<ResMut<LaunchScene>>, mut commands: Commands) {
///     let level = launch
///         .and_then(|mut launch| launch.take())
///         .unwrap_or_else(|| CachedSceneAsset::from("levels/first.bsn"));
///     commands.queue_spawn_scene(level);
/// }
/// ```
///
/// This works in `Startup` and in `OnEnter` of the first state. An app that spawns its level in a later
/// state, such as after a menu, calls [`keep`](Self::keep) in `Startup` and takes the scene in `OnEnter`
/// of that state.
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct LaunchScene {
    path: AssetPath<'static>,
    is_taken: bool,
    is_kept: bool,
}

impl LaunchScene {
    /// The path of the scene, also after it was taken.
    pub fn path(&self) -> &AssetPath<'static> {
        &self.path
    }

    /// Leaves the scene to the app, which can [`take`](Self::take) it at any later time. The plugin does
    /// not spawn it then.
    pub fn keep(&mut self) {
        self.is_kept = true;
    }

    /// Returns the scene the first time this is called. The plugin does not spawn it then.
    pub fn take(&mut self) -> Option<CachedSceneAsset> {
        let is_first = !core::mem::replace(&mut self.is_taken, true);
        is_first.then(|| CachedSceneAsset(self.path.clone()))
    }
}

impl Plugin for LaunchScenePlugin {
    fn build(&self, app: &mut App) {
        if let Some(folder) = variable(ASSET_OVERLAY_VAR) {
            overlay_assets(app, folder);
        }
        if let Some(path) = variable(LAUNCH_SCENE_VAR) {
            add_launch_scene(app, &path);
        }
        if variable(RECORD_SCENE_ORIGINS_VAR).is_some() {
            app.insert_resource(RecordSceneOrigins);
        }
    }
}

fn variable(name: &str) -> Option<String> {
    let value = env::var_os(name).filter(|value| !value.is_empty())?;
    let value = OsString::into_string(value);
    value
        .inspect_err(|value| error!("{name} is not valid Unicode: {}", value.display()))
        .ok()
}

fn overlay_assets(app: &mut App, folder: String) {
    if app.world().contains_resource::<AssetServer>() {
        error!("{ASSET_OVERLAY_VAR} is not used, since the asset server was added before");
        return;
    }
    app.world_mut()
        .get_resource_or_init::<AssetSourceBuilders>()
        .overlay_default_source(AssetSource::get_default_reader(folder));
}

fn add_launch_scene(app: &mut App, path: &str) {
    match AssetPath::try_parse(path) {
        Ok(path) => {
            app.insert_resource(LaunchScene {
                path: path.into_owned(),
                is_taken: false,
                is_kept: false,
            })
            .add_systems(
                Last,
                (
                    spawn_launch_scene
                        .run_if(run_once)
                        .run_if(resource_exists::<LaunchScene>),
                    report_failure.run_if(resource_exists::<LaunchScene>),
                )
                    .chain(),
            );
        }
        Err(error) => error!("{LAUNCH_SCENE_VAR} is not an asset path: {error}"),
    }
}

fn spawn_launch_scene(world: &mut World) {
    let mut launch = world.resource_mut::<LaunchScene>();
    if launch.is_kept {
        return;
    }
    let Some(scene) = launch.take() else {
        return;
    };
    if world.contains_resource::<AssetServer>() && world.contains_resource::<QueuedScenes>() {
        world.queue_spawn_scene(scene);
    } else {
        let path = scene.0;
        error!("The scene {path} cannot be spawned, since the app has no AssetPlugin or no ScenePlugin");
    }
}

fn report_failure(
    launch: Res<LaunchScene>,
    assets: Option<Res<AssetServer>>,
    mut is_settled: Local<bool>,
) {
    if *is_settled {
        return;
    }
    let state = assets.and_then(|assets| {
        let scene = assets.get_handle::<ScenePatch>(launch.path())?;
        assets.get_recursive_dependency_load_state(&scene)
    });
    match state {
        Some(RecursiveDependencyLoadState::Failed(_)) => {
            *is_settled = true;
            let path = launch.path();
            error!("The scene {path} the app was started with did not load");
        }
        Some(RecursiveDependencyLoadState::Loaded) => *is_settled = true,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CommandsSceneExt, ScenePlugin};
    use alloc::{format, vec::Vec};
    use bevy_app::{Startup, TaskPoolPlugin};
    use bevy_asset::AssetPlugin;
    use bevy_ecs::prelude::*;
    use bevy_reflect::prelude::*;
    use std::{fs, path::PathBuf, process};

    #[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
    #[reflect(Component, Default)]
    struct Glow(u32);

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let folder = env::temp_dir().join(format!("bevy_launch_{}_{name}", process::id()));
            for (path, text) in files {
                let file = folder.join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, text).unwrap();
            }
            Self(folder)
        }

        fn text(&self, folder: &str) -> String {
            self.0.join(folder).to_str().unwrap().into()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn launch_app(folder: &Folder, scene: &str) -> App {
        let mut app = App::new();
        overlay_assets(&mut app, folder.text("overlay"));
        add_launch_scene(&mut app, scene);
        app.add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin {
                file_path: folder.text("assets"),
                ..Default::default()
            },
            ScenePlugin,
        ))
        .register_type::<Glow>()
        .register_type::<Children>();
        app
    }

    fn update(app: &mut App) {
        for _ in 0..50 {
            app.update();
            std::thread::sleep(core::time::Duration::from_millis(1));
        }
    }

    fn glows(app: &mut App) -> Vec<u32> {
        let world = app.world_mut();
        let mut glows: Vec<_> = world.query::<&Glow>().iter(world).map(|g| g.0).collect();
        glows.sort();
        glows
    }

    fn failure(app: &App) -> String {
        let assets = app.world().resource::<AssetServer>();
        let path = app.world().resource::<LaunchScene>().path().clone();
        let scene = assets.get_handle::<ScenePatch>(path).unwrap();
        match assets.recursive_dependency_load_state(&scene) {
            RecursiveDependencyLoadState::Failed(error) => format!("{error}"),
            state => panic!("{state:?}"),
        }
    }

    #[test]
    fn a_scene_the_app_does_not_take_is_spawned_once() {
        let files = [("assets/room.bsn", "Glow(1) Children [ Glow(2) ]")];
        let folder = Folder::new("untaken", &files);
        let mut app = launch_app(&folder, "room.bsn");
        update(&mut app);
        assert_eq!(glows(&mut app), [1, 2]);
        assert!(app
            .world_mut()
            .resource_mut::<LaunchScene>()
            .take()
            .is_none());
    }

    #[test]
    fn a_scene_the_app_takes_is_spawned_where_the_app_wants() {
        #[derive(Component)]
        struct Level;

        let folder = Folder::new("taken", &[("assets/room.bsn", "Glow(1)")]);
        let mut app = launch_app(&folder, "room.bsn");
        app.add_systems(
            Startup,
            |mut launch: ResMut<LaunchScene>, mut commands: Commands| {
                let level = commands.spawn(Level).id();
                let scene = launch.take().unwrap();
                commands.queue_spawn_scene(scene).insert(ChildOf(level));
            },
        );
        update(&mut app);
        assert_eq!(glows(&mut app), [1]);
        let world = app.world_mut();
        let level = world
            .query_filtered::<&Children, With<Level>>()
            .single(world);
        assert_eq!(world.get::<Glow>(level.unwrap()[0]), Some(&Glow(1)));
    }

    #[test]
    fn files_of_the_overlay_are_used_for_the_scene_and_what_it_includes() {
        let files = [
            ("assets/room.bsn", "Glow(1)"),
            ("assets/lamp.bsn", "Glow(2)"),
            ("assets/rug.bsn", "Glow(3)"),
            (
                "overlay/room.bsn",
                "Glow(10) Children [ :\"lamp.bsn\" -- :\"rug.bsn\" ]",
            ),
            ("overlay/lamp.bsn", "Glow(20)"),
        ];
        let folder = Folder::new("overlay", &files);
        let mut app = launch_app(&folder, "room.bsn");
        update(&mut app);
        assert_eq!(glows(&mut app), [3, 10, 20]);
    }

    #[test]
    fn a_missing_file_and_an_unknown_type_are_named_in_the_error() {
        let files = [
            ("assets/room.bsn", "Glow(1) game::Door"),
            ("assets/house.bsn", ":\"room.bsn\""),
        ];
        let folder = Folder::new("failures", &files);
        for (scene, error) in [
            ("gone.bsn", "gone.bsn"),
            ("room.bsn", "The type `game::Door` is not registered"),
            ("house.bsn", "The type `game::Door` is not registered"),
        ] {
            let mut app = launch_app(&folder, scene);
            update(&mut app);
            assert!(glows(&mut app).is_empty());
            let failure = failure(&app);
            assert!(failure.contains(error), "{failure}");
        }
    }

    #[test]
    fn a_kept_scene_is_spawned_when_the_app_takes_it() {
        let folder = Folder::new("kept", &[("assets/room.bsn", "Glow(1)")]);
        let mut app = launch_app(&folder, "room.bsn");
        app.add_systems(Startup, |mut launch: ResMut<LaunchScene>| launch.keep());
        update(&mut app);
        assert!(glows(&mut app).is_empty());
        let world = app.world_mut();
        let scene = world.resource_mut::<LaunchScene>().take().unwrap();
        world.queue_spawn_scene(scene);
        update(&mut app);
        assert_eq!(glows(&mut app), [1]);
    }

    #[test]
    fn an_app_can_remove_the_launch_scene() {
        let folder = Folder::new("removed", &[("assets/room.bsn", "Glow(1)")]);
        let mut app = launch_app(&folder, "room.bsn");
        app.add_systems(Startup, |mut commands: Commands| {
            commands.remove_resource::<LaunchScene>();
        });
        update(&mut app);
        assert!(glows(&mut app).is_empty());
    }
}
