//! Asks once for each project whether the user trusts its code. Without that, nothing of the project
//! runs and Cargo does not read the configuration in its folder.

use std::{
    io,
    path::{Path, PathBuf},
};

use bevy::{
    editor::{
        cancel_with, extension::folder, is_unattended, open_editor_dialog,
        remote::EditorRemoteAppExt, EditorMenuAppExt, EditorMenuEntry, EditorMenus,
        EditorShellAppExt, EditorStatusItem,
    },
    feathers::{
        constants::size,
        controls::{
            ButtonVariant, FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
            FeathersDialogFooter, FeathersDialogHeader,
        },
        display::{caption, label, label_dim},
        font_styles::InheritableFont,
    },
    input_focus::AutoFocus,
    inspector::{
        operation_tooltip::{described_tooltip, TooltipParts},
        overlay::InspectorOverlay,
    },
    operations::prelude::*,
    platform::dirs::preferences_dir,
    prelude::*,
    ui_widgets::{popover::PopoverSide, Activate, ModalDialog, RequestClose},
};
use serde::{Deserialize, Serialize};

use crate::{
    extensions::ProjectExtensions,
    project::{Project, ProjectError},
    types::Worker,
    SETTINGS,
};

const ANSWERS: &str = "projects.json";

/// Why a project is not built, for the places that would show what comes from it.
pub const NOT_TRUSTED: &str =
    "The project is not built or played, because you did not say that you \
    trust it. \"Trust Project...\" in the Project menu changes that";

/// Asks about a project the user has not answered for, and adds the operation that asks again.
pub struct ProjectTrustPlugin;

impl Plugin for ProjectTrustPlugin {
    fn build(&self, app: &mut App) {
        app.register_operation::<TrustProject>()
            .add_editor_menu_entry(
                EditorMenus::PROJECT,
                EditorMenuEntry::operation::<TrustProject>(),
            )
            .add_editor_status_item("project.trust", EditorStatusItem::right(-15, status))
            .refuse_remote_operation(
                TrustProject::ID,
                "Only a person can say in the window of the editor that they trust a project. \
                `bevy-editor --trust-project` says it at the start",
            )
            .add_systems(Update, (ask_once, show_status));
    }
}

/// What the user said about the code of the open project.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct ProjectTrust {
    /// The answer, or `None` before there is one.
    answer: Option<bool>,
    answers: Option<Answers>,
}

impl ProjectTrust {
    /// The state of a project that is trusted without an answer that is kept.
    #[cfg(test)]
    pub const TRUSTED: Self = Self {
        answer: Some(true),
        answers: None,
    };

    /// Whether the code of the project may run.
    pub fn is_trusted(&self) -> bool {
        self.answer == Some(true)
    }
}

/// Whether the code of the open project may run.
pub fn is_trusted(trust: Option<Res<ProjectTrust>>) -> bool {
    trust.is_some_and(|trust| trust.is_trusted())
}

/// Opens the project in `folder` and looks up what the user said about it. `trusts` is an answer that is
/// kept.
pub fn open_project(folder: &Path, trusts: bool) -> Result<(Project, ProjectTrust), ProjectError> {
    open_with(folder, trusts, Answers::of_user())
}

fn open_with(
    folder: &Path,
    trusts: bool,
    answers: Option<Answers>,
) -> Result<(Project, ProjectTrust), ProjectError> {
    let answer = |folder: &Path| answers.as_ref().and_then(|answers| answers.get(folder));
    let is_known = || {
        let package = Project::package_folder(folder);
        package.is_some_and(|package| answer(&package) == Some(true))
    };
    let mut project = match trusts || is_known() {
        true => Project::open_trusted(folder)?,
        false => Project::open(folder)?,
    };
    let mut trust = ProjectTrust {
        answer: answer(&project.folder),
        answers: answers.clone(),
    };
    if trusts {
        trust.answer = Some(true);
        if let Some(Err(error)) = answers.map(|answers| answers.keep(&project.folder, true)) {
            warn!("{}", not_kept(&error));
        }
    } else if trust.is_trusted() {
        project = Project::open_trusted(&project.folder)?;
    }
    Ok((project, trust))
}

fn not_kept(error: &io::Error) -> String {
    format!("The editor asks about the project again next time, because the answer cannot be kept: {error}")
}

/// The answers in the settings folder of the user, by the folder of the project.
#[derive(Clone, Debug, PartialEq)]
struct Answers {
    folder: PathBuf,
}

#[derive(Serialize, Deserialize, Default)]
struct List {
    projects: Vec<Answer>,
}

#[derive(Serialize, Deserialize)]
struct Answer {
    folder: PathBuf,
    trusted: bool,
}

impl Answers {
    fn of_user() -> Option<Self> {
        let folder = preferences_dir()?.join(SETTINGS).join("trust");
        Some(Self { folder })
    }

    fn list(&self) -> List {
        let text = folder::read_own_file(&self.folder, ANSWERS).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// The answer about the project in `folder`, which is a path without links.
    fn get(&self, folder: &Path) -> Option<bool> {
        let projects = self.list().projects;
        let known = projects.into_iter().find(|known| known.folder == folder);
        known.map(|known| known.trusted)
    }

    fn keep(&self, folder: &Path, trusted: bool) -> io::Result<()> {
        let _lock = folder::lock_folder(&self.folder)?;
        let mut list = self.list();
        list.projects.retain(|known| known.folder != folder);
        list.projects.push(Answer {
            folder: folder.to_owned(),
            trusted,
        });
        let mut text = serde_json::to_vec_pretty(&list)?;
        text.push(b'\n');
        folder::write_file(&self.folder.join(ANSWERS), &text)
    }
}

/// Asks whether the user trusts the code of the project. Only their press on a button in the dialog is an
/// answer.
pub struct TrustProject;

impl Operation for TrustProject {
    const ID: &'static str = "project.trust";
    const LABEL: &'static str = "Trust Project...";
    const DESCRIPTION: &'static str =
        "Asks whether you trust the code of the project, so that it can be \
        built and played";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            if !dialogs(world).is_empty() || ask(world).is_some() {
                return OperationOutcome::Finished;
            }
            cancel_with(world, "Nobody can be asked about the project")
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, trust: Option<Res<ProjectTrust>>| {
                trust.is_some_and(|trust| !trust.is_trusted())
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some("You trust this project".to_owned())
        }))
    }
}

/// The dialog that asks whether the user trusts the project.
#[derive(Component, Default, Clone)]
struct TrustDialog;

/// Marker for a button that is an answer.
#[derive(Component, Default, Clone)]
struct AnswerButton(bool);

fn dialogs(world: &mut World) -> Vec<Entity> {
    let mut dialogs = world.query_filtered::<Entity, With<TrustDialog>>();
    dialogs.iter(world).collect()
}

fn ask(world: &mut World) -> Option<Entity> {
    let scene = trust_dialog(world.resource::<Project>());
    open_editor_dialog(world, scene)
}

/// Asks about a project without an answer once no other dialog is open.
fn ask_once(world: &mut World, mut was_asked: Local<bool>) {
    let trust = world.get_resource::<ProjectTrust>();
    if *was_asked || trust.is_none_or(|trust| trust.answer.is_some()) || is_unattended(world) {
        return;
    }
    let mut overlays = world.query_filtered::<(), With<InspectorOverlay>>();
    let mut open = world.query_filtered::<(), With<ModalDialog>>();
    if overlays.iter(world).next().is_some() && open.iter(world).next().is_none() {
        *was_asked = ask(world).is_some();
    }
}

fn trust_dialog(project: &Project) -> impl Scene + use<> {
    let name = project.name.clone();
    let folder = project.folder.display().to_string();
    bsn! {
        @FeathersDialog {
            @width: px(500),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Do you trust this project?")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(6),
                }
                Children [
                    @label(name)
                    @break_anywhere()
                    --
                    @label_dim(folder)
                    @break_anywhere()
                    --
                    @label("To build and play a project, the editor runs its code. That code has all of \
                        your rights. It can read, change and delete your files and use the network.")
                    --
                    @label("Without your trust you can still edit and save its scenes. The project is not \
                        built or played then, its own components are not listed and its extensions are off.")
                    --
                    @label("Only trust it if you know where it is from. \"Trust Project...\" in the \
                        Project menu asks again.")
                ]
                --
                @FeathersDialogFooter Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Trust and Build") },
                    }
                    @answer_button(true)
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Don't Build") },
                        @variant: ButtonVariant::Primary,
                    }
                    AutoFocus
                    @answer_button(false)
                ]
            }
        }
        TrustDialog
        on(|_: On<RequestClose>, mut commands: Commands| {
            commands.queue(|world: &mut World| answer(world, None));
        })
    }
}

fn answer_button(trusted: bool) -> impl Scene {
    bsn! {
        AnswerButton({trusted})
        on(move |_: On<Activate>, mut commands: Commands| {
            commands.queue(move |world: &mut World| answer(world, Some(trusted)));
        })
    }
}

/// Lets a text go on in the next line inside of a word, so that long names stay in their dialog.
pub fn break_anywhere() -> impl Scene {
    bsn! {
        TextLayout {
            linebreak: LineBreak::WordOrCharacter,
        }
        Node {
            min_width: px(0),
            flex_shrink: 1.0,
        }
    }
}

/// Keeps what the user said in the dialog, and builds the project if they trust it. Nothing is kept if
/// they closed it.
fn answer(world: &mut World, trusted: Option<bool>) {
    for dialog in dialogs(world) {
        world.despawn(dialog);
    }
    let Some(trusted) = trusted else {
        return;
    };
    let folder = world.resource::<Project>().folder.clone();
    let mut trust = world.resource_mut::<ProjectTrust>();
    trust.answer = Some(trusted);
    if let Some(Err(error)) = trust
        .answers
        .as_ref()
        .map(|answers| answers.keep(&folder, trusted))
    {
        warn!("{}", not_kept(&error));
    }
    if trusted {
        run_project(world, &folder);
    }
}

/// Reads the project again, now with its own configuration, and builds it.
fn run_project(world: &mut World, folder: &Path) {
    match Project::open_trusted(folder) {
        Ok(project) => world.insert_resource(project),
        Err(error) => warn!("{error}"),
    }
    let project = world.resource::<Project>().clone();
    if let Some(mut extensions) = world.get_resource_mut::<ProjectExtensions>() {
        extensions.trust_project(&project);
    }
    world.insert_resource(Worker::start(project));
}

#[derive(Component, Default, Clone)]
struct TrustStatus;

fn status() -> impl Scene {
    bsn! {
        @FeathersButton {
            @variant: ButtonVariant::Plain,
            @caption: bsn! { @caption("Project not trusted") },
        }
        Node {
            display: Display::None,
            height: size::ICON_BUTTON,
            padding: UiRect::horizontal(px(4)),
        }
        InheritableFont {
            font_size: size::SMALL_FONT,
        }
        TrustStatus
        @trust_button()
        @described_tooltip(PopoverSide::Top, |_, _| TooltipParts {
            label: Some("Project not trusted".to_owned()),
            description: Some(NOT_TRUSTED.to_owned()),
            ..Default::default()
        })
    }
}

/// Lets a button ask about the project.
pub fn trust_button() -> impl Scene {
    bsn! {
        on(|_: On<Activate>, mut commands: Commands| {
            commands.run_operation::<TrustProject>();
        })
    }
}

fn show_status(trust: Option<Res<ProjectTrust>>, mut buttons: Query<&mut Node, With<TrustStatus>>) {
    let display = match trust.is_some_and(|trust| !trust.is_trusted()) {
        true => Display::Flex,
        false => Display::None,
    };
    for mut node in &mut buttons {
        if node.display != display {
            node.display = display;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs, thread,
        time::{Duration, Instant},
    };

    use bevy::{
        editor::{remote::RemoteRefusals, Unattended},
        input_focus::InputFocus,
        inspector::overlay::InspectorPanels,
        operations::OperationsPlugin,
    };

    use super::*;
    use crate::{
        play::{PlayGame, PlayPlugin},
        scene::SceneFilePlugin,
        tests::{fake_game, TestFolder},
        types::{ProjectTypes, ProjectTypesPlugin},
    };

    struct TestUser {
        folder: TestFolder,
    }

    impl TestUser {
        /// A user with a project whose build script writes the file `ran`.
        fn new() -> Self {
            let folder = TestFolder::new();
            let script = format!(
                "fn main() {{ std::fs::write({:?}, \"\").unwrap(); }}",
                folder.0.join("ran")
            );
            fake_game(&folder, "fn main() {}");
            folder
                .write("game/build.rs", &script)
                .write("game/assets/readme.txt", "");
            Self { folder }
        }

        fn project(&self) -> PathBuf {
            self.folder.0.join("game")
        }

        fn answers(&self) -> Answers {
            Answers {
                folder: self.folder.0.join("settings"),
            }
        }

        fn open(&self, trusts: bool) -> (Project, ProjectTrust) {
            open_with(&self.project(), trusts, Some(self.answers())).unwrap()
        }

        fn has_run(&self) -> bool {
            self.folder.0.join("ran").exists()
        }

        fn app(&self) -> App {
            let (project, trust) = self.open(false);
            let mut app = App::new();
            app.add_plugins((
                MinimalPlugins,
                AssetPlugin::default(),
                bevy::scene::ScenePlugin,
                OperationsPlugin,
                SceneFilePlugin,
            ))
            .init_asset::<Image>()
            .init_asset::<bevy::image::Svg>()
            .init_asset::<Font>()
            .init_resource::<InputFocus>()
            .init_resource::<InspectorPanels>()
            .init_resource::<bevy::inspector::InspectorSelection>()
            .insert_resource(project)
            .insert_resource(trust)
            .add_plugins((ProjectTrustPlugin, ProjectTypesPlugin, PlayPlugin));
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

    fn is_asked(app: &mut App) -> bool {
        !dialogs(app.world_mut()).is_empty()
    }

    fn press(app: &mut App, trusted: bool) {
        let world = app.world_mut();
        let mut buttons = world.query::<(Entity, &AnswerButton)>();
        let (entity, _) = buttons
            .iter(world)
            .find(|(_, button)| button.0 == trusted)
            .unwrap();
        world.trigger(Activate { entity });
        update(app);
    }

    fn problem_of<O: Operation>(app: &mut App) -> String {
        let world = app.world_mut();
        assert!(world.run_operation::<O>().is_err());
        let reason = world.operation_unavailable_reason(O::ID, OperationArgs::new());
        reason.unwrap().unwrap()
    }

    #[test]
    fn nothing_of_a_project_runs_before_the_user_trusts_it() {
        let user = TestUser::new();
        let kept = "game/target/bevy-editor/types.json";
        user.folder.write(kept, "{\"$id\": \"x\"}");
        let mut app = user.app();
        assert!(is_asked(&mut app));
        let focused = app.world().resource::<InputFocus>().get().unwrap();
        assert!(!app.world().get::<AnswerButton>(focused).unwrap().0);
        for problem in [
            problem_of::<PlayGame>(&mut app),
            problem_of::<crate::types::BuildProject>(&mut app),
        ] {
            assert!(problem.contains(NOT_TRUSTED), "{problem}");
        }
        press(&mut app, false);
        thread::sleep(Duration::from_millis(300));
        update(&mut app);
        assert!(!is_asked(&mut app));
        assert!(!app.world().contains_resource::<Worker>());
        assert_eq!(app.world().resource::<ProjectTypes>().revision, 0);
        assert!(!user.has_run());

        let mut app = user.app();
        assert!(!is_asked(&mut app));
        app.world_mut().run_operation::<TrustProject>().unwrap();
        update(&mut app);
        let manifest = fs::read_to_string(user.project().join("Cargo.toml")).unwrap();
        let manifest = format!("{manifest}\n[[bin]]\nname = \"other\"\npath = \"src/main.rs\"\n");
        user.folder.write("game/Cargo.toml", &manifest);
        press(&mut app, true);
        let start = Instant::now();
        while !user.has_run() {
            let problems = &app.world().resource::<ProjectTypes>().problems;
            assert!(start.elapsed() < Duration::from_secs(60), "{problems:?}");
            thread::sleep(Duration::from_millis(20));
            app.update();
        }
        let program = app.world().resource::<Project>().program.clone();
        assert_eq!(program.as_deref(), Some("other"));
        assert!(problem_of::<TrustProject>(&mut app).contains("You trust this project"));

        assert!(user.app().world().contains_resource::<Worker>());
    }

    #[test]
    fn a_question_that_is_closed_is_asked_again_with_the_next_start() {
        let user = TestUser::new();
        let mut app = user.app();
        let source = dialogs(app.world_mut())[0];
        app.world_mut().trigger(RequestClose { source });
        update(&mut app);
        assert!(!is_asked(&mut app));
        assert_eq!(user.answers().get(&user.project()), None);
        assert!(is_asked(&mut user.app()));
    }

    #[test]
    fn the_configuration_of_a_project_is_only_used_with_trust() {
        let user = TestUser::new();
        let config = user.project().join(".cargo/config.toml");
        user.folder.write("game/.cargo/config.toml", "damaged");
        let (_, trust) = user.open(false);
        assert!(!trust.is_trusted());
        assert!(Project::open_trusted(&user.project()).is_err());
        fs::remove_file(&config).unwrap();
        assert!(user.open(true).1.is_trusted());
        assert!(user.open(false).1.is_trusted());
        user.folder.write("game/.cargo/config.toml", "damaged");
        let error = open_with(&user.project(), false, Some(user.answers()));
        assert!(error.unwrap_err().to_string().contains("config.toml"));
    }

    #[test]
    #[cfg(unix)]
    fn the_toolchain_of_a_project_does_not_run() {
        use std::os::unix::fs::PermissionsExt;
        let user = TestUser::new();
        let toolchain = user.project().join("toolchain");
        let ran = user.folder.0.join("ran");
        user.folder
            .write("game/toolchain/lib/readme.txt", "")
            .write(
                "game/toolchain/bin/cargo",
                &format!("#!/bin/sh\ntouch {}\n", ran.display()),
            )
            .write(
                "game/rust-toolchain.toml",
                &format!("[toolchain]\npath = {toolchain:?}\n"),
            );
        let cargo = toolchain.join("bin/cargo");
        fs::set_permissions(cargo, fs::Permissions::from_mode(0o755)).unwrap();
        user.open(false);
        assert!(!user.has_run());

        user.folder.write("game/Cargo.toml", "damaged");
        let error = Project::open(&user.project()).unwrap_err().to_string();
        assert!(error.contains("--trust-project"), "{error}");
    }

    #[test]
    fn an_answer_is_for_one_folder_and_not_in_it() {
        let user = TestUser::new();
        let answers = user.answers();
        answers.keep(&user.project(), true).unwrap();
        assert_eq!(answers.get(&user.project()), Some(true));
        assert_eq!(answers.get(&user.project().join("src")), None);
        assert_eq!(answers.get(&user.folder.0), None);
        answers.keep(&user.project(), false).unwrap();
        assert_eq!(answers.get(&user.project()), Some(false));
        #[cfg(unix)]
        {
            let link = user.folder.0.join("link");
            std::os::unix::fs::symlink(user.project(), &link).unwrap();
            let (_, trust) = open_with(&link, false, Some(answers.clone())).unwrap();
            assert_eq!(trust.answer, Some(false));
        }
        user.folder.write("settings/projects.json", "{ damaged");
        assert_eq!(answers.get(&user.project()), None);
        let own = Answers::of_user().unwrap().folder;
        assert!(own.starts_with(preferences_dir().unwrap()));
    }

    #[test]
    fn a_script_cannot_answer() {
        let user = TestUser::new();
        let mut app = user.app();
        let refusals = format!("{:?}", app.world().resource::<RemoteRefusals>());
        assert!(refusals.contains(TrustProject::ID), "{refusals}");
        for dialog in dialogs(app.world_mut()) {
            app.world_mut().despawn(dialog);
        }
        app.init_resource::<Unattended>();
        let world = app.world_mut();
        let reply = world.run_operation_for_reply(TrustProject::ID, OperationArgs::new());
        assert!(reply.unwrap().1.problem.is_some());
        app.world_mut().remove_resource::<Unattended>();
        update(&mut app);
        assert!(!is_asked(&mut app));
        assert!(!app.world().contains_resource::<Worker>());
        assert_eq!(user.answers().get(&user.project()), None);
    }
}
