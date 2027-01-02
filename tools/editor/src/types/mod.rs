//! Learns the project's component types by building the project in the background and asking its
//! program to describe them.

mod answer;
mod build;
mod panel;
mod problems;
mod process;
mod watch;
mod worker;

#[cfg(test)]
mod tests;

use bevy::{
    editor::{
        scene_document::SceneTypes, EditorMenuAppExt, EditorMenuEntry, EditorMenus,
        EditorShellAppExt, EditorStatusItem,
    },
    feathers::display::caption,
    operations::prelude::*,
    platform::sync::Arc,
    prelude::*,
    remote::schemas::index::SchemaRegistry,
};

use crate::{
    project::Project,
    trust::{is_trusted, ProjectTrust, NOT_TRUSTED},
};
pub use answer::program_command;
pub use build::{Built, Place, Problem};
pub use problems::{GameProblem, ShaderProblems, PROBLEMS_PANEL};
pub use process::{hide_console, Group};
use worker::Report;
pub use worker::Worker;

/// Builds the open [`Project`] if the user trusts it, and keeps [`ProjectTypes`] up to date. It adds the Types and
/// Problems panels, a status item and an entry to the Project menu.
pub struct ProjectTypesPlugin;

impl Plugin for ProjectTypesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ProjectTypes>()
            .add_message::<ProgramAnswer>()
            .register_operation::<BuildProject>()
            .add_editor_menu_entry(
                EditorMenus::PROJECT,
                EditorMenuEntry::operation::<BuildProject>(),
            )
            .add_editor_status_item("project.build", EditorStatusItem::right(-10, build_status))
            .add_systems(Startup, start_worker.run_if(is_trusted))
            .add_systems(PreUpdate, read_reports.run_if(resource_exists::<Worker>))
            .add_systems(Update, (show_build_status, describe_scene_types));
        panel::build(app);
        problems::build(app);
    }
}

/// The component types of the open project, as its program described them.
#[derive(Resource, Default)]
pub struct ProjectTypes {
    /// The last good answer, or `None` until there is one.
    pub types: Option<Arc<SchemaRegistry>>,
    /// What went wrong with the last build. Empty after a good one.
    pub problems: Vec<Problem>,
    /// What the background build is doing.
    pub activity: Activity,
    /// Grows with every answer.
    pub revision: u32,
}

impl ProjectTypes {
    fn set_types(&mut self, types: SchemaRegistry) {
        self.types = Some(Arc::new(types));
        self.revision += 1;
    }
}

/// The answer to [`Worker::request_program`].
#[derive(Message, Clone, Debug)]
pub enum ProgramAnswer {
    /// The program built from the current source files.
    Ready(Built),
    /// The program cannot be built. [`ProjectTypes::problems`] say why.
    Failed,
}

/// What the background build is doing.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Activity {
    /// The first build has not started.
    #[default]
    Waiting,
    /// Cargo runs. Holds the finished and total units once cargo reports them.
    Building(Option<(u32, u32)>),
    /// The built program describes its types.
    Asking,
    /// The types are those of the current source files.
    Ready,
    /// The build failed or the program gave no answer.
    Failed,
}

fn start_worker(project: Res<Project>, mut commands: Commands) {
    commands.insert_resource(Worker::start(project.clone()));
}

fn read_reports(
    worker: Res<Worker>,
    mut project_types: ResMut<ProjectTypes>,
    mut answers: MessageWriter<ProgramAnswer>,
) {
    for report in worker.reports() {
        match report {
            Report::Kept(types) => project_types.set_types(types),
            Report::Building => project_types.activity = Activity::Building(None),
            Report::Progress(finished, total) => {
                project_types.activity = Activity::Building(Some((finished, total)));
            }
            Report::Asking => project_types.activity = Activity::Asking,
            Report::Types {
                types,
                build,
                answer,
            } => {
                info!(
                    "the project was built in {:.1} s and described its types in {:.1} s",
                    build.as_secs_f32(),
                    answer.as_secs_f32()
                );
                project_types.set_types(types);
                project_types.problems.clear();
                project_types.activity = Activity::Ready;
            }
            Report::Failed(problems) => {
                project_types.problems = problems;
                project_types.activity = Activity::Failed;
            }
            Report::Program(program) => {
                answers.write(ProgramAnswer::Ready(program));
            }
            Report::NoProgram => {
                answers.write(ProgramAnswer::Failed);
            }
        }
    }
}

/// Lets the open scene use the types of the project.
pub fn describe_scene_types(
    types: Res<ProjectTypes>,
    mut shown: Local<u32>,
    mut commands: Commands,
) {
    if *shown != types.revision
        && let Some(described) = &types.types
    {
        *shown = types.revision;
        commands.insert_resource(SceneTypes::new(described.clone()));
    }
}

/// Builds the project again and reads its types.
pub struct BuildProject;

impl Operation for BuildProject {
    const ID: &'static str = "project.types.build";
    const LABEL: &'static str = "Build Again";
    const DESCRIPTION: &'static str = "Builds the project again and reads its component types";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, worker: Res<Worker>| {
            worker.build_again();
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, types: Res<ProjectTypes>, worker: Option<Res<Worker>>| {
                worker.is_some() && matches!(types.activity, Activity::Ready | Activity::Failed)
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>, trust: Option<Res<ProjectTrust>>| {
                Some(match is_trusted(trust) {
                    true => "The project is being built".to_owned(),
                    false => NOT_TRUSTED.to_owned(),
                })
            },
        ))
    }
}

/// Reads the reports of a [`Worker`] without the panels.
#[cfg(all(test, unix))]
pub fn read_reports_plugin(app: &mut App) {
    app.init_resource::<ProjectTypes>()
        .add_message::<ProgramAnswer>()
        .add_systems(PreUpdate, read_reports);
}

#[derive(Component, Default, Clone)]
struct BuildStatus;

fn build_status() -> impl Scene {
    bsn! {
        @caption("")
        BuildStatus
    }
}

fn show_build_status(types: Res<ProjectTypes>, mut texts: Query<&mut Text, With<BuildStatus>>) {
    let status = match types.activity {
        Activity::Waiting => String::new(),
        Activity::Building(None) => "Building".to_owned(),
        Activity::Building(Some((finished, total))) => format!("Building {finished}/{total}"),
        Activity::Asking => "Reading types".to_owned(),
        Activity::Ready => "Types up to date".to_owned(),
        Activity::Failed if types.types.is_some() => "Build failed, older types in use".to_owned(),
        Activity::Failed => "Build failed".to_owned(),
    };
    for mut text in &mut texts {
        if text.0 != status {
            text.0.clone_from(&status);
        }
    }
}
