//! The Bevy editor. It opens the folder of a project, edits its scene files, builds it in the
//! background, lists its component types and plays it with the open scene.
//!
//! ```text
//! bevy-editor [--trust-project] [--extension <file.bext>]... [folder]
//! bevy-editor [--trust-project] --no-extensions [folder]
//! ```
//!
//! Without a folder it asks for one.
//!
//! # Trust
//!
//! Building a project runs its code, such as its build scripts, with all rights of the user. The editor
//! asks once for each project whether the user trusts it, and keeps the answer in the settings of the user.
//! Without trust the scenes can be edited, but nothing of the project runs. `--trust-project` with the
//! folder says that the user trusts it, for scripts that start the editor.
//!
//! # Extensions
//!
//! An extension is a library that is compiled apart from the editor, see
//! [`bevy::editor::extension`]. `bevy extension pack` packs one for this editor into a `.bext` file.
//!
//! "Extensions" in the Project menu installs such files for the user and lets the project use them. The
//! project lists them in the file `bevy_editor.toml` in its folder, by name and version:
//!
//! ```toml
//! [extensions]
//! hello-tools = "0.1.0"
//! ```
//!
//! The editor loads the ones that are installed and that the user trusts when it starts. An extension that
//! was starting when an editor ended stays off until the user tries it again. `--no-extensions` loads none.
//! `--extension` loads a file that is not installed, for the authors of an extension. Naming it there
//! counts as trust for this run.
//!
//! That needs an editor that shares one Bevy library with its extensions, which is what the
//! `extensions` feature builds. Both must name the crates of Bevy alike, and Cargo names them
//! differently for a program in Bevy's own workspace. The package in `shared` therefore builds this
//! editor from a workspace of its own:
//!
//! ```text
//! cargo build --release --manifest-path tools/editor/shared/Cargo.toml
//! ```
//!
//! It fits extensions that depend on Bevy in the same folder. For a Bevy from a git repository, a
//! package like it has to name the same repository and the same branch, tag or commit as the extensions.
//! Its build script needs the file of `bevy extension pack` that tells the state of a crate.
//! `cargo install --git` does not fit either.
//!
//! `bevy-editor --build-info` describes the source, the settings and the crates of the program as JSON.
//! `bevy-editor --check-extension <file.bext>` opens the library of an extension without a window, to see
//! whether it fits. `bevy extension pack` uses both.
//!
//! To run on another computer, the program needs `libbevy_dylib` from the target folder and `libstd`
//! from `rustc --print target-libdir` in its own folder.

extern crate alloc;

mod arguments;
mod build_info;
mod extensions;
mod open;
mod play;
mod project;
mod remote;
mod scene;
mod settings;
mod shell;
mod trust;
mod types;

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "../shared/build.rs"]
#[expect(
    dead_code,
    clippy::print_stdout,
    clippy::std_instead_of_alloc,
    reason = "It is a build script, and only parts of it are tested."
)]
mod shared_build;

use bevy::{
    asset::UnapprovedPathMode,
    diagnostic::FrameTimeDiagnosticsPlugin,
    editor::{
        extension::{Build, EditorExtensionAppExt},
        EditorPlugin, EditorViewportPlugin, MaterialsPlugin, ProjectFilesPlugin,
    },
    feathers::{dark_theme::create_dark_theme, theme::UiTheme},
    inspector::overlay::InspectorOverlayPlugin,
    operations::settings::KeyBindingSettingsPlugin,
    prelude::*,
    scene::UnresolvedEntries,
    settings::SettingsPlugin,
};
use std::{
    env,
    path::PathBuf,
    process::{Command, ExitCode},
};

use arguments::{Arguments, ExtensionArguments};
use build_info::own_build;
pub use build_info::Sources;
use extensions::{cache_folder, check_extension, ExtensionsPlugin, StartPlan};
use open::{take_next_project, OpenProjectPlugin};
use play::PlayPlugin;
use project::Project;
use remote::ScriptsPlugin;
use scene::SceneFilePlugin;
use settings::RecentProjects;
use shell::ProjectShellPlugin;
use trust::{open_project, ProjectTrust, ProjectTrustPlugin};
use types::ProjectTypesPlugin;

const SETTINGS: &str = "org.bevy.editor";

/// Runs the editor with the arguments of the program. `sources` describes an editor that loads extensions.
#[expect(clippy::print_stdout, reason = "This is the program's answer.")]
#[expect(clippy::print_stderr, reason = "There is no log before the app runs.")]
pub fn run(sources: Option<Sources>) -> ExitCode {
    let (folder, extensions, trusts) = match Arguments::parse(env::args_os().skip(1)) {
        Some(Arguments::Edit {
            folder,
            extensions,
            trusts,
        }) => (folder, extensions, trusts),
        Some(Arguments::BuildInfo) => {
            println!(
                "{}",
                build_info::build_info(own_build(sources.as_ref()), sources)
            );
            return ExitCode::SUCCESS;
        }
        Some(Arguments::CheckExtension(file)) => {
            return match check_extension(&file, own_build(sources.as_ref())) {
                Ok(name) => {
                    println!("{name} fits this editor");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            };
        }
        Some(Arguments::Help) => {
            println!("{}", Arguments::USAGE);
            return ExitCode::SUCCESS;
        }
        None => {
            eprintln!("{}", Arguments::USAGE);
            return ExitCode::FAILURE;
        }
    };
    let exit = match folder {
        Some(folder) => match open_project(&folder, trusts) {
            Ok((project, trust)) => {
                let build = own_build(sources.as_ref());
                editor(project, trust, extensions.clone(), build).run()
            }
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
        },
        None => start().run(),
    };
    match (take_next_project(), exit) {
        (Some(next), _) => {
            let none = extensions.none && !next.with_extensions;
            restart(next.folder, ExtensionArguments { none, ..extensions })
        }
        (None, AppExit::Success) => ExitCode::SUCCESS,
        (None, AppExit::Error(code)) => ExitCode::from(code.get()),
    }
}

/// Runs the editor again in place of this process, so that another asset folder can be used.
#[expect(clippy::print_stderr, reason = "The app and its log have ended.")]
fn restart(folder: PathBuf, extensions: ExtensionArguments) -> ExitCode {
    let arguments = Arguments::Edit {
        folder: Some(folder),
        extensions,
        trusts: false,
    };
    let error = match env::current_exe() {
        Ok(program) => {
            let mut command = Command::new(program);
            command.args(arguments.to_args());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.exec()
            }
            #[cfg(not(unix))]
            match command.status() {
                Ok(status) if status.success() => return ExitCode::SUCCESS,
                Ok(_) => return ExitCode::FAILURE,
                Err(error) => error,
            }
        }
        Err(error) => error,
    };
    eprintln!("Cannot start the editor again: {error}");
    ExitCode::FAILURE
}

fn window(title: String) -> WindowPlugin {
    WindowPlugin {
        primary_window: Some(Window { title, ..default() }),
        ..default()
    }
}

/// The assets of `project` and nothing outside of them.
fn project_assets(project: &Project) -> AssetPlugin {
    AssetPlugin {
        file_path: project.assets().to_string_lossy().into_owned(),
        unapproved_path_mode: UnapprovedPathMode::Forbid,
        ..default()
    }
}

#[expect(
    unsafe_code,
    reason = "The compiler cannot check the libraries of extensions."
)]
fn editor(
    project: Project,
    trust: ProjectTrust,
    extensions: ExtensionArguments,
    build: Option<Build>,
) -> App {
    let plan = StartPlan::new(&project, trust.is_trusted(), extensions, build.clone());
    let files = ProjectFilesPlugin::new(project.assets())
        .with_project_folder(
            &project.folder,
            [project.target.clone(), project.folder.join("node_modules")],
        )
        .with_picture_folder(project.editor_files().join("pictures"));
    let scripts = ScriptsPlugin::new(&project);
    let mut app = App::new();
    app.insert_resource(UnresolvedEntries::LeaveOut);
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                close_when_requested: false,
                ..window(format!("{} - Bevy Editor", project.name))
            })
            .set(project_assets(&project))
            .set(InspectorOverlayPlugin {
                presentation: EditorPlugin::PRESENTATION,
                show_at_startup: true,
                pause_key: None,
                step_key: None,
                ..default()
            }),
    )
    .insert_resource(project)
    .insert_resource(trust)
    .add_plugins((
        FrameTimeDiagnosticsPlugin::default(),
        KeyBindingSettingsPlugin,
        OpenProjectPlugin,
        ProjectShellPlugin,
        ProjectTrustPlugin,
        ProjectTypesPlugin,
        SceneFilePlugin,
        MaterialsPlugin,
        PlayPlugin,
        ExtensionsPlugin,
        files,
        scripts,
    ));
    app.insert_resource(plan.extensions);
    if let Some(start) = plan.start {
        app.insert_resource(start);
    }
    // SAFETY: The user named the file in the arguments of the program, or installed it and said that they
    // trust the content with its checksum. The code in it is trusted like a program they start.
    unsafe {
        app.load_editor_extensions(plan.files, cache_folder().as_deref(), build);
    }
    app.add_plugins(SettingsPlugin::new(SETTINGS));
    app
}

fn start() -> App {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(window("Bevy Editor".to_owned()))
            .disable::<EditorPlugin>()
            .disable::<EditorViewportPlugin>(),
    )
    .insert_resource(UiTheme(create_dark_theme()))
    .add_plugins((SettingsPlugin::new(SETTINGS), OpenProjectPlugin))
    .add_systems(Startup, show_start_screen);
    app
}

fn show_start_screen(recent: Res<RecentProjects>, mut commands: Commands) {
    commands.spawn(Camera2d);
    commands.queue_spawn_scene(open::start_screen(recent.others(None)));
}
