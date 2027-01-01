use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::{prelude::*, reflect::AppTypeRegistry};
use bevy_gizmos::transform_gizmo::TransformGizmoState;
use bevy_operations::remote::{invalid_params, read_params};
use bevy_reflect::{
    enums::VariantInfo, prelude::ReflectDefault, NamedField, PartialReflect, ReflectRef, TypeInfo,
    UnnamedField,
};
use bevy_remote::{
    schemas::{
        index::{SchemaField, TypeSchema},
        reflect_json::value_to_json,
    },
    BrpResult,
};
use bevy_scene_document::{
    entities_in_list, field_sources, scene_parts, scene_text as text_of, FieldSource,
    SceneComponent, SceneDocument, SceneHistory, SceneNode, ScenePart, SceneProblems, SceneTypes,
};
use bevy_ui_widgets::ModalDialog;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::entities::{document_label, entity_named, path_of, scene_named, EntityScope};
use crate::{
    is_document_unsaved,
    scene::{addable_components, selected_entities, type_path_of},
    EditorDocument, EditorDocuments, FileTypes, ProjectFiles, RecoveryProblem,
};

/// How many files and types are listed unless the request has a `limit`.
const LIST_LIMIT: usize = 500;

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct SceneParams {
    document: Option<String>,
    entity: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct TreeParams {
    document: Option<String>,
    entity: Option<String>,
    /// How many levels below the entity are listed.
    depth: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct SearchParams {
    search: String,
    #[serde(rename = "type")]
    ty: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct NoParams {}

/// The scene that a request is about, and its entity or the root.
fn find(world: &World, document: Option<&str>, entity: Option<&str>) -> BrpResult<Entity> {
    let has_id = entity.is_some_and(|entity| entity.parse::<Entity>().is_ok());
    if let (Some(entity), None, true) = (entity, document, has_id) {
        let found = entity_named(world, entity, EntityScope::Any)?;
        if world.get::<SceneNode>(found).is_some() {
            return Ok(found);
        }
    }
    let scene = scene_named(world, document)?;
    match entity {
        Some(entity) => entity_named(world, entity, EntityScope::Scene(scene)),
        None => Ok(scene),
    }
}

pub(super) fn status(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let NoParams {} = read_params(params)?;
    let mut dialogs = world.query_filtered::<(), With<ModalDialog>>();
    let has_dialog = dialogs.iter(world).next().is_some();
    let documents = world.get_resource::<EditorDocuments>();
    let active = documents.and_then(EditorDocuments::active);
    let describe = |document: Entity| {
        let open = world.get::<EditorDocument>(document)?;
        let history = world.get::<SceneHistory>(document);
        Some(json!({
            "id": document,
            "name": open.name,
            "location": open.location,
            "note": open.note,
            "active": Some(document) == active,
            "unsaved": is_document_unsaved(world, document),
            "scene": world.get::<SceneDocument>(document).is_some(),
            "undo": history.and_then(SceneHistory::undo_label),
            "redo": history.and_then(SceneHistory::redo_label),
        }))
    };
    let documents = documents.into_iter().flat_map(EditorDocuments::iter);
    let selected = selected_entities(world)
        .filter(|entity| world.get::<SceneNode>(*entity).is_some())
        .map(|entity| json!({ "id": entity, "path": path_of(world, entity) }));
    let gizmo = world.get_resource::<TransformGizmoState>();
    Ok(json!({
        "documents": documents.filter_map(describe).collect::<Vec<_>>(),
        "selected": selected.collect::<Vec<_>>(),
        "dragging": gizmo.is_some_and(|gizmo| gizmo.active),
        "dialog": has_dialog,
    }))
}

pub(super) fn scene_tree(In(params): In<Option<Value>>, world: &World) -> BrpResult {
    let TreeParams {
        document,
        entity,
        depth,
    } = read_params(params)?;
    let start = find(world, document.as_deref(), entity.as_deref())?;
    let root = bevy_scene_document::scene_root(world, start).unwrap_or(start);
    Ok(json!({
        "document": root,
        "location": document_label(world, root),
        "path": path_of(world, start),
        "tree": tree(world, start, depth.unwrap_or(usize::MAX)),
    }))
}

fn tree(world: &World, entity: Entity, depth: usize) -> Value {
    let mut described = Map::new();
    described.insert("id".into(), json!(entity));
    let Some(node) = world.get::<SceneNode>(entity) else {
        return described.into();
    };
    described.insert("name".into(), json!(node.name()));
    if node.name().is_none() {
        described.insert("label".into(), node.label().into());
    }
    if let Some(path) = include_of(world, entity) {
        described.insert("includes".into(), path.into());
    }
    let names = component_names(world, entity);
    described.insert("components".into(), names.into());
    let below = below(world, entity, node);
    if below.is_empty() {
        return described.into();
    }
    if depth == 0 {
        described.insert("children_left_out".into(), below.len().into());
        return described.into();
    }
    let children = below.into_iter().map(|(list, child)| {
        let mut child = tree(world, child, depth - 1);
        if list != "Children" {
            child["list"] = list.into();
        }
        child
    });
    described.insert("children".into(), children.collect());
    described.into()
}

/// The entities directly below another one, with the name of the scene list that they are in.
fn below(world: &World, entity: Entity, node: &SceneNode) -> Vec<(String, Entity)> {
    let lists = node.lists().enumerate();
    lists
        .flat_map(|(index, (_, path))| {
            let name = path.to_type_path();
            let below = entities_in_list(world, entity, index).into_iter();
            below.map(move |entity| (name.clone(), entity))
        })
        .collect()
}

fn include_of(world: &World, entity: Entity) -> Option<String> {
    scene_parts(world, entity)
        .into_iter()
        .find_map(|part| match part {
            ScenePart::Include { path, .. } => Some(path),
            _ => None,
        })
}

fn component_names(world: &World, entity: Entity) -> Vec<String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let types = world.get_resource::<SceneTypes>();
    let parts = scene_parts(world, entity).into_iter();
    parts
        .filter_map(|part| match part {
            ScenePart::Component(part) => {
                let info = registry.get(part.component)?.type_info();
                Some(info.type_path_table().short_path().to_string())
            }
            ScenePart::Described(part) => {
                let ty = types.and_then(|types| types.get(&part.type_path));
                Some(ty.map_or(part.type_path.clone(), |ty| ty.short_path().to_string()))
            }
            ScenePart::Unresolved { name, .. } => Some(name),
            _ => None,
        })
        .collect()
}

pub(super) fn scene_entity(In(params): In<Option<Value>>, world: &World) -> BrpResult {
    let SceneParams { document, entity } = read_params(params)?;
    let entity = find(world, document.as_deref(), entity.as_deref())?;
    let node = world
        .get::<SceneNode>(entity)
        .ok_or_else(|| invalid_params("The entity is not in a scene"))?;
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut components = Vec::new();
    let mut unresolved = Vec::new();
    for part in scene_parts(world, entity) {
        let (component, value): (_, &dyn PartialReflect) = match &part {
            ScenePart::Component(part) => (
                SceneComponent::Own(part.component),
                part.value().as_partial_reflect(),
            ),
            ScenePart::Described(part) => (
                SceneComponent::Described(part.type_path.clone()),
                part.value(),
            ),
            ScenePart::Unresolved { name, fields, .. } => {
                unresolved.push(json!({ "name": name, "fields": fields }));
                continue;
            }
            _ => continue,
        };
        components.push(json!({
            "type": type_path_of(world, &component),
            "value": value_to_json(value, &registry),
            "from": sources(world, entity, &component, value),
        }));
    }
    let problems = world.get::<SceneProblems>(entity);
    let problems = problems.into_iter().flat_map(|problems| &problems.0);
    let below = below(world, entity, node).into_iter();
    let below = below.map(|(list, child)| {
        let node = world.get::<SceneNode>(child);
        json!({ "id": child, "name": node.and_then(SceneNode::name), "list": list })
    });
    Ok(json!({
        "id": entity,
        "name": node.name(),
        "label": node.label(),
        "path": path_of(world, entity),
        "parent": match world.get::<SceneDocument>(entity) {
            Some(_) => None,
            None => world.get::<ChildOf>(entity).map(ChildOf::parent),
        },
        "includes": include_of(world, entity),
        "components": components,
        "not_known": unresolved,
        "problems": problems.map(|problem| &problem.message).collect::<Vec<_>>(),
        "children": below.collect::<Vec<_>>(),
    }))
}

/// Where the fields of a component come from. Those that have their default are left out, and all of it
/// is one text for a component without named fields.
fn sources(
    world: &World,
    entity: Entity,
    component: &SceneComponent,
    value: &dyn PartialReflect,
) -> Value {
    let mut paths = Vec::new();
    field_paths(value, &mut String::new(), &mut paths);
    let Ok(sources) = field_sources(world, entity, component, value, &paths) else {
        return Value::Null;
    };
    let named = sources.into_iter().zip(paths).filter_map(|(source, path)| {
        let source = match source {
            FieldSource::Written => "written",
            FieldSource::Included => "included",
            FieldSource::Unknown => "unknown",
            FieldSource::Default if path.is_empty() => "default",
            FieldSource::Default => return None,
        };
        Some((path, Value::from(source)))
    });
    let mut named = named.collect::<Map<_, _>>();
    named.remove("").unwrap_or(Value::Object(named))
}

/// The paths of the fields that are not structs themselves.
fn field_paths(value: &dyn PartialReflect, path: &mut String, paths: &mut Vec<String>) {
    match value.reflect_ref() {
        ReflectRef::Struct(fields) if fields.field_len() > 0 => {
            for (name, field) in fields.iter_fields() {
                let length = path.len();
                if length > 0 {
                    path.push('.');
                }
                path.push_str(name);
                field_paths(field, path, paths);
                path.truncate(length);
            }
        }
        _ => paths.push(path.clone()),
    }
}

pub(super) fn scene_text(In(params): In<Option<Value>>, world: &World) -> BrpResult {
    let SceneParams { document, entity } = read_params(params)?;
    let entity = find(world, document.as_deref(), entity.as_deref())?;
    let text = text_of(world, entity).ok_or_else(|| invalid_params("It is not in a scene"))?;
    let text = text.map_err(|error| invalid_params(format!("It has no text: {error}")))?;
    Ok(json!({ "text": text }))
}

pub(super) fn assets(In(params): In<Option<Value>>, world: &World) -> BrpResult {
    let SearchParams { search, ty, limit } = read_params(params)?;
    let files = world
        .get_resource::<ProjectFiles>()
        .ok_or_else(|| invalid_params("No folder with files is open"))?;
    let types = world.resource::<FileTypes>();
    if let Some(ty) = &ty
        && types.get(ty).is_none()
    {
        let known = types.iter().map(|(key, _)| key).collect::<Vec<_>>();
        let known = known.join("`, `");
        return Err(invalid_params(format!(
            "There is no file type `{ty}`, only `{known}`"
        )));
    }
    let search = search.to_lowercase();
    let found = files.read_files().into_iter().filter_map(|file| {
        let known = types.of(&file.path);
        let key = known.map(|(key, _)| key);
        let is_found = file.path.to_lowercase().contains(&search)
            && ty.as_ref().is_none_or(|ty| Some(ty.as_str()) == key);
        is_found.then(|| {
            json!({
                "path": file.path,
                "type": key,
                "placeable": known.is_some_and(|(_, ty)| ty.is_placeable()),
            })
        })
    });
    Ok(limited("files", found.collect(), limit))
}

/// The first `limit` of `found` under `name`, and how many there are.
fn limited(name: &str, mut found: Vec<Value>, limit: Option<usize>) -> Value {
    let count = found.len();
    found.truncate(limit.unwrap_or(LIST_LIMIT));
    json!({ name: found, "found": count })
}

pub(super) fn types(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let SearchParams { search, ty, limit } = read_params(params)?;
    if let Some(name) = ty {
        return describe_type(world, &name);
    }
    let search = search.to_lowercase();
    let types = addable_components(world, &[]).into_iter();
    let types = types.filter(|ty| ty.type_path.to_lowercase().contains(&search));
    let types =
        types.map(|ty| json!({ "type": ty.type_path, "name": ty.name, "requires": ty.requires }));
    Ok(limited("types", types.collect(), limit))
}

/// Describes the type with the type path or the short name `name`.
fn describe_type(world: &World, name: &str) -> BrpResult {
    let registry = world.resource::<AppTypeRegistry>().read();
    let types = world.get_resource::<SceneTypes>();
    let own = registry
        .get_with_type_path(name)
        .or_else(|| registry.get_with_short_type_path(name));
    let own = own.and_then(|own| match types {
        Some(types) => types.own_type(&registry, own.type_info().type_path()),
        None => Some(own),
    });
    if let Some(own) = own {
        let mut described = describe_own(own.type_info());
        if let Some(default) = own.data::<ReflectDefault>() {
            let default = default.default();
            described["default"] = value_to_json(default.as_partial_reflect(), &registry);
        }
        return Ok(described);
    }
    let described = types.and_then(|types| types.get(name)).or_else(|| {
        let mut named = types?.iter().filter(|ty| ty.short_path() == name);
        named.next().filter(|_| named.next().is_none())
    });
    described
        .map(describe_described)
        .ok_or_else(|| invalid_params(format!("No type, or more than one, has the name `{name}`")))
}

fn describe_own(info: &TypeInfo) -> Value {
    let path = info.type_path_table();
    let mut described = json!({ "type": path.path(), "name": path.short_path() });
    let named = |fields: &mut dyn Iterator<Item = &NamedField>| {
        let fields = fields.map(|field| json!({ "name": field.name(), "type": field.type_path() }));
        fields.collect::<Vec<_>>()
    };
    let unnamed = |fields: &mut dyn Iterator<Item = &UnnamedField>| {
        fields.map(UnnamedField::type_path).collect::<Vec<_>>()
    };
    let kind = match info {
        TypeInfo::Struct(info) => {
            described["fields"] = named(&mut info.iter()).into();
            "struct"
        }
        TypeInfo::TupleStruct(info) => {
            described["items"] = unnamed(&mut info.iter()).into();
            "tuple"
        }
        TypeInfo::Tuple(info) => {
            described["items"] = unnamed(&mut info.iter()).into();
            "tuple"
        }
        TypeInfo::List(info) => {
            described["item"] = info.item_ty().path().into();
            "list"
        }
        TypeInfo::Array(info) => {
            described["item"] = info.item_ty().path().into();
            "array"
        }
        TypeInfo::Enum(info) => {
            let variants = info.iter().map(|variant| match variant {
                VariantInfo::Unit(_) => json!({ "name": variant.name() }),
                VariantInfo::Struct(fields) => {
                    json!({ "name": variant.name(), "fields": named(&mut fields.iter()) })
                }
                VariantInfo::Tuple(fields) => {
                    json!({ "name": variant.name(), "items": unnamed(&mut fields.iter()) })
                }
            });
            described["variants"] = variants.collect();
            "enum"
        }
        _ => "value",
    };
    described["kind"] = kind.into();
    described
}

fn describe_described(ty: TypeSchema<'_>) -> Value {
    let fields = |fields: &mut dyn Iterator<Item = SchemaField<'_>>| {
        let fields = fields
            .map(|field| json!({ "name": field.name, "type": field.ty.map(|ty| ty.type_path()) }));
        fields.collect::<Vec<_>>()
    };
    let variants = ty
        .variants()
        .map(|variant| json!({ "name": variant.name, "fields": fields(&mut variant.fields()) }));
    let variants = variants.collect::<Vec<_>>();
    let mut described = json!({
        "type": ty.type_path(),
        "name": ty.short_path(),
        "kind": format!("{:?}", ty.kind()).to_lowercase(),
    });
    match variants.is_empty() {
        true => described["fields"] = fields(&mut ty.fields()).into(),
        false => described["variants"] = variants.into(),
    }
    if let Some(items) = ty.items() {
        described["item"] = items.type_path().into();
    }
    if let Some(default) = ty.default_value() {
        described["default"] = default.clone();
    }
    described
}

/// Something that is wrong, as the method `editor.problems` lists it.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct EditorProblem {
    /// What it is about, such as `scene`.
    pub kind: String,
    /// What is wrong, in one line.
    pub message: String,
    /// More about it, or an empty text.
    pub details: String,
    /// The file that it is in.
    pub file: Option<String>,
    /// The line in the file, counted from 1.
    pub line: Option<u32>,
    /// The column in the line, counted from 1.
    pub column: Option<u32>,
    /// The entity of an open scene that it is about.
    pub entity: Option<Entity>,
}

/// Where the method `editor.problems` gets its answer from.
#[derive(Resource, Clone, Default)]
pub struct EditorProblems(pub(super) Vec<fn(&mut World) -> Vec<EditorProblem>>);

pub(super) fn problems(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let NoParams {} = read_params(params)?;
    let sources = world.resource::<EditorProblems>().clone();
    let problems = sources.0.iter().flat_map(|source| source(world));
    Ok(json!({ "problems": problems.collect::<Vec<_>>() }))
}

/// Why unsaved changes cannot be copied or restored.
pub(super) fn recovery_problems(world: &mut World) -> Vec<EditorProblem> {
    let problem = world.get_resource::<RecoveryProblem>();
    let problem = problem.and_then(|problem| problem.0.clone());
    let problem = problem.map(|problem| EditorProblem {
        kind: "recovery".into(),
        message: problem.message,
        details: problem.details,
        ..Default::default()
    });
    problem.into_iter().collect()
}

/// What is wrong with the entries of the open scenes.
pub(super) fn scene_problems(world: &mut World) -> Vec<EditorProblem> {
    let mut found = world.query::<(Entity, &SceneProblems)>();
    let found = found
        .iter(world)
        .map(|(entity, problems)| (entity, problems.0.clone()))
        .collect::<Vec<_>>();
    let mut listed = Vec::new();
    for (entity, problems) in found {
        let Some(root) = bevy_scene_document::scene_root(world, entity) else {
            continue;
        };
        for problem in problems {
            listed.push(EditorProblem {
                kind: "scene".into(),
                message: format!("{}: {}", path_of(world, entity), problem.message),
                file: Some(document_label(world, root)),
                line: problem.location.map(|location| location.line),
                column: problem.location.map(|location| location.column),
                entity: Some(entity),
                ..Default::default()
            });
        }
    }
    listed
}
