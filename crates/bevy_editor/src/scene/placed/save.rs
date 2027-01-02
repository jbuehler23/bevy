//! Making a scene of its own from entities of a scene.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::any::TypeId;

use bevy_asset::{io::AssetSourceId, AssetPath};
use bevy_bsn::types::{BsnEntry, BsnFields, BsnScene, Commented, StringLit};
use bevy_ecs::prelude::*;
use bevy_feathers::{
    controls::{
        ButtonVariant, FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
        FeathersDialogFooter, FeathersDialogHeader, FeathersTextInput, FeathersTextInputContainer,
    },
    display::{caption, label},
};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::{FocusCause, FocusedInput, InputFocus};
use bevy_math::Vec3;
use bevy_operations::prelude::*;
use bevy_scene::prelude::*;
use bevy_scene_document::{
    component_of, edit_component, included_scenes, open_scene, paste_scene_text, preview_of,
    remove_scene_entity, reset_included_field, scene_bsn, scene_place, scene_text,
    spawn_scene_entity, InSceneList, SceneComponent, SceneNode,
};
use bevy_text::{EditableText, TextEdit};
use bevy_transform::components::{GlobalTransform, Transform};
use bevy_ui::{px, widget::Text, Node};
use bevy_ui_widgets::{Activate, RequestClose};

use super::SceneFiles;
use crate::{
    active_scene, cancel_with, entity_name, is_unattended, open_editor_dialog,
    scene::{
        marks::locked_problem,
        operations::{
            label_of, label_of_all, move_together, place_inside, reply_with, targets, try_edit,
            ENTITY, NO_ENTITY, NO_OPEN_SCENE, WITH_SELECTION_PARAM,
        },
        surface::{extent_of, ROUNDING},
    },
    EditorDocument, ProjectFiles,
};

pub(super) const NO_FILES: &str = "This editor cannot change scene files";

/// Saves an entity of the scene, with everything below it, as a scene file and places that in its stead.
/// Several selected entities get a parent in the middle of where they stand, which is what is saved.
/// Without the argument `path` it asks for one.
pub struct SaveAsScene;

impl Operation for SaveAsScene {
    const ID: &'static str = "scene.entity.save_as_scene";
    const LABEL: &'static str = "Save as Scene...";
    const DESCRIPTION: &'static str =
        "Saves the selected entities as a scene that can be placed many times";
    const PARAMETERS: &'static [OperationParam] = &[
        ENTITY,
        WITH_SELECTION_PARAM,
        OperationParam::new::<String>("path", "The path of the new file in the asset folder")
            .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let entities = targets(world, args);
            let Some(first) = entities.first().copied() else {
                return OperationOutcome::Canceled;
            };
            let Some(path) = args.get::<String>("path") else {
                if is_unattended(world) {
                    return cancel_with(world, "The parameter `path` is missing");
                }
                let path = suggested_path(world, &entities);
                open_dialog(world, args.clone(), path);
                return OperationOutcome::Finished;
            };
            let name = label_of_all(world, &entities);
            let label = format!("Save {name} as Scene");
            let saved = try_edit(world, first, label, |world| {
                let entity = match *entities.as_slice() {
                    [entity] => entity,
                    _ => group(world, &entities, path)?,
                };
                save(world, entity, path)?;
                Ok(Some(entity))
            });
            match saved {
                Ok(placed) => reply_with(world, OperationOutcome::Finished, placed),
                Err(problem) => cancel_with(world, problem),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| cannot_save(world, args).is_none(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| cannot_save(world, args),
        ))
    }
}

fn cannot_save(world: &World, args: &OperationArgs) -> Option<String> {
    let targets = targets(world, args);
    let problem = if !world.contains_resource::<SceneFiles>() {
        NO_FILES
    } else if targets.is_empty() {
        active_scene(world).map_or(NO_OPEN_SCENE, |_| NO_ENTITY)
    } else if !targets
        .iter()
        .all(|entity| world.get::<InSceneList>(*entity).is_some())
    {
        "The root is the open scene already"
    } else {
        return locked_problem(world, &targets);
    };
    Some(problem.to_string())
}

/// A free path next to the open scene, with the name of the entity.
fn suggested_path(world: &World, entities: &[Entity]) -> String {
    let location = active_scene(world)
        .and_then(|scene| world.get::<EditorDocument>(scene))
        .map_or("", |document| &document.location);
    let folder = location
        .rsplit_once('/')
        .map_or_else(String::new, |(folder, _)| format!("{folder}/"));
    let name = match entities {
        [entity] => world.get::<SceneNode>(*entity).and_then(SceneNode::name),
        _ => None,
    };
    let mut stem = String::new();
    for letter in name.unwrap_or("group").chars() {
        let is_start = letter.is_ascii_uppercase() && !stem.is_empty() && !stem.ends_with('_');
        if is_start && !stem.ends_with(|last: char| last.is_ascii_uppercase()) {
            stem.push('_');
        }
        stem.push(letter);
    }
    let stem = stem.to_ascii_lowercase();
    let files = world.get_resource::<ProjectFiles>();
    let is_free = |path: &String| files.is_none_or(|files| !files.folder().join(path).exists());
    let mut paths = core::iter::once(format!("{folder}{stem}.bsn"))
        .chain((2..).map(|number| format!("{folder}{stem}_{number}.bsn")));
    paths.find(is_free).unwrap_or_default()
}

/// Puts `entities` below a new entity in the middle of them, as low as the lowest one.
fn group(world: &mut World, entities: &[Entity], path: &str) -> Result<Entity, String> {
    let first = entities[0];
    let place = scene_place(world, first).ok_or(NO_ENTITY)?;
    let parent = global_of(world, place.parent);
    let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for entity in entities {
        let Some(preview) = preview_of(world, *entity) else {
            continue;
        };
        if let Some((low, high)) = extent_of(world, preview) {
            (min, max) = (min.min(low), max.max(high));
        }
    }
    let middle = Vec3::new((min.x + max.x) / 2.0, min.y, (min.z + max.z) / 2.0);
    let local = parent.affine().inverse().transform_point3(middle);
    let local = match local.is_finite() {
        true => (local * ROUNDING).round() / ROUNDING,
        false => Vec3::ZERO,
    };
    let name = entity_name(path, "Group");
    let text = format!("#{name}\nTransform\nVisibility::Inherited");
    let group = paste_scene_text(world, &text, place).map_err(|error| error.to_string())?;
    let transform = TypeId::of::<Transform>();
    edit_component(world, group, transform, |value| {
        if let Some(value) = value.downcast_mut::<Transform>() {
            value.translation = local;
        }
    })
    .map_err(|error| error.to_string())?;

    let new_parent = parent.mul_transform(Transform::from_translation(local));
    for entity in entities {
        let Some(own) = preview_of(world, *entity)
            .and_then(|preview| world.get::<Transform>(preview))
            .copied()
        else {
            continue;
        };
        let old_place = scene_place(world, *entity).ok_or(NO_ENTITY)?;
        let moved = if old_place.parent == place.parent {
            own.with_translation(own.translation - local)
        } else {
            let old_parent = global_of(world, old_place.parent);
            let old = old_parent.mul_transform(own);
            let moved = old.reparented_to(&new_parent);
            let new = new_parent.mul_transform(moved).affine();
            let size = old.affine().matrix3.to_cols_array().map(f32::abs);
            let size = size.into_iter().fold(0.0, f32::max);
            if moved.is_finite() && !new.matrix3.abs_diff_eq(old.affine().matrix3, size * 1e-3) {
                let name = label_of(world, *entity);
                return Err(format!(
                    "{name} is turned below a parent that is stretched, and would get another shape"
                ));
            }
            moved
        };
        if !moved.is_finite() {
            return Err("The parent is scaled to nothing".to_string());
        }
        edit_component(world, *entity, transform, |value| {
            if let Some(value) = value.downcast_mut::<Transform>() {
                *value = moved;
            }
        })
        .map_err(|error| error.to_string())?;
    }
    let inside = place_inside(world, group)?;
    move_together(world, entities, inside)?;
    Ok(group)
}

fn global_of(world: &World, entity: Entity) -> GlobalTransform {
    let preview = preview_of(world, entity);
    let global = preview.and_then(|preview| world.get::<GlobalTransform>(preview));
    global.copied().unwrap_or_default()
}

/// Writes `entity` to a new file, and replaces it with that scene.
fn save(world: &mut World, entity: Entity, path: &str) -> Result<(), String> {
    let files = *world.get_resource::<SceneFiles>().ok_or(NO_FILES)?;
    let full = scene_path(path)?;
    let mut bsn = scene_bsn(world, entity).ok_or(NO_ENTITY)?;
    bsn.comments = Default::default();
    let copy = spawn_scene_entity(world, bsn);
    let text = text_without_place(world, copy);
    let bsn = scene_bsn(world, copy);
    let includes = included_scenes(world, copy);
    world.despawn(copy);
    let text = text?;
    let mut check = World::new();
    let read = open_scene(&mut check, &text).map_err(|error| error.to_string())?;
    if scene_bsn(&check, read) != bsn {
        return Err("It would not be the same scene when it is opened again".to_string());
    }
    if includes.contains(&full) {
        return Err(format!("The entities already use {full}"));
    }
    let path = (files.create)(world, &full, &text)?;

    let children = world.get::<Children>(entity).into_iter().flatten();
    let children = children.copied().collect::<Vec<_>>();
    for child in children {
        if world.get::<InSceneList>(child).is_some() {
            remove_scene_entity(world, child);
        }
    }
    let node = world.get::<SceneNode>(entity).ok_or(NO_ENTITY)?;
    let entries = node.entries.iter();
    let kept = entries.filter_map(|entry| placed_entry(world, &entry.node));
    let include = BsnEntry::CachedScene(BsnScene::Asset(StringLit(path)));
    let entries = core::iter::once(include)
        .chain(kept)
        .map(Commented::from)
        .collect();
    if let Some(mut node) = world.get_mut::<SceneNode>(entity) {
        node.0.node.entries = entries;
    }
    Ok(())
}

/// The path of a scene file with its extension, or why it cannot be one.
fn scene_path(path: &str) -> Result<String, String> {
    let parts = path.trim().split('/').filter(|part| *part != ".");
    let path = parts.collect::<Vec<_>>().join("/");
    let path = path.strip_suffix(".bsn").unwrap_or(&path);
    if path.rsplit('/').next().is_none_or(str::is_empty) {
        return Err("The file needs a name".to_string());
    }
    let full = format!("{path}.bsn");
    let is_plain = AssetPath::try_parse(&full)
        .is_ok_and(|path| path.label().is_none() && *path.source() == AssetSourceId::Default);
    match is_plain {
        true => Ok(full),
        false => Err(format!("{full} is not a path that a scene can use")),
    }
}

/// The text of the scene, whose root stands at the origin.
fn text_without_place(world: &mut World, root: Entity) -> Result<String, String> {
    let transform = SceneComponent::Own(TypeId::of::<Transform>());
    for field in ["translation", "rotation"] {
        let _ = reset_included_field(world, root, &transform, field);
    }
    let text = scene_text(world, root).ok_or(NO_ENTITY)?;
    text.map_err(|error| error.to_string())
}

/// What stays of an entry where a scene is placed: the name and the place.
fn placed_entry(world: &World, entry: &BsnEntry) -> Option<BsnEntry> {
    match entry {
        BsnEntry::Name(_) => Some(entry.clone()),
        BsnEntry::FromTemplatePatch(patch) => {
            let transform = SceneComponent::Own(TypeId::of::<Transform>());
            if component_of(world, patch) != Some(transform) {
                return None;
            }
            let mut patch = patch.clone();
            let BsnFields::NamedFields(fields) = &mut patch.fields else {
                return None;
            };
            fields.retain(|field| matches!(&*field.name, "translation" | "rotation"));
            (!fields.is_empty()).then_some(BsnEntry::FromTemplatePatch(patch))
        }
        _ => None,
    }
}

/// The dialog that asks for the path, with the arguments of the operation it then runs.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct SaveDialog(OperationArgs);

/// The text input of the dialog, with the path it starts with.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct PathInput(String);

#[derive(Component, Clone, Debug, Default)]
struct SaveProblem;

fn open_dialog(world: &mut World, args: OperationArgs, path: String) {
    let mut dialogs = world.query_filtered::<(), With<SaveDialog>>();
    if dialogs.iter(world).next().is_some() {
        return;
    }
    if let Some(dialog) = open_editor_dialog(world, save_dialog(path)) {
        world.entity_mut(dialog).insert(SaveDialog(args));
    }
}

fn save_dialog(path: String) -> impl Scene {
    bsn! {
        @FeathersDialog {
            @width: px(460),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Save as Scene")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(8),
                }
                Children [
                    @label("The path of the new scene in the asset folder")
                    --
                    @FeathersTextInputContainer
                    Children [
                        @FeathersTextInput
                        PathInput({path})
                        on(|mut key: On<FocusedInput<KeyboardInput>>, mut commands: Commands| {
                            let is_enter =
                                matches!(key.input.key_code, KeyCode::Enter | KeyCode::NumpadEnter);
                            if is_enter && key.input.state == ButtonState::Pressed {
                                key.propagate(false);
                                commands.queue(accept);
                            }
                        })
                    ]
                    --
                    @label("")
                    SaveProblem
                ]
                --
                @FeathersDialogFooter Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Cancel") },
                    }
                    on(|activate: On<Activate>, mut commands: Commands| {
                        commands.trigger(RequestClose { source: activate.event_target() });
                    })
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Save") },
                        @variant: ButtonVariant::Primary,
                    }
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(accept);
                    })
                ]
            }
        }
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

pub(super) fn fill_input(
    mut inputs: Query<(Entity, &PathInput, &mut EditableText), Added<PathInput>>,
    mut focus: ResMut<InputFocus>,
) {
    for (entity, path, mut text) in &mut inputs {
        text.queue_edit(TextEdit::Insert(path.0.as_str().into()));
        text.queue_edit(TextEdit::SelectAll);
        focus.set(entity, FocusCause::Navigated);
    }
}

pub(crate) fn accept(world: &mut World) {
    let mut inputs = world.query_filtered::<&EditableText, With<PathInput>>();
    let mut dialogs = world.query::<(Entity, &SaveDialog)>();
    let path = inputs.iter(world).next().map(EditableText::value);
    let (Some(path), Some((dialog, args))) = (path, dialogs.iter(world).next()) else {
        return;
    };
    let args = args
        .0
        .clone()
        .with("path", path.to_string().trim().to_string());
    let problem = match world.run_operation_for_reply(SaveAsScene::ID, args) {
        Ok((OperationOutcome::Canceled, reply)) => reply.problem.unwrap_or_default(),
        Ok(_) => {
            world.despawn(dialog);
            return;
        }
        Err(error) => error.to_string(),
    };
    let mut problems = world.query_filtered::<&mut Text, With<SaveProblem>>();
    for mut text in problems.iter_mut(world) {
        text.0.clone_from(&problem);
    }
}
