//! A panel that draws how the selected entity of the local world is related to others, and the
//! plugin that adds it.
//!
//! [`InspectorRelationshipGraphPlugin`] registers [`InspectorPanel::relationships`] under
//! [`InspectorPanels::RELATIONSHIPS`]. It is part of `DefaultPlugins` with the `inspector` cargo
//! feature, after the [`InspectorQueryPlugin`](crate::InspectorQueryPlugin), so the panel joins
//! the bottom group after the query list. An app that does not want it disables the plugin.
//!
//! The panel follows [`InspectorSelection`]. It gathers the selected entity's
//! [`relationship_graph`] with the panel's [`RelationshipGraphOptions`] and draws it on a
//! [`FeathersGraphCanvas`]: one card for each entity, titled as the entity tree labels it, with
//! its entity tree icon and id, and one edge for each relationship, from the entity that holds the
//! relationship component to its target. The selected entity's card is the canvas's selected
//! node, and stays selected whatever else the canvas is clicked on. Related entities left out for
//! the graph's caps show as one smaller, dimmer "+N more" card for each entity and kind, which
//! cannot be selected. Clicking an entity's card selects that entity with [`SelectEntity`], which
//! centers the graph on it. A press that moves the pointer more than a few pixels is a drag, which
//! keeps the card where it is dropped until the graph is centered on another entity.
//!
//! The cards are placed by the canvas's layered layout from left to right, with layers counted
//! back from the targets, so a target sits to the right of the entities that point at it, and
//! everything that points at one target lines up in one column. A hierarchy reads as a tree with
//! its root at the right, along the long side of the bottom pane. An entity that also points into
//! another part of the tree can sit a column further left than its siblings. The cards and edges
//! keep the order of the gathered graph among the canvas's children, so a graph is laid out the
//! same however it was reached. A fit never zooms out so far that card text is hidden: a graph
//! too large for that shows its start, and the rest is a pan away. Each kind takes the next of the eight edge tones the first time the panel meets it, and keeps
//! it while the panel is open. The row above the canvas picks the depth and has a checkbox for
//! each kind, with a line in its tone, that shows or hides it. An edge has a label chip with its
//! kind's name only while another kind of the graph shares its tone.
//!
//! The graph is gathered on the pacing of [`RelationshipGraphSync`] while the panel is shown, and
//! at once when the selection, depth or kinds change. A refresh compares the gathered graph with
//! the drawn one and the card labels with the shown ones, and writes only what differs: cards are
//! kept by entity and edges by kind and ends. A refresh that finds nothing new writes nothing.
//!
//! The graph is read from the local world only. While the inspector reads a remote app, it says so.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, Plugin, PostUpdate, PropagateOver};
use bevy_camera::visibility::VisibilitySystems;
use bevy_dev_tools::inspection::label_resolution::LabelResolutionRegistry;
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::{Component, ComponentId},
    entity::Entity,
    hierarchy::{ChildOf, Children},
    lifecycle::{Insert, Remove},
    observer::On,
    query::{QueryState, With},
    reflect::{AppTypeRegistry, ReflectComponent},
    resource::Resource,
    schedule::IntoScheduleConfigs,
    system::{Commands, IntoSystem, Query, Res, ResMut},
    world::World,
};
use bevy_feathers::{
    constants::{fonts, size},
    containers::subpane_body,
    controls::{
        list_rows_from_strings, FeathersCheckbox, FeathersGraphCanvas, FeathersGraphNode,
        FeathersSelect, GraphEdgeTone, OptionIndex, GRAPH_OVERVIEW_ZOOM,
    },
    display::caption,
    theme::{ThemeBackgroundColor, ThemeTextColor, ThemedText},
    tokens,
};
use bevy_log::warn;
use bevy_operations::{OperationArgs, OperationsCommandsExt};
use bevy_picking::{
    events::{PointerCancel, PointerClick, PointerDrag, PointerDragEnd, PointerPress},
    pointer::PointerButton,
    Pickable,
};
use bevy_platform::collections::{HashMap, HashSet};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, bsn_list, on, Scene, WorldSceneExt};
use bevy_text::{FontSource, TextFont};
use bevy_ui::{
    px, widget::Text, AlignItems, BorderRadius, Checked, Display, FlexWrap, Node, UiRect, UiSystems,
};
use bevy_ui_widgets::{
    graph::{
        EdgeFrom, EdgeRouting, EdgeTo, GraphAutoFit, GraphCanvasLayers, GraphCanvasSystems,
        GraphEdge, GraphFlow, GraphLayering, GraphLayout, GraphLayoutPinned, GraphLayoutSpacing,
        GraphNodeUnselectable, GraphSelected, GraphZoomLimits,
    },
    DockSystems, ValueChange,
};

use crate::{
    entity_icons::EntityIcons,
    entity_tree::{entity_label, row_icon, show_row_icon, InspectorRowIcon},
    observer_list::status_text,
    operations::SelectEntity,
    panel_visible,
    query_list::{descendant_with, show_line},
    relationships::{
        relationship_graph, RelationshipGraph, RelationshipGraphOptions, RelationshipSide,
        DEFAULT_GRAPH_DEPTH,
    },
    shown_in_world, sync_when_shown, InspectableEntity, InspectorPanel, InspectorPanelAppExt,
    InspectorPanels, InspectorPlugin, InspectorSelection, InspectorSource, InspectorSources,
    PanelSync,
};

pub mod operations;

/// The deepest graph the panel's depth control offers.
pub(crate) const MAX_PANEL_DEPTH: usize = 4;

/// The line shown while the inspector reads a remote world.
pub(crate) const LOCAL_ONLY_NOTE: &str = "Relationships are read in the local world only";

/// The line shown while no entity is selected.
pub(crate) const NO_SELECTION_HINT: &str = "Select an entity to see how it is related to others";

/// The line shown while the selected entity no longer exists.
pub(crate) const GONE_NOTE: &str = "The selected entity no longer exists";

/// The line shown for a selected entity with no relationships.
pub(crate) const NO_RELATIONSHIPS_NOTE: &str = "The selected entity has no relationships";

/// The line shown for a selected entity whose relationships are all of hidden kinds.
pub(crate) const ALL_HIDDEN_NOTE: &str = "Every relationship kind of the selected entity is hidden";

/// The canvas of a relationship graph panel, and what its graph follows and keeps.
#[derive(Component, Debug, Clone, Default, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct InspectorRelationshipGraph {
    /// The options the graph is gathered with.
    #[reflect(ignore)]
    pub options: RelationshipGraphOptions,
}

/// A card of a relationship graph panel, and what it stands for.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RelationshipCard {
    /// An entity of the graph.
    Entity(Entity),
    /// The related entities of `entity` through `kind` that the graph left out.
    More {
        /// The graph's entity.
        entity: Entity,
        /// The relationship's kind.
        kind: ComponentId,
        /// The side `entity` is on.
        side: RelationshipSide,
    },
}

/// An edge of a relationship graph panel: a relationship's kind and the cards at its ends.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct RelationshipGraphEdge {
    /// The relationship's kind.
    pub(crate) kind: ComponentId,
    /// The card of the entity that holds the relationship component.
    pub(crate) from: RelationshipCard,
    /// The card of the entity the relationship component names.
    pub(crate) to: RelationshipCard,
}

/// Pacing of the relationship graph synchronization pass.
pub type RelationshipGraphSync = PanelSync<InspectorRelationshipGraph>;

#[derive(Component, Default, Clone)]
struct RelationshipDepthSelect;

#[derive(Component, Default, Clone)]
struct RelationshipKindFilters;

#[derive(Component, Default, Clone)]
struct RelationshipGraphStatus;

#[derive(Component, Default, Clone)]
struct RelationshipCardCaption;

#[derive(Component, Clone, Copy)]
struct RelationshipKindToggle(ComponentId);

/// How far, in logical pixels, a press on a card moves before it counts as a drag.
const DRAG_THRESHOLD: f32 = 4.0;

/// The card being dragged further than [`DRAG_THRESHOLD`], whose click selects nothing.
#[derive(Resource, Default)]
struct DraggedCard(Option<Entity>);

/// The card of the entity a canvas is centered on, which the canvas keeps selected.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
struct CenterCard(Entity);

/// What a card shows, kept on the card to tell whether a refresh changes it.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
struct CardShown {
    title: String,
    caption: String,
    icon: Option<String>,
}

/// What an edge shows, kept on the edge to tell whether a refresh changes it.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
struct EdgeShown {
    tone: u8,
    label: Option<String>,
}

/// What a canvas was last synchronized with.
#[derive(Clone, Debug, PartialEq)]
struct Applied {
    selection: Option<InspectableEntity>,
    options: RelationshipGraphOptions,
    local: bool,
}

/// The state of a relationship graph canvas between refreshes.
#[derive(Component, Default)]
pub(crate) struct ShownGraph {
    applied: Option<Applied>,
    graph: Option<RelationshipGraph>,
    pub(crate) cards: HashMap<RelationshipCard, Entity>,
    pub(crate) edges: HashMap<RelationshipGraphEdge, Entity>,
    tones: HashMap<ComponentId, u8>,
    pub(crate) filters: Vec<(ComponentId, Entity)>,
    pub(crate) gathers: usize,
    pub(crate) redraws: usize,
}

/// Registers the relationship graph panel, its synchronization systems, the observers that select
/// an entity from its card, and the "Show In Relationships Graph" entries of the entity tree and
/// the details panel. It adds [`InspectorPlugin`] if needed.
#[derive(Default)]
pub struct InspectorRelationshipGraphPlugin;

impl Plugin for InspectorRelationshipGraphPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InspectorPlugin)
            .register_inspector_panel(
                InspectorPanels::RELATIONSHIPS,
                InspectorPanel::relationships(),
            )
            .init_resource::<RelationshipGraphSync>()
            .init_resource::<DraggedCard>()
            .add_observer(card_pressed)
            .add_observer(card_dragged)
            .add_observer(card_drag_ended)
            .add_observer(card_canceled)
            .add_observer(card_removed)
            .add_observer(card_clicked)
            .add_observer(keep_center_selected)
            .add_observer(restore_center_selection)
            .add_systems(
                PostUpdate,
                (
                    relationship_graph_visible.pipe(sync_when_shown::<InspectorRelationshipGraph>),
                    sync_relationship_graph.run_if(relationship_graph_visible),
                )
                    .chain()
                    .ambiguous_with_all()
                    .after(DockSystems::Panels)
                    .before(GraphCanvasSystems)
                    .before(UiSystems::Prepare)
                    .before(UiSystems::Stack)
                    .before(VisibilitySystems::VisibilityPropagate),
            );
        operations::build(app);
    }
}

/// Returns `true` if a relationship graph panel is showing.
pub fn relationship_graph_visible(
    panels: Query<Entity, With<InspectorRelationshipGraph>>,
    visibilities: Query<&bevy_camera::visibility::Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    panel_visible(panels, visibilities, nodes, parents)
}

/// The depth control and kind checkboxes, the line saying what the graph holds, and the canvas
/// that draws the selected entity's relationships.
pub fn relationship_graph_body() -> impl Scene {
    let depths = list_rows_from_strings(
        (1..=MAX_PANEL_DEPTH).map(|depth| format!("Depth {depth}")),
        Some(DEFAULT_GRAPH_DEPTH - 1),
    );
    bsn! {
        @subpane_body()
        Node {
            min_height: px(0),
        }
        Children [
            Node {
                flex_grow: 0.0,
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                column_gap: px(12),
                row_gap: px(2),
                padding: UiRect::axes(px(8), px(2)),
            }
            Children [
                RelationshipDepthSelect
                @FeathersSelect {
                    @options: {depths},
                }
                Node {
                    flex_shrink: 0.0,
                    width: px(110),
                }
                on(depth_changed)
                --
                RelationshipKindFilters
                Node {
                    align_items: AlignItems::Center,
                    flex_wrap: FlexWrap::Wrap,
                    column_gap: px(12),
                    row_gap: px(2),
                }
            ]
            --
            RelationshipGraphStatus
            @status_text()
            Node {
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            InspectorRelationshipGraph
            @FeathersGraphCanvas
            GraphLayout {
                layering: GraphLayering::FromTargets,
                spacing: {card_spacing()},
            }
            GraphZoomLimits {
                fit_floor: {GRAPH_OVERVIEW_ZOOM + 0.1},
            }
            GraphAutoFit
            EdgeRouting {
                flow: GraphFlow::LeftToRight,
                max_emphasized: 0,
            }
            Node {
                flex_grow: 1.0,
                flex_basis: px(0),
                min_height: px(0),
                border_radius: BorderRadius::all(px(4)),
            }
        ]
    }
}

/// The gaps between cards: the default, with cards of one column closer together.
fn card_spacing() -> GraphLayoutSpacing {
    GraphLayoutSpacing {
        node: 10.0,
        ..Default::default()
    }
}

/// The canvas next to a control of the row above it.
fn canvas_beside(
    control: Entity,
    parents: &Query<&ChildOf>,
    children: &Query<&Children>,
    canvases: &Query<&mut InspectorRelationshipGraph>,
) -> Option<Entity> {
    parents.iter_ancestors(control).find_map(|ancestor| {
        children
            .get(ancestor)
            .ok()?
            .iter()
            .copied()
            .find(|child| canvases.contains(*child))
    })
}

fn depth_changed(
    change: On<ValueChange<Entity>>,
    selects: Query<(), With<RelationshipDepthSelect>>,
    options: Query<&OptionIndex>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut canvases: Query<&mut InspectorRelationshipGraph>,
) {
    if !selects.contains(change.source) {
        return;
    }
    let Ok(OptionIndex(index)) = options.get(change.value) else {
        return;
    };
    let Some(canvas) = canvas_beside(change.source, &parents, &children, &canvases) else {
        return;
    };
    if let Ok(mut graph) = canvases.get_mut(canvas)
        && graph.options.depth != index + 1
    {
        graph.options.depth = index + 1;
    }
}

fn kind_toggled(
    change: On<ValueChange<bool>>,
    toggles: Query<&RelationshipKindToggle>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut canvases: Query<&mut InspectorRelationshipGraph>,
    mut commands: Commands,
) {
    let Ok(&RelationshipKindToggle(kind)) = toggles.get(change.source) else {
        return;
    };
    if change.value {
        commands.entity(change.source).insert(Checked);
    } else {
        commands.entity(change.source).remove::<Checked>();
    }
    let Some(canvas) = canvas_beside(change.source, &parents, &children, &canvases) else {
        return;
    };
    let Ok(mut graph) = canvases.get_mut(canvas) else {
        return;
    };
    let hidden = graph.options.hidden.contains(&kind);
    if change.value && hidden {
        graph.options.hidden.retain(|hidden| *hidden != kind);
    } else if !change.value && !hidden {
        graph.options.hidden.push(kind);
    }
}

fn card_pressed(press: On<PointerPress>, mut dragged: ResMut<DraggedCard>) {
    if dragged.0.is_some_and(|card| card == press.entity) {
        dragged.0 = None;
    }
}

fn card_dragged(
    drag: On<PointerDrag>,
    cards: Query<(), With<RelationshipCard>>,
    mut dragged: ResMut<DraggedCard>,
) {
    if drag.button == PointerButton::Primary
        && dragged.0 != Some(drag.entity)
        && drag.distance.length() > DRAG_THRESHOLD
        && cards.contains(drag.entity)
    {
        dragged.0 = Some(drag.entity);
    }
}

fn card_drag_ended(drag: On<PointerDragEnd>, mut dragged: ResMut<DraggedCard>) {
    if dragged.0 == Some(drag.entity) {
        dragged.0 = None;
    }
}

fn card_canceled(cancel: On<PointerCancel>, mut dragged: ResMut<DraggedCard>) {
    if dragged.0 == Some(cancel.entity) {
        dragged.0 = None;
    }
}

fn card_removed(remove: On<Remove<RelationshipCard>>, mut dragged: ResMut<DraggedCard>) {
    if dragged.0 == Some(remove.entity) {
        dragged.0 = None;
    }
}

fn keep_center_selected(
    insert: On<Insert<GraphSelected>>,
    canvases: Query<(&GraphSelected, &CenterCard)>,
    mut commands: Commands,
) {
    if let Ok((selected, center)) = canvases.get(insert.entity)
        && selected.node != center.0
    {
        commands
            .entity(insert.entity)
            .insert(GraphSelected { node: center.0 });
    }
}

fn restore_center_selection(
    remove: On<Remove<GraphSelected>>,
    canvases: Query<&CenterCard>,
    cards: Query<(), With<RelationshipCard>>,
    mut commands: Commands,
) {
    if let Ok(center) = canvases.get(remove.entity)
        && cards.contains(center.0)
    {
        commands
            .entity(remove.entity)
            .try_insert(GraphSelected { node: center.0 });
    }
}

fn card_clicked(
    click: On<PointerClick>,
    cards: Query<&RelationshipCard>,
    dragged: Res<DraggedCard>,
    mut commands: Commands,
) {
    if click.button != PointerButton::Primary || dragged.0 == Some(click.entity) {
        return;
    }
    let Ok(&RelationshipCard::Entity(entity)) = cards.get(click.entity) else {
        return;
    };
    commands.run_operation_with::<SelectEntity>(OperationArgs::new().with("entity", entity));
}

fn sync_relationship_graph(
    world: &mut World,
    canvases: &mut QueryState<(Entity, &InspectorRelationshipGraph)>,
) {
    let due = RelationshipGraphSync::tick(world);
    let selection = world.resource::<InspectorSelection>().0.clone();
    let local = world
        .resource::<InspectorSources>()
        .sources
        .contains(&InspectorSource::Local);
    let shown: Vec<(Entity, Applied)> = canvases
        .iter(world)
        .filter(|(canvas, _)| shown_in_world(world, *canvas))
        .map(|(canvas, graph)| {
            (
                canvas,
                Applied {
                    selection: selection.clone(),
                    options: graph.options.clone(),
                    local,
                },
            )
        })
        .collect();

    for (canvas, wanted) in shown {
        let current = world
            .get::<ShownGraph>(canvas)
            .is_some_and(|state| state.applied.as_ref() == Some(&wanted));
        if current && !due {
            continue;
        }
        let kept = world.get::<ShownGraph>(canvas).is_some();
        let mut state = match world.get_mut::<ShownGraph>(canvas) {
            Some(mut state) => core::mem::take(state.bypass_change_detection()),
            None => ShownGraph::default(),
        };
        redraw(world, canvas, &mut state, &wanted);
        state.applied = Some(wanted);
        match kept {
            true => {
                if let Some(mut slot) = world.get_mut::<ShownGraph>(canvas) {
                    *slot.bypass_change_detection() = state;
                }
            }
            false => {
                world.entity_mut(canvas).insert(state);
            }
        }
    }
}

/// The selected entity of the local world, or the line to show instead of a graph.
fn graph_start(applied: &Applied, world: &World) -> Result<Entity, &'static str> {
    let Some(selection) = applied.selection.as_ref() else {
        return Err(match applied.local {
            true => NO_SELECTION_HINT,
            false => LOCAL_ONLY_NOTE,
        });
    };
    if !applied.local || selection.source != InspectorSource::Local {
        return Err(LOCAL_ONLY_NOTE);
    }
    if world.get_entity(selection.entity).is_err() {
        return Err(GONE_NOTE);
    }
    Ok(selection.entity)
}

/// Gathers the graph `wanted` asks for and brings the canvas, the kind checkboxes and the status
/// line in line with it.
fn redraw(world: &mut World, canvas: Entity, state: &mut ShownGraph, wanted: &Applied) {
    let start = match graph_start(wanted, world) {
        Ok(start) => start,
        Err(note) => {
            if state.graph.take().is_some() || !state.cards.is_empty() {
                world.entity_mut(canvas).remove::<CenterCard>();
                clear(world, state);
                state.redraws += 1;
            }
            show_line::<RelationshipGraphStatus>(world, canvas, Some(note));
            return;
        }
    };
    let graph = relationship_graph(world, start, &wanted.options);
    state.gathers += 1;
    let cards = plan_cards(world, &graph);
    if state.graph.as_ref() == Some(&graph) {
        for (key, shown) in cards {
            if let Some(&card) = state.cards.get(&key) {
                write_card(world, card, shown);
            }
        }
    } else {
        for kind in &graph.kinds {
            let next = state.tones.len() as u8;
            state.tones.entry(kind.id).or_insert(next);
        }
        let order: Vec<RelationshipCard> = cards.iter().map(|(key, _)| *key).collect();
        write_cards(world, canvas, state, cards);
        let edges = write_edges(world, canvas, state, &graph);
        order_layers(world, canvas, state, &order, &edges);
        write_filters(world, canvas, state, &graph, &wanted.options);
        state.redraws += 1;
    }

    let recentered = state
        .applied
        .as_ref()
        .is_none_or(|applied| applied.selection != wanted.selection);
    if recentered {
        for &card in state.cards.values() {
            if world.get::<GraphLayoutPinned>(card).is_some() {
                world.entity_mut(card).remove::<GraphLayoutPinned>();
            }
        }
    }
    if state.applied.as_ref() != Some(wanted) {
        world.entity_mut(canvas).insert(GraphAutoFit);
    }
    if let Some(&center) = state.cards.get(&RelationshipCard::Entity(start)) {
        if world.get::<CenterCard>(canvas) != Some(&CenterCard(center)) {
            world.entity_mut(canvas).insert(CenterCard(center));
        }
        if world
            .get::<GraphSelected>(canvas)
            .map(|selected| selected.node)
            != Some(center)
        {
            world
                .entity_mut(canvas)
                .insert(GraphSelected { node: center });
        }
    }
    show_line::<RelationshipGraphStatus>(
        world,
        canvas,
        Some(&graph_status(&graph, &wanted.options)),
    );
    state.graph = Some(graph);
}

/// The status line for a gathered graph.
fn graph_status(graph: &RelationshipGraph, options: &RelationshipGraphOptions) -> String {
    if graph.nodes.len() <= 1 && graph.edges.is_empty() && graph.more.is_empty() {
        let all_hidden = !graph.kinds.is_empty()
            && graph
                .kinds
                .iter()
                .all(|kind| options.hidden.contains(&kind.id));
        return match all_hidden {
            true => ALL_HIDDEN_NOTE.to_string(),
            false => NO_RELATIONSHIPS_NOTE.to_string(),
        };
    }
    let steps = match options.depth {
        1 => "1 step".to_string(),
        depth => format!("{depth} steps"),
    };
    let at_least = match graph.complete {
        true => "",
        false => "At least ",
    };
    let mut status = match graph.found {
        1 => format!("{at_least}1 related entity within {steps}"),
        found => format!("{at_least}{found} related entities within {steps}"),
    };
    if graph.left_out > 0 {
        status += &format!(
            ", {} shown and {} left out by the cap",
            graph.nodes.len() - 1,
            graph.left_out
        );
    }
    match graph.beyond_depth {
        0 => {}
        1 => status += ", 1 relationship leads further out",
        beyond => status += &format!(", {beyond} relationships lead further out"),
    }
    status
}

fn plan_cards(world: &World, graph: &RelationshipGraph) -> Vec<(RelationshipCard, CardShown)> {
    let registry = world.get_resource::<AppTypeRegistry>();
    let icons = world
        .get_resource::<EntityIcons>()
        .map(|icons| icons.resolve(world, registry))
        .unwrap_or_default();
    let priorities = world.get_resource::<LabelResolutionRegistry>();
    let names: HashMap<ComponentId, &str> = graph
        .kinds
        .iter()
        .map(|kind| (kind.id, kind.name.as_str()))
        .collect();
    let entities = graph.nodes.iter().map(|node| {
        let entity = node.entity;
        let label = entity_label(world, priorities, entity);
        let id = entity.to_string();
        let shown = CardShown {
            caption: match label == id {
                true => String::new(),
                false => id,
            },
            title: label,
            icon: icons.icon(world, entity).map(ToString::to_string),
        };
        (RelationshipCard::Entity(entity), shown)
    });
    let more = graph.more.iter().map(|more| {
        let shown = CardShown {
            title: format!("+{} more", more.count),
            caption: names
                .get(&more.kind)
                .copied()
                .unwrap_or_default()
                .to_string(),
            icon: None,
        };
        let key = RelationshipCard::More {
            entity: more.entity,
            kind: more.kind,
            side: more.side,
        };
        (key, shown)
    });
    entities.chain(more).collect()
}

fn write_cards(
    world: &mut World,
    canvas: Entity,
    state: &mut ShownGraph,
    planned: Vec<(RelationshipCard, CardShown)>,
) {
    let mut kept: HashMap<RelationshipCard, Entity> = HashMap::default();
    for (key, shown) in planned {
        let card = match state.cards.remove(&key) {
            Some(card) if world.get_entity(card).is_ok() => card,
            _ => match spawn_card(world, canvas, key, &shown) {
                Some(card) => card,
                None => continue,
            },
        };
        write_card(world, card, shown);
        kept.insert(key, card);
    }
    for (_, card) in state.cards.drain() {
        despawn(world, card);
    }
    state.cards = kept;
}

fn spawn_card(
    world: &mut World,
    canvas: Entity,
    key: RelationshipCard,
    shown: &CardShown,
) -> Option<Entity> {
    let parent = world
        .get::<GraphCanvasLayers>(canvas)
        .map_or(canvas, GraphCanvasLayers::content);
    let card = match world.spawn_scene(card(shown.title.clone(), shown.icon.clone())) {
        Ok(mut card) => {
            card.insert((key, ChildOf(parent)));
            card.id()
        }
        Err(error) => {
            warn!("failed to spawn a relationship graph card: {error}");
            return None;
        }
    };
    if let RelationshipCard::More { .. } = key {
        quiet_card(world, card);
    }
    Some(card)
}

/// Gives a "+N more" card its summary look: small dim text, tighter padding, and no selection.
fn quiet_card(world: &mut World, card: Entity) {
    world.entity_mut(card).insert(GraphNodeUnselectable);
    if let Some(mut node) = world.get_mut::<Node>(card) {
        node.padding = UiRect::axes(px(8), px(4));
        node.row_gap = px(0);
    }
    let title = world
        .get::<Children>(card)
        .and_then(|children| children.first().copied());
    let caption = descendant_with::<RelationshipCardCaption>(world, card);
    for text in [title, caption].into_iter().flatten() {
        world.entity_mut(text).insert((
            TextFont {
                font: FontSource::Families(fonts::SANS.into()),
                font_size: size::SMALL_FONT,
                ..Default::default()
            },
            PropagateOver::<TextFont>::default(),
            ThemeTextColor(tokens::TEXT_DIM),
        ));
    }
}

fn write_card(world: &mut World, card: Entity, shown: CardShown) {
    let old = world.get::<CardShown>(card).cloned();
    if old.as_ref() == Some(&shown) {
        return;
    }
    if old.as_ref().is_some_and(|old| old.title != shown.title)
        && let Some(title) = world
            .get::<Children>(card)
            .and_then(|children| children.first().copied())
        && let Some(mut text) = world.get_mut::<Text>(title)
    {
        text.0 = shown.title.clone();
    }
    if old.as_ref().is_none_or(|old| old.caption != shown.caption)
        && let Some(caption) = descendant_with::<RelationshipCardCaption>(world, card)
        && let Some(mut text) = world.get_mut::<Text>(caption)
        && text.0 != shown.caption
    {
        text.0 = shown.caption.clone();
    }
    if old.as_ref().is_some_and(|old| old.icon != shown.icon)
        && let Some(icon) = descendant_with::<InspectorRowIcon>(world, card)
    {
        show_row_icon(world, icon, shown.icon.clone());
    }
    world.entity_mut(card).insert(shown);
}

fn write_edges(
    world: &mut World,
    canvas: Entity,
    state: &mut ShownGraph,
    graph: &RelationshipGraph,
) -> Vec<RelationshipGraphEdge> {
    let layer = world
        .get::<GraphCanvasLayers>(canvas)
        .map_or(canvas, GraphCanvasLayers::edges);
    let names: HashMap<ComponentId, &str> = graph
        .kinds
        .iter()
        .map(|kind| (kind.id, kind.name.as_str()))
        .collect();
    let tone = |kind: ComponentId| state.tones.get(&kind).copied().unwrap_or_default();
    let mut shared: HashSet<ComponentId> = HashSet::default();
    for kind in &graph.kinds {
        let index = GraphEdgeTone(tone(kind.id)).index();
        if graph
            .kinds
            .iter()
            .any(|other| other.id != kind.id && GraphEdgeTone(tone(other.id)).index() == index)
        {
            shared.insert(kind.id);
        }
    }
    let shown = |kind: ComponentId| EdgeShown {
        tone: tone(kind),
        label: shared
            .contains(&kind)
            .then(|| names.get(&kind).copied().unwrap_or_default().to_string()),
    };

    let mut planned: Vec<(RelationshipGraphEdge, EdgeShown)> = graph
        .edges
        .iter()
        .map(|edge| {
            let key = RelationshipGraphEdge {
                kind: edge.kind,
                from: RelationshipCard::Entity(edge.from),
                to: RelationshipCard::Entity(edge.to),
            };
            (key, shown(edge.kind))
        })
        .collect();
    planned.extend(graph.more.iter().map(|more| {
        let anchor = RelationshipCard::Entity(more.entity);
        let card = RelationshipCard::More {
            entity: more.entity,
            kind: more.kind,
            side: more.side,
        };
        let (from, to) = match more.side {
            RelationshipSide::Target => (card, anchor),
            RelationshipSide::Source => (anchor, card),
        };
        let key = RelationshipGraphEdge {
            kind: more.kind,
            from,
            to,
        };
        (key, shown(more.kind))
    }));

    let mut kept: HashMap<RelationshipGraphEdge, Entity> = HashMap::default();
    let mut order = Vec::with_capacity(planned.len());
    for (key, shown) in planned {
        let (Some(&from), Some(&to)) = (state.cards.get(&key.from), state.cards.get(&key.to))
        else {
            continue;
        };
        let edge = match state.edges.remove(&key) {
            Some(edge)
                if world.get::<EdgeFrom>(edge).map(|end| end.0) == Some(from)
                    && world.get::<EdgeTo>(edge).map(|end| end.0) == Some(to) =>
            {
                edge
            }
            stale => {
                if let Some(edge) = stale {
                    despawn(world, edge);
                }
                world
                    .spawn((GraphEdge, EdgeFrom(from), EdgeTo(to), key, ChildOf(layer)))
                    .id()
            }
        };
        write_edge(world, edge, shown);
        kept.insert(key, edge);
        order.push(key);
    }
    for (_, edge) in state.edges.drain() {
        despawn(world, edge);
    }
    state.edges = kept;
    order
}

/// Puts the cards and edges among the canvas's children in the order of the gathered graph, so
/// the layout of a graph does not depend on the graphs drawn before it, and lays the canvas out
/// again when the order changed.
fn order_layers(
    world: &mut World,
    canvas: Entity,
    state: &ShownGraph,
    cards: &[RelationshipCard],
    edges: &[RelationshipGraphEdge],
) {
    let cards: Vec<Entity> = cards
        .iter()
        .filter_map(|key| state.cards.get(key).copied())
        .collect();
    let edges: Vec<Entity> = edges
        .iter()
        .filter_map(|key| state.edges.get(key).copied())
        .collect();
    let moved = sort_siblings(world, &cards) | sort_siblings(world, &edges);
    if moved && let Some(mut layout) = world.get_mut::<GraphLayout>(canvas) {
        layout.set_changed();
    }
}

/// Sorts the children of the parent of `entities` so they come in the order of `entities`, after
/// the parent's other children. Returns `true` when the order changed.
fn sort_siblings(world: &mut World, entities: &[Entity]) -> bool {
    let Some(parent) = entities
        .first()
        .and_then(|entity| world.get::<ChildOf>(*entity))
        .map(ChildOf::parent)
    else {
        return false;
    };
    let order: HashMap<Entity, usize> = entities
        .iter()
        .enumerate()
        .map(|(position, entity)| (*entity, position + 1))
        .collect();
    let rank = |child: &Entity| order.get(child).copied().unwrap_or(0);
    let Some(mut children) = world.get_mut::<Children>(parent) else {
        return false;
    };
    if children
        .windows(2)
        .all(|pair| rank(&pair[0]) <= rank(&pair[1]))
    {
        return false;
    }
    children.sort_by_key(rank);
    true
}

fn write_edge(world: &mut World, edge: Entity, shown: EdgeShown) {
    let old = world.get::<EdgeShown>(edge).cloned();
    if old.as_ref() == Some(&shown) {
        return;
    }
    let mut entity = world.entity_mut(edge);
    entity.insert((GraphEdgeTone(shown.tone), shown.clone()));
    match shown.label {
        Some(label) => {
            entity.insert(Text(label));
        }
        None => {
            if old.is_some_and(|old| old.label.is_some()) {
                entity.remove::<Text>();
            }
        }
    }
}

fn write_filters(
    world: &mut World,
    canvas: Entity,
    state: &mut ShownGraph,
    graph: &RelationshipGraph,
    options: &RelationshipGraphOptions,
) {
    let Some(container) = world
        .get::<ChildOf>(canvas)
        .and_then(|body| descendant_with::<RelationshipKindFilters>(world, body.parent()))
    else {
        return;
    };
    let mut existing: HashMap<ComponentId, Entity> = state.filters.drain(..).collect();
    let mut order: HashMap<Entity, usize> = HashMap::default();
    for (position, kind) in graph.kinds.iter().enumerate() {
        let toggle = match existing.remove(&kind.id) {
            Some(toggle) if world.get_entity(toggle).is_ok() => toggle,
            _ => {
                let tone = state.tones.get(&kind.id).copied().unwrap_or_default();
                match world.spawn_scene(kind_toggle(kind.name.clone(), tone)) {
                    Ok(mut toggle) => {
                        toggle.insert((RelationshipKindToggle(kind.id), ChildOf(container)));
                        toggle.id()
                    }
                    Err(error) => {
                        warn!("failed to spawn a relationship kind checkbox: {error}");
                        continue;
                    }
                }
            }
        };
        let shown = !options.hidden.contains(&kind.id);
        if world.get::<Checked>(toggle).is_some() != shown {
            if shown {
                world.entity_mut(toggle).insert(Checked);
            } else {
                world.entity_mut(toggle).remove::<Checked>();
            }
        }
        order.insert(toggle, position);
        state.filters.push((kind.id, toggle));
    }
    for (_, toggle) in existing {
        despawn(world, toggle);
    }
    if let Some(mut children) = world.get_mut::<Children>(container)
        && children
            .iter()
            .enumerate()
            .any(|(position, toggle)| order.get(toggle) != Some(&position))
    {
        children.sort_by_key(|toggle| order.get(toggle).copied().unwrap_or(usize::MAX));
    }
}

fn clear(world: &mut World, state: &mut ShownGraph) {
    for (_, edge) in state.edges.drain() {
        despawn(world, edge);
    }
    for (_, card) in state.cards.drain() {
        despawn(world, card);
    }
    for (_, toggle) in state.filters.drain(..) {
        despawn(world, toggle);
    }
}

fn despawn(world: &mut World, entity: Entity) {
    if let Ok(entity) = world.get_entity_mut(entity) {
        entity.despawn();
    }
}

fn card(title: String, icon: Option<String>) -> impl Scene {
    let icon_display = match icon {
        Some(_) => Display::Flex,
        None => Display::None,
    };
    bsn! {
        @FeathersGraphNode {
            @title: {title.clone()},
            @contents: bsn_list! {
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(4),
                }
                ThemedText
                Pickable::IGNORE
                Children [
                    @row_icon(icon.clone())
                    Node {
                        display: icon_display,
                    }
                    --
                    RelationshipCardCaption
                    @caption(String::new())
                    Pickable::IGNORE
                ]
            },
        }
    }
}

fn kind_toggle(name: String, tone: u8) -> impl Scene {
    let token = tokens::GRAPH_EDGE_TONES[GraphEdgeTone(tone).index()].clone();
    bsn! {
        @FeathersCheckbox {
            @caption: bsn_list! {
                Node {
                    width: px(14),
                    height: px(3),
                    flex_shrink: 0.0,
                    border_radius: BorderRadius::all(px(2)),
                }
                ThemeBackgroundColor({token.clone()})
                --
                @caption(name.clone())
            },
        }
        Node {
            flex_shrink: 0.0,
        }
        on(kind_toggled)
    }
}

#[cfg(test)]
pub(crate) mod tests;
