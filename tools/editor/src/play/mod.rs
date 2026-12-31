//! Plays the project: builds its program, starts it with a scene and shows what it prints.

mod controls;
mod game;
mod launch;
mod link;
mod live;
pub mod output;
mod panel;
mod settings;

#[cfg(all(test, unix))]
mod tests;

use alloc::sync::Arc;
use bevy::{
    ecs::message::MessageCursor,
    editor::EditorPlugin,
    inspector::overlay::InspectorPanels,
    operations::{
        keys::{KeyBinding, KeyChord, OperationKeymapAppExt},
        operation::{AvailabilitySystem, ReasonSystem},
        prelude::*,
    },
    prelude::*,
    scene::{ASSET_OVERLAY_VAR, LAUNCH_SCENE_VAR, RECORD_SCENE_ORIGINS_VAR},
    settings::SaveSettingsDeferred,
};
use std::{fs, io, mem, path::PathBuf, time::Duration};

use crate::{
    project::Project,
    scene::{active_scene, SceneFile, SceneFileProblems},
    shell::show_panel,
    trust::{is_trusted, ProjectTrust, NOT_TRUSTED},
    types::{
        program_command, Built, GameProblem, Problem, ProgramAnswer, ProjectTypes, Worker,
        PROBLEMS_PANEL,
    },
};
use game::{Ended, Game};
use launch::Launch;
use link::{follow_link, GameLink, PauseGame, StepGame};
use output::Output;
use panel::OUTPUT_PANEL;
use settings::{PlaySettings, PlayStart};

/// The number of printed lines in the problem of a game that failed.
const PROBLEM_LINES: usize = 10;

/// Adds the operations, keys, menu entries and buttons that play the project, and the Output panel.
/// They take the place of the controls for the time of the editor itself.
pub struct PlayPlugin;

impl Plugin for PlayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Play>()
            .init_resource::<Patience>()
            .init_resource::<PlaySettings>()
            .init_resource::<GameProblem>()
            .add_message::<ProgramAnswer>()
            .register_operation::<PlayGame>()
            .register_operation::<StopGame>()
            .register_operation::<PauseGame>()
            .register_operation::<StepGame>()
            .register_operation::<SetPlayStart>()
            .register_operation::<SetStartScene>();
        let f5 = KeyChord::code(KeyCode::F5);
        for binding in [
            KeyBinding::of::<PlayGame>(f5),
            KeyBinding::of::<StopGame>(f5.with_shift()),
            KeyBinding::of::<PauseGame>(KeyChord::code(KeyCode::F6)),
            KeyBinding::of::<StepGame>(KeyChord::code(KeyCode::F7)),
        ] {
            app.add_key_binding(binding.in_context(EditorPlugin::KEY_CONTEXT));
        }
        app.add_systems(Startup, launch::remove_old_folders.run_if(is_trusted))
            .add_systems(Update, (start_program, follow_game, follow_link).chain())
            .add_systems(
                Update,
                save_choice.run_if(resource_exists_and_changed::<PlaySettings>),
            );
        controls::build(app);
        live::build(app);
        panel::build(app);
    }
}

/// How long a game that was asked to end can take before it is killed.
#[derive(Resource)]
pub struct Patience(pub Duration);

impl Default for Patience {
    fn default() -> Self {
        Self(Duration::from_secs(2))
    }
}

/// What the project's game is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayState {
    #[default]
    Stopped,
    /// The program is brought up to date first.
    Building,
    Playing,
    /// The game was asked to end.
    Stopping,
    /// The game ended with an error.
    Crashed,
}

/// The game that is played, and what it printed.
#[derive(Resource, Default)]
pub struct Play {
    pub state: PlayState,
    game: Option<Game>,
    link: Option<GameLink>,
    launch: Option<Launch>,
    pub output: Arc<Output>,
    has_shown_output: bool,
}

impl Play {
    /// Whether a game runs whose time stands still.
    pub fn is_paused(&self) -> bool {
        let link = self.link.as_ref();
        self.state == PlayState::Playing && link.and_then(GameLink::is_paused) == Some(true)
    }
}

/// Plays the project as chosen in [`PlaySettings`].
pub struct PlayGame;

impl Operation for PlayGame {
    const ID: &'static str = "game.play";
    const LABEL: &'static str = "Play";
    const DESCRIPTION: &'static str = "Starts the game in a window of its own";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            let is_uncovered = forget_problem(world);
            let mut play = world.resource_mut::<Play>();
            play.output.clear();
            let is_first = !mem::replace(&mut play.has_shown_output, true);
            if is_first || is_uncovered {
                show_panel(world, OUTPUT_PANEL);
            }
            match Launch::new(world) {
                Ok(launch) => {
                    let mut play = world.resource_mut::<Play>();
                    for note in &launch.notes {
                        play.output.note(note.clone());
                    }
                    play.launch = Some(launch);
                    play.state = PlayState::Building;
                    world.resource::<Worker>().request_program();
                    OperationOutcome::Finished
                }
                Err(problem) => {
                    fail(world, PlayState::Stopped, problem);
                    OperationOutcome::Canceled
                }
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, play: Res<Play>, worker: Option<Res<Worker>>| {
                worker.is_some() && matches!(play.state, PlayState::Stopped | PlayState::Crashed)
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>, play: Res<Play>, trust: Option<Res<ProjectTrust>>| {
                Some(match play.state {
                    _ if trust.is_some_and(|trust| !trust.is_trusted()) => NOT_TRUSTED.to_owned(),
                    PlayState::Building => "The game is being built".to_owned(),
                    PlayState::Playing => "The game is running".to_owned(),
                    PlayState::Stopping => "The game is ending".to_owned(),
                    PlayState::Stopped | PlayState::Crashed => "No project is open".to_owned(),
                })
            },
        ))
    }
}

/// Ends the game, or does not start it if it is still being built.
pub struct StopGame;

impl Operation for StopGame {
    const ID: &'static str = "game.stop";
    const LABEL: &'static str = "Stop";
    const DESCRIPTION: &'static str = "Ends the game";

    fn system() -> OperationSystem {
        OperationSystem::new(
            |_: InRef<OperationArgs>, mut play: ResMut<Play>, worker: Option<Res<Worker>>| {
                if let Some(game) = &play.game {
                    game.stop();
                    play.state = PlayState::Stopping;
                } else {
                    if let Some(worker) = worker {
                        worker.cancel_program();
                    }
                    play.launch = None;
                    play.state = PlayState::Stopped;
                    play.output.note("The game was not started");
                }
                OperationOutcome::Finished
            },
        )
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, play: Res<Play>| {
                matches!(play.state, PlayState::Building | PlayState::Playing)
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>, play: Res<Play>| {
                Some(match play.state {
                    PlayState::Stopping => "The game is ending".to_owned(),
                    _ => "No game is running".to_owned(),
                })
            },
        ))
    }
}

/// Chooses what the game starts with.
pub struct SetPlayStart;

impl SetPlayStart {
    /// The arguments that choose `start`.
    pub fn args(start: PlayStart) -> OperationArgs {
        OperationArgs::new().with("start", start)
    }
}

impl Operation for SetPlayStart {
    const ID: &'static str = "game.start.choose";
    const LABEL: &'static str = "Choose What to Play";
    const DESCRIPTION: &'static str = "Chooses what the game starts with";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<PlayStart>(
        "start",
        "The open scene, the start scene, or the game by itself",
    )];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>,
             project: Res<Project>,
             mut settings: ResMut<PlaySettings>| {
                let start = *args.required::<PlayStart>("start");
                settings.change(&project.folder, |project| project.start = start);
                OperationOutcome::Finished
            },
        )
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>,
             project: Res<Project>,
             settings: Res<PlaySettings>| {
                args.get::<PlayStart>("start") != Some(&PlayStart::StartScene)
                    || !settings.of(&project.folder).scene.is_empty()
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some("The project has no start scene yet".to_owned())
        }))
    }
}

/// Makes the scene in the active tab the start scene of the project and chooses it.
pub struct SetStartScene;

impl Operation for SetStartScene {
    const ID: &'static str = "game.start.set_scene";
    const LABEL: &'static str = "Use Open Scene as Start Scene";
    const DESCRIPTION: &'static str =
        "Plays the scene in this tab from now on, also from other tabs";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            let Some(scene) = active_file(world) else {
                return OperationOutcome::Canceled;
            };
            let folder = world.resource::<Project>().folder.clone();
            let mut settings = world.resource_mut::<PlaySettings>();
            settings.change(&folder, |project| {
                project.start = PlayStart::StartScene;
                project.scene = scene;
            });
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, world: &World| active_file(world).is_some(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some("The open scene has no file yet".to_owned())
        }))
    }
}

fn active_file(world: &World) -> Option<String> {
    let file = world.get::<SceneFile>(active_scene(world)?)?;
    Some(file.path.clone())
}

/// Forgets which entities of `scene` the game was started with, for when another text takes its place.
pub fn forget_played_scene(world: &mut World, scene: Entity) {
    if let Some(mut play) = world.get_resource_mut::<Play>()
        && let Some(launch) = &mut play.bypass_change_detection().launch
    {
        launch.played.forget(scene);
    }
}

/// Removes the problem of the last game, and closes the Problems panel if it showed nothing else.
/// Returns whether it was closed.
fn forget_problem(world: &mut World) -> bool {
    if world.resource_mut::<GameProblem>().0.take().is_none() {
        return false;
    }
    let types = world.get_resource::<ProjectTypes>();
    let scene = world.get_resource::<SceneFileProblems>();
    let has_others = types.is_some_and(|types| !types.problems.is_empty())
        || scene.is_some_and(|scene| !scene.files.is_empty() || !scene.entries.is_empty());
    if !has_others && let Some(mut panels) = world.get_resource_mut::<InspectorPanels>() {
        panels.set_open(PROBLEMS_PANEL, false);
    }
    !has_others
}

fn fail(world: &mut World, state: PlayState, problem: Problem) {
    error!("{}", problem.message);
    let mut play = world.resource_mut::<Play>();
    play.output.note(problem.message.clone());
    play.launch = None;
    play.state = state;
    world.resource_mut::<GameProblem>().0 = Some(problem);
    show_panel(world, PROBLEMS_PANEL);
}

/// Starts the program once it is built.
fn start_program(world: &mut World, mut answers: Local<MessageCursor<ProgramAnswer>>) {
    let messages = world.resource::<Messages<ProgramAnswer>>();
    let Some(answer) = answers.read(messages).last().cloned() else {
        return;
    };
    if world.resource::<Play>().state != PlayState::Building {
        return;
    }
    let built = match answer {
        ProgramAnswer::Ready(built) => built,
        ProgramAnswer::Failed => {
            let mut play = world.resource_mut::<Play>();
            play.output.note("The project does not build");
            play.launch = None;
            play.state = PlayState::Stopped;
            show_panel(world, PROBLEMS_PANEL);
            return;
        }
    };
    let project = world.resource::<Project>().clone();
    let patience = world.resource::<Patience>().0;
    let mut play = world.resource_mut::<Play>();
    match start(&project, &built, &play, patience) {
        Ok((game, link)) => {
            info!("the game runs as process {}", game.id);
            play.game = Some(game);
            play.link = link;
            if let Some(launch) = &mut play.launch {
                launch.program = Some(built);
            }
            play.state = PlayState::Playing;
        }
        Err(error) => {
            let problem = Problem::new("The game does not start", error.to_string());
            fail(world, PlayState::Stopped, problem);
        }
    }
}

fn start(
    project: &Project,
    built: &Built,
    play: &Play,
    patience: Duration,
) -> io::Result<(Game, Option<GameLink>)> {
    let launch = play.launch.as_ref().ok_or(io::ErrorKind::NotFound)?;
    let mut command = if cfg!(windows) {
        program_command(project, built, &copy_program(project, built)?)
    } else {
        program_command(project, built, &built.executable)
    };
    command.env("NO_COLOR", "1");
    if built.takes_scene {
        if let Some(scene) = &launch.scene {
            command.env(LAUNCH_SCENE_VAR, scene);
        }
        if launch.has_scenes {
            command.env(ASSET_OVERLAY_VAR, launch.folder.scenes());
        }
        play.output.note(match &launch.scene {
            Some(scene) => format!("Playing {scene}"),
            None => "Playing the game by itself".to_owned(),
        });
    } else {
        play.output.note(
            "The editor cannot give a scene to this project, so the game starts by itself, \
            without unsaved changes",
        );
    }
    let link = match built.takes_remote {
        true => {
            command.env(RECORD_SCENE_ORIGINS_VAR, "1");
            Some(GameLink::new(&mut command, &launch.folder.address_file())?)
        }
        false => None,
    };
    let game = Game::start(command, &play.output, patience)?;
    Ok((game, link))
}

/// Copies the program to a folder where the files that it writes beside itself stay. Windows lets no
/// build replace a program that runs.
fn copy_program(project: &Project, built: &Built) -> io::Result<PathBuf> {
    let folder = project.editor_files().join("run");
    fs::create_dir_all(&folder)?;
    let copy = folder.join(built.executable.file_name().unwrap_or_default());
    fs::copy(&built.program, &copy)?;
    Ok(copy)
}

fn follow_game(world: &mut World) {
    let play = world.resource::<Play>();
    let Some(ended) = play.game.as_ref().and_then(Game::ended) else {
        return;
    };
    let mut play = world.resource_mut::<Play>();
    play.game = None;
    play.link = None;
    play.launch = None;
    let Ended {
        status,
        is_stopped,
        is_killed,
    } = ended;
    let status_text = status.map_or("unknown".to_owned(), |status| status.to_string());
    if is_stopped || status.is_some_and(|status| status.success()) {
        play.state = PlayState::Stopped;
        play.output.note(match (is_stopped, is_killed) {
            (_, true) => "The game did not end when it was asked to, so it was killed",
            (true, _) => "The game was stopped",
            (false, _) => "The game has ended",
        });
        return;
    }
    let lines = play.output.tail(PROBLEM_LINES);
    let details = match lines.is_empty() {
        true => "It printed nothing.".to_owned(),
        false => format!("The last lines it printed:\n{lines}"),
    };
    let message = format!("The game ended with an error ({status_text})");
    fail(world, PlayState::Crashed, Problem::new(message, details));
}

fn save_choice(mut commands: Commands) {
    commands.queue(SaveSettingsDeferred::default());
}
