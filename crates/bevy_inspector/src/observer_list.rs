//! A panel listing the observers of the local world, the plugin that adds it, and the operations
//! that select observers and the entities they watch.
//!
//! [`InspectorObserversPlugin`] registers [`InspectorPanel::observers`] under
//! [`InspectorPanels::OBSERVERS`]. It is part of `DefaultPlugins` with the `inspector` cargo
//! feature, after [`InspectorDefaultPanelsPlugin`](crate::InspectorDefaultPanelsPlugin). The panel
//! joins the bottom group, where its wide rows have room. An app that does not want it disables
//! the plugin.
//!
//! Each row shows an observer's system, then dimmed its events, its component scope and what it
//! watches, as read by [`ObserverReader`]. Its tooltip has the full paths. Clicking a row selects
//! the observer entity, and its context menu, [`OBSERVER_CONTEXT`], selects the observer or an
//! entity it watches. The entity tree's context menu gains [`ShowObservers`].
//!
//! The list leaves out the inspector's own observers, and the engine's while
//! [`ObserverListFilter::hide_engine`] is set, see [`ObserverOrigin`]. It is refreshed only while
//! it is shown, on the pacing of [`ObserverListSync`]. A refresh tells whose each observer is by
//! walking the ancestors of the observer and of the live entities it watches, sorts the rest by
//! system name, and builds full records, with names and target labels, only for the rows it shows.
//! A query with text to match builds a record for every observer past the origin filter. Rows are
//! only rewritten when what they show changes.
//!
//! The list is read from the local world only. While the inspector reads a remote app, it shows
//! [`LOCAL_ONLY_NOTE`]. Without debug names it names each row after its observer entity and shows
//! [`NAMES_NOTE`].

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt;

use bevy_app::{App, Plugin, PostUpdate, Propagate, PropagateOver};
use bevy_camera::visibility::VisibilitySystems;
use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    entity::Entity,
    event::EntityEvent,
    hierarchy::{ChildOf, Children},
    observer::{ObservedBy, Observer, On},
    query::QueryState,
    query::{Added, Has, With},
    reflect::{ReflectComponent, ReflectResource},
    resource::Resource,
    schedule::{
        common_conditions::{any_match_filter, resource_changed},
        IntoScheduleConfigs, SystemCondition,
    },
    system::{Commands, In, IntoSystem, Query, Res, ResMut},
    template::template,
    world::World,
};
use bevy_feathers::{
    constants::{fonts, size},
    containers::subpane_body,
    controls::{
        FeathersCheckbox, FeathersTextInput, FeathersTextInputContainer, FeathersTooltipContent,
        FeathersTreeItem, FeathersTreeItemHeader, FeathersTreeView,
    },
    display::{caption, icon},
    theme::{SurfaceLevel, ThemeContext, ThemeTextColor, ThemedText},
    tokens,
};
use bevy_fuzzy::FuzzyPattern;
use bevy_log::warn;
use bevy_operations::{
    availability_system, operation_menu_items, operation_system, reason_system, AvailabilitySystem,
    Operation, OperationArgs, OperationContextMenuAppExt, OperationContextMenus,
    OperationMenuEntry, OperationParam, OperationResult, OperationSystem, OperationUndo,
    OperationValueKind, Operations, OperationsAppExt, ReasonSystem, ShowOperationContextMenu,
};
use bevy_platform::collections::HashMap;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, bsn_list, on, Scene, WorldSceneExt};
use bevy_text::{
    EditableText, EditableTextSystems, FontSize, FontSourceTemplate, FontWeight, LineBreak,
    Placeholder, TextEdit, TextEditChange, TextFont, TextLayout,
};
use bevy_ui::{
    px, widget::Text, AlignItems, Checked, Display, JustifyContent, Node, Overflow, UiRect,
    UiSystems,
};
use bevy_ui_widgets::{
    popover::PopoverSide, tree_view_self_update, ContextMenuRequest, DockSystems, HasContextMenu,
    SelectedTreeItem, Tooltip, ValueChange,
};
use bevy_utils::DebugName;

use crate::{
    entity_tree::{
        row_label, row_label_entity, rows_container, write_label, InspectorRowLabel, TreeReveal,
        FILTER_ICON,
    },
    observers::{
        live_targets, observer_origin, ObserverOrigin, ObserverReader, ObserverRecord,
        ObserverSortKey,
    },
    operations::{SelectEntity, ENTITY_CONTEXT},
    panel_visible,
    resource_list::sync_resource_filter_input,
    shown_in_world, sync_when_shown, InspectableEntity, InspectorPanel, InspectorPanelAppExt,
    InspectorPanels, InspectorPlugin, InspectorSelection, InspectorSource, InspectorSources,
    OpenInspectorPanel, PanelSync,
};

/// The default number of rows an observer list shows. The count line says how many more match.
pub const MAX_OBSERVER_ROWS: usize = 500;

/// The context menu of a row of the observer list. Its target argument is `entity`, the observer
/// entity.
///
/// An entry for [`SelectObserverTarget`] without a `target` argument becomes a submenu with an
/// entry per watched entity when the observer watches more than one.
pub const OBSERVER_CONTEXT: &str = "inspector.observer";

/// The filter token that keeps the observers watching an entity, as in `watches:12v0`.
///
/// The entity is written as it displays, or by its index alone, as in `watches:12`. Several tokens
/// keep the observers watching any of them.
pub const WATCHES_TOKEN: &str = "watches:";

/// The tree view that holds the observer list rows.
#[derive(Component, Debug, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct InspectorObserverList {
    /// The number of observer rows shown.
    pub max_rows: usize,
}

impl Default for InspectorObserverList {
    fn default() -> Self {
        Self {
            max_rows: MAX_OBSERVER_ROWS,
        }
    }
}

/// A row of the observer list, and the observer entity it displays.
#[derive(Component, Debug, Clone, Reflect)]
#[reflect(Component, Debug, Clone)]
pub struct InspectorObserverRow {
    /// The observer entity in the local world.
    pub observer: Entity,
}

/// The header line of an observer row, which opens the [`OBSERVER_CONTEXT`] menu.
#[derive(Component, Debug, Clone)]
#[require(HasContextMenu)]
pub struct ObserverRowMenu {
    /// The observer entity in the local world.
    pub observer: Entity,
    /// The listed entities the observer watches, each with its label.
    pub targets: Vec<(Entity, String)>,
    /// The live watched entities beyond `targets`.
    pub more: usize,
}

/// Marker for the dimmed label of an observer row: its events, component scope and targets.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct ObserverRowDetail;

/// Marker for the text input holding the observer list filter query.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct ObserverListFilterInput;

/// Marker for the checkbox that sets [`ObserverListFilter::hide_engine`].
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct ObserverListEngineToggle;

/// Marker for the caption counting the listed and hidden observers.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct ObserverListCount;

/// Marker for the caption shown while the inspector reads a remote world, or when debug names
/// are off.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct ObserverListNote;

/// The line of [`ObserverListNote`] shown while the inspector reads a remote world.
pub const LOCAL_ONLY_NOTE: &str = "Observers are listed for the local world only";

/// The line of [`ObserverListNote`] shown without debug names. Rows are then named after their
/// observer entity, and the engine checkbox is hidden.
pub const NAMES_NOTE: &str =
    "System, event and component names and hiding engine observers need the debug cargo feature";

/// The query and options filtering the observer list.
///
/// The query keeps the observers that fuzzy match it (see [`FuzzyPattern`]) on their system name,
/// event names, component names and the labels of the entities they watch, with the matched
/// characters highlighted. Its [`WATCHES_TOKEN`] tokens keep the observers watching the given
/// entities, see [`ObserverQuery`]. Rows stay sorted by system name.
#[derive(Resource, Debug, Clone, PartialEq, Eq, Reflect)]
#[reflect(Resource, Debug, Default, Clone, PartialEq)]
pub struct ObserverListFilter {
    /// The filter query.
    pub query: String,
    /// Whether the engine's observers are left out. A query with a [`WATCHES_TOKEN`] token lists
    /// them all the same.
    pub hide_engine: bool,
}

impl Default for ObserverListFilter {
    fn default() -> Self {
        Self {
            query: String::new(),
            hide_engine: true,
        }
    }
}

/// An [`ObserverListFilter`] query split into its [`WATCHES_TOKEN`] tokens and the fuzzy text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObserverQuery {
    /// The entities of the `watches:` tokens, as typed.
    pub watches: Vec<String>,
    /// The rest of the query, matched fuzzily.
    pub text: String,
}

impl ObserverQuery {
    /// Splits `query` on whitespace into its `watches:` tokens and the rest.
    pub fn parse(query: &str) -> Self {
        let mut watches = Vec::new();
        let mut words = Vec::new();
        for word in query.split_whitespace() {
            match word.strip_prefix(WATCHES_TOKEN) {
                Some("") => {}
                Some(entity) => watches.push(entity.to_string()),
                None => words.push(word),
            }
        }
        Self {
            watches,
            text: words.join(" "),
        }
    }

    /// The query that keeps the observers watching `entity`.
    pub fn watching(entity: Entity) -> String {
        format!("{WATCHES_TOKEN}{entity}")
    }

    /// Whether the query has no `watches:` token, or `observer` watches a live entity of one of
    /// them.
    pub fn keeps(&self, world: &World, observer: &Observer) -> bool {
        self.watches.is_empty()
            || live_targets(world, observer).any(|target| {
                self.watches.iter().any(|typed| {
                    *typed == target.to_string() || *typed == target.index().to_string()
                })
            })
    }
}

/// How many observers an observer list shows and leaves out.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq, Reflect)]
#[reflect(Component, Debug, Default, Clone, PartialEq)]
pub struct ObserverListCounts {
    /// The rows shown.
    pub listed: usize,
    /// The matching observers beyond the row limit.
    pub more: usize,
    /// The observers the query leaves out.
    pub filtered: usize,
    /// The engine observers left out by [`ObserverListFilter::hide_engine`].
    pub engine: usize,
    /// The inspector's own observers, which are always left out.
    pub inspector: usize,
}

impl fmt::Display for ObserverListCounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let noun = if self.listed == 1 {
            "observer"
        } else {
            "observers"
        };
        write!(f, "{} {noun}", self.listed)?;
        if self.more > 0 {
            write!(f, ", {} more", self.more)?;
        }
        if self.filtered > 0 {
            write!(f, ", {} filtered", self.filtered)?;
        }
        if self.engine > 0 {
            write!(f, ", {} engine hidden", self.engine)?;
        }
        Ok(())
    }
}

impl ObserverListCounts {
    /// The tooltip of the count line, which counts the hidden observers.
    pub fn hidden_detail(&self) -> String {
        format!(
            "{} engine observers hidden\n{} inspector observers hidden",
            self.engine, self.inspector
        )
    }
}

/// What a row of the list shows, as last written.
#[derive(Clone, Debug, PartialEq)]
struct RowContent {
    observer: Entity,
    system: InspectorRowLabel,
    detail: InspectorRowLabel,
    tooltip: Vec<(&'static str, String)>,
    targets: Vec<(Entity, String)>,
    more: usize,
}

/// The rows, filter and counts an observer list last displayed, and how many refreshes ran.
#[derive(Component, Default)]
struct ListedObservers {
    rows: Vec<RowContent>,
    filter: Option<ObserverListFilter>,
    note: Option<String>,
    refreshes: usize,
    records_built: usize,
}

/// Whether the observer list reads system and event names, which defaults to whether the
/// `debug` feature fills in [`DebugName`]. Turning it off shows the list as an app
/// without the feature sees it.
#[derive(Resource)]
pub(crate) struct ObserverNames(pub(crate) bool);

impl Default for ObserverNames {
    fn default() -> Self {
        Self(DebugName::ENABLED)
    }
}

/// Pacing of the observer list synchronization pass.
pub type ObserverListSync = PanelSync<InspectorObserverList>;

/// Registers the observer list panel, its synchronization systems, its context menu and the
/// [`ShowObservers`] and [`SelectObserverTarget`] operations. It adds
/// [`InspectorPlugin`] if needed.
#[derive(Default)]
pub struct InspectorObserversPlugin;

impl Plugin for InspectorObserversPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InspectorPlugin)
            .register_inspector_panel(InspectorPanels::OBSERVERS, InspectorPanel::observers())
            .init_resource::<ObserverListSync>()
            .init_resource::<ObserverListFilter>()
            .init_resource::<ObserverNames>()
            .register_operation::<ShowObservers>()
            .register_operation::<SelectObserverTarget>()
            .add_context_menu_entry(
                OBSERVER_CONTEXT,
                OperationMenuEntry::operation::<SelectEntity>().with_label("Select Observer"),
            )
            .add_context_menu_entry(
                OBSERVER_CONTEXT,
                OperationMenuEntry::operation::<SelectObserverTarget>(),
            )
            .add_context_menu_entry(ENTITY_CONTEXT, OperationMenuEntry::Separator)
            .add_context_menu_entry(
                ENTITY_CONTEXT,
                OperationMenuEntry::operation::<ShowObservers>(),
            )
            .add_observer(open_observer_row_menu)
            .add_systems(
                PostUpdate,
                (
                    observer_list_visible.pipe(sync_when_shown::<InspectorObserverList>),
                    sync_observer_list.run_if(observer_list_visible),
                    show_selection_in_observer_list.run_if(
                        resource_changed::<InspectorSelection>
                            .or_eager(any_match_filter::<Added<InspectorObserverRow>>),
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
                (sync_observer_filter_input, sync_engine_toggle)
                    .chain()
                    .ambiguous_with_all()
                    .after(sync_resource_filter_input)
                    .before(EditableTextSystems)
                    .before(UiSystems::Prepare),
            );
    }
}

/// Returns `true` if an observer list is showing.
pub fn observer_list_visible(
    panels: Query<Entity, With<InspectorObserverList>>,
    visibilities: Query<&bevy_camera::visibility::Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    panel_visible(panels, visibilities, nodes, parents)
}

/// The filter box, the count line with the engine checkbox, and the scrolling list of the local
/// world's observers, one row per observer.
pub fn observer_list_body() -> impl Scene {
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
                ObserverListFilterInput
                @FeathersTextInput
                TextFont {
                    font_size: size::SMALL_FONT,
                }
                template(|_| Ok(Placeholder::new("Filter...")))
                on(inspector_observer_filter_changed)
            ]
            --
            Node {
                flex_grow: 0.0,
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                column_gap: px(8),
                padding: UiRect::axes(px(8), px(2)),
            }
            Children [
                ObserverListCount
                @status_text()
                Tooltip::new("").with_show_on_focus(false)
                Node {
                    min_width: px(0),
                    overflow: Overflow::clip(),
                }
                TextLayout {
                    linebreak: LineBreak::NoWrap,
                }
                --
                ObserverListEngineToggle
                @FeathersCheckbox {
                    @caption: bsn! { @caption("Hide engine") }
                }
                Node {
                    flex_shrink: 0.0,
                }
                on(inspector_observer_engine_toggled)
            ]
            --
            ObserverListNote
            @status_text()
            Node {
                display: Display::None,
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            InspectorObserverList
            @FeathersTreeView
            Node {
                flex_grow: 1.0,
                min_height: px(0),
            }
            on(tree_view_self_update)
            on(inspector_observer_selected)
        ]
    }
}

pub(crate) fn status_text() -> impl Scene {
    bsn! {
        Text(String::new())
        TextFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: FontSize::Px(13.0),
            weight: FontWeight::NORMAL,
        }
        PropagateOver<TextFont>
        ThemeTextColor(tokens::LISTROW_TEXT_DISABLED)
    }
}

/// Observer that selects the observer entity of the clicked row.
pub fn inspector_observer_selected(
    change: On<ValueChange<Option<Entity>>>,
    lists: Query<(), With<InspectorObserverList>>,
    rows: Query<&InspectorObserverRow>,
    mut selection: ResMut<InspectorSelection>,
) {
    if !lists.contains(change.source) {
        return;
    }
    selection.0 = change
        .value
        .and_then(|row| rows.get(row).ok())
        .map(|row| InspectableEntity::new(row.observer, InspectorSource::Local));
}

/// Observer that copies the filter input's text into [`ObserverListFilter::query`].
pub fn inspector_observer_filter_changed(
    change: On<TextEditChange>,
    inputs: Query<&EditableText, With<ObserverListFilterInput>>,
    mut filter: ResMut<ObserverListFilter>,
) {
    let Ok(input) = inputs.get(change.event_target()) else {
        return;
    };
    let query = input.value();
    if filter.query != query {
        filter.query = query.to_string();
    }
}

/// Observer that copies the engine checkbox into [`ObserverListFilter::hide_engine`].
pub fn inspector_observer_engine_toggled(
    change: On<ValueChange<bool>>,
    toggles: Query<(), With<ObserverListEngineToggle>>,
    mut filter: ResMut<ObserverListFilter>,
) {
    if toggles.contains(change.source) && filter.hide_engine != change.value {
        filter.hide_engine = change.value;
    }
}

fn sync_observer_filter_input(
    filter: Res<ObserverListFilter>,
    mut inputs: Query<(Ref<ObserverListFilterInput>, &mut EditableText)>,
) {
    for (marker, mut input) in &mut inputs {
        if !(filter.is_changed() || marker.is_added()) || input.value() == filter.query {
            continue;
        }
        if filter.query.is_empty() {
            input.clear();
        } else {
            input.queue_edit(TextEdit::SelectAll);
            input.queue_edit(TextEdit::Insert(filter.query.as_str().into()));
        }
    }
}

fn sync_engine_toggle(
    filter: Res<ObserverListFilter>,
    toggles: Query<(Entity, Ref<ObserverListEngineToggle>, Has<Checked>)>,
    mut commands: Commands,
) {
    for (toggle, marker, checked) in &toggles {
        if !(filter.is_changed() || marker.is_added()) || checked == filter.hide_engine {
            continue;
        }
        if filter.hide_engine {
            commands.entity(toggle).insert(Checked);
        } else {
            commands.entity(toggle).remove::<Checked>();
        }
    }
}

fn show_selection_in_observer_list(
    selection: Res<InspectorSelection>,
    mut lists: Query<(Entity, &mut SelectedTreeItem), With<InspectorObserverList>>,
    rows: Query<(Entity, &InspectorObserverRow)>,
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
                    shown.observer == selection.entity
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

/// An observer that passed the origin filter and the `watches:` tokens.
struct Candidate<'w> {
    entity: Entity,
    observer: &'w Observer,
    key: ObserverSortKey,
}

/// The observers a refresh lists, read lazily: whose each observer is comes from the cheap
/// [`ObserverReader::origin`], and full records are only built for the rows shown, or for every
/// candidate when the query has text to match.
struct ObserverPlan<'a, 'w> {
    reader: &'a ObserverReader<'w>,
    pattern: FuzzyPattern,
    candidates: Vec<Candidate<'w>>,
    base: ObserverListCounts,
    records: HashMap<Entity, ObserverRecord>,
}

impl<'a, 'w> ObserverPlan<'a, 'w> {
    fn new(
        reader: &'a ObserverReader<'w>,
        filter: &ObserverListFilter,
        observers: impl Iterator<Item = (Entity, &'w Observer)>,
    ) -> Self {
        let query = ObserverQuery::parse(&filter.query);
        let hide_engine = filter.hide_engine && query.watches.is_empty();
        let mut base = ObserverListCounts::default();
        let mut candidates = Vec::new();
        for (entity, observer) in observers {
            match reader.origin(entity, observer) {
                ObserverOrigin::Inspector => {
                    base.inspector += 1;
                    continue;
                }
                ObserverOrigin::Engine if hide_engine => {
                    base.engine += 1;
                    continue;
                }
                _ => {}
            }
            if !query.keeps(reader.world(), observer) {
                base.filtered += 1;
                continue;
            }
            candidates.push(Candidate {
                entity,
                observer,
                key: ObserverSortKey::new(reader, entity, observer),
            });
        }
        candidates.sort_by(|a, b| a.key.cmp(&b.key));
        Self {
            reader,
            pattern: FuzzyPattern::new(&query.text),
            candidates,
            base,
            records: HashMap::default(),
        }
    }

    /// The rows of a list showing at most `max_rows`, and its counts.
    fn rows(&mut self, max_rows: usize) -> (Vec<RowContent>, ObserverListCounts) {
        let mut counts = self.base;
        let mut rows = Vec::new();
        for index in 0..self.candidates.len() {
            if self.pattern.is_empty() && rows.len() == max_rows {
                counts.more = self.candidates.len() - index;
                break;
            }
            let candidate = &self.candidates[index];
            let reader = self.reader;
            let record = self
                .records
                .entry(candidate.entity)
                .or_insert_with(|| reader.record(candidate.entity, candidate.observer));
            let Some(row) = row_content(record, &self.pattern) else {
                counts.filtered += 1;
                continue;
            };
            if rows.len() == max_rows {
                counts.more += 1;
            } else {
                rows.push(row);
            }
        }
        counts.listed = rows.len();
        (rows, counts)
    }
}

/// What the row of `record` shows, or `None` when it does not match `pattern`.
///
/// The pattern is matched against the system name, the summary and the listed target labels.
fn row_content(record: &ObserverRecord, pattern: &FuzzyPattern) -> Option<RowContent> {
    let summary = record.summary();
    let mut haystack = format!("{} {summary}", record.system);
    for target in record.targets.listed() {
        haystack.push(' ');
        haystack.push_str(&target.label);
    }
    let matched = pattern.match_str(&haystack)?;
    let system_len = record.system.chars().count();
    let summary_start = system_len + 1;
    let summary_end = summary_start + summary.chars().count();
    Some(RowContent {
        observer: record.entity,
        system: InspectorRowLabel {
            text: record.system.clone(),
            matched: matched
                .indices
                .iter()
                .copied()
                .filter(|index| *index < system_len)
                .collect(),
        },
        detail: InspectorRowLabel {
            text: summary,
            matched: matched
                .indices
                .iter()
                .filter(|index| (summary_start..summary_end).contains(*index))
                .map(|index| index - summary_start)
                .collect(),
        },
        tooltip: record.description_lines(),
        targets: record
            .targets
            .listed()
            .iter()
            .map(|target| (target.entity, target.label.clone()))
            .collect(),
        more: record.targets.unlisted(),
    })
}

/// Adds, removes and rewrites the rows of every shown observer list so that they match the
/// observers of the local world and the [`ObserverListFilter`].
///
/// A list stays empty unless [`InspectorSources`] includes [`InspectorSource::Local`], and shows
/// [`ObserverListNote`] while the inspector reads a remote world or reads no names. A pass runs
/// on the pacing of [`ObserverListSync`] or when the filter changes, and returns before
/// allocating anything otherwise. Rows are only touched when what they show changes.
pub fn sync_observer_list(
    world: &mut World,
    observers: &mut QueryState<(Entity, &Observer)>,
    lists: &mut QueryState<(Entity, &InspectorObserverList)>,
) {
    let due = ObserverListSync::tick(world);
    if !due {
        let filter = world.resource::<ObserverListFilter>();
        let stale = lists.iter(world).any(|(list, _)| {
            shown_in_world(world, list)
                && world
                    .get::<ListedObservers>(list)
                    .is_none_or(|listed| listed.filter.as_ref() != Some(filter))
        });
        if !stale {
            return;
        }
    }
    let shown: Vec<(Entity, usize)> = lists
        .iter(world)
        .filter(|(list, _)| shown_in_world(world, *list))
        .map(|(list, settings)| (list, settings.max_rows))
        .collect();
    if shown.is_empty() {
        return;
    }

    let filter = world.resource::<ObserverListFilter>().clone();
    let names = world
        .get_resource::<ObserverNames>()
        .map_or(DebugName::ENABLED, |names| names.0);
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
    let note = match (remote, names) {
        (true, true) => Some(LOCAL_ONLY_NOTE.to_string()),
        (true, false) => Some(format!("{LOCAL_ONLY_NOTE}\n{NAMES_NOTE}")),
        (false, true) => None,
        (false, false) => Some(NAMES_NOTE.to_string()),
    };

    let plans: Vec<(Entity, Vec<RowContent>, ObserverListCounts, usize)> = {
        let world: &World = world;
        let reader = ObserverReader::new(world).with_names(names);
        let mut plan = ObserverPlan::new(&reader, &filter, observers.iter(world).filter(|_| local));
        shown
            .iter()
            .map(|(list, max_rows)| {
                let (rows, counts) = plan.rows(*max_rows);
                (*list, rows, counts, plan.records.len())
            })
            .collect()
    };

    for (list, planned, counts, records_built) in plans {
        let mut listed = world
            .entity_mut(list)
            .take::<ListedObservers>()
            .unwrap_or_default();
        listed.refreshes += 1;
        listed.records_built = records_built;
        listed.filter = Some(filter.clone());
        if listed.note != note || listed.refreshes == 1 {
            show_note(world, list, note.as_deref(), names);
            listed.note = note.clone();
        }
        show_counts(world, list, counts);
        if listed.rows != planned {
            write_rows(world, list, &listed.rows, &planned);
            listed.rows = planned;
        }
        world.entity_mut(list).insert((listed, counts));
    }
}

fn write_rows(world: &mut World, list: Entity, previous: &[RowContent], planned: &[RowContent]) {
    let rows = rows_container(world, list);
    let previous: HashMap<Entity, &RowContent> =
        previous.iter().map(|row| (row.observer, row)).collect();
    let shown: HashMap<Entity, usize> = planned
        .iter()
        .enumerate()
        .map(|(position, row)| (row.observer, position))
        .collect();
    let existing: HashMap<Entity, Entity> = world
        .get::<Children>(rows)
        .map(|children| {
            children
                .iter()
                .copied()
                .filter_map(|row| Some((world.get::<InspectorObserverRow>(row)?.observer, row)))
                .collect()
        })
        .unwrap_or_default();

    for (observer, row) in &existing {
        if !shown.contains_key(observer)
            && let Ok(row) = world.get_entity_mut(*row)
        {
            row.despawn();
        }
    }

    for content in planned {
        let (row, old) = match existing.get(&content.observer) {
            Some(row) => (*row, previous.get(&content.observer).copied()),
            None => match world.spawn_scene(observer_row()) {
                Ok(mut row) => {
                    row.insert((
                        InspectorObserverRow {
                            observer: content.observer,
                        },
                        ChildOf(rows),
                    ));
                    (row.id(), None)
                }
                Err(error) => {
                    warn!("failed to spawn an inspector observer row: {error}");
                    continue;
                }
            },
        };
        if old == Some(content) {
            continue;
        }
        if let Some(label) = row_label_entity(world, row)
            && old.is_none_or(|old| old.system != content.system)
        {
            write_label(world, label, content.system.clone());
        }
        if let Some(detail) = detail_label(world, row)
            && old.is_none_or(|old| old.detail != content.detail)
        {
            write_label(world, detail, content.detail.clone());
        }
        let Some(header) = row_header(world, row) else {
            continue;
        };
        if old.is_none_or(|old| old.tooltip != content.tooltip) {
            let lines = content.tooltip.clone();
            let text: Vec<String> = lines
                .iter()
                .map(|(label, value)| format!("{label}: {value}"))
                .collect();
            world.entity_mut(header).insert((
                Tooltip::new(text.join("\n"))
                    .with_side(PopoverSide::Right)
                    .with_show_on_focus(false),
                FeathersTooltipContent::new(move || {
                    lines
                        .iter()
                        .map(|(label, value)| tooltip_line(label, value.clone()))
                        .collect::<Vec<_>>()
                }),
            ));
        }
        if old.is_none_or(|old| old.targets != content.targets || old.more != content.more) {
            world.entity_mut(header).insert(ObserverRowMenu {
                observer: content.observer,
                targets: content.targets.clone(),
                more: content.more,
            });
        }
    }

    let positions: HashMap<Entity, usize> = world
        .get::<Children>(rows)
        .map(|children| {
            children
                .iter()
                .copied()
                .filter_map(|row| {
                    let observer = world.get::<InspectorObserverRow>(row)?.observer;
                    Some((row, *shown.get(&observer)?))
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

fn show_counts(world: &mut World, list: Entity, counts: ObserverListCounts) {
    if world.get::<ObserverListCounts>(list) == Some(&counts) {
        return;
    }
    let Some(caption) = sibling_with::<ObserverListCount>(world, list) else {
        return;
    };
    let text = counts.to_string();
    if let Some(mut label) = world.get_mut::<Text>(caption)
        && label.0 != text
    {
        label.0 = text;
    }
    if let Some(mut tooltip) = world.get_mut::<Tooltip>(caption) {
        tooltip.text = counts.hidden_detail();
    }
}

fn show_note(world: &mut World, list: Entity, text: Option<&str>, names: bool) {
    if let Some(toggle) = sibling_with::<ObserverListEngineToggle>(world, list)
        && let Some(mut node) = world.get_mut::<Node>(toggle)
    {
        let display = if names { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
    let Some(note) = sibling_with::<ObserverListNote>(world, list) else {
        return;
    };
    let display = if text.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    if let Some(mut node) = world.get_mut::<Node>(note)
        && node.display != display
    {
        node.display = display;
    }
    if let Some(text) = text
        && let Some(mut caption) = world.get_mut::<Text>(note)
        && caption.0 != text
    {
        caption.0 = text.to_string();
    }
}

/// The descendant with `C` of the list's parent, the panel body.
fn sibling_with<C: Component>(world: &World, list: Entity) -> Option<Entity> {
    let body = world.get::<ChildOf>(list)?.parent();
    let mut stack: Vec<Entity> = alloc::vec![body];
    while let Some(entity) = stack.pop() {
        if entity == list {
            continue;
        }
        if world.get::<C>(entity).is_some() {
            return Some(entity);
        }
        stack.extend(world.get::<Children>(entity).into_iter().flatten());
    }
    None
}

fn row_header(world: &World, row: Entity) -> Option<Entity> {
    world
        .get::<Children>(row)?
        .iter()
        .copied()
        .find(|child| world.get::<FeathersTreeItemHeader>(*child).is_some())
}

fn detail_label(world: &World, row: Entity) -> Option<Entity> {
    let header = row_header(world, row)?;
    world
        .get::<Children>(header)?
        .iter()
        .copied()
        .find(|child| world.get::<ObserverRowDetail>(*child).is_some())
}

/// A line of a row's tooltip, which wraps anywhere since paths have no spaces.
fn tooltip_line(label: &'static str, value: String) -> impl Scene {
    let text = format!("{label}: {value}");
    bsn! {
        Text(text)
        ThemedText
        TextLayout {
            linebreak: LineBreak::WordOrCharacter,
        }
    }
}

fn observer_row() -> impl Scene {
    bsn! {
        @FeathersTreeItem {
            @label: bsn_list! {
                @row_label(String::new())
                ThemeTextColor(tokens::LISTROW_TEXT)
                Node {
                    min_width: px(0),
                    flex_shrink: 1.0,
                }
                TextLayout {
                    linebreak: LineBreak::NoWrap,
                }
                --
                ObserverRowDetail
                @row_label(String::new())
                ThemeTextColor(tokens::LISTROW_TEXT_DISABLED)
                Node {
                    min_width: px(0),
                    flex_basis: px(0),
                    flex_grow: 1.0,
                    margin: UiRect::left(px(4)),
                }
                TextLayout {
                    linebreak: LineBreak::NoWrap,
                }
            },
        }
    }
}

/// The entries of [`OBSERVER_CONTEXT`] for an observer watching `targets`: an entry for
/// [`SelectObserverTarget`] without a `target` argument becomes a submenu of [`SelectEntity`]
/// entries, one per target, when there are several.
fn observer_menu_entries(
    entries: &[OperationMenuEntry],
    targets: &[(Entity, String)],
    more: usize,
) -> Vec<OperationMenuEntry> {
    entries
        .iter()
        .map(|entry| match entry {
            OperationMenuEntry::Operation { id, args, label }
                if id == SelectObserverTarget::ID
                    && args.get("target").is_none()
                    && targets.len() + more > 1 =>
            {
                let listed = targets.iter().map(|(target, name)| {
                    OperationMenuEntry::operation::<SelectEntity>()
                        .with_args(OperationArgs::new().with("entity", *target))
                        .with_label(format!("{name} ({target})"))
                });
                let rest = (more > 0).then(|| {
                    OperationMenuEntry::operation::<SelectObserverTarget>()
                        .with_label(format!("and {more} more"))
                });
                OperationMenuEntry::submenu(
                    label.clone().unwrap_or(SelectObserverTarget::LABEL.into()),
                    listed.chain(rest),
                )
            }
            OperationMenuEntry::Submenu { title, entries } => OperationMenuEntry::submenu(
                title.clone(),
                observer_menu_entries(entries, targets, more),
            ),
            other => other.clone(),
        })
        .collect()
}

fn open_observer_row_menu(
    request: On<ContextMenuRequest>,
    headers: Query<&ObserverRowMenu>,
    menus: Res<OperationContextMenus>,
    operations: Res<Operations>,
    mut commands: Commands,
) {
    let Ok(menu) = headers.get(request.entity) else {
        return;
    };
    let entries = observer_menu_entries(menus.entries(OBSERVER_CONTEXT), &menu.targets, menu.more);
    let target = OperationArgs::new().with("entity", menu.observer);
    let items = operation_menu_items(&entries, &operations, &target);
    if items.is_empty() {
        return;
    }
    commands.trigger(ShowOperationContextMenu {
        request: request.event().clone(),
        items,
    });
}

const NO_ENTITY: &str = "No entity given";
const ENTITY_GONE: &str = "The entity no longer exists";

const ENTITY_PARAM: OperationParam = OperationParam::new(
    "entity",
    OperationValueKind::Entity,
    "An entity of the world the inspector runs in",
)
.required();

/// Opens the observer list filtered to the observers watching the entity of the `entity`
/// argument, with the query [`ObserverQuery::watching`]. Unavailable when no observer other than
/// the inspector's own watches it.
pub struct ShowObservers;

impl ShowObservers {
    /// The arguments that show the observers of `entity`.
    pub fn args(entity: Entity) -> OperationArgs {
        OperationArgs::new().with("entity", entity)
    }
}

impl Operation for ShowObservers {
    const ID: &'static str = "inspector.observers.show";
    const LABEL: &'static str = "Show Observers";
    const DESCRIPTION: &'static str = "Lists the observers watching an entity";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY_PARAM];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(show_observers)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<OperationArgs>, world: &World| {
            show_observers_blocker(world, &args).is_none()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<OperationArgs>, world: &World| {
            show_observers_blocker(world, &args).map(Into::into)
        })
    }
}

fn show_observers_blocker(world: &World, args: &OperationArgs) -> Option<&'static str> {
    let Some(entity) = args.get_entity("entity") else {
        return Some(NO_ENTITY);
    };
    let Ok(entity) = world.get_entity(entity) else {
        return Some(ENTITY_GONE);
    };
    let watched = entity.get::<ObservedBy>().is_some_and(|observed| {
        observed.get().iter().any(|observer| {
            world.get::<Observer>(*observer).is_some_and(|component| {
                observer_origin(world, *observer, component) != ObserverOrigin::Inspector
            })
        })
    });
    (!watched).then_some("No observer watches this entity")
}

fn show_observers(In(args): In<OperationArgs>, world: &mut World) -> OperationResult {
    if show_observers_blocker(world, &args).is_some() {
        return OperationResult::Canceled;
    }
    let Some(entity) = args.get_entity("entity") else {
        return OperationResult::Canceled;
    };
    world.resource_mut::<ObserverListFilter>().query = ObserverQuery::watching(entity);
    world.resource_mut::<ObserverListSync>().set_dirty();
    world.trigger(OpenInspectorPanel::new(InspectorPanels::OBSERVERS));
    OperationResult::Finished
}

/// Selects an entity the observer of the `entity` argument watches: the one of the `target`
/// argument, or else the only live one. Unavailable for a global observer, when the target no
/// longer exists, and when the observer watches several live entities and no `target` is given.
pub struct SelectObserverTarget;

impl SelectObserverTarget {
    /// The arguments that select `target`, watched by `observer`.
    pub fn args(observer: Entity, target: Entity) -> OperationArgs {
        OperationArgs::new()
            .with("entity", observer)
            .with("target", target)
    }
}

impl Operation for SelectObserverTarget {
    const ID: &'static str = "inspector.observer.select_target";
    const LABEL: &'static str = "Select Target";
    const DESCRIPTION: &'static str = "Selects an entity an observer watches";
    const PARAMETERS: &'static [OperationParam] = &[
        OperationParam::new("entity", OperationValueKind::Entity, "An observer entity").required(),
        OperationParam::new(
            "target",
            OperationValueKind::Entity,
            "One of the entities the observer watches",
        ),
    ];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(select_observer_target)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<OperationArgs>, world: &World| {
            observer_target(world, &args).is_ok()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<OperationArgs>, world: &World| {
            observer_target(world, &args).err().map(Into::into)
        })
    }
}

/// The reason given by [`SelectObserverTarget`] for a global observer.
pub const GLOBAL_OBSERVER_REASON: &str = "A global observer watches no entity";

fn observer_target(world: &World, args: &OperationArgs) -> Result<Entity, &'static str> {
    let observer = args.get_entity("entity").ok_or(NO_ENTITY)?;
    let observer = world
        .get::<Observer>(observer)
        .ok_or("The observer no longer exists")?;
    let watched = observer.descriptor().entities();
    if watched.is_empty() {
        return Err(GLOBAL_OBSERVER_REASON);
    }
    let target = match args.get_entity("target") {
        Some(target) if !watched.contains(&target) => {
            return Err("The observer does not watch this entity");
        }
        Some(target) if world.get_entity(target).is_err() => return Err(ENTITY_GONE),
        Some(target) => target,
        None => {
            let mut live = live_targets(world, observer);
            match (live.next(), live.next()) {
                (None, _) => return Err("The observer watches no live entity"),
                (Some(target), None) => target,
                (Some(_), Some(_)) => return Err("Choose one of the entities it watches"),
            }
        }
    };
    let selected = Some(InspectableEntity::new(target, InspectorSource::Local));
    if world.resource::<InspectorSelection>().0 == selected {
        return Err("Already selected");
    }
    Ok(target)
}

fn select_observer_target(In(args): In<OperationArgs>, world: &mut World) -> OperationResult {
    let Ok(target) = observer_target(world, &args) else {
        return OperationResult::Canceled;
    };
    world.resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(target, InspectorSource::Local));
    world.resource_mut::<TreeReveal>().0 = Some(target);
    OperationResult::Finished
}

#[cfg(test)]
pub(crate) mod tests;
