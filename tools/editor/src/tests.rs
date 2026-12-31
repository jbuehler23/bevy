use std::{
    env, fs,
    path::PathBuf,
    process,
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
};

use bevy::{
    asset::{io::Reader, AssetLoader, LoadContext, LoadState},
    inspector::overlay::InspectorOverlay,
    prelude::*,
    ui_widgets::RequestClose,
};

use crate::{
    project::{BevyVersion, Project, ProjectError},
    project_assets,
    settings::RecentProjects,
    shell::{EditorBevyVersion, ProjectShellPlugin, VersionDialog, VersionMismatch, VersionStatus},
};

/// Held by tests that open another project, which is noted for the whole process.
pub static OPENS_PROJECT: Mutex<()> = Mutex::new(());

/// A folder that is removed when the test ends.
pub struct TestFolder(pub PathBuf);

impl TestFolder {
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "bevy_editor_{}_{}",
            process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        );
        let folder = env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Self(fs::canonicalize(folder).unwrap())
    }

    pub fn write(&self, file: &str, text: &str) -> &Self {
        let file = self.0.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
        self
    }

    fn package(&self, folder: &str, name: &str, source: &str, dependencies: &str) -> &Self {
        self.write(
            &format!("{folder}/Cargo.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
                [dependencies]\n{dependencies}\n"
            ),
        )
        .write(&format!("{folder}/{source}"), "")
    }
}

impl Drop for TestFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
const COMMIT: &str = "2aa789046b71d71793539c53e8fad06e2aae79c6";

fn lock(bevy: &str, dependency: &str) -> String {
    format!(
        "version = 4\n\n{bevy}\n[[package]]\nname = \"game\"\nversion = \"0.1.0\"\n\
        dependencies = [\n \"{dependency}\",\n]\n"
    )
}

fn locked_bevy(version: &str, source: Option<&str>) -> String {
    let source = source.map_or(String::new(), |source| format!("source = \"{source}\"\n"));
    format!("[[package]]\nname = \"bevy\"\nversion = \"{version}\"\n{source}\n")
}

fn version_of(lock: &str) -> Option<BevyVersion> {
    let folder = TestFolder::new();
    folder
        .package(".", "game", "src/main.rs", "bevy = \"*\"")
        .write("Cargo.lock", lock);
    Project::open(&folder.0).unwrap().bevy_version(true)
}

#[test]
fn opens_a_package_and_finds_its_program_and_folders() {
    let folder = TestFolder::new();
    folder.package(".", "my-game", "src/main.rs", "bevy = \"0.20\"");
    let project = Project::open(&folder.0).unwrap();
    assert_eq!(project.name, "my-game");
    assert_eq!(project.program.as_deref(), Some("my-game"));
    assert_eq!(project.crates, ["my_game"]);
    assert_eq!(project.bevy_dependency.as_deref(), Some("bevy"));
    assert_eq!(project.assets(), folder.0.join("assets"));
    assert_eq!(project.bevy_version(true), None);
}

#[test]
fn opens_the_package_around_a_folder_inside_it() {
    let folder = TestFolder::new();
    folder.package(".", "game", "src/main.rs", "");
    let project = Project::open(&folder.0.join("src")).unwrap();
    assert_eq!(project.folder, folder.0);
}

#[test]
fn opens_the_package_in_the_folder_of_a_workspace() {
    let folder = TestFolder::new();
    folder
        .write("Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\"]\n")
        .package("a", "first", "src/main.rs", "")
        .package("b", "second", "src/main.rs", "");
    let project = Project::open(&folder.0.join("b")).unwrap();
    assert_eq!(project.name, "second");
    assert_eq!(project.workspace, folder.0);
    assert_eq!(project.crates, ["first", "second"]);

    let error = Project::open(&folder.0).unwrap_err();
    assert!(matches!(&error, ProjectError::SeveralPackages(packages) if packages.len() == 2));
    let error = error.to_string();
    assert!(error.contains("first") && error.contains("second"));
}

#[test]
fn opens_the_only_program_of_a_workspace() {
    let folder = TestFolder::new();
    folder
        .write("Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\"]\n")
        .package("a", "library", "src/lib.rs", "")
        .package("b", "game", "src/main.rs", "");
    assert_eq!(Project::open(&folder.0).unwrap().name, "game");
}

#[test]
fn uses_the_name_the_manifest_gives_to_bevy() {
    let folder = TestFolder::new();
    let dependency = "engine = { package = \"bevy\", version = \"0.20\" }";
    folder.package(".", "game", "src/main.rs", dependency);
    let project = Project::open(&folder.0).unwrap();
    assert_eq!(project.bevy_dependency.as_deref(), Some("engine"));
}

#[test]
fn a_folder_without_a_manifest_is_an_error() {
    let folder = TestFolder::new();
    assert!(matches!(
        Project::open(&folder.0),
        Err(ProjectError::Cargo(_))
    ));
    assert!(matches!(
        Project::open(&folder.0.join("missing")),
        Err(ProjectError::Folder(..))
    ));
}

#[test]
fn reads_a_released_bevy_from_the_lock_file() {
    let version = version_of(&lock(&locked_bevy("0.20.1", Some(REGISTRY)), "bevy")).unwrap();
    assert_eq!(version.to_string(), "0.20.1");
}

#[test]
fn reads_the_commit_of_a_git_bevy_from_the_lock_file() {
    let source = format!("git+https://github.com/bevyengine/bevy?rev={COMMIT}#{COMMIT}");
    let version = version_of(&lock(&locked_bevy("0.20.0-dev", Some(&source)), "bevy")).unwrap();
    assert_eq!(version.commit.as_deref(), Some(COMMIT));
    assert_eq!(version.to_string(), "0.20.0-dev (2aa789046)");
}

#[test]
fn reads_the_bevy_the_package_depends_on_when_the_lock_file_holds_two() {
    let git = format!("git+https://example.com/bevy?rev={COMMIT}");
    let two = [
        locked_bevy("0.19.0", Some(REGISTRY)),
        locked_bevy("0.20.0", Some(REGISTRY)),
        locked_bevy("0.20.0", Some(&format!("{git}#{COMMIT}"))),
    ]
    .concat();
    let version = version_of(&lock(&two, "bevy 0.19.0")).unwrap();
    assert_eq!(version.version, "0.19.0");
    let version = version_of(&lock(&two, &format!("bevy 0.20.0 ({git})"))).unwrap();
    assert_eq!(version.commit.as_deref(), Some(COMMIT));
}

#[test]
fn reads_the_commit_checked_out_in_the_folder_of_a_path_dependency() {
    let folder = TestFolder::new();
    folder
        .package("bevy", "bevy", "src/lib.rs", "")
        .package(
            "game",
            "game",
            "src/main.rs",
            "bevy = { path = \"../bevy\" }",
        )
        .write(
            "game/Cargo.lock",
            &lock(&locked_bevy("0.1.0", None), "bevy"),
        );
    let project = Project::open(&folder.0.join("game")).unwrap();
    assert_eq!(project.bevy_folder, Some(folder.0.join("bevy")));
    let version = project.bevy_version(true).unwrap();
    assert_eq!((version.version.as_str(), version.commit), ("0.1.0", None));

    let git = |arguments: &[&str]| {
        let status = process::Command::new("git")
            .arg("-C")
            .arg(folder.0.join("bevy"))
            .args(["-c", "user.name=test", "-c", "user.email=test@example.com"])
            .args(arguments)
            .output()
            .unwrap()
            .status;
        assert!(status.success());
    };
    assert_eq!(project.bevy_version(false).unwrap().commit, None);
    git(&["init", "--quiet"]);
    git(&["commit", "--quiet", "--allow-empty", "--message", "test"]);
    let commit = project.bevy_version(true).unwrap().commit.unwrap();
    assert_eq!(commit.len(), 40);
    assert_eq!(project.bevy_version(false).unwrap().commit, None);
}

#[test]
fn versions_match_when_the_commits_that_are_known_do() {
    let version = |version: &str, commit: Option<&str>| BevyVersion {
        version: version.to_owned(),
        commit: commit.map(str::to_owned),
    };
    let editor = version("0.20.0-dev", Some(COMMIT));
    assert!(editor.matches(&editor));
    assert!(editor.matches(&version("0.20.0-dev", None)));
    assert!(!editor.matches(&version("0.20.0-dev", Some("other"))));
    assert!(!editor.matches(&version("0.19.0", None)));
}

#[test]
fn recent_projects_start_with_the_latest_and_hold_each_once() {
    let folder = TestFolder::new();
    let (first, second) = (folder.0.join("a"), folder.0.join("b"));
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    let mut recent = RecentProjects::default();
    recent.add(&first);
    recent.add(&folder.0.join("missing"));
    recent.add(&second);
    recent.add(&first);
    assert_eq!(recent.folders.len(), 3);
    assert_eq!(recent.others(None), [first.clone(), second.clone()]);
    assert_eq!(recent.others(Some(&first)), [second]);
}

#[derive(Asset, TypePath)]
struct Plain;

#[derive(Default, TypePath)]
struct PlainLoader;

impl AssetLoader for PlainLoader {
    type Asset = Plain;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(
        &self,
        _: &mut dyn Reader,
        _: &(),
        _: &mut LoadContext<'_>,
    ) -> Result<Plain, Self::Error> {
        Ok(Plain)
    }

    fn extensions(&self) -> &[&str] {
        &["plain"]
    }
}

#[test]
fn assets_outside_of_the_project_do_not_load() {
    let folder = TestFolder::new();
    folder
        .package(".", "game", "src/main.rs", "")
        .write("assets/inside.plain", "")
        .write("outside.plain", "");
    let project = Project::open(&folder.0).unwrap();
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), project_assets(&project)))
        .init_asset::<Plain>()
        .init_asset_loader::<PlainLoader>();

    let absolute = folder.0.join("outside.plain");
    let server = app.world().resource::<AssetServer>().clone();
    let inside: Handle<Plain> = server.load("inside.plain");
    let above: Handle<Plain> = server.load("../outside.plain");
    let outside: Handle<Plain> = server.load(absolute);
    for _ in 0..500 {
        app.update();
        if server.is_loaded(&inside) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(server.is_loaded(&inside));
    for handle in [above, outside] {
        assert!(!matches!(
            server.get_load_state(&handle),
            Some(LoadState::Loaded | LoadState::Loading)
        ));
    }
}

/// A package named `bevy` whose only feature is the types export.
pub fn fake_bevy(folder: &TestFolder) {
    folder
        .write(
            "bevy/Cargo.toml",
            "[package]\nname = \"bevy\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
            [features]\nschema_export = []\nlaunch_scene = []\nlaunch_remote = []\n",
        )
        .write(
            "bevy/src/lib.rs",
            "pub const EXPORTS: bool = cfg!(feature = \"schema_export\");",
        );
}

/// A game on [`fake_bevy`] with `source` as its `main.rs`.
pub fn fake_game(folder: &TestFolder, source: &str) -> Project {
    fake_bevy(folder);
    folder
        .package(
            "game",
            "game",
            "src/main.rs",
            "bevy = { path = \"../bevy\" }",
        )
        .write("game/src/main.rs", source);
    let mut project = Project::open(&folder.0.join("game")).unwrap();
    project.target = folder.0.join("target");
    project
}

fn version_app(editor: BevyVersion) -> App {
    let folder = TestFolder::new();
    folder
        .package(".", "game", "src/main.rs", "bevy = \"*\"")
        .write(
            "Cargo.lock",
            &lock(&locked_bevy("0.20.0", Some(REGISTRY)), "bevy"),
        );
    let project = Project::open(&folder.0).unwrap();
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        bevy::scene::ScenePlugin,
        ProjectShellPlugin,
    ))
    .init_asset::<Image>()
    .init_asset::<bevy::image::Svg>()
    .init_asset::<Font>()
    .init_resource::<RecentProjects>()
    .init_resource::<bevy::editor::EditorMenus>()
    .add_message::<bevy::window::WindowCloseRequested>()
    .insert_resource(project)
    .insert_resource(EditorBevyVersion(editor));
    app.world_mut().spawn((Node::default(), InspectorOverlay));
    app.world_mut().spawn((
        Text::default(),
        Node {
            display: Display::None,
            ..default()
        },
        VersionStatus,
    ));
    for _ in 0..3 {
        app.update();
    }
    app
}

fn dialogs(app: &mut App) -> Vec<Entity> {
    let world = app.world_mut();
    world
        .query_filtered::<Entity, With<VersionDialog>>()
        .iter(world)
        .collect()
}

fn version_status(app: &mut App) -> (String, Display) {
    let world = app.world_mut();
    let (text, node) = world
        .query_filtered::<(&Text, &Node), With<VersionStatus>>()
        .single(world)
        .unwrap();
    (text.0.clone(), node.display)
}

#[test]
fn another_bevy_version_is_shown_in_a_dialog_and_stays_marked_after_it_closes() {
    let mut app = version_app(BevyVersion {
        version: "0.19.0".to_owned(),
        commit: None,
    });
    let open = dialogs(&mut app);
    assert_eq!(open.len(), 1);
    let world = app.world_mut();
    let texts: Vec<_> = world
        .query::<&Text>()
        .iter(world)
        .map(|text| text.0.clone())
        .collect();
    assert!(texts.contains(&"game uses Bevy 0.20.0.".to_owned()));
    assert!(texts.contains(&"This editor is made for Bevy 0.19.0.".to_owned()));

    app.world_mut().trigger(RequestClose { source: open[0] });
    app.update();
    assert!(dialogs(&mut app).is_empty());
    let (status, display) = version_status(&mut app);
    assert!(status.contains("0.20.0"));
    assert_eq!(display, Display::Flex);
}

#[test]
fn the_same_bevy_version_shows_no_dialog() {
    let mut app = version_app(BevyVersion {
        version: "0.20.0".to_owned(),
        commit: None,
    });
    assert!(dialogs(&mut app).is_empty());
    assert_eq!(app.world().resource::<VersionMismatch>().0, None);
    assert_eq!(version_status(&mut app).1, Display::None);
}
