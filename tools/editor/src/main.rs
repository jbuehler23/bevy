//! The Bevy editor. It opens the folder of a project, edits its scene files, builds it in the
//! background, lists its component types and plays it with the open scene.
//!
//! ```text
//! bevy-editor [folder]
//! ```
//!
//! Without a folder it asks for one.

extern crate alloc;

mod open;
mod play;
mod project;
mod remote;
mod scene;
mod settings;
mod shell;
mod types;

#[cfg(test)]
mod tests;

use bevy::{
    asset::UnapprovedPathMode,
    diagnostic::FrameTimeDiagnosticsPlugin,
    editor::{EditorPlugin, EditorViewportPlugin, ProjectFilesPlugin},
    feathers::{dark_theme::create_dark_theme, theme::UiTheme},
    inspector::overlay::InspectorOverlayPlugin,
    operations::settings::KeyBindingSettingsPlugin,
    prelude::*,
    scene::UnresolvedEntries,
    settings::SettingsPlugin,
};
use std::{
    env,
    path::Path,
    process::{Command, ExitCode},
};

use open::{take_next_project, OpenProjectPlugin};
use play::PlayPlugin;
use project::Project;
use remote::ScriptsPlugin;
use scene::SceneFilePlugin;
use settings::RecentProjects;
use shell::ProjectShellPlugin;
use types::ProjectTypesPlugin;

const USAGE: &str = "usage: bevy-editor [folder]";
const SETTINGS: &str = "org.bevy.editor";

#[expect(clippy::print_stdout, reason = "The usage is the program's answer.")]
#[expect(clippy::print_stderr, reason = "There is no log before the app runs.")]
fn main() -> ExitCode {
    let mut arguments = env::args_os().skip(1);
    let folder = arguments.next();
    if arguments.next().is_some() {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    }
    let exit = match folder {
        Some(flag) if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(folder) => match Project::open(Path::new(&folder)) {
            Ok(project) => editor(project).run(),
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
        },
        None => start().run(),
    };
    match (take_next_project(), exit) {
        (Some(folder), _) => restart(&folder),
        (None, AppExit::Success) => ExitCode::SUCCESS,
        (None, AppExit::Error(code)) => ExitCode::from(code.get()),
    }
}

/// Runs the editor again in place of this process, so that another asset folder can be used.
#[expect(clippy::print_stderr, reason = "The app and its log have ended.")]
fn restart(folder: &Path) -> ExitCode {
    let error = match env::current_exe() {
        Ok(program) => {
            let mut command = Command::new(program);
            command.arg(folder);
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

fn editor(project: Project) -> App {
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
    .add_plugins((
        FrameTimeDiagnosticsPlugin::default(),
        KeyBindingSettingsPlugin,
        SettingsPlugin::new(SETTINGS),
        OpenProjectPlugin,
        ProjectShellPlugin,
        ProjectTypesPlugin,
        SceneFilePlugin,
        PlayPlugin,
        files,
        scripts,
    ));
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
