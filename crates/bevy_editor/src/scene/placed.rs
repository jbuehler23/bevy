//! Scenes that are placed in another scene: making them, opening them, and what is changed on one of them.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::any::TypeId;

use bevy_app::{App, PostUpdate};
use bevy_bsn::types::{BsnEntry, BsnScene};
use bevy_ecs::{prelude::*, schedule::common_conditions::resource_exists};
use bevy_input_focus::InputFocus;
use bevy_inspector::{
    details_panel::sync_details_panel, entity_tree::ENTITY_CONTEXT_MENU, icons, ComponentIcon,
    ComponentIconsAppExt,
};
use bevy_math::Vec3;
use bevy_operations::{menu::OperationContextMenuAppExt, prelude::*};
use bevy_scene_document::{
    copy_scene_field, include_changes, preview_of, reset_included_field, scene_entities,
    scene_root, unpack_scene, IncludeChange, SceneComponent, SceneHistory, SceneNode, SceneStep,
};
use bevy_text::EditableTextSystems;
use bevy_transform::components::Transform;

use super::{
    component_name, hidden_scene_problem,
    operations::{edit, handles_problem, label_of, target, whole_selection, ENTITY, NO_OPEN_SCENE},
    type_path_of,
};
use crate::{
    active_scene, cancel_with, is_unattended, EditorMenuAppExt, EditorMenuEntry, EditorSceneAppExt,
    ScenePaneMenus,
};

mod changes;
pub(super) mod details;
pub(super) mod save;

pub use save::SaveAsScene;

/// Stands for the scene file in the components of an entity that is placed from one.
pub(super) const PLACED_SCENE: &str = "bevy_scene::scene_patch::ScenePatchInstance";
/// Above the icons that are built in, which are for what is in the file.
const PLACED_SCENE_PRIORITY: i32 = 10;
const NO_PLACED_SCENE: &str = "The entity is not a placed scene";

/// Opens, makes and changes the files of scenes. A program that edits files adds it, and without it a
/// scene cannot be saved from a part of another one or changed from where it is placed.
#[derive(Resource, Clone, Copy, Debug)]
pub struct SceneFiles {
    /// Shows the scene file at a path in the asset folder in a tab.
    pub open: fn(&mut World, &str) -> Result<Entity, String>,
    /// Writes a text to a new scene file at a path and returns where it is. Fails if there is a file.
    pub create: fn(&mut World, &str, &str) -> Result<String, String>,
    /// Changes the scene file at a path and saves it. The change gets the root of the scene, and the file
    /// stays as it is if it fails.
    pub change: fn(&mut World, &str, String, SceneFileChange) -> Result<SceneFileStep, String>,
    /// Gives the scene file at a path another text, the last one. Fails if it does not have the first one,
    /// or is open with unsaved changes.
    pub replace: fn(&mut World, &str, &str, &str) -> Result<(), String>,
}

/// The text of a scene file before and after a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneFileStep {
    /// The path in the asset folder.
    pub path: String,
    /// The text before the change.
    pub before: String,
    /// The text after the change.
    pub after: String,
}

/// The changes of files that belong to steps of open scenes, so that both are undone together.
#[derive(Resource, Default)]
pub(super) struct FileSteps(Vec<(SceneStep, SceneFileStep)>);

/// Undoes or redoes the change of a file that belongs to `step`. If that fails, the step stands alone from
/// then on.
pub(super) fn travel_file(world: &mut World, step: SceneStep, is_undo: bool) -> Result<(), String> {
    let steps = world.get_resource::<FileSteps>();
    let Some(index) = steps.and_then(|steps| steps.0.iter().position(|(known, _)| *known == step))
    else {
        return Ok(());
    };
    let Some(files) = world.get_resource::<SceneFiles>().copied() else {
        return Ok(());
    };
    let file = world.resource::<FileSteps>().0[index].1.clone();
    let (from, to) = match is_undo {
        true => (&file.after, &file.before),
        false => (&file.before, &file.after),
    };
    (files.replace)(world, &file.path, from, to).map_err(|problem| {
        world.resource_mut::<FileSteps>().0.remove(index);
        let again = if is_undo { "Undo" } else { "Redo" };
        format!("{problem}. {again} again to change only this scene")
    })
}

/// A change of the root of a scene file, see [`SceneFiles`].
pub type SceneFileChange<'c> = &'c mut dyn FnMut(&mut World, Entity) -> Result<(), String>;

pub(super) fn add_placed_scenes(app: &mut App) {
    app.register_operation::<SaveAsScene>()
        .register_operation::<OpenPlacedScene>()
        .register_operation::<ShowSceneChanges>()
        .register_operation::<ResetToFile>()
        .register_operation::<ApplyToFile>()
        .register_operation::<UnpackScene>()
        .add_scene_edit_operation::<ResetToFile>()
        .add_scene_edit_operation::<UnpackScene>()
        .register_component_icon_by_path(
            PLACED_SCENE,
            ComponentIcon::new(icons::SCENE_VIEW).for_entities(PLACED_SCENE_PRIORITY),
        )
        .init_resource::<details::ShownScene>()
        .init_resource::<FileSteps>()
        .add_systems(
            PostUpdate,
            (
                save::fill_input
                    .run_if(resource_exists::<InputFocus>)
                    .before(EditableTextSystems),
                details::show_changes.before(sync_details_panel),
                details::show_buttons.after(details::show_changes),
                changes::update_dialog.run_if(changes::is_outdated),
            ),
        );
    let entries = |args: OperationArgs| {
        [
            EditorMenuEntry::Separator,
            EditorMenuEntry::operation::<SaveAsScene>().with_args(args),
            EditorMenuEntry::submenu(
                "Placed Scene",
                [
                    EditorMenuEntry::operation::<OpenPlacedScene>(),
                    EditorMenuEntry::operation::<ShowSceneChanges>(),
                    EditorMenuEntry::Separator,
                    EditorMenuEntry::operation::<ResetToFile>(),
                    EditorMenuEntry::operation::<ApplyToFile>(),
                    EditorMenuEntry::Separator,
                    EditorMenuEntry::operation::<UnpackScene>(),
                ],
            ),
        ]
    };
    for entry in entries(OperationArgs::new()) {
        app.add_scene_pane_menu_entry(ScenePaneMenus::ENTITY, entry);
    }
    for entry in entries(whole_selection()) {
        app.add_context_menu_entry(ENTITY_CONTEXT_MENU, entry);
    }
}

/// The path of the scene file that `entity` is placed from.
pub(crate) fn placed_path(world: &World, entity: Entity) -> Option<String> {
    let node = world.get::<SceneNode>(entity)?;
    node.entries.iter().find_map(|entry| match &entry.node {
        BsnEntry::CachedScene(BsnScene::Asset(path)) => Some(path.0.clone()),
        _ => None,
    })
}

/// What a placed scene has in place of the values in its file. Where it stands is not part of this, and
/// neither are values that are the same in both.
/// `None` if `entity` is not a placed scene or its file is not loaded.
pub(crate) fn placed_changes(world: &World, entity: Entity) -> Option<Vec<IncludeChange>> {
    let mut changes = include_changes(world, entity)?;
    for change in &mut changes {
        if change.old.is_none()
            && change.component == SceneComponent::Own(TypeId::of::<Transform>())
        {
            show_scale_only(world, entity, change);
        }
    }
    changes.retain(|change| !is_placement(change) && change.old.as_ref() != Some(&change.new));
    Some(changes)
}

/// Lists the scale in place of a whole [`Transform`] that the file does not have.
fn show_scale_only(world: &World, entity: Entity, change: &mut IncludeChange) {
    let preview = preview_of(world, entity);
    let transform = preview.and_then(|preview| world.get::<Transform>(preview));
    let Some(scale) = transform.map(|transform| transform.scale) else {
        return;
    };
    let text = |scale: Vec3| {
        let Vec3 { x, y, z } = scale;
        format!("Vec3 {{ x: {x:?}, y: {y:?}, z: {z:?} }}")
    };
    change.path = "scale".into();
    change.old = Some(text(Vec3::ONE));
    change.new = text(scale);
}

fn is_placement(change: &IncludeChange) -> bool {
    let first = change.path.split('.').next().unwrap_or_default();
    change.component == SceneComponent::Own(TypeId::of::<Transform>())
        && (matches!(first, "translation" | "rotation") || change.old.is_none())
}

/// How many entities of the scene of `entity` are placed from the file at `path`.
fn count_placed(world: &World, entity: Entity, path: &str) -> usize {
    let Some(root) = scene_root(world, entity) else {
        return 0;
    };
    let entities = scene_entities(world, root).into_iter();
    entities
        .filter(|entity| placed_path(world, *entity).as_deref() == Some(path))
        .count()
}

/// What a change is called, such as `PointLight intensity`.
fn change_name(world: &World, change: &IncludeChange) -> String {
    let key = type_path_of(world, &change.component).unwrap_or_default();
    let component = component_name(world, &key);
    match change.path.as_str() {
        "" => component,
        path => format!("{component} {path}"),
    }
}

/// The arguments that name `change` of `entity`.
fn change_args(world: &World, entity: Entity, change: &IncludeChange) -> OperationArgs {
    let component = type_path_of(world, &change.component).unwrap_or_default();
    OperationArgs::new()
        .with("entity", entity)
        .with("component", component)
        .with("field", change.path.clone())
}

const COMPONENT: OperationParam = OperationParam::new::<String>(
    "component",
    "The type path or the name of the component. All components if it is left out",
)
.optional();

const FIELD: OperationParam = OperationParam::new::<String>(
    "field",
    "The path of the field as it is in the list of changes. All fields if it is left out",
)
.optional();

/// The changes of the target that the arguments name, or why there are none.
fn named_changes(
    world: &World,
    args: &OperationArgs,
) -> Result<(Entity, String, Vec<IncludeChange>), String> {
    let entity = target(world, args).ok_or_else(|| no_placed_scene(world, args))?;
    let path = placed_path(world, entity).ok_or(NO_PLACED_SCENE)?;
    let changes = placed_changes(world, entity);
    let mut changes = changes.ok_or_else(|| format!("{path} is not loaded"))?;
    if let Some(key) = args.get::<String>("component") {
        let component = super::component_of_key(world, key)?;
        changes.retain(|change| change.component == component);
    }
    if let Some(field) = args.get::<String>("field") {
        changes.retain(|change| change.path == *field);
    }
    match changes.is_empty() {
        true => Err(format!("Nothing is changed from {path}")),
        false => Ok((entity, path, changes)),
    }
}

fn no_placed_scene(world: &World, args: &OperationArgs) -> String {
    let problem = match (active_scene(world), target(world, args)) {
        (None, _) => NO_OPEN_SCENE,
        (_, None) => "No entity of the scene is selected",
        _ => NO_PLACED_SCENE,
    };
    problem.to_string()
}

fn with_placed_scene() -> AvailabilitySystem {
    AvailabilitySystem::new(|InRef(args): InRef<OperationArgs>, world: &World| {
        target(world, args).is_some_and(|entity| placed_path(world, entity).is_some())
    })
}

fn without_placed_scene() -> ReasonSystem {
    ReasonSystem::new(|InRef(args): InRef<OperationArgs>, world: &World| {
        Some(no_placed_scene(world, args))
    })
}

fn with_changes() -> AvailabilitySystem {
    AvailabilitySystem::new(|InRef(args): InRef<OperationArgs>, world: &World| {
        named_changes(world, args).is_ok()
    })
}

fn without_changes() -> ReasonSystem {
    ReasonSystem::new(|InRef(args): InRef<OperationArgs>, world: &World| {
        named_changes(world, args).err()
    })
}

fn what_is_changed(world: &World, changes: &[IncludeChange]) -> String {
    match changes {
        [change] => change_name(world, change),
        _ => format!("{} Changes", changes.len()),
    }
}

/// Shows the file of a placed scene in a tab.
pub struct OpenPlacedScene;

impl Operation for OpenPlacedScene {
    const ID: &'static str = "scene.placed.open";
    const LABEL: &'static str = "Open Scene";
    const DESCRIPTION: &'static str = "Opens the file of the placed scene";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let entity = target(world, args);
            let Some(path) = entity.and_then(|entity| placed_path(world, entity)) else {
                return cancel_with(world, NO_PLACED_SCENE);
            };
            let Some(files) = world.get_resource::<SceneFiles>().copied() else {
                return cancel_with(world, save::NO_FILES);
            };
            match (files.open)(world, &path) {
                Ok(scene) => {
                    world
                        .get_resource_or_init::<OperationReply>()
                        .set_value(scene);
                    OperationOutcome::Finished
                }
                Err(problem) => cancel_with(world, problem),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_placed_scene())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(without_placed_scene())
    }
}

/// Lists what is changed on a placed scene.
pub struct ShowSceneChanges;

impl Operation for ShowSceneChanges {
    const ID: &'static str = "scene.placed.show_changes";
    const LABEL: &'static str = "Show Changes...";
    const DESCRIPTION: &'static str =
        "Lists the values of the placed scene that are not those of its file";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(entity) = target(world, args) else {
                return OperationOutcome::Canceled;
            };
            let Some(path) = placed_path(world, entity) else {
                return cancel_with(world, NO_PLACED_SCENE);
            };
            if is_unattended(world) {
                let Some(changes) = placed_changes(world, entity) else {
                    return cancel_with(world, format!("{path} is not loaded"));
                };
                let lines = changes
                    .iter()
                    .map(|change| changes::describe(world, change));
                let lines = lines.collect::<Vec<_>>().join("\n");
                world
                    .get_resource_or_init::<OperationReply>()
                    .set_value(lines);
                return OperationOutcome::Finished;
            }
            changes::open_dialog(world, entity);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_placed_scene())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(without_placed_scene())
    }
}

/// Gives a placed scene the values of its file again: one field, one component or all of them.
pub struct ResetToFile;

impl Operation for ResetToFile {
    const ID: &'static str = "scene.placed.reset";
    const LABEL: &'static str = "Reset to File";
    const DESCRIPTION: &'static str = "Takes back what is changed on the placed scene";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY, COMPONENT, FIELD];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let (entity, _, changes) = match named_changes(world, args) {
                Ok(named) => named,
                Err(problem) => return cancel_with(world, problem),
            };
            let what = what_is_changed(world, &changes);
            let label = format!("Reset {what} of {}", label_of(world, entity));
            edit(world, entity, label, |world| reset(world, entity, &changes))
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_changes())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(without_changes())
    }
}

fn reset(
    world: &mut World,
    entity: Entity,
    changes: &[IncludeChange],
) -> Result<Option<Entity>, String> {
    for change in changes {
        reset_included_field(world, entity, &change.component, &change.path)
            .map_err(|error| error.to_string())?;
    }
    Ok(Some(entity))
}

/// Writes what is changed on a placed scene into its file, so that all places have it: one field, one
/// component or all of them.
pub struct ApplyToFile;

impl Operation for ApplyToFile {
    const ID: &'static str = "scene.placed.apply";
    const LABEL: &'static str = "Apply to File";
    const DESCRIPTION: &'static str =
        "Saves what is changed on the placed scene in its file, for every place it is used";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY, COMPONENT, FIELD];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            match apply(world, args) {
                Ok(outcome) => outcome,
                Err(problem) => cancel_with(world, problem),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_changes())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(without_changes())
    }
}

fn apply(world: &mut World, args: &OperationArgs) -> Result<OperationOutcome, String> {
    let (entity, path, changes) = named_changes(world, args)?;
    if let Some(problem) = hidden_scene_problem(world) {
        return Err(problem);
    }
    if let Some(problem) = handles_problem(world) {
        return Err(problem.into());
    }
    let files = world.get_resource::<SceneFiles>().copied();
    let files = files.ok_or(save::NO_FILES)?;
    let what = what_is_changed(world, &changes);
    let label = format!("Apply {what} of {}", label_of(world, entity));
    let file = (files.change)(world, &path, label.clone(), &mut |world, root| {
        for change in &changes {
            copy_scene_field(world, entity, root, &change.component, &change.path).map_err(
                |error| format!("{} was not applied: {error}", change_name(world, change)),
            )?;
        }
        Ok(())
    })?;
    let last_step = |world: &World| {
        let root = scene_root(world, entity)?;
        world.get::<SceneHistory>(root)?.last_step()
    };
    let before = last_step(world);
    let outcome = edit(world, entity, label, |world| reset(world, entity, &changes));
    match last_step(world).filter(|step| Some(*step) != before) {
        Some(step) => {
            let mut steps = world.get_resource_or_init::<FileSteps>();
            steps.0.push((step, file));
        }
        None => (files.replace)(world, &file.path, &file.after, &file.before)?,
    }
    Ok(outcome)
}

/// Replaces a placed scene with the entities in its file, which are then part of the open scene.
pub struct UnpackScene;

impl Operation for UnpackScene {
    const ID: &'static str = "scene.placed.unpack";
    const LABEL: &'static str = "Unpack";
    const DESCRIPTION: &'static str =
        "Puts the entities of the file into this scene, which no longer follows the file";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(entity) = target(world, args) else {
                return OperationOutcome::Canceled;
            };
            let label = format!("Unpack {}", label_of(world, entity));
            edit(world, entity, label, |world| {
                unpack_scene(world, entity).map_err(|error| error.to_string())?;
                Ok(Some(entity))
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_placed_scene())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(without_placed_scene())
    }
}
