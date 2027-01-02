//! Opens the scene files of the project in tabs and saves them.

use bevy::{
    editor::{
        activate_document, cancel_with, document_saved, is_document_unsaved, is_unattended,
        open_editor_dialog,
        scene_document::{
            edit_scene, mark_scene_saved, open_asset, open_scene, scene_bsn, scene_root,
            scene_text, spawn_scene_text, undo_scene_edit, AssetDocument, OpenSceneError,
            PreviewScene, SceneDocument, SceneEdit, SceneHistory, SceneNode, SceneProblems,
        },
        write_handle_drag, DocumentSave, EditorDocument, EditorDocuments, EditorMenuEntry,
        EditorMenus, EditorPlugin, EditorScenePlugin, FileTypes, MaterialFiles, RecoveryAppExt,
        SceneFileChange, SceneFileStep, SceneFiles, StartScene,
    },
    inspector::{icons, overlay::InspectorPanels},
    operations::{
        keys::{KeyBinding, KeyChord, OperationKeymapAppExt},
        operation::{AvailabilitySystem, ReasonSystem},
        prelude::*,
    },
    prelude::*,
    text::EditableTextSystems,
};
use std::{fs, path::Path};

use crate::{
    project::Project,
    types::{Place, Problem, PROBLEMS_PANEL},
};
use dialogs::{ask_about_change, ask_for_path, OpenSceneDialog};
use disk::{look_at_file, reload_scene, DiskChange, DiskCheckInterval};
pub use files::asset_file;
use files::{is_inside, is_same_file, replace_file, scene_files, Stamp};
use session::{add_recent, restore_marks, ProjectScenes};

mod dialogs;
pub mod disk;
pub mod files;
mod recovery;
mod session;

const NO_SCENE: &str = "No scene is open";
const NEW_SCENE: &str = "#Scene\nTransform\nVisibility::Inherited\n";
const NEW_NAME: &str = "Untitled";
const MATERIAL_EXTENSION: &str = ".bmat";
/// The component that a material is edited in.
const MATERIAL_COMPONENT: &str = "MeshMaterial3d";

/// Adds the operations, keys, menu entries and dialogs for scene files. The open ones are remembered
/// for each project and opened again at the start.
pub struct SceneFilePlugin;

impl Plugin for SceneFilePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(EditorScenePlugin)
            .init_resource::<SceneFileProblems>()
            .init_resource::<DiskCheckInterval>()
            .init_resource::<ProjectScenes>()
            .insert_resource(StartScene(new_scene))
            .insert_resource(MaterialFiles {
                open: |world, path| open_material(world, path).map_err(|error| error.to_string()),
                create: |world, path, text| {
                    create_material(world, path, text).map_err(|error| error.to_string())
                },
            })
            .insert_resource(SceneFiles {
                open: |world, path| open_file(world, path).map_err(|error| error.to_string()),
                create: |world, path, text| {
                    create_scene(world, path, text).map_err(|error| error.to_string())
                },
                change: change_scene_file,
                replace: replace_scene_file,
            })
            .add_document_recovery(recovery::KIND, recovery::SCENES)
            .register_operation::<NewScene>()
            .register_operation::<OpenScene>()
            .register_operation::<SaveSceneAs>();
        let ctrl = |key| KeyChord::character(key).with_ctrl();
        for binding in [
            KeyBinding::of::<NewScene>(ctrl('n')),
            KeyBinding::of::<OpenScene>(ctrl('o')),
            KeyBinding::of::<SaveSceneAs>(ctrl('s').with_shift()),
        ] {
            app.add_key_binding(binding.in_context(EditorPlugin::KEY_CONTEXT));
        }
        app.add_systems(
            Startup,
            (recovery::choose_folder, session::restore_scenes).chain(),
        )
        .add_systems(
            Update,
            (
                disk::check_files,
                list_entry_problems,
                (
                    session::remember_marks,
                    session::remember_open_scenes,
                    session::list_recent_scenes,
                )
                    .chain(),
            )
                .chain(),
        )
        .add_systems(
            PostUpdate,
            dialogs::fill_path_input.before(EditableTextSystems),
        )
        .add_systems(Last, session::save_settings_on_exit);
        let mut types = app.world_mut().get_resource_or_init::<FileTypes>();
        types.update(FileTypes::SCENE, |scene| {
            scene.on_open(|world, path| {
                match world.run_operation_for_reply(OpenScene::ID, OpenScene::args(path)) {
                    Ok((_, reply)) => world.insert_resource(reply),
                    Err(error) => error!("{path} cannot be opened: {error}"),
                }
            })
        });
        let mut menus = app.world_mut().get_resource_or_init::<EditorMenus>();
        menus
            .menu_mut(EditorMenus::FILE)
            .insert(1, EditorMenuEntry::operation::<SaveSceneAs>())
            .insert(0, EditorMenuEntry::operation::<NewScene>())
            .insert(1, EditorMenuEntry::operation::<OpenScene>())
            .insert(2, EditorMenuEntry::Separator);
    }
}

/// The file of an open scene, on the entity with the [`SceneDocument`]. A new scene has none until it
/// is saved.
#[derive(Component, Clone, Debug)]
pub struct SceneFile {
    /// The path in the asset folder.
    pub path: String,
    /// The bytes the scene was read from or saved as last.
    content: Vec<u8>,
    stamp: Stamp,
    /// What another program did to the file since.
    change: Option<DiskChange>,
}

impl SceneFile {
    /// The bytes the scene was read from or saved as last.
    pub fn content(&self) -> &[u8] {
        &self.content
    }
}

/// What is wrong with scene files, for the Problems panel.
#[derive(Resource, Default)]
pub struct SceneFileProblems {
    /// Why files could not be opened or saved, with their paths.
    pub files: Vec<(String, Problem)>,
    /// What is wrong with entries of the scene in the active tab.
    pub entries: Vec<Problem>,
}

/// Opens a new scene with one entity in a tab. It has no file until it is saved.
pub struct NewScene;

impl Operation for NewScene {
    const ID: &'static str = "scene.new";
    const LABEL: &'static str = "New Scene";
    const DESCRIPTION: &'static str = "Opens an empty scene in a new tab";

    fn system() -> OperationSystem {
        OperationSystem::new(
            |_: InRef<OperationArgs>, world: &mut World| match new_scene(world) {
                Some(scene) => {
                    world.resource_mut::<OperationReply>().set_value(scene);
                    OperationOutcome::Finished
                }
                None => OperationOutcome::Canceled,
            },
        )
    }
}

fn new_scene(world: &mut World) -> Option<Entity> {
    let scene = match open_scene(world, NEW_SCENE) {
        Ok(scene) => scene,
        Err(error) => {
            error!("A new scene cannot be opened: {error}");
            return None;
        }
    };
    let documents = world.resource::<EditorDocuments>().iter();
    let names = documents
        .filter_map(|document| world.get::<EditorDocument>(document))
        .map(|document| document.name.as_str())
        .collect::<Vec<_>>();
    let mut name = NEW_NAME.to_owned();
    let mut number = 2;
    while names.contains(&name.as_str()) {
        name = format!("{NEW_NAME} {number}");
        number += 1;
    }
    world.entity_mut(scene).insert(scene_tab(name));
    activate_document(world, scene);
    Some(scene)
}

/// Opens the scene file in the `path` argument in a tab, or asks for a file without one. A file that is
/// open already is only shown.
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
    const DESCRIPTION: &'static str = "Opens a scene file of the project in a tab";
    const PARAMETERS: &'static [OperationParam] =
        &[
            OperationParam::new::<String>("path", "The path of the file in the asset folder")
                .optional(),
        ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let mut dialogs = world.query_filtered::<Entity, With<OpenSceneDialog>>();
            let dialogs = dialogs.iter(world).collect::<Vec<_>>();
            let Some(path) = args.get::<String>("path") else {
                if dialogs.is_empty() {
                    let files = scene_files(&world.resource::<Project>().assets());
                    open_editor_dialog(world, dialogs::open_dialog(files));
                }
                return OperationOutcome::Finished;
            };
            for dialog in dialogs {
                world.despawn(dialog);
            }
            let path = path.trim();
            match open_file(world, path) {
                Ok(scene) => {
                    show_problem(world, path, None);
                    world.resource_mut::<OperationReply>().set_value(scene);
                    OperationOutcome::Finished
                }
                Err(problem) => {
                    let reason = problem.to_string();
                    show_problem(world, path, Some(problem));
                    cancel_with(world, reason)
                }
            }
        })
    }
}

/// Saves the scene in the active tab to the file in the `path` argument, or asks for one without it.
pub struct SaveSceneAs;

impl Operation for SaveSceneAs {
    const ID: &'static str = "scene.save_as";
    const LABEL: &'static str = "Save Scene As...";
    const DESCRIPTION: &'static str = "Saves the scene to another file of the project";
    const PARAMETERS: &'static [OperationParam] = &[
        OperationParam::new::<String>("path", "The path of the file in the asset folder")
            .optional(),
        OperationParam::with_default::<bool>(
            "replace",
            "Whether to replace a file that is there already",
            &|| false,
        ),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(scene) = active_scene(world) else {
                return OperationOutcome::Canceled;
            };
            let Some(path) = args.get::<String>("path") else {
                return match ask_for_path(world, scene) {
                    Some(_) => OperationOutcome::Finished,
                    None => OperationOutcome::Canceled,
                };
            };
            let problem = match save_as(world, scene, path, *args.required::<bool>("replace")) {
                Ok(()) => return OperationOutcome::Finished,
                Err(SaveAsError::InUse(path)) => {
                    Problem::new(format!("{path} is there already"), "It was not replaced")
                }
                Err(SaveAsError::Failed(problem)) => problem,
            };
            let reason = problem.to_string();
            show_problem(world, path, Some(problem));
            cancel_with(world, reason)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, world: &World| active_scene(world).is_some(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some(NO_SCENE.into())
        }))
    }
}

/// The scene in the active tab.
pub fn active_scene(world: &World) -> Option<Entity> {
    let active = world.resource::<EditorDocuments>().active()?;
    world.get::<SceneDocument>(active).map(|_| active)
}

/// Whether the file at `path` is a material and not a scene.
fn is_material(path: &str) -> bool {
    path.ends_with(MATERIAL_EXTENSION)
}

fn scene_tab(name: impl Into<String>) -> EditorDocument {
    let is_unsaved = |world: &World, scene: Entity| {
        world
            .get::<SceneHistory>(scene)
            .is_some_and(SceneHistory::is_unsaved)
    };
    EditorDocument::new(name)
        .with_icon(icons::SCENE_VIEW)
        .with_save(is_unsaved, save_scene)
        .with_recovery(recovery::KIND)
}

/// Lists `problem` for the file at `path` and opens the Problems panel, or removes what was listed for
/// it. Problems of files that are not open are only listed until then. A script gets the problem as its
/// answer instead.
fn show_problem(world: &mut World, path: &str, problem: Option<Problem>) {
    let mut files = world.query::<&SceneFile>();
    let open = files.iter(world).map(|file| file.path.clone());
    let open = open.collect::<Vec<_>>();
    let mut problems = world.resource_mut::<SceneFileProblems>();
    let is_wrong = problem.is_some();
    problems
        .files
        .retain(|(file, _)| file != path && (is_wrong || open.contains(file)));
    let Some(problem) = problem else {
        return;
    };
    match &problem.place {
        Some(Place { file, line, column }) => error!(
            "{} ({file}:{line}:{column}): {}",
            problem.message, problem.details
        ),
        None => error!("{}: {}", problem.message, problem.details),
    }
    if is_unattended(world) {
        return;
    }
    let mut problems = world.resource_mut::<SceneFileProblems>();
    problems.files.push((path.to_owned(), problem));
    if let Some(mut panels) = world.get_resource_mut::<InspectorPanels>() {
        panels.set_open(PROBLEMS_PANEL, true);
    }
}

fn not_a_scene(path: &str, error: OpenSceneError) -> Problem {
    let kind = if is_material(path) {
        "material"
    } else {
        "scene"
    };
    Problem {
        message: format!("{path} is not a {kind}"),
        place: Some(Place {
            file: path.to_owned(),
            line: error.location.line,
            column: error.location.column,
        }),
        details: error.message,
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The open scene that was read from or saved to `file`.
fn scene_of_file(world: &mut World, file: &Path) -> Option<Entity> {
    let assets = world.resource::<Project>().assets();
    let mut scenes = world.query::<(Entity, &SceneFile)>();
    let mut scenes = scenes.iter(world);
    scenes
        .find(|(_, open)| is_same_file(&assets.join(&open.path), file))
        .map(|(scene, _)| scene)
}

/// Opens the file at `path` in a tab and selects it.
fn open_file(world: &mut World, path: &str) -> Result<Entity, Problem> {
    let (scene, is_new) = open_document(world, path, |world, text, name| {
        let scene = open_scene(world, text)?;
        world.entity_mut(scene).insert(scene_tab(name));
        Ok(scene)
    })?;
    let path = world.get::<SceneFile>(scene).unwrap().path.clone();
    if is_new {
        restore_marks(world, scene, &path);
    }
    activate_document(world, scene);
    add_recent(world, &path);
    Ok(scene)
}

/// Opens the material file at `path` without a tab, if it is not open yet.
fn open_material(world: &mut World, path: &str) -> Result<Entity, Problem> {
    let opened = open_document(world, path, |world, text, name| {
        let material = open_asset(world, text, MATERIAL_COMPONENT)?;
        let document = scene_tab(name).without_tab();
        world.entity_mut(material).insert((document, PreviewScene));
        Ok(material)
    });
    match opened {
        Ok((material, _)) => Ok(material),
        Err(problem) => {
            show_problem(world, path, Some(problem.clone()));
            Err(problem)
        }
    }
}

/// Returns the document of the file at `path`, and whether `open` made it from the text and the name of the
/// file.
fn open_document(
    world: &mut World,
    path: &str,
    open: impl FnOnce(&mut World, &str, &str) -> Result<Entity, OpenSceneError>,
) -> Result<(Entity, bool), Problem> {
    let (path, file) = asset_file(world, path)?;
    if let Some(known) = scene_of_file(world, &file) {
        return Ok((known, false));
    }
    let stamp = Stamp::of(&file);
    let text = fs::read_to_string(&file)
        .map_err(|error| Problem::new(format!("{path} cannot be read"), error.to_string()))?;
    let root = open(world, &text, file_name(&path)).map_err(|error| not_a_scene(&path, error))?;
    world
        .get_mut::<EditorDocument>(root)
        .unwrap()
        .location
        .clone_from(&path);
    world.entity_mut(root).insert(SceneFile {
        path,
        content: text.into_bytes(),
        stamp,
        change: None,
    });
    Ok((root, true))
}

/// Writes `text` to a new material file at `path`, or at a free path like it, and returns where it is.
fn create_material(world: &mut World, path: &str, text: &str) -> Result<String, Problem> {
    let name = path.trim();
    let name = name.strip_suffix(MATERIAL_EXTENSION).unwrap_or(name);
    let mut number = 1;
    loop {
        let path = match number {
            1 => format!("{name}{MATERIAL_EXTENSION}"),
            _ => format!("{name}_{number}{MATERIAL_EXTENSION}"),
        };
        let (path, file) = asset_file(world, &path)?;
        if file.symlink_metadata().is_ok() {
            number += 1;
            continue;
        }
        open_asset(&mut World::new(), text, MATERIAL_COMPONENT)
            .map_err(|error| not_a_scene(&path, error))?;
        write_new_file(world, &path, &file, text)?;
        return Ok(path);
    }
}

fn write_new_file(world: &World, path: &str, file: &Path, text: &str) -> Result<(), Problem> {
    let failed = |details: String| Problem::new(format!("{path} cannot be made"), details);
    check_links(world, file).map_err(failed)?;
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder).map_err(|error| failed(error.to_string()))?;
    }
    replace_file(file, text).map_err(|error| failed(error.to_string()))
}

/// Writes `text` to a new scene file at `path` and returns where it is.
fn create_scene(world: &mut World, path: &str, text: &str) -> Result<String, Problem> {
    let (path, file) = asset_file(world, path)?;
    if file.symlink_metadata().is_ok() {
        let problem = format!("{path} is there already");
        return Err(Problem::new(problem, "Choose another path".to_owned()));
    }
    if scene_of_file(world, &file).is_some() {
        let problem = format!("{path} is open in another tab");
        return Err(Problem::new(problem, "Choose another path".to_owned()));
    }
    open_scene(&mut World::new(), text).map_err(|error| not_a_scene(&path, error))?;
    write_new_file(world, &path, &file, text)?;
    Ok(path)
}

/// Changes the root of the scene file at `path` and saves the file. In an open scene that is a step called
/// `label`, and one with unsaved changes is refused.
fn change_scene_file(
    world: &mut World,
    path: &str,
    label: String,
    change: SceneFileChange,
) -> Result<SceneFileStep, String> {
    let (path, file) = asset_file(world, path).map_err(|error| error.to_string())?;
    check_links(world, &file)?;
    let text =
        fs::read_to_string(&file).map_err(|error| format!("{path} cannot be read: {error}"))?;
    let Some(scene) = scene_of_file(world, &file) else {
        let scene =
            open_scene(world, &text).map_err(|error| not_a_scene(&path, error).to_string())?;
        let changed = change(world, scene).and_then(|()| checked_text(world, scene));
        world.despawn(scene);
        let after = changed?;
        replace_file(&file, &after).map_err(|error| format!("{path} cannot be saved: {error}"))?;
        return Ok(SceneFileStep {
            path,
            before: text,
            after,
        });
    };
    check_no_changes(world, scene, &path)?;
    edit_scene(world, scene, SceneEdit::new(label), |world| {
        change(world, scene)
    })?;
    write_scene(world, scene, &path).map_err(|problem| {
        let _ = undo_scene_edit(world, scene);
        problem.to_string()
    })?;
    let after = world.get::<SceneFile>(scene).map(|file| &*file.content);
    Ok(SceneFileStep {
        after: String::from_utf8_lossy(after.unwrap_or_default()).into_owned(),
        before: text,
        path,
    })
}

/// Fails if the open `scene` is not the same as its file at `path`.
fn check_no_changes(world: &mut World, scene: Entity, path: &str) -> Result<(), String> {
    look_at_file(world, scene, true).map_err(|error| format!("{path} cannot be read: {error}"))?;
    if is_document_unsaved(world, scene) {
        return Err(format!(
            "{path} has unsaved changes in another tab. Save it first"
        ));
    }
    let file = world.get::<SceneFile>(scene);
    match file.is_some_and(|file| file.change.is_some()) {
        true => Err(format!("Another program has changed {path}")),
        false => Ok(()),
    }
}

/// Writes the text `to` to the scene file at `path`, which has the text `from`. An open scene is read again.
fn replace_scene_file(world: &mut World, path: &str, from: &str, to: &str) -> Result<(), String> {
    let (path, file) = asset_file(world, path).map_err(|error| error.to_string())?;
    check_links(world, &file)?;
    let scene = scene_of_file(world, &file);
    if let Some(scene) = scene {
        check_no_changes(world, scene, &path)?;
    }
    let text = fs::read_to_string(&file);
    if text.map_err(|error| format!("{path} cannot be read: {error}"))? != from {
        return Err(format!("{path} was changed since"));
    }
    replace_file(&file, to).map_err(|error| format!("{path} cannot be saved: {error}"))?;
    if let Some(scene) = scene {
        let _ = look_at_file(world, scene, true);
        reload_scene(world, scene);
    }
    Ok(())
}

/// Saves `scene` to its file, or asks for one. If another program has changed the file, it asks before
/// the file is replaced.
fn save_scene(world: &mut World, scene: Entity) -> DocumentSave {
    let asking = |dialog: Option<Entity>| dialog.map_or(DocumentSave::Failed, DocumentSave::Asking);
    let Some(file) = world.get::<SceneFile>(scene) else {
        let name = world.get::<EditorDocument>(scene).map(|tab| &*tab.name);
        let name = name.unwrap_or(NEW_NAME).to_owned();
        if is_unattended(world) {
            let reason = format!("{name} has no file yet. Save it with `{}`", SaveSceneAs::ID);
            cancel_with(world, reason);
            return DocumentSave::Failed;
        }
        return asking(ask_for_path(world, scene));
    };
    let path = file.path.clone();
    let looked = look_at_file(world, scene, true).map_err(|error| {
        Problem::new(
            format!("{path} cannot be saved"),
            format!("The file cannot be compared with the scene: {error}"),
        )
    });
    let change = world
        .get::<SceneFile>(scene)
        .and_then(|file| file.change.as_ref());
    if change.is_some_and(DiskChange::has_content) {
        if is_unattended(world) {
            let reason = match is_material(&path) {
                true => format!("Another program has changed {path}"),
                false => format!(
                    "Another program has changed {path}. Replace it with `{}` and `replace`",
                    SaveSceneAs::ID
                ),
            };
            cancel_with(world, reason);
            return DocumentSave::Failed;
        }
        return asking(ask_about_change(world, scene, true));
    }
    let problem = looked.and_then(|()| write_scene(world, scene, &path)).err();
    let saved = match &problem {
        None => DocumentSave::Saved,
        Some(problem) => {
            let reason = problem.to_string();
            cancel_with(world, reason);
            DocumentSave::Failed
        }
    };
    show_problem(world, &path, problem);
    saved
}

/// The text of `scene`, after a check that it is the same scene when it is read again.
fn checked_text(world: &World, scene: Entity) -> Result<String, String> {
    let text = scene_text(world, scene)
        .ok_or_else(|| NO_SCENE.to_owned())?
        .map_err(|error| error.to_string())?;
    let mut check = World::new();
    let read = match world.get::<AssetDocument>(scene) {
        Some(asset) => open_asset(&mut check, &text, asset.component.clone()),
        None => spawn_scene_text(&mut check, &text),
    };
    let read = read.map_err(|error| format!("It could not be opened again: {error}"))?;
    if scene_bsn(&check, read) != scene_bsn(world, scene) {
        return Err("It would not be the same scene when it is opened again".to_owned());
    }
    Ok(text)
}

/// An open scene that is not in the project's files as it is in the editor.
pub struct EditedScene {
    pub scene: Entity,
    /// The path of its file in the asset folder. A new scene has none.
    pub path: Option<String>,
    /// The text to write, or why it cannot be played.
    pub text: Result<String, Problem>,
}

/// The open scenes with unsaved changes, without a file, or with a file that another program changed.
pub fn edited_scenes(world: &World) -> Vec<EditedScene> {
    let mut edited = Vec::new();
    for scene in world.resource::<EditorDocuments>().iter() {
        let file = world.get::<SceneFile>(scene);
        let is_changed = file.is_none_or(|file| file.change.is_some());
        if world.get::<SceneDocument>(scene).is_none()
            || !is_changed && !is_document_unsaved(world, scene)
        {
            continue;
        }
        let text = checked_text(world, scene).map_err(|details| {
            let name = world.get::<EditorDocument>(scene).map(|tab| &*tab.name);
            let name = name.unwrap_or(NEW_NAME);
            Problem::new(format!("{name} cannot be played"), details)
        });
        edited.push(EditedScene {
            scene,
            path: file.map(|file| file.path.clone()),
            text,
        });
    }
    edited
}

/// Refuses to write to `file` for a script if a link leads out of the project.
fn check_links(world: &World, file: &Path) -> Result<(), String> {
    if is_unattended(world) && !is_inside(file, &world.resource::<Project>().folder) {
        return Err("A link leads out of the project".to_owned());
    }
    Ok(())
}

fn write_scene(world: &mut World, scene: Entity, path: &str) -> Result<(), Problem> {
    let (path, file) = asset_file(world, path)?;
    let failed = |details: String| Problem::new(format!("{path} cannot be saved"), details);
    check_links(world, &file).map_err(failed)?;
    write_handle_drag(world);
    let text = checked_text(world, scene).map_err(failed)?;
    replace_file(&file, &text).map_err(|error| failed(error.to_string()))?;
    let stamp = Stamp::of(&file);
    mark_scene_saved(world, scene);
    if let Some(mut document) = world.get_mut::<EditorDocument>(scene) {
        document.name = file_name(&path).to_owned();
        document.location.clone_from(&path);
        document.note.clear();
    }
    let file = SceneFile {
        path,
        content: text.into_bytes(),
        stamp,
        change: None,
    };
    world.entity_mut(scene).insert(file);
    document_saved(world, scene);
    Ok(())
}

/// Why a scene was not saved to another file.
#[derive(Debug, PartialEq)]
enum SaveAsError {
    /// There is a file with this path.
    InUse(String),
    Failed(Problem),
}

/// Saves `scene` to the file at `path`, which is its file from then on.
fn save_as(world: &mut World, scene: Entity, path: &str, replace: bool) -> Result<(), SaveAsError> {
    let mut path = path.trim().to_owned();
    if !path.is_empty() && !path.ends_with('/') && !path.ends_with(".bsn") {
        path.push_str(".bsn");
    }
    let (path, file) = asset_file(world, &path).map_err(SaveAsError::Failed)?;
    let failed = |details: String| {
        SaveAsError::Failed(Problem::new(format!("{path} cannot be saved"), details))
    };
    if scene_of_file(world, &file).is_some_and(|other| other != scene) {
        return Err(failed("It is open in another tab".to_owned()));
    }
    if !replace && file.symlink_metadata().is_ok() {
        return Err(SaveAsError::InUse(path));
    }
    check_links(world, &file).map_err(failed)?;
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder).map_err(|error| failed(error.to_string()))?;
    }
    write_scene(world, scene, &path).map_err(SaveAsError::Failed)?;
    add_recent(world, &path);
    show_problem(world, &path, None);
    Ok(())
}

fn list_entry_problems(
    changed: Query<
        (),
        Or<(
            Changed<SceneProblems>,
            Changed<SceneFile>,
            Changed<SceneNode>,
            Changed<Name>,
        )>,
    >,
    mut removed: RemovedComponents<SceneProblems>,
    scenes: Query<(Entity, &Name, &SceneNode, &SceneProblems)>,
    world: &World,
    mut commands: Commands,
) {
    if removed.read().count() == 0 && changed.is_empty() {
        return;
    }
    let mut entries = Vec::new();
    for (entity, name, node, problems) in &scenes {
        let root = scene_root(world, entity);
        if root.is_none_or(|root| world.get::<EditorDocument>(root).is_none()) {
            continue;
        }
        let file = root.and_then(|root| world.get::<SceneFile>(root));
        for problem in &problems.0 {
            let entry = node.entries.get(problem.entry);
            let location = entry.and_then(|entry| entry.location);
            entries.push(Problem {
                message: format!("{name}: {}", problem.message),
                place: file.zip(location).map(|(file, location)| Place {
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
        let mut problems = world.resource_mut::<SceneFileProblems>();
        if problems.entries != entries {
            problems.entries = entries;
        }
    });
}

#[cfg(test)]
mod tests;
