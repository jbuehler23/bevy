use core::{any::TypeId, mem};

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, Plugin, PostUpdate};
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut},
    component::Component,
    entity::Entity,
    event::EntityEvent,
    lifecycle::Insert,
    name::Name,
    observer::On,
    query::{Changed, Or, With},
    reflect::AppTypeRegistry,
    schedule::{common_conditions::resource_exists, IntoScheduleConfigs},
    system::{Commands, Local, Query, Res, ResMut},
    world::World,
};
use bevy_gizmos::transform_gizmo::{
    TransformGizmoMode, TransformGizmoSettings, TransformGizmoState, TransformGizmoSystems,
};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::{FocusLost, FocusedInput, InputFocus};
use bevy_inspector::{
    details_panel::{sync_details_panel, FieldEdit, FieldMarkEdit, FieldValue, InspectorField},
    entity_tree::{sync_entity_tree, EntityTreeSync},
    InspectableEntity, InspectorDetails, InspectorSelection, InspectorSource, InspectorStandIn,
    InspectorTreeRoots,
};
use bevy_log::warn;
use bevy_reflect::TypePath;
use bevy_scene_document::{
    edit_component, edit_scene, end_scene_gesture, rename_scene_entity, reset_scene_field,
    scene_root, start_scene_field, PreviewOf, PreviewScene, SceneDocument, SceneDocumentPlugin,
    SceneEdit, SceneNode, ScenePreviews, SceneProblems, SceneSelection, SceneTypes,
};
use bevy_text::EditableTextSystems;
use bevy_transform::components::Transform;

use crate::{DocumentActivated, EditorDocument, EditorDocuments, EditorDocumentsPlugin};
use operations::label_of;

/// Shows and edits the open scenes of [`bevy_scene_document`] in the panels of the inspector.
///
/// The root of an open scene becomes a tab with an [`EditorDocument`]. The panels show the scene in the
/// active tab, and only that one has a [`PreviewScene`]. The others keep their history and selection.
///
/// The entity tree shows only the entities of the scene, below a row with the name of the document. The
/// details panel shows what an entity is written with, and an edit is written into the scene. A click
/// on the preview in the viewport selects the entity it was spawned for, and moving it with the
/// handles changes its [`Transform`] in the scene.
///
/// All changes are steps of the [`SceneHistory`](bevy_scene_document::SceneHistory). A plugin adds its
/// own with [`edit_scene`]. The operations for undo, redo and the entities of the scene are in the
/// Edit, Add and Entity menus, and in the context menu of the entity tree.
///
/// This is for a program that edits scene files, so `DefaultPlugins` does not add it.
#[derive(Default)]
pub struct EditorScenePlugin;

mod components;
mod fields;
mod operations;
mod rename;

pub use components::{AddComponent, RemoveComponent};
pub use operations::{
    AddEntity, CopyEntity, DeleteEntity, DuplicateEntity, MoveEntity, PasteEntity, RedoSceneEdit,
    RenameEntity, UndoSceneEdit,
};

pub(crate) use operations::{try_edit, NO_OPEN_SCENE};

/// The entity of a scene that is selected again when its tab is.
#[derive(Component)]
struct LastSelected(Option<Entity>);

const NO_SCENE: &str = "No scene open";

impl Plugin for EditorScenePlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<SceneDocumentPlugin>() {
            app.add_plugins(SceneDocumentPlugin);
        }
        if !app.is_plugin_added::<EditorDocumentsPlugin>() {
            app.add_plugins(EditorDocumentsPlugin);
        }
        app.insert_resource(InspectorTreeRoots {
            roots: Vec::new(),
            label: NO_SCENE.into(),
        })
        .insert_resource(SceneSelection(selected_in_scene))
        .add_observer(stand_in_for_scene)
        .add_observer(show_active_scene)
        .add_observer(edit_field)
        .add_observer(change_field_mark)
        .add_observer(end_typing_on_focus_lost)
        .add_observer(end_typing_on_enter)
        .add_systems(
            PostUpdate,
            (
                operations::follow_history,
                rename::fill_rename_input
                    .run_if(resource_exists::<InputFocus>)
                    .before(EditableTextSystems),
            ),
        )
        .add_systems(
            PostUpdate,
            (
                show_scene_in_tree.before(sync_entity_tree),
                show_scene_details.before(sync_details_panel),
                components::show_add_button,
                write_dragged_transform
                    .run_if(resource_exists::<TransformGizmoState>)
                    .after(TransformGizmoSystems),
            ),
        );
        operations::add_scene_operations(app);
        components::add_component_operations(app);
    }
}

fn selected_in_scene(world: &World) -> Vec<Entity> {
    let selection = world.resource::<InspectorSelection>().0.iter();
    selection
        .filter(|selection| selection.source == InspectorSource::Local)
        .map(|selection| selection.entity)
        .filter(|entity| scene_root(world, *entity).is_some())
        .collect()
}

fn stand_in_for_scene(
    insert: On<Insert<PreviewOf>>,
    previews: Query<&PreviewOf>,
    mut commands: Commands,
) {
    if let Ok(preview) = previews.get(insert.entity) {
        commands
            .entity(insert.entity)
            .insert(InspectorStandIn(preview.0));
    }
}

/// The root of the scene in the active tab.
pub(crate) fn active_scene(world: &World) -> Option<Entity> {
    let active = world.get_resource::<EditorDocuments>()?.active()?;
    world.get::<SceneDocument>(active).map(|_| active)
}

/// Shows the preview and the selection of a scene when its tab becomes the active one.
fn show_active_scene(activated: On<DocumentActivated>, mut commands: Commands) {
    let DocumentActivated { old, new } = *activated;
    commands.queue(move |world: &mut World| {
        let is_scene =
            |world: &World, document: &Entity| world.get::<SceneDocument>(*document).is_some();
        let selected = world.resource::<InspectorSelection>().0.clone();
        let selected = selected
            .filter(|selected| selected.source == InspectorSource::Local)
            .map(|selected| selected.entity);
        if let Some(old) = old.filter(|old| is_scene(world, old)) {
            end_scene_gesture(world, old);
            let selected = selected.filter(|entity| scene_root(world, *entity) == Some(old));
            world
                .entity_mut(old)
                .insert(LastSelected(selected))
                .remove::<PreviewScene>();
        }
        let new = new.filter(|new| is_scene(world, new));
        let selected = new
            .and_then(|new| world.get::<LastSelected>(new)?.0)
            .filter(|entity| scene_root(world, *entity) == new)
            .map(|entity| InspectableEntity::new(entity, InspectorSource::Local));
        world.resource_mut::<InspectorSelection>().0 = selected;
        if let Some(new) = new {
            world.entity_mut(new).insert(PreviewScene);
        }
    });
}

fn show_scene_in_tree(
    documents: Res<EditorDocuments>,
    scenes: Query<&EditorDocument, With<SceneDocument>>,
    mut tree: ResMut<InspectorTreeRoots>,
    mut sync: Option<ResMut<EntityTreeSync>>,
) {
    let active = documents.active();
    let active = active.and_then(|active| Some((active, scenes.get(active).ok()?)));
    let label = match active {
        Some((_, document)) if document.location.is_empty() => &document.name,
        Some((_, document)) => &document.location,
        None => NO_SCENE,
    };
    let shown = InspectorTreeRoots {
        roots: active.iter().map(|(root, _)| *root).collect(),
        label: label.into(),
    };
    if tree.set_if_neq(shown)
        && let Some(sync) = &mut sync
    {
        sync.set_dirty();
    }
}

type SceneChanged = Or<(
    Changed<SceneNode>,
    Changed<SceneProblems>,
    Changed<ScenePreviews>,
)>;

fn show_scene_details(
    world: &World,
    selection: Res<InspectorSelection>,
    types: Option<Res<SceneTypes>>,
    changed: Query<(), SceneChanged>,
    details: Query<Entity, With<InspectorDetails>>,
    nodes: Query<(), With<SceneNode>>,
    mut commands: Commands,
) {
    let selected = selection
        .0
        .as_ref()
        .filter(|selection| selection.source == InspectorSource::Local)
        .map(|selection| selection.entity)
        .filter(|entity| nodes.contains(*entity));
    if let Some(entity) = selected
        && (changed.contains(entity)
            || !details.contains(entity)
            || types.is_some_and(|types| types.is_changed()))
    {
        commands
            .entity(entity)
            .insert(InspectorDetails(fields::details_groups(world, entity)));
    }
    for entity in details.iter().filter(|entity| Some(*entity) != selected) {
        commands.entity(entity).remove::<InspectorDetails>();
    }
}

fn edit_field(edit: On<FieldEdit>, nodes: Query<(), With<SceneNode>>, mut commands: Commands) {
    if edit.source != InspectorSource::Local || !nodes.contains(edit.entity) {
        return;
    }
    let edit = edit.event().clone();
    commands.queue(move |world: &mut World| {
        let label = field_label(world, &edit);
        let gesture = format!("{}.{}", edit.component, edit.path);
        let step = SceneEdit::new(label).in_gesture(edit.entity, gesture);
        let result = edit_scene(world, edit.entity, step, |world| write_edit(world, &edit));
        if let Err(error) = result {
            warn!("`{}` was not changed: {error}", edit.component);
        }
        if edit.is_final {
            end_gesture(world);
        }
    });
}

/// Sets or resets a field when the button in its row is clicked.
fn change_field_mark(
    edit: On<FieldMarkEdit>,
    nodes: Query<(), With<SceneNode>>,
    mut commands: Commands,
) {
    if edit.source != InspectorSource::Local || !nodes.contains(edit.entity) {
        return;
    }
    let edit = edit.event().clone();
    commands.queue(move |world: &mut World| {
        let action = if edit.set { "Set" } else { "Reset" };
        let component = component_name(world, &edit.component);
        let label = format!(
            "{action} {} in {component} of {}",
            edit.path,
            label_of(world, edit.entity)
        );
        end_gesture(world);
        let result = edit_scene(world, edit.entity, SceneEdit::new(label), |world| {
            let component = fields::component_of_key(world, &edit.component)?;
            let changed = match edit.set {
                true => start_scene_field(world, edit.entity, &component, &edit.path),
                false => reset_scene_field(world, edit.entity, &component, &edit.path),
            };
            changed.map_err(|error| error.to_string())
        });
        if let Err(error) = result {
            warn!("`{}` was not changed: {error}", edit.component);
        }
    });
}

fn field_label(world: &World, edit: &FieldEdit) -> String {
    let entity = label_of(world, edit.entity);
    if edit.component == Name::type_path() {
        return format!("Rename {entity}");
    }
    format!(
        "Edit {} of {entity}",
        component_name(world, &edit.component)
    )
}

/// The short name of the component with the type path `key`.
fn component_name(world: &World, key: &str) -> String {
    let registry = world.resource::<AppTypeRegistry>().read();
    if let Some(component) = registry.get_with_type_path(key) {
        let table = component.type_info().type_path_table();
        return table.short_path().to_string();
    }
    let types = world.get_resource::<SceneTypes>();
    types
        .and_then(|types| types.get(key))
        .map_or("Component", |ty| ty.short_path())
        .to_string()
}

fn end_gesture(world: &mut World) {
    if let Some(scene) = active_scene(world) {
        end_scene_gesture(world, scene);
    }
}

fn end_typing_on_focus_lost(
    lost: On<FocusLost>,
    fields: Query<(), With<InspectorField>>,
    mut commands: Commands,
) {
    if fields.contains(lost.event_target()) {
        commands.queue(end_gesture);
    }
}

fn end_typing_on_enter(
    key: On<FocusedInput<KeyboardInput>>,
    fields: Query<(), With<InspectorField>>,
    mut commands: Commands,
) {
    if fields.contains(key.event_target())
        && key.input.state == ButtonState::Pressed
        && matches!(key.input.key_code, KeyCode::Enter | KeyCode::NumpadEnter)
    {
        commands.queue(end_gesture);
    }
}

fn write_edit(world: &mut World, edit: &FieldEdit) -> Result<(), String> {
    if edit.component == Name::type_path() {
        let FieldValue::Text(name) = &edit.value else {
            return Err("a name is a text".into());
        };
        return rename_scene_entity(world, edit.entity, name).map_err(|error| error.to_string());
    }
    let component = fields::component_of_key(world, &edit.component)?;
    let written = fields::write(world, edit.entity, &component, &edit.path, &edit.value)?;
    written
        .then_some(())
        .ok_or_else(|| format!("the value does not fit `{}`", edit.path))
}

/// An entity of a scene that is dragged by the handles.
#[derive(Clone, Copy, PartialEq)]
struct HandleDrag {
    preview: Entity,
    entity: Entity,
    root: Entity,
}

/// Writes the [`Transform`] of an entity in the preview into the scene while it is dragged by the
/// handles, and once more when that ends. The whole drag is one step.
fn write_dragged_transform(
    gizmo: Res<TransformGizmoState>,
    settings: Option<Res<TransformGizmoSettings>>,
    previews: Query<(&PreviewOf, &Transform)>,
    world: &World,
    mut dragged: Local<Option<HandleDrag>>,
    mut commands: Commands,
) {
    let action = match settings.map(|settings| settings.mode) {
        Some(TransformGizmoMode::Rotate) => "Rotate",
        Some(TransformGizmoMode::Scale) => "Scale",
        _ => "Move",
    };
    let current = gizmo.entity.filter(|_| gizmo.active).and_then(|preview| {
        let entity = previews.get(preview).ok()?.0 .0;
        Some(HandleDrag {
            preview,
            entity,
            root: scene_root(world, entity)?,
        })
    });
    let ended = mem::replace(&mut *dragged, current).filter(|last| Some(*last) != current);
    for drag in ended.into_iter().chain(current) {
        let transform = previews.get(drag.preview).map(|(_, transform)| *transform);
        commands.queue(move |world: &mut World| {
            if let Ok(transform) = transform {
                write_transform(world, drag.entity, action, transform);
            }
            if Some(drag) == ended {
                end_scene_gesture(world, drag.root);
            }
        });
    }
}

fn write_transform(world: &mut World, entity: Entity, action: &str, transform: Transform) {
    let label = format!("{action} {}", label_of(world, entity));
    let step = SceneEdit::new(label).in_gesture(entity, "handles");
    let result = edit_scene(world, entity, step, |world| {
        edit_component(world, entity, TypeId::of::<Transform>(), |value| {
            if let Some(value) = value.downcast_mut::<Transform>() {
                *value = transform;
            }
        })
    });
    if let Err(error) = result {
        warn!("The entity was not moved: {error}");
    }
}

#[cfg(test)]
mod tests;
