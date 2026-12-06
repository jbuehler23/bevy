//! A panel listing the diagnostics of the local world, and the plugin that adds it.
//!
//! [`InspectorDiagnosticsPlugin`] registers [`InspectorPanel::diagnostics`] under
//! [`InspectorPanels::DIAGNOSTICS`]. It is part of `DefaultPlugins` with the `inspector` cargo
//! feature, after the [`InspectorSchedulesPlugin`](crate::InspectorSchedulesPlugin), so the panel
//! joins the bottom group after the schedule list. An app that does not want it disables the
//! plugin.
//!
//! The panel lists the diagnostics of the
//! [`DiagnosticsStore`](bevy_diagnostic::DiagnosticsStore) sorted by path, one row each, as read
//! by [`diagnostic_records`]. A row shows the path, then the latest value with the diagnostic's
//! suffix, the smoothed value, the lowest and highest values the diagnostic keeps in its history,
//! and a graph of its last [`GRAPH_SAMPLES`] values scaled to that lowest and highest value. A
//! disabled diagnostic, or one with no measurement yet, reads dim with dashes and draws no graph.
//! The filter box matches paths fuzzily. Rows are not grouped by the first segment of their path:
//! most diagnostics have a single segment, and sorting by path keeps the others together.
//!
//! The panel only reads. It adds no diagnostics plugin, and a diagnostic is only enabled or
//! disabled by [`ToggleDiagnostic`](operations::ToggleDiagnostic), as from a row's context menu. An
//! app without the frame time diagnostic, including one
//! with no diagnostics at all, shows [`NO_FRAME_TIME_NOTE`].
//!
//! The list is refreshed only while it is shown, on the pacing of [`DiagnosticListSync`]. A
//! refresh costs as much as the diagnostics keep measurements. A row gets its [`GRAPH_SAMPLES`]
//! bar nodes when it first has a value to draw and loses them when it reads dim, and a refresh
//! only rewrites the texts that changed and sets the heights of the bars that changed. A row
//! that the filter leaves out is despawned, and spawned again when it matches again.
//!
//! The list is read from the local world only. While the inspector reads a remote app, it shows
//! [`LOCAL_ONLY_NOTE`].

use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use core::fmt;

use bevy_app::{App, Plugin, PostUpdate, Propagate, PropagateOver};
use bevy_camera::visibility::VisibilitySystems;
use bevy_diagnostic::{DiagnosticPath, FrameTimeDiagnosticsPlugin};
use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    entity::Entity,
    event::EntityEvent,
    hierarchy::{ChildOf, Children},
    observer::On,
    query::{QueryState, With},
    reflect::ReflectComponent,
    schedule::IntoScheduleConfigs,
    system::{IntoSystem, Query},
    template::template,
    world::World,
};
use bevy_feathers::{
    constants::size,
    containers::subpane_body,
    controls::{FeathersTextInput, FeathersTextInputContainer, FeathersTreeItem, FeathersTreeView},
    display::{caption, icon},
    theme::{SurfaceLevel, ThemeBackgroundColor, ThemeContext, ThemeTextColor, ThemedText},
    tokens,
};
use bevy_fuzzy::FuzzyPattern;
use bevy_log::warn;
use bevy_platform::collections::HashMap;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, bsn_list, on, Scene, WorldSceneExt};
use bevy_text::{
    EditableText, EditableTextSystems, LineBreak, Placeholder, TextEdit, TextEditChange, TextFont,
    TextLayout,
};
use bevy_ui::{
    percent, px, widget::Text, AlignItems, Display, FlexDirection, JustifyContent, Node, Overflow,
    UiRect, UiSystems,
};
use bevy_ui_widgets::{tree_view_self_update, DockSystems, SelectedTreeItem};

use crate::{
    diagnostics::{diagnostic_records, format_measurement, DiagnosticRecord},
    entity_tree::{row_label, rows_container, write_label, InspectorRowLabel, FILTER_ICON},
    observer_list::status_text,
    panel_visible,
    resource_list::sync_resource_filter_input,
    shown_in_world, sync_when_shown, InspectorPanel, InspectorPanelAppExt, InspectorPanels,
    InspectorPlugin, InspectorSelection, InspectorSource, InspectorSources, PanelSync,
};

pub mod operations;

/// The default number of rows a diagnostic list shows. The count line says how many more match.
pub const MAX_DIAGNOSTIC_ROWS: usize = 100;

/// The number of latest values the graph of a row draws, one bar node each.
pub const GRAPH_SAMPLES: usize = 40;

/// The line shown while the inspector reads a remote world.
pub const LOCAL_ONLY_NOTE: &str = "Diagnostics are listed for the local world only";

/// The line shown when the app has no frame time diagnostic, as without
/// [`FrameTimeDiagnosticsPlugin`].
pub const NO_FRAME_TIME_NOTE: &str =
    "Frame time, FPS and frame count need FrameTimeDiagnosticsPlugin";

const NUMBER_WIDTH: f32 = 84.0;
const BAR_PITCH: f32 = 3.0;
const GRAPH_HEIGHT: f32 = 14.0;
const GRAPH_GAP: f32 = 8.0;
const ROW_INSET: f32 = 22.0;
const ROW_END: f32 = 4.0;

/// The tree view that holds the diagnostic rows.
#[derive(Component, Debug, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
#[require(DiagnosticListFilter)]
pub struct InspectorDiagnosticList {
    /// The number of diagnostic rows shown.
    pub max_rows: usize,
}

impl Default for InspectorDiagnosticList {
    fn default() -> Self {
        Self {
            max_rows: MAX_DIAGNOSTIC_ROWS,
        }
    }
}

/// A row of the diagnostic list, and the diagnostic it displays.
#[derive(Component, Debug, Clone)]
pub struct InspectorDiagnosticRow {
    /// The path of the diagnostic.
    pub path: DiagnosticPath,
}

/// Pacing of the diagnostic list synchronization pass.
pub type DiagnosticListSync = PanelSync<InspectorDiagnosticList>;

#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
struct DiagnosticListFilter {
    query: String,
}

#[derive(Component, Default, Clone)]
struct DiagnosticListFilterInput;

#[derive(Component, Default, Clone)]
struct DiagnosticListCount;

#[derive(Component, Default, Clone)]
struct DiagnosticListNote;

#[derive(Component, Default, Clone)]
struct DiagnosticListHeader;

#[derive(Component, Default, Clone)]
struct DiagnosticRowName;

#[derive(Component, Default, Clone)]
struct DiagnosticRowValue;

#[derive(Component, Default, Clone)]
struct DiagnosticRowSmoothed;

#[derive(Component, Default, Clone)]
struct DiagnosticRowMin;

#[derive(Component, Default, Clone)]
struct DiagnosticRowMax;

#[derive(Component, Default, Clone)]
struct DiagnosticRowGraph;

#[derive(Component, Default, Clone)]
struct DiagnosticBar;

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DiagnosticListCounts {
    listed: usize,
    more: usize,
    filtered: usize,
    disabled: usize,
}

impl fmt::Display for DiagnosticListCounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.listed {
            1 => write!(f, "1 diagnostic")?,
            listed => write!(f, "{listed} diagnostics")?,
        }
        if self.more > 0 {
            write!(f, ", {} more", self.more)?;
        }
        if self.filtered > 0 {
            write!(f, ", {} filtered", self.filtered)?;
        }
        if self.disabled > 0 {
            write!(f, ", {} disabled", self.disabled)?;
        }
        Ok(())
    }
}

/// What a diagnostic row shows, kept on the row to tell which parts a refresh changes.
#[derive(Component, Clone, Debug, PartialEq)]
pub(crate) struct DiagnosticRowShown {
    path: DiagnosticPath,
    matched: Vec<usize>,
    enabled: bool,
    measured: bool,
    value: String,
    smoothed: String,
    min: String,
    max: String,
    bars: Vec<u8>,
}

impl DiagnosticRowShown {
    fn new(record: &DiagnosticRecord, matched: Vec<usize>) -> Self {
        let measured = record.measured();
        let text = |value: Option<f64>| match measured {
            true => format_measurement(value, &record.suffix),
            false => format_measurement(None, ""),
        };
        Self {
            path: record.path.clone(),
            matched,
            enabled: record.enabled,
            measured,
            value: text(record.value),
            smoothed: text(record.smoothed),
            min: text(record.min),
            max: text(record.max),
            bars: match measured {
                true => record.graph_heights(GRAPH_SAMPLES),
                false => Vec::new(),
            },
        }
    }

    fn numbers(&self) -> [&str; 4] {
        [&self.value, &self.smoothed, &self.min, &self.max]
    }
}

#[derive(Component, Default)]
struct ListedDiagnostics {
    applied: Option<DiagnosticListFilter>,
    note: Option<Option<String>>,
}

/// Registers the diagnostic list panel, its synchronization systems, the row context menu and its
/// operations. It adds [`InspectorPlugin`] if needed, and no diagnostics plugin.
#[derive(Default)]
pub struct InspectorDiagnosticsPlugin;

impl Plugin for InspectorDiagnosticsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InspectorPlugin)
            .register_inspector_panel(InspectorPanels::DIAGNOSTICS, InspectorPanel::diagnostics())
            .init_resource::<DiagnosticListSync>()
            .add_systems(
                PostUpdate,
                (
                    diagnostic_list_visible.pipe(sync_when_shown::<InspectorDiagnosticList>),
                    sync_diagnostic_list.run_if(diagnostic_list_visible),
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
                sync_diagnostic_filter_controls
                    .ambiguous_with_all()
                    .after(sync_resource_filter_input)
                    .before(EditableTextSystems)
                    .before(UiSystems::Prepare),
            );
        operations::build(app);
    }
}

/// Returns `true` if a diagnostic list is showing.
pub fn diagnostic_list_visible(
    panels: Query<Entity, With<InspectorDiagnosticList>>,
    visibilities: Query<&bevy_camera::visibility::Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    panel_visible(panels, visibilities, nodes, parents)
}

/// The filter box, the count line, the column titles, and the scrolling list of the local
/// world's diagnostics, one row per diagnostic.
pub fn diagnostic_list_body() -> impl Scene {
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
                DiagnosticListFilterInput
                @FeathersTextInput
                TextFont {
                    font_size: size::SMALL_FONT,
                }
                template(|_| Ok(Placeholder::new("Filter...")))
                on(diagnostic_filter_changed)
            ]
            --
            DiagnosticListCount
            @status_text()
            Node {
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            DiagnosticListNote
            @status_text()
            Node {
                display: Display::None,
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            DiagnosticListHeader
            Node {
                display: Display::None,
                flex_shrink: 0.0,
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(4),
                padding: UiRect {
                    left: px(ROW_INSET),
                    right: px(ROW_END),
                    top: px(2),
                },
            }
            Children [
                @column_title("Diagnostic")
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    min_width: px(0),
                }
                --
                @number_title("Value")
                --
                @number_title("Smoothed")
                --
                @number_title("Min")
                --
                @number_title("Max")
                --
                @column_title("History")
                Node {
                    width: px(GRAPH_SAMPLES as f32 * BAR_PITCH),
                    flex_shrink: 0.0,
                    margin: UiRect::left(px(GRAPH_GAP)),
                }
            ]
            --
            InspectorDiagnosticList
            @FeathersTreeView
            Node {
                flex_grow: 1.0,
                min_height: px(0),
            }
            on(tree_view_self_update)
        ]
    }
}

fn column_title(text: &'static str) -> impl Scene {
    bsn! {
        @status_text()
        Text(text)
        Node {
            overflow: Overflow::clip(),
        }
        TextLayout {
            linebreak: LineBreak::NoWrap,
        }
    }
}

fn number_title(text: &'static str) -> impl Scene {
    bsn! {
        Node {
            width: px(NUMBER_WIDTH),
            flex_shrink: 0.0,
            justify_content: JustifyContent::FlexEnd,
        }
        Children [
            @column_title(text)
        ]
    }
}

fn list_beside(
    control: Entity,
    parents: &Query<&ChildOf>,
    children: &Query<&Children>,
    lists: &Query<&mut DiagnosticListFilter, With<InspectorDiagnosticList>>,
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

fn diagnostic_filter_changed(
    change: On<TextEditChange>,
    inputs: Query<&EditableText, With<DiagnosticListFilterInput>>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut lists: Query<&mut DiagnosticListFilter, With<InspectorDiagnosticList>>,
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

fn sync_diagnostic_filter_controls(
    lists: Query<(Entity, Ref<DiagnosticListFilter>)>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut inputs: Query<&mut EditableText, With<DiagnosticListFilterInput>>,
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
        }
    }
}

fn plan_rows(
    records: &[DiagnosticRecord],
    filter: &DiagnosticListFilter,
    max_rows: usize,
) -> (Vec<DiagnosticRowShown>, DiagnosticListCounts) {
    let pattern = FuzzyPattern::new(filter.query.trim());
    let mut counts = DiagnosticListCounts::default();
    let mut rows = Vec::new();
    for record in records {
        let matched = match pattern.is_empty() {
            true => Vec::new(),
            false => match pattern.match_str(record.path.as_str()) {
                Some(found) => found.indices,
                None => {
                    counts.filtered += 1;
                    continue;
                }
            },
        };
        if rows.len() == max_rows {
            counts.more += 1;
            continue;
        }
        if !record.enabled {
            counts.disabled += 1;
        }
        rows.push(DiagnosticRowShown::new(record, matched));
    }
    counts.listed = rows.len();
    (rows, counts)
}

fn sync_diagnostic_list(
    world: &mut World,
    lists: &mut QueryState<(Entity, &InspectorDiagnosticList, &DiagnosticListFilter)>,
) {
    let due = DiagnosticListSync::tick(world);
    let shown: Vec<(Entity, usize, DiagnosticListFilter)> = lists
        .iter(world)
        .filter(|(list, _, filter)| {
            shown_in_world(world, *list)
                && (due
                    || world
                        .get::<ListedDiagnostics>(*list)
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
    let records = match local {
        true => diagnostic_records(world, GRAPH_SAMPLES),
        false => Vec::new(),
    };
    let frame_time = records
        .iter()
        .any(|record| record.path == FrameTimeDiagnosticsPlugin::FRAME_TIME);
    let note = note_text(remote, local && !frame_time);

    for (list, max_rows, filter) in shown {
        let mut listed = world
            .entity_mut(list)
            .take::<ListedDiagnostics>()
            .unwrap_or_default();
        let (rows, counts) = plan_rows(&records, &filter, max_rows);
        if listed.note.as_ref() != Some(&note) {
            show_note(world, list, note.as_deref());
            listed.note = Some(note.clone());
        }
        show_counts(world, list, counts);
        show_header(world, list, !rows.is_empty());
        write_rows(world, list, rows);
        listed.applied = Some(filter);
        world.entity_mut(list).insert((listed, counts));
    }
}

fn note_text(remote: bool, no_frame_time: bool) -> Option<String> {
    let lines: Vec<&str> = [
        (remote, LOCAL_ONLY_NOTE),
        (no_frame_time, NO_FRAME_TIME_NOTE),
    ]
    .into_iter()
    .filter_map(|(shown, line)| shown.then_some(line))
    .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn write_rows(world: &mut World, list: Entity, planned: Vec<DiagnosticRowShown>) {
    let container = rows_container(world, list);
    let positions: HashMap<DiagnosticPath, usize> = planned
        .iter()
        .enumerate()
        .map(|(position, row)| (row.path.clone(), position))
        .collect();
    let children: Vec<Entity> = world
        .get::<Children>(container)
        .map(|children| children.to_vec())
        .unwrap_or_default();
    let mut existing: HashMap<DiagnosticPath, Entity> = HashMap::default();
    for row in children {
        let Some(path) = world
            .get::<InspectorDiagnosticRow>(row)
            .map(|row| row.path.clone())
        else {
            continue;
        };
        if positions.contains_key(&path) && !existing.contains_key(&path) {
            existing.insert(path, row);
        } else if let Ok(row) = world.get_entity_mut(row) {
            row.despawn();
        }
    }

    let mut order: HashMap<Entity, usize> = HashMap::default();
    for (position, content) in planned.into_iter().enumerate() {
        let row = match existing.get(&content.path) {
            Some(row) => *row,
            None => {
                let Some(row) = spawn_row(world, container, content.path.clone()) else {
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

fn spawn_row(world: &mut World, container: Entity, path: DiagnosticPath) -> Option<Entity> {
    let row = match world.spawn_scene(diagnostic_row()) {
        Ok(mut row) => {
            row.insert((InspectorDiagnosticRow { path }, ChildOf(container)));
            row.id()
        }
        Err(error) => {
            warn!("failed to spawn an inspector diagnostic row: {error}");
            return None;
        }
    };
    Some(row)
}

fn write_row(world: &mut World, row: Entity, content: DiagnosticRowShown) {
    let old = world.get::<DiagnosticRowShown>(row).cloned();
    if old.as_ref() == Some(&content) {
        return;
    }
    let restyle = old
        .as_ref()
        .is_none_or(|old| old.measured != content.measured);
    let color = match content.measured {
        true => tokens::LISTROW_TEXT,
        false => tokens::LISTROW_TEXT_DISABLED,
    };
    if let Some(name) = descendant_with::<DiagnosticRowName>(world, row)
        && (restyle
            || old
                .as_ref()
                .is_some_and(|old| old.matched != content.matched))
    {
        world.entity_mut(name).insert(ThemeTextColor(color.clone()));
        write_label(
            world,
            name,
            InspectorRowLabel {
                text: content.path.as_str().to_string(),
                matched: content.matched.clone(),
            },
        );
    }
    let columns = [
        descendant_with::<DiagnosticRowValue>(world, row),
        descendant_with::<DiagnosticRowSmoothed>(world, row),
        descendant_with::<DiagnosticRowMin>(world, row),
        descendant_with::<DiagnosticRowMax>(world, row),
    ];
    for (column, text) in columns.into_iter().zip(content.numbers()) {
        let Some(column) = column.and_then(|cell| descendant_with::<Text>(world, cell)) else {
            continue;
        };
        if restyle {
            world
                .entity_mut(column)
                .insert(ThemeTextColor(color.clone()));
        }
        if let Some(mut label) = world.get_mut::<Text>(column)
            && label.0 != text
        {
            label.0 = text.to_string();
        }
    }
    if old.as_ref().is_none_or(|old| old.bars != content.bars)
        && let Some(graph) = descendant_with::<DiagnosticRowGraph>(world, row)
    {
        set_bars(world, graph, &content.bars);
    }
    world.entity_mut(row).insert(content);
}

fn set_bars(world: &mut World, graph: Entity, heights: &[u8]) {
    let mut bars: Vec<Entity> = world
        .get::<Children>(graph)
        .map(|children| children.to_vec())
        .unwrap_or_default();
    if heights.is_empty() {
        world.entity_mut(graph).despawn_children();
        return;
    }
    if bars.is_empty() {
        bars = (0..GRAPH_SAMPLES)
            .map(|_| {
                world
                    .spawn((
                        DiagnosticBar,
                        Node {
                            width: px(BAR_PITCH - 1.0),
                            height: percent(0),
                            margin: UiRect::right(px(1)),
                            flex_shrink: 0.0,
                            ..Default::default()
                        },
                        ThemeBackgroundColor(tokens::SLIDER_BAR),
                        ChildOf(graph),
                    ))
                    .id()
            })
            .collect();
    }
    let empty = bars.len().saturating_sub(heights.len());
    for (index, bar) in bars.into_iter().enumerate() {
        let height = match index.checked_sub(empty) {
            Some(index) => percent(heights[index]),
            None => percent(0),
        };
        if world
            .get::<Node>(bar)
            .is_some_and(|node| node.height != height)
            && let Some(mut node) = world.get_mut::<Node>(bar)
        {
            node.height = height;
        }
    }
}

fn show_counts(world: &mut World, list: Entity, counts: DiagnosticListCounts) {
    if world.get::<DiagnosticListCounts>(list) == Some(&counts) {
        return;
    }
    let Some(body) = world.get::<ChildOf>(list).map(ChildOf::parent) else {
        return;
    };
    set_text::<DiagnosticListCount>(world, body, counts.to_string());
}

fn show_header(world: &mut World, list: Entity, shown: bool) {
    let display = match shown {
        true => Display::Flex,
        false => Display::None,
    };
    if let Some(header) = world
        .get::<ChildOf>(list)
        .and_then(|body| descendant_with::<DiagnosticListHeader>(world, body.parent()))
        && let Some(mut node) = world.get_mut::<Node>(header)
        && node.display != display
    {
        node.display = display;
    }
}

fn show_note(world: &mut World, list: Entity, text: Option<&str>) {
    let Some(note) = world
        .get::<ChildOf>(list)
        .and_then(|body| descendant_with::<DiagnosticListNote>(world, body.parent()))
    else {
        return;
    };
    let display = match text {
        Some(_) => Display::Flex,
        None => Display::None,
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

fn set_text<C: Component>(world: &mut World, root: Entity, text: String) {
    if let Some(entity) = descendant_with::<C>(world, root)
        && let Some(mut label) = world.get_mut::<Text>(entity)
        && label.0 != text
    {
        label.0 = text;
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

fn number_cell() -> impl Scene {
    bsn! {
        Node {
            width: px(NUMBER_WIDTH),
            flex_shrink: 0.0,
            justify_content: JustifyContent::FlexEnd,
            overflow: Overflow::clip(),
        }
        ThemedText
        PropagateOver::<TextFont>
        Children [
            @caption(String::new())
            ThemeTextColor(tokens::LISTROW_TEXT)
            Node {
                min_width: px(0),
                flex_shrink: 1.0,
                overflow: Overflow::clip(),
            }
            TextLayout {
                linebreak: LineBreak::NoWrap,
            }
        ]
    }
}

fn diagnostic_row() -> impl Scene {
    bsn! {
        @FeathersTreeItem {
            @label: bsn_list! {
                DiagnosticRowName
                @row_label(String::new())
                ThemeTextColor(tokens::LISTROW_TEXT)
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                }
                --
                DiagnosticRowValue
                @number_cell()
                --
                DiagnosticRowSmoothed
                @number_cell()
                --
                DiagnosticRowMin
                @number_cell()
                --
                DiagnosticRowMax
                @number_cell()
                --
                DiagnosticRowGraph
                Node {
                    width: px(GRAPH_SAMPLES as f32 * BAR_PITCH),
                    height: px(GRAPH_HEIGHT),
                    flex_shrink: 0.0,
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::FlexEnd,
                    overflow: Overflow::clip(),
                    margin: UiRect::left(px(GRAPH_GAP)),
                }
                ThemeBackgroundColor(tokens::SLIDER_BG)
            },
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
