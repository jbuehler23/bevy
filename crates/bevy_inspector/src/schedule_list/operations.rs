//! The row tooltips and the system row context menu of the schedule list, its operations, and the
//! links from a conflict row to the system it names.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, PostUpdate};
use bevy_clipboard::Clipboard;
use bevy_ecs::{
    entity::Entity,
    hierarchy::ChildOf,
    observer::On,
    query::{Added, Changed, QueryState, With},
    resource::Resource,
    schedule::{InternedScheduleLabel, IntoScheduleConfigs, SystemKey},
    system::{Commands, In, Res},
    world::World,
};
use bevy_feathers::{
    controls::{FeathersTooltipContent, FeathersTreeItemChildren, FeathersTreeItemHeader},
    theme::ThemedText,
};
use bevy_log::warn;
use bevy_operations::{
    availability_system, operation_system, reason_system, AvailabilitySystem, Operation,
    OperationArgs, OperationContextMenu, OperationContextMenuAppExt, OperationMenuEntry,
    OperationParam, OperationResult, OperationSystem, OperationUndo, OperationValueKind,
    OperationsAppExt, ReasonSystem, RunOperation,
};
use bevy_scene::{bsn, Scene};
use bevy_text::{LineBreak, TextLayout};
use bevy_ui::{widget::Text, ComputedNode, ScrollIntoView, UiSystems};
use bevy_ui_widgets::{SelectedTreeItem, ShowTooltip, Tooltip, TooltipState};

use super::{
    child_with, children_with, descendant_with, sync_schedule_list, CachedSchedule,
    ConflictRowName, ConflictRowShown, InspectorConflictRow, InspectorScheduleList,
    InspectorScheduleRow, InspectorSystemRow, ListedSchedules, ScheduleCatalog, ScheduleListFilter,
    ScheduleListPin, ScheduleListSync, SystemRowShown,
};
use crate::{
    details_panel::bind_value_link, entity_tree::rows_container, shown_in_world, InspectorPanels,
    OpenInspectorPanel,
};

/// The context menu of a system row of the schedule list. Its target arguments are the
/// `schedule`, `system` and `occurrence` arguments of [`system_args`].
pub const SYSTEM_CONTEXT: &str = "inspector.system";

/// The reason the schedule list operations give when the app has no schedule list.
pub const NO_SCHEDULE_PANEL: &str = "The Schedules panel is not added";

const SCHEDULE_PARAM: OperationParam = OperationParam::new(
    "schedule",
    OperationValueKind::Int,
    "The number the schedule list gives a schedule, which stays the same while the app runs",
)
.required();

const SYSTEM_PARAM: OperationParam = OperationParam::new(
    "system",
    OperationValueKind::String,
    "The full name of a system",
)
.required();

const OCCURRENCE_PARAM: OperationParam = OperationParam::new(
    "occurrence",
    OperationValueKind::Int,
    "Which of the systems of that name in the schedule, from 0 in run order",
);

#[derive(Resource, Default)]
struct SystemReveal(Option<(InternedScheduleLabel, SystemKey)>);

pub(super) fn build(app: &mut App) {
    app.init_resource::<SystemReveal>()
        .register_operation::<CopySystemName>()
        .register_operation::<ShowSystemConflicts>()
        .register_operation::<ShowSystem>()
        .add_context_menu_entry(
            SYSTEM_CONTEXT,
            OperationMenuEntry::operation::<CopySystemName>(),
        )
        .add_context_menu_entry(
            SYSTEM_CONTEXT,
            OperationMenuEntry::operation::<ShowSystemConflicts>(),
        )
        .add_observer(show_tick_in_tooltip)
        .add_systems(
            PostUpdate,
            (
                describe_system_rows,
                describe_conflict_rows,
                link_conflict_rows,
                apply_system_reveal.run_if(|reveal: Res<SystemReveal>| reveal.0.is_some()),
            )
                .chain()
                .ambiguous_with_all()
                .after(sync_schedule_list)
                .before(UiSystems::Prepare),
        );
}

/// The arguments naming the system with the key `system` in the schedule `schedule`, or `None`
/// when the schedule list has not read it.
pub fn system_args(
    world: &World,
    schedule: InternedScheduleLabel,
    system: SystemKey,
) -> Option<OperationArgs> {
    let cached = world.get_resource::<ScheduleCatalog>()?.get(schedule)?;
    let index = *cached.index.get(&system)?;
    let path = &cached.record.systems[index].path;
    let occurrence = cached.record.systems[..index]
        .iter()
        .filter(|earlier| earlier.path == *path)
        .count();
    Some(
        OperationArgs::new()
            .with("schedule", cached.slot as i64)
            .with("system", path.clone())
            .with("occurrence", occurrence as i64),
    )
}

fn system_arg<'w>(
    world: &'w World,
    args: &OperationArgs,
) -> Result<(&'w CachedSchedule, usize), &'static str> {
    let slot = args.get_i64("schedule").ok_or("No schedule given")?;
    let path = args.get_str("system").ok_or("No system given")?;
    let occurrence = args.get_i64("occurrence").unwrap_or(0);
    let catalog = world
        .get_resource::<ScheduleCatalog>()
        .ok_or(NO_SCHEDULE_PANEL)?;
    let cached = usize::try_from(slot)
        .ok()
        .and_then(|slot| catalog.slots.get(slot))
        .and_then(|label| catalog.get(*label))
        .ok_or("The schedule is not listed")?;
    let index = usize::try_from(occurrence)
        .ok()
        .and_then(|occurrence| {
            cached
                .record
                .systems
                .iter()
                .enumerate()
                .filter(|(_, system)| system.path == path)
                .nth(occurrence)
        })
        .map(|(index, _)| index)
        .ok_or("The schedule has no such system")?;
    Ok((cached, index))
}

fn describe_system_rows(
    world: &mut World,
    rows: &mut QueryState<(Entity, &InspectorSystemRow), Changed<SystemRowShown>>,
) {
    let changed: Vec<(Entity, InspectorSystemRow)> = rows
        .iter(world)
        .map(|(row, system)| (row, *system))
        .collect();
    for (row, system) in changed {
        describe_system_row(world, row, system, false);
    }
}

fn describe_system_row(world: &mut World, row: Entity, system: InspectorSystemRow, tick: bool) {
    let Some(header) = child_with::<FeathersTreeItemHeader>(world, row) else {
        return;
    };
    let tick = tick
        || world
            .get_resource::<TooltipState>()
            .is_some_and(|state| state.shown() == Some(header));
    let lines = system_lines(world, row, system, tick);
    set_tooltip(world, header, lines);
    let Some(args) = system_args(world, system.schedule, system.system) else {
        return;
    };
    if world
        .get::<OperationContextMenu>(header)
        .is_none_or(|menu| menu.args != args)
    {
        world
            .entity_mut(header)
            .insert(OperationContextMenu::new(SYSTEM_CONTEXT).with_args(args));
    }
}

fn show_tick_in_tooltip(show: On<ShowTooltip>, mut commands: Commands) {
    let header = show.entity;
    commands.queue(move |world: &mut World| {
        let Some(row) = world.get::<ChildOf>(header).map(ChildOf::parent) else {
            return;
        };
        if let Some(system) = world.get::<InspectorSystemRow>(row).copied() {
            describe_system_row(world, row, system, true);
        }
    });
}

fn system_lines(world: &World, row: Entity, system: InspectorSystemRow, tick: bool) -> Vec<String> {
    let Some(catalog) = world.get_resource::<ScheduleCatalog>() else {
        return Vec::new();
    };
    let Some((cached, index)) = catalog
        .get(system.schedule)
        .and_then(|cached| Some((cached, *cached.index.get(&system.system)?)))
    else {
        return Vec::new();
    };
    let record = &cached.record;
    let system = &record.systems[index];
    let mut sets = system.sets.join(", ");
    match (sets.is_empty(), system.anonymous_sets) {
        (true, 0) => sets.push_str("none"),
        (true, anonymous) => sets = format!("{anonymous} anonymous"),
        (false, 0) => {}
        (false, anonymous) => sets.push_str(&format!(" and {anonymous} anonymous")),
    }
    let yes_no = |value: bool| if value { "yes" } else { "no" };
    let mut lines = alloc::vec![
        format!("System: {}", system.path),
        format!(
            "Schedule: {}, position {} of {}",
            cached.display,
            index + 1,
            record.systems.len()
        ),
        format!("Sets: {sets}"),
        format!("Exclusive: {}", yes_no(system.exclusive)),
        format!("Deferred parameters: {}", yes_no(system.deferred)),
    ];
    if let Some(last_run) = world
        .get::<SystemRowShown>(row)
        .and_then(|shown| shown.last_run.clone())
    {
        match (tick, system.last_run) {
            (true, Some(at)) => lines.push(format!("Last run: {last_run}, tick {}", at.get())),
            _ => lines.push(format!("Last run: {last_run}")),
        }
    }
    lines.push(format!("Conflicts: {}", record.conflicts_of(index).count()));
    lines
}

fn describe_conflict_rows(
    world: &mut World,
    rows: &mut QueryState<(Entity, &InspectorConflictRow), Changed<ConflictRowShown>>,
) {
    let changed: Vec<(Entity, InspectorConflictRow)> = rows
        .iter(world)
        .map(|(row, conflict)| (row, *conflict))
        .collect();
    for (row, conflict) in changed {
        let Some(header) = child_with::<FeathersTreeItemHeader>(world, row) else {
            continue;
        };
        let lines = world
            .get_resource::<ScheduleCatalog>()
            .and_then(|catalog| catalog.get(conflict.schedule))
            .and_then(|cached| {
                let index = *cached.index.get(&conflict.system)?;
                let other = *cached.index.get(&conflict.other)?;
                let record = &cached.record;
                let mut lines = alloc::vec![format!(
                    "{} and {} have no ordering between them and conflict on:",
                    record.systems[index].path, record.systems[other].path
                )];
                let data = record
                    .conflicts_of(index)
                    .find(|found| found.other(index) == Some(other))
                    .map(|found| found.data.clone())
                    .unwrap_or_default();
                match data.is_empty() {
                    true => lines.push(
                        "the whole world: one of them is exclusive, or both access every entity"
                            .to_string(),
                    ),
                    false => lines.extend(data),
                }
                Some(lines)
            });
        if let Some(lines) = lines {
            set_tooltip(world, header, lines);
        }
    }
}

fn link_conflict_rows(
    world: &mut World,
    rows: &mut QueryState<(Entity, &InspectorConflictRow), Added<InspectorConflictRow>>,
) {
    let added: Vec<(Entity, InspectorConflictRow)> = rows
        .iter(world)
        .map(|(row, conflict)| (row, *conflict))
        .collect();
    for (row, conflict) in added {
        let (Some(name), Some(args)) = (
            descendant_with::<ConflictRowName>(world, row),
            system_args(world, conflict.schedule, conflict.other),
        ) else {
            continue;
        };
        bind_value_link(
            world,
            name,
            RunOperation::new::<ShowSystem>().with_args(args),
        );
    }
}

fn set_tooltip(world: &mut World, header: Entity, lines: Vec<String>) {
    let text = lines.join("\n");
    if world
        .get::<Tooltip>(header)
        .is_some_and(|tooltip| tooltip.text == text)
    {
        return;
    }
    world.entity_mut(header).insert((
        Tooltip::new(text).with_show_on_focus(false),
        FeathersTooltipContent::new(move || {
            lines
                .iter()
                .map(|line| tooltip_line(line.clone()))
                .collect::<Vec<_>>()
        }),
    ));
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

/// Copies the full name of the system of the `schedule`, `system` and `occurrence` arguments to
/// the clipboard. Unavailable without a [`Clipboard`].
pub struct CopySystemName;

impl Operation for CopySystemName {
    const ID: &'static str = "inspector.system.copy_name";
    const LABEL: &'static str = "Copy System Name";
    const DESCRIPTION: &'static str = "Copies the full name of a system";
    const PARAMETERS: &'static [OperationParam] = &[SCHEDULE_PARAM, SYSTEM_PARAM, OCCURRENCE_PARAM];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(copy_system_name)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<OperationArgs>, world: &World| {
            copy_blocker(world, &args).is_none()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<OperationArgs>, world: &World| {
            copy_blocker(world, &args).map(Into::into)
        })
    }
}

fn copy_blocker(world: &World, args: &OperationArgs) -> Option<&'static str> {
    if let Err(reason) = system_arg(world, args) {
        return Some(reason);
    }
    (!world.contains_resource::<Clipboard>()).then_some("No clipboard")
}

fn copy_system_name(In(args): In<OperationArgs>, world: &mut World) -> OperationResult {
    if copy_blocker(world, &args).is_some() {
        return OperationResult::Canceled;
    }
    let Ok(path) =
        system_arg(world, &args).map(|(cached, index)| cached.record.systems[index].path.clone())
    else {
        return OperationResult::Canceled;
    };
    match world.resource_mut::<Clipboard>().set_text(path) {
        Ok(()) => OperationResult::Finished,
        Err(error) => {
            warn!("failed to copy the name of a system: {error:?}");
            OperationResult::Canceled
        }
    }
}

/// Narrows the schedule list to the system of the `schedule`, `system` and `occurrence`
/// arguments and the systems it conflicts with: it filters the list by the system's name and
/// turns on "Conflicts only", and turns off "Hide engine" for an engine system. Unavailable for a
/// system without conflicts.
pub struct ShowSystemConflicts;

impl Operation for ShowSystemConflicts {
    const ID: &'static str = "inspector.system.show_conflicts";
    const LABEL: &'static str = "Show Conflicts";
    const DESCRIPTION: &'static str = "Lists a system and the systems it conflicts with";
    const PARAMETERS: &'static [OperationParam] = &[SCHEDULE_PARAM, SYSTEM_PARAM, OCCURRENCE_PARAM];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(show_system_conflicts)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<OperationArgs>, world: &World| {
            conflicts_blocker(world, &args).is_none()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<OperationArgs>, world: &World| {
            conflicts_blocker(world, &args).map(Into::into)
        })
    }
}

fn conflicts_blocker(world: &World, args: &OperationArgs) -> Option<&'static str> {
    match system_arg(world, args) {
        Err(reason) => Some(reason),
        Ok((cached, index)) if cached.record.conflicts_of(index).next().is_none() => {
            Some("The system has no conflicts")
        }
        Ok(_) => None,
    }
}

fn show_system_conflicts(In(args): In<OperationArgs>, world: &mut World) -> OperationResult {
    if conflicts_blocker(world, &args).is_some() {
        return OperationResult::Canceled;
    }
    let Ok((name, engine)) = system_arg(world, &args).map(|(cached, index)| {
        let system = &cached.record.systems[index];
        (system.name.clone(), system.engine)
    }) else {
        return OperationResult::Canceled;
    };
    for list in lists(world) {
        let Some(mut filter) = world.get_mut::<ScheduleListFilter>(list) else {
            continue;
        };
        filter.query.clone_from(&name);
        filter.conflicts_only = true;
        if engine {
            filter.hide_engine = false;
        }
    }
    world.resource_mut::<ScheduleListSync>().set_dirty();
    world.trigger(OpenInspectorPanel::new(InspectorPanels::SCHEDULES));
    OperationResult::Finished
}

/// Scrolls the schedule list to the system of the `schedule`, `system` and `occurrence`
/// arguments and selects its row. The list keeps the system listed, and its schedule expanded,
/// whatever its filter and row limit, until the filter changes.
pub struct ShowSystem;

impl Operation for ShowSystem {
    const ID: &'static str = "inspector.system.show";
    const LABEL: &'static str = "Show System";
    const DESCRIPTION: &'static str = "Shows a system in the schedule list";
    const PARAMETERS: &'static [OperationParam] = &[SCHEDULE_PARAM, SYSTEM_PARAM, OCCURRENCE_PARAM];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(show_system)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<OperationArgs>, world: &World| {
            system_arg(world, &args).is_ok()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<OperationArgs>, world: &World| {
            system_arg(world, &args).err().map(Into::into)
        })
    }
}

fn show_system(In(args): In<OperationArgs>, world: &mut World) -> OperationResult {
    let Ok(target) = system_arg(world, &args)
        .map(|(cached, index)| (cached.record.label, cached.record.systems[index].key))
    else {
        return OperationResult::Canceled;
    };
    world.resource_mut::<SystemReveal>().0 = Some(target);
    world.resource_mut::<ScheduleListSync>().set_dirty();
    world.trigger(OpenInspectorPanel::new(InspectorPanels::SCHEDULES));
    OperationResult::Finished
}

fn lists(world: &mut World) -> Vec<Entity> {
    world
        .query_filtered::<Entity, With<InspectorScheduleList>>()
        .iter(world)
        .collect()
}

fn system_row(
    world: &World,
    list: Entity,
    schedule: InternedScheduleLabel,
    system: SystemKey,
) -> Option<Entity> {
    let schedule_row = children_with::<InspectorScheduleRow>(world, rows_container(world, list))
        .find(|row| world.get::<InspectorScheduleRow>(*row).unwrap().schedule == schedule)?;
    let container = child_with::<FeathersTreeItemChildren>(world, schedule_row)?;
    children_with::<InspectorSystemRow>(world, container)
        .find(|row| world.get::<InspectorSystemRow>(*row).unwrap().system == system)
}

fn apply_system_reveal(world: &mut World) {
    let Some((schedule, system)) = world.resource::<SystemReveal>().0 else {
        return;
    };
    let lists: Vec<Entity> = lists(world)
        .into_iter()
        .filter(|list| shown_in_world(world, *list))
        .collect();
    if lists.is_empty() {
        return;
    }
    let Some(name) = world
        .resource::<ScheduleCatalog>()
        .get(schedule)
        .and_then(|cached| {
            Some(
                cached.record.systems[*cached.index.get(&system)?]
                    .name
                    .clone(),
            )
        })
    else {
        world.resource_mut::<SystemReveal>().0 = None;
        return;
    };
    let mut done = true;
    for list in lists {
        let local = world
            .get::<ListedSchedules>(list)
            .and_then(|listed| listed.applied.as_ref())
            .is_none_or(|applied| applied.local);
        if !local {
            continue;
        }
        let pinned = world
            .get::<ScheduleListPin>(list)
            .is_some_and(|pin| pin.schedule == schedule && pin.system == system);
        if !pinned {
            world.entity_mut(list).insert(ScheduleListPin {
                schedule,
                system,
                name: name.clone(),
            });
            done = false;
            continue;
        }
        let Some(row) = system_row(world, list, schedule, system) else {
            done = false;
            continue;
        };
        if let Some(mut selected) = world.get_mut::<SelectedTreeItem>(list)
            && selected.0 != Some(row)
        {
            selected.0 = Some(row);
        }
        let header = child_with::<FeathersTreeItemHeader>(world, row).unwrap_or(row);
        if world
            .get::<ComputedNode>(header)
            .is_some_and(ComputedNode::is_empty)
        {
            done = false;
        } else {
            world.trigger(ScrollIntoView::new(header));
        }
    }
    if done {
        world.resource_mut::<SystemReveal>().0 = None;
    }
}
