//! Lets scripts use the editor. They find it through the file `target/bevy-editor/remote.json` of the
//! project.

use bevy::{
    editor::remote::{EditorProblem, EditorRemoteAppExt, EditorRemotePlugin},
    operations::{operation::Operation, remote::read_params},
    prelude::*,
    remote::BrpResult,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;

use crate::{
    extensions::describe_extensions,
    open::OpenProject,
    play::{
        output::{Level, Line},
        Play, PlayState,
    },
    project::Project,
    scene::SceneFileProblems,
    trust::{is_trusted, ProjectTrust},
    types::{Activity, GameProblem, Problem, ProjectTypes, ShaderProblems},
};

const ADDRESS_FILE: &str = "remote.json";

/// The number of lines in one answer of `editor.output`.
const MOST_LINES: usize = 1000;

/// Adds [`EditorRemotePlugin`] with the methods `editor.project`, `editor.output` and
/// `editor.extensions` and the problems of the project.
pub struct ScriptsPlugin {
    address_file: PathBuf,
}

impl ScriptsPlugin {
    pub fn new(project: &Project) -> Self {
        Self {
            address_file: project.editor_files().join(ADDRESS_FILE),
        }
    }
}

impl Plugin for ScriptsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(EditorRemotePlugin::new(self.address_file.clone()))
            .add_editor_method("editor.project", describe_project)
            .add_editor_method("editor.output", output)
            .add_editor_method("editor.extensions", describe_extensions)
            .add_editor_problems(project_problems)
            .refuse_remote_operation(
                OpenProject::ID,
                "It ends this editor. Start `bevy-editor` with the folder of the other project",
            );
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct OutputParams {
    since: usize,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct NoParams {}

fn describe_project(
    In(params): In<Option<Value>>,
    project: Res<Project>,
    play: Res<Play>,
    types: Res<ProjectTypes>,
    trust: Option<Res<ProjectTrust>>,
) -> BrpResult {
    let NoParams {} = read_params(params)?;
    let game = match play.state {
        PlayState::Stopped => "stopped",
        PlayState::Building => "building",
        PlayState::Playing if play.is_paused() => "paused",
        PlayState::Playing => "playing",
        PlayState::Stopping => "stopping",
        PlayState::Crashed => "crashed",
    };
    let is_trusted = is_trusted(trust);
    let build = match types.activity {
        _ if !is_trusted => "off",
        Activity::Waiting => "waiting",
        Activity::Building(_) => "building",
        Activity::Asking => "asking",
        Activity::Ready => "ready",
        Activity::Failed => "failed",
    };
    let lines = play.output.lines();
    let next_output = lines.dropped + lines.kept.len();
    Ok(json!({
        "name": project.name,
        "folder": project.folder,
        "assets": project.assets(),
        "game": game,
        "build": build,
        "trusted": is_trusted,
        "next_output": next_output,
    }))
}

/// The lines of the game from the number `since` on.
fn output(In(params): In<Option<Value>>, play: Res<Play>) -> BrpResult {
    let OutputParams { since } = read_params(params)?;
    let lines = play.output.lines();
    let first = since.max(lines.dropped);
    let found = lines.kept.iter().enumerate().skip(first - lines.dropped);
    let found = found.take(MOST_LINES).map(|(index, Line { text, level })| {
        let level = match level {
            Level::Plain => "plain",
            Level::Warning => "warning",
            Level::Error => "error",
            Level::Note => "editor",
        };
        json!({ "number": lines.dropped + index, "text": &**text, "level": level })
    });
    let found = found.collect::<Vec<_>>();
    Ok(json!({
        "next": first + found.len(),
        "last": lines.dropped + lines.kept.len(),
        "removed": first - since,
        "lines": found,
    }))
}

fn project_problems(world: &mut World) -> Vec<EditorProblem> {
    let describe = |kind: &str, file: Option<&String>, problem: &Problem| {
        let place = problem.place.as_ref();
        EditorProblem {
            kind: kind.into(),
            message: problem.message.clone(),
            details: problem.details.clone(),
            file: place.map(|place| place.file.clone()).or(file.cloned()),
            line: place.map(|place| place.line),
            column: place.map(|place| place.column),
            entity: None,
        }
    };
    let files = world.resource::<SceneFileProblems>().files.iter();
    let game = world.resource::<GameProblem>().0.iter();
    let build = world.resource::<ProjectTypes>().problems.iter();
    let shaders = world.resource::<ShaderProblems>().0.iter();
    files
        .map(|(file, problem)| describe("file", Some(file), problem))
        .chain(game.map(|problem| describe("game", None, problem)))
        .chain(build.map(|problem| describe("build", None, problem)))
        .chain(shaders.map(|problem| describe("shader", None, problem)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{play::output, types::Place};

    fn read(app: &mut App, since: usize) -> Value {
        let params = Some(json!({ "since": since }));
        let world = app.world_mut();
        world
            .run_system_cached_with(output, params)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn the_output_of_a_second_game_goes_on_counting() {
        let mut app = App::new();
        app.init_resource::<Play>();
        let print = |app: &App, text: &str| {
            let output = &app.world().resource::<Play>().output;
            output.push(text, Level::Plain);
        };
        print(&app, "one");
        print(&app, "two");
        let first = read(&mut app, 0);
        assert_eq!(first["next"], 2);
        assert_eq!(first["lines"][1]["text"], "two");
        assert_eq!(read(&mut app, 2)["lines"], json!([]));

        app.world().resource::<Play>().output.clear();
        print(&app, "three");
        let second = read(&mut app, 2);
        assert_eq!(
            second["lines"][0],
            json!({ "number": 2, "text": "three", "level": "plain" })
        );
        assert_eq!(second["next"], 3);
        assert_eq!(read(&mut app, 0)["removed"], 2);
        assert_eq!(read(&mut app, 0)["lines"].as_array().unwrap().len(), 1);
        assert_eq!(read(&mut app, 9)["lines"], json!([]));

        for _ in 0..output::MOST_LINES {
            print(&app, "line");
        }
        let answer = read(&mut app, 3);
        assert_eq!(answer["next"], 3 + MOST_LINES);
        assert_eq!(answer["last"], 3 + output::MOST_LINES);
    }

    #[test]
    fn the_problems_of_the_project_are_listed_with_their_place() {
        let mut app = App::new();
        let mut broken = Problem::new("no comma", "Line 2");
        broken.place = Some(Place {
            file: "assets/a.bsn".into(),
            line: 2,
            column: 5,
        });
        app.init_resource::<ProjectTypes>()
            .init_resource::<ShaderProblems>()
            .insert_resource(GameProblem(Some(Problem::new("It crashed", "no door"))))
            .insert_resource(SceneFileProblems {
                files: vec![
                    ("a.bsn".into(), broken),
                    ("b.bsn".into(), Problem::new("gone", "")),
                ],
                ..default()
            });
        let problems = project_problems(app.world_mut());
        let kinds = problems.iter().map(|problem| problem.kind.as_str());
        assert_eq!(kinds.collect::<Vec<_>>(), ["file", "file", "game"]);
        assert_eq!(problems[0].line, Some(2));
        assert_eq!(problems[1].file.as_deref(), Some("b.bsn"));
        assert_eq!(problems[2].details, "no door");
    }
}
