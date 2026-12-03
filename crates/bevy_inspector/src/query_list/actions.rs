//! The row context menu of the query list and its actions, and the entry of the details panel's
//! component menu that opens the list with a component.

use alloc::string::{String, ToString};

use bevy_app::{App, PostUpdate};
use bevy_clipboard::Clipboard;
use bevy_ecs::{
    entity::Entity,
    hierarchy::Children,
    query::{Added, With},
    schedule::IntoScheduleConfigs,
    system::{Commands, In, Query},
    world::World,
};
use bevy_editor_actions::{
    action_system, availability_system, reason_system, ActionArgs, ActionContextMenu,
    ActionContextMenuAppExt, ActionMenuEntry, ActionParam, ActionResult, ActionSystem,
    ActionValueKind, AvailabilitySystem, EditorAction, EditorActionsAppExt, ReasonSystem,
};
use bevy_feathers::controls::FeathersTreeItemHeader;
use bevy_log::warn;
use bevy_ui::UiSystems;

use super::{sync_query_list, InspectorQueryRow, QueryListSync, QueryListText};
use crate::{
    actions::{SelectEntity, COMPONENT_CONTEXT},
    details_panel::ComponentKey,
    entity_query::ComponentNames,
    InspectorPanels, InspectorSelection, InspectorSource, OpenInspectorPanel,
};

/// The context menu of a row of the query list. Its target argument is `entity`, the matched
/// entity.
pub const QUERY_RESULT_CONTEXT: &str = "inspector.query.result";

const ENTITY_PARAM: ActionParam = ActionParam::new(
    "entity",
    ActionValueKind::Entity,
    "An entity of the world the inspector runs in",
)
.required();

const COMPONENT_PARAM: ActionParam = ActionParam::new(
    "component",
    ActionValueKind::String,
    "The type path of a component",
)
.required();

pub(super) fn build(app: &mut App) {
    app.register_editor_action::<CopyEntityId>()
        .register_editor_action::<QueryEntitiesWith>()
        .add_context_menu_entry(
            QUERY_RESULT_CONTEXT,
            ActionMenuEntry::action::<SelectEntity>(),
        )
        .add_context_menu_entry(
            QUERY_RESULT_CONTEXT,
            ActionMenuEntry::action::<CopyEntityId>(),
        )
        .add_context_menu_entry(COMPONENT_CONTEXT, ActionMenuEntry::Separator)
        .add_context_menu_entry(
            COMPONENT_CONTEXT,
            ActionMenuEntry::action::<QueryEntitiesWith>(),
        )
        .add_systems(
            PostUpdate,
            add_row_menus
                .ambiguous_with_all()
                .after(sync_query_list)
                .before(UiSystems::Prepare),
        );
}

fn add_row_menus(
    rows: Query<(Entity, &InspectorQueryRow), Added<InspectorQueryRow>>,
    children: Query<&Children>,
    headers: Query<(), With<FeathersTreeItemHeader>>,
    mut commands: Commands,
) {
    for (row, shown) in &rows {
        let Some(header) = children
            .iter_descendants(row)
            .find(|entity| headers.contains(*entity))
        else {
            continue;
        };
        commands.entity(header).insert(
            ActionContextMenu::new(QUERY_RESULT_CONTEXT)
                .with_args(ActionArgs::new().with("entity", shown.entity)),
        );
    }
}

/// Copies the id of the entity of the `entity` argument to the clipboard, as the inspector writes
/// it, such as `12v0`. Unavailable without a [`Clipboard`].
pub struct CopyEntityId;

impl EditorAction for CopyEntityId {
    const ID: &'static str = "inspector.entity.copy_id";
    const LABEL: &'static str = "Copy Entity Id";
    const DESCRIPTION: &'static str = "Copies the id of an entity";
    const PARAMETERS: &'static [ActionParam] = &[ENTITY_PARAM];

    fn run() -> impl ActionSystem {
        action_system(copy_entity_id)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<ActionArgs>, world: &World| {
            copy_blocker(world, &args).is_none()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<ActionArgs>, world: &World| {
            copy_blocker(world, &args).map(Into::into)
        })
    }
}

fn copy_blocker(world: &World, args: &ActionArgs) -> Option<&'static str> {
    let Some(entity) = args.get_entity("entity") else {
        return Some("No entity given");
    };
    if world.get_entity(entity).is_err() {
        return Some("The entity no longer exists");
    }
    (!world.contains_resource::<Clipboard>()).then_some("No clipboard")
}

fn copy_entity_id(In(args): In<ActionArgs>, world: &mut World) -> ActionResult {
    if copy_blocker(world, &args).is_some() {
        return ActionResult::Canceled;
    }
    let Some(entity) = args.get_entity("entity") else {
        return ActionResult::Canceled;
    };
    match world
        .resource_mut::<Clipboard>()
        .set_text(entity.to_string())
    {
        Ok(()) => ActionResult::Finished,
        Err(error) => {
            warn!("failed to copy the id of an entity: {error:?}");
            ActionResult::Canceled
        }
    }
}

/// Opens the query list with the component of the `component` argument as its only term, listing
/// the entities that have it. Unavailable while the inspector reads a remote app, and for a
/// component the local world does not have or that no term can name.
pub struct QueryEntitiesWith;

impl QueryEntitiesWith {
    /// The arguments that query the entities with the component at `type_path`.
    pub fn args(type_path: impl Into<String>) -> ActionArgs {
        ActionArgs::new().with("component", type_path.into())
    }
}

impl EditorAction for QueryEntitiesWith {
    const ID: &'static str = "inspector.query.with_component";
    const LABEL: &'static str = "Query Entities With This";
    const DESCRIPTION: &'static str = "Lists the entities that have a component in the query panel";
    const PARAMETERS: &'static [ActionParam] = &[COMPONENT_PARAM];

    fn run() -> impl ActionSystem {
        action_system(query_entities_with)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<ActionArgs>, world: &World| {
            query_term(world, &args).is_ok()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<ActionArgs>, world: &World| {
            query_term(world, &args).err().map(Into::into)
        })
    }
}

fn query_term(world: &World, args: &ActionArgs) -> Result<String, &'static str> {
    if world
        .get_resource::<InspectorSelection>()
        .and_then(|selection| selection.0.as_ref())
        .is_some_and(|selection| selection.source != InspectorSource::Local)
    {
        return Err("Only the local world can be queried");
    }
    let path = args.get_str("component").ok_or("No component given")?;
    let id = world
        .components()
        .iter_registered()
        .map(|(id, _)| id)
        .find(|id| &*ComponentKey::of(world, *id).0 == path)
        .ok_or("No component has this type path")?;
    ComponentNames::read(world)
        .term_for(id)
        .ok_or("No query term names this component")
}

fn query_entities_with(In(args): In<ActionArgs>, world: &mut World) -> ActionResult {
    let Ok(term) = query_term(world, &args) else {
        return ActionResult::Canceled;
    };
    world.resource_mut::<QueryListText>().0 = term;
    world.resource_mut::<QueryListSync>().set_dirty();
    world.trigger(OpenInspectorPanel::new(InspectorPanels::QUERY));
    ActionResult::Finished
}
