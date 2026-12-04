use alloc::vec::Vec;
use core::ops::Deref;

use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut},
    component::Component,
    entity::{Entity, EntityHashMap, EntityHashSet},
    hierarchy::Children,
    lifecycle::RemovedComponents,
    observer::On,
    query::{Added, Changed, Or, With},
    reflect::ReflectComponent,
    system::{Commands, Query, Res},
    template::FromTemplate,
    world::Ref,
};
use bevy_math::{Dir2, Vec2};
use bevy_picking::{
    events::{Pointer, PointerClick, PointerMove, PointerOut, PointerOver},
    pointer::PointerButton,
};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_ui::{
    px, ComputedNode, ComputedUiRenderTargetInfo, Display, Node, PositionType, UiGlobalTransform,
    UiScale, UiTransform, Val2,
};

use super::{
    canvas::{
        node_edges, pointer_in_canvas, selection_reach, GraphCanvasState, GraphEdgeLayer,
        GraphNodeCache, HoverInput,
    },
    route::{edge_path, EdgeGeometry},
    EdgePath, GraphCanvas, GraphCanvasLayers, GraphNode, GraphSelected, GraphView, InGraphCanvas,
};
use crate::Activate;

/// Tolerance added to the stroke half width when hit testing edges under a mouse, in logical
/// pixels on screen.
const MOUSE_TOLERANCE: f32 = 4.0;
/// Tolerance added to the stroke half width when hit testing edges under a touch, in logical
/// pixels on screen.
const TOUCH_TOLERANCE: f32 = 10.0;

/// A directed edge between two [`GraphNode`]s, as data.
///
/// Spawn it as a child of a [`GraphCanvas`] with [`EdgeFrom`] and [`EdgeTo`]; the canvas moves
/// it into its edge layer. An edge has no `Node` unless it has `Text`, which makes the edge its
/// own label chip, kept centered on the middle of the path.
#[derive(Component, Default, Clone, Debug, Reflect)]
#[require(EdgeEnds, EdgeTangents, EdgePath, EdgeState)]
#[reflect(Component, Default, Clone, Debug)]
pub struct GraphEdge;

/// The node a [`GraphEdge`] leaves from.
#[derive(Component, FromTemplate, Clone, Debug, PartialEq, Eq, Reflect)]
#[relationship(relationship_target = OutgoingEdges)]
#[reflect(Component, Clone, Debug, PartialEq)]
pub struct EdgeFrom(#[entities] pub Entity);

/// The [`GraphEdge`]s leaving a node. Despawning the node despawns them.
#[derive(Component, Default, Debug, PartialEq, Eq, Reflect)]
#[relationship_target(relationship = EdgeFrom, linked_spawn)]
#[reflect(Component, Default, Debug)]
pub struct OutgoingEdges(Vec<Entity>);

/// The node a [`GraphEdge`] arrives at.
#[derive(Component, FromTemplate, Clone, Debug, PartialEq, Eq, Reflect)]
#[relationship(relationship_target = IncomingEdges)]
#[reflect(Component, Clone, Debug, PartialEq)]
pub struct EdgeTo(#[entities] pub Entity);

/// The [`GraphEdge`]s arriving at a node. Despawning the node despawns them.
#[derive(Component, Default, Debug, PartialEq, Eq, Reflect)]
#[relationship_target(relationship = EdgeTo, linked_spawn)]
#[reflect(Component, Default, Debug)]
pub struct IncomingEdges(Vec<Entity>);

impl Deref for OutgoingEdges {
    type Target = [Entity];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Deref for IncomingEdges {
    type Target = [Entity];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Where a [`GraphEdge`] leaves its source card and enters its target card.
#[derive(Component, Default, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct EdgeEnds {
    /// The anchor on the source card.
    pub from: EdgeAnchor,
    /// The anchor on the target card.
    pub to: EdgeAnchor,
}

/// How a [`GraphEdge`] leaves each end. An override at either end makes the edge one cubic
/// that skips the router.
#[derive(Component, Default, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct EdgeTangents {
    /// The tangent at the source end.
    pub from: EdgeTangent,
    /// The tangent at the target end.
    pub to: EdgeTangent,
}

/// A point on a card's border where an edge attaches.
#[derive(Default, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Default, Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum EdgeAnchor {
    /// The side the canvas's [`GraphFlow`] gives, at its middle.
    #[default]
    Auto,
    /// `position` 0..=1 along the side, from its top or left end.
    Side {
        /// The side of the card.
        side: NodeSide,
        /// Where along the side, from its top or left end.
        position: f32,
    },
}

/// A side of a node card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Clone, Debug, PartialEq, Hash)]
pub enum NodeSide {
    /// The left side.
    Left,
    /// The right side.
    Right,
    /// The top side.
    Top,
    /// The bottom side.
    Bottom,
}

/// The tangent of a [`GraphEdge`] at one end.
#[derive(Default, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Default, Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum EdgeTangent {
    /// Along the anchor side's outward normal, with an automatic length.
    #[default]
    Auto,
    /// Away from the node along this direction, with an automatic length.
    Direction(Dir2),
    /// The control point's offset from the end, in canvas units.
    Handle(Vec2),
}

/// Routing settings of a [`GraphCanvas`]. Lengths are in canvas units, so they scale with zoom
/// like the cards.
#[derive(Component, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct EdgeRouting {
    /// The direction edges flow in, which picks the sides of [`EdgeAnchor::Auto`].
    pub flow: GraphFlow,
    /// The longest automatic handle of a cubic, unless half the span is longer.
    pub min_handle: f32,
    /// How far a routed path keeps from its own cards.
    pub clearance: f32,
    /// The distance between parallel edges.
    pub lane_spacing: f32,
    /// The most edges the selected node may have for them to be emphasized and others dimmed.
    pub max_emphasized: usize,
}

impl Default for EdgeRouting {
    fn default() -> Self {
        Self {
            flow: GraphFlow::LeftToRight,
            min_handle: 40.0,
            clearance: 16.0,
            lane_spacing: 8.0,
            max_emphasized: 64,
        }
    }
}

/// The direction edges flow across a [`GraphCanvas`].
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Default, Clone, Debug, PartialEq, Hash)]
#[non_exhaustive]
pub enum GraphFlow {
    /// Edges leave right sides and enter left sides.
    #[default]
    LeftToRight,
    /// Edges leave left sides and enter right sides.
    RightToLeft,
    /// Edges leave bottom sides and enter top sides.
    TopToBottom,
    /// Edges leave top sides and enter bottom sides.
    BottomToTop,
}

/// Stroke metrics a styled layer sets on a [`GraphCanvas`]: the stroke half width on screen,
/// used by hit testing, and how far each end stops short of its anchor in canvas units.
#[derive(Component, Default, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct EdgeMetrics {
    /// Half the stroke width on screen, in logical pixels, at any zoom.
    pub half_width: f32,
    /// How far the source end sits in front of its anchor.
    pub from_inset: f32,
    /// How far the target end sits in front of its anchor.
    pub to_inset: f32,
}

/// Interaction state of a [`GraphEdge`], kept up to date by the canvas.
#[derive(Component, Default, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct EdgeState {
    /// A node is selected and this edge touches neither end of it.
    pub dimmed: bool,
    /// A node is selected and this edge touches it.
    pub emphasized: bool,
    /// The pointer is over this edge or its label.
    pub hovered: bool,
}

/// The edge under the pointer on a [`GraphCanvas`], if any.
#[derive(Component, Default, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct HoveredEdge(pub Option<Entity>);

/// The hit-test tolerance for a pointer in content space, which is constant on screen.
fn hover_tolerance(touch: bool, metrics: Option<&EdgeMetrics>, zoom: f32) -> f32 {
    let screen = metrics.map_or(0.0, |m| m.half_width)
        + if touch {
            TOUCH_TOLERANCE
        } else {
            MOUSE_TOLERANCE
        };
    screen / zoom
}

/// The edges between `a` and `b` in either direction, in entity order.
fn lane_group(
    a: Entity,
    b: Entity,
    q_links: &Query<(Option<&OutgoingEdges>, Option<&IncomingEdges>)>,
    q_ends: &Query<(&EdgeFrom, &EdgeTo)>,
) -> Vec<Entity> {
    let degree = |node: Entity| {
        q_links.get(node).map_or(0, |(o, i)| {
            o.map_or(0, |o| o.len()) + i.map_or(0, |i| i.len())
        })
    };
    let (near, far) = if degree(a) <= degree(b) {
        (a, b)
    } else {
        (b, a)
    };
    let mut group: Vec<Entity> = q_links
        .get(near)
        .map(|links| {
            node_edges(links)
                .filter(|&edge| {
                    q_ends.get(edge).is_ok_and(|(from, to)| {
                        (from.0 == near && to.0 == far) || (from.0 == far && to.0 == near)
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    group.sort_unstable();
    group.dedup();
    group
}

fn card(node: Entity, q_card: &Query<(&GraphNode, &ComputedNode)>) -> Option<bevy_math::Rect> {
    let (card, computed) = q_card.get(node).ok()?;
    let size = computed.unrounded_size * computed.inverse_scale_factor();
    if !size.cmpgt(Vec2::ZERO).all() {
        return None;
    }
    let min = card.position();
    Some(bevy_math::Rect::from_corners(min, min + size))
}

pub(crate) fn update_edge_paths(
    mut q_canvas: Query<
        (
            Entity,
            Ref<EdgeRouting>,
            Option<Ref<EdgeMetrics>>,
            &GraphCanvasLayers,
            &mut GraphCanvasState,
        ),
        With<GraphCanvas>,
    >,
    q_all_edges: Query<(Entity, &InGraphCanvas), With<GraphEdge>>,
    q_changed_edges: Query<
        Entity,
        (
            With<GraphEdge>,
            Or<(
                Added<GraphEdge>,
                Changed<EdgeEnds>,
                Changed<EdgeTangents>,
                Changed<EdgeFrom>,
                Changed<EdgeTo>,
                Changed<InGraphCanvas>,
            )>,
        ),
    >,
    q_moved_nodes: Query<
        Entity,
        (
            With<GraphNode>,
            Or<(
                Changed<GraphNode>,
                Changed<OutgoingEdges>,
                Changed<IncomingEdges>,
                Changed<InGraphCanvas>,
            )>,
        ),
    >,
    q_relinked_nodes: Query<
        &InGraphCanvas,
        (
            With<GraphNode>,
            Or<(Changed<OutgoingEdges>, Changed<IncomingEdges>)>,
        ),
    >,
    mut q_sized_nodes: Query<(Entity, &ComputedNode, &mut GraphNodeCache), Changed<ComputedNode>>,
    q_reordered: Query<&GraphEdgeLayer, Changed<Children>>,
    q_links: Query<(Option<&OutgoingEdges>, Option<&IncomingEdges>)>,
    q_ends: Query<(&EdgeFrom, &EdgeTo)>,
    q_edge: Query<(
        &EdgeFrom,
        &EdgeTo,
        &EdgeEnds,
        &EdgeTangents,
        Option<&InGraphCanvas>,
    )>,
    q_card: Query<(&GraphNode, &ComputedNode)>,
    q_children: Query<&Children>,
    mut q_path: Query<&mut EdgePath, With<GraphEdge>>,
    mut removed_edges: RemovedComponents<GraphEdge>,
) {
    if removed_edges.read().count() > 0 {
        for (.., mut state) in &mut q_canvas {
            state.structure_changed = true;
        }
    }
    for layer in &q_reordered {
        if let Ok((.., mut state)) = q_canvas.get_mut(layer.canvas) {
            state.structure_changed = true;
        }
    }
    for member in &q_relinked_nodes {
        if let Ok((.., mut state)) = q_canvas.get_mut(member.canvas()) {
            state.structure_changed = true;
        }
    }

    let mut dirty = EntityHashSet::default();
    let whole_canvases: EntityHashSet = q_canvas
        .iter()
        .filter(|(_, routing, metrics, ..)| {
            routing.is_changed() || metrics.as_ref().is_some_and(DetectChanges::is_changed)
        })
        .map(|(canvas, ..)| canvas)
        .collect();
    if !whole_canvases.is_empty() {
        for (edge, member) in &q_all_edges {
            if whole_canvases.contains(&member.canvas()) {
                dirty.insert(edge);
            }
        }
    }
    for node in &q_moved_nodes {
        if let Ok(links) = q_links.get(node) {
            dirty.extend(node_edges(links));
        }
    }
    for (node, computed, mut cache) in &mut q_sized_nodes {
        let size = computed.unrounded_size * computed.inverse_scale_factor();
        if cache.size != Some(size) {
            cache.size = Some(size);
            if let Ok(links) = q_links.get(node) {
                dirty.extend(node_edges(links));
            }
        }
    }
    dirty.extend(&q_changed_edges);

    let mut groups: EntityHashMap<EntityHashMap<Vec<Entity>>> = EntityHashMap::default();
    for edge in dirty {
        let Ok(mut path) = q_path.get_mut(edge) else {
            continue;
        };
        let Ok((from, to, ends, tangents, member)) = q_edge.get(edge) else {
            continue;
        };
        let Some(canvas) = member.map(InGraphCanvas::canvas) else {
            path.set_if_neq(EdgePath::default());
            continue;
        };
        let (from, to) = (from.0, to.0);
        let Ok((_, routing, metrics, ..)) = q_canvas.get(canvas) else {
            continue;
        };
        let (low, high) = if from <= to { (from, to) } else { (to, from) };
        let group = groups
            .entry(low)
            .or_default()
            .entry(high)
            .or_insert_with(|| lane_group(from, to, &q_links, &q_ends));
        let lanes = group.len().max(1);
        let lane = group.iter().position(|&e| e == edge).unwrap_or(0);
        let next = match (card(from, &q_card), card(to, &q_card)) {
            (Some(from_card), Some(to_card)) => {
                let metrics = metrics.as_deref().cloned().unwrap_or_default();
                edge_path(&EdgeGeometry {
                    from_card,
                    to_card,
                    same_node: from == to,
                    from_anchor: ends.from,
                    to_anchor: ends.to,
                    from_tangent: tangents.from,
                    to_tangent: tangents.to,
                    flow: routing.flow,
                    min_handle: routing.min_handle,
                    clearance: routing.clearance,
                    lane_spacing: routing.lane_spacing,
                    from_inset: metrics.from_inset,
                    to_inset: metrics.to_inset,
                    lane,
                    lanes,
                })
            }
            _ => EdgePath::default(),
        };
        let bounds = (!next.is_empty()).then(|| next.bounds());
        if path.set_if_neq(next)
            && let Ok((.., mut state)) = q_canvas.get_mut(canvas)
        {
            state.update_bounds(edge, bounds);
            state.paths_changed = true;
        }
    }

    for (.., layers, mut state) in &mut q_canvas {
        if !state.structure_changed {
            continue;
        }
        let edges = q_children
            .get(layers.edges())
            .into_iter()
            .flatten()
            .filter_map(|&child| {
                let path = q_path.get(child).ok()?;
                Some((child, (!path.is_empty()).then(|| path.bounds())))
            })
            .collect();
        state.set_edges(edges);
    }
}

/// What the pointer is over, for the canvas's hover: the background at a point, an edge's
/// label chip, or something else.
fn hover_input(
    canvas: Entity,
    original: Entity,
    pointer: &Pointer,
    layers: &GraphCanvasLayers,
    q_edge: &Query<(), With<GraphEdge>>,
    frame: (
        &ComputedNode,
        &UiGlobalTransform,
        &ComputedUiRenderTargetInfo,
    ),
    ui_scale: f32,
) -> HoverInput {
    if original == canvas || original == layers.content() || original == layers.edges() {
        let (node, transform, target) = frame;
        pointer_in_canvas(pointer.position, node, transform, target, ui_scale).map_or(
            HoverInput::None,
            |point| HoverInput::Background {
                point,
                touch: pointer.id.is_touch(),
            },
        )
    } else if q_edge.contains(original) {
        HoverInput::Chip(original)
    } else {
        HoverInput::None
    }
}

type HoverCanvas<'a> = (
    &'a mut GraphCanvasState,
    &'a GraphCanvasLayers,
    &'a ComputedNode,
    &'a UiGlobalTransform,
    &'a ComputedUiRenderTargetInfo,
);

fn record_hover(
    canvas: Entity,
    original: Entity,
    pointer: &Pointer,
    q_canvas: &mut Query<HoverCanvas, With<GraphCanvas>>,
    q_edge: &Query<(), With<GraphEdge>>,
    ui_scale: f32,
) {
    let Ok((mut state, layers, node, transform, target)) = q_canvas.get_mut(canvas) else {
        return;
    };
    let input = hover_input(
        canvas,
        original,
        pointer,
        layers,
        q_edge,
        (node, transform, target),
        ui_scale,
    );
    if state.hover != input {
        state.hover = input;
        state.hover_changed = true;
    }
}

pub(crate) fn edge_on_pointer_move(
    hover: On<PointerMove>,
    mut q_canvas: Query<HoverCanvas, With<GraphCanvas>>,
    q_edge: Query<(), With<GraphEdge>>,
    ui_scale: Res<UiScale>,
) {
    let original = hover.original_event_target();
    record_hover(
        hover.entity,
        original,
        &hover.pointer,
        &mut q_canvas,
        &q_edge,
        ui_scale.0,
    );
}

pub(crate) fn edge_on_pointer_over(
    over: On<PointerOver>,
    mut q_canvas: Query<HoverCanvas, With<GraphCanvas>>,
    q_edge: Query<(), With<GraphEdge>>,
    ui_scale: Res<UiScale>,
) {
    let original = over.original_event_target();
    record_hover(
        over.entity,
        original,
        &over.pointer,
        &mut q_canvas,
        &q_edge,
        ui_scale.0,
    );
}

pub(crate) fn edge_on_pointer_out(
    out: On<PointerOut>,
    mut q_canvas: Query<(&mut GraphCanvasState, &GraphCanvasLayers), With<GraphCanvas>>,
    q_edge: Query<(), With<GraphEdge>>,
) {
    let canvas = out.entity;
    let Ok((mut state, layers)) = q_canvas.get_mut(canvas) else {
        return;
    };
    let original = out.original_event_target();
    let ours = original == canvas
        || original == layers.content()
        || original == layers.edges()
        || q_edge.contains(original);
    if ours && state.hover != HoverInput::None {
        state.hover = HoverInput::None;
        state.hover_changed = true;
    }
}

/// Sends [`Activate`] to the edge under a click on the canvas background or on a label chip.
pub(crate) fn edge_on_click(
    click: On<PointerClick>,
    q_canvas: Query<(&GraphCanvasState, &GraphCanvasLayers, &HoveredEdge), With<GraphCanvas>>,
    q_edge: Query<(), With<GraphEdge>>,
    mut commands: Commands,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    let canvas = click.entity;
    let Ok((state, layers, hovered)) = q_canvas.get(canvas) else {
        return;
    };
    if state.pan.is_some() {
        return;
    }
    let original = click.original_event_target();
    let edge = if q_edge.contains(original) {
        Some(original)
    } else if original == canvas || original == layers.content() || original == layers.edges() {
        hovered.0
    } else {
        None
    };
    if let Some(edge) = edge {
        commands.trigger(Activate { entity: edge });
    }
}

pub(crate) fn update_edge_hover(
    mut q_canvas: Query<
        (
            Ref<GraphView>,
            Option<&EdgeMetrics>,
            &GraphCanvasState,
            &mut HoveredEdge,
        ),
        With<GraphCanvas>,
    >,
    q_path: Query<&EdgePath>,
) {
    for (view, metrics, state, mut hovered) in &mut q_canvas {
        if !state.hover_changed
            && !state.paths_changed
            && !state.structure_changed
            && !view.is_changed()
        {
            continue;
        }
        let next = match state.hover {
            HoverInput::None => None,
            HoverInput::Chip(edge) => state.has_edge(edge).then_some(edge),
            HoverInput::Background { point, touch } => state.hit_test(
                &q_path,
                (point - view.pan) / view.zoom,
                hover_tolerance(touch, metrics, view.zoom),
            ),
        };
        hovered.set_if_neq(HoveredEdge(next));
    }
}

pub(crate) fn update_edge_states(
    q_canvas: Query<
        (
            Option<&GraphSelected>,
            Ref<HoveredEdge>,
            Ref<EdgeRouting>,
            &GraphCanvasState,
        ),
        With<GraphCanvas>,
    >,
    q_links: Query<(Option<&OutgoingEdges>, Option<&IncomingEdges>)>,
    mut q_state: Query<&mut EdgeState>,
) {
    for (selected, hovered, routing, state) in &q_canvas {
        let dirty = state.structure_changed
            || state.selection_changed
            || hovered.is_changed()
            || routing.is_changed();
        if !dirty {
            continue;
        }
        let emphasized = selected
            .and_then(|selected| selection_reach(selected.node, routing.max_emphasized, &q_links));
        for &(edge, _) in &state.edges {
            let Ok(mut edge_state) = q_state.get_mut(edge) else {
                continue;
            };
            let is_emphasized = emphasized.as_ref().is_some_and(|set| set.contains(&edge));
            edge_state.set_if_neq(EdgeState {
                dimmed: emphasized.is_some() && !is_emphasized,
                emphasized: is_emphasized,
                hovered: hovered.0 == Some(edge),
            });
        }
    }
}

pub(crate) fn place_edge_labels(
    mut q_label: Query<
        (&EdgePath, &mut Node, &mut UiTransform),
        (With<GraphEdge>, Or<(Changed<EdgePath>, Added<Node>)>),
    >,
) {
    for (path, mut node, mut transform) in &mut q_label {
        let centered = Val2::percent(-50, -50);
        if transform.translation != centered {
            transform.translation = centered;
        }
        match path.label_point() {
            None => {
                if node.display != Display::None {
                    node.display = Display::None;
                }
            }
            Some(point) => {
                let (left, top) = (px(point.x), px(point.y));
                if node.display == Display::None
                    || node.position_type != PositionType::Absolute
                    || node.left != left
                    || node.top != top
                {
                    if node.display == Display::None {
                        node.display = Display::Flex;
                    }
                    node.position_type = PositionType::Absolute;
                    node.left = left;
                    node.top = top;
                }
            }
        }
    }
}
