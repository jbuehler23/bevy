use alloc::{
    format,
    string::{String, ToString},
};

use bevy_app::App;
use bevy_clipboard::Clipboard;
use bevy_ecs::prelude::*;
use bevy_gizmos::transform_gizmo::TransformGizmoState;
use bevy_input::keyboard::KeyCode;
use bevy_inspector::{
    entity_tree::{TreeReveal, ENTITY_CONTEXT_MENU},
    overlay::InspectorOverlay,
    row_drag::{DraggableEntityRows, EntityRowDropped, EntityRowPlace},
    InspectableEntity, InspectorSelection, InspectorSource,
};
use bevy_log::warn;
use bevy_operations::{
    keys::{KeyBinding, KeyChord, OperationKeymapAppExt},
    menu::OperationContextMenuAppExt,
    prelude::*,
};
use bevy_scene_document::{
    children_list, duplicate_scene_entity, edit_scene, entities_in_list, move_scene_entity,
    paste_scene_text, redo_scene_edit, remove_empty_list, remove_scene_entity, rename_scene_entity,
    scene_place, scene_root, scene_text, undo_scene_edit, SceneEdit, SceneHistory, SceneNode,
    ScenePlace, SceneTravel,
};

use super::{active_scene, rename::open_rename_dialog};
use crate::{EditorMenuAppExt, EditorMenuEntry, EditorMenus, EditorPlugin, ScenePaneMenus};

pub(crate) const NO_OPEN_SCENE: &str = "No scene is open";
const NO_ENTITY: &str = "No entity of the scene is selected";
const EMPTY_ENTITY: &str = "#Entity\nTransform\nVisibility::Inherited";

pub(super) fn add_scene_operations(app: &mut App) {
    app.insert_resource(DraggableEntityRows)
        .add_observer(move_dropped_row)
        .register_operation::<UndoSceneEdit>()
        .register_operation::<RedoSceneEdit>()
        .register_operation::<AddEntity>()
        .register_operation::<RenameEntity>()
        .register_operation::<DuplicateEntity>()
        .register_operation::<DeleteEntity>()
        .register_operation::<MoveEntity>()
        .register_operation::<CopyEntity>()
        .register_operation::<PasteEntity>();

    let ctrl = |key| KeyChord::character(key).with_ctrl();
    for binding in [
        KeyBinding::of::<UndoSceneEdit>(ctrl('z')),
        KeyBinding::of::<RedoSceneEdit>(ctrl('z').with_shift()),
        KeyBinding::of::<AddEntity>(ctrl('n').with_shift()),
        KeyBinding::of::<RenameEntity>(KeyChord::code(KeyCode::F2)),
        KeyBinding::of::<DuplicateEntity>(ctrl('d')),
        KeyBinding::of::<DeleteEntity>(KeyChord::code(KeyCode::Delete)),
        KeyBinding::of::<CopyEntity>(ctrl('c')),
        KeyBinding::of::<PasteEntity>(ctrl('v')),
    ] {
        app.add_key_binding(binding.in_context(EditorPlugin::KEY_CONTEXT));
    }

    let add = EditorMenuEntry::operation::<AddEntity>;
    let entries = [
        EditorMenuEntry::operation::<RenameEntity>(),
        EditorMenuEntry::operation::<DuplicateEntity>(),
        EditorMenuEntry::Separator,
        EditorMenuEntry::operation::<CopyEntity>(),
        EditorMenuEntry::operation::<PasteEntity>(),
        EditorMenuEntry::Separator,
        EditorMenuEntry::operation::<DeleteEntity>(),
    ];
    app.add_editor_menu_entry(
        EditorMenus::EDIT,
        EditorMenuEntry::operation::<UndoSceneEdit>(),
    )
    .add_editor_menu_entry(
        EditorMenus::EDIT,
        EditorMenuEntry::operation::<RedoSceneEdit>(),
    )
    .add_scene_pane_menu_entry(ScenePaneMenus::ADD, add())
    .add_context_menu_entry(ENTITY_CONTEXT_MENU, add());
    for entry in entries {
        app.add_scene_pane_menu_entry(ScenePaneMenus::ENTITY, entry.clone())
            .add_context_menu_entry(ENTITY_CONTEXT_MENU, entry);
    }
}

pub(super) fn selected(selection: &InspectorSelection) -> Option<Entity> {
    let selection = selection.0.as_ref()?;
    (selection.source == InspectorSource::Local).then_some(selection.entity)
}

fn selected_in(world: &World) -> Option<Entity> {
    selected(world.get_resource::<InspectorSelection>()?)
}

/// The entity in the argument `entity`, or else the selected one, if it is in an open scene.
pub(super) fn target(world: &World, args: &OperationArgs) -> Option<Entity> {
    let entity = args.get::<Entity>("entity").copied();
    let entity = entity.or_else(|| selected_in(world))?;
    scene_root(world, entity).map(|_| entity)
}

pub(super) fn select(world: &mut World, entity: Option<Entity>) {
    let selection = entity.map(|entity| InspectableEntity::new(entity, InspectorSource::Local));
    let mut current = world.resource_mut::<InspectorSelection>();
    if current.0 != selection {
        current.0 = selection;
    }
    if let Some(mut reveal) = world.get_resource_mut::<TreeReveal>() {
        reveal.0 = entity;
    }
}

pub(super) fn label_of(world: &World, entity: Entity) -> String {
    let node = world.get::<SceneNode>(entity);
    node.map(SceneNode::label).unwrap_or_default()
}

/// Makes `change` one step and selects the entity it returns.
pub(super) fn edit(
    world: &mut World,
    entity: Entity,
    label: String,
    change: impl FnOnce(&mut World) -> Result<Option<Entity>, String>,
) -> OperationOutcome {
    match try_edit(world, entity, label.clone(), change) {
        Ok(()) => OperationOutcome::Finished,
        Err(error) => {
            warn!("{label} failed: {error}");
            OperationOutcome::Canceled
        }
    }
}

/// Like [`edit`], but returns why the change was taken back.
pub(crate) fn try_edit(
    world: &mut World,
    entity: Entity,
    label: String,
    change: impl FnOnce(&mut World) -> Result<Option<Entity>, String>,
) -> Result<(), String> {
    edit_scene(world, entity, SceneEdit::new(label), |world| {
        let changed = change(world)?;
        select(world, changed);
        Ok(())
    })
}

pub(super) fn with_target() -> AvailabilitySystem {
    AvailabilitySystem::new(|InRef(args): InRef<OperationArgs>, world: &World| {
        target(world, args).is_some()
    })
}

pub(super) fn no_target() -> ReasonSystem {
    ReasonSystem::new(|_: InRef<OperationArgs>, world: &World| {
        let reason = active_scene(world).map_or(NO_OPEN_SCENE, |_| NO_ENTITY);
        Some(reason.to_string())
    })
}

/// For what can be done with all entities of a scene but its root.
fn with_placed_target() -> AvailabilitySystem {
    AvailabilitySystem::new(|InRef(args): InRef<OperationArgs>, world: &World| {
        target(world, args).is_some_and(|entity| scene_place(world, entity).is_some())
    })
}

fn no_placed_target(root_reason: &'static str) -> ReasonSystem {
    ReasonSystem::new(move |InRef(args): InRef<OperationArgs>, world: &World| {
        let reason = match (active_scene(world), target(world, args)) {
            (None, _) => NO_OPEN_SCENE,
            (_, None) => NO_ENTITY,
            _ => root_reason,
        };
        Some(reason.to_string())
    })
}

fn with_scene() -> AvailabilitySystem {
    AvailabilitySystem::new(|_: InRef<OperationArgs>, world: &World| active_scene(world).is_some())
}

fn no_scene() -> ReasonSystem {
    ReasonSystem::new(|_: InRef<OperationArgs>| Some(NO_OPEN_SCENE.to_string()))
}

pub(super) const ENTITY: OperationParam = OperationParam::new::<Entity>(
    "entity",
    "The entity of the scene. The selected one if it is left out",
)
.optional();

/// Takes back the last step of the open scene, see [`SceneHistory`].
///
/// Its label names the step.
pub struct UndoSceneEdit;

impl Operation for UndoSceneEdit {
    const ID: &'static str = "scene.undo";
    const LABEL: &'static str = "Undo";
    const DESCRIPTION: &'static str = "Takes back the last change to the scene";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            travel(world, undo_scene_edit)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(can_travel(SceneHistory::undo_label))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(cannot_travel("There is nothing to undo"))
    }
}

/// Makes the last step that was undone again, see [`SceneHistory`].
///
/// Its label names the step.
pub struct RedoSceneEdit;

impl Operation for RedoSceneEdit {
    const ID: &'static str = "scene.redo";
    const LABEL: &'static str = "Redo";
    const DESCRIPTION: &'static str = "Makes the last change that was undone again";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            travel(world, redo_scene_edit)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(can_travel(SceneHistory::redo_label))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(cannot_travel("There is nothing to redo"))
    }
}

fn is_dragging(world: &World) -> bool {
    let gizmo = world.get_resource::<TransformGizmoState>();
    gizmo.is_some_and(|gizmo| gizmo.active)
}

fn can_travel(label: fn(&SceneHistory) -> Option<&str>) -> AvailabilitySystem {
    AvailabilitySystem::new(move |_: InRef<OperationArgs>, world: &World| {
        let history = active_scene(world).and_then(|root| world.get::<SceneHistory>(root));
        !is_dragging(world) && history.and_then(label).is_some()
    })
}

fn cannot_travel(no_step: &'static str) -> ReasonSystem {
    ReasonSystem::new(move |_: InRef<OperationArgs>, world: &World| {
        let reason = match active_scene(world) {
            None => NO_OPEN_SCENE,
            Some(_) if is_dragging(world) => "The handles are being dragged",
            Some(_) => no_step,
        };
        Some(reason.to_string())
    })
}

fn travel(
    world: &mut World,
    travel: fn(&mut World, Entity) -> Option<SceneTravel>,
) -> OperationOutcome {
    let Some((root, travelled)) =
        active_scene(world).and_then(|root| Some((root, travel(world, root)?)))
    else {
        return OperationOutcome::Canceled;
    };
    let is_in_scene = |entity: &Entity| scene_root(world, *entity) == Some(root);
    let changed = match &travelled.selected {
        Some(_) => None,
        None => travelled.changed.first().copied(),
    };
    let entity = travelled
        .selected
        .into_iter()
        .flatten()
        .find(is_in_scene)
        .or_else(|| selected_in(world).filter(is_in_scene))
        .or(changed);
    select(world, entity);
    OperationOutcome::Finished
}

/// Shows the names of the steps that would be undone and redone as the labels of the operations, and
/// takes the selection from an entity that is no longer in the scene.
pub(super) fn follow_history(
    world: &World,
    operations: Res<Operations>,
    mut shown: Local<Option<[String; 2]>>,
    mut commands: Commands,
) {
    let history = active_scene(world).and_then(|root| world.get::<SceneHistory>(root));
    let label = |name: &str, step: Option<&str>| match step {
        Some(step) => format!("{name} {step}"),
        None => name.to_string(),
    };
    let labels = [
        label(
            UndoSceneEdit::LABEL,
            history.and_then(SceneHistory::undo_label),
        ),
        label(
            RedoSceneEdit::LABEL,
            history.and_then(SceneHistory::redo_label),
        ),
    ];
    if operations.is_changed() || shown.as_ref() != Some(&labels) {
        *shown = Some(labels.clone());
        let [undo, redo] = labels;
        let is_shown = [(UndoSceneEdit::ID, &undo), (RedoSceneEdit::ID, &redo)]
            .into_iter()
            .all(|(id, label)| {
                operations
                    .get(id)
                    .is_none_or(|operation| operation.label() == label)
            });
        if !is_shown {
            commands.queue(move |world: &mut World| {
                let mut operations = world.resource_mut::<Operations>();
                operations.set_label(UndoSceneEdit::ID, undo);
                operations.set_label(RedoSceneEdit::ID, redo);
            });
        }
    }
    if let Some(entity) = selected_in(world)
        && world.get::<SceneNode>(entity).is_some()
        && scene_root(world, entity).is_none()
    {
        commands.queue(|world: &mut World| select(world, None));
    }
}

/// Adds an entity below another one, or below the root of the scene if none is given or selected, and
/// selects it.
pub struct AddEntity;

impl Operation for AddEntity {
    const ID: &'static str = "scene.entity.add";
    const LABEL: &'static str = "Add Empty Entity";
    const DESCRIPTION: &'static str = "Adds an entity below the selected one";
    const PARAMETERS: &'static [OperationParam] = &[
        OperationParam::new::<Entity>(
            "entity",
            "The entity to add it to. The selected one if it is left out",
        )
        .optional(),
        OperationParam::with_default::<String>(
            "scene",
            "The new entity as the text of a scene",
            &|| String::from(EMPTY_ENTITY),
        ),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(parent) = target(world, args).or_else(|| active_scene(world)) else {
                return OperationOutcome::Canceled;
            };
            let scene = args.required::<String>("scene");
            let label = format!("Add to {}", label_of(world, parent));
            edit(world, parent, label, |world| {
                let place = place_inside(world, parent)?;
                let added = paste_scene_text(world, scene, place);
                added.map(Some).map_err(|error| error.to_string())
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_scene())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_scene())
    }
}

/// The end of the children of `parent`.
fn place_inside(world: &mut World, parent: Entity) -> Result<ScenePlace, String> {
    let list = children_list(world, parent).ok_or(NO_ENTITY)?;
    Ok(ScenePlace {
        parent,
        list,
        index: usize::MAX,
    })
}

/// Gives an entity of the scene the name in the argument `name`, or asks for one without it.
pub struct RenameEntity;

impl Operation for RenameEntity {
    const ID: &'static str = "scene.entity.rename";
    const LABEL: &'static str = "Rename...";
    const DESCRIPTION: &'static str = "Gives the selected entity another name";
    const PARAMETERS: &'static [OperationParam] = &[
        ENTITY,
        OperationParam::new::<String>("name", "The new name").optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(entity) = target(world, args) else {
                return OperationOutcome::Canceled;
            };
            let old = label_of(world, entity);
            let Some(name) = args.get::<String>("name") else {
                let mut overlays = world.query_filtered::<Entity, With<InspectorOverlay>>();
                let Some(overlay) = overlays.iter(world).next() else {
                    return OperationOutcome::Canceled;
                };
                open_rename_dialog(world, overlay, entity, old);
                return OperationOutcome::Finished;
            };
            edit(world, entity, format!("Rename {old}"), |world| {
                rename_scene_entity(world, entity, name).map_err(|error| error.to_string())?;
                Ok(Some(entity))
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_target())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_target())
    }
}

/// Copies an entity of the scene with everything below it, places the copy behind it and selects it.
pub struct DuplicateEntity;

impl Operation for DuplicateEntity {
    const ID: &'static str = "scene.entity.duplicate";
    const LABEL: &'static str = "Duplicate";
    const DESCRIPTION: &'static str = "Adds a copy behind the selected entity";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(entity) = target(world, args) else {
                return OperationOutcome::Canceled;
            };
            let label = format!("Duplicate {}", label_of(world, entity));
            edit(world, entity, label, |world| {
                let copy = duplicate_scene_entity(world, entity);
                copy.map(Some).ok_or_else(|| NO_ENTITY.to_string())
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_placed_target())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_placed_target("The root of a scene cannot be duplicated"))
    }
}

/// Deletes an entity of the scene with everything below it.
pub struct DeleteEntity;

impl Operation for DeleteEntity {
    const ID: &'static str = "scene.entity.delete";
    const LABEL: &'static str = "Delete";
    const DESCRIPTION: &'static str = "Deletes the selected entity and everything below it";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(entity) = target(world, args) else {
                return OperationOutcome::Canceled;
            };
            let label = format!("Delete {}", label_of(world, entity));
            edit(world, entity, label, |world| {
                remove_scene_entity(world, entity).ok_or(NO_ENTITY)?;
                Ok(selected_in(world).filter(|entity| scene_root(world, *entity).is_some()))
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_placed_target())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_placed_target("The root of a scene cannot be deleted"))
    }
}

/// Moves an entity of the scene, with everything below it, below another one. Its [`Transform`] stays
/// as it is written, so it follows its new parent.
///
/// [`Transform`]: bevy_transform::components::Transform
pub struct MoveEntity;

impl Operation for MoveEntity {
    const ID: &'static str = "scene.entity.move";
    const LABEL: &'static str = "Move to Parent";
    const DESCRIPTION: &'static str = "Moves the selected entity below another one";
    const PARAMETERS: &'static [OperationParam] = &[
        ENTITY,
        OperationParam::new::<Entity>("parent", "The new parent"),
        OperationParam::new::<usize>(
            "list",
            "The scene list of the parent. Its children if it is left out",
        )
        .optional(),
        OperationParam::new::<usize>(
            "index",
            "The position in the list afterwards. The end if it is left out",
        )
        .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(entity) = target(world, args) else {
                return OperationOutcome::Canceled;
            };
            let parent = *args.required::<Entity>("parent");
            let label = format!("Move {}", label_of(world, entity));
            edit(world, entity, label, |world| {
                if scene_root(world, parent) != scene_root(world, entity) {
                    return Err("The new parent is not in the same scene".to_string());
                }
                let mut place = match args.get::<usize>("list") {
                    Some(list) => ScenePlace {
                        parent,
                        list: *list,
                        index: usize::MAX,
                    },
                    None => place_inside(world, parent)?,
                };
                if let Some(index) = args.get::<usize>("index") {
                    place.index = *index;
                }
                let old = scene_place(world, entity).ok_or(NO_ENTITY)?;
                move_scene_entity(world, entity, place).map_err(|error| error.to_string())?;
                remove_empty_list(world, old.parent, old.list);
                Ok(Some(entity))
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_placed_target())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_placed_target("The root of a scene cannot be moved"))
    }
}

fn move_dropped_row(drop: On<EntityRowDropped>, world: &World, mut commands: Commands) {
    let args = OperationArgs::new().with("entity", drop.dragged);
    let place = match drop.place {
        EntityRowPlace::Inside => None,
        EntityRowPlace::Before | EntityRowPlace::After => scene_place(world, drop.target),
    };
    let args = match place {
        Some(ScenePlace { parent, list, .. }) => {
            let others = entities_in_list(world, parent, list)
                .into_iter()
                .filter(|entity| *entity != drop.dragged);
            let before = others.take_while(|entity| *entity != drop.target).count();
            let index = before + usize::from(drop.place == EntityRowPlace::After);
            args.with("parent", parent)
                .with("list", list)
                .with("index", index)
        }
        None => args.with("parent", drop.target),
    };
    commands.run_operation_with::<MoveEntity>(args);
}

/// Copies an entity of the scene with everything below it to the clipboard, as the text of a scene.
pub struct CopyEntity;

impl Operation for CopyEntity {
    const ID: &'static str = "scene.entity.copy";
    const LABEL: &'static str = "Copy";
    const DESCRIPTION: &'static str = "Copies the selected entity as the text of a scene";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let text = target(world, args).and_then(|entity| scene_text(world, entity)?.ok());
            let clipboard = world.get_resource_mut::<Clipboard>();
            let (Some(text), Some(mut clipboard)) = (text, clipboard) else {
                return OperationOutcome::Canceled;
            };
            match clipboard.set_text(text) {
                Ok(()) => OperationOutcome::Finished,
                Err(error) => {
                    warn!("The entity was not copied: {error}");
                    OperationOutcome::Canceled
                }
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_target())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_target())
    }
}

/// Adds the entity that is written in the clipboard or in the argument `text` behind the given or
/// selected entity, or at the end below the root of the scene.
pub struct PasteEntity;

impl Operation for PasteEntity {
    const ID: &'static str = "scene.entity.paste";
    const LABEL: &'static str = "Paste";
    const DESCRIPTION: &'static str = "Adds the copied entity behind the selected one";
    const PARAMETERS: &'static [OperationParam] = &[
        OperationParam::new::<Entity>(
            "entity",
            "The entity to place it behind. The selected one if it is left out",
        )
        .optional(),
        OperationParam::new::<String>(
            "text",
            "The entity as the text of a scene. The clipboard if it is left out",
        )
        .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(target) = target(world, args).or_else(|| active_scene(world)) else {
                return OperationOutcome::Canceled;
            };
            let text = args.get::<String>("text").cloned();
            let text = text.or_else(|| {
                let mut clipboard = world.get_resource_mut::<Clipboard>()?;
                clipboard.fetch_text().poll_result()?.ok()
            });
            edit(world, target, "Paste".to_string(), |world| {
                let text = text.ok_or("There is no text in the clipboard")?;
                let place = match scene_place(world, target) {
                    Some(place) => ScenePlace {
                        index: place.index + 1,
                        ..place
                    },
                    None => place_inside(world, target)?,
                };
                let pasted = paste_scene_text(world, &text, place);
                pasted.map(Some).map_err(|error| error.to_string())
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_scene())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_scene())
    }
}
