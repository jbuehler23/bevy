//! A headless canvas for node graphs.
//!
//! A [`GraphCanvas`] holds [`GraphNode`] cards placed by canvas-space positions, and
//! [`GraphEdge`]s, which are plain data linking two nodes through [`EdgeFrom`] and [`EdgeTo`].
//! The canvas pans and zooms through its [`GraphView`]. Zoom scales the whole content, cards,
//! edges and labels alike, through one transform, so a zoom step lays nothing out and routes no
//! edge again. Node positions and edge paths live in canvas space. Each canvas has its own
//! [`GraphZoomLimits`]: a fit never goes below their fit floor, and shows the start of a graph
//! too large to read whole. For each edge the canvas computes an [`EdgePath`]: cubic Bezier segments
//! that never enter the edge's own two cards, with queries for points, directions and distance.
//! It also keeps [`GraphNodeState`] and [`EdgeState`] up to date for the selection and hover, so a
//! styled layer can dim and highlight. The canvas draws nothing itself. Nodes stay where they are
//! put unless the canvas has a [`GraphLayout`].
//!
//! Gestures: the wheel zooms about the cursor by [`ZOOM_WHEEL_BASE`] per notch; a middle drag, or
//! a left drag while Space is held, pans; a left drag on a node moves it; clicking a node selects
//! it, and clicking empty canvas clears the selection. F fits the canvas under the pointer to its
//! content when the canvas or nothing has input focus. Clicking an edge or its label sends
//! [`Activate`](crate::Activate) to the edge and leaves the selection alone.
//!
//! ```
//! use bevy_ecs::prelude::*;
//! use bevy_ui_widgets::graph::{EdgeFrom, EdgeTo, GraphAutoFit, GraphCanvas, GraphEdge, GraphNode};
//!
//! fn spawn_graph(mut commands: Commands) {
//!     let canvas = commands.spawn((GraphCanvas, GraphAutoFit)).id();
//!     let a = commands
//!         .spawn((GraphNode { x: 0.0, y: 0.0 }, ChildOf(canvas)))
//!         .id();
//!     let b = commands
//!         .spawn((GraphNode { x: 240.0, y: 60.0 }, ChildOf(canvas)))
//!         .id();
//!     commands.spawn((GraphEdge, EdgeFrom(a), EdgeTo(b), ChildOf(canvas)));
//! }
//! # bevy_ecs::system::assert_is_system(spawn_graph);
//! ```

mod canvas;
mod edge;
mod input;
mod layout;
mod path;
mod route;
#[cfg(test)]
mod tests;

pub use canvas::{
    fit_to_content, zoom_about, GraphAutoFit, GraphCanvas, GraphCanvasLayers, GraphNode,
    GraphNodeState, GraphNodeUnselectable, GraphSelected, GraphView, GraphZoomLimits,
    InGraphCanvas, FIT_FLOOR, FIT_PADDING, MAX_ZOOM, MIN_ZOOM, ZOOM_WHEEL_BASE,
};
pub use edge::{
    EdgeAnchor, EdgeEnds, EdgeFrom, EdgeMetrics, EdgeRouting, EdgeState, EdgeTangent, EdgeTangents,
    EdgeTo, GraphEdge, GraphFlow, HoveredEdge, IncomingEdges, NodeSide, OutgoingEdges,
};
pub use layout::{
    layered_layout, tree_layout, GraphLayering, GraphLayout, GraphLayoutKind, GraphLayoutPinned,
    GraphLayoutPlugin, GraphLayoutSpacing, LayeredLayout,
};
pub use path::EdgePath;
pub use route::MAX_EDGE_SEGMENTS;

use bevy_app::{App, Plugin, PostUpdate};
use bevy_camera::visibility::VisibilitySystems;
use bevy_ecs::schedule::{IntoScheduleConfigs, SystemSet};
use bevy_ui::UiSystems;

use crate::DockSystems;

/// The systems that update graph canvases, in [`PostUpdate`] before the UI is laid out.
///
/// They run after [`DockSystems`], so a canvas that a dock panel builds is set up in the same
/// frame. Node placement, edge paths and states are current after this set.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GraphCanvasSystems;

/// Plugin that adds the observers and systems for [`GraphCanvas`].
pub struct GraphCanvasPlugin;

impl Plugin for GraphCanvasPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(canvas::spawn_graph_layers)
            .add_observer(input::graph_on_drag_start)
            .add_observer(input::graph_on_drag)
            .add_observer(input::graph_on_drag_end)
            .add_observer(input::graph_on_cancel)
            .add_observer(input::graph_on_click)
            .add_observer(input::graph_on_scroll)
            .add_observer(input::graph_on_key)
            .add_observer(edge::edge_on_pointer_move)
            .add_observer(edge::edge_on_pointer_over)
            .add_observer(edge::edge_on_pointer_out)
            .add_observer(edge::edge_on_click)
            .add_systems(
                PostUpdate,
                (
                    canvas::track_graph_members,
                    canvas::auto_fit_graph_canvases.before(VisibilitySystems::VisibilityPropagate),
                    canvas::sync_graph_view,
                    edge::update_edge_paths,
                    canvas::update_node_states,
                    edge::update_edge_hover,
                    edge::update_edge_states,
                    edge::place_edge_labels,
                    canvas::clear_graph_flags,
                )
                    .chain()
                    .in_set(GraphCanvasSystems)
                    .after(DockSystems::Titles)
                    .ambiguous_with(crate::split_pane::update_split_pane_layout)
                    .ambiguous_with(UiSystems::Stack)
                    .before(UiSystems::Prepare),
            );
    }
}
