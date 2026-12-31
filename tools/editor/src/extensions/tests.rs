use std::{
    fs,
    io::{Cursor, Write},
    sync::PoisonError,
    time::{Duration, Instant},
};

use bevy::{
    editor::{
        extension::{folder, record, EditorExtensionAppExt},
        remote::RemoteRefusals,
        OpenFile, ProjectFilesPlugin, Unattended,
    },
    input_focus::{FocusCause, InputFocus},
    inspector::overlay::InspectorOverlay,
    operations::{prelude::*, OperationsPlugin},
    text::{EditableText, LineBreak},
    ui::Checked,
    ui_widgets::{Activate, ModalDialog, RequestClose, ValueChange},
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

use super::{
    dialogs::{
        control_key, notice, ExtensionsDialog, FileInput, InstallDialog, RefusedDialog,
        RemoveDialog, RowControl, TrustDialog,
    },
    operations::{
        named, InstallExtension, RemoveExtension, RestartEditor, RetryExtension, ShowExtensions,
        TrustExtension, UseExtension,
    },
    project_file::FILE,
    *,
};
use crate::{
    open::{take_next_project, NextProject},
    tests::{TestFolder, OPENS_PROJECT},
};

const NAME: &str = "hello";

fn build() -> Build {
    Build::new(&record::BUILD, &["bevy_ui"])
}

/// A project and the folders of a user.
struct TestUser {
    folder: TestFolder,
    project: Project,
}

impl TestUser {
    fn new() -> Self {
        let folder = TestFolder::new();
        let manifest = "[package]\nname = \"game\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
        folder
            .write("game/Cargo.toml", manifest)
            .write("game/src/main.rs", "")
            .write("game/assets/readme.txt", "");
        let project = Project::open(&folder.0.join("game")).unwrap();
        Self { folder, project }
    }

    /// A user whose project already lists the extension.
    fn with_listed(version: &str) -> Self {
        let user = Self::new();
        user.list(&format!("[extensions]\n{NAME} = \"{version}\"\n"));
        user
    }

    fn list(&self, text: &str) {
        fs::write(self.project.folder.join(FILE), text).unwrap();
    }

    fn listed(&self) -> Option<String> {
        fs::read_to_string(self.project.folder.join(FILE)).ok()
    }

    fn store(&self) -> ExtensionStore {
        ExtensionStore::new(self.folder.0.join("data"), self.folder.0.join("settings"))
    }

    fn package(&self, version: &str, build: &Build) -> PathBuf {
        self.package_that(version, build, "Says hello")
    }

    fn package_that(&self, version: &str, build: &Build, description: &str) -> PathBuf {
        let library = "libraries/libhello.so";
        let metadata = json!({
            "format": 1,
            "name": NAME,
            "version": version,
            "authors": ["Ann\nNobody", "Bo\u{202e}"],
            "description": description,
            "builds": { &build.target: {
                "library": library,
                "checksum": "0".repeat(64),
                "build": build,
                "crates": [],
            }},
        });
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in [
            ("extension.json", metadata.to_string()),
            (library, String::new()),
        ] {
            writer.start_file(name, options).unwrap();
            writer.write_all(bytes.as_bytes()).unwrap();
        }
        let file = self.folder.0.join(format!("{NAME}-{version}.bext"));
        fs::write(&file, writer.finish().unwrap().into_inner()).unwrap();
        file
    }

    fn install(&self, version: &str) -> ExtensionId {
        let file = self.package(version, &build());
        self.store().install(&file, true).unwrap().id
    }

    fn trust(&self, version: &str) -> ExtensionId {
        let id = self.install(version);
        self.store().answer(&id, true).unwrap();
        id
    }

    fn plan(&self, arguments: ExtensionArguments) -> StartPlan {
        let store = Ok(self.store());
        StartPlan::with_store(&self.project, true, arguments, Some(build()), store)
    }

    /// Leaves the note of an editor that ended while it loaded the extension.
    fn leave_note(&self, id: &ExtensionId) {
        drop(self.store().start().unwrap());
        let starts = self.store().packages().join("starts");
        let note = json!({ "suspects": [id], "runs": false });
        fs::write(starts.join("left.json"), note.to_string()).unwrap();
    }

    /// The files that a start loads.
    fn files(&self) -> Vec<ExtensionFile> {
        self.plan(ExtensionArguments::default()).files
    }

    fn app(&self) -> App {
        self.app_with(self.plan(ExtensionArguments::default()))
    }

    fn app_with(&self, plan: StartPlan) -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::scene::ScenePlugin,
            OperationsPlugin,
            ExtensionsPlugin,
            ProjectFilesPlugin::new(self.project.assets())
                .with_project_folder(&self.project.folder, []),
        ))
        .init_asset::<Image>()
        .init_asset::<bevy::image::Svg>()
        .init_asset::<Font>()
        .init_resource::<InputFocus>()
        .insert_resource(self.project.clone())
        .insert_resource(plan.extensions);
        app.world_mut().spawn((Node::default(), InspectorOverlay));
        app.finish();
        app.cleanup();
        update(&mut app);
        app
    }
}

fn update(app: &mut App) {
    for _ in 0..5 {
        app.update();
    }
}

fn count<T: Component>(app: &mut App) -> usize {
    let world = app.world_mut();
    world.query::<&T>().iter(world).count()
}

fn texts(app: &mut App) -> String {
    let world = app.world_mut();
    let mut texts = world.query::<&Text>();
    let texts: Vec<_> = texts.iter(world).map(|text| text.0.as_str()).collect();
    texts.join("\n")
}

fn control(app: &mut App, key: &str) -> Option<Entity> {
    let world = app.world_mut();
    let mut controls = world.query::<(Entity, &RowControl)>();
    let mut controls = controls.iter(world);
    controls
        .find(|(_, control)| control.0 == key)
        .map(|(entity, _)| entity)
}

fn press(app: &mut App, key: &str) {
    let entity = control(app, key).unwrap_or_else(|| panic!("there is no control {key}"));
    app.world_mut().trigger(Activate { entity });
    update(app);
}

fn switch(app: &mut App, value: bool) {
    let source = control(app, &control_key(NAME, "use")).unwrap();
    let is_final = true;
    app.world_mut().trigger(ValueChange {
        source,
        value,
        is_final,
    });
    update(app);
}

fn is_on(app: &mut App) -> bool {
    let switch = control(app, &control_key(NAME, "use")).unwrap();
    app.world().get::<Checked>(switch).is_some()
}

fn close<T: Component>(app: &mut App) {
    let world = app.world_mut();
    let source = world
        .query_filtered::<Entity, With<T>>()
        .single(world)
        .unwrap();
    world.trigger(RequestClose { source });
    update(app);
}

fn focused(app: &App) -> Option<&str> {
    let focused = app.world().resource::<InputFocus>().get()?;
    Some(&app.world().get::<RowControl>(focused)?.0)
}

fn focus(app: &mut App, entity: Entity) {
    let mut focus = app.world_mut().resource_mut::<InputFocus>();
    focus.set(entity, FocusCause::Navigated);
}

fn show(app: &mut App) {
    app.world_mut().run_operation::<ShowExtensions>().unwrap();
    update(app);
}

fn extensions(app: &App) -> &ProjectExtensions {
    app.world().resource::<ProjectExtensions>()
}

fn obstacle(app: &App) -> Option<ExtensionObstacle> {
    extensions(app).get(NAME).unwrap().obstacle.clone()
}

/// Runs an operation as a script does and returns its problem.
fn script(app: &mut App, id: &str, args: OperationArgs) -> Option<String> {
    let world = app.world_mut();
    world.init_resource::<Unattended>();
    let result = world.run_operation_for_reply(id, args);
    world.remove_resource::<Unattended>();
    update(app);
    result.map_or_else(|error| Some(error.to_string()), |(_, reply)| reply.problem)
}

#[test]
fn the_file_of_a_project_alone_loads_nothing() {
    let user = TestUser::with_listed("1.0.0");
    assert_eq!(user.files(), []);
    assert!(!user.folder.0.join("data").exists());
    let mut app = user.app();
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    let (text, details) = notice(extensions(&app)).unwrap();
    assert_eq!(text, "Check extensions");
    assert!(
        details.contains("hello 1.0.0, which is not installed"),
        "{details}"
    );

    let id = user.install("1.0.0");
    assert_eq!(user.files(), []);
    user.store().answer(&id, false).unwrap();
    assert_eq!(user.files(), []);
    user.store().answer(&id, true).unwrap();
    let files = user.files();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].checksum, Some(id.checksum));
}

#[test]
fn the_extensions_of_a_project_wait_until_the_project_is_trusted() {
    let user = TestUser::with_listed("1.0.0");
    let id = user.trust("1.0.0");
    let plan = |user: &TestUser| {
        let store = Ok(user.store());
        let arguments = ExtensionArguments::default();
        StartPlan::with_store(&user.project, false, arguments, Some(build()), store)
    };
    let untrusted = plan(&user);
    assert_eq!(untrusted.files, []);
    let mut app = user.app_with(untrusted);
    assert!(!extensions(&app).needs_restart());
    show(&mut app);
    let shown = texts(&mut app);
    assert!(
        shown.contains("because you did not say that you trust the project"),
        "{shown}"
    );
    assert!(control(&mut app, "project").is_some());
    let world = app.world_mut();
    let answer = world.run_system_cached_with(describe_extensions, None);
    assert_eq!(answer.unwrap().unwrap()["extensions"][0]["ready"], false);
    let mut list = app.world_mut().resource_mut::<ProjectExtensions>();
    list.trust_project(&user.project);
    assert!(list.needs_restart());

    user.store().answer(&id, false).unwrap();
    user.install("1.1.0");
    let mut app = user.app_with(plan(&user));
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    let mut list = app.world_mut().resource_mut::<ProjectExtensions>();
    list.trust_project(&user.project);
    update(&mut app);
    assert_eq!(count::<TrustDialog>(&mut app), 1);
}

#[test]
fn an_installed_extension_is_not_loaded_in_other_projects() {
    let user = TestUser::new();
    user.trust("1.0.0");
    assert_eq!(user.files(), []);
    assert_eq!(user.listed(), None);
}

#[test]
fn a_changed_package_is_asked_about_again() {
    let user = TestUser::with_listed("1.0.0");
    user.trust("1.0.0");
    assert_eq!(user.files().len(), 1);
    let other = user.package_that("1.0.0", &build(), "Says something else");
    fs::copy(other, user.store().packages().join("hello.bext")).unwrap();
    assert_eq!(user.files(), []);
    let mut app = user.app();
    assert_eq!(count::<TrustDialog>(&mut app), 1);
    let shown = texts(&mut app);
    assert!(
        shown.contains("You trusted hello 1.0.0 before. This is another file"),
        "{shown}"
    );
    press(&mut app, "trust");
    user.install("1.1.0");
    assert!(texts(&mut user.app()).contains("You trusted hello 1.0.0 before"));
}

#[test]
fn the_user_is_asked_at_the_start_and_can_say_no() {
    let user = TestUser::with_listed("1.0.0");
    user.install("1.0.0");
    let mut app = user.app();
    assert_eq!(count::<TrustDialog>(&mut app), 1);
    let shown = texts(&mut app);
    for text in [
        "hello 1.0.0",
        "Authors, as its file says: Ann Nobody, Bo",
        "a program that runs with all of your rights",
    ] {
        assert!(shown.contains(text), "{shown}");
    }
    assert!(!shown.contains('\u{202e}'));
    assert!(!shown.contains("You trusted"), "{shown}");
    assert_eq!(focused(&app), Some("distrust"));
    close::<TrustDialog>(&mut app);
    assert_eq!(obstacle(&app), Some(ExtensionObstacle::NotAsked));
    assert_eq!(count::<ModalDialog>(&mut app), 0);

    let mut app = user.app();
    press(&mut app, "distrust");
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    assert_eq!(obstacle(&app), Some(ExtensionObstacle::NotTrusted));
    assert_eq!(notice(extensions(&app)), None);
    let mut app = user.app();
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    assert_eq!(user.files(), []);

    show(&mut app);
    press(&mut app, "hello/trust");
    press(&mut app, "trust");
    assert_eq!(count::<ExtensionsDialog>(&mut app), 1);
    assert!(extensions(&app).needs_restart());
    assert!(control(&mut app, "restart").is_some());
    assert_eq!(user.files().len(), 1);
}

#[test]
fn a_question_waits_until_no_other_dialog_is_open() {
    let user = TestUser::new();
    user.install("1.0.0");
    let mut app = user.app();
    let other = app.world_mut().spawn(ModalDialog).id();
    let mut extensions = app.world_mut().resource_mut::<ProjectExtensions>();
    extensions.questions.push_back(NAME.to_owned());
    update(&mut app);
    assert_eq!(count::<TrustDialog>(&mut app), 0);
    app.world_mut().despawn(other);
    update(&mut app);
    assert_eq!(count::<TrustDialog>(&mut app), 1);
}

#[test]
fn switching_on_asks_for_trust_before_the_project_is_changed() {
    let user = TestUser::new();
    user.install("1.0.0");
    let mut app = user.app();
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    show(&mut app);
    assert!(!is_on(&mut app));
    switch(&mut app, true);
    assert_eq!(count::<TrustDialog>(&mut app), 1);
    assert_eq!(count::<ExtensionsDialog>(&mut app), 0);
    press(&mut app, "distrust");
    assert_eq!(count::<ExtensionsDialog>(&mut app), 1);
    assert!(!is_on(&mut app));
    assert_eq!(user.listed(), None);

    switch(&mut app, true);
    press(&mut app, "trust");
    assert!(is_on(&mut app));
    assert_eq!(focused(&app), Some("hello/use"));
    assert_eq!(user.listed().unwrap(), "[extensions]\nhello = \"1.0.0\"\n");
    assert!(extensions(&app).needs_restart());

    switch(&mut app, false);
    assert!(!is_on(&mut app));
    assert_eq!(focused(&app), Some("hello/use"));
    assert_eq!(user.listed().unwrap(), "[extensions]\n");
    assert!(!extensions(&app).needs_restart());
    switch(&mut app, true);
    assert_eq!(count::<TrustDialog>(&mut app), 0);
    assert!(is_on(&mut app));
}

#[test]
fn a_script_cannot_trust_an_extension() {
    let user = TestUser::with_listed("1.0.0");
    let mut app = user.app();
    let refusals = format!("{:?}", app.world().resource::<RemoteRefusals>());
    for id in [TrustExtension::ID, RestartEditor::ID] {
        assert!(refusals.contains(id), "{refusals}");
    }
    let file = user.package("1.0.0", &build()).display().to_string();
    let args = || OperationArgs::new().with("file", file.clone());
    assert_eq!(script(&mut app, InstallExtension::ID, args()), None);
    assert_eq!(obstacle(&app), Some(ExtensionObstacle::NotAsked));
    for (id, args) in [
        (InstallExtension::ID, args().with("replace", true)),
        (UseExtension::ID, UseExtension::args(NAME, true)),
        (UseExtension::ID, UseExtension::args(NAME, false)),
        (UseExtension::ID, UseExtension::args(NAME, true)),
        (TrustExtension::ID, named(NAME)),
        (RetryExtension::ID, named(NAME)),
        (ShowExtensions::ID, OperationArgs::new()),
    ] {
        script(&mut app, id, args);
        assert_eq!(count::<ModalDialog>(&mut app), 0, "{id}");
        assert_eq!(obstacle(&app), Some(ExtensionObstacle::NotAsked), "{id}");
        assert_eq!(user.files(), [], "{id}");
    }
    let problem = script(&mut app, UseExtension::ID, UseExtension::args(NAME, true));
    assert!(problem.unwrap().contains("Only a person can"));
    assert_eq!(user.listed().unwrap(), "[extensions]\n");

    let newer = user.package("1.1.0", &build()).display().to_string();
    let newer = OperationArgs::new().with("file", newer);
    let problem = script(&mut app, InstallExtension::ID, newer.clone()).unwrap();
    assert!(problem.contains("Set `replace`"), "{problem}");
    let replaced = script(&mut app, InstallExtension::ID, newer.with("replace", true));
    assert_eq!(replaced, None);
    assert_eq!(script(&mut app, RemoveExtension::ID, named(NAME)), None);
    assert!(extensions(&app).list.is_empty());
}

#[test]
fn an_extension_that_ended_an_editor_is_off_until_it_is_tried_again() {
    let user = TestUser::with_listed("1.0.0");
    let id = user.trust("1.0.0");
    user.leave_note(&id);
    let plan = user.plan(ExtensionArguments::default());
    assert_eq!(plan.files, []);
    let mut app = user.app_with(plan);
    assert_eq!(count::<ExtensionsDialog>(&mut app), 1);
    let shown = texts(&mut app);
    assert!(
        shown.contains("These extensions are off now: hello."),
        "{shown}"
    );
    assert!(
        shown.contains("an editor ended while it was starting"),
        "{shown}"
    );
    assert_eq!(focused(&app), Some("hello/retry"));
    close::<ExtensionsDialog>(&mut app);
    assert_eq!(count::<ExtensionsDialog>(&mut app), 0);

    let mut app = user.app();
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    assert!(notice(extensions(&app)).is_some());
    show(&mut app);
    let retry = control(&mut app, "hello/retry").unwrap();
    focus(&mut app, retry);
    press(&mut app, "hello/retry");
    assert_eq!(focused(&app), Some("hello/use"));
    assert_eq!(obstacle(&app), None);
    assert!(control(&mut app, "restart").is_some());
    assert_eq!(user.files().len(), 1);
}

#[test]
fn the_end_of_an_editor_is_told_even_after_starts_that_do_not_show_it() {
    let user = TestUser::with_listed("1.0.0");
    let id = user.trust("1.0.0");
    user.leave_note(&id);
    let plan = user.plan(ExtensionArguments {
        none: true,
        ..Default::default()
    });
    let mut app = user.app_with(plan);
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    let listed = user.listed().unwrap();
    user.list("");
    assert_eq!(count::<ModalDialog>(&mut user.app()), 0);
    user.list(&listed);
    for shown in [1, 0] {
        assert_eq!(count::<ExtensionsDialog>(&mut user.app()), shown);
        assert_eq!(user.files(), []);
    }
}

#[test]
#[cfg(unix)]
fn a_start_that_cannot_be_noted_is_told_for_the_whole_run() {
    use std::os::unix::fs::PermissionsExt;
    let user = TestUser::with_listed("1.0.0");
    user.trust("1.0.0");
    drop(user.store().start().unwrap());
    let starts = user.store().packages().join("starts");
    let set_mode = |mode| fs::set_permissions(&starts, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o500);
    if fs::write(starts.join("test"), "").is_ok() {
        return;
    }
    let mut app = user.app();
    show(&mut app);
    let (text, details) = notice(extensions(&app)).unwrap();
    assert_eq!(text, "Check extensions");
    assert!(details.contains("cannot note which one"), "{details}");
    let shown = texts(&mut app);
    for text in [
        "cannot note which one it loads",
        "It is off, because the editor could not note that it starts.",
        "Restart the editor when that is solved.",
    ] {
        assert!(shown.contains(text), "{shown}");
    }
    assert!(!shown.contains("It starts with the next start"), "{shown}");
    set_mode(0o700);
}

#[test]
fn a_restart_ends_the_app_and_loads_extensions_again() {
    let _guard = OPENS_PROJECT.lock().unwrap_or_else(PoisonError::into_inner);
    let user = TestUser::with_listed("1.0.0");
    let plan = user.plan(ExtensionArguments {
        none: true,
        ..Default::default()
    });
    let mut app = user.app_with(plan);
    show(&mut app);
    app.world_mut().run_operation::<RestartEditor>().unwrap();
    assert!(app.should_exit().is_some());
    assert_eq!(count::<ExtensionsDialog>(&mut app), 0);
    let next = NextProject {
        folder: user.project.folder.clone(),
        with_extensions: true,
    };
    assert_eq!(take_next_project(), Some(next));
}

#[test]
fn no_extensions_leaves_all_of_them_off() {
    let user = TestUser::with_listed("1.0.0");
    user.trust("1.0.0");
    let plan = user.plan(ExtensionArguments {
        none: true,
        ..Default::default()
    });
    assert_eq!(plan.files, []);
    assert!(plan.start.is_none());
    assert!(plan.extensions.list.is_empty());
    let mut app = user.app_with(plan);
    assert_eq!(notice(extensions(&app)).unwrap().0, "Extensions are off");
    show(&mut app);
    assert!(control(&mut app, "restart").is_some());
}

#[test]
fn no_extensions_starts_while_another_program_has_locked_them() {
    let user = TestUser::with_listed("1.0.0");
    user.trust("1.0.0");
    let _lock = folder::lock_folder(user.store().packages()).unwrap();
    let start = Instant::now();
    user.plan(ExtensionArguments {
        none: true,
        ..Default::default()
    });
    assert!(start.elapsed() < Duration::from_secs(1));
    let plan = user.plan(ExtensionArguments::default());
    assert_eq!(plan.files, []);
    let (_, details) = notice(&plan.extensions).unwrap();
    assert!(details.contains("another program has locked"), "{details}");
}

#[test]
fn a_named_file_takes_the_place_of_the_installed_one_and_is_not_kept_as_trusted() {
    let user = TestUser::with_listed("1.0.0");
    user.trust("1.0.0");
    let file = user.package("1.2.0", &build());
    let plan = user.plan(ExtensionArguments {
        files: vec![file.clone()],
        none: false,
    });
    assert_eq!(plan.files, [ExtensionFile::from(file.clone())]);
    assert!(!plan.extensions.needs_restart());
    user.store().install(&file, true).unwrap();
    assert_eq!(user.files(), []);
}

#[test]
fn another_version_than_the_listed_one_is_loaded_and_told() {
    let user = TestUser::with_listed("1.0.0");
    user.trust("1.1.0");
    assert_eq!(user.files().len(), 1);
    let mut app = user.app();
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    let (_, details) = notice(extensions(&app)).unwrap();
    assert!(
        details.contains("1.0.0, and 1.1.0 is installed"),
        "{details}"
    );
    show(&mut app);
    press(&mut app, "hello/version");
    assert_eq!(user.listed().unwrap(), "[extensions]\nhello = \"1.1.0\"\n");
    assert_eq!(notice(extensions(&app)), None);
}

#[test]
fn another_version_that_is_not_trusted_is_told_with_both_versions() {
    let user = TestUser::with_listed("1.0.0");
    user.install("1.1.0");
    assert_eq!(user.files(), []);
    let (_, details) = notice(extensions(&user.app())).unwrap();
    assert!(
        details.contains("1.0.0, and 1.1.0 is installed. It is off until you say"),
        "{details}"
    );
}

#[test]
fn a_damaged_project_file_is_told_and_kept() {
    const DAMAGED: &str = "[extensions\nhello = 1";
    let user = TestUser::new();
    user.trust("1.0.0");
    user.list(DAMAGED);
    assert_eq!(user.files(), []);
    let mut app = user.app();
    assert!(notice(extensions(&app))
        .unwrap()
        .1
        .contains("mistake in line 1"));
    show(&mut app);
    switch(&mut app, true);
    assert!(!is_on(&mut app));
    assert_eq!(user.listed().unwrap(), DAMAGED);
}

#[test]
fn an_extension_for_another_editor_says_why_and_cannot_be_switched_on() {
    let user = TestUser::new();
    let other = Build {
        rustc: "another compiler".into(),
        ..build()
    };
    let file = user.package("1.0.0", &other);
    user.store().install(&file, false).unwrap();
    let mut app = user.app();
    show(&mut app);
    assert!(texts(&mut app).contains("another compiler"));
    switch(&mut app, true);
    assert_eq!(count::<TrustDialog>(&mut app), 0);
    assert_eq!(user.listed(), None);
}

fn type_path(app: &mut App, path: &Path) {
    let world = app.world_mut();
    let mut inputs = world.query_filtered::<&mut EditableText, With<FileInput>>();
    let mut input = inputs.single_mut(world).unwrap();
    *input = EditableText::new(path.display().to_string());
    update(app);
}

fn press_button(app: &mut App, text: &str) {
    let world = app.world_mut();
    let mut texts = world.query::<(&Text, &ChildOf)>();
    let found = texts.iter(world).find(|(shown, _)| shown.0 == text);
    let entity = found
        .unwrap_or_else(|| panic!("there is no button {text}"))
        .1
        .parent();
    world.trigger(Activate { entity });
    update(app);
}

#[test]
fn a_newer_version_replaces_the_installed_one_after_asking() {
    let user = TestUser::new();
    user.install("1.0.0");
    let newer = user.package("1.1.0", &build());
    let mut app = user.app();
    show(&mut app);
    press(&mut app, "install");
    assert_eq!(count::<ExtensionsDialog>(&mut app), 0);
    type_path(&mut app, &user.folder.0.join("missing.bext"));
    assert!(texts(&mut app).contains("hello-1.1.0.bext"));
    press_button(&mut app, "Install");
    assert!(texts(&mut app).contains("cannot be read"));

    type_path(&mut app, &newer);
    press_button(&mut app, "Install");
    let version = |app: &App| {
        let listed = extensions(app).get(NAME).unwrap();
        listed.installed.as_ref().unwrap().id.version.clone()
    };
    assert_eq!(version(&app), "1.0.0");
    assert!(texts(&mut app).contains("hello 1.1.0 would replace it"));
    press_button(&mut app, "Replace");
    assert_eq!(version(&app), "1.1.0");
    assert_eq!(count::<InstallDialog>(&mut app), 0);
    assert_eq!(count::<ExtensionsDialog>(&mut app), 1);
    assert_eq!(focused(&app), Some("hello/use"));
}

#[test]
fn opening_a_package_in_the_files_panel_offers_to_install_it() {
    let user = TestUser::new();
    let file = user.package("1.0.0", &build());
    let place = user.project.folder.join("tool.bext");
    fs::copy(file, &place).unwrap();
    let mut app = user.app();
    app.world_mut()
        .run_operation_with::<OpenFile>(OpenFile::args("/tool.bext"))
        .unwrap();
    app.update();
    let world = app.world_mut();
    let path = world.query::<&FileInput>().single(world).unwrap().0.clone();
    assert_eq!(path, place.display().to_string());
    assert_eq!(count::<InstallDialog>(&mut app), 1);
    close::<InstallDialog>(&mut app);
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    assert!(!user.store().packages().exists());
}

#[test]
fn an_editor_without_a_shared_library_says_that_it_cannot_use_extensions() {
    let user = TestUser::with_listed("1.0.0");
    user.trust("1.0.0");
    let arguments = ExtensionArguments::default();
    let plan = StartPlan::with_store(&user.project, true, arguments, None, Ok(user.store()));
    assert_eq!(plan.files, []);
    let mut app = user.app_with(plan);
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    show(&mut app);
    assert!(texts(&mut app).contains("This editor cannot load extensions"));
    assert!(control(&mut app, "install").is_none());
    assert!(control(&mut app, "hello/use").is_none());
    let args = UseExtension::args(NAME, true);
    assert!(script(&mut app, UseExtension::ID, args).is_some());
}

#[test]
fn removing_an_extension_moves_the_focus_to_a_button_that_is_left() {
    let user = TestUser::new();
    user.install("1.0.0");
    let mut app = user.app();
    show(&mut app);
    let remove = control(&mut app, "hello/remove").unwrap();
    focus(&mut app, remove);
    press(&mut app, "hello/remove");
    assert!(extensions(&app).list.is_empty());
    assert_eq!(focused(&app), Some("install"));
}

#[test]
fn removing_an_extension_that_is_wanted_asks_first() {
    for (is_used, is_trusted) in [(true, false), (false, true)] {
        let user = match is_used {
            true => TestUser::with_listed("1.0.0"),
            false => TestUser::new(),
        };
        let id = user.install("1.0.0");
        if is_trusted {
            user.store().answer(&id, true).unwrap();
        }
        let mut app = user.app();
        if is_used {
            close::<TrustDialog>(&mut app);
        }
        show(&mut app);
        press(&mut app, "hello/remove");
        assert_eq!(count::<RemoveDialog>(&mut app), 1);
        assert_eq!(count::<ExtensionsDialog>(&mut app), 0);
        assert_eq!(focused(&app), Some("keep"));
        let shown = texts(&mut app);
        assert_eq!(shown.contains("This project uses it"), is_used);
        assert_eq!(shown.contains("You trust it"), is_trusted);
        press(&mut app, "keep");
        assert_eq!(focused(&app), Some("hello/remove"));
        press(&mut app, "hello/remove");
        close::<RemoveDialog>(&mut app);
        assert!(extensions(&app).get(NAME).unwrap().installed.is_some());

        press(&mut app, "hello/remove");
        press(&mut app, "remove");
        assert_eq!(count::<RemoveDialog>(&mut app), 0);
        assert_eq!(count::<ExtensionsDialog>(&mut app), 1);
        assert_eq!(user.store().list(&[], None).unwrap(), []);
    }
}

#[test]
fn long_names_can_break_anywhere() {
    let long = format!("1.0.0-{}", "a".repeat(58));
    let user = TestUser::with_listed("1.0.0");
    user.install(&long);
    let mut app = user.app();
    let check = |app: &mut App| {
        let world = app.world_mut();
        let mut texts = world.query::<(&Text, &TextLayout, &Node)>();
        let mut found = 0;
        for (text, layout, node) in texts.iter(world) {
            let longest = text.0.split(' ').map(str::len).max().unwrap();
            if longest > 30 {
                assert_eq!(layout.linebreak, LineBreak::WordOrCharacter, "{}", text.0);
                assert_eq!(node.min_width, Val::Auto, "{}", text.0);
                found += 1;
            }
        }
        assert!(found > 0);
    };
    check(&mut app);
    press(&mut app, "trust");
    check(&mut app);
    press(&mut app, "hello/remove");
    check(&mut app);
}

#[test]
fn a_script_removes_an_extension_without_a_question() {
    let user = TestUser::with_listed("1.0.0");
    user.trust("1.0.0");
    let mut app = user.app();
    assert_eq!(script(&mut app, RemoveExtension::ID, named(NAME)), None);
    assert_eq!(count::<ModalDialog>(&mut app), 0);
    assert_eq!(user.store().list(&[], None).unwrap(), []);
}

#[test]
fn an_answer_is_only_for_the_file_that_was_shown() {
    let user = TestUser::with_listed("1.0.0");
    user.install("1.0.0");
    let mut app = user.app();
    assert_eq!(count::<TrustDialog>(&mut app), 1);
    let other = user.package_that("1.0.0", &build(), "Says something else");
    fs::copy(other, user.store().packages().join("hello.bext")).unwrap();
    press(&mut app, "trust");
    assert_eq!(obstacle(&app), Some(ExtensionObstacle::NotAsked));
    assert_eq!(user.files(), []);
}

#[test]
fn scripts_can_read_the_list() {
    let user = TestUser::with_listed("1.0.0");
    user.install("1.0.0");
    let mut app = user.app();
    let world = app.world_mut();
    let answer = world.run_system_cached_with(describe_extensions, None);
    let answer = answer.unwrap().unwrap();
    assert_eq!(answer["extensions"][0]["name"], NAME);
    assert_eq!(answer["extensions"][0]["ready"], false);
    assert_eq!(answer["needs_restart"], false);
    let problems = extension_problems(world);
    assert_eq!(problems[0].message, "The extension hello needs attention");
}

#[test]
#[cfg(not(any(windows, target_vendor = "apple")))]
fn libraries_are_only_unpacked_in_a_folder_of_the_user() {
    let folder = |variables: &'static [(&str, &str)]| {
        own_folder(Place::Cache, |name| {
            let found = variables.iter().find(|(other, _)| *other == name);
            found.map(|(_, value)| value.into())
        })
    };
    let expected = |start: &str| Some(Path::new(start).join(SETTINGS));
    assert_eq!(
        folder(&[("HOME", "/home/ann")]),
        expected("/home/ann/.cache")
    );
    let both = &[("HOME", "/home/ann"), ("XDG_CACHE_HOME", "/caches")];
    assert_eq!(folder(both), expected("/caches"));
    let data = own_folder(Place::Data, |name| {
        (name == "HOME").then(|| "/home/ann".into())
    });
    assert_eq!(data, expected("/home/ann/.local/share"));
    assert_eq!(folder(&[]), None);
    assert_eq!(folder(&[("HOME", ""), ("XDG_CACHE_HOME", "caches")]), None);
}

#[test]
fn a_check_names_what_is_wrong() {
    let error = check_extension(Path::new("missing.bext"), None).unwrap_err();
    assert!(error.contains("cannot load extensions"), "{error}");
}

#[test]
#[expect(
    unsafe_code,
    reason = "The function that loads extensions trusts them."
)]
fn a_refused_extension_is_shown_with_its_reason_and_the_editor_goes_on() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::scene::ScenePlugin,
        ExtensionsPlugin,
    ))
    .init_asset::<Image>()
    .init_asset::<bevy::image::Svg>()
    .init_asset::<Font>();
    // SAFETY: There is no such file, so no code runs.
    unsafe {
        app.load_editor_extensions([PathBuf::from("missing")], None, bevy::editor_build!());
    }
    app.world_mut().spawn((Node::default(), InspectorOverlay));
    for _ in 0..3 {
        app.update();
    }

    let reason = app.world().resource::<EditorExtensions>().refused[0]
        .error
        .to_string();
    let world = app.world_mut();
    let texts: Vec<_> = world.query::<&Text>().iter(world).collect();
    assert!(texts.iter().any(|text| text.0 == "missing"));
    assert!(texts.iter().any(|text| text.0 == reason));

    let problems = extension_problems(world);
    assert_eq!(problems[0].message, "The extension missing was not loaded");
    assert_eq!(problems[0].details, reason);

    let mut dialogs = world.query_filtered::<Entity, With<RefusedDialog>>();
    let dialog = dialogs.single(world).unwrap();
    world.trigger(RequestClose { source: dialog });
    app.update();
    app.update();
    assert!(dialogs.iter(app.world()).next().is_none());
}

#[test]
fn a_long_file_name_keeps_its_end() {
    let name = format!("{}-1.2.0.bext", "a".repeat(64));
    let short = dialogs::short_file_name(&name);
    assert_eq!(short.len(), 48);
    assert!(short.ends_with("a-1.2.0.bext"), "{short}");
    let name = "hello-1.2.0.bext";
    assert_eq!(dialogs::short_file_name(name), name);
}
