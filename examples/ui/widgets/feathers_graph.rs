//! Shows the feathers graph canvas: themed cards, edges in several tones with arrowheads and
//! label chips, and dimming that follows the selection.
//!
//! The graph covers each kind of edge the canvas draws: forward edges, parallel and opposite
//! pairs, a back edge, an edge between two right sides, a self-loop, and two edges whose
//! tangents are set by hand.
//!
//! The second canvas places its cards with automatic layout: a tree with a cross link and a
//! directed graph with a cycle. Press L to switch it between the layered and tree layouts, and
//! O to turn its flow. A card dragged there stays where it is dropped.
//!
//! Wheel to zoom, drag with the middle button or Space and the left button to pan, drag cards to
//! move them, click a card to select it, click an edge to activate it, and press F to fit.

use bevy::{
    feathers::{
        controls::{FeathersGraphCanvas, FeathersGraphNode, GraphEdgeTone},
        dark_theme::create_dark_theme,
        display::label_dim,
        theme::{ThemeBackgroundColor, ThemedText, UiTheme},
        tokens, FeathersPlugins,
    },
    prelude::*,
    ui_widgets::{
        graph::{
            EdgeAnchor, EdgeEnds, EdgeFrom, EdgeRouting, EdgeTangent, EdgeTangents, EdgeTo,
            GraphAutoFit, GraphEdge, GraphFlow, GraphLayout, GraphLayoutKind, GraphNode, NodeSide,
        },
        Activate,
    },
};

const RIGHT: EdgeAnchor = EdgeAnchor::Side {
    side: NodeSide::Right,
    position: 0.5,
};

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, FeathersPlugins))
        .insert_resource(UiTheme(create_dark_theme()))
        .add_systems(Startup, scene.spawn())
        .add_systems(Update, switch_layout)
        .add_observer(report_activation)
        .run();
}

fn scene() -> impl SceneList {
    bsn_list! {
        Camera2d
        --
        Node {
            width: percent(100),
            height: percent(100),
            flex_direction: FlexDirection::Column,
            padding: UiRect::all(px(8)),
            row_gap: px(6),
        }
        ThemeBackgroundColor(tokens::WINDOW_BG)
        Children [
            Node {
                flex_grow: 1.0,
                column_gap: px(6),
            }
            Children [
                @graph()
                --
                @laid_out_graph()
            ]
            --
            @label_dim("Wheel: zoom   Middle drag or Space + drag: pan   Drag a card: move   Click: select   F: fit   L: layered or tree   O: turn the flow")
        ]
    }
}

fn graph() -> impl Scene {
    bsn! {
        @FeathersGraphCanvas
        GraphAutoFit
        Node {
            flex_grow: 1.0,
            flex_basis: px(0),
            border_radius: BorderRadius::all(px(6)),
        }
        Children [
            #input @noted_card("Input", "3 files", 0.0, 40.0)
            --
            #parse @card("Parse", 220.0, 40.0)
            --
            #check @card("Check", 460.0, 110.0)
            --
            #emit @card("Emit", 700.0, 40.0)
            --
            #optimize @card("Optimize", 460.0, 230.0)
            --
            #report @card("Report", 700.0, 290.0)
            --
            #retry @card("Retry", 220.0, 230.0)
            --
            #lexer @card("Lexer", 0.0, 420.0)
            --
            #tokens @card("Tokens", 240.0, 420.0)
            --
            #config @noted_card("Config", "handle tangent", 480.0, 400.0)
            --
            #plugins @noted_card("Plugins", "direction tangent", 700.0, 480.0)
            --
            #assets @card("Assets", 940.0, 560.0)
            --
            GraphEdge EdgeFrom(#input) EdgeTo(#parse) GraphEdgeTone(1) Text("tokens")
            --
            GraphEdge EdgeFrom(#parse) EdgeTo(#check) GraphEdgeTone(1)
            --
            GraphEdge EdgeFrom(#parse) EdgeTo(#check) GraphEdgeTone(1)
            --
            GraphEdge EdgeFrom(#check) EdgeTo(#emit)
            --
            GraphEdge EdgeFrom(#parse) EdgeTo(#optimize)
            --
            GraphEdge EdgeFrom(#input) EdgeTo(#retry) GraphEdgeTone(2)
            --
            GraphEdge EdgeFrom(#optimize) EdgeTo(#report) GraphEdgeTone(2)
            EdgeEnds { from: RIGHT, to: RIGHT }
            Text("same side")
            --
            GraphEdge EdgeFrom(#emit) EdgeTo(#parse) GraphEdgeTone(3) Text("rerun")
            --
            GraphEdge EdgeFrom(#retry) EdgeTo(#retry) GraphEdgeTone(3)
            --
            GraphEdge EdgeFrom(#lexer) EdgeTo(#tokens)
            --
            GraphEdge EdgeFrom(#tokens) EdgeTo(#lexer) GraphEdgeTone(1)
            --
            GraphEdge EdgeFrom(#config) EdgeTo(#plugins) GraphEdgeTone(2)
            EdgeTangents { from: {EdgeTangent::Handle(Vec2::new(0.0, 140.0))} }
            --
            GraphEdge EdgeFrom(#plugins) EdgeTo(#assets) GraphEdgeTone(2)
            EdgeTangents { from: {EdgeTangent::Direction(Dir2::Y)} }
        ]
    }
}

fn laid_out_graph() -> impl Scene {
    bsn! {
        @FeathersGraphCanvas
        GraphLayout
        GraphAutoFit
        Node {
            flex_grow: 1.0,
            flex_basis: px(0),
            border_radius: BorderRadius::all(px(6)),
        }
        Children [
            #world @unplaced("World")
            --
            #player @unplaced("Player")
            --
            #camera @unplaced("Camera")
            --
            #level @noted_unplaced("Level", "4 chunks")
            --
            #mesh @unplaced("Mesh")
            --
            #collider @unplaced("Collider")
            --
            #props @unplaced("Props")
            --
            #terrain @noted_unplaced("Terrain", "heightmap")
            --
            #input @unplaced("Input")
            --
            #movement @unplaced("Movement")
            --
            #physics @noted_unplaced("Physics", "fixed step")
            --
            #animation @unplaced("Animation")
            --
            #render @unplaced("Render")
            --
            GraphEdge EdgeFrom(#world) EdgeTo(#player)
            --
            GraphEdge EdgeFrom(#world) EdgeTo(#camera)
            --
            GraphEdge EdgeFrom(#world) EdgeTo(#level)
            --
            GraphEdge EdgeFrom(#player) EdgeTo(#mesh)
            --
            GraphEdge EdgeFrom(#player) EdgeTo(#collider)
            --
            GraphEdge EdgeFrom(#level) EdgeTo(#terrain)
            --
            GraphEdge EdgeFrom(#level) EdgeTo(#props)
            --
            GraphEdge EdgeFrom(#camera) EdgeTo(#player) GraphEdgeTone(2) Text("follows")
            --
            GraphEdge EdgeFrom(#input) EdgeTo(#movement) GraphEdgeTone(1)
            --
            GraphEdge EdgeFrom(#movement) EdgeTo(#physics) GraphEdgeTone(1)
            --
            GraphEdge EdgeFrom(#physics) EdgeTo(#animation) GraphEdgeTone(1)
            --
            GraphEdge EdgeFrom(#animation) EdgeTo(#render) GraphEdgeTone(1)
            --
            GraphEdge EdgeFrom(#input) EdgeTo(#animation) GraphEdgeTone(1)
            --
            GraphEdge EdgeFrom(#physics) EdgeTo(#movement) GraphEdgeTone(3) Text("corrects")
        ]
    }
}

fn unplaced(title: &'static str) -> impl Scene {
    bsn! {
        @FeathersGraphNode { @title: title }
    }
}

fn noted_unplaced(title: &'static str, note: &'static str) -> impl Scene {
    bsn! {
        @FeathersGraphNode {
            @title: title,
            @contents: bsn! { Text(note) ThemedText },
        }
    }
}

fn switch_layout(
    keys: Res<ButtonInput<KeyCode>>,
    mut q_canvas: Query<(&mut GraphLayout, &mut EdgeRouting)>,
) {
    for (mut layout, mut routing) in &mut q_canvas {
        if keys.just_pressed(KeyCode::KeyL) {
            layout.kind = match layout.kind {
                GraphLayoutKind::Layered => GraphLayoutKind::Tree,
                _ => GraphLayoutKind::Layered,
            };
        }
        if keys.just_pressed(KeyCode::KeyO) {
            routing.flow = match routing.flow {
                GraphFlow::LeftToRight => GraphFlow::TopToBottom,
                GraphFlow::TopToBottom => GraphFlow::RightToLeft,
                GraphFlow::RightToLeft => GraphFlow::BottomToTop,
                _ => GraphFlow::LeftToRight,
            };
        }
    }
}

fn card(title: &'static str, x: f32, y: f32) -> impl Scene {
    bsn! {
        @FeathersGraphNode { @title: title }
        GraphNode { x: x, y: y }
    }
}

fn noted_card(title: &'static str, note: &'static str, x: f32, y: f32) -> impl Scene {
    bsn! {
        @FeathersGraphNode {
            @title: title,
            @contents: bsn! { Text(note) ThemedText },
        }
        GraphNode { x: x, y: y }
    }
}

fn report_activation(activate: On<Activate>, q_edge: Query<(), With<GraphEdge>>) {
    if q_edge.contains(activate.entity) {
        info!("Activated edge {}", activate.entity);
    }
}
