//! The operations for the running game in the panels.

use bevy::{
    ecs::{name::Name, reflect::AppTypeRegistry},
    editor::{
        cancel_with,
        scene_document::{scene_root, SceneHistory, SceneStep},
        EditorMenuEntry,
    },
    inspector::{
        details_panel::REMOTE_COMPONENT_CONTEXT_MENU,
        remote::{change_remote_component, RemoteComponents, RemoteType, RemoteValues},
        InspectorSource,
    },
    operations::{
        menu::OperationContextMenuAppExt,
        operation::{AvailabilitySystem, ReasonSystem},
        prelude::*,
    },
    prelude::*,
    reflect::ReflectRef,
};
use bevy_remote::schemas::{
    dynamic::{clone_dynamic, OpaqueJson},
    reflect_json::{change_dynamic, value_to_json, JsonReader},
};
use serde_json::{json, Value};

use super::{
    compare::{component_of_key, send_to_game, write_to_scene, Compared},
    compare_entity, compare_selected, game, scene_entity, select, selected_in_game, show_game,
    show_problem, show_scene, ComparedEntity, GameComparison, GameView,
};
use crate::play::Play;

const NOT_SHOWN: &str = "The panels show the scene and not the running game";
const NOT_SELECTED: &str = "No entity of the running game is selected";
const NOT_READ: &str = "The components of the entity are being read";

const COMPONENT: OperationParam = OperationParam::new::<String>(
    "component",
    "The type path or the name of the component of the entity that is selected in the running game",
);

pub fn build(app: &mut App) {
    app.register_operation::<ShowGame>()
        .register_operation::<ListGameEntities>()
        .register_operation::<SelectGameEntity>()
        .register_operation::<CompareGameEntity>()
        .register_operation::<SetGameComponent>()
        .register_operation::<WriteToScene>()
        .register_operation::<RevertComponent>()
        .add_context_menu_entry(REMOTE_COMPONENT_CONTEXT_MENU, EditorMenuEntry::Separator)
        .add_context_menu_entry(
            REMOTE_COMPONENT_CONTEXT_MENU,
            EditorMenuEntry::operation::<WriteToScene>(),
        )
        .add_context_menu_entry(
            REMOTE_COMPONENT_CONTEXT_MENU,
            EditorMenuEntry::operation::<RevertComponent>(),
        );
}

/// Shows the entities of the running game in the panels, or those of the scene again.
pub struct ShowGame;

impl ShowGame {
    /// The arguments that show the game or the scene.
    pub fn args(shown: bool) -> OperationArgs {
        OperationArgs::new().with("shown", shown)
    }
}

impl Operation for ShowGame {
    const ID: &'static str = "game.show";
    const LABEL: &'static str = "Show Running Game";
    const DESCRIPTION: &'static str =
        "Shows the entities of the running game in the panels, or those of the scene again";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<bool>(
        "shown",
        "Whether the game is shown. The other state than now if it is left out",
    )
    .optional()];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            if !is_game_wanted(args, world.resource::<GameView>()) {
                show_scene(world, true);
                return OperationOutcome::Finished;
            }
            match show_game(world) {
                Ok(()) => OperationOutcome::Finished,
                Err(problem) => cancel_with(world, problem),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, view: Res<GameView>, play: Res<Play>| {
                !is_game_wanted(args, &view) || show_problem(&play).is_none()
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>, play: Res<Play>| show_problem(&play).map(str::to_owned),
        ))
    }
}

fn is_game_wanted(args: &OperationArgs, view: &GameView) -> bool {
    let shown = args.get::<bool>("shown").copied();
    shown.unwrap_or(!view.is_shown())
}

fn is_shown() -> AvailabilitySystem {
    AvailabilitySystem::new(|_: InRef<OperationArgs>, view: Res<GameView>| view.is_shown())
}

fn not_shown() -> ReasonSystem {
    ReasonSystem::new(|_: InRef<OperationArgs>| Some(NOT_SHOWN.to_owned()))
}

/// Replies with the entities of the running game.
pub struct ListGameEntities;

impl Operation for ListGameEntities {
    const ID: &'static str = "game.entity.list";
    const LABEL: &'static str = "List Entities of the Running Game";
    const DESCRIPTION: &'static str =
        "Replies with the entities of the running game and their counterparts in the scene";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            let game = game(world);
            let entities = game.iter_entities();
            let entities = entities.filter(EntityRef::contains::<RemoteComponents>);
            let entities = entities.map(|entity| {
                json!({
                    "entity": entity.id(),
                    "name": entity.get::<Name>().map(Name::as_str),
                    "parent": entity.get::<ChildOf>().map(ChildOf::parent),
                    "scene_entity": scene_entity(world, entity.id()).ok(),
                })
            });
            let entities = Value::Array(entities.collect());
            reply(world, entities);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(is_shown())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(not_shown())
    }
}

fn reply(world: &mut World, value: Value) {
    let mut reply = world.get_resource_or_init::<OperationReply>();
    reply.set_value(OpaqueJson(Some(value)));
}

/// Selects an entity of the running game.
pub struct SelectGameEntity;

impl Operation for SelectGameEntity {
    const ID: &'static str = "game.entity.select";
    const LABEL: &'static str = "Select Entity of the Running Game";
    const DESCRIPTION: &'static str = "Selects an entity of the running game";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<String>(
        "entity",
        "The entity of the running game, as `game.entity.list` replies with it",
    )];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let text = args.required::<String>("entity");
            let source = world.resource::<GameView>().source;
            let entity = text.parse::<Entity>().ok();
            let entity = entity.filter(|entity| game(world).get_entity(*entity).is_ok());
            let (Some(source), Some(entity)) = (source, entity) else {
                return cancel_with(world, format!("The running game has no entity `{text}`"));
            };
            select(world, InspectorSource::Remote(source), vec![entity]);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(is_shown())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(not_shown())
    }
}

/// Replies with what differs between the selected entity of the running game and the scene.
pub struct CompareGameEntity;

impl Operation for CompareGameEntity {
    const ID: &'static str = "game.entity.compare";
    const LABEL: &'static str = "Compare with Scene";
    const DESCRIPTION: &'static str =
        "Replies with the fields of the selected entity of the running game that differ from the scene";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            let Some(compared) = compare_entity(world) else {
                return cancel_with(world, NOT_READ);
            };
            let answer = describe(world, &compared);
            reply(world, answer);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, world: &World| entity_problem(world).is_none(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>, world: &World| entity_problem(world).map(str::to_owned),
        ))
    }
}

fn describe(world: &World, compared: &ComparedEntity) -> Value {
    let registry = world.resource::<AppTypeRegistry>().read();
    let values = world.resource::<RemoteValues>();
    let components = compared.components.iter().map(|(type_path, result)| {
        let none = Compared::default();
        let fields = result.as_ref().unwrap_or(&none);
        let differences = fields.differences.iter().map(|difference| {
            json!({
                "path": difference.path,
                "scene": value_to_json(&*difference.scene, &registry),
                "game": value_to_json(&*difference.game, &registry),
                "note": difference.change.label(),
                "reason": difference.change.reason(),
            })
        });
        let left_out = fields.left_out.iter();
        let left_out = left_out.map(|(path, reason)| json!({ "path": path, "reason": reason }));
        json!({
            "component": type_path,
            "game": values.get(type_path).and_then(|component| component.value.as_ref()),
            "differences": differences.collect::<Vec<_>>(),
            "left_out": left_out.collect::<Vec<_>>(),
            "reason": result.as_ref().err(),
        })
    });
    json!({
        "entity": compared.game,
        "scene_entity": compared.scene.as_ref().ok(),
        "reason": compared.scene.as_ref().err(),
        "components": components.collect::<Vec<_>>(),
    })
}

/// Changes a component of the running game only.
pub struct SetGameComponent;

impl Operation for SetGameComponent {
    const ID: &'static str = "game.component.set";
    const LABEL: &'static str = "Set Component of the Running Game";
    const DESCRIPTION: &'static str =
        "Changes a component of the selected entity in the running game, and not in the scene";
    const PARAMETERS: &'static [OperationParam] = &[
        COMPONENT,
        OperationParam::new::<OpaqueJson>(
            "value",
            "An object with the fields to change, or the whole value of a component without fields",
        ),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let key = args.required::<String>("component");
            let OpaqueJson(Some(json)) = args.required::<OpaqueJson>("value") else {
                return cancel_with(world, "The parameter `value` is missing");
            };
            let Some(type_path) = type_path_of(world, key) else {
                return cancel_with(world, no_component(key));
            };
            let sent = change_remote_component(world, &type_path, |value, ty| {
                let changed = match ty {
                    RemoteType::Own(registry) => {
                        JsonReader::new(registry).change(&mut **value, json)
                    }
                    RemoteType::Described(ty) => {
                        change_dynamic(&**value, json, ty).map(|new| *value = new)
                    }
                };
                changed.map_err(|error| error.to_string())?;
                Ok(match (value.reflect_ref(), json) {
                    (ReflectRef::Struct(_), Value::Object(fields)) => {
                        fields.keys().cloned().collect()
                    }
                    _ => vec![String::new()],
                })
            });
            match sent {
                Ok(()) => OperationOutcome::Finished,
                Err(problem) => cancel_with(world, problem),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        CompareGameEntity::run_if()
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        CompareGameEntity::unavailable_reason()
    }
}

fn type_path_of(world: &World, key: &str) -> Option<String> {
    let component = component_of_key(world.resource::<RemoteValues>(), key)?;
    Some(component.type_path.clone())
}

fn no_component(key: &str) -> String {
    format!("The entity of the running game has no component, or more than one, named `{key}`")
}

/// Why there are no values of an entity of the game.
fn entity_problem(world: &World) -> Option<&'static str> {
    if !world.resource::<GameView>().is_shown() {
        return Some(NOT_SHOWN);
    }
    let Some(selected) = selected_in_game(world) else {
        return Some(NOT_SELECTED);
    };
    let read = world.resource::<RemoteValues>().entity();
    (read.map(|(_, entity)| entity) != Some(selected)).then_some(NOT_READ)
}

type Problem = fn(&Compared) -> Option<String>;

/// The type path of the component `key` and its comparison, or why there is none or what `problem` says.
fn compared<'a>(
    world: &'a World,
    key: &str,
    problem: Problem,
) -> Result<(&'a str, Entity, &'a Compared), String> {
    if let Some(problem) = entity_problem(world) {
        return Err(problem.to_owned());
    }
    let compared = world.resource::<GameComparison>().0.as_ref();
    let compared = compared.filter(|compared| Some(compared.game) == selected_in_game(world));
    let compared = compared.ok_or(NOT_READ)?;
    let scene = compared.scene.clone()?;
    let type_path = type_path_of(world, key).ok_or_else(|| no_component(key))?;
    let mut components = compared.components.iter();
    let (type_path, result) = components
        .find(|(path, _)| *path == type_path)
        .ok_or(NOT_READ)?;
    let fields = result.as_ref().map_err(Clone::clone)?;
    match problem(fields) {
        Some(problem) => Err(problem),
        None => Ok((type_path, scene, fields)),
    }
}

fn is_possible(problem: Problem) -> AvailabilitySystem {
    AvailabilitySystem::new(move |InRef(args): InRef<OperationArgs>, world: &World| {
        compared(world, args.required::<String>("component"), problem).is_ok()
    })
}

fn is_impossible(problem: Problem) -> ReasonSystem {
    ReasonSystem::new(move |InRef(args): InRef<OperationArgs>, world: &World| {
        compared(world, args.required::<String>("component"), problem).err()
    })
}

/// Compares again and runs `change` with the entity of the scene, the type path and the comparison.
fn change_with(
    world: &mut World,
    key: &str,
    problem: Problem,
    change: impl FnOnce(&mut World, Entity, &str, &Compared) -> Result<(), String>,
) -> OperationOutcome {
    compare_selected(world);
    let result = compared(world, key, problem);
    let result = result.map(|(type_path, scene, _)| (type_path.to_owned(), scene));
    let result = result.and_then(|(type_path, scene)| {
        let compared = world.resource_mut::<GameComparison>().0.take();
        let mut components = compared.ok_or(NOT_READ)?.components.into_iter();
        let (_, fields) = components
            .find(|(path, _)| *path == type_path)
            .ok_or(NOT_READ)?;
        change(world, scene, &type_path, &fields?)
    });
    compare_selected(world);
    match result {
        Ok(()) => OperationOutcome::Finished,
        Err(problem) => cancel_with(world, problem),
    }
}

/// Writes the fields of a component of the running game that differ into the scene, as one step that can be
/// undone.
pub struct WriteToScene;

impl Operation for WriteToScene {
    const ID: &'static str = "game.component.write_to_scene";
    const LABEL: &'static str = "Write to Scene";
    const DESCRIPTION: &'static str =
        "Writes the values that were changed in the running game into the scene, without saving it";
    const PARAMETERS: &'static [OperationParam] = &[COMPONENT];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let key = args.required::<String>("component");
            let problem = Compared::write_problem;
            change_with(world, key, problem, |world, entity, type_path, compared| {
                let before = last_step(world, entity);
                write_to_scene(world, entity, type_path, compared)?;
                let step = last_step(world, entity).filter(|step| Some(*step) != before);
                let root = scene_root(world, entity);
                let mut play = world.resource_mut::<Play>();
                let launch = play.bypass_change_detection().launch.as_mut();
                if let (Some(step), Some(root), Some(launch)) = (step, root, launch) {
                    let fields = compared.writable();
                    let fields =
                        fields.map(|field| (field.path.clone(), clone_dynamic(&*field.game)));
                    let played = &mut launch.played;
                    played.add_written(root, entity, type_path, step, fields);
                }
                Ok(())
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(is_possible(Compared::write_problem))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(is_impossible(Compared::write_problem))
    }
}

fn last_step(world: &World, entity: Entity) -> Option<SceneStep> {
    let history = world.get::<SceneHistory>(scene_root(world, entity)?)?;
    history.last_step()
}

/// Gives a component of the running game the values of the scene.
pub struct RevertComponent;

impl Operation for RevertComponent {
    const ID: &'static str = "game.component.revert";
    const LABEL: &'static str = "Revert";
    const DESCRIPTION: &'static str =
        "Gives the component in the running game the values that it has in the scene";
    const PARAMETERS: &'static [OperationParam] = &[COMPONENT];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let key = args.required::<String>("component");
            let problem = Compared::revert_problem;
            change_with(world, key, problem, |world, _, type_path, compared| {
                send_to_game(world, type_path, compared)
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(is_possible(Compared::revert_problem))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(is_impossible(Compared::revert_problem))
    }
}
