use core::any::TypeId;

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, Plugin, PostUpdate};
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    entity::Entity,
    lifecycle::Insert,
    name::Name,
    observer::On,
    query::{Changed, Or, With},
    reflect::AppTypeRegistry,
    schedule::{common_conditions::resource_exists, IntoScheduleConfigs},
    system::{Commands, Local, Query, Res, ResMut},
    world::World,
};
use bevy_gizmos::transform_gizmo::{TransformGizmoState, TransformGizmoSystems};
use bevy_inspector::{
    details_panel::{
        field_entries, sync_details_panel, write_field, ComponentKey, FieldEdit, FieldEntry,
        FieldValue,
    },
    entity_tree::sync_entity_tree,
    DetailsGroup, InspectorDetails, InspectorSelection, InspectorSource, InspectorStandIn,
    InspectorTreeRoots,
};
use bevy_log::warn;
use bevy_reflect::{GetPath, Reflect, TypePath, TypeRegistration, TypeRegistry};
use bevy_scene_document::{
    edit_component, rename_scene_entity, scene_parts, value_to_bsn, BsnValue, PreviewOf,
    SceneDocument, SceneDocumentPlugin, SceneNode, ScenePart, ScenePreviews, SceneProblems,
};
use bevy_transform::components::Transform;

/// Shows and edits the open scene of [`bevy_scene_document`] in the panels of the inspector.
///
/// The entity tree shows only the entities of the scene, below a row with the [`SceneTitle`]. The
/// details panel shows what an entity is written with, and an edit is written into the scene. A click
/// on the preview in the viewport selects the entity it was spawned for, and moving it with the
/// handles changes its [`Transform`] in the scene.
///
/// This is for a program that edits scene files, so `DefaultPlugins` does not add it.
#[derive(Default)]
pub struct EditorScenePlugin;

/// The text above the entities of an open scene in the entity tree, on the entity with the
/// [`SceneDocument`].
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneTitle(pub String);

const NO_SCENE: &str = "No scene open";

impl Plugin for EditorScenePlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<SceneDocumentPlugin>() {
            app.add_plugins(SceneDocumentPlugin);
        }
        app.insert_resource(InspectorTreeRoots {
            roots: Vec::new(),
            label: NO_SCENE.into(),
        })
        .add_observer(stand_in_for_scene)
        .add_observer(edit_scene)
        .add_systems(
            PostUpdate,
            (
                show_scene_in_tree.before(sync_entity_tree),
                show_scene_details.before(sync_details_panel),
                write_dragged_transform
                    .run_if(resource_exists::<TransformGizmoState>)
                    .after(TransformGizmoSystems),
            ),
        );
    }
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

fn show_scene_in_tree(
    scenes: Query<(Entity, Option<&SceneTitle>), With<SceneDocument>>,
    mut tree: ResMut<InspectorTreeRoots>,
) {
    let mut roots = scenes.iter().map(|(root, _)| root).collect::<Vec<_>>();
    roots.sort_unstable();
    let title = scenes.iter().find_map(|(_, title)| title);
    let label = match (title, roots.is_empty()) {
        (Some(title), _) => title.0.clone(),
        (None, false) => "Scene".into(),
        (None, true) => NO_SCENE.into(),
    };
    tree.set_if_neq(InspectorTreeRoots { roots, label });
}

type SceneChanged = Or<(
    Changed<SceneNode>,
    Changed<SceneProblems>,
    Changed<ScenePreviews>,
)>;

fn show_scene_details(
    world: &World,
    selection: Res<InspectorSelection>,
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
        && (changed.contains(entity) || !details.contains(entity))
    {
        commands
            .entity(entity)
            .insert(InspectorDetails(details_groups(world, entity)));
    }
    for entity in details.iter().filter(|entity| Some(*entity) != selected) {
        commands.entity(entity).remove::<InspectorDetails>();
    }
}

fn details_groups(world: &World, entity: Entity) -> Vec<DetailsGroup> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let problems = world.get::<SceneProblems>(entity);
    let problem_of = |entry: usize| {
        let problem = problems?.0.iter().find(|problem| problem.entry == entry)?;
        Some(FieldEntry::text("problem", problem.message.clone()))
    };
    scene_parts(world, entity)
        .into_iter()
        .filter_map(|part| {
            Some(match part {
                ScenePart::Name { name, .. } => DetailsGroup {
                    key: Name::type_path().into(),
                    name: "Name".into(),
                    fields: field_entries(&name, &registry),
                },
                ScenePart::Include { entry, path } => DetailsGroup {
                    key: entry_key(entry),
                    name: "Included scene".into(),
                    fields: core::iter::once(FieldEntry::text("path", path))
                        .chain(problem_of(entry))
                        .collect(),
                },
                ScenePart::Component(part) => {
                    let table = registry.get(part.component)?.type_info().type_path_table();
                    DetailsGroup {
                        key: table.path().into(),
                        name: table.short_path().into(),
                        fields: component_fields(part.value(), &registry),
                    }
                }
                ScenePart::Unresolved {
                    entry,
                    name,
                    fields,
                } => DetailsGroup {
                    key: entry_key(entry),
                    name,
                    fields: problem_of(entry)
                        .into_iter()
                        .chain(
                            fields
                                .into_iter()
                                .map(|(label, value)| FieldEntry::text(&label, value)),
                        )
                        .collect(),
                },
            })
        })
        .collect()
}

fn component_fields(value: &dyn Reflect, registry: &TypeRegistry) -> Vec<FieldEntry> {
    let mut fields = field_entries(value.as_partial_reflect(), registry);
    for field in &mut fields {
        let FieldValue::Label(label) = &mut field.value else {
            continue;
        };
        let held = match field.path.is_empty() {
            true => Some(value.as_partial_reflect()),
            false => value.reflect_path(field.path.as_str()).ok(),
        };
        if let Some(Ok(BsnValue::String(path))) = held.map(|held| value_to_bsn(held, registry)) {
            *label = path;
        }
    }
    fields
}

fn entry_key(entry: usize) -> ComponentKey {
    format!("#entry {entry}").as_str().into()
}

fn edit_scene(edit: On<FieldEdit>, nodes: Query<(), With<SceneNode>>, mut commands: Commands) {
    if edit.source != InspectorSource::Local || !nodes.contains(edit.entity) {
        return;
    }
    let edit = edit.event().clone();
    commands.queue(move |world: &mut World| {
        if let Err(error) = write_edit(world, &edit) {
            warn!("`{}` was not changed: {error}", edit.component);
        }
    });
}

fn write_edit(world: &mut World, edit: &FieldEdit) -> Result<(), String> {
    if edit.component == Name::type_path() {
        let FieldValue::Text(name) = &edit.value else {
            return Err("a name is a text".into());
        };
        return rename_scene_entity(world, edit.entity, name).map_err(|error| error.to_string());
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let component = registry
        .read()
        .get_with_type_path(&edit.component)
        .map(TypeRegistration::type_id)
        .ok_or("the type is not registered")?;
    let mut written = false;
    edit_component(world, edit.entity, component, |value| {
        written = write_field(value, &edit.path, &edit.value, &registry.read());
    })
    .map_err(|error| error.to_string())?;
    written
        .then_some(())
        .ok_or_else(|| format!("the value does not fit `{}`", edit.path))
}

/// Writes the [`Transform`] of an entity in the preview into the scene while it is dragged by the
/// handles, and once more when that ends.
fn write_dragged_transform(
    gizmo: Res<TransformGizmoState>,
    previews: Query<(&PreviewOf, &Transform)>,
    mut dragged: Local<Option<Entity>>,
    mut commands: Commands,
) {
    let current = gizmo.entity.filter(|_| gizmo.active);
    let last = dragged.take();
    *dragged = current;
    let Some((preview, transform)) = current
        .or(last)
        .and_then(|entity| previews.get(entity).ok())
    else {
        return;
    };
    let (entity, transform) = (preview.0, *transform);
    commands.queue(move |world: &mut World| {
        let result = edit_component(world, entity, TypeId::of::<Transform>(), |value| {
            if let Some(value) = value.downcast_mut::<Transform>() {
                *value = transform;
            }
        });
        if let Err(error) = result {
            warn!("The entity was not moved: {error}");
        }
    });
}

#[cfg(test)]
mod tests;
