//! The row tooltips and row context menu of the archetype list, its actions, and the action that
//! shows the selected entity's archetype from the details panel.

use alloc::{format, string::String, vec::Vec};

use bevy_app::{App, PostUpdate};
use bevy_clipboard::Clipboard;
use bevy_ecs::{
    archetype::{Archetype, ArchetypeId},
    component::StorageType,
    entity::Entity,
    query::With,
    resource::Resource,
    schedule::IntoScheduleConfigs,
    storage::Table,
    system::{In, Res},
    world::World,
};
use bevy_editor_actions::{
    action_system, availability_system, reason_system, ActionArgs, ActionContextMenu,
    ActionContextMenuAppExt, ActionMenuEntry, ActionParam, ActionResult, ActionSystem,
    ActionValueKind, AvailabilitySystem, EditorAction, EditorActionsAppExt, ReasonSystem,
};
use bevy_feathers::{controls::FeathersTooltipContent, theme::ThemedText};
use bevy_log::warn;
use bevy_scene::{bsn, Scene};
use bevy_text::{LineBreak, TextLayout};
use bevy_ui::widget::Text;
use bevy_ui_widgets::Tooltip;
use bevy_utils::prelude::ShortName;

use super::{
    sync_archetype_list, ArchetypeListFilter, InspectorArchetypeList, RowContent, LOCAL_ONLY_NOTE,
};
use crate::{
    archetypes::{archetype_components, component_path, InspectorEntities, InternalComponents},
    entity_tree::{EntityTreeFilter, EntityTreeQuery},
    InspectorPanels, InspectorSelection, InspectorSource, OpenInspectorPanel,
};

/// The context menu of a row of the archetype list. Its target argument is `archetype`, the
/// archetype id.
pub const ARCHETYPE_CONTEXT: &str = "inspector.archetype";

/// The context menu of the archetype row of the details panel's Entity section. It has no target
/// arguments: its actions read the [`InspectorSelection`].
pub const ARCHETYPE_FIELD_CONTEXT: &str = "inspector.entity.archetype";

const ARCHETYPE_PARAM: ActionParam = ActionParam::new(
    "archetype",
    ActionValueKind::Int,
    "The id of an archetype of the world the inspector runs in",
)
.required();

#[derive(Resource, Default)]
pub(crate) struct ArchetypeReveal(Option<ArchetypeId>);

pub(super) fn build(app: &mut App) {
    app.register_editor_action::<ShowArchetypeEntities>()
        .register_editor_action::<CopyArchetypeComponents>()
        .add_context_menu_entry(
            ARCHETYPE_CONTEXT,
            ActionMenuEntry::action::<ShowArchetypeEntities>(),
        )
        .add_context_menu_entry(
            ARCHETYPE_CONTEXT,
            ActionMenuEntry::action::<CopyArchetypeComponents>(),
        )
        .add_systems(
            PostUpdate,
            apply_archetype_reveal
                .run_if(|reveal: Res<ArchetypeReveal>| reveal.0.is_some())
                .ambiguous_with_all()
                .before(sync_archetype_list),
        );
}

pub(crate) fn add_entity_section_jump(app: &mut App) {
    app.init_resource::<ArchetypeReveal>()
        .register_editor_action::<ShowArchetype>()
        .add_context_menu_entry(
            ARCHETYPE_FIELD_CONTEXT,
            ActionMenuEntry::action::<ShowArchetype>(),
        );
}

pub(super) fn describe_row(world: &mut World, header: Entity, content: &RowContent, new_row: bool) {
    let lines = tooltip_lines(world, content);
    let mut header = world.entity_mut(header);
    header.insert((
        Tooltip::new(lines.join("\n")).with_show_on_focus(false),
        FeathersTooltipContent::new(move || {
            lines
                .iter()
                .map(|line| tooltip_line(line.clone()))
                .collect::<Vec<_>>()
        }),
    ));
    if new_row {
        header.insert(
            ActionContextMenu::new(ARCHETYPE_CONTEXT).with_args(archetype_args(content.archetype)),
        );
    }
}

fn tooltip_lines(world: &World, content: &RowContent) -> Vec<String> {
    let Some(archetype) = world.archetypes().get(content.archetype) else {
        return Vec::new();
    };
    let total = archetype.len();
    let mut entities = format!("Archetype {}: {total} entities", content.archetype.index());
    let inspector = total.saturating_sub(content.entities);
    if inspector > 0 {
        entities.push_str(&format!(", {inspector} of them the inspector's UI"));
    }
    let table = &content.table;
    let columns = world
        .storages()
        .tables
        .get(table.id)
        .map_or(0, Table::component_count);
    let mut lines = alloc::vec![
        entities,
        format!(
            "Table {}: {} entities of every archetype stored in it, capacity {}, {columns} columns",
            table.id.as_usize(),
            table.entities,
            table.capacity,
        ),
    ];
    let mut components: Vec<(String, String, &str)> = archetype
        .iter_components()
        .map(|id| {
            let path = component_path(world, id);
            let storage = match archetype.get_storage_type(id) {
                Some(StorageType::SparseSet) => "sparse set",
                _ => "table",
            };
            (ShortName(&path).to_string(), path, storage)
        })
        .collect();
    components.sort();
    lines.extend(
        components
            .into_iter()
            .map(|(_, path, storage)| format!("{path} ({storage})")),
    );
    lines
}

fn tooltip_line(text: String) -> impl Scene {
    bsn! {
        Text(text)
        ThemedText
        TextLayout {
            linebreak: LineBreak::WordOrCharacter,
        }
    }
}

fn apply_archetype_reveal(world: &mut World) {
    let Some(id) = world.resource::<ArchetypeReveal>().0 else {
        return;
    };
    let lists: Vec<Entity> = world
        .query_filtered::<Entity, With<InspectorArchetypeList>>()
        .iter(world)
        .collect();
    if lists.is_empty() {
        return;
    }
    world.resource_mut::<ArchetypeReveal>().0 = None;
    let (empty, internal) = world
        .archetypes()
        .get(id)
        .map_or((false, false), |archetype| {
            (
                archetype.is_empty()
                    || InspectorEntities::count(world).in_archetype(id) >= archetype.len(),
                InternalComponents::new(world).marks(archetype),
            )
        });
    let query = format!("#{}", id.index());
    for list in lists {
        let Some(mut filter) = world.get_mut::<ArchetypeListFilter>(list) else {
            continue;
        };
        if filter.query != query {
            filter.query.clone_from(&query);
        }
        if empty && filter.hide_empty {
            filter.hide_empty = false;
        }
        if internal && filter.hide_internal {
            filter.hide_internal = false;
        }
    }
}

fn archetype_arg<'w>(world: &'w World, args: &ActionArgs) -> Result<&'w Archetype, &'static str> {
    let id = args.get_i64("archetype").ok_or("No archetype given")?;
    usize::try_from(id)
        .ok()
        .filter(|id| *id < world.archetypes().len())
        .and_then(|id| world.archetypes().get(ArchetypeId::new(id)))
        .ok_or("No archetype with this id")
}

pub(super) fn archetype_args(id: ArchetypeId) -> ActionArgs {
    ActionArgs::new().with("archetype", id.index() as i64)
}

/// Narrows the entity tree to the entities of the archetype of the `archetype` argument, with the
/// query [`EntityTreeQuery::archetype`], and brings the entity tree to the front.
pub struct ShowArchetypeEntities;

impl EditorAction for ShowArchetypeEntities {
    const ID: &'static str = "inspector.archetype.show_entities";
    const LABEL: &'static str = "Show Entities";
    const DESCRIPTION: &'static str = "Narrows the entity tree to the entities of an archetype";
    const PARAMETERS: &'static [ActionParam] = &[ARCHETYPE_PARAM];

    fn run() -> impl ActionSystem {
        action_system(show_archetype_entities)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<ActionArgs>, world: &World| {
            archetype_arg(world, &args).is_ok()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<ActionArgs>, world: &World| {
            archetype_arg(world, &args).err().map(Into::into)
        })
    }
}

fn show_archetype_entities(In(args): In<ActionArgs>, world: &mut World) -> ActionResult {
    let Ok(id) = archetype_arg(world, &args).map(Archetype::id) else {
        return ActionResult::Canceled;
    };
    world.resource_mut::<EntityTreeFilter>().0 = EntityTreeQuery::archetype(id);
    world.trigger(OpenInspectorPanel::new(InspectorPanels::ENTITIES));
    ActionResult::Finished
}

/// Copies the short names of the components of the archetype of the `archetype` argument to the
/// clipboard, separated by commas. Unavailable without a [`Clipboard`].
pub struct CopyArchetypeComponents;

impl EditorAction for CopyArchetypeComponents {
    const ID: &'static str = "inspector.archetype.copy_components";
    const LABEL: &'static str = "Copy Component Names";
    const DESCRIPTION: &'static str = "Copies the component names of an archetype";
    const PARAMETERS: &'static [ActionParam] = &[ARCHETYPE_PARAM];

    fn run() -> impl ActionSystem {
        action_system(copy_archetype_components)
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
    if let Err(reason) = archetype_arg(world, args) {
        return Some(reason);
    }
    (!world.contains_resource::<Clipboard>()).then_some("No clipboard")
}

fn component_names(world: &World, archetype: &Archetype) -> String {
    archetype_components(world, archetype)
        .iter()
        .map(|component| component.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn copy_archetype_components(In(args): In<ActionArgs>, world: &mut World) -> ActionResult {
    if copy_blocker(world, &args).is_some() {
        return ActionResult::Canceled;
    }
    let Ok(names) = archetype_arg(world, &args).map(|archetype| component_names(world, archetype))
    else {
        return ActionResult::Canceled;
    };
    match world.resource_mut::<Clipboard>().set_text(names) {
        Ok(()) => ActionResult::Finished,
        Err(error) => {
            warn!("failed to copy the component names of an archetype: {error:?}");
            ActionResult::Canceled
        }
    }
}

/// Opens the archetype list filtered to the archetype of the selected entity.
pub struct ShowArchetype;

impl EditorAction for ShowArchetype {
    const ID: &'static str = "inspector.archetypes.show";
    const LABEL: &'static str = "Show in Archetypes";
    const DESCRIPTION: &'static str = "Lists the archetype of the selected entity";

    fn run() -> impl ActionSystem {
        action_system(show_archetype)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(_): In<ActionArgs>, world: &World| {
            selected_archetype(world).is_ok()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(_): In<ActionArgs>, world: &World| {
            selected_archetype(world).err().map(Into::into)
        })
    }
}

/// The reason [`ShowArchetype`] gives when the app has no archetype list.
pub const NO_ARCHETYPE_PANEL: &str = "The Archetypes panel is not added";

fn selected_archetype(world: &World) -> Result<ArchetypeId, &'static str> {
    if world
        .get_resource::<InspectorPanels>()
        .and_then(|panels| panels.get(InspectorPanels::ARCHETYPES))
        .is_none()
    {
        return Err(NO_ARCHETYPE_PANEL);
    }
    let selected = world
        .resource::<InspectorSelection>()
        .0
        .as_ref()
        .ok_or("No entity is selected")?;
    if selected.source != InspectorSource::Local {
        return Err(LOCAL_ONLY_NOTE);
    }
    world
        .get_entity(selected.entity)
        .map(|entity| entity.location().archetype_id)
        .map_err(|_| "The entity no longer exists")
}

fn show_archetype(In(_): In<ActionArgs>, world: &mut World) -> ActionResult {
    let Ok(id) = selected_archetype(world) else {
        return ActionResult::Canceled;
    };
    world.resource_mut::<ArchetypeReveal>().0 = Some(id);
    world.trigger(OpenInspectorPanel::new(InspectorPanels::ARCHETYPES));
    ActionResult::Finished
}
