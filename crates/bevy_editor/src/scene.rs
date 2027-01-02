use alloc::{
    collections::BTreeSet,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, Plugin, PostUpdate};
use bevy_bsn::types::BsnEntry;
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut},
    component::Component,
    entity::{Entity, EntityHashSet, EntityIndexSet},
    event::EntityEvent,
    lifecycle::{Insert, Remove},
    name::Name,
    observer::On,
    query::{Changed, Or, With},
    reflect::AppTypeRegistry,
    resource::Resource,
    schedule::{common_conditions::resource_exists, IntoScheduleConfigs},
    system::{Commands, Local, Query, Res, ResMut},
    world::World,
};
use bevy_feathers::controls::NumberInputShift;
use bevy_gizmos::transform_gizmo::TransformGizmoSystems;
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::{FocusLost, FocusedInput, InputFocus};
use bevy_inspector::{
    details_panel::{
        sync_details_panel, DetailsPanelSync, DetailsShownItems, FieldEdit, FieldMarkEdit,
        FieldValue, InspectorField, ItemChange, ItemEdit,
    },
    entity_tree::{sync_entity_tree, EntityTreeSync},
    icons, ComponentIcon, ComponentIconsAppExt, InspectorComponents, InspectorDetails,
    InspectorSource, InspectorSources, InspectorStandIn, InspectorTreeRoots,
};
use bevy_log::warn;
use bevy_operations::{operation::Operation, run::OperationsAppExt};
use bevy_reflect::TypePath;
use bevy_scene_document::{
    component_of, edit_scene, end_scene_gesture, rename_scene_entity, reset_included_field,
    reset_scene_field, restore_scene_gesture, scene_root, start_scene_field, AssetDocument,
    EditSceneError, PreviewOf, PreviewScene, SceneComponent, SceneDocument, SceneDocumentPlugin,
    SceneEdit, SceneNode, ScenePreviews, SceneProblems, SceneSelection, SceneTypes,
};
use bevy_text::EditableTextSystems;
use bevy_time::{Real, Time};
use bevy_world_serialization::WorldAssetRoot;

use crate::{
    DocumentActivated, EditorDocument, EditorDocuments, EditorDocumentsPlugin, HandleDrag,
};
pub(crate) use drag::write_dragged_transforms;
use drag::{finish_drag, WrittenDrag};
use operations::in_scene_of;
use placed::{placed_path, PLACED_SCENE};

/// Shows and edits the open scenes of [`bevy_scene_document`] in the panels of the inspector.
///
/// The root of an open scene becomes a tab with an [`EditorDocument`]. The panels show the scene in the
/// active tab, and only that one has a [`PreviewScene`]. The others keep their history and selection.
///
/// The entity tree shows only the entities of the scene, below a row with the name of the document. The
/// details panel shows what an entity is written with, and an edit is written into the scene. A click
/// on the preview in the viewport selects the entity it was spawned for, and moving the selected
/// entities with the handles changes their [`Transform`](bevy_transform::components::Transform) in the scene.
///
/// All changes are steps of the [`SceneHistory`](bevy_scene_document::SceneHistory). A plugin adds its
/// own with [`edit_scene`]. The operations for undo, redo and the entities of the scene are in the
/// Edit, Add and Entity menus, and in the context menu of the entity tree.
///
/// The eye in the entity tree hides an entity in the viewport only. A plugin hides and locks entities
/// with the components [`InspectorHidden`](bevy_inspector::InspectorHidden) and
/// [`InspectorLocked`](bevy_inspector::InspectorLocked), and [`SceneMarks`] lists them.
///
/// This is for a program that edits scene files, so `DefaultPlugins` does not add it.
#[derive(Default)]
pub struct EditorScenePlugin;

mod components;
mod drag;
mod fields;
mod footprint;
mod marks;
mod notice;
mod operations;
mod placed;
mod rename;
mod surface;

pub use components::{AddComponent, RemoveComponent, SetComponent};
pub use drag::write_handle_drag;
pub use marks::{
    HideEntity, HideOthers, LockEntity, SceneMarks, ShowAll, ShowEntity, UnlockAll, UnlockEntity,
};
pub use operations::{
    AddEntity, ClearSelection, CopyEntity, DeleteEntity, DuplicateEntity, MoveEntity, PasteEntity,
    RedoSceneEdit, RenameEntity, SelectEntities, SelectSiblings, UndoSceneEdit,
};
pub use placed::{
    ApplyToFile, OpenPlacedScene, ResetToFile, SaveAsScene, SceneFileChange, SceneFileStep,
    SceneFiles, ShowSceneChanges, UnpackScene,
};
pub use surface::DropToSurface;

#[cfg(feature = "remote")]
pub(crate) use components::addable_components;
pub(crate) use fields::{component_of_key, details_groups, field_value, has_component, write};
use fields::{has_value, have_same_items};
pub(crate) use marks::{hide_previews, HiddenPreviews, ShowHidden};
pub(crate) use operations::{
    change_each, changed_entities, edit, label_of, label_of_all, no_target, reply_with,
    select_entities, selected, selected_entities, target, try_edit, with_target, ENTITY,
    NO_OPEN_SCENE, WITH_SELECTION, WITH_SELECTION_PARAM,
};

/// The ids of the operations that change nothing but the open scene and the selection, so that several
/// of them can be one step of its history. Their entities have to be in that scene.
///
/// They are unavailable while the panels of the inspector do not show the scene, which is when the
/// [`InspectorSources`] have no [`InspectorSource::Local`].
///
/// See [`add_scene_edit_operation`](EditorSceneAppExt::add_scene_edit_operation).
#[derive(Resource, Clone, Debug, Default)]
pub struct SceneEditOperations(BTreeSet<&'static str>);

impl SceneEditOperations {
    /// Whether the operation with `id` is one of them.
    pub fn contains(&self, id: &str) -> bool {
        self.0.contains(id)
    }

    /// The ids in alphabetical order.
    pub fn iter(&self) -> impl Iterator<Item = &'static str> {
        self.0.iter().copied()
    }
}

/// Extends [`App`] for operations that edit scenes.
pub trait EditorSceneAppExt {
    /// Adds the operation `O` to the [`SceneEditOperations`].
    fn add_scene_edit_operation<O: Operation>(&mut self) -> &mut Self;
}

impl EditorSceneAppExt for App {
    fn add_scene_edit_operation<O: Operation>(&mut self) -> &mut Self {
        let world = self.world_mut();
        let mut operations = world.get_resource_or_init::<SceneEditOperations>();
        operations.0.insert(O::ID);
        self
    }
}

/// Why the scene cannot be edited in the panels, if they show something else.
pub(crate) fn hidden_scene_problem(world: &World) -> Option<String> {
    let sources = world.get_resource::<InspectorSources>()?;
    let is_shown = sources.sources.contains(&InspectorSource::Local);
    (!is_shown).then(|| "The panels do not show the scene".to_string())
}

/// The entities of a scene that are selected again when its tab is.
#[derive(Component)]
struct LastSelected(Vec<Entity>);

const NO_SCENE: &str = "No scene open";
/// Below that of all components with an icon in every inspector.
const ASSET_ROOT_PRIORITY: i32 = -100;

impl Plugin for EditorScenePlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<SceneDocumentPlugin>() {
            app.add_plugins(SceneDocumentPlugin);
        }
        if !app.is_plugin_added::<EditorDocumentsPlugin>() {
            app.add_plugins(EditorDocumentsPlugin);
        }
        app.add_operation_guard(|world, id| {
            let edits = world.get_resource::<SceneEditOperations>()?;
            edits.contains(id).then(|| hidden_scene_problem(world))?
        })
        .insert_resource(InspectorTreeRoots {
            roots: Vec::new(),
            label: NO_SCENE.into(),
        })
        .insert_resource(SceneSelection(selected_in_scene))
        .init_resource::<WrittenDrag>()
        .add_observer(stand_in_for_scene)
        .add_observer(show_active_scene)
        .add_observer(edit_field)
        .add_observer(edit_items)
        .register_component_icon::<WorldAssetRoot>(
            ComponentIcon::new(icons::MESH).for_entities(ASSET_ROOT_PRIORITY),
        )
        .add_observer(change_field_mark)
        .add_observer(end_typing_on_focus_lost)
        .add_observer(end_typing_on_enter)
        .add_observer(end_drag_of_field)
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
                (show_scene_in_tree, describe_entities).before(sync_entity_tree),
                show_scene_details.before(sync_details_panel),
                components::show_add_button,
                write_dragged_transforms
                    .run_if(resource_exists::<HandleDrag>)
                    .after(TransformGizmoSystems),
            ),
        );
        operations::add_scene_operations(app);
        marks::add_marks(app);
        surface::add_drop_to_surface(app);
        placed::add_placed_scenes(app);
        notice::add_notice(app);
        components::add_component_operations(app);
    }
}

/// The selected entities that are in an open scene, in the order they were chosen.
fn selected_in_scene(world: &World) -> Vec<Entity> {
    selected_entities(world)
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
        if let Some(old) = old.filter(|old| is_scene(world, old)) {
            finish_drag(world);
            end_scene_gesture(world, old);
            let mut selected = selected_in_scene(world);
            selected.retain(|entity| scene_root(world, *entity) == Some(old));
            world
                .entity_mut(old)
                .insert(LastSelected(selected))
                .remove::<PreviewScene>();
        }
        let new = new.filter(|new| is_scene(world, new));
        let mut selected = new
            .and_then(|new| world.get::<LastSelected>(new))
            .map_or_else(Vec::new, |last| last.0.clone());
        selected.retain(|entity| scene_root(world, *entity) == new);
        select_entities(world, selected);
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

/// Lists the components that each entity of a scene is written with, for its icon in the tree.
fn describe_entities(
    world: &World,
    changed: Query<Entity, Changed<SceneNode>>,
    nodes: Query<Entity, With<SceneNode>>,
    types: Option<Res<SceneTypes>>,
    mut commands: Commands,
) {
    let types_changed = types.is_some_and(|types| types.is_changed());
    let entities = match types_changed {
        true => nodes.iter().collect::<Vec<_>>(),
        false => changed.iter().collect(),
    };
    for entity in entities {
        let components = written_components(world, entity);
        if world.get::<InspectorComponents>(entity) != Some(&components) {
            commands.entity(entity).try_insert(components);
        }
    }
}

fn written_components(world: &World, entity: Entity) -> InspectorComponents {
    let entries = world.get::<SceneNode>(entity).map(|node| &node.entries);
    let type_path = |component| match component {
        SceneComponent::Own(id) => {
            let registry = world.resource::<AppTypeRegistry>().read();
            let registration = registry.get(id)?;
            Some(registration.type_info().type_path().to_string())
        }
        SceneComponent::Described(type_path) => Some(type_path),
    };
    let components = entries
        .into_iter()
        .flatten()
        .filter_map(|entry| match &entry.node {
            BsnEntry::FromTemplatePatch(patch) => type_path(component_of(world, patch)?),
            _ => None,
        });
    let placed = placed_path(world, entity).map(|_| PLACED_SCENE.to_string());
    InspectorComponents(components.chain(placed).collect())
}

pub(crate) type SceneChanged = Or<(
    Changed<SceneNode>,
    Changed<SceneProblems>,
    Changed<ScenePreviews>,
)>;

/// Describes the selected entities for the details panel. That is done for the primary one at once, and
/// for the others when the panel reads them, because there can be hundreds of them.
fn show_scene_details(
    world: &World,
    types: Option<Res<SceneTypes>>,
    shown: Option<Res<DetailsShownItems>>,
    changed: Query<Entity, SceneChanged>,
    details: Query<Entity, With<InspectorDetails>>,
    nodes: Query<(), With<SceneNode>>,
    time: Option<Res<Time<Real>>>,
    sync: Option<Res<DetailsPanelSync>>,
    mut outdated: Local<EntityHashSet>,
    mut commands: Commands,
) {
    let selected = selected_entities(world)
        .filter(|entity| nodes.contains(*entity))
        .collect::<EntityIndexSet>();
    let primary = selected.last().copied();
    let types_changed = types.is_some_and(|types| types.is_changed());
    let delta = time.map(|time| time.delta()).unwrap_or_default();
    let is_read = sync.is_none_or(|sync| sync.is_due(delta));
    outdated.extend(&changed);
    outdated.retain(|entity| selected.contains(entity));
    if types_changed || shown.is_some_and(|shown| shown.is_changed()) {
        outdated.extend(&selected);
    }
    for &entity in &selected {
        let is_missing = !details.contains(entity);
        let is_shown = is_read || Some(entity) == primary;
        if is_missing || (is_shown && outdated.contains(&entity)) {
            outdated.remove(&entity);
            commands
                .entity(entity)
                .try_insert(InspectorDetails(details_groups(world, entity)));
        }
    }
    for entity in details.iter().filter(|entity| !selected.contains(entity)) {
        commands.entity(entity).try_remove::<InspectorDetails>();
    }
}

fn edit_field(edit: On<FieldEdit>, nodes: Query<(), With<SceneNode>>, mut commands: Commands) {
    if edit.source != InspectorSource::Local || !nodes.contains(edit.entity) {
        return;
    }
    let edit = edit.event().clone();
    commands.queue(move |world: &mut World| {
        if let Some(problem) = hidden_scene_problem(world) {
            warn!("`{}` was not changed: {problem}", edit.component);
            return;
        }
        let others = edit.others.iter().map(|(entity, _)| *entity);
        let entities = edited_entities(world, edit.entity, others, &edit.component);
        let label = field_label(world, &edit, &entities);
        let gesture = format!("{}.{}", edit.component, edit.path);
        let entities = entities.into_iter().collect::<EntityHashSet>();
        let mut values = edit
            .values()
            .filter(|(entity, _)| entities.contains(entity))
            .collect::<Vec<_>>();
        if edit.is_at_start {
            restore_scene_gesture(world, edit.entity, &gesture);
            if let Ok(component) = component_of_key(world, &edit.component) {
                values.retain(|(entity, value)| {
                    !has_value(world, *entity, &component, &edit.path, value)
                });
            }
        }
        if !values.is_empty() {
            let step = SceneEdit::new(label).in_gesture(edit.entity, gesture);
            let result = edit_scene(world, edit.entity, step, |world| {
                change_each(world, values, |world, entity, value| {
                    write_edit(world, &edit, entity, value)
                })
            });
            if let Err(error) = result {
                warn!("`{}` was not changed: {error}", edit.component);
            }
        }
        if edit.is_final {
            end_gesture(world);
        }
    });
}

/// Writes a change of the items of a list into the scene.
fn edit_items(edit: On<ItemEdit>, nodes: Query<(), With<SceneNode>>, mut commands: Commands) {
    if edit.source != InspectorSource::Local || !nodes.contains(edit.entity) {
        return;
    }
    let edit = edit.event().clone();
    commands.queue(move |world: &mut World| {
        if let Some(problem) = hidden_scene_problem(world) {
            warn!("`{}` was not changed: {problem}", edit.component);
            return;
        }
        let action = match edit.change {
            ItemChange::Add | ItemChange::AddKey(_) => "Add to",
            ItemChange::Remove(_) => "Remove from",
            ItemChange::Move { .. } => "Reorder",
        };
        let others = edit.others.iter().copied();
        let entities = edited_entities(world, edit.entity, others, &edit.component);
        let part = edited_part(world, edit.entity, &edit.component, &edit.path);
        let label = format!("{action} {part} of {}", label_of_all(world, &entities));
        end_gesture(world);
        let result = edit_scene(world, edit.entity, SceneEdit::new(label), |world| {
            let component = component_of_key(world, &edit.component)?;
            if edit.change.has_index() && !have_same_items(world, &entities, &component, &edit.path)
            {
                return Err("The entities have different items in this list".to_string());
            }
            let entities = entities.into_iter().map(|entity| (entity, ()));
            change_each(world, entities, |world, entity, ()| {
                fields::write_items(world, entity, &component, &edit.path, &edit.change)
            })
        });
        if let Err(error) = result {
            warn!("`{}` was not changed: {error}", edit.component);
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
        if let Some(problem) = hidden_scene_problem(world) {
            warn!("`{}` was not changed: {problem}", edit.component);
            return;
        }
        let action = if edit.set { "Set" } else { "Reset" };
        let others = edit.others.iter().copied();
        let entities = edited_entities(world, edit.entity, others, &edit.component);
        let part = edited_part(world, edit.entity, &edit.component, &edit.path);
        let label = format!("{action} {part} of {}", label_of_all(world, &entities));
        end_gesture(world);
        let result = edit_scene(world, edit.entity, SceneEdit::new(label), |world| {
            let component = component_of_key(world, &edit.component)?;
            let entities = entities.into_iter().map(|entity| (entity, ()));
            change_each(world, entities, |world, entity, ()| {
                let changed = match edit.set {
                    true => start_scene_field(world, entity, &component, &edit.path),
                    false => reset_field(world, entity, &component, &edit.path),
                };
                changed.map(|_| ()).map_err(|error| error.to_string())
            })
        });
        if let Err(error) = result {
            warn!("`{}` was not changed: {error}", edit.component);
        }
    });
}

fn reset_field(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
) -> Result<bool, EditSceneError> {
    match path {
        "" => reset_scene_field(world, entity, component, path),
        _ => reset_included_field(world, entity, component, path),
    }
}

/// Those of `others` that are in the scene of `entity` and have the component `key`, and `entity`.
fn edited_entities(
    world: &World,
    entity: Entity,
    others: impl IntoIterator<Item = Entity>,
    key: &str,
) -> Vec<Entity> {
    let mut entities = in_scene_of(world, entity, others);
    if key != Name::type_path() {
        let component = component_of_key(world, key).ok();
        entities.retain(|entity| {
            let component = component.as_ref();
            component.is_some_and(|component| has_component(world, *entity, component))
        });
    }
    entities.push(entity);
    entities
}

fn field_label(world: &World, edit: &FieldEdit, entities: &[Entity]) -> String {
    let entity = label_of_all(world, entities);
    if edit.component == Name::type_path() {
        return format!("Rename {entity}");
    }
    format!(
        "Edit {} of {entity}",
        edited_name(world, edit.entity, &edit.component, &edit.path)
    )
}

/// What a step calls a change of the field at `path`: the component, or the field if `entity` is an asset of
/// its own.
fn edited_name(world: &World, entity: Entity, component: &str, path: &str) -> String {
    match world.get::<AssetDocument>(entity) {
        Some(_) => readable_path(path),
        None => component_name(world, component),
    }
}

fn edited_part(world: &World, entity: Entity, component: &str, path: &str) -> String {
    match world.get::<AssetDocument>(entity) {
        Some(_) => readable_path(path),
        None => format!("{path} in {}", component_name(world, component)),
    }
}

/// The last field in `path` as a title, such as "Base Color".
pub(crate) fn readable_path(path: &str) -> String {
    let mut names = path.split(['.', '[', ']']).filter(|name| {
        let first = name.chars().next();
        first.is_some_and(char::is_alphabetic)
    });
    let words = names.next_back().unwrap_or("value").split('_');
    let words = words.map(|word| {
        let mut letters = word.chars();
        let first = letters.next().map(|first| first.to_ascii_uppercase());
        first.into_iter().chain(letters).collect::<String>()
    });
    words.collect::<Vec<_>>().join(" ")
}

/// The short name of the component that `key` is the type path or the short name of.
pub(crate) fn component_name(world: &World, key: &str) -> String {
    let component = component_of_key(world, key);
    let path = component
        .ok()
        .and_then(|component| type_path_of(world, &component));
    let name = path.as_deref().map_or("Component", |path| {
        let path = path.split('<').next().unwrap_or(path);
        path.rsplit("::").next().unwrap_or(path)
    });
    name.to_string()
}

/// The full type path of `component`.
pub(crate) fn type_path_of(world: &World, component: &SceneComponent) -> Option<String> {
    match component {
        SceneComponent::Own(component) => {
            let registry = world.resource::<AppTypeRegistry>().read();
            Some(
                registry
                    .get(*component)?
                    .type_info()
                    .type_path()
                    .to_string(),
            )
        }
        SceneComponent::Described(type_path) => Some(type_path.clone()),
    }
}

pub(crate) fn end_gesture(world: &mut World) {
    let assets = world.try_query_filtered::<Entity, With<AssetDocument>>();
    let assets = assets.map_or_else(Vec::new, |mut assets| assets.iter(world).collect());
    for root in active_scene(world).into_iter().chain(assets) {
        end_scene_gesture(world, root);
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

/// Ends the step of a dragged number when the drag ends, is canceled or its input goes away.
fn end_drag_of_field(
    shift: On<Remove<NumberInputShift>>,
    fields: Query<(), With<InspectorField>>,
    mut commands: Commands,
) {
    if fields.contains(shift.entity) {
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

fn write_edit(
    world: &mut World,
    edit: &FieldEdit,
    entity: Entity,
    value: &FieldValue,
) -> Result<(), String> {
    if edit.component == Name::type_path() {
        let FieldValue::Text(name) = value else {
            return Err("a name is a text".into());
        };
        return rename_scene_entity(world, entity, name).map_err(|error| error.to_string());
    }
    let component = component_of_key(world, &edit.component)?;
    let written = write(world, entity, &component, &edit.path, value)?;
    written
        .then_some(())
        .ok_or_else(|| format!("the value does not fit `{}`", edit.path))
}

#[cfg(test)]
mod tests;
