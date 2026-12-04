use alloc::vec::Vec;

use bevy_camera::visibility::Visibility;
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut},
    component::Component,
    entity::{Entity, EntityHashMap, EntityHashSet},
    hierarchy::{ChildOf, Children},
    lifecycle::{Add, RemovedComponents},
    observer::On,
    query::{Added, Changed, Has, Or, With, Without},
    reflect::ReflectComponent,
    system::{Commands, ParamSet, Query},
    world::{Mut, Ref},
};
use bevy_math::{Rect, Vec2};
use bevy_picking::{
    hover::Hovered,
    pointer::{PointerButton, PointerId},
    Pickable,
};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_ui::{
    percent, px, ComputedNode, ComputedUiRenderTargetInfo, Node, Overflow, PositionType,
    UiGlobalTransform, UiTransform, Val2,
};

use super::{
    EdgePath, EdgeRouting, EdgeState, GraphEdge, GraphFlow, HoveredEdge, IncomingEdges,
    OutgoingEdges,
};

/// The default [`GraphZoomLimits::min`], low enough to show a laid-out graph of a few thousand
/// nodes whole.
pub const MIN_ZOOM: f32 = 0.01;
/// The default [`GraphZoomLimits::max`]. Text is rasterized at its laid-out size and stretched
/// when the content is scaled up, so above zoom 1 it turns soft.
pub const MAX_ZOOM: f32 = 1.0;
/// The default [`GraphZoomLimits::fit_floor`], the lowest zoom at which cards still read as
/// cards.
pub const FIT_FLOOR: f32 = 0.15;
/// Space, in logical pixels, kept between framed content and each side of the canvas.
pub const FIT_PADDING: f32 = 40.0;
/// The zoom factor for one notch of the mouse wheel.
pub const ZOOM_WHEEL_BASE: f32 = 1.1;

/// A pannable, zoomable surface for [`GraphNode`] cards and [`GraphEdge`]s.
///
/// Spawn nodes and edges as children of the canvas. The canvas spawns a content parent as its
/// first child, moves nodes under it and edges into its edge layer, and marks each with
/// [`InGraphCanvas`]. See [`GraphCanvasLayers`] for the layers and the
/// [module docs](crate::graph) for the gestures.
///
/// The canvas clips its content: its `Node` overflow is set to clip whenever the `Node` changes.
/// The content area is far larger than any canvas, and clipping also keeps it out of the
/// scrollable size of every ancestor.
#[derive(Component, Default, Clone, Debug, Reflect)]
#[require(
    Node = clipping_node(),
    GraphView,
    GraphZoomLimits,
    EdgeRouting,
    HoveredEdge,
    Hovered,
    GraphCanvasState
)]
#[reflect(Component, Default, Clone, Debug)]
pub struct GraphCanvas;

/// The view of a [`GraphCanvas`]: a canvas point `p` shows at `pan + zoom * p` from the canvas's
/// top left corner. Zoom scales the whole content, cards, edges and labels alike, and is clamped
/// to the canvas's [`GraphZoomLimits`]. The content is drawn with its origin, and at zoom 1 every
/// card, on whole physical pixels.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct GraphView {
    /// Offset of the content from the canvas's top left corner.
    pub pan: Vec2,
    /// Scale applied to the content.
    pub zoom: f32,
}

impl Default for GraphView {
    fn default() -> Self {
        Self {
            pan: Vec2::ZERO,
            zoom: 1.0,
        }
    }
}

/// The zoom range of a [`GraphCanvas`], used by the wheel, fitting and [`zoom_about`].
///
/// The default maximum is 1 because text is rasterized at its laid-out size and stretched when
/// scaled up; an app may raise it and accept soft text.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct GraphZoomLimits {
    /// The smallest zoom.
    pub min: f32,
    /// The largest zoom.
    pub max: f32,
    /// The lowest zoom a fit picks. Content that does not fit at it is shown from its start
    /// along the flow, and the user pans to the rest or zooms out by hand.
    pub fit_floor: f32,
}

impl Default for GraphZoomLimits {
    fn default() -> Self {
        Self {
            min: MIN_ZOOM,
            max: MAX_ZOOM,
            fit_floor: FIT_FLOOR,
        }
    }
}

impl GraphZoomLimits {
    /// The range, with non-finite or crossed limits replaced by something usable.
    fn range(&self) -> (f32, f32) {
        let min = if self.min.is_finite() && self.min > 0.0 {
            self.min
        } else {
            MIN_ZOOM
        };
        let max = if self.max.is_finite() {
            self.max.max(min)
        } else {
            MAX_ZOOM.max(min)
        };
        (min, max)
    }

    /// `zoom` clamped to the range, or 1 clamped to it if `zoom` is not finite.
    pub fn clamp(&self, zoom: f32) -> f32 {
        let (min, max) = self.range();
        (if zoom.is_finite() { zoom } else { 1.0 }).clamp(min, max)
    }

    fn floor(&self) -> f32 {
        if self.fit_floor.is_finite() {
            self.clamp(self.fit_floor)
        } else {
            self.range().0
        }
    }
}

/// A card on a [`GraphCanvas`], placed by the canvas-space position of its top left corner.
///
/// The canvas owns the translation of the card's `UiTransform` and its `Node` position, and puts
/// them back if anything else changes them; a rotation or scale set on the card is kept, but
/// edges anchor to the card's unrotated, unscaled rectangle. The position is drawn rounded to
/// physical pixels and kept unrounded here.
///
/// A card sizes itself from its content or fixed sizes. Its containing block is the canvas's
/// very large content area, so percentage widths and heights are meaningless on a card.
#[derive(Component, Default, Clone, Copy, Debug, PartialEq, Reflect)]
#[require(Node, GraphNodeState, GraphNodeCache)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct GraphNode {
    /// Canvas-space left edge.
    pub x: f32,
    /// Canvas-space top edge.
    pub y: f32,
}

impl GraphNode {
    /// The canvas-space position as a vector.
    pub fn position(&self) -> Vec2 {
        Vec2::new(self.x, self.y)
    }
}

/// Selection state of a [`GraphNode`], kept up to date by the canvas.
///
/// `connected` is true for the selected node and nodes one edge away from it. It is true for
/// every node while nothing is selected, and while the selected node has more edges than
/// [`EdgeRouting::max_emphasized`], when nothing dims.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct GraphNodeState {
    /// This node is the canvas's selection.
    pub selected: bool,
    /// This node is the selection or shares an edge with it.
    pub connected: bool,
}

impl Default for GraphNodeState {
    fn default() -> Self {
        Self {
            selected: false,
            connected: true,
        }
    }
}

/// On a [`GraphCanvas`] while one of its nodes is selected.
///
/// The canvas removes it when the node is despawned or leaves the canvas.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Clone, Debug, PartialEq)]
pub struct GraphSelected {
    /// The selected node.
    #[entities]
    pub node: Entity,
}

/// Keeps a click on a [`GraphNode`] from selecting it, or clearing the selection.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Clone, Debug)]
pub struct GraphNodeUnselectable;

/// Frames a [`GraphCanvas`]'s content when the canvas first has a size and its cards have
/// sizes, and again whenever the canvas resizes, until the view is changed by anything else.
///
/// The content is hidden until the first fit, so the unfitted view is never drawn. Inserting it
/// again, even on a canvas that has it, frames the content again as if it were new.
#[derive(Component, Default, Clone, Debug, Reflect)]
#[reflect(Component, Default, Clone, Debug)]
pub struct GraphAutoFit;

/// The canvas a [`GraphNode`] or [`GraphEdge`] belongs to, kept up to date by the canvas as
/// the entity is spawned, reparented or removed.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Reflect)]
#[reflect(Component, Clone, Debug, PartialEq)]
pub struct InGraphCanvas(#[entities] Entity);

impl InGraphCanvas {
    /// The canvas entity.
    pub fn canvas(&self) -> Entity {
        self.0
    }
}

/// The layers a [`GraphCanvas`] spawns.
///
/// The content parent is the canvas's first child, and the view pans and scales it. Its children
/// are, in paint order: the underlay, the edge layer, then the node cards. A styled layer draws
/// edges in the underlay, so they paint below labels and cards. Content space is canvas space:
/// the top left corner of the underlay and of the edge layer is its origin.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Clone, Debug, PartialEq)]
pub struct GraphCanvasLayers {
    content: Entity,
    underlay: Entity,
    edges: Entity,
}

impl GraphCanvasLayers {
    /// The content parent. Its center is the content-space origin.
    pub fn content(&self) -> Entity {
        self.content
    }

    /// An empty layer, the first child of the content parent, for drawing below edge labels
    /// and cards. Its local space is content space.
    pub fn underlay(&self) -> Entity {
        self.underlay
    }

    /// The edge layer, the second child of the content parent. Every [`GraphEdge`] of the
    /// canvas is its child; those with `Text` show as label chips above the underlay. Edges
    /// later among its children are on top for hit testing.
    pub fn edges(&self) -> Entity {
        self.edges
    }
}

#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct GraphContent {
    pub(crate) canvas: Entity,
}

#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct GraphEdgeLayer {
    pub(crate) canvas: Entity,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PanDrag {
    pub(crate) pointer: PointerId,
    pub(crate) button: PointerButton,
    pub(crate) start: Vec2,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum HoverInput {
    #[default]
    None,
    Background {
        point: Vec2,
        touch: bool,
    },
    Chip(Entity),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum AutoFit {
    #[default]
    Pending,
    Fitted {
        view: GraphView,
        panel: Vec2,
    },
    Done,
}

/// Per-canvas bookkeeping: drags, change flags and the edge hit-test list.
#[derive(Component, Default, Debug)]
pub(crate) struct GraphCanvasState {
    pub(crate) pan: Option<PanDrag>,
    auto_fit: AutoFit,
    scale: Option<f32>,
    pub(crate) structure_changed: bool,
    pub(crate) selection_changed: bool,
    pub(crate) paths_changed: bool,
    pub(crate) hover: HoverInput,
    pub(crate) hover_changed: bool,
    pub(crate) hold_content: bool,
    pub(crate) edges: Vec<(Entity, Option<Rect>)>,
    slots: EntityHashMap<usize>,
}

impl GraphCanvasState {
    /// Frames the content again, unless `view` was changed since the last fit.
    pub(crate) fn refit(&mut self, view: &GraphView) {
        if let AutoFit::Fitted { view: fitted, .. } = self.auto_fit {
            self.auto_fit = if fitted == *view {
                AutoFit::Pending
            } else {
                AutoFit::Done
            };
        }
    }

    /// Replaces the hit-test list with `edges`, in paint order.
    pub(crate) fn set_edges(&mut self, edges: Vec<(Entity, Option<Rect>)>) {
        self.slots.clear();
        for (slot, (edge, _)) in edges.iter().enumerate() {
            self.slots.insert(*edge, slot);
        }
        self.edges = edges;
    }

    pub(crate) fn update_bounds(&mut self, edge: Entity, bounds: Option<Rect>) {
        if let Some(&slot) = self.slots.get(&edge) {
            self.edges[slot].1 = bounds;
        }
    }

    pub(crate) fn has_edge(&self, edge: Entity) -> bool {
        self.slots.contains_key(&edge)
    }

    /// The nearest edge within `tolerance` of a content-space point. Of edges equally near,
    /// the one later in the edge layer wins.
    pub(crate) fn hit_test(
        &self,
        paths: &Query<&EdgePath>,
        point: Vec2,
        tolerance: f32,
    ) -> Option<Entity> {
        let mut best: Option<(Entity, f32)> = None;
        for &(edge, bounds) in &self.edges {
            let Some(bounds) = bounds else {
                continue;
            };
            if !bounds.inflate(tolerance).contains(point) {
                continue;
            }
            let Ok(path) = paths.get(edge) else {
                continue;
            };
            let distance = path.distance(point);
            if distance <= tolerance && best.is_none_or(|(_, d)| distance <= d) {
                best = Some((edge, distance));
            }
        }
        best.map(|(edge, _)| edge)
    }
}

#[derive(Component, Default, Debug)]
pub(crate) struct GraphNodeCache {
    pub(crate) drag_start: Option<Vec2>,
    pub(crate) size: Option<Vec2>,
}

/// A view with `view`'s zoom changed to `new_zoom`, clamped to `limits`, that keeps the content
/// point under `cursor_in_panel` fixed: `pan' = cursor - (cursor - pan) * zoom' / zoom`.
pub fn zoom_about(
    view: GraphView,
    cursor_in_panel: Vec2,
    new_zoom: f32,
    limits: &GraphZoomLimits,
) -> GraphView {
    let zoom = limits.clamp(new_zoom);
    GraphView {
        pan: cursor_in_panel - (cursor_in_panel - view.pan) * (zoom / view.zoom),
        zoom,
    }
}

/// A view that frames the canvas-space `bounds` in a `panel` with `padding` on each side, at the
/// largest zoom within `limits` that fits both axes (1 for zero-extent bounds), with the content
/// centered.
///
/// If the content only fits below [`GraphZoomLimits::fit_floor`], the view uses the floor and
/// shows the start of the content along `flow` at the matching side of the panel. An axis that
/// fits at the floor stays centered.
pub fn fit_to_content(
    bounds: Rect,
    panel: Vec2,
    padding: f32,
    limits: &GraphZoomLimits,
    flow: GraphFlow,
) -> GraphView {
    let available = (panel - 2.0 * padding).max(Vec2::ONE);
    let size = bounds.size();
    let fit_x = if size.x > f32::EPSILON {
        available.x / size.x
    } else {
        f32::MAX
    };
    let fit_y = if size.y > f32::EPSILON {
        available.y / size.y
    } else {
        f32::MAX
    };
    let fit = fit_x.min(fit_y);
    let fit = if fit == f32::MAX { 1.0 } else { fit };
    let floor = limits.floor();
    let zoom = if fit < floor {
        floor
    } else {
        limits.clamp(fit)
    };
    let mut pan = panel / 2.0 - zoom * bounds.center();
    if fit < floor {
        let start = padding - zoom * bounds.min;
        let end = panel - padding - zoom * bounds.max;
        let overflows = (zoom * size).cmpgt(available);
        match flow {
            GraphFlow::LeftToRight if overflows.x => pan.x = start.x,
            GraphFlow::RightToLeft if overflows.x => pan.x = end.x,
            GraphFlow::TopToBottom if overflows.y => pan.y = start.y,
            GraphFlow::BottomToTop if overflows.y => pan.y = end.y,
            _ => {}
        }
    }
    GraphView { pan, zoom }
}

/// The point under the pointer in the canvas's local logical pixels, from the inner top left
/// corner where the content parent sits.
pub(crate) fn pointer_in_canvas(
    position: Vec2,
    node: &ComputedNode,
    transform: &UiGlobalTransform,
    target: &ComputedUiRenderTargetInfo,
    ui_scale: f32,
) -> Option<Vec2> {
    let physical = position * target.scale_factor() / ui_scale;
    let local = transform.try_inverse()?.transform_point2(physical);
    Some((local + node.size() / 2.0 - node.border.min_inset) * node.inverse_scale_factor())
}

fn panel_size(node: &ComputedNode) -> Vec2 {
    (node.size() - node.border.min_inset - node.border.max_inset).max(Vec2::ZERO)
        * node.inverse_scale_factor()
}

/// The view that frames a canvas's cards, if the canvas and at least one card have a size.
pub(crate) fn fit_canvas(
    layers: &GraphCanvasLayers,
    node: &ComputedNode,
    limits: &GraphZoomLimits,
    flow: GraphFlow,
    q_children: &Query<&Children>,
    q_card: &Query<(&GraphNode, &ComputedNode)>,
) -> Option<(GraphView, Vec2)> {
    let panel = panel_size(node);
    if panel.cmple(Vec2::ZERO).any() {
        return None;
    }
    let bounds = q_children
        .get(layers.content)
        .into_iter()
        .flatten()
        .filter_map(|&child| q_card.get(child).ok())
        .map(|(card, computed)| {
            let size = computed.unrounded_size * computed.inverse_scale_factor();
            (card.position(), size)
        })
        .filter(|(_, size)| size.cmpgt(Vec2::ZERO).all())
        .map(|(position, size)| Rect::from_corners(position, position + size))
        .reduce(|bounds, card| bounds.union(card))?;
    Some((
        fit_to_content(bounds, panel, FIT_PADDING, limits, flow),
        panel,
    ))
}

/// A node that clips its content, the `Node` a canvas starts with.
fn clipping_node() -> Node {
    Node {
        overflow: Overflow::clip(),
        ..Default::default()
    }
}

/// Half the side of the content parent, in logical pixels. Cards and layers start at its
/// center, so this is the room their containing block leaves for their automatic width.
const CONTENT_HALF_EXTENT: f32 = 100_000.0;

/// The content parent: a square centered on the canvas's inner top left corner, so that its
/// transform scales the content about the content-space origin.
fn content_node() -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: px(-CONTENT_HALF_EXTENT),
        top: px(-CONTENT_HALF_EXTENT),
        width: px(2.0 * CONTENT_HALF_EXTENT),
        height: px(2.0 * CONTENT_HALF_EXTENT),
        ..Default::default()
    }
}

/// A layer of the content parent, with its top left corner on the content-space origin.
fn layer_node() -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: percent(50),
        top: percent(50),
        width: percent(50),
        height: percent(50),
        ..Default::default()
    }
}

pub(crate) fn spawn_graph_layers(add: On<Add<GraphCanvas>>, mut commands: Commands) {
    let canvas = add.entity;
    let underlay = commands.spawn((layer_node(), Pickable::IGNORE)).id();
    let edges = commands
        .spawn((GraphEdgeLayer { canvas }, layer_node(), Pickable::IGNORE))
        .id();
    let content = commands
        .spawn((GraphContent { canvas }, content_node(), Pickable::IGNORE))
        .add_children(&[underlay, edges])
        .id();
    commands
        .entity(canvas)
        .insert_children(0, &[content])
        .insert(GraphCanvasLayers {
            content,
            underlay,
            edges,
        });
}

/// Keeps [`InGraphCanvas`] in step with where nodes and edges are parented, moves nodes and
/// edges parented to a canvas into its layers in the order they had among its children, and
/// cleans up the canvas a node or edge leaves.
pub(crate) fn track_graph_members(
    q_moved: Query<
        (Entity, &ChildOf, Option<&InGraphCanvas>, Has<GraphNode>),
        (
            Or<(With<GraphNode>, With<GraphEdge>)>,
            Or<(Changed<ChildOf>, Added<GraphNode>, Added<GraphEdge>)>,
        ),
    >,
    mut orphaned: RemovedComponents<ChildOf>,
    q_member: Query<(&InGraphCanvas, Has<GraphNode>)>,
    q_layers: Query<&GraphCanvasLayers>,
    q_content: Query<&GraphContent>,
    q_edge_layer: Query<&GraphEdgeLayer>,
    mut q_state: Query<&mut GraphCanvasState>,
    q_selected: Query<&GraphSelected>,
    q_children: Query<&Children>,
    mut commands: Commands,
) {
    let mut changes: Vec<(Entity, Option<Entity>, Option<Entity>, bool)> = Vec::new();
    let mut moves: Vec<(Entity, Entity, Entity)> = Vec::new();
    for (entity, child_of, member, is_node) in &q_moved {
        let parent = child_of.parent();
        let canvas = if let Ok(layers) = q_layers.get(parent) {
            let layer = if is_node {
                layers.content
            } else {
                layers.edges
            };
            moves.push((parent, layer, entity));
            Some(parent)
        } else if let Ok(content) = q_content.get(parent) {
            if !is_node && let Ok(layers) = q_layers.get(content.canvas) {
                moves.push((parent, layers.edges, entity));
            }
            Some(content.canvas)
        } else if let Ok(layer) = q_edge_layer.get(parent) {
            if is_node && let Ok(layers) = q_layers.get(layer.canvas) {
                moves.push((parent, layers.content, entity));
            }
            Some(layer.canvas)
        } else {
            None
        };
        let old = member.map(InGraphCanvas::canvas);
        if old != canvas {
            changes.push((entity, old, canvas, is_node));
        }
    }
    if !moves.is_empty() {
        let mut order: EntityHashMap<(Entity, usize)> = EntityHashMap::default();
        let parents: EntityHashSet = moves.iter().map(|&(parent, ..)| parent).collect();
        for parent in parents {
            for (index, &child) in q_children.get(parent).into_iter().flatten().enumerate() {
                order.insert(child, (parent, index));
            }
        }
        moves
            .sort_by_key(|&(parent, _, entity)| order.get(&entity).copied().unwrap_or((parent, 0)));
        for (_, layer, entity) in moves {
            commands.entity(layer).add_child(entity);
        }
    }
    for entity in orphaned.read() {
        if let Ok((member, is_node)) = q_member.get(entity) {
            changes.push((entity, Some(member.canvas()), None, is_node));
        }
    }
    for (entity, old, new, is_node) in changes {
        if let Some(old) = old {
            if let Ok(mut state) = q_state.get_mut(old) {
                state.structure_changed = true;
            }
            if q_selected.get(old).is_ok_and(|s| s.node == entity) {
                commands.entity(old).remove::<GraphSelected>();
            }
        }
        if let Some(new) = new
            && let Ok(mut state) = q_state.get_mut(new)
        {
            state.structure_changed = true;
        }
        let Ok(mut entity_commands) = commands.get_entity(entity) else {
            continue;
        };
        match new {
            Some(new) => {
                entity_commands.insert(InGraphCanvas(new));
            }
            None => {
                entity_commands.remove::<InGraphCanvas>();
            }
        }
        if is_node {
            entity_commands.insert(GraphNodeState::default());
        } else {
            entity_commands.insert(EdgeState::default());
        }
    }
}

/// Frames canvases with [`GraphAutoFit`], and hides their content until the first fit and
/// while it is held.
pub(crate) fn auto_fit_graph_canvases(
    mut q_canvas: Query<
        (
            &mut GraphView,
            &mut GraphCanvasState,
            Option<Ref<GraphAutoFit>>,
            &ComputedNode,
            &GraphCanvasLayers,
            &GraphZoomLimits,
            &EdgeRouting,
        ),
        With<GraphCanvas>,
    >,
    mut q_visibility: Query<&mut Visibility, With<GraphContent>>,
    q_children: Query<&Children>,
    q_card: Query<(&GraphNode, &ComputedNode)>,
) {
    for (mut view, mut state, auto_fit, node, layers, limits, routing) in &mut q_canvas {
        if auto_fit.as_ref().is_some_and(DetectChanges::is_changed) {
            state.auto_fit = AutoFit::Pending;
        }
        let auto_fit = auto_fit.is_some();
        let held = state.hold_content;
        let pending = held || (auto_fit && state.auto_fit == AutoFit::Pending);
        if let Ok(mut visibility) = q_visibility.get_mut(layers.content) {
            let wanted = if pending {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };
            visibility.set_if_neq(wanted);
        }
        if !auto_fit || held {
            continue;
        }
        let refit = match state.auto_fit {
            AutoFit::Pending => true,
            AutoFit::Fitted {
                view: fitted,
                panel,
            } => {
                if *view != fitted {
                    state.auto_fit = AutoFit::Done;
                    false
                } else {
                    panel != panel_size(node)
                }
            }
            AutoFit::Done => false,
        };
        if !refit {
            continue;
        }
        if let Some((fitted, panel)) =
            fit_canvas(layers, node, limits, routing.flow, &q_children, &q_card)
        {
            view.set_if_neq(fitted);
            state.auto_fit = AutoFit::Fitted {
                view: fitted,
                panel,
            };
            if pending && let Ok(mut visibility) = q_visibility.get_mut(layers.content) {
                visibility.set_if_neq(Visibility::Inherited);
            }
        }
    }
}

/// `value` in logical pixels rounded to whole physical pixels at `scale` physical pixels each.
fn snap(value: Vec2, scale: f32) -> Vec2 {
    (value * scale).round() / scale
}

/// Puts a card's top left corner at `position` in content space, rounded to physical pixels,
/// through the translation of its `UiTransform` from the content-space origin.
fn place_node(node: &mut Mut<Node>, transform: &mut Mut<UiTransform>, position: Vec2, scale: f32) {
    let origin = percent(50);
    if node.position_type != PositionType::Absolute || node.left != origin || node.top != origin {
        node.position_type = PositionType::Absolute;
        node.left = origin;
        node.top = origin;
    }
    let position = snap(position, scale);
    let translation = Val2::px(position.x, position.y);
    if transform.translation != translation {
        transform.translation = translation;
    }
}

/// Physical pixels per logical pixel of a canvas, or 1 before it has been laid out.
fn canvas_scale(node: &ComputedNode) -> f32 {
    let inverse = node.inverse_scale_factor();
    if inverse > 0.0 && inverse.is_finite() {
        inverse.recip()
    } else {
        1.0
    }
}

/// Keeps each canvas clipping, applies its view to its content parent as one transform, and
/// places the cards that moved, joined a canvas or had their transform replaced, and every card
/// of a canvas whose scale factor changed. A zoom step changes nothing else.
pub(crate) fn sync_graph_view(
    mut q_canvas: Query<
        (
            &mut GraphView,
            &GraphZoomLimits,
            &GraphCanvasLayers,
            &ComputedNode,
            &mut GraphCanvasState,
        ),
        With<GraphCanvas>,
    >,
    mut q_canvas_node: Query<&mut Node, (With<GraphCanvas>, Without<GraphNode>, Changed<Node>)>,
    mut q_transform: Query<&mut UiTransform, With<GraphContent>>,
    q_children: Query<&Children>,
    mut q_cards: ParamSet<(
        Query<
            Entity,
            (
                With<GraphNode>,
                With<InGraphCanvas>,
                Without<GraphContent>,
                Or<(
                    Changed<GraphNode>,
                    Changed<InGraphCanvas>,
                    Changed<UiTransform>,
                    Changed<Node>,
                )>,
            ),
        >,
        Query<
            (&GraphNode, &InGraphCanvas, &mut Node, &mut UiTransform),
            (Without<GraphContent>, Without<GraphCanvas>),
        >,
    )>,
) {
    for mut node in &mut q_canvas_node {
        let clip = Overflow::clip();
        if node.overflow != clip {
            node.overflow = clip;
        }
    }
    let mut rescaled: Vec<Entity> = Vec::new();
    for (mut view, limits, layers, computed, mut state) in &mut q_canvas {
        let zoom = limits.clamp(view.zoom);
        if view.zoom != zoom {
            view.zoom = zoom;
        }
        if !view.pan.is_finite() {
            view.pan = Vec2::ZERO;
        }
        let scale = canvas_scale(computed);
        if state.scale != Some(scale) {
            state.scale = Some(scale);
            rescaled.extend(q_children.get(layers.content).into_iter().flatten());
        }
        if let Ok(mut transform) = q_transform.get_mut(layers.content) {
            let pan = snap(view.pan, scale);
            let wanted = UiTransform {
                translation: Val2::px(pan.x, pan.y),
                scale: Vec2::splat(zoom),
                ..UiTransform::IDENTITY
            };
            if *transform != wanted {
                *transform = wanted;
            }
        }
    }
    let mut changed: Vec<Entity> = q_cards.p0().iter().collect();
    changed.extend(rescaled);
    let mut q_card = q_cards.p1();
    for entity in changed {
        let Ok((card, member, mut node, mut transform)) = q_card.get_mut(entity) else {
            continue;
        };
        let scale = q_canvas
            .get(member.canvas())
            .map_or(1.0, |(_, _, _, computed, _)| canvas_scale(computed));
        place_node(&mut node, &mut transform, card.position(), scale);
    }
}

pub(crate) fn node_edges<'a>(
    links: (Option<&'a OutgoingEdges>, Option<&'a IncomingEdges>),
) -> impl Iterator<Item = Entity> + 'a {
    let (outgoing, incoming) = links;
    outgoing
        .into_iter()
        .flat_map(|o| o.iter().copied())
        .chain(incoming.into_iter().flat_map(|i| i.iter().copied()))
}

/// The edges of the selected node, if it has no more than `max_emphasized` of them, which are
/// the edges to emphasize and the nodes they connect.
pub(crate) fn selection_reach(
    node: Entity,
    max_emphasized: usize,
    q_links: &Query<(Option<&OutgoingEdges>, Option<&IncomingEdges>)>,
) -> Option<EntityHashSet> {
    let edges: EntityHashSet = q_links
        .get(node)
        .map(node_edges)
        .into_iter()
        .flatten()
        .collect();
    (edges.len() <= max_emphasized).then_some(edges)
}

pub(crate) fn update_node_states(
    mut q_canvas: Query<
        (
            Entity,
            Option<Ref<GraphSelected>>,
            &GraphCanvasLayers,
            &EdgeRouting,
            &mut GraphCanvasState,
        ),
        With<GraphCanvas>,
    >,
    mut removed: RemovedComponents<GraphSelected>,
    q_member: Query<&InGraphCanvas, With<GraphNode>>,
    q_children: Query<&Children>,
    q_links: Query<(Option<&OutgoingEdges>, Option<&IncomingEdges>)>,
    q_ends: Query<(&super::EdgeFrom, &super::EdgeTo)>,
    mut q_state: Query<&mut GraphNodeState>,
    mut commands: Commands,
) {
    let removed: EntityHashSet = removed.read().collect();
    for (canvas, selected, layers, routing, mut state) in &mut q_canvas {
        let mut selected_node = selected.as_ref().map(|selected| selected.node);
        let mut selection_changed =
            selected.as_ref().is_some_and(DetectChanges::is_changed) || removed.contains(&canvas);
        if let Some(node) = selected_node
            && q_member.get(node).map(InGraphCanvas::canvas) != Ok(canvas)
        {
            commands.entity(canvas).remove::<GraphSelected>();
            selected_node = None;
            selection_changed = true;
        }
        if !selection_changed && !state.structure_changed {
            continue;
        }
        state.selection_changed = true;
        let mut connected = EntityHashSet::default();
        let dims = selected_node.and_then(|node| {
            let edges = selection_reach(node, routing.max_emphasized, &q_links)?;
            connected.insert(node);
            for edge in edges {
                if let Ok((from, to)) = q_ends.get(edge) {
                    connected.insert(from.0);
                    connected.insert(to.0);
                }
            }
            Some(())
        });
        for &child in q_children.get(layers.content).into_iter().flatten() {
            let Ok(mut node_state) = q_state.get_mut(child) else {
                continue;
            };
            node_state.set_if_neq(GraphNodeState {
                selected: selected_node == Some(child),
                connected: dims.is_none() || connected.contains(&child),
            });
        }
    }
}

pub(crate) fn clear_graph_flags(mut q_canvas: Query<&mut GraphCanvasState, With<GraphCanvas>>) {
    for mut state in &mut q_canvas {
        let state = state.bypass_change_detection();
        state.structure_changed = false;
        state.selection_changed = false;
        state.paths_changed = false;
        state.hover_changed = false;
        state.hold_content = false;
    }
}
