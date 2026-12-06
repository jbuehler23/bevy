//! A panel that lists the entities of the local world with a set of components, and the plugin
//! that adds it.
//!
//! [`InspectorQueryPlugin`] registers [`InspectorPanel::query`] under [`InspectorPanels::QUERY`].
//! It is part of `DefaultPlugins` with the `inspector` cargo feature, after the
//! [`InspectorDiagnosticsPlugin`](crate::InspectorDiagnosticsPlugin), so the panel joins the bottom
//! group after the diagnostic list. An app that does not want it disables the plugin.
//!
//! The input takes component names separated by spaces: an entity must have each named
//! component, and must not have one named after `!`. Names are resolved as
//! [`ComponentNames::find`] describes. The line below the input says what the terms resolved to,
//! and a term that resolves to no component, or to several, shows in the warning color with its
//! candidates, as does a component that is both required and excluded. While a term has such a
//! problem the list shows no entities. The text is kept in [`QueryListText`], so it stays while the
//! panel is closed.
//!
//! Each row shows an entity as the entity tree labels it, followed by its id unless the label is
//! the id, with its entity tree icon. Rows are sorted by entity index, at most
//! [`InspectorQueryList::max_rows`] of them, and the count line says how many entities match. The
//! inspector's own entities and the engine's bookkeeping entities are left out, see
//! [`QueryComponents::build`]. Clicking a row selects its entity with [`SelectEntity`].
//!
//! A change of the text resolves the terms and updates the lines below the input at once. The
//! query is built, when the resolved components changed, and run only on the pacing of
//! [`QueryListSync`] while the list is shown and has a query, so a keystroke never runs it. See
//! [`entity_query`](crate::entity_query) for what that costs. A refresh only rewrites the rows
//! that changed, despawns the rows of entities that no longer match and spawns rows for new ones.
//! With an empty input, or while a term has a problem, a shown list does no work between changes.
//!
//! The list is read from the local world only. While the inspector reads a remote app, it shows
//! [`LOCAL_ONLY_NOTE`].

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt;

use bevy_app::{App, Plugin, PostUpdate, Propagate};
use bevy_camera::visibility::VisibilitySystems;
use bevy_dev_tools::inspection::label_resolution::LabelResolutionRegistry;
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut, Ref},
    component::Component,
    entity::Entity,
    event::EntityEvent,
    hierarchy::{ChildOf, Children},
    observer::On,
    query::{Added, QueryState, With},
    reflect::{AppTypeRegistry, ReflectComponent, ReflectResource},
    resource::Resource,
    schedule::{
        common_conditions::{any_match_filter, resource_changed},
        IntoScheduleConfigs, SystemCondition,
    },
    system::{Commands, IntoSystem, Query, Res, ResMut},
    template::template,
    world::World,
};
use bevy_feathers::{
    constants::size,
    containers::subpane_body,
    controls::{FeathersTextInput, FeathersTextInputContainer, FeathersTreeItem, FeathersTreeView},
    display::icon,
    theme::{SurfaceLevel, ThemeContext, ThemeTextColor},
    tokens,
};
use bevy_log::warn;
use bevy_operations::{OperationArgs, OperationsCommandsExt};
use bevy_platform::collections::HashMap;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, bsn_list, on, Scene, WorldSceneExt};
use bevy_text::{
    EditableText, EditableTextSystems, Placeholder, TextEdit, TextEditChange, TextFont,
};
use bevy_ui::{px, widget::Text, Display, Node, UiRect, UiSystems};
use bevy_ui_widgets::{tree_view_self_update, DockSystems, SelectedTreeItem, ValueChange};

use crate::{
    entity_icons::EntityIcons,
    entity_query::{
        matching_entities, ComponentNames, EntityMatches, QueryComponents, ResolvedQuery,
    },
    entity_tree::{
        entity_label, row_icon, row_label, rows_container, show_row_icon, write_label,
        InspectorRowIcon, InspectorRowLabel, FILTER_ICON,
    },
    observer_list::status_text,
    operations::SelectEntity,
    panel_visible,
    resource_list::sync_resource_filter_input,
    shown_in_world, sync_when_shown, InspectorPanel, InspectorPanelAppExt, InspectorPanels,
    InspectorPlugin, InspectorSelection, InspectorSource, InspectorSources, PanelSync,
};

pub mod operations;

/// The default number of rows a query list shows. The count line says how many entities match.
pub const MAX_QUERY_ROWS: usize = 500;

/// The line shown while the inspector reads a remote world.
pub const LOCAL_ONLY_NOTE: &str = "Entities are queried in the local world only";

/// The line shown while the input is empty.
pub const EMPTY_HINT: &str =
    "Type component names, with ! before one an entity must not have, as in Transform !Camera3d";

/// The line shown while a term of the query is unresolved, or a component is both required and
/// excluded.
pub const UNRESOLVED_NOTE: &str = "No entities are listed while a term above has a problem";

/// The tree view that holds the query list rows.
#[derive(Component, Debug, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct InspectorQueryList {
    /// The number of entity rows shown.
    pub max_rows: usize,
}

impl Default for InspectorQueryList {
    fn default() -> Self {
        Self {
            max_rows: MAX_QUERY_ROWS,
        }
    }
}

/// A row of the query list, and the entity it displays.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct InspectorQueryRow {
    /// The matched entity.
    pub entity: Entity,
}

/// The text of the query list's input, the component names an entity must have or, after `!`,
/// must not have.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq, Reflect)]
#[reflect(Resource, Debug, Default, Clone, PartialEq)]
pub struct QueryListText(pub String);

/// Pacing of the query list synchronization pass.
pub type QueryListSync = PanelSync<InspectorQueryList>;

#[derive(Component, Default, Clone)]
struct QueryListInput;

#[derive(Component, Default, Clone)]
struct QueryListTerms;

#[derive(Component, Default, Clone)]
struct QueryListProblems;

#[derive(Component, Default, Clone)]
struct QueryListStatus;

#[derive(Component, Default, Clone)]
struct QueryListNote;

#[derive(Component, Default, Clone)]
struct QueryRowLabel;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueryListCounts {
    Empty,
    Unresolved,
    Matched { total: usize, shown: usize },
}

impl fmt::Display for QueryListCounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Empty => f.write_str(EMPTY_HINT),
            Self::Unresolved => f.write_str(UNRESOLVED_NOTE),
            Self::Matched { total, shown } => {
                match total {
                    1 => f.write_str("1 entity matches")?,
                    total => write!(f, "{total} entities match")?,
                }
                if shown < total {
                    write!(f, ", the first {shown} shown")?;
                }
                Ok(())
            }
        }
    }
}

/// What a query row shows, kept on the row to tell whether a refresh changes it.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueryRowShown {
    label: String,
    icon: Option<String>,
}

#[derive(Component, Default)]
struct ListedQuery {
    text: Option<String>,
    names: Option<ComponentNames>,
    resolved: ResolvedQuery,
    components: Option<QueryComponents>,
    built: Option<(QueryComponents, QueryState<Entity>)>,
    builds: usize,
    note: Option<bool>,
}

/// Registers the query list panel, its synchronization systems, the row context menu, its
/// operations, and the "Query Entities With This" entry of the details panel's component menu. It
/// adds [`InspectorPlugin`] if needed.
#[derive(Default)]
pub struct InspectorQueryPlugin;

impl Plugin for InspectorQueryPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InspectorPlugin)
            .register_inspector_panel(InspectorPanels::QUERY, InspectorPanel::query())
            .init_resource::<QueryListSync>()
            .init_resource::<QueryListText>()
            .add_systems(
                PostUpdate,
                (
                    query_list_visible.pipe(sync_when_shown::<InspectorQueryList>),
                    sync_query_list.run_if(query_list_visible),
                    show_selection_in_query_list.run_if(
                        resource_changed::<InspectorSelection>
                            .or_eager(any_match_filter::<Added<InspectorQueryRow>>),
                    ),
                )
                    .chain()
                    .ambiguous_with_all()
                    .after(DockSystems::Panels)
                    .before(UiSystems::Prepare)
                    .before(UiSystems::Stack)
                    .before(VisibilitySystems::VisibilityPropagate),
            )
            .add_systems(
                PostUpdate,
                sync_query_input
                    .ambiguous_with_all()
                    .after(sync_resource_filter_input)
                    .before(EditableTextSystems)
                    .before(UiSystems::Prepare),
            );
        operations::build(app);
    }
}

/// Returns `true` if a query list is showing.
pub fn query_list_visible(
    panels: Query<Entity, With<InspectorQueryList>>,
    visibilities: Query<&bevy_camera::visibility::Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    panel_visible(panels, visibilities, nodes, parents)
}

/// The query input, the lines saying how its terms resolved and how many entities match, and the
/// scrolling list of the matched entities of the local world.
pub fn query_list_body() -> impl Scene {
    bsn! {
        @subpane_body()
        Node {
            min_height: px(0),
        }
        Children [
            @FeathersTextInputContainer
            Node {
                flex_grow: 0.0,
                flex_shrink: 0.0,
                padding: UiRect {
                    left: px(8.0),
                },
            }
            Propagate::<ThemeContext>(ThemeContext(SurfaceLevel::Base))
            Children [
                @icon(FILTER_ICON)
                --
                QueryListInput
                @FeathersTextInput
                TextFont {
                    font_size: size::SMALL_FONT,
                }
                template(|_| Ok(Placeholder::new("Components...")))
                on(query_text_changed)
            ]
            --
            QueryListTerms
            @status_text()
            Node {
                display: Display::None,
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            QueryListProblems
            @status_text()
            ThemeTextColor(tokens::TEXT_WARNING)
            Node {
                display: Display::None,
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            QueryListStatus
            @status_text()
            Node {
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            QueryListNote
            @status_text()
            Node {
                display: Display::None,
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            InspectorQueryList
            @FeathersTreeView
            Node {
                flex_grow: 1.0,
                min_height: px(0),
            }
            on(tree_view_self_update)
            on(query_row_selected)
        ]
    }
}

fn query_text_changed(
    change: On<TextEditChange>,
    inputs: Query<&EditableText, With<QueryListInput>>,
    mut text: ResMut<QueryListText>,
) {
    let Ok(input) = inputs.get(change.event_target()) else {
        return;
    };
    let value = input.value();
    if text.0 != value {
        text.0 = value.to_string();
    }
}

fn sync_query_input(
    text: Res<QueryListText>,
    mut inputs: Query<(Ref<QueryListInput>, &mut EditableText)>,
) {
    for (marker, mut input) in &mut inputs {
        if !(text.is_changed() || marker.is_added()) || input.value() == text.0 {
            continue;
        }
        if text.0.is_empty() {
            input.clear();
        } else {
            input.queue_edit(TextEdit::SelectAll);
            input.queue_edit(TextEdit::Insert(text.0.as_str().into()));
        }
    }
}

fn query_row_selected(
    change: On<ValueChange<Option<Entity>>>,
    lists: Query<(), With<InspectorQueryList>>,
    rows: Query<&InspectorQueryRow>,
    mut commands: Commands,
) {
    if !lists.contains(change.source) {
        return;
    }
    let Some(row) = change.value.and_then(|row| rows.get(row).ok()) else {
        return;
    };
    commands.run_operation_with::<SelectEntity>(OperationArgs::new().with("entity", row.entity));
}

fn show_selection_in_query_list(
    selection: Res<InspectorSelection>,
    mut lists: Query<(Entity, &mut SelectedTreeItem), With<InspectorQueryList>>,
    rows: Query<(Entity, &InspectorQueryRow)>,
    parents: Query<&ChildOf>,
) {
    let selected = selection
        .0
        .as_ref()
        .filter(|selection| selection.source == InspectorSource::Local);
    for (list, mut item) in &mut lists {
        let row = selected.and_then(|selection| {
            rows.iter()
                .find(|(row, shown)| {
                    shown.entity == selection.entity
                        && parents
                            .iter_ancestors(*row)
                            .any(|ancestor| ancestor == list)
                })
                .map(|(row, _)| row)
        });
        if item.0 != row {
            item.0 = row;
        }
    }
}

fn sync_query_list(world: &mut World, lists: &mut QueryState<(Entity, &InspectorQueryList)>) {
    let due = QueryListSync::tick(world);
    let text = world.resource::<QueryListText>().0.clone();
    let shown: Vec<(Entity, usize)> = lists
        .iter(world)
        .filter(|(list, _)| {
            shown_in_world(world, *list)
                && (due
                    || world
                        .get::<ListedQuery>(*list)
                        .is_none_or(|listed| listed.text.as_ref() != Some(&text)))
        })
        .map(|(list, settings)| (list, settings.max_rows))
        .collect();
    if shown.is_empty() {
        return;
    }

    let local = world
        .resource::<InspectorSources>()
        .sources
        .contains(&InspectorSource::Local);
    let remote = !local
        || world
            .resource::<InspectorSelection>()
            .0
            .as_ref()
            .is_some_and(|selection| selection.source != InspectorSource::Local);

    for (list, max_rows) in shown {
        if world
            .get::<ListedQuery>(list)
            .is_some_and(|listed| listed.idle(world, &text, remote))
        {
            continue;
        }
        let kept = world.get::<ListedQuery>(list).is_some();
        let mut listed = match world.get_mut::<ListedQuery>(list) {
            Some(mut listed) => core::mem::take(listed.bypass_change_detection()),
            None => ListedQuery::default(),
        };
        if resolve_text(world, &mut listed, &text) {
            let summary = listed.resolved.summary();
            let problems = listed.resolved.problems().join("\n");
            show_line::<QueryListTerms>(world, list, (!summary.is_empty()).then_some(&summary));
            show_line::<QueryListProblems>(
                world,
                list,
                (!problems.is_empty()).then_some(&problems),
            );
        }
        if listed.note != Some(remote) {
            show_line::<QueryListNote>(world, list, remote.then_some(LOCAL_ONLY_NOTE));
            listed.note = Some(remote);
        }
        match (listed.components.clone(), local) {
            (Some(components), true) => {
                if due {
                    let matches = run_query(world, &mut listed, components, max_rows);
                    let counts = QueryListCounts::Matched {
                        total: matches.total,
                        shown: matches.entities.len(),
                    };
                    show_line::<QueryListStatus>(world, list, Some(&counts.to_string()));
                    let rows = plan_rows(world, &matches.entities);
                    write_rows(world, list, rows);
                }
            }
            (components, _) => {
                let counts = match (listed.resolved.is_empty(), components) {
                    (true, _) => Some(QueryListCounts::Empty),
                    (false, None) => Some(QueryListCounts::Unresolved),
                    (false, Some(_)) => None,
                };
                show_line::<QueryListStatus>(
                    world,
                    list,
                    counts.map(|counts| counts.to_string()).as_deref(),
                );
                write_rows(world, list, Vec::new());
            }
        }
        match kept {
            true => {
                if let Some(mut slot) = world.get_mut::<ListedQuery>(list) {
                    *slot.bypass_change_detection() = listed;
                }
            }
            false => {
                world.entity_mut(list).insert(listed);
            }
        }
    }
}

impl ListedQuery {
    /// Whether a refresh would change nothing: the text was applied, it lists no entities, and
    /// neither the note nor the component names have gone stale.
    fn idle(&self, world: &World, text: &str, remote: bool) -> bool {
        self.text.as_deref() == Some(text)
            && self.components.is_none()
            && self.note == Some(remote)
            && (self.resolved.is_empty()
                || self
                    .names
                    .as_ref()
                    .is_none_or(|names| names.is_current(world)))
    }
}

/// Builds the query when its components changed since it was last built, and runs it.
fn run_query(
    world: &mut World,
    listed: &mut ListedQuery,
    components: QueryComponents,
    max_rows: usize,
) -> EntityMatches {
    if listed
        .built
        .as_ref()
        .is_none_or(|(built, _)| *built != components)
    {
        let state = components.build(world);
        listed.built = Some((components, state));
        listed.builds += 1;
    }
    match listed.built.as_mut() {
        Some((_, state)) => matching_entities(world, state, max_rows),
        None => EntityMatches::default(),
    }
}

/// Resolves `text` again when it changed, or when the world registered more components while a
/// term is unresolved. Returns `true` when it resolved the text.
fn resolve_text(world: &mut World, listed: &mut ListedQuery, text: &str) -> bool {
    let stale = listed
        .names
        .as_ref()
        .is_some_and(|names| !names.is_current(world));
    if listed.text.as_deref() == Some(text) && !(stale && !listed.resolved.is_empty()) {
        return false;
    }
    listed.text = Some(text.to_string());
    listed.resolved = match text.trim().is_empty() {
        true => ResolvedQuery::default(),
        false => {
            if stale || listed.names.is_none() {
                listed.names = Some(ComponentNames::read(world));
            }
            listed
                .names
                .as_ref()
                .map(|names| ResolvedQuery::resolve(names, text))
                .unwrap_or_default()
        }
    };
    listed.components = listed.resolved.components();
    true
}

fn plan_rows(world: &World, entities: &[Entity]) -> Vec<(Entity, QueryRowShown)> {
    let registry = world.get_resource::<AppTypeRegistry>();
    let icons = world
        .get_resource::<EntityIcons>()
        .map(|icons| icons.resolve(world, registry))
        .unwrap_or_default();
    let priorities = world.get_resource::<LabelResolutionRegistry>();
    entities
        .iter()
        .map(|entity| {
            let label = entity_label(world, priorities, *entity);
            let label = match label == entity.to_string() {
                true => label,
                false => format!("{label} ({entity})"),
            };
            let icon = icons.icon(world, *entity).map(ToString::to_string);
            (*entity, QueryRowShown { label, icon })
        })
        .collect()
}

fn write_rows(world: &mut World, list: Entity, planned: Vec<(Entity, QueryRowShown)>) {
    let container = rows_container(world, list);
    let positions: HashMap<Entity, usize> = planned
        .iter()
        .enumerate()
        .map(|(position, (entity, _))| (*entity, position))
        .collect();
    let children: Vec<Entity> = world
        .get::<Children>(container)
        .map(|children| children.to_vec())
        .unwrap_or_default();
    let mut existing: HashMap<Entity, Entity> = HashMap::default();
    for row in children {
        let Some(entity) = world.get::<InspectorQueryRow>(row).map(|row| row.entity) else {
            continue;
        };
        if positions.contains_key(&entity) && !existing.contains_key(&entity) {
            existing.insert(entity, row);
        } else if let Ok(row) = world.get_entity_mut(row) {
            row.despawn();
        }
    }

    let mut order: HashMap<Entity, usize> = HashMap::default();
    for (position, (entity, content)) in planned.into_iter().enumerate() {
        let row = match existing.get(&entity) {
            Some(row) => *row,
            None => {
                let Some(row) = spawn_row(world, container, entity, content.icon.clone()) else {
                    continue;
                };
                row
            }
        };
        order.insert(row, position);
        write_row(world, row, content);
    }

    if let Some(mut selected) = world.get_mut::<SelectedTreeItem>(list)
        && selected.0.is_some_and(|row| !order.contains_key(&row))
    {
        selected.0 = None;
    }
    if let Some(mut children) = world.get_mut::<Children>(container)
        && children
            .iter()
            .enumerate()
            .any(|(position, row)| order.get(row) != Some(&position))
    {
        children.sort_by_key(|row| order.get(row).copied().unwrap_or(usize::MAX));
    }
}

fn spawn_row(
    world: &mut World,
    container: Entity,
    entity: Entity,
    icon: Option<String>,
) -> Option<Entity> {
    match world.spawn_scene(query_row(icon)) {
        Ok(mut row) => {
            row.insert((InspectorQueryRow { entity }, ChildOf(container)));
            Some(row.id())
        }
        Err(error) => {
            warn!("failed to spawn an inspector query row: {error}");
            None
        }
    }
}

fn write_row(world: &mut World, row: Entity, content: QueryRowShown) {
    let old = world.get::<QueryRowShown>(row).cloned();
    if old.as_ref() == Some(&content) {
        return;
    }
    if old.as_ref().is_none_or(|old| old.label != content.label)
        && let Some(label) = descendant_with::<QueryRowLabel>(world, row)
    {
        write_label(
            world,
            label,
            InspectorRowLabel {
                text: content.label.clone(),
                matched: Vec::new(),
            },
        );
    }
    if old.as_ref().is_some_and(|old| old.icon != content.icon)
        && let Some(icon) = descendant_with::<InspectorRowIcon>(world, row)
    {
        show_row_icon(world, icon, content.icon.clone());
    }
    world.entity_mut(row).insert(content);
}

pub(crate) fn show_line<C: Component>(world: &mut World, list: Entity, text: Option<&str>) {
    let Some(line) = world
        .get::<ChildOf>(list)
        .and_then(|body| descendant_with::<C>(world, body.parent()))
    else {
        return;
    };
    let display = match text {
        Some(_) => Display::Flex,
        None => Display::None,
    };
    if let Some(mut node) = world.get_mut::<Node>(line)
        && node.display != display
    {
        node.display = display;
    }
    if let Some(text) = text
        && let Some(mut caption) = world.get_mut::<Text>(line)
        && caption.0 != text
    {
        caption.0 = text.to_string();
    }
}

pub(crate) fn descendant_with<C: Component>(world: &World, root: Entity) -> Option<Entity> {
    let mut stack = alloc::vec![root];
    while let Some(entity) = stack.pop() {
        if world.get::<C>(entity).is_some() {
            return Some(entity);
        }
        if let Some(children) = world.get::<Children>(entity) {
            stack.extend(children.iter().rev().copied());
        }
    }
    None
}

fn query_row(icon: Option<String>) -> impl Scene {
    bsn! {
        @FeathersTreeItem {
            @label: bsn_list! {
                @row_icon(icon.clone())
                ThemeTextColor(tokens::LISTROW_TEXT)
                --
                QueryRowLabel
                @row_label(String::new())
                ThemeTextColor(tokens::LISTROW_TEXT)
            },
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
