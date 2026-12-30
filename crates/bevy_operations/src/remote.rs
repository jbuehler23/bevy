//! Lists and runs operations for clients of the Bevy Remote Protocol. See [`OperationsRemotePlugin`].
//!
//! Values are read and written as [`reflect_json`](bevy_remote::schemas::reflect_json) describes. An
//! [`Entity`] is its id as text, such as `"12v0"`.

use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, Plugin};
use bevy_ecs::{entity::Entity, prelude::*, reflect::AppTypeRegistry};
use bevy_reflect::{PartialReflect, TypeInfo};
use bevy_remote::{
    error_codes,
    schemas::{
        dynamic::OpaqueJson,
        reflect_json::{value_to_json, JsonReader},
    },
    BrpError, BrpResult, RemoteMethodHandler, RemoteMethods,
};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Map, Value};

use crate::{
    args::OperationArgs,
    operation::{OperationOutcome, OperationParam, OperationReply},
    registry::{OperationInfo, Operations},
    run::{OperationError, OperationsWorldExt},
};

/// The method that lists the operations, see [`list_operations`].
pub const LIST_OPERATIONS_METHOD: &str = "operations.list";

/// The method that runs an operation, see [`run_operation`].
pub const RUN_OPERATION_METHOD: &str = "operations.run";

/// The error code of an operation that cannot run now.
pub const OPERATION_UNAVAILABLE: i16 = -23601;

/// The error code of an operation that ran and was canceled.
pub const OPERATION_CANCELED: i16 = -23602;

/// Adds the methods [`LIST_OPERATIONS_METHOD`] and [`RUN_OPERATION_METHOD`] to a
/// [`RemotePlugin`](bevy_remote::RemotePlugin), which has to be added before this.
#[derive(Default)]
pub struct OperationsRemotePlugin;

impl Plugin for OperationsRemotePlugin {
    fn build(&self, app: &mut App) {
        let world = app.world_mut();
        let list =
            |In(params): In<Option<Value>>, world: &mut World| list_operations(world, params);
        let run = |In(params): In<Option<Value>>, world: &mut World| run_operation(world, params);
        let list = RemoteMethodHandler::Instant(Box::new(IntoSystem::into_system(list)));
        let run = RemoteMethodHandler::Instant(Box::new(IntoSystem::into_system(run)));
        let (list, run) = (list.register(world), run.register(world));
        let mut methods = world.resource_mut::<RemoteMethods>();
        methods.insert(LIST_OPERATIONS_METHOD, list);
        methods.insert(RUN_OPERATION_METHOD, run);
    }
}

/// The parameters of [`LIST_OPERATIONS_METHOD`].
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct ListParams {
    /// Only operations with this in their id or label.
    search: String,
}

/// The parameters of [`RUN_OPERATION_METHOD`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunParams {
    operation: String,
    #[serde(default)]
    parameters: Map<String, Value>,
}

/// Answers a request for the operations with the text `search` in their id or label, or for all of them.
pub fn list_operations(world: &mut World, params: Option<Value>) -> BrpResult {
    let ListParams { search } = read_params(params)?;
    let search = search.to_lowercase();
    let operations = world.get_resource::<Operations>();
    let operations = operations.into_iter().flat_map(Operations::iter);
    let found = operations
        .filter(|info| {
            info.id().to_lowercase().contains(&search)
                || info.label().to_lowercase().contains(&search)
        })
        .cloned()
        .collect::<Vec<_>>();
    let described = found.iter().map(|info| describe_operation(world, info));
    Ok(json!({ "operations": described.collect::<Vec<_>>() }))
}

/// Answers a request to run the operation `operation` with `parameters`.
pub fn run_operation(world: &mut World, params: Option<Value>) -> BrpResult {
    let RunParams {
        operation,
        parameters,
    } = read_params(params)?;
    let args = read_args(world, &operation, &parameters)?;
    run_with_args(world, &operation, args)
}

/// Runs the operation registered under `id` and returns what it replied with as `value`.
pub fn run_with_args(world: &mut World, id: &str, args: OperationArgs) -> BrpResult {
    let (_, reply) = run_for_reply(world, id, args)?;
    Ok(match reply.value {
        Some(value) => {
            let registry = world.resource::<AppTypeRegistry>().read();
            json!({ "value": value_to_json(value.as_partial_reflect(), &registry) })
        }
        None => json!({}),
    })
}

/// Runs the operation registered under `id`. That it cannot run and that it was canceled are errors.
pub fn run_for_reply(
    world: &mut World,
    id: &str,
    args: OperationArgs,
) -> BrpResult<(OperationOutcome, OperationReply)> {
    match world.run_operation_for_reply(id, args.clone()) {
        Ok((OperationOutcome::Canceled, reply)) => {
            let problem = reply.problem;
            let problem = problem.unwrap_or_else(|| "It did nothing".to_string());
            Err(BrpError {
                code: OPERATION_CANCELED,
                message: format!("`{id}` was canceled: {problem}"),
                data: None,
            })
        }
        Ok(ran) => Ok(ran),
        Err(OperationError::Unavailable(_)) => {
            let reason = world.operation_unavailable_reason(id, args);
            let reason = match reason.ok().flatten() {
                Some(reason) => format!("`{id}` cannot run now: {reason}"),
                None => format!("`{id}` cannot run now"),
            };
            Err(BrpError {
                code: OPERATION_UNAVAILABLE,
                message: reason,
                data: None,
            })
        }
        Err(error) => Err(BrpError {
            code: match error {
                OperationError::Unknown(_) | OperationError::Argument { .. } => {
                    error_codes::INVALID_PARAMS
                }
                _ => error_codes::INTERNAL_ERROR,
            },
            message: error.to_string(),
            data: None,
        }),
    }
}

/// Describes an operation and its parameters, and whether it can run now as `available`, with the
/// `reason` if not. That is left out if it depends on the parameters. `without_parameters` then says why
/// it cannot run without them.
pub fn describe_operation(world: &mut World, info: &OperationInfo) -> Value {
    let parameters = {
        let registry = world.resource::<AppTypeRegistry>().read();
        let describe = |param: &OperationParam| {
            let mut described = json!({
                "name": param.name(),
                "description": param.description(),
                "type": param.type_path(),
                "required": param.is_required(),
            });
            if let Some(default) = param.default_value() {
                described["default"] = value_to_json(default.as_partial_reflect(), &registry);
            }
            if let TypeInfo::Enum(info) = param.type_info() {
                described["variants"] = info.variant_names().into();
            }
            described
        };
        info.parameters().iter().map(describe).collect::<Vec<_>>()
    };
    let mut described = json!({
        "id": info.id(),
        "label": info.label(),
        "description": info.description(),
        "parameters": parameters,
    });
    if let Ok(available) = world.is_operation_available(info.id()) {
        let takes_parameters = !info.parameters().is_empty();
        if available || !takes_parameters {
            described["available"] = available.into();
        }
        if !available
            && let Ok(Some(reason)) =
                world.operation_unavailable_reason(info.id(), OperationArgs::new())
        {
            let key = match takes_parameters {
                true => "without_parameters",
                false => "reason",
            };
            described[key] = reason.into();
        }
    }
    described
}

/// Reads the arguments for the operation registered under `id`. An optional parameter can be `null`.
pub fn read_args(
    world: &World,
    id: &str,
    parameters: &Map<String, Value>,
) -> BrpResult<OperationArgs> {
    let info = world
        .get_resource::<Operations>()
        .and_then(|operations| operations.get(id))
        .ok_or_else(|| invalid_params(OperationError::Unknown(id.to_string().into())))?;
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut args = OperationArgs::new();
    for (name, json) in parameters {
        let param = info.parameters().iter().find(|param| param.name() == name);
        let Some(param) = param else {
            let names = info.parameters().iter().map(OperationParam::name);
            let names = names.collect::<Vec<_>>();
            return Err(invalid_params(match names.is_empty() {
                true => format!("`{id}` has no parameters"),
                false => format!(
                    "`{id}` has no parameter `{name}`, only `{}`",
                    names.join("`, `")
                ),
            }));
        };
        if json.is_null() && param.is_optional() {
            continue;
        }
        let wrong = |problem: String| {
            invalid_params(format!(
                "The parameter `{name}` of `{id}` is wrong: {problem}"
            ))
        };
        let entity = |json: &Value| {
            let entity = json.as_str().and_then(|text| text.parse::<Entity>().ok());
            entity.ok_or_else(|| {
                wrong(format!(
                    "Expected the id of an entity such as \"12v0\", not {json}"
                ))
            })
        };
        let value: Box<dyn PartialReflect> = if param.type_info().is::<OpaqueJson>() {
            Box::new(OpaqueJson(Some(json.clone())))
        } else if param.type_info().is::<Entity>() {
            Box::new(entity(json)?)
        } else if param.type_info().is::<Vec<Entity>>() {
            let entities = json
                .as_array()
                .ok_or_else(|| wrong(format!("Expected a list of entities, not {json}")))?;
            Box::new(entities.iter().map(entity).collect::<BrpResult<Vec<_>>>()?)
        } else {
            JsonReader::new(&registry)
                .read(param.type_info().type_id(), json)
                .map_err(|error| wrong(error.to_string()))?
                .into_partial_reflect()
        };
        args.set_reflect(name.clone(), value);
    }
    Ok(args)
}

/// Reads the parameters of a method. Missing ones are read like an empty object.
pub fn read_params<T: DeserializeOwned>(params: Option<Value>) -> BrpResult<T> {
    let params = params.filter(|params| !params.is_null());
    serde_json::from_value(params.unwrap_or_else(|| json!({}))).map_err(invalid_params)
}

/// The error for a request with wrong parameters.
pub fn invalid_params(problem: impl ToString) -> BrpError {
    BrpError {
        code: error_codes::INVALID_PARAMS,
        message: problem.to_string(),
        data: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::*;
    use bevy_math::Vec3;
    use bevy_reflect::{prelude::ReflectDefault, Reflect};
    use bevy_remote::RemotePlugin;

    #[derive(Reflect, Clone, Copy, Debug, Default, PartialEq)]
    #[reflect(Default)]
    enum Side {
        #[default]
        Left,
        Right,
    }

    struct Place;

    impl Operation for Place {
        const ID: &'static str = "test.place";
        const LABEL: &'static str = "Place";
        const DESCRIPTION: &'static str = "Places something";
        const PARAMETERS: &'static [OperationParam] = &[
            OperationParam::new::<Vec3>("at", "Where"),
            OperationParam::with_default::<Side>("side", "On which side", &|| Side::Right),
            OperationParam::new::<Entity>("below", "The parent").optional(),
        ];

        fn system() -> OperationSystem {
            OperationSystem::new(
                |InRef(args): InRef<OperationArgs>, mut reply: ResMut<OperationReply>| {
                    let at = *args.required::<Vec3>("at");
                    if at.y < 0.0 {
                        reply.set_problem("That is below the ground");
                        return OperationOutcome::Canceled;
                    }
                    let side = *args.required::<Side>("side");
                    let below = args.get::<Entity>("below").copied();
                    reply.set_value((at.x, side == Side::Left, below));
                    OperationOutcome::Finished
                },
            )
        }
    }

    struct Never;

    impl Operation for Never {
        const ID: &'static str = "test.never";
        const LABEL: &'static str = "Never";

        fn system() -> OperationSystem {
            OperationSystem::new(|_: InRef<OperationArgs>| OperationOutcome::Finished)
        }

        fn run_if() -> Option<AvailabilitySystem> {
            Some(AvailabilitySystem::new(|_: InRef<OperationArgs>| false))
        }

        fn unavailable_reason() -> Option<ReasonSystem> {
            Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
                Some("It is never the time".into())
            }))
        }
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((
            RemotePlugin::empty(),
            OperationsPlugin,
            OperationsRemotePlugin,
        ))
        .register_type::<Vec3>()
        .register_type::<Side>()
        .register_operation::<Place>()
        .register_operation::<Never>();
        app
    }

    fn run(app: &mut App, params: Value) -> BrpResult {
        run_operation(app.world_mut(), Some(params))
    }

    #[test]
    fn the_operations_are_listed_with_their_parameters() {
        let mut app = app();
        assert!(app
            .world()
            .resource::<RemoteMethods>()
            .contains(LIST_OPERATIONS_METHOD));
        let listed = list_operations(app.world_mut(), None).unwrap();
        let place = &listed["operations"][0];
        assert_eq!(place["id"], "test.place");
        assert_eq!(place["parameters"][0]["type"], "glam::Vec3");
        assert_eq!(place["parameters"][0]["required"], true);
        assert_eq!(place["parameters"][1]["default"], "Right");
        assert_eq!(place["parameters"][1]["variants"], json!(["Left", "Right"]));
        assert_eq!(place.get("available"), None);
        let never = &listed["operations"][1];
        assert_eq!(never["available"], false);
        assert_eq!(never["reason"], "It is never the time");

        let found = list_operations(app.world_mut(), Some(json!({ "search": "NEV" })));
        assert_eq!(found.unwrap()["operations"].as_array().unwrap().len(), 1);
    }

    struct Open;

    impl Operation for Open {
        const ID: &'static str = "test.open";
        const LABEL: &'static str = "Open";
        const PARAMETERS: &'static [OperationParam] =
            &[OperationParam::new::<String>("path", "What to open").optional()];

        fn system() -> OperationSystem {
            OperationSystem::new(|_: InRef<OperationArgs>| OperationOutcome::Finished)
        }

        fn run_if() -> Option<AvailabilitySystem> {
            Some(AvailabilitySystem::new(|args: InRef<OperationArgs>| {
                args.get_reflect("path").is_some()
            }))
        }

        fn unavailable_reason() -> Option<ReasonSystem> {
            Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
                Some("Nothing is selected".into())
            }))
        }
    }

    #[test]
    fn an_operation_that_needs_an_optional_parameter_is_not_listed_as_unavailable() {
        let mut app = app();
        app.register_operation::<Open>();
        let listed = list_operations(app.world_mut(), Some(json!({ "search": "test.open" })));
        let open = &listed.unwrap()["operations"][0];
        assert_eq!(open.get("available"), None);
        assert_eq!(open["without_parameters"], "Nothing is selected");
    }

    #[test]
    fn an_operation_runs_and_returns_its_value() {
        let mut app = app();
        let answer = run(
            &mut app,
            json!({
                "operation": "test.place",
                "parameters": { "at": [2, 0, 0], "side": "Left", "below": "7v1" },
            }),
        );
        assert_eq!(answer.unwrap(), json!({ "value": [2.0, true, "7v1"] }));
        let answer = run(
            &mut app,
            json!({ "operation": "test.place", "parameters": { "at": { "x": 3 }, "below": null } }),
        );
        assert_eq!(answer.unwrap(), json!({ "value": [3.0, false, null] }));
    }

    struct Count;

    impl Operation for Count {
        const ID: &'static str = "test.count";
        const LABEL: &'static str = "Count";
        const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<Vec<Entity>>(
            "entities",
            "What to count",
        )];

        fn system() -> OperationSystem {
            OperationSystem::new(
                |InRef(args): InRef<OperationArgs>, mut reply: ResMut<OperationReply>| {
                    reply.set_value(args.required::<Vec<Entity>>("entities").len());
                    OperationOutcome::Finished
                },
            )
        }
    }

    #[test]
    fn a_list_of_entities_is_given_as_their_ids() {
        let mut app = app();
        app.register_operation::<Count>();
        let mut count = |entities: Value| {
            let parameters = json!({ "entities": entities });
            let params = json!({ "operation": "test.count", "parameters": parameters });
            run(&mut app, params).map(|mut answer| answer["value"].take())
        };
        assert_eq!(count(json!([])).unwrap(), 0);
        assert_eq!(count(json!(["7v1", "8v0"])).unwrap(), 2);
        for wrong in [json!("7v1"), json!(["7v1", 8]), json!([["7v1"]])] {
            let error = count(wrong).unwrap_err();
            assert_eq!(error.code, error_codes::INVALID_PARAMS, "{error:?}");
        }
    }

    #[test]
    fn an_operation_that_does_not_run_is_an_error() {
        let mut app = app();
        let mut error = |operation: &str, parameters: Value| {
            let params = json!({ "operation": operation, "parameters": parameters });
            let error = run(&mut app, params).unwrap_err();
            (error.code, error.message)
        };
        for (parameters, text) in [
            (json!({}), "required"),
            (json!({ "at": "here" }), "Expected"),
            (json!({ "at": { "up": 1 } }), "no field `up`"),
            (json!({ "at": [0, 0, 0], "side": "Top" }), "`Left`, `Right`"),
            (json!({ "at": [0, 0, 0], "below": 7 }), "id of an entity"),
            (json!({ "where": 1 }), "no parameter `where`, only `at`"),
        ] {
            let (code, message) = error("test.place", parameters);
            assert_eq!(code, error_codes::INVALID_PARAMS, "{message}");
            assert!(message.contains(text), "{message}");
        }
        let (code, message) = error("test.nothing", json!({}));
        assert_eq!(code, error_codes::INVALID_PARAMS, "{message}");
        let (code, message) = error("test.never", json!({}));
        assert_eq!(code, OPERATION_UNAVAILABLE);
        assert!(message.contains("It is never the time"), "{message}");
        let (code, message) = error("test.place", json!({ "at": [0, -1, 0] }));
        assert_eq!(code, OPERATION_CANCELED);
        assert!(message.contains("below the ground"), "{message}");
    }
}
