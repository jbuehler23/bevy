//! Automatic placement of graph nodes.
//!
//! [`layered_layout`] and [`tree_layout`] are plain functions from card sizes and an edge list
//! to positions. [`GraphLayout`] on a [`GraphCanvas`] asks [`GraphLayoutPlugin`] to run one of
//! them whenever the canvas's nodes, edges, card sizes or flow change, and to write the
//! [`GraphNode`] positions. Panning, zooming, selection and hover never run it, and a canvas
//! without [`GraphLayout`] is left alone.
//!
//! Nodes and edges are taken in the order they were added to the canvas, which is the order of
//! the canvas's children when they are spawned with `ChildOf(canvas)`. Ties keep that order,
//! and the tree layout hangs each node under the source of its first edge in it.
//!
//! Layout leaves [`GraphLayoutPinned`] nodes where they are. A node moved by anything other
//! than the layout, such as a drag, is pinned where it lands, so a later layout never pulls a
//! card from under the user. A pinned node keeps its slot in the layout, so the other cards stay
//! where they were, but it is not avoided: another card may be placed under it. Remove
//! [`GraphLayoutPinned`] to hand the node back.
//!
//! ```
//! use bevy_ecs::prelude::*;
//! use bevy_ui::{px, Node};
//! use bevy_ui_widgets::graph::{
//!     EdgeFrom, EdgeTo, GraphAutoFit, GraphCanvas, GraphEdge, GraphLayout, GraphNode,
//! };
//!
//! fn card() -> Node {
//!     Node {
//!         width: px(120),
//!         height: px(40),
//!         ..Default::default()
//!     }
//! }
//!
//! fn spawn_graph(mut commands: Commands) {
//!     let canvas = commands
//!         .spawn((GraphCanvas, GraphLayout::default(), GraphAutoFit))
//!         .id();
//!     let a = commands.spawn((GraphNode::default(), card(), ChildOf(canvas))).id();
//!     let b = commands.spawn((GraphNode::default(), card(), ChildOf(canvas))).id();
//!     commands.spawn((GraphEdge, EdgeFrom(a), EdgeTo(b), ChildOf(canvas)));
//! }
//! # bevy_ecs::system::assert_is_system(spawn_graph);
//! ```

mod arrange;
mod layered;
#[cfg(test)]
mod tests;
mod tree;

pub use layered::{layered_layout, LayeredLayout};
pub use tree::tree_layout;

use alloc::vec::Vec;

use bevy_app::{App, Plugin, PostUpdate};
use bevy_camera::visibility::Visibility;
use bevy_ecs::{
    change_detection::DetectChanges,
    component::Component,
    entity::{Entity, EntityHashMap, EntityHashSet},
    hierarchy::Children,
    lifecycle::RemovedComponents,
    query::{Changed, Has, Or, With, Without},
    reflect::ReflectComponent,
    schedule::IntoScheduleConfigs,
    system::{Commands, ParamSet, Query},
    world::Ref,
};
use bevy_log::warn_once;
use bevy_math::Vec2;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_ui::ComputedNode;

use super::{
    canvas::GraphCanvasState, EdgeFrom, EdgeRouting, EdgeTo, GraphCanvas, GraphCanvasLayers,
    GraphCanvasSystems, GraphEdge, GraphFlow, GraphNode, GraphView, InGraphCanvas,
};

/// Gaps an automatic layout keeps between cards, in canvas units.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Default, Clone, Debug, PartialEq)]
pub struct GraphLayoutSpacing {
    /// The gap between adjacent layers or tree depths, along the flow.
    pub layer: f32,
    /// The gap between neighboring cards of one layer or depth.
    pub node: f32,
    /// The gap between connected parts.
    pub component: f32,
}

impl Default for GraphLayoutSpacing {
    fn default() -> Self {
        Self {
            layer: 80.0,
            node: 24.0,
            component: 64.0,
        }
    }
}

/// Which layout a [`GraphLayout`] runs.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Default, Clone, Debug, PartialEq, Hash)]
pub enum GraphLayoutKind {
    /// [`layered_layout`], for directed graphs that may have cycles.
    #[default]
    Layered,
    /// [`tree_layout`], for forests. Each node hangs under the source of its first incoming
    /// edge, first in the order edges were added to the canvas, so a panel spawns tree edges
    /// before cross links. Other edges are ignored for placement.
    Tree,
}

/// Lays out the nodes of a [`GraphCanvas`] along its [`EdgeRouting::flow`].
///
/// Layout first runs once a card has a size, and the canvas content stays hidden until then.
/// Cards without a size, such as hidden ones, are left out until they have one. A node added
/// later stays hidden until the layout that places it. With
/// [`GraphAutoFit`](super::GraphAutoFit), the view is fitted after each layout until it is
/// changed by anything else.
///
/// A card whose size depends on where it sits, such as an auto-width card squeezed at the right
/// edge of the canvas, is laid out again as it moves, so give cards a content width such as
/// `Val::MaxContent` or a fixed one. After [`MAX_SIZE_LAYOUTS`] layouts in a row from size
/// changes alone, a canvas waits for a change to its nodes or edges.
#[derive(Component, Default, Clone, Debug, PartialEq, Reflect)]
#[require(GraphLayoutState)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct GraphLayout {
    /// The layout to run.
    pub kind: GraphLayoutKind,
    /// The gaps between cards.
    pub spacing: GraphLayoutSpacing,
}

impl GraphLayout {
    /// A [`GraphLayoutKind::Tree`] layout with default spacing. Spawn each node's tree edge
    /// before any cross link to it.
    pub fn tree() -> Self {
        Self {
            kind: GraphLayoutKind::Tree,
            ..Default::default()
        }
    }
}

/// Keeps a [`GraphNode`] where it is when its canvas is laid out.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Clone, Debug)]
pub struct GraphLayoutPinned;

/// Layouts a canvas may run in consecutive frames from card size changes alone.
pub const MAX_SIZE_LAYOUTS: u32 = 3;

/// Card size changes smaller than this, in logical pixels, do not lay a canvas out again.
const SIZE_TOLERANCE: f32 = 0.5;

/// What the last layout of a canvas used and wrote.
#[derive(Component, Default, Debug)]
pub(crate) struct GraphLayoutState {
    pub(crate) runs: u32,
    dirty: bool,
    size_streak: u32,
    size_frozen: bool,
    flow: Option<GraphFlow>,
    sizes: EntityHashMap<Vec2>,
    edges: EntityHashSet,
    placed: EntityHashMap<Vec2>,
    hidden: EntityHashSet,
}

/// Plugin that runs [`GraphLayout`] on graph canvases, before [`GraphCanvasSystems`].
pub struct GraphLayoutPlugin;

impl Plugin for GraphLayoutPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            (lay_out_graph_canvases, show_cards_of_unlaid_canvases)
                .chain()
                .after(crate::DockSystems::Titles)
                .before(GraphCanvasSystems),
        );
    }
}

fn card_size(computed: &ComputedNode) -> Vec2 {
    computed.unrounded_size * computed.inverse_scale_factor()
}

fn has_size(size: Vec2) -> bool {
    size.cmpgt(Vec2::ZERO).all()
}

fn show(entity: Entity, q_visibility: &mut Query<&mut Visibility, With<GraphNode>>) {
    if let Ok(mut visibility) = q_visibility.get_mut(entity)
        && *visibility == Visibility::Hidden
    {
        *visibility = Visibility::Inherited;
    }
}

/// Shows the cards a canvas hid for layout once it no longer has a [`GraphLayout`].
fn show_cards_of_unlaid_canvases(
    mut q_canvas: Query<&mut GraphLayoutState, Without<GraphLayout>>,
    mut q_visibility: Query<&mut Visibility, With<GraphNode>>,
) {
    for mut state in &mut q_canvas {
        if state.hidden.is_empty() {
            continue;
        }
        for entity in core::mem::take(&mut state.hidden) {
            show(entity, &mut q_visibility);
        }
    }
}

pub(crate) fn lay_out_graph_canvases(
    mut q_canvas: Query<
        (
            Entity,
            Ref<GraphLayout>,
            &EdgeRouting,
            &GraphView,
            &GraphCanvasLayers,
            &mut GraphLayoutState,
            &mut GraphCanvasState,
        ),
        With<GraphCanvas>,
    >,
    q_joined: Query<
        (Entity, &InGraphCanvas),
        (
            Or<(With<GraphNode>, With<GraphEdge>)>,
            Changed<InGraphCanvas>,
        ),
    >,
    q_relinked: Query<&InGraphCanvas, (With<GraphEdge>, Or<(Changed<EdgeFrom>, Changed<EdgeTo>)>)>,
    q_resized: Query<
        (Entity, &InGraphCanvas, &ComputedNode),
        (With<GraphNode>, Changed<ComputedNode>),
    >,
    mut removed_members: RemovedComponents<InGraphCanvas>,
    mut removed_pins: RemovedComponents<GraphLayoutPinned>,
    q_member: Query<&InGraphCanvas>,
    q_children: Query<&Children>,
    q_card: Query<(&ComputedNode, &InGraphCanvas, Has<GraphLayoutPinned>), With<GraphNode>>,
    q_pending: Query<Has<GraphLayoutPinned>, (With<GraphNode>, Without<InGraphCanvas>)>,
    q_edge: Query<(&EdgeFrom, &EdgeTo), With<GraphEdge>>,
    mut q_visibility: Query<&mut Visibility, With<GraphNode>>,
    mut q_nodes: ParamSet<(
        Query<
            (Entity, &GraphNode, &InGraphCanvas),
            (Changed<GraphNode>, Without<GraphLayoutPinned>),
        >,
        Query<&mut GraphNode>,
    )>,
    mut commands: Commands,
) {
    let mut structural = EntityHashSet::default();
    let mut resized = EntityHashSet::default();
    let mut touched: EntityHashSet = removed_members.read().collect();
    let mut joined: Vec<(Entity, Entity)> = Vec::new();
    for (entity, member) in &q_joined {
        touched.insert(entity);
        structural.insert(member.canvas());
        joined.push((member.canvas(), entity));
    }
    structural.extend(q_relinked.iter().map(InGraphCanvas::canvas));
    structural.extend(
        removed_pins
            .read()
            .filter_map(|node| q_member.get(node).ok())
            .map(InGraphCanvas::canvas),
    );
    for (entity, member, computed) in &q_resized {
        let Ok((.., state, _)) = q_canvas.get(member.canvas()) else {
            continue;
        };
        let size = card_size(computed);
        match state.sizes.get(&entity) {
            Some(old) if has_size(size) => {
                if (size - *old).abs().max_element() > SIZE_TOLERANCE {
                    resized.insert(member.canvas());
                }
            }
            None if !has_size(size) => {}
            _ => {
                structural.insert(member.canvas());
            }
        }
    }

    let mut pinned_now = EntityHashSet::default();
    for (entity, node, member) in &q_nodes.p0() {
        if let Ok((.., state, _)) = q_canvas.get(member.canvas())
            && state
                .placed
                .get(&entity)
                .is_some_and(|placed| *placed != node.position())
        {
            pinned_now.insert(entity);
            commands.entity(entity).insert(GraphLayoutPinned);
        }
    }

    for (canvas, layout, routing, view, layers, mut state, mut canvas_state) in &mut q_canvas {
        let state = &mut *state;
        state.hidden.retain(|&entity| {
            let member = q_member.get(entity).ok().map(InGraphCanvas::canvas);
            let stays = member.is_none_or(|member| member == canvas);
            if !stays {
                show(entity, &mut q_visibility);
            }
            stays
        });
        let mut waiting = false;
        for &child in q_children.get(canvas).into_iter().flatten() {
            if let Ok(pinned) = q_pending.get(child) {
                waiting = true;
                if state.runs > 0 && !pinned {
                    hide(child, state, &mut q_visibility);
                }
            }
        }
        if state.runs > 0 {
            for &(_, entity) in joined.iter().filter(|(owner, _)| *owner == canvas) {
                if q_card.get(entity).is_ok_and(|(.., pinned)| !pinned) {
                    hide(entity, state, &mut q_visibility);
                }
            }
        }

        let restructured = layout.is_changed()
            || state.flow != Some(routing.flow)
            || structural.contains(&canvas)
            || touched
                .iter()
                .any(|entity| state.sizes.contains_key(entity) || state.edges.contains(entity));
        let mut for_size = false;
        if restructured {
            state.dirty = true;
            state.size_frozen = false;
            state.size_streak = 0;
        } else if resized.contains(&canvas) && !state.size_frozen {
            if state.size_streak >= MAX_SIZE_LAYOUTS {
                state.size_frozen = true;
                warn_once!(
                    "A graph canvas laid out {MAX_SIZE_LAYOUTS} frames in a row because its cards \
                     changed size; it now waits for a change to its nodes or edges. Give cards a \
                     size that does not depend on where they sit."
                );
            } else {
                for_size = !state.dirty;
                state.dirty = true;
            }
        }
        for entity in &pinned_now {
            state.placed.remove(entity);
        }
        if !state.dirty && state.runs > 0 {
            state.size_streak = 0;
            continue;
        }

        let mut entities = Vec::new();
        let mut sizes = Vec::new();
        let mut pinned = Vec::new();
        for &child in q_children.get(layers.content()).into_iter().flatten() {
            let Ok((computed, member, is_pinned)) = q_card.get(child) else {
                continue;
            };
            if member.canvas() != canvas {
                continue;
            }
            waiting = true;
            let size = card_size(computed);
            if !has_size(size) {
                continue;
            }
            entities.push(child);
            sizes.push(size);
            pinned.push(is_pinned || pinned_now.contains(&child));
        }
        if state.runs == 0 && entities.is_empty() {
            if waiting {
                canvas_state.hold_content = true;
            }
            continue;
        }

        let index: EntityHashMap<usize> = entities
            .iter()
            .enumerate()
            .map(|(index, &entity)| (entity, index))
            .collect();
        let mut edge_set = EntityHashSet::default();
        let mut edges = Vec::new();
        for &child in q_children.get(layers.edges()).into_iter().flatten() {
            let Ok((from, to)) = q_edge.get(child) else {
                continue;
            };
            edge_set.insert(child);
            if let (Some(&from), Some(&to)) = (index.get(&from.0), index.get(&to.0)) {
                edges.push((from, to));
            }
        }

        let positions = match layout.kind {
            GraphLayoutKind::Layered => {
                layered_layout(&sizes, &edges, routing.flow, &layout.spacing).positions
            }
            GraphLayoutKind::Tree => tree_layout(&sizes, &edges, routing.flow, &layout.spacing),
        };
        let mut q_write = q_nodes.p1();
        state.placed.clear();
        for ((&entity, &position), &is_pinned) in entities.iter().zip(&positions).zip(&pinned) {
            if state.hidden.remove(&entity) {
                show(entity, &mut q_visibility);
            }
            if is_pinned {
                continue;
            }
            if let Ok(mut node) = q_write.get_mut(entity) {
                if node.position() != position {
                    node.x = position.x;
                    node.y = position.y;
                }
                state.placed.insert(entity, position);
            }
        }
        state.sizes = entities.into_iter().zip(sizes).collect();
        state.edges = edge_set;
        state.flow = Some(routing.flow);
        state.runs += 1;
        state.dirty = false;
        state.size_streak = if for_size { state.size_streak + 1 } else { 0 };
        canvas_state.refit(view);
    }
}

/// Hides a card until the layout that places it, unless something else set its visibility.
fn hide(
    entity: Entity,
    state: &mut GraphLayoutState,
    q_visibility: &mut Query<&mut Visibility, With<GraphNode>>,
) {
    if let Ok(mut visibility) = q_visibility.get_mut(entity)
        && *visibility == Visibility::Inherited
    {
        *visibility = Visibility::Hidden;
        state.hidden.insert(entity);
    }
}
