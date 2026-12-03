//! Shows the feathers graph canvas: themed cards, edges in several tones with arrowheads and
//! label chips, and dimming that follows the selection.
//!
//! The graph covers each kind of edge the canvas draws: forward edges, parallel and opposite
//! pairs, a back edge, an edge between two right sides, a self-loop, and two edges whose
//! tangents are set by hand.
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
            EdgeAnchor, EdgeEnds, EdgeFrom, EdgeTangent, EdgeTangents, EdgeTo, GraphAutoFit,
            GraphEdge, GraphNode, NodeSide,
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
            @graph()
            --
            @label_dim("Wheel: zoom   Middle drag or Space + drag: pan   Drag a card: move   Click: select   F: fit")
        ]
    }
}

fn graph() -> impl Scene {
    bsn! {
        @FeathersGraphCanvas
        GraphAutoFit
        Node {
            flex_grow: 1.0,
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
