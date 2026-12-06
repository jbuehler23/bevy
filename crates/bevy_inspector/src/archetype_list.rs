//! A panel listing the archetypes of the local world, and the plugin that adds it.
//!
//! [`InspectorArchetypesPlugin`] registers [`InspectorPanel::archetypes`] under
//! [`InspectorPanels::ARCHETYPES`]. It is part of `DefaultPlugins` with the `inspector` cargo
//! feature, after the [`InspectorObserversPlugin`](crate::InspectorObserversPlugin), so the panel
//! joins the bottom group after the observer list. An app that does not want it disables the
//! plugin.
//!
//! Each row starts with the number of entities in the archetype, leaving out the inspector's own
//! UI. Then come its components, dimmed, with sparse-set ones marked `(sparse)`, and its id and
//! table, as in `#12, table 3 holds 40 of 64`. The table's numbers are the table's own: every
//! entity stored in it, of any archetype sharing it and of the inspector, and how many it has
//! room for before it grows.
//!
//! Clicking a row narrows the entity tree to the archetype's entities: it adds an
//! [`ARCHETYPE_TOKEN`](crate::entity_tree::ARCHETYPE_TOKEN) token to the tree's filter, or
//! replaces the one there, keeps the rest of the filter, and brings the entity tree to the front.
//! Clicking it again removes the token. The highlighted row is always the archetype the entity
//! tree is narrowed to. Arrow keys move the keyboard focus between rows without changing it, and
//! Enter or Space on the focused row acts as a click.
//!
//! The filter box matches component names fuzzily, and a number, or a number after `#`, matches
//! the archetype with that id. Rows are sorted by entity count, component count or id. "Hide
//! internal" leaves out the archetypes of the engine's bookkeeping entities, see
//! [`InternalComponents`]. "Hide empty" leaves out the archetypes holding none of the app's
//! entities: the empty ones and those holding only the inspector's own UI, see
//! [`InspectorEntities`].
//!
//! The list is refreshed only while it is shown, on the pacing of [`ArchetypeListSync`]. A refresh
//! costs as much as the world has archetypes, plus a walk of the inspector's UI. The components of
//! an archetype never change, so their names are read once per archetype, and rows are only
//! rewritten when what they show changes.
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
use bevy_ecs::{
    archetype::{Archetype, ArchetypeId},
    change_detection::{DetectChanges, Ref},
    component::{Component, StorageType},
    entity::Entity,
    event::EntityEvent,
    hierarchy::{ChildOf, Children},
    observer::On,
    query::{Added, Has, With},
    reflect::ReflectComponent,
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
    controls::{
        list_rows_from_strings, FeathersCheckbox, FeathersSelect, FeathersTextInput,
        FeathersTextInputContainer, FeathersTreeItem, FeathersTreeItemHeader, FeathersTreeView,
        OptionIndex,
    },
    display::{caption, icon},
    theme::{SurfaceLevel, ThemeContext, ThemeTextColor, ThemedText},
    tokens,
};
use bevy_fuzzy::FuzzyPattern;
use bevy_log::warn;
use bevy_platform::collections::HashMap;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, bsn_list, on, Scene, WorldSceneExt};
use bevy_text::{
    EditableText, EditableTextSystems, Justify, LineBreak, Placeholder, TextEdit, TextEditChange,
    TextFont, TextLayout, TextSpan,
};
use bevy_ui::{px, widget::Text, AlignItems, Checked, Display, FlexWrap, Node, UiRect, UiSystems};
use bevy_ui_widgets::{DockSystems, SelectedTreeItem, TreeItemActivate, ValueChange};

use crate::{
    archetypes::{
        archetype_components, archetype_table, archetype_totals, ArchetypeTotals,
        InspectorEntities, InternalComponents, TableReport,
    },
    entity_tree::{
        row_label, rows_container, write_label, EntityTreeFilter, EntityTreeQuery,
        InspectorRowLabel, FILTER_ICON,
    },
    observer_list::status_text,
    panel_visible,
    resource_list::sync_resource_filter_input,
    shown_in_world, sync_when_shown, InspectorPanel, InspectorPanelAppExt, InspectorPanels,
    InspectorPlugin, InspectorSelection, InspectorSource, InspectorSources, OpenInspectorPanel,
    PanelSync,
};

pub mod operations;

/// The default number of rows an archetype list shows. The count line says how many more match.
pub const MAX_ARCHETYPE_ROWS: usize = 500;

/// The line shown while the inspector reads a remote world.
pub const LOCAL_ONLY_NOTE: &str = "Archetypes are listed for the local world only";

/// The tree view that holds the archetype list rows.
#[derive(Component, Debug, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
#[require(ArchetypeListFilter)]
pub struct InspectorArchetypeList {
    /// The number of archetype rows shown.
    pub max_rows: usize,
}

impl Default for InspectorArchetypeList {
    fn default() -> Self {
        Self {
            max_rows: MAX_ARCHETYPE_ROWS,
        }
    }
}

/// A row of the archetype list, and the archetype it displays.
#[derive(Component, Debug, Clone, Copy)]
pub struct InspectorArchetypeRow {
    /// The archetype in the local world.
    pub archetype: ArchetypeId,
}

/// Pacing of the archetype list synchronization pass.
pub type ArchetypeListSync = PanelSync<InspectorArchetypeList>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ArchetypeSort {
    #[default]
    Entities,
    Components,
    Id,
}

impl ArchetypeSort {
    const ALL: [Self; 3] = [Self::Entities, Self::Components, Self::Id];
    const LABELS: [&str; 3] = ["Most entities", "Most components", "Id"];
}

#[derive(Component, Clone, Debug, PartialEq, Eq)]
struct ArchetypeListFilter {
    query: String,
    sort: ArchetypeSort,
    hide_empty: bool,
    hide_internal: bool,
}

impl Default for ArchetypeListFilter {
    fn default() -> Self {
        Self {
            query: String::new(),
            sort: ArchetypeSort::default(),
            hide_empty: true,
            hide_internal: true,
        }
    }
}

#[derive(Component, Default, Clone)]
struct ArchetypeListFilterInput;

#[derive(Component, Default, Clone)]
struct ArchetypeListSortSelect;

#[derive(Component, Default, Clone)]
struct ArchetypeListEmptyToggle;

#[derive(Component, Default, Clone)]
struct ArchetypeListInternalToggle;

#[derive(Component, Default, Clone)]
struct ArchetypeListCount;

#[derive(Component, Default, Clone)]
struct ArchetypeListNote;

#[derive(Component, Default, Clone)]
struct ArchetypeRowCount;

#[derive(Component, Default, Clone)]
struct ArchetypeRowComponents;

#[derive(Component, Default, Clone)]
struct ArchetypeRowTable;

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ArchetypeListCounts {
    listed: usize,
    more: usize,
    filtered: usize,
    internal: usize,
    empty: usize,
    totals: ArchetypeTotals,
}

impl fmt::Display for ArchetypeListCounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let noun = if self.listed == 1 {
            "archetype"
        } else {
            "archetypes"
        };
        write!(f, "{} {noun}", self.listed)?;
        if self.more > 0 {
            write!(f, ", {} more", self.more)?;
        }
        if self.filtered > 0 {
            write!(f, ", {} filtered", self.filtered)?;
        }
        if self.internal > 0 {
            write!(f, ", {} internal hidden", self.internal)?;
        }
        if self.empty > 0 {
            write!(f, ", {} empty hidden", self.empty)?;
        }
        let totals = self.totals;
        write!(
            f,
            "\nWorld: {} archetypes ({} empty), {} tables, {} entities",
            totals.archetypes, totals.empty, totals.tables, totals.entities
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
struct RowContent {
    archetype: ArchetypeId,
    entities: u32,
    matched: Vec<usize>,
    table: TableReport,
}

impl RowContent {
    fn table_text(&self) -> String {
        let table = &self.table;
        format!(
            "   #{}, table {} holds {} of {}",
            self.archetype.index(),
            table.id.as_usize(),
            table.entities,
            table.capacity
        )
    }
}

struct ArchetypeNames {
    label: String,
    folded: String,
}

impl ArchetypeNames {
    fn read(world: &World, archetype: &Archetype) -> Self {
        let components = archetype_components(world, archetype);
        let mut label = String::new();
        for (index, component) in components.iter().enumerate() {
            if index > 0 {
                label.push_str(", ");
            }
            label.push_str(&component.name);
            if component.storage == StorageType::SparseSet {
                label.push_str(" (sparse)");
            }
        }
        let folded = components
            .iter()
            .map(|component| component.name.to_lowercase())
            .collect::<Vec<_>>()
            .join("\n");
        Self { label, folded }
    }
}

#[derive(Component, Default)]
struct ListedArchetypes {
    rows: Vec<RowContent>,
    applied: Option<ArchetypeListFilter>,
    note: Option<bool>,
    names: HashMap<ArchetypeId, ArchetypeNames>,
    matches: Matches,
}

#[derive(Default)]
struct Matches {
    query: String,
    found: HashMap<ArchetypeId, Option<Found>>,
}

#[derive(Clone)]
struct Found {
    matched: Vec<usize>,
    contains_query: bool,
}

/// Registers the archetype list panel, its synchronization systems, the row context menu and its
/// operations. It adds [`InspectorPlugin`] if needed.
#[derive(Default)]
pub struct InspectorArchetypesPlugin;

impl Plugin for InspectorArchetypesPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InspectorPlugin)
            .register_inspector_panel(InspectorPanels::ARCHETYPES, InspectorPanel::archetypes())
            .init_resource::<ArchetypeListSync>()
            .add_systems(
                PostUpdate,
                (
                    archetype_list_visible.pipe(sync_when_shown::<InspectorArchetypeList>),
                    sync_archetype_list.run_if(archetype_list_visible),
                    show_tree_filter_in_archetype_list.run_if(
                        resource_changed::<EntityTreeFilter>
                            .or_eager(any_match_filter::<Added<InspectorArchetypeRow>>),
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
                sync_archetype_filter_controls
                    .ambiguous_with_all()
                    .after(sync_resource_filter_input)
                    .before(EditableTextSystems)
                    .before(UiSystems::Prepare),
            );
        operations::build(app);
    }
}

/// Returns `true` if an archetype list is showing.
pub fn archetype_list_visible(
    panels: Query<Entity, With<InspectorArchetypeList>>,
    visibilities: Query<&bevy_camera::visibility::Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    panel_visible(panels, visibilities, nodes, parents)
}

/// The filter box, the sort and "Hide empty" controls, the count line, and the scrolling list of
/// the local world's archetypes, one row per archetype.
pub fn archetype_list_body() -> impl Scene {
    let sorts = list_rows_from_strings(ArchetypeSort::LABELS, Some(0));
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
                ArchetypeListFilterInput
                @FeathersTextInput
                TextFont {
                    font_size: size::SMALL_FONT,
                }
                template(|_| Ok(Placeholder::new("Filter...")))
                on(archetype_filter_changed)
            ]
            --
            Node {
                flex_grow: 0.0,
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                column_gap: px(8),
                row_gap: px(2),
                padding: UiRect::axes(px(8), px(2)),
            }
            Children [
                ArchetypeListSortSelect
                @FeathersSelect {
                    @options: {sorts},
                }
                Node {
                    flex_grow: 1.0,
                    min_width: px(120),
                    max_width: px(180),
                }
                on(archetype_sort_changed)
                --
                ArchetypeListInternalToggle
                @FeathersCheckbox {
                    @caption: bsn! { @caption("Hide internal") }
                }
                Node {
                    flex_shrink: 0.0,
                }
                on(archetype_toggle_changed)
                --
                ArchetypeListEmptyToggle
                @FeathersCheckbox {
                    @caption: bsn! { @caption("Hide empty") }
                }
                Node {
                    flex_shrink: 0.0,
                }
                on(archetype_toggle_changed)
            ]
            --
            ArchetypeListCount
            @status_text()
            Node {
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            ArchetypeListNote
            @status_text()
            Node {
                display: Display::None,
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            InspectorArchetypeList
            @FeathersTreeView
            Node {
                flex_grow: 1.0,
                min_height: px(0),
            }
            on(archetype_row_activated)
        ]
    }
}

fn list_beside(
    control: Entity,
    parents: &Query<&ChildOf>,
    children: &Query<&Children>,
    lists: &Query<&mut ArchetypeListFilter, With<InspectorArchetypeList>>,
) -> Option<Entity> {
    parents.iter_ancestors(control).find_map(|ancestor| {
        children
            .get(ancestor)
            .ok()?
            .iter()
            .copied()
            .find(|child| lists.contains(*child))
    })
}

fn archetype_filter_changed(
    change: On<TextEditChange>,
    inputs: Query<&EditableText, With<ArchetypeListFilterInput>>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut lists: Query<&mut ArchetypeListFilter, With<InspectorArchetypeList>>,
) {
    let Ok(input) = inputs.get(change.event_target()) else {
        return;
    };
    let Some(list) = list_beside(change.event_target(), &parents, &children, &lists) else {
        return;
    };
    let query = input.value();
    if let Ok(mut filter) = lists.get_mut(list)
        && filter.query != query
    {
        filter.query = query.to_string();
    }
}

fn archetype_sort_changed(
    change: On<ValueChange<Entity>>,
    selects: Query<(), With<ArchetypeListSortSelect>>,
    options: Query<&OptionIndex>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut lists: Query<&mut ArchetypeListFilter, With<InspectorArchetypeList>>,
) {
    let Some(sort) = options
        .get(change.value)
        .ok()
        .and_then(|option| ArchetypeSort::ALL.get(option.0))
        .filter(|_| selects.contains(change.source))
    else {
        return;
    };
    let Some(list) = list_beside(change.source, &parents, &children, &lists) else {
        return;
    };
    if let Ok(mut filter) = lists.get_mut(list)
        && filter.sort != *sort
    {
        filter.sort = *sort;
    }
}

fn archetype_toggle_changed(
    change: On<ValueChange<bool>>,
    toggles: Query<(
        Has<ArchetypeListEmptyToggle>,
        Has<ArchetypeListInternalToggle>,
    )>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut lists: Query<&mut ArchetypeListFilter, With<InspectorArchetypeList>>,
) {
    let Ok((empty, internal)) = toggles.get(change.source) else {
        return;
    };
    let Some(list) = list_beside(change.source, &parents, &children, &lists) else {
        return;
    };
    let Ok(mut filter) = lists.get_mut(list) else {
        return;
    };
    if empty && filter.hide_empty != change.value {
        filter.hide_empty = change.value;
    }
    if internal && filter.hide_internal != change.value {
        filter.hide_internal = change.value;
    }
}

fn archetype_row_activated(
    activate: On<TreeItemActivate>,
    rows: Query<&InspectorArchetypeRow>,
    mut filter: ResMut<EntityTreeFilter>,
    mut commands: Commands,
) {
    let Ok(row) = rows.get(activate.item) else {
        return;
    };
    let query = EntityTreeQuery::parse(&filter.0);
    if query.names_archetype(row.archetype) {
        filter.0 = query.text;
    } else {
        filter.0 = query.with_archetype(row.archetype);
        commands.trigger(OpenInspectorPanel::new(InspectorPanels::ENTITIES));
    }
}

fn sync_archetype_filter_controls(
    lists: Query<(Entity, Ref<ArchetypeListFilter>)>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut inputs: Query<&mut EditableText, With<ArchetypeListFilterInput>>,
    toggles: Query<(
        Has<Checked>,
        Has<ArchetypeListEmptyToggle>,
        Has<ArchetypeListInternalToggle>,
    )>,
    mut commands: Commands,
) {
    for (list, filter) in &lists {
        if !filter.is_changed() {
            continue;
        }
        let Ok(body) = parents.get(list).map(ChildOf::parent) else {
            continue;
        };
        for control in children.iter_descendants(body) {
            if let Ok(mut input) = inputs.get_mut(control)
                && input.value() != filter.query
            {
                if filter.query.is_empty() {
                    input.clear();
                } else {
                    input.queue_edit(TextEdit::SelectAll);
                    input.queue_edit(TextEdit::Insert(filter.query.as_str().into()));
                }
            }
            let Ok((checked, empty, internal)) = toggles.get(control) else {
                continue;
            };
            let wanted = match (empty, internal) {
                (true, _) => filter.hide_empty,
                (_, true) => filter.hide_internal,
                _ => continue,
            };
            if checked != wanted {
                if wanted {
                    commands.entity(control).insert(Checked);
                } else {
                    commands.entity(control).remove::<Checked>();
                }
            }
        }
    }
}

fn show_tree_filter_in_archetype_list(
    filter: Res<EntityTreeFilter>,
    mut lists: Query<(Entity, &mut SelectedTreeItem), With<InspectorArchetypeList>>,
    rows: Query<(Entity, &InspectorArchetypeRow)>,
    parents: Query<&ChildOf>,
) {
    let query = EntityTreeQuery::parse(&filter.0);
    for (list, mut item) in &mut lists {
        let row = rows
            .iter()
            .find(|(row, shown)| {
                query.names_archetype(shown.archetype)
                    && parents
                        .iter_ancestors(*row)
                        .any(|ancestor| ancestor == list)
            })
            .map(|(row, _)| row);
        if item.0 != row {
            item.0 = row;
        }
    }
}

struct Candidate<'w> {
    archetype: &'w Archetype,
    contains_query: bool,
    row: RowContent,
}

fn plan_rows(
    world: &World,
    inspector: &InspectorEntities,
    filter: &ArchetypeListFilter,
    names: &mut HashMap<ArchetypeId, ArchetypeNames>,
    matches: &mut Matches,
    max_rows: usize,
) -> (Vec<RowContent>, ArchetypeListCounts) {
    let text = filter.query.trim();
    if matches.query != text {
        matches.query = text.to_string();
        matches.found.clear();
    }
    let pattern = FuzzyPattern::new(text);
    let id_query = text.strip_prefix('#').unwrap_or(text).parse::<usize>().ok();
    let word =
        (!text.is_empty() && !text.contains(char::is_whitespace)).then(|| text.to_lowercase());
    let internal = InternalComponents::new(world);
    let mut counts = ArchetypeListCounts {
        totals: archetype_totals(world),
        ..Default::default()
    };
    let mut candidates: Vec<Candidate> = Vec::new();
    for archetype in world.archetypes().iter() {
        let id = archetype.id();
        let entities = archetype.len().saturating_sub(inspector.in_archetype(id));
        if filter.hide_empty && entities == 0 {
            counts.empty += 1;
            continue;
        }
        if filter.hide_internal && internal.marks(archetype) {
            counts.internal += 1;
            continue;
        }
        let mut matched = Vec::new();
        let mut contains_query = false;
        if !pattern.is_empty() {
            let found = matches.found.entry(id).or_insert_with(|| {
                let read = names
                    .entry(id)
                    .or_insert_with(|| ArchetypeNames::read(world, archetype));
                pattern.match_str(&read.label).map(|found| Found {
                    matched: found.indices,
                    contains_query: word.as_ref().is_some_and(|word| read.folded.contains(word)),
                })
            });
            match found {
                Some(found) => {
                    matched.clone_from(&found.matched);
                    contains_query = found.contains_query;
                }
                None if id_query == Some(id.index()) => {}
                None => {
                    counts.filtered += 1;
                    continue;
                }
            }
        }
        candidates.push(Candidate {
            archetype,
            contains_query,
            row: RowContent {
                archetype: id,
                entities,
                matched,
                table: archetype_table(world, archetype),
            },
        });
    }
    match filter.sort {
        ArchetypeSort::Entities => candidates.sort_by(|a, b| {
            b.row
                .entities
                .cmp(&a.row.entities)
                .then(a.row.archetype.cmp(&b.row.archetype))
        }),
        ArchetypeSort::Components => candidates.sort_by(|a, b| {
            b.archetype
                .component_count()
                .cmp(&a.archetype.component_count())
                .then(b.row.entities.cmp(&a.row.entities))
                .then(a.row.archetype.cmp(&b.row.archetype))
        }),
        ArchetypeSort::Id => candidates.sort_by_key(|candidate| candidate.row.archetype),
    }
    candidates.sort_by_key(|candidate| !candidate.contains_query);
    counts.more = candidates.len().saturating_sub(max_rows);
    candidates.truncate(max_rows);
    counts.listed = candidates.len();
    let rows = candidates
        .into_iter()
        .map(|candidate| {
            names
                .entry(candidate.row.archetype)
                .or_insert_with(|| ArchetypeNames::read(world, candidate.archetype));
            candidate.row
        })
        .collect();
    (rows, counts)
}

fn sync_archetype_list(
    world: &mut World,
    lists: &mut bevy_ecs::query::QueryState<(
        Entity,
        &InspectorArchetypeList,
        &ArchetypeListFilter,
    )>,
) {
    let due = ArchetypeListSync::tick(world);
    let shown: Vec<(Entity, usize, ArchetypeListFilter)> = lists
        .iter(world)
        .filter(|(list, _, filter)| {
            shown_in_world(world, *list)
                && (due
                    || world
                        .get::<ListedArchetypes>(*list)
                        .is_none_or(|listed| listed.applied.as_ref() != Some(*filter)))
        })
        .map(|(list, settings, filter)| (list, settings.max_rows, filter.clone()))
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

    let mut taken: Vec<(Entity, ListedArchetypes)> = shown
        .iter()
        .map(|(list, ..)| {
            let listed = world
                .entity_mut(*list)
                .take::<ListedArchetypes>()
                .unwrap_or_default();
            (*list, listed)
        })
        .collect();
    let plans: Vec<(Vec<RowContent>, ArchetypeListCounts)> = {
        let world: &World = world;
        let inspector = local.then(|| InspectorEntities::count(world));
        taken
            .iter_mut()
            .zip(&shown)
            .map(
                |((_, listed), (_, max_rows, filter))| match inspector.as_ref() {
                    Some(inspector) => plan_rows(
                        world,
                        inspector,
                        filter,
                        &mut listed.names,
                        &mut listed.matches,
                        *max_rows,
                    ),
                    None => (Vec::new(), ArchetypeListCounts::default()),
                },
            )
            .collect()
    };

    for (((list, mut listed), (_, _, filter)), (planned, counts)) in
        taken.into_iter().zip(shown).zip(plans)
    {
        if listed.note != Some(remote) {
            show_note(world, list, remote);
            listed.note = Some(remote);
        }
        show_counts(world, list, counts);
        if listed.rows != planned {
            write_rows(world, list, &listed.rows, &planned, &listed.names);
            listed.rows = planned;
        }
        listed.applied = Some(filter);
        world.entity_mut(list).insert((listed, counts));
    }
}

fn write_rows(
    world: &mut World,
    list: Entity,
    previous: &[RowContent],
    planned: &[RowContent],
    names: &HashMap<ArchetypeId, ArchetypeNames>,
) {
    let rows = rows_container(world, list);
    let previous: HashMap<ArchetypeId, &RowContent> =
        previous.iter().map(|row| (row.archetype, row)).collect();
    let shown: HashMap<ArchetypeId, usize> = planned
        .iter()
        .enumerate()
        .map(|(position, row)| (row.archetype, position))
        .collect();
    let existing: HashMap<ArchetypeId, Entity> = world
        .get::<Children>(rows)
        .map(|children| {
            children
                .iter()
                .copied()
                .filter_map(|row| Some((world.get::<InspectorArchetypeRow>(row)?.archetype, row)))
                .collect()
        })
        .unwrap_or_default();

    for (archetype, row) in &existing {
        if !shown.contains_key(archetype)
            && let Ok(row) = world.get_entity_mut(*row)
        {
            row.despawn();
        }
    }

    for content in planned {
        let Some(names) = names.get(&content.archetype) else {
            continue;
        };
        let (row, old) = match existing.get(&content.archetype) {
            Some(row) => (*row, previous.get(&content.archetype).copied()),
            None => match world.spawn_scene(archetype_row()) {
                Ok(mut row) => {
                    row.insert((
                        InspectorArchetypeRow {
                            archetype: content.archetype,
                        },
                        ChildOf(rows),
                    ));
                    let row = row.id();
                    if let Some(header) = descendant_with::<FeathersTreeItemHeader>(world, row)
                        && let Some(mut node) = world.get_mut::<Node>(header)
                    {
                        node.align_items = AlignItems::FlexStart;
                    }
                    (row, None)
                }
                Err(error) => {
                    warn!("failed to spawn an inspector archetype row: {error}");
                    continue;
                }
            },
        };
        if old == Some(content) {
            continue;
        }
        if old.is_none_or(|old| old.entities != content.entities) {
            set_text::<ArchetypeRowCount>(world, row, content.entities.to_string());
        }
        if let Some(label) = descendant_with::<ArchetypeRowComponents>(world, row) {
            if old.is_none_or(|old| old.matched != content.matched) {
                write_label(
                    world,
                    label,
                    InspectorRowLabel {
                        text: names.label.clone(),
                        matched: content.matched.clone(),
                    },
                );
                world.entity_mut(label).with_child((
                    ArchetypeRowTable,
                    TextSpan::new(content.table_text()),
                    ThemedText,
                    ThemeTextColor(tokens::LISTROW_TEXT_DISABLED),
                ));
            } else if old.is_some_and(|old| old.table != content.table)
                && let Some(span) = descendant_with::<ArchetypeRowTable>(world, label)
                && let Some(mut text) = world.get_mut::<TextSpan>(span)
            {
                text.0 = content.table_text();
            }
        }
        if let Some(header) = descendant_with::<FeathersTreeItemHeader>(world, row) {
            operations::describe_row(world, header, content, old.is_none());
        }
    }

    let positions: HashMap<Entity, usize> = world
        .get::<Children>(rows)
        .map(|children| {
            children
                .iter()
                .copied()
                .filter_map(|row| {
                    let archetype = world.get::<InspectorArchetypeRow>(row)?.archetype;
                    Some((row, *shown.get(&archetype)?))
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(mut selected) = world.get_mut::<SelectedTreeItem>(list)
        && selected.0.is_some_and(|row| !positions.contains_key(&row))
    {
        selected.0 = None;
    }
    if let Some(mut children) = world.get_mut::<Children>(rows) {
        children.sort_by_key(|row| positions.get(row).copied().unwrap_or(usize::MAX));
    }
}

fn set_text<C: Component>(world: &mut World, root: Entity, text: String) {
    if let Some(entity) = descendant_with::<C>(world, root)
        && let Some(mut label) = world.get_mut::<Text>(entity)
        && label.0 != text
    {
        label.0 = text;
    }
}

fn show_counts(world: &mut World, list: Entity, counts: ArchetypeListCounts) {
    if world.get::<ArchetypeListCounts>(list) == Some(&counts) {
        return;
    }
    let Some(body) = world.get::<ChildOf>(list).map(ChildOf::parent) else {
        return;
    };
    set_text::<ArchetypeListCount>(world, body, counts.to_string());
}

fn show_note(world: &mut World, list: Entity, remote: bool) {
    let Some(note) = world
        .get::<ChildOf>(list)
        .and_then(|body| descendant_with::<ArchetypeListNote>(world, body.parent()))
    else {
        return;
    };
    let display = if remote { Display::Flex } else { Display::None };
    if let Some(mut node) = world.get_mut::<Node>(note)
        && node.display != display
    {
        node.display = display;
    }
    if let Some(mut text) = world.get_mut::<Text>(note)
        && text.0 != LOCAL_ONLY_NOTE
    {
        text.0 = LOCAL_ONLY_NOTE.to_string();
    }
}

fn descendant_with<C: Component>(world: &World, root: Entity) -> Option<Entity> {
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

fn archetype_row() -> impl Scene {
    bsn! {
        @FeathersTreeItem {
            @label: bsn_list! {
                ArchetypeRowCount
                @caption(String::new())
                ThemeTextColor(tokens::LISTROW_TEXT)
                Node {
                    min_width: px(28),
                    flex_shrink: 0.0,
                }
                TextLayout {
                    justify: Justify::Right,
                    linebreak: LineBreak::NoWrap,
                }
                --
                ArchetypeRowComponents
                @row_label(String::new())
                ThemeTextColor(tokens::TEXT_DIM)
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    min_width: px(0),
                    margin: UiRect::left(px(4)),
                }
                TextLayout {
                    linebreak: LineBreak::WordOrCharacter,
                }
            },
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
