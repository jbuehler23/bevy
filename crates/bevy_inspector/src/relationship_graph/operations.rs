//! The operation that opens the relationship graph on an entity, and its entries in the entity
//! tree's row menu and the menu of the details panel's Relationships card.

use bevy_app::App;
use bevy_ecs::{entity::Entity, system::In, world::World};
use bevy_operations::{
    availability_system, operation_system, reason_system, AvailabilitySystem, Operation,
    OperationArgs, OperationContextMenuAppExt, OperationMenuEntry, OperationParam, OperationResult,
    OperationSystem, OperationUndo, OperationValueKind, OperationsAppExt, OperationsWorldExt,
    ReasonSystem,
};

use super::{RelationshipGraphSync, LOCAL_ONLY_NOTE};
use crate::{
    operations::{SelectEntity, ENTITY_CONTEXT, RELATIONSHIPS_CONTEXT},
    InspectableEntity, InspectorPanels, InspectorSelection, InspectorSource, InspectorSources,
    OpenInspectorPanel,
};

const ENTITY_PARAM: OperationParam = OperationParam::new(
    "entity",
    OperationValueKind::Entity,
    "An entity of the world the inspector runs in, or else the selected entity",
);

pub(super) fn build(app: &mut App) {
    app.register_operation::<ShowInRelationshipsGraph>()
        .add_context_menu_entry(ENTITY_CONTEXT, OperationMenuEntry::Separator)
        .add_context_menu_entry(
            ENTITY_CONTEXT,
            OperationMenuEntry::operation::<ShowInRelationshipsGraph>(),
        )
        .add_context_menu_entry(RELATIONSHIPS_CONTEXT, OperationMenuEntry::Separator)
        .add_context_menu_entry(
            RELATIONSHIPS_CONTEXT,
            OperationMenuEntry::operation::<ShowInRelationshipsGraph>(),
        );
}

/// Selects the local entity of the `entity` argument, or keeps the selected entity without one,
/// and opens the relationship graph on it. Unavailable while the inspector reads no local world,
/// without an argument while a remote entity is selected, and for an entity that does not exist.
pub struct ShowInRelationshipsGraph;

impl ShowInRelationshipsGraph {
    /// The arguments that show `entity` in the graph.
    pub fn args(entity: Entity) -> OperationArgs {
        OperationArgs::new().with("entity", entity)
    }
}

impl Operation for ShowInRelationshipsGraph {
    const ID: &'static str = "inspector.relationships.show";
    const LABEL: &'static str = "Show In Relationships Graph";
    const DESCRIPTION: &'static str = "Opens the relationship graph on an entity";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY_PARAM];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(show_in_relationships_graph)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<OperationArgs>, world: &World| {
            graph_entity(world, &args).is_ok()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<OperationArgs>, world: &World| {
            graph_entity(world, &args).err().map(Into::into)
        })
    }
}

fn graph_entity(world: &World, args: &OperationArgs) -> Result<Entity, &'static str> {
    let local = world
        .get_resource::<InspectorSources>()
        .is_none_or(|sources| sources.sources.contains(&InspectorSource::Local));
    if !local {
        return Err(LOCAL_ONLY_NOTE);
    }
    let entity = match args.get_entity("entity") {
        Some(entity) => entity,
        None => {
            let selection = world
                .get_resource::<InspectorSelection>()
                .and_then(|selection| selection.0.as_ref())
                .ok_or("No entity is selected")?;
            if selection.source != InspectorSource::Local {
                return Err(LOCAL_ONLY_NOTE);
            }
            selection.entity
        }
    };
    world
        .get_entity(entity)
        .map(|_| entity)
        .map_err(|_| "The entity no longer exists")
}

fn show_in_relationships_graph(In(args): In<OperationArgs>, world: &mut World) -> OperationResult {
    let Ok(entity) = graph_entity(world, &args) else {
        return OperationResult::Canceled;
    };
    let selected = world.resource::<InspectorSelection>().0.clone();
    if selected != Some(InspectableEntity::new(entity, InspectorSource::Local)) {
        let _ =
            world.run_operation_with::<SelectEntity>(OperationArgs::new().with("entity", entity));
    }
    world.resource_mut::<RelationshipGraphSync>().set_dirty();
    world.trigger(OpenInspectorPanel::new(InspectorPanels::RELATIONSHIPS));
    OperationResult::Finished
}
