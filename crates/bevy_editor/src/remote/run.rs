use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::time::Duration;
use std::time::Instant;

use bevy_app::AppExit;
use bevy_ecs::{message::Messages, prelude::*};
use bevy_gizmos::transform_gizmo::TransformGizmoState;
use bevy_operations::{
    prelude::*,
    remote::{self, invalid_params, read_args, read_params, run_for_reply, OPERATION_UNAVAILABLE},
    run::OperationError,
};
use bevy_remote::{schemas::reflect_json::value_to_json, BrpError, BrpResult};
use bevy_scene_document::{edit_scene, RefusedEdit, SceneEdit};
use bevy_ui_widgets::ModalDialog;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::entities::{entity_named, no_scene, EntityScope};
use crate::{
    scene::{active_scene, select_entities, selected_entities},
    write_handle_drag, SceneEditOperations, Unattended,
};

/// The error code of an operation that would have asked a person something.
const OPERATION_ASKS: i16 = -23603;

/// The time in which the answer to the request that ends the program is sent.
const EXIT_DELAY: Duration = Duration::from_millis(250);

/// The operations that scripts cannot run, with the reason.
#[derive(Resource, Clone, Debug, Default)]
pub struct RemoteRefusals(pub(super) BTreeMap<&'static str, String>);

/// The end of the program that a script asked for, once its answer is sent.
#[derive(Resource)]
pub(super) struct LateExit {
    exit: AppExit,
    at: Instant,
}

pub(super) fn exit_late(
    late: Res<LateExit>,
    mut exits: MessageWriter<AppExit>,
    mut commands: Commands,
) {
    if Instant::now() >= late.at {
        exits.write(late.exit.clone());
        commands.remove_resource::<LateExit>();
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    operation: String,
    #[serde(default)]
    parameters: Map<String, Value>,
    /// The name for what the entry makes.
    #[serde(rename = "as")]
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListParams {
    operations: Vec<Entry>,
    label: Option<String>,
}

/// What the entries of a list made so far.
#[derive(Default)]
struct Made {
    entities: Vec<Vec<Entity>>,
    names: BTreeMap<String, usize>,
}

impl Made {
    /// The entity that `reference`, a text such as `$door`, `$0` or `$copies[1]`, stands for.
    fn find(&self, reference: &str) -> Result<Entity, String> {
        let (name, item) = match reference
            .strip_suffix(']')
            .and_then(|it| it.split_once('['))
        {
            Some((name, item)) => (name, Some(item)),
            None => (reference, None),
        };
        let index = self.names.get(name).copied().or_else(|| name.parse().ok());
        let made = index
            .and_then(|index| self.entities.get(index))
            .ok_or_else(|| format!("No entry before this one is `${name}`"))?;
        let entity = match item {
            Some(item) => item.parse().ok().and_then(|item: usize| made.get(item)),
            None if made.len() > 1 => {
                return Err(format!(
                    "`${name}` made {} entities. Choose one, such as `${name}[0]`",
                    made.len()
                ))
            }
            None => made.first(),
        };
        entity
            .copied()
            .ok_or_else(|| format!("`${reference}` is not an entity that was made"))
    }
}

pub(super) fn list_operations(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let mut answer = remote::list_operations(world, params)?;
    let refusals = world.resource::<RemoteRefusals>();
    let edits = world.get_resource::<SceneEditOperations>();
    let listed = answer["operations"].as_array_mut();
    for operation in listed.into_iter().flatten() {
        let id = operation["id"].as_str().unwrap_or_default().to_string();
        if let Some(reason) = refusals.0.get(id.as_str()) {
            operation["available"] = false.into();
            operation["reason"] = reason.clone().into();
        }
        operation["in_lists"] = edits.is_some_and(|edits| edits.contains(&id)).into();
    }
    Ok(answer)
}

pub(super) fn run_operation(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RunParams {
        operation: String,
        #[serde(default)]
        parameters: Map<String, Value>,
    }
    let RunParams {
        operation,
        parameters,
    } = read_params(params)?;
    check_drag(world)?;
    let value = unattended(world, |world| {
        run_entry(world, &operation, parameters, None)
    })?;
    Ok(match value {
        Some((value, _)) => json!({ "value": value }),
        None => json!({}),
    })
}

/// Runs `run` while no dialog is opened. If it ends the program, that happens a moment later.
fn unattended<R>(world: &mut World, run: impl FnOnce(&mut World) -> R) -> R {
    world.init_resource::<Unattended>();
    let result = run(world);
    world.remove_resource::<Unattended>();
    let exits = world.get_resource_mut::<Messages<AppExit>>();
    let exit = exits.and_then(|mut exits| exits.drain().last());
    if let Some(exit) = exit {
        let at = Instant::now() + EXIT_DELAY;
        world.insert_resource(LateExit { exit, at });
    }
    result
}

fn is_scene_edit(world: &World, id: &str) -> bool {
    let edits = world.get_resource::<SceneEditOperations>();
    edits.is_some_and(|edits| edits.contains(id))
}

fn check_drag(world: &World) -> BrpResult<()> {
    let gizmo = world.get_resource::<TransformGizmoState>();
    if gizmo.is_some_and(|gizmo| gizmo.active) {
        return Err(error(
            OPERATION_UNAVAILABLE,
            "Somebody is dragging the handles in the viewport. Try again in a moment",
        ));
    }
    Ok(())
}

/// Runs an operation and returns its reply, also as the entities that it made.
fn run_entry(
    world: &mut World,
    id: &str,
    mut parameters: Map<String, Value>,
    made: Option<&Made>,
) -> BrpResult<Option<(Value, Vec<Entity>)>> {
    if let Some(reason) = world.resource::<RemoteRefusals>().0.get(id) {
        let reason = format!("Scripts cannot run `{id}`: {reason}");
        return Err(error(OPERATION_UNAVAILABLE, reason));
    }
    find_entities(world, id, &mut parameters, made)?;
    let args = read_args(world, id, &parameters)?;
    let open = dialogs(world);
    let ran = run_for_reply(world, id, args);

    let mut has_asked = core::mem::take(&mut world.resource_mut::<Unattended>().asked);
    for dialog in dialogs(world) {
        if !open.contains(&dialog) {
            has_asked = true;
            world.despawn(dialog);
        }
    }
    if has_asked {
        return Err(asks(world, id, &parameters));
    }
    let (_, reply) = ran?;
    let Some(value) = reply.value else {
        return Ok(None);
    };
    let entities = match value.downcast_ref::<Entity>() {
        Some(entity) => Vec::from([*entity]),
        None => value
            .downcast_ref::<Vec<Entity>>()
            .cloned()
            .unwrap_or_default(),
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    let value = value_to_json(value.as_partial_reflect(), &registry);
    Ok(Some((value, entities)))
}

fn dialogs(world: &mut World) -> Vec<Entity> {
    let mut dialogs = world.query_filtered::<Entity, With<ModalDialog>>();
    dialogs.iter(world).collect()
}

fn asks(world: &World, id: &str, given: &Map<String, Value>) -> BrpError {
    let info = world.resource::<Operations>().get(id);
    let missing = info.into_iter().flat_map(OperationInfo::parameters);
    let missing = missing
        .map(OperationParam::name)
        .filter(|name| !given.contains_key(*name))
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>();
    let advice = match missing.is_empty() {
        true => "It can only be run by a person".to_string(),
        false => format!(
            "Answer it with the parameters it has: {}",
            missing.join(", ")
        ),
    };
    let message = format!("`{id}` asks a person something and was not run. {advice}");
    error(OPERATION_ASKS, message)
}

/// Puts the ids of the entities in the place of their paths and of references to other entries.
fn find_entities(
    world: &World,
    id: &str,
    parameters: &mut Map<String, Value>,
    made: Option<&Made>,
) -> BrpResult<()> {
    let info = world.get_resource::<Operations>();
    let info = info
        .and_then(|operations| operations.get(id))
        .ok_or_else(|| invalid_params(OperationError::Unknown(id.to_string().into())))?;
    let scope = match active_scene(world) {
        Some(scene) if is_scene_edit(world, id) => EntityScope::Scene(scene),
        _ => EntityScope::Any,
    };
    let params = info.parameters().iter();
    for param in params {
        let ty = param.type_info();
        let given = match parameters.get_mut(param.name()) {
            Some(Value::Array(items)) if ty.is::<Vec<Entity>>() => items.as_mut_slice(),
            Some(value) if ty.is::<Entity>() => core::slice::from_mut(value),
            _ => continue,
        };
        for value in given {
            let Value::String(text) = value else {
                continue;
            };
            let found = match (text.strip_prefix('$'), made) {
                (Some(reference), Some(made)) => made.find(reference).map_err(invalid_params),
                _ => entity_named(world, text, scope),
            };
            let entity = found.map_err(|error| BrpError {
                message: format!(
                    "The parameter `{}` is wrong: {}",
                    param.name(),
                    error.message
                ),
                ..error
            })?;
            *text = entity.to_string();
        }
    }
    Ok(())
}

/// Why a list was taken back.
struct ListError(BrpError);

impl From<RefusedEdit> for ListError {
    fn from(refused: RefusedEdit) -> Self {
        let message = format!("Nothing was changed. {refused}");
        Self(error(remote::OPERATION_CANCELED, message))
    }
}

pub(super) fn run_list(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let ListParams { operations, label } = read_params(params)?;
    let scene = active_scene(world).ok_or_else(no_scene)?;
    check_list(world, &operations)?;
    check_drag(world)?;
    let label = label.unwrap_or_else(|| match operations.len() {
        1 => "Run 1 Operation".to_string(),
        count => format!("Run {count} Operations"),
    });
    write_handle_drag(world);
    let selected = selected_entities(world).collect::<Vec<_>>();
    let result = unattended(world, |world| {
        edit_scene(world, scene, SceneEdit::new(label), |world| {
            let mut made = Made::default();
            let mut results = Vec::with_capacity(operations.len());
            for (index, entry) in operations.into_iter().enumerate() {
                let id = &entry.operation;
                let ran = run_entry(world, id, entry.parameters, Some(&made));
                let ran = ran.map_err(|error| ListError(failed_entry(index, id, error)))?;
                let (value, entities) = ran.unwrap_or_default();
                made.entities.push(entities);
                if let Some(name) = entry.name {
                    made.names.insert(name, index);
                }
                results.push(value);
            }
            Ok::<_, ListError>(json!({ "values": results }))
        })
    });
    result.map_err(|ListError(error)| {
        select_entities(world, selected);
        error
    })
}

fn failed_entry(index: usize, id: &str, error: BrpError) -> BrpError {
    let mut data = match error.data {
        Some(Value::Object(data)) => data,
        _ => Map::new(),
    };
    data.insert("entry".into(), index.into());
    data.insert("operation".into(), id.into());
    BrpError {
        code: error.code,
        message: format!(
            "Entry {index}, `{id}`, failed and nothing was changed. {}",
            error.message
        ),
        data: Some(data.into()),
    }
}

/// Finds mistakes that can be seen before anything runs.
fn check_list(world: &World, entries: &[Entry]) -> BrpResult<()> {
    let edits = world.resource::<SceneEditOperations>();
    let mut names = BTreeSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let id = &entry.operation;
        if !edits.contains(id) {
            let allowed = edits.iter().collect::<Vec<_>>().join("`, `");
            let problem = format!("It cannot be part of a list. These can: `{allowed}`");
            return Err(failed_entry(index, id, invalid_params(problem)));
        }
        if let Some(name) = &entry.name {
            let is_name = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
            if name.is_empty()
                || !name.chars().all(is_name)
                || name.starts_with(|letter: char| letter.is_ascii_digit())
            {
                let problem = format!(
                    "`{name}` cannot be the name of an entry. Use letters, digits and underscores"
                );
                return Err(failed_entry(index, id, invalid_params(problem)));
            }
            if !names.insert(name) {
                let problem = format!("Another entry has the name `{name}` already");
                return Err(failed_entry(index, id, invalid_params(problem)));
            }
        }
    }
    Ok(())
}

fn error(code: i16, message: impl Into<String>) -> BrpError {
    BrpError {
        code,
        message: message.into(),
        data: None,
    }
}
