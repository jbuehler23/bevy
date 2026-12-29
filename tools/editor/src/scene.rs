//! Opens and saves the scene files of the project.

use bevy::{
    editor::{
        scene_document::{
            mark_scene_saved, open_scene, scene_root, scene_text, PreviewScene, SceneDocument,
            SceneProblems,
        },
        EditorMenuEntry, EditorMenus, EditorPlugin, EditorScenePlugin, SceneTitle,
    },
    feathers::{
        controls::{
            FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
            FeathersDialogHeader, FeathersScrollbar,
        },
        display::{caption, label},
    },
    inspector::{
        overlay::{InspectorOverlay, InspectorPanels},
        InspectorSelection,
    },
    operations::{
        keys::{KeyBinding, KeyChord, OperationKeymapAppExt},
        operation::{AvailabilitySystem, ReasonSystem},
        prelude::*,
    },
    prelude::*,
    ui_widgets::{Activate, ControlOrientation, RequestClose, ScrollArea},
};
use std::{
    fs, io,
    io::Write,
    path::{Component as PathPart, Path, PathBuf},
};

use crate::{
    project::Project,
    shell::spawn_dialog,
    types::{Place, Problem, PROBLEMS_PANEL},
};

const NO_SCENE: &str = "No scene is open";

/// Adds the operations, keys, menu entries and the dialog for scene files, and shows the open scene in
/// the panels.
pub struct SceneFilePlugin;

impl Plugin for SceneFilePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(EditorScenePlugin)
            .init_resource::<SceneFileProblems>()
            .register_operation::<OpenScene>()
            .register_operation::<SaveScene>()
            .add_key_binding(
                KeyBinding::of::<OpenScene>(KeyChord::character('o').with_ctrl())
                    .in_context(EditorPlugin::KEY_CONTEXT),
            )
            .add_key_binding(
                KeyBinding::of::<SaveScene>(KeyChord::character('s').with_ctrl())
                    .in_context(EditorPlugin::KEY_CONTEXT),
            )
            .add_systems(Update, list_entry_problems);
        let mut menus = app.world_mut().get_resource_or_init::<EditorMenus>();
        menus
            .menu_mut(EditorMenus::FILE)
            .insert(0, EditorMenuEntry::operation::<OpenScene>())
            .insert(1, EditorMenuEntry::operation::<SaveScene>())
            .insert(2, EditorMenuEntry::Separator);
    }
}

/// The file of the open scene, on the entity with the [`SceneDocument`].
#[derive(Component, Clone, Debug, PartialEq)]
pub struct SceneFile {
    /// The path in the asset folder.
    pub path: String,
    /// The text of the file when it was read or written last.
    text: String,
}

/// What is wrong with scene files, for the Problems panel.
#[derive(Resource, Default)]
pub struct SceneFileProblems {
    /// Why the last file could not be opened or saved.
    pub file: Option<Problem>,
    /// The entries of the open scene that are not in the preview.
    pub entries: Vec<Problem>,
}

/// Opens the scene file in the `path` argument in place of the one that is open, or asks for a file
/// without one. If the file cannot be opened, the scene that is open stays.
pub struct OpenScene;

impl OpenScene {
    /// The arguments that open the scene at `path` in the asset folder.
    pub fn args(path: impl Into<String>) -> OperationArgs {
        OperationArgs::new().with("path", path.into())
    }
}

impl Operation for OpenScene {
    const ID: &'static str = "scene.open";
    const LABEL: &'static str = "Open Scene...";
    const DESCRIPTION: &'static str = "Opens a scene file of the project";
    const PARAMETERS: &'static [OperationParam] =
        &[
            OperationParam::new::<String>("path", "The path of the file in the asset folder")
                .optional(),
        ];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>,
             project: Res<Project>,
             dialogs: Query<Entity, With<OpenSceneDialog>>,
             overlays: Query<Entity, With<InspectorOverlay>>,
             mut commands: Commands| {
                if let Some(path) = args.get::<String>("path") {
                    for dialog in &dialogs {
                        commands.entity(dialog).despawn();
                    }
                    let path = path.trim().to_owned();
                    commands.queue(move |world: &mut World| {
                        let result = open_file(world, &path);
                        show_result(world, result);
                    });
                } else if dialogs.is_empty()
                    && let Ok(overlay) = overlays.single()
                {
                    let files = scene_files(&project.assets());
                    spawn_dialog(&mut commands, overlay, open_dialog(files));
                }
                OperationOutcome::Finished
            },
        )
    }
}

/// Writes the open scene to its file.
pub struct SaveScene;

impl Operation for SaveScene {
    const ID: &'static str = "scene.save";
    const LABEL: &'static str = "Save Scene";
    const DESCRIPTION: &'static str = "Writes the open scene to its file";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, mut commands: Commands| {
            commands.queue(|world: &mut World| {
                let result = save_file(world);
                show_result(world, result);
            });
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, scenes: Query<(), With<SceneFile>>| !scenes.is_empty(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some(NO_SCENE.into())
        }))
    }
}

/// Shows why a file could not be opened or saved, or clears the last reason.
fn show_result(world: &mut World, result: Result<(), Problem>) {
    let problem = result.err();
    if let Some(problem) = &problem {
        match &problem.place {
            Some(Place { file, line, column }) => error!(
                "{} ({file}:{line}:{column}): {}",
                problem.message, problem.details
            ),
            None => error!("{}: {}", problem.message, problem.details),
        }
        if let Some(mut panels) = world.get_resource_mut::<InspectorPanels>() {
            panels.set_open(PROBLEMS_PANEL, true);
        }
    }
    world.resource_mut::<SceneFileProblems>().file = problem;
}

fn open_file(world: &mut World, path: &str) -> Result<(), Problem> {
    let (path, file) = asset_file(world, path)?;
    let text = fs::read_to_string(&file)
        .map_err(|error| Problem::new(format!("{path} cannot be read"), error.to_string()))?;
    let root = open_scene(world, &text).map_err(|error| Problem {
        message: format!("{path} is not a scene"),
        place: Some(Place {
            file: path.clone(),
            line: error.location.line,
            column: error.location.column,
        }),
        details: error.message,
    })?;
    let old = world
        .query_filtered::<Entity, With<SceneDocument>>()
        .iter(world)
        .filter(|scene| *scene != root)
        .collect::<Vec<_>>();
    for old in old {
        world.despawn(old);
    }
    world.resource_mut::<InspectorSelection>().0 = None;
    let title = SceneTitle(path.clone());
    world
        .entity_mut(root)
        .insert((PreviewScene, title, SceneFile { path, text }));
    Ok(())
}

fn save_file(world: &mut World) -> Result<(), Problem> {
    let scene = world
        .query_filtered::<Entity, With<SceneFile>>()
        .iter(world)
        .next()
        .ok_or_else(|| Problem::new(NO_SCENE, ""))?;
    let known = world.get::<SceneFile>(scene).unwrap().clone();
    let (path, file) = asset_file(world, &known.path)?;
    let failed = |details: String| Problem::new(format!("{path} cannot be saved"), details);
    let text = scene_text(world, scene)
        .ok_or_else(|| failed(NO_SCENE.to_owned()))?
        .map_err(|error| failed(error.to_string()))?;
    match fs::read_to_string(&file) {
        Ok(on_disk) if on_disk != known.text => {
            world.get_mut::<SceneFile>(scene).unwrap().text = on_disk;
            return Err(Problem::new(
                format!("{path} was changed by another program"),
                "It was not saved. Save again to replace the file, or open it again to use it.",
            ));
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(failed(error.to_string()));
        }
        _ => {}
    }
    replace_file(&file, &text).map_err(|error| failed(error.to_string()))?;
    world.get_mut::<SceneFile>(scene).unwrap().text = text;
    mark_scene_saved(world, scene);
    Ok(())
}

/// Writes a new file next to `file` and moves it there, so that a failure leaves the old one whole.
fn replace_file(file: &Path, text: &str) -> io::Result<()> {
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    let mut name = file.file_name().unwrap_or_default().to_owned();
    name.push(".new");
    let new = file.with_file_name(name);
    let written = fs::File::create(&new)
        .and_then(|mut new| {
            new.write_all(text.as_bytes())?;
            new.sync_all()
        })
        .and_then(|()| match fs::metadata(&file) {
            Ok(old) => fs::set_permissions(&new, old.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| fs::rename(&new, &file));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

/// The path in the asset folder with `/` between its parts, and the file it stands for.
fn asset_file(world: &World, path: &str) -> Result<(String, PathBuf), Problem> {
    let assets = world.resource::<Project>().assets();
    let inside = Path::new(path)
        .strip_prefix(&assets)
        .unwrap_or(Path::new(path));
    let parts = inside
        .components()
        .map(|part| match part {
            PathPart::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .filter(|parts| !parts.is_empty())
        .ok_or_else(|| {
            let assets = assets.display();
            Problem::new(
                format!("{path} is not a file of the project"),
                format!("Scenes are opened from {assets}"),
            )
        })?;
    Ok((parts.join("/"), assets.join(inside)))
}

/// The paths of the scene files below `assets`, sorted.
fn scene_files(assets: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut folders = vec![assets.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "bsn")
                && let Ok(inside) = path.strip_prefix(assets)
            {
                let parts = inside.iter().map(|part| part.to_string_lossy());
                files.push(parts.collect::<Vec<_>>().join("/"));
            }
        }
    }
    files.sort();
    files
}

fn list_entry_problems(
    changed: Query<(), Or<(Changed<SceneProblems>, Changed<SceneFile>, Changed<Name>)>>,
    mut removed: RemovedComponents<SceneProblems>,
    scenes: Query<(Entity, &Name, &SceneProblems)>,
    world: &World,
    mut commands: Commands,
) {
    if removed.read().count() == 0 && changed.is_empty() {
        return;
    }
    let mut entries = Vec::new();
    for (entity, name, problems) in &scenes {
        let file = scene_root(world, entity).and_then(|root| world.get::<SceneFile>(root));
        for problem in &problems.0 {
            entries.push(Problem {
                message: format!("{name}: {}", problem.message),
                place: file.zip(problem.location).map(|(file, location)| Place {
                    file: file.path.clone(),
                    line: location.line,
                    column: location.column,
                }),
                details: "This entry is not in the preview. It is kept when the scene is saved."
                    .to_owned(),
            });
        }
    }
    entries.sort_by_key(|problem| {
        problem
            .place
            .as_ref()
            .map(|place| (place.line, place.column))
    });
    commands.queue(move |world: &mut World| {
        world.resource_mut::<SceneFileProblems>().entries = entries;
    });
}

/// Marker for the dialog that lists the scene files.
#[derive(Component, Default, Clone)]
struct OpenSceneDialog;

fn open_dialog(files: Vec<String>) -> impl Scene {
    let text = match files.is_empty() {
        true => "The asset folder has no .bsn files",
        false => "The scenes in the asset folder",
    };
    let rows: Vec<_> = files.into_iter().map(file_row).collect();
    bsn! {
        @FeathersDialog {
            @width: px(520),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Open Scene")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(8),
                }
                Children [
                    @label(text)
                    --
                    Node
                    Children [
                        #files
                        Node {
                            flex_direction: FlexDirection::Column,
                            flex_grow: 1.0,
                            max_height: px(360),
                            row_gap: px(4),
                            padding: UiRect::right(px(14)),
                            overflow: Overflow::scroll_y(),
                        }
                        ScrollArea
                        Children [
                            {rows}
                        ]
                        --
                        @FeathersScrollbar {
                            @target: #files,
                            @orientation: {ControlOrientation::Vertical}
                        }
                        Node {
                            position_type: PositionType::Absolute,
                            right: px(2),
                            top: px(0),
                            bottom: px(0),
                            width: px(6),
                        }
                    ]
                ]
            }
        }
        OpenSceneDialog
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

fn file_row(path: String) -> impl Scene {
    let shown = path.clone();
    bsn! {
        @FeathersButton {
            @caption: bsn! { @caption(shown) },
        }
        Node {
            justify_content: JustifyContent::Start,
            flex_shrink: 0.0,
        }
        on(move |_: On<Activate>, mut commands: Commands| {
            commands.run_operation_with::<OpenScene>(OpenScene::args(path.clone()));
        })
    }
}

#[cfg(test)]
mod tests;
