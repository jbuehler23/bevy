use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::App;
use bevy_bsn::types::{Bsn, BsnEntry, BsnRoot, BsnSceneList, BsnSceneListItems};
use bevy_clipboard::Clipboard;
use bevy_ecs::{entity::EntityHashSet, prelude::*};
use bevy_gizmos::transform_gizmo::TransformGizmoState;
use bevy_input::keyboard::KeyCode;
use bevy_input_focus::InputFocus;
use bevy_inspector::{
    details_panel::InspectorField,
    entity_tree::{TreeReveal, ENTITY_CONTEXT_MENU},
    overlay::InspectorOverlay,
    row_drag::{DraggableEntityRows, EntityRowDropped, EntityRowPlace},
    InspectableEntity, InspectorAlsoSelected, InspectorSelection, InspectorSource,
};
use bevy_log::warn;
use bevy_operations::{
    keys::{KeyBinding, KeyChord, OperationKeymapAppExt},
    menu::OperationContextMenuAppExt,
    palette::{OperationPaletteAppExt, PaletteEntry},
    prelude::*,
};
use bevy_picking::events::PointerState;
use bevy_scene_document::{
    children_list, duplicate_scene_entities, edit_scene, entities_in_list, move_scene_entity,
    paste_scene_text, redo_scene_edit, remove_empty_list, remove_scene_entity, rename_scene_entity,
    scene_bsn, scene_place, scene_root, scene_text, spawn_scene_text, undo_scene_edit,
    AssetDocument, InSceneList, SceneEdit, SceneHistory, SceneNode, ScenePlace,
};

use bevy_ui_widgets::{MenuPopup, ModalDialog, TextInput};

use super::{
    active_scene,
    drag::write_handle_drag,
    hidden_scene_problem,
    marks::{locked_problem, with_ancestors},
    placed::travel_file,
    rename::open_rename_dialog,
};
use crate::{
    cancel_with, is_unattended, place_ahead, EditorDocument, EditorDocuments, EditorMenuAppExt,
    EditorMenuEntry, EditorMenus, EditorPlugin, EditorSceneAppExt, ScenePaneMenus,
};

pub(crate) const NO_OPEN_SCENE: &str = "No scene is open";
pub(super) const NO_ENTITY: &str = "No entity of the scene is selected";
const EMPTY_ENTITY: &str = "#Entity\nTransform\nVisibility::Inherited";

const CAMERA: (&str, &str) = ("Camera", "#Camera\nCamera3d\nTransform");
/// The lights with a direction shine down at an angle.
const LIGHTS: [(&str, &str); 4] = [
    (
        "Directional Light",
        "#DirectionalLight\nDirectionalLight\n\
         Transform { rotation: Quat { x: -0.3826834, w: 0.9238795 } }",
    ),
    ("Point Light", "#PointLight\nPointLight\nTransform"),
    (
        "Spot Light",
        "#SpotLight\nSpotLight\n\
         Transform { rotation: Quat { x: -0.3826834, w: 0.9238795 } }",
    ),
    (
        "Rect Light",
        "#RectLight\nRectLight\n\
         Transform { rotation: Quat { x: -0.3826834, w: 0.9238795 } }",
    ),
];

/// The shapes are about a meter in size and light gray. A plane is larger, as it is mostly a ground.
const SHAPES: [(&str, &str); 7] = [
    (
        "Cuboid",
        "Cuboid { half_size: Vec3 { x: 0.5, y: 0.5, z: 0.5 } }",
    ),
    ("Sphere", "Sphere { radius: 0.5 }"),
    ("Plane", "Plane3d { half_size: Vec2 { x: 5.0, y: 5.0 } }"),
    ("Cylinder", "Cylinder { radius: 0.5, half_height: 0.5 }"),
    ("Capsule", "Capsule3d { radius: 0.5, half_length: 0.5 }"),
    ("Cone", "Cone { radius: 0.5, height: 1.0 }"),
    ("Torus", "Torus { minor_radius: 0.25, major_radius: 0.75 }"),
];

/// The label of a shape and the text of an entity with it.
fn shape((label, shape): (&'static str, &str)) -> (&'static str, String) {
    let text = format!(
        "#{label}\nMesh3d(asset_value({shape}))\n\
         MeshMaterial3d<StandardMaterial>(asset_value(StandardMaterial {{ \
         base_color: Color::Srgba(Srgba {{ red: 0.8, green: 0.8, blue: 0.8, alpha: 1.0 }}) }}))\n\
         Transform"
    );
    (label, text)
}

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
        .register_operation::<PasteEntity>()
        .register_operation::<SelectEntities>()
        .register_operation::<SelectSiblings>()
        .register_operation::<ClearSelection>()
        .add_scene_edit_operation::<AddEntity>()
        .add_scene_edit_operation::<RenameEntity>()
        .add_scene_edit_operation::<DuplicateEntity>()
        .add_scene_edit_operation::<DeleteEntity>()
        .add_scene_edit_operation::<MoveEntity>()
        .add_scene_edit_operation::<CopyEntity>()
        .add_scene_edit_operation::<PasteEntity>()
        .add_scene_edit_operation::<SelectEntities>()
        .add_scene_edit_operation::<SelectSiblings>();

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
        KeyBinding::of::<SelectSiblings>(ctrl('a')),
        KeyBinding::of::<ClearSelection>(KeyChord::code(KeyCode::Escape)),
    ] {
        app.add_key_binding(binding.in_context(EditorPlugin::KEY_CONTEXT));
    }

    let entries = |args: fn() -> OperationArgs| {
        [
            EditorMenuEntry::operation::<RenameEntity>(),
            EditorMenuEntry::operation::<DuplicateEntity>().with_args(args()),
            EditorMenuEntry::Separator,
            EditorMenuEntry::operation::<CopyEntity>().with_args(args()),
            EditorMenuEntry::operation::<PasteEntity>(),
            EditorMenuEntry::Separator,
            EditorMenuEntry::operation::<DeleteEntity>().with_args(args()),
        ]
    };
    app.add_editor_menu_entry(
        EditorMenus::EDIT,
        EditorMenuEntry::operation::<UndoSceneEdit>(),
    )
    .add_editor_menu_entry(
        EditorMenus::EDIT,
        EditorMenuEntry::operation::<RedoSceneEdit>(),
    )
    .add_scene_pane_menu_entry(
        ScenePaneMenus::ADD,
        EditorMenuEntry::operation::<AddEntity>(),
    )
    .add_scene_pane_menu_entry(ScenePaneMenus::ADD, add_entry(CAMERA))
    .add_scene_pane_menu_entry(
        ScenePaneMenus::ADD,
        EditorMenuEntry::submenu("Shapes", SHAPES.map(|entry| add_entry(shape(entry)))),
    )
    .add_scene_pane_menu_entry(
        ScenePaneMenus::ADD,
        EditorMenuEntry::submenu("Light", LIGHTS.map(add_entry)),
    )
    .add_scene_pane_menu_entry(
        ScenePaneMenus::SELECT,
        EditorMenuEntry::operation::<SelectSiblings>(),
    )
    .add_scene_pane_menu_entry(
        ScenePaneMenus::SELECT,
        EditorMenuEntry::operation::<ClearSelection>(),
    )
    .add_context_menu_entry(
        ENTITY_CONTEXT_MENU,
        EditorMenuEntry::operation::<AddEntity>(),
    );
    let shapes = SHAPES.map(shape);
    let others = LIGHTS.into_iter().chain([CAMERA]);
    let others = others.map(|(label, scene)| (label, scene.to_string()));
    for (label, scene) in shapes.into_iter().chain(others) {
        app.add_palette_entry(
            PaletteEntry::of::<AddEntity>(format!("Add {label}")).with_args(AddEntity::args(scene)),
        );
    }
    for entry in entries(OperationArgs::new) {
        app.add_scene_pane_menu_entry(ScenePaneMenus::ENTITY, entry);
    }
    for entry in entries(whole_selection) {
        app.add_context_menu_entry(ENTITY_CONTEXT_MENU, entry);
    }
}

fn add_entry((label, scene): (&str, impl Into<String>)) -> EditorMenuEntry {
    EditorMenuEntry::operation::<AddEntity>()
        .with_args(AddEntity::args(scene))
        .with_label(label)
}

/// The arguments for an entity that stands for all selected ones if it is one of them.
pub(crate) fn whole_selection() -> OperationArgs {
    OperationArgs::new().with(WITH_SELECTION, true)
}

pub(crate) fn selected(selection: &InspectorSelection) -> Option<Entity> {
    let selection = selection.0.as_ref()?;
    (selection.source == InspectorSource::Local).then_some(selection.entity)
}

fn selected_in(world: &World) -> Option<Entity> {
    selected(world.get_resource::<InspectorSelection>()?)
}

/// All selected entities in the order they were chosen, the primary one last.
pub(crate) fn selected_entities(world: &World) -> impl Iterator<Item = Entity> + '_ {
    let selection = world.get_resource::<InspectorSelection>();
    let also = world.get_resource::<InspectorAlsoSelected>();
    also.zip(selection)
        .into_iter()
        .flat_map(|(also, selection)| also.all(selection))
        .filter(|selected| selected.source == InspectorSource::Local)
        .map(|selected| selected.entity)
}

/// The entity in the argument `entity`, or else the selected one, if it is in an open scene.
pub(crate) fn target(world: &World, args: &OperationArgs) -> Option<Entity> {
    let entity = args.get::<Entity>("entity").copied();
    let entity = entity.or_else(|| selected_in(world))?;
    scene_root(world, entity).map(|_| entity)
}

/// The entities an operation is for: the one in the argument `entity`, or else those that are
/// selected in the scene of the primary one. They are in the order of the scene, without the ones
/// below another one of them.
pub(super) fn targets(world: &World, args: &OperationArgs) -> Vec<Entity> {
    let Some(entity) = target(world, args) else {
        return Vec::new();
    };
    let selected = selected_entities(world).collect::<Vec<_>>();
    let is_alone = args.get::<Entity>("entity").is_some()
        && !(args.get::<bool>(WITH_SELECTION) == Some(&true) && selected.contains(&entity));
    if is_alone || selected.len() == 1 {
        return Vec::from([entity]);
    }
    let selected = selected.into_iter().collect::<EntityHashSet>();
    let mut found = Vec::new();
    let mut open = Vec::from_iter(scene_root(world, entity));
    while let Some(entity) = open.pop() {
        if selected.contains(&entity) {
            found.push(entity);
        } else {
            open.extend(placed_below(world, entity).into_iter().rev());
        }
    }
    found
}

/// The entities whose components an operation changes: the [`target`], or with the argument
/// `with_selection` all that are selected in its scene if it is one of them. The primary one is last.
pub(crate) fn changed_entities(world: &World, args: &OperationArgs) -> Vec<Entity> {
    let Some(entity) = target(world, args) else {
        return Vec::new();
    };
    let selected = selected_entities(world).collect::<Vec<_>>();
    if args.get::<bool>(WITH_SELECTION) != Some(&true) || !selected.contains(&entity) {
        return Vec::from([entity]);
    }
    in_scene_of(world, entity, selected)
}

/// Those of `entities` that are in the same scene as `entity`.
pub(super) fn in_scene_of(
    world: &World,
    entity: Entity,
    entities: impl IntoIterator<Item = Entity>,
) -> Vec<Entity> {
    let root = scene_root(world, entity);
    let mut entities = entities.into_iter().collect::<Vec<_>>();
    entities.retain(|entity| scene_root(world, *entity) == root);
    entities
}

/// Calls `change` for each of `entities`. One for which it fails stays as it is. If it fails for all of
/// them, this returns why it did for the last one.
pub(crate) fn change_each<T>(
    world: &mut World,
    entities: impl IntoIterator<Item = (Entity, T)>,
    mut change: impl FnMut(&mut World, Entity, T) -> Result<(), String>,
) -> Result<(), String> {
    let mut is_changed = false;
    let mut problem = None;
    for (entity, value) in entities {
        let before = world.get::<SceneNode>(entity).cloned();
        match change(world, entity, value) {
            Ok(()) => is_changed = true,
            Err(error) => {
                problem = Some(error);
                if let Some(before) = before
                    && let Some(mut node) = world.get_mut::<SceneNode>(entity)
                {
                    node.set_if_neq(before);
                }
            }
        }
    }
    match problem {
        Some(problem) if !is_changed => Err(problem),
        _ => Ok(()),
    }
}

/// The entities of the scene directly below `parent`, in the order they are written.
pub(super) fn placed_below(world: &World, parent: Entity) -> Vec<Entity> {
    let mut below = world
        .get::<Children>(parent)
        .into_iter()
        .flatten()
        .filter_map(|child| Some((world.get::<InSceneList>(*child)?.0, *child)))
        .collect::<Vec<_>>();
    below.sort_by_key(|(list, _)| *list);
    below.into_iter().map(|(_, child)| child).collect()
}

/// Selects `entities`, the last one as the primary one, and shows that in the entity tree.
pub(crate) fn select_entities(world: &mut World, entities: impl IntoIterator<Item = Entity>) {
    let entities = entities.into_iter().collect::<Vec<_>>();
    let primary = entities.last().copied();
    if !selected_entities(world).eq(entities.iter().copied()) {
        world.resource_scope(|world, mut also: Mut<InspectorAlsoSelected>| {
            let mut selection = world.resource_mut::<InspectorSelection>();
            let entities = entities.into_iter();
            also.select(
                &mut selection,
                entities.map(|entity| InspectableEntity::new(entity, InspectorSource::Local)),
            );
        });
    }
    if let Some(mut reveal) = world.get_resource_mut::<TreeReveal>() {
        reveal.0 = primary;
    }
}

pub(crate) fn label_of(world: &World, entity: Entity) -> String {
    if world.get::<AssetDocument>(entity).is_some()
        && let Some(document) = world.get::<EditorDocument>(entity)
    {
        return document.name.clone();
    }
    let node = world.get::<SceneNode>(entity);
    node.map(SceneNode::label).unwrap_or_default()
}

/// The label of the entity, or the number of them if there are several.
pub(crate) fn label_of_all(world: &World, entities: &[Entity]) -> String {
    match entities {
        [entity] => label_of(world, *entity),
        _ => format!("{} Entities", entities.len()),
    }
}

/// Makes `change` one step and selects the entities it returns, unless there is one that is the
/// primary one already. If it fails, the caller of the operation gets the reason.
pub(crate) fn edit<S: IntoIterator<Item = Entity>>(
    world: &mut World,
    entity: Entity,
    label: String,
    change: impl FnOnce(&mut World) -> Result<S, String>,
) -> OperationOutcome {
    match try_edit(world, entity, label.clone(), change) {
        Ok(_) => OperationOutcome::Finished,
        Err(error) => {
            warn!("{label} failed: {error}");
            cancel_with(world, error)
        }
    }
}

/// Like [`edit`], and the operation replies with the entities.
fn add<S: IntoIterator<Item = Entity>>(
    world: &mut World,
    entity: Entity,
    label: String,
    change: impl FnOnce(&mut World) -> Result<S, String>,
) -> OperationOutcome {
    let mut added = Vec::new();
    let outcome = edit(world, entity, label, |world| {
        added.extend(change(world)?);
        Ok(added.clone())
    });
    if outcome == OperationOutcome::Finished {
        let mut reply = world.get_resource_or_init::<OperationReply>();
        reply.set_value(added);
    }
    outcome
}

/// Like [`edit`], but returns the last entity, or why nothing was changed. The selection stays as it is
/// while the app is [`Unattended`](crate::Unattended). Nothing can be changed while the handles are
/// dragged.
pub(crate) fn try_edit<S: IntoIterator<Item = Entity>>(
    world: &mut World,
    entity: Entity,
    label: String,
    change: impl FnOnce(&mut World) -> Result<S, String>,
) -> Result<Option<Entity>, String> {
    if let Some(problem) = hidden_scene_problem(world) {
        return Err(problem);
    }
    if let Some(problem) = handles_problem(world) {
        return Err(problem.into());
    }
    write_handle_drag(world);
    edit_scene(world, entity, SceneEdit::new(label), |world| {
        let changed = change(world)?.into_iter().collect::<Vec<_>>();
        let last = changed.last().copied();
        let is_asset = last.is_some_and(|last| world.get::<AssetDocument>(last).is_some());
        if !is_unattended(world) && !is_asset && (changed.len() != 1 || last != selected_in(world))
        {
            select_entities(world, changed);
        }
        Ok(last)
    })
}

/// Lets a finished operation reply with the entity it made.
pub(crate) fn reply_with(
    world: &mut World,
    outcome: OperationOutcome,
    entity: Option<Entity>,
) -> OperationOutcome {
    if let Some(entity) = entity.filter(|_| outcome == OperationOutcome::Finished) {
        let mut reply = world.get_resource_or_init::<OperationReply>();
        reply.set_value(entity);
    }
    outcome
}

pub(crate) fn with_target() -> AvailabilitySystem {
    AvailabilitySystem::new(|InRef(args): InRef<OperationArgs>, world: &World| {
        target(world, args).is_some()
    })
}

pub(crate) fn no_target() -> ReasonSystem {
    ReasonSystem::new(|_: InRef<OperationArgs>, world: &World| {
        let reason = active_scene(world).map_or(NO_OPEN_SCENE, |_| NO_ENTITY);
        Some(reason.to_string())
    })
}

/// For what can be done with all entities of a scene but its root.
fn with_placed_target() -> AvailabilitySystem {
    AvailabilitySystem::new(|InRef(args): InRef<OperationArgs>, world: &World| {
        let targets = targets(world, args);
        !targets.is_empty()
            && targets
                .iter()
                .all(|entity| world.get::<InSceneList>(*entity).is_some())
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

pub(crate) const ENTITY: OperationParam = OperationParam::new::<Entity>(
    "entity",
    "The entity of the scene. The selected one if it is left out",
)
.optional();

pub(crate) const WITH_SELECTION: &str = "with_selection";
pub(crate) const WITH_SELECTION_PARAM: OperationParam = OperationParam::new::<bool>(
    WITH_SELECTION,
    "Whether all selected entities are meant if the entity is one of them",
)
.optional();

/// Takes back the last step of the open scene or of an open asset, see [`SceneHistory`].
///
/// Its label names the step.
pub struct UndoSceneEdit;

impl Operation for UndoSceneEdit {
    const ID: &'static str = "scene.undo";
    const LABEL: &'static str = "Undo";
    const DESCRIPTION: &'static str = "Takes back the last change to the scene or to an asset";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            travel(world, next_undo, true)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(can_travel(next_undo))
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
            travel(world, next_redo, false)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(can_travel(next_redo))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(cannot_travel(NO_REDO))
    }
}

pub(super) fn handles_problem(world: &World) -> Option<&'static str> {
    let gizmo = world.get_resource::<TransformGizmoState>();
    let is_dragged = gizmo.is_some_and(|gizmo| gizmo.active);
    is_dragged.then_some("The handles are being dragged")
}

fn drag_problem(world: &World) -> Option<&'static str> {
    let field_problem = || is_dragging_field(world).then_some("A value is being dragged");
    handles_problem(world).or_else(field_problem)
}

/// Whether a pointer drags in a field of the details panel that still exists.
fn is_dragging_field(world: &World) -> bool {
    let Some(pointers) = world.get_resource::<PointerState>() else {
        return false;
    };
    let mut dragged = pointers
        .pointer_buttons
        .values()
        .flat_map(|button| button.dragging.keys());
    dragged.any(|entity| {
        with_ancestors(world, *entity).any(|entity| world.get::<InspectorField>(entity).is_some())
    })
}

/// The open scene and the open assets, which share the order of their steps.
fn open_histories(world: &World) -> Vec<(Entity, &SceneHistory)> {
    let documents = world.get_resource::<EditorDocuments>();
    let documents = documents.into_iter().flat_map(EditorDocuments::iter);
    let assets = documents.filter(|open| world.get::<AssetDocument>(*open).is_some());
    let histories = active_scene(world).into_iter().chain(assets);
    histories
        .filter_map(|root| Some((root, world.get::<SceneHistory>(root)?)))
        .collect()
}

/// The document whose last step is the latest, and the name of that step.
fn next_undo(world: &World) -> Option<(Entity, &str)> {
    let histories = open_histories(world).into_iter();
    let steps = histories.filter_map(|(root, history)| Some((history.last_step()?, root, history)));
    let (_, root, history) = steps.max_by_key(|(step, ..)| *step)?;
    Some((root, history.undo_label()?))
}

/// The document whose undone step is the earliest, and the name of that step. One that was made before a
/// step that is not undone stays undone.
fn next_redo(world: &World) -> Option<(Entity, &str)> {
    let histories = open_histories(world);
    let done = histories
        .iter()
        .filter_map(|(_, history)| history.last_step());
    let done = done.max();
    let steps = histories
        .into_iter()
        .filter_map(|(root, history)| Some((history.next_step()?, root, history)));
    let (_, root, history) = steps
        .filter(|(step, ..)| Some(*step) > done)
        .min_by_key(|(step, ..)| *step)?;
    Some((root, history.redo_label()?))
}

const NO_REDO: &str = "There is nothing to redo";

type NextStep = fn(&World) -> Option<(Entity, &str)>;

fn can_travel(next: NextStep) -> AvailabilitySystem {
    AvailabilitySystem::new(move |_: InRef<OperationArgs>, world: &World| {
        drag_problem(world).is_none() && next(world).is_some()
    })
}

fn cannot_travel(no_step: &'static str) -> ReasonSystem {
    ReasonSystem::new(move |_: InRef<OperationArgs>, world: &World| {
        let reason = match open_histories(world).is_empty() {
            true => NO_OPEN_SCENE,
            false => drag_problem(world).unwrap_or_else(|| {
                let mut histories = open_histories(world).into_iter();
                let has_later = histories.any(|(_, history)| history.next_step().is_some());
                match has_later && next_redo(world).is_none() && no_step == NO_REDO {
                    true => "A file was changed after this was undone. Undo that change first",
                    false => no_step,
                }
            }),
        };
        Some(reason.to_string())
    })
}

fn travel(world: &mut World, next: NextStep, is_undo: bool) -> OperationOutcome {
    let Some(root) = next(world).map(|(root, _)| root) else {
        return OperationOutcome::Canceled;
    };
    let history = world.get::<SceneHistory>(root);
    let step = history.and_then(|history| match is_undo {
        true => history.last_step(),
        false => history.next_step(),
    });
    if let Some(step) = step
        && let Err(problem) = travel_file(world, step, is_undo)
    {
        return cancel_with(world, problem);
    }
    let travelled = match is_undo {
        true => undo_scene_edit(world, root),
        false => redo_scene_edit(world, root),
    };
    let Some(travelled) = travelled else {
        return OperationOutcome::Canceled;
    };
    if world.get::<AssetDocument>(root).is_some() {
        return OperationOutcome::Finished;
    }
    let in_scene = |world: &World, mut entities: Vec<Entity>| {
        entities.retain(|entity| scene_root(world, *entity) == Some(root));
        entities
    };
    let was_recorded = travelled.selected.is_some();
    let mut entities = in_scene(world, travelled.selected.unwrap_or_default());
    if entities.is_empty() {
        entities = in_scene(world, selected_entities(world).collect());
    }
    if entities.is_empty() && !was_recorded {
        entities.extend(travelled.changed.first());
    }
    select_entities(world, entities);
    OperationOutcome::Finished
}

/// Shows the names of the steps that would be undone and redone as the labels of the operations, and
/// takes entities that are no longer in the scene out of the selection.
pub(super) fn follow_history(
    world: &World,
    operations: Res<Operations>,
    mut shown: Local<Option<[String; 2]>>,
    mut commands: Commands,
) {
    let label = |name: &str, step: Option<&str>| match step {
        Some(step) => format!("{name} {step}"),
        None => name.to_string(),
    };
    let labels = [
        label(UndoSceneEdit::LABEL, next_undo(world).map(|(_, step)| step)),
        label(RedoSceneEdit::LABEL, next_redo(world).map(|(_, step)| step)),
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
    let is_gone = |world: &World, entity: Entity| {
        world.get_entity(entity).map_or(true, |found| {
            found.contains::<SceneNode>() && scene_root(world, entity).is_none()
        })
    };
    if selected_entities(world).any(|entity| is_gone(world, entity)) {
        commands.queue(move |world: &mut World| {
            let mut entities = selected_entities(world).collect::<Vec<_>>();
            entities.retain(|entity| !is_gone(world, *entity));
            select_entities(world, entities);
        });
    }
}

/// Adds an entity below another one, or below the root of the scene if none is given or selected, and
/// selects it. Without the argument `entity` it is placed in front of the view.
pub struct AddEntity;

impl AddEntity {
    /// The arguments that add the entity written in `scene`.
    pub fn args(scene: impl Into<String>) -> OperationArgs {
        OperationArgs::new().with("scene", scene.into())
    }
}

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
            let mut added = None;
            let outcome = edit(world, parent, label, |world| {
                let place = place_inside(world, parent)?;
                let entity = paste_scene_text(world, scene, place);
                let entity = entity.map_err(|error| error.to_string())?;
                if args.get::<Entity>("entity").is_none() {
                    place_ahead(world, entity)?;
                }
                added = Some(entity);
                Ok(added)
            });
            reply_with(world, outcome, added)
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
pub(super) fn place_inside(world: &mut World, parent: Entity) -> Result<ScenePlace, String> {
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
                if is_unattended(world) {
                    return cancel_with(world, "The parameter `name` is missing");
                }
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

/// Copies an entity of the scene with everything below it, or all that are selected, places the copies
/// behind them and selects those.
pub struct DuplicateEntity;

impl Operation for DuplicateEntity {
    const ID: &'static str = "scene.entity.duplicate";
    const LABEL: &'static str = "Duplicate";
    const DESCRIPTION: &'static str = "Adds a copy behind the selected entities";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY, WITH_SELECTION_PARAM];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let entities = targets(world, args);
            let Some(first) = entities.first().copied() else {
                return OperationOutcome::Canceled;
            };
            let label = format!("Duplicate {}", label_of_all(world, &entities));
            add(world, first, label, |world| duplicate(world, &entities))
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_placed_target())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_placed_target("The root of a scene cannot be duplicated"))
    }
}

/// Copies `entities` and places the copies of those in one list together behind the last of them.
fn duplicate(world: &mut World, entities: &[Entity]) -> Result<Vec<Entity>, String> {
    let mut lists = Vec::<((Entity, usize), Vec<Entity>)>::new();
    for entity in entities {
        let place = scene_place(world, *entity).ok_or(NO_ENTITY)?;
        let list = (place.parent, place.list);
        match lists.iter_mut().find(|(known, _)| *known == list) {
            Some((_, together)) => together.push(*entity),
            None => lists.push((list, Vec::from([*entity]))),
        }
    }
    let mut copies = Vec::with_capacity(entities.len());
    for (_, together) in lists {
        copies.extend(duplicate_scene_entities(world, &together).ok_or(NO_ENTITY)?);
    }
    Ok(copies)
}

/// Deletes an entity of the scene with everything below it, or all that are selected.
pub struct DeleteEntity;

impl Operation for DeleteEntity {
    const ID: &'static str = "scene.entity.delete";
    const LABEL: &'static str = "Delete";
    const DESCRIPTION: &'static str = "Deletes the selected entities and everything below them";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY, WITH_SELECTION_PARAM];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let entities = targets(world, args);
            let Some(first) = entities.first().copied() else {
                return OperationOutcome::Canceled;
            };
            let label = format!("Delete {}", label_of_all(world, &entities));
            edit(world, first, label, |world| {
                for entity in entities {
                    remove_scene_entity(world, entity).ok_or(NO_ENTITY)?;
                }
                let mut left = selected_entities(world).collect::<Vec<_>>();
                left.retain(|entity| scene_root(world, *entity).is_some());
                Ok(left)
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| cannot_delete(world, args).is_none(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| cannot_delete(world, args),
        ))
    }
}

fn cannot_delete(world: &World, args: &OperationArgs) -> Option<String> {
    let targets = targets(world, args);
    if targets.is_empty() {
        return Some(
            active_scene(world)
                .map_or(NO_OPEN_SCENE, |_| NO_ENTITY)
                .to_string(),
        );
    }
    let is_placed = |entity: &Entity| world.get::<InSceneList>(*entity).is_some();
    if !targets.iter().all(is_placed) {
        return Some("The root of a scene cannot be deleted".to_string());
    }
    locked_problem(world, &targets)
}

/// Moves an entity of the scene with everything below it, or all that are selected, below another one.
/// The [`Transform`] stays as it is written, so they follow their new parent.
///
/// [`Transform`]: bevy_transform::components::Transform
pub struct MoveEntity;

impl Operation for MoveEntity {
    const ID: &'static str = "scene.entity.move";
    const LABEL: &'static str = "Move to Parent";
    const DESCRIPTION: &'static str = "Moves the selected entities below another one";
    const PARAMETERS: &'static [OperationParam] = &[
        ENTITY,
        WITH_SELECTION_PARAM,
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
            let entities = targets(world, args);
            let Some(first) = entities.first().copied() else {
                return OperationOutcome::Canceled;
            };
            let parent = *args.required::<Entity>("parent");
            let label = format!("Move {}", label_of_all(world, &entities));
            edit(world, first, label, |world| {
                if scene_root(world, parent) != scene_root(world, first) {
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
                move_together(world, &entities, place)?;
                Ok(
                    match entities.contains(&selected_in(world).unwrap_or(first)) {
                        true => selected_entities(world).collect(),
                        false => entities,
                    },
                )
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

/// Moves `entities` to `place`, one behind the other. The index counts the others in that list.
pub(super) fn move_together(
    world: &mut World,
    entities: &[Entity],
    place: ScenePlace,
) -> Result<(), String> {
    let ScenePlace { parent, list, .. } = place;
    let next = entities_in_list(world, parent, list)
        .into_iter()
        .filter(|sibling| !entities.contains(sibling))
        .nth(place.index);
    let mut left = Vec::new();
    for entity in entities {
        let old = scene_place(world, *entity).ok_or(NO_ENTITY)?;
        left.push((old.parent, old.list));
        let mut siblings = entities_in_list(world, parent, list).into_iter();
        let index = next.and_then(|next| {
            siblings
                .by_ref()
                .filter(|sibling| sibling != entity)
                .position(|sibling| sibling == next)
        });
        let index = index.unwrap_or(usize::MAX);
        let moved = move_scene_entity(world, *entity, ScenePlace { index, ..place });
        moved.map_err(|error| error.to_string())?;
    }
    left.sort_unstable_by(|a, b| b.cmp(a));
    left.dedup();
    for (parent, list) in left {
        remove_empty_list(world, parent, list);
    }
    Ok(())
}

fn move_dropped_row(drop: On<EntityRowDropped>, world: &World, mut commands: Commands) {
    let args = whole_selection().with("entity", drop.dragged);
    let place = match drop.place {
        EntityRowPlace::Inside => None,
        EntityRowPlace::Before | EntityRowPlace::After => scene_place(world, drop.target),
    };
    let args = match place {
        Some(ScenePlace { parent, list, .. }) => {
            let moved = targets(world, &args);
            let siblings = entities_in_list(world, parent, list);
            let before = siblings.iter().position(|entity| *entity == drop.target);
            let before =
                before.unwrap_or(siblings.len()) + usize::from(drop.place == EntityRowPlace::After);
            let index = siblings
                .iter()
                .take(before)
                .filter(|entity| !moved.contains(*entity))
                .count();
            args.with("parent", parent)
                .with("list", list)
                .with("index", index)
        }
        None => args.with("parent", drop.target),
    };
    commands.run_operation_with::<MoveEntity>(args);
}

/// Copies an entity of the scene with everything below it, or all that are selected, to the clipboard
/// as the text of a scene. Several entities are the children of one without a name.
pub struct CopyEntity;

impl Operation for CopyEntity {
    const ID: &'static str = "scene.entity.copy";
    const LABEL: &'static str = "Copy";
    const DESCRIPTION: &'static str = "Copies the selected entities as the text of a scene";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY, WITH_SELECTION_PARAM];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            write_handle_drag(world);
            let text = copied_text(world, &targets(world, args));
            if let Some(text) = &text {
                let mut reply = world.get_resource_or_init::<OperationReply>();
                reply.set_value(text.clone());
                if is_unattended(world) {
                    return OperationOutcome::Finished;
                }
            }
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

/// The text of an entity, or of an entity without anything but `entities` as its children.
fn copied_text(world: &World, entities: &[Entity]) -> Option<String> {
    if let [entity] = entities
        && copied_together(world, *entity).is_none()
    {
        return scene_text(world, *entity)?.ok();
    }
    let scenes = entities.iter().map(|entity| scene_bsn(world, *entity));
    let list = BsnEntry::RelatedSceneList {
        relationship_target_path: ["Children"].into(),
        scene_list: BsnSceneList(BsnSceneListItems(scenes.collect::<Option<_>>()?)),
    };
    let entries = Vec::from([list.into()]);
    (!entities.is_empty()).then(|| BsnRoot(Bsn { entries }.into()).to_text().ok())?
}

/// The entities below `entity` if it has nothing else, like the text of several copied entities.
fn copied_together(world: &World, entity: Entity) -> Option<Vec<Entity>> {
    let node = world.get::<SceneNode>(entity)?;
    let is_list = matches!(&*node.entries, [entry] if matches!(entry.node, BsnEntry::RelatedSceneList { .. }));
    let below = entities_in_list(world, entity, 0);
    (is_list && !below.is_empty()).then_some(below)
}

/// The scenes in the text of one or several copied entities.
fn copied_scenes(world: &mut World, text: &str) -> Result<Vec<String>, String> {
    let copied = spawn_scene_text(world, text).map_err(|error| error.to_string())?;
    let texts = copied_together(world, copied).map(|entities| {
        let texts = entities
            .iter()
            .filter_map(|entity| scene_text(world, *entity));
        texts.collect::<Result<Vec<_>, _>>()
    });
    world.despawn(copied);
    match texts {
        Some(texts) => texts.map_err(|error| error.to_string()),
        None => Ok(Vec::from([text.to_string()])),
    }
}

/// Adds the entities that are written in the clipboard or in the argument `text` behind the given or
/// selected entity, or at the end below the root of the scene.
pub struct PasteEntity;

impl Operation for PasteEntity {
    const ID: &'static str = "scene.entity.paste";
    const LABEL: &'static str = "Paste";
    const DESCRIPTION: &'static str = "Adds the copied entities behind the selected one";
    const PARAMETERS: &'static [OperationParam] = &[
        OperationParam::new::<Entity>(
            "entity",
            "The entity to place it behind. The selected one if it is left out",
        )
        .optional(),
        OperationParam::new::<String>(
            "text",
            "The entities as the text of a scene. The clipboard if it is left out",
        )
        .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(target) = target(world, args).or_else(|| active_scene(world)) else {
                return OperationOutcome::Canceled;
            };
            let text = args.get::<String>("text").cloned();
            if text.is_none() && is_unattended(world) {
                return cancel_with(world, "The parameter `text` is missing");
            }
            let text = text.or_else(|| {
                let mut clipboard = world.get_resource_mut::<Clipboard>()?;
                clipboard.fetch_text().poll_result()?.ok()
            });
            add(world, target, "Paste".to_string(), |world| {
                let text = text.ok_or("There is no text in the clipboard")?;
                let place = match scene_place(world, target) {
                    Some(place) => ScenePlace {
                        index: place.index + 1,
                        ..place
                    },
                    None => place_inside(world, target)?,
                };
                let mut pasted = Vec::new();
                for (number, text) in copied_scenes(world, &text)?.iter().enumerate() {
                    let place = ScenePlace {
                        index: place.index.saturating_add(number),
                        ..place
                    };
                    let entity = paste_scene_text(world, text, place);
                    pasted.push(entity.map_err(|error| error.to_string())?);
                }
                Ok(pasted)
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

/// Selects entities of the scene in place of the selected ones. The last one becomes the primary one.
pub struct SelectEntities;

impl SelectEntities {
    /// The arguments that select `entities`, or nothing if there are none.
    pub fn args(entities: impl IntoIterator<Item = Entity>) -> OperationArgs {
        OperationArgs::new().with("entities", entities.into_iter().collect::<Vec<_>>())
    }
}

impl Operation for SelectEntities {
    const ID: &'static str = "scene.select.entities";
    const LABEL: &'static str = "Select Entities";
    const DESCRIPTION: &'static str = "Selects entities of the scene and no others";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<Vec<Entity>>(
        "entities",
        "The entities, with the primary one last. Nothing is selected if the list is empty",
    )];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let entities = args.required::<Vec<Entity>>("entities").clone();
            let scene = active_scene(world);
            let is_outside =
                |entity: &&Entity| scene.is_none() || scene_root(world, **entity) != scene;
            if let Some(entity) = entities.iter().find(is_outside) {
                let problem = format!("The entity {entity} is not in the scene");
                return cancel_with(world, problem);
            }
            select_entities(world, entities);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_scene())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_scene())
    }
}

/// Selects the entities with the same parent as the selected one, or those at the top of the scene.
pub struct SelectSiblings;

impl Operation for SelectSiblings {
    const ID: &'static str = "scene.select.siblings";
    const LABEL: &'static str = "Select All Siblings";
    const DESCRIPTION: &'static str =
        "Selects everything beside the selected entity, or the top of the scene";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            let Some(root) = active_scene(world) else {
                return OperationOutcome::Canceled;
            };
            let primary =
                selected_in(world).filter(|entity| scene_root(world, *entity) == Some(root));
            let parent = primary
                .and_then(|entity| world.get::<ChildOf>(entity).filter(|_| entity != root))
                .map_or(root, ChildOf::parent);
            let mut entities = placed_below(world, parent);
            if entities.is_empty() {
                return OperationOutcome::Canceled;
            }
            if let Some(index) = entities.iter().position(|entity| Some(*entity) == primary) {
                let primary = entities.remove(index);
                entities.push(primary);
            }
            select_entities(world, entities);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_scene())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_scene())
    }
}

/// Selects nothing. It is unavailable while a drag, a menu, a dialog or a text input takes the Escape
/// key.
pub struct ClearSelection;

impl Operation for ClearSelection {
    const ID: &'static str = "scene.select.none";
    const LABEL: &'static str = "Clear Selection";
    const DESCRIPTION: &'static str = "Selects nothing";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            select_entities(world, None);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>,
             selection: Res<InspectorSelection>,
             pointers: Option<Res<PointerState>>,
             gizmo: Option<Res<TransformGizmoState>>,
             focus: Option<Res<InputFocus>>,
             dialogs: Query<(), With<ModalDialog>>,
             takes_escape: Query<(), Or<(With<MenuPopup>, With<TextInput>)>>,
             parents: Query<&ChildOf>| {
                let is_dragging = pointers.is_some_and(|pointers| {
                    let mut buttons = pointers.pointer_buttons.values();
                    buttons.any(|button| !button.dragging.is_empty())
                });
                let is_dragging = is_dragging || gizmo.is_some_and(|gizmo| gizmo.active);
                let is_taken = focus.and_then(|focus| focus.get()).is_some_and(|focus| {
                    core::iter::once(focus)
                        .chain(parents.iter_ancestors(focus))
                        .any(|entity| takes_escape.contains(entity))
                });
                selection.0.is_some() && !is_dragging && !is_taken && dialogs.is_empty()
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>, selection: Res<InspectorSelection>| {
                let reason = match selection.0 {
                    Some(_) => "Something else is using the Escape key",
                    None => "Nothing is selected",
                };
                Some(reason.to_string())
            },
        ))
    }
}
