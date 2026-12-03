//! Demonstrates the headless graph canvas in `bevy_ui_widgets`.
//!
//! The canvas computes edge paths and selection state but draws no edges, so this example
//! marks each path with small dots in the canvas's underlay, plus a chevron at the target end.
//!
//! Wheel to zoom, drag with the middle button or Space and the left button to pan, drag cards to
//! move them, click a card to select it, and press F to fit.

use bevy::{
    picking::Pickable,
    prelude::*,
    ui::UiSystems,
    ui_widgets::{
        graph::{
            EdgeAnchor, EdgeEnds, EdgeFrom, EdgePath, EdgeState, EdgeTangent, EdgeTangents, EdgeTo,
            GraphAutoFit, GraphCanvas, GraphCanvasLayers, GraphCanvasSystems, GraphEdge, GraphNode,
            GraphNodeState, InGraphCanvas, NodeSide,
        },
        Activate,
    },
};

const DOT_SPACING: f32 = 6.0;
const DOT_SIZE: f32 = 4.0;
const CHEVRON_LENGTH: f32 = 8.0;
const CHEVRON_SPREAD: f32 = 0.42;

const CARD: Color = Color::srgb(0.16, 0.18, 0.23);
const CARD_BORDER: Color = Color::srgb(0.32, 0.35, 0.42);
const CARD_SELECTED: Color = Color::srgb(0.40, 0.62, 1.0);
const TEXT: Color = Color::srgb(0.88, 0.90, 0.94);
const EDGE: Color = Color::srgb(0.58, 0.63, 0.72);
const EDGE_EMPHASIZED: Color = Color::srgb(0.78, 0.86, 1.0);
const EDGE_HOVERED: Color = Color::srgb(1.0, 0.76, 0.32);

/// The container of dots that draws one edge.
#[derive(Component)]
struct EdgeDots(Entity);

fn main() {
    App::new()
        .add_plugins(DefaultPlugins)
        .add_systems(Startup, setup)
        .add_systems(
            PostUpdate,
            (spawn_dot_containers, draw_edges, style_cards)
                .chain()
                .after(GraphCanvasSystems)
                .before(UiSystems::Prepare),
        )
        .add_observer(report_activation)
        .run();
}

fn setup(mut commands: Commands) {
    commands.spawn(Camera2d);
    let canvas = commands
        .spawn((
            GraphCanvas,
            GraphAutoFit,
            Node {
                width: percent(100),
                height: percent(100),
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(Color::srgb(0.07, 0.08, 0.10)),
        ))
        .id();

    let mut card = |label: &str, x: f32, y: f32| {
        commands
            .spawn((
                GraphNode { x, y },
                Node {
                    padding: UiRect::axes(px(12), px(8)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(9)),
                    ..default()
                },
                BackgroundColor(CARD),
                BorderColor::all(CARD_BORDER),
                ChildOf(canvas),
                children![(
                    Text::new(label),
                    TextFont::from_font_size(14.0),
                    TextColor(TEXT),
                    Pickable::IGNORE,
                )],
            ))
            .id()
    };
    let input = card("Input", 0.0, 40.0);
    let parse = card("Parse", 220.0, 40.0);
    let check = card("Check", 460.0, 110.0);
    let emit = card("Emit", 700.0, 40.0);
    let optimize = card("Optimize", 460.0, 230.0);
    let report = card("Report", 700.0, 290.0);
    let retry = card("Retry", 220.0, 230.0);
    let lexer = card("Lexer", 0.0, 420.0);
    let tokens = card("Tokens", 240.0, 420.0);
    let config = card("Config", 480.0, 400.0);
    let plugins = card("Plugins", 700.0, 480.0);
    let assets = card("Assets", 940.0, 560.0);

    let mut edge = |from: Entity, to: Entity| {
        commands
            .spawn((GraphEdge, EdgeFrom(from), EdgeTo(to), ChildOf(canvas)))
            .id()
    };
    let forward = edge(input, parse);
    edge(parse, check);
    edge(parse, check);
    edge(check, emit);
    edge(parse, optimize);
    edge(input, retry);
    let same_side = edge(optimize, report);
    let back = edge(emit, parse);
    edge(retry, retry);
    edge(lexer, tokens);
    edge(tokens, lexer);
    let handle = edge(config, plugins);
    let direction = edge(plugins, assets);

    let right = EdgeAnchor::Side {
        side: NodeSide::Right,
        position: 0.5,
    };
    commands.entity(same_side).insert(EdgeEnds {
        from: right,
        to: right,
    });
    commands.entity(handle).insert(EdgeTangents {
        from: EdgeTangent::Handle(Vec2::new(0.0, 140.0)),
        to: EdgeTangent::Auto,
    });
    commands.entity(direction).insert(EdgeTangents {
        from: EdgeTangent::Direction(Dir2::Y),
        to: EdgeTangent::Auto,
    });
    for (edge, label) in [
        (forward, "tokens"),
        (back, "rerun"),
        (same_side, "same side"),
    ] {
        commands.entity(edge).insert((
            Text::new(label),
            TextFont::from_font_size(11.0),
            TextColor(TEXT),
            Node {
                padding: UiRect::horizontal(px(4)),
                border_radius: BorderRadius::all(px(3)),
                ..default()
            },
            BackgroundColor(Color::srgb(0.20, 0.22, 0.28)),
        ));
    }

    commands.spawn((
        Text::new(
            "Wheel: zoom   Middle drag or Space + drag: pan   Drag a card: move   Click: select   F: fit",
        ),
        TextFont::from_font_size(13.0),
        TextColor(Color::srgb(0.6, 0.64, 0.7)),
        Node {
            position_type: PositionType::Absolute,
            left: px(12),
            bottom: px(10),
            ..default()
        },
        Pickable::IGNORE,
    ));
}

fn spawn_dot_containers(
    q_edge: Query<(Entity, &InGraphCanvas), (With<GraphEdge>, Without<EdgeDots>)>,
    q_layers: Query<&GraphCanvasLayers>,
    mut commands: Commands,
) {
    for (edge, member) in &q_edge {
        let Ok(layers) = q_layers.get(member.canvas()) else {
            continue;
        };
        let dots = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    ..default()
                },
                Pickable::IGNORE,
                ChildOf(layers.underlay()),
            ))
            .id();
        commands.entity(edge).insert(EdgeDots(dots));
    }
}

fn draw_edges(
    q_edge: Query<
        (&EdgePath, &EdgeState, &EdgeDots),
        Or<(Changed<EdgePath>, Changed<EdgeState>, Added<EdgeDots>)>,
    >,
    mut commands: Commands,
) {
    for (path, state, dots) in &q_edge {
        let color = if state.hovered {
            EDGE_HOVERED
        } else if state.emphasized {
            EDGE_EMPHASIZED
        } else if state.dimmed {
            EDGE.with_alpha(0.25)
        } else {
            EDGE.with_alpha(0.9)
        };
        commands.entity(dots.0).despawn_children();
        let mut points = Vec::new();
        if let Some(curve) = path.curve() {
            let length: f32 = path
                .segments()
                .iter()
                .map(|s| s[0].distance(s[1]) + s[1].distance(s[2]) + s[2].distance(s[3]))
                .sum();
            let count = (length / DOT_SPACING).ceil().max(2.0) as usize;
            points.extend(curve.iter_positions(count));
            let [_, tip] = path.tips();
            let back = -path.directions()[1].as_vec2();
            for spread in [CHEVRON_SPREAD, -CHEVRON_SPREAD] {
                let wing = Rot2::radians(spread) * back;
                for step in 1..=3 {
                    points.push(tip + wing * CHEVRON_LENGTH * step as f32 / 3.0);
                }
            }
        }
        commands.entity(dots.0).with_children(|parent| {
            for point in points {
                parent.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(point.x - DOT_SIZE / 2.0),
                        top: px(point.y - DOT_SIZE / 2.0),
                        width: px(DOT_SIZE),
                        height: px(DOT_SIZE),
                        border_radius: BorderRadius::MAX,
                        ..default()
                    },
                    BackgroundColor(color),
                    Pickable::IGNORE,
                ));
            }
        });
    }
}

fn style_cards(
    mut q_card: Query<
        (
            &GraphNodeState,
            &Children,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        Changed<GraphNodeState>,
    >,
    mut q_text: Query<&mut TextColor>,
) {
    for (state, children, mut background, mut border) in &mut q_card {
        let alpha = if state.connected { 1.0 } else { 0.3 };
        background.0 = CARD.with_alpha(alpha);
        *border = BorderColor::all(if state.selected {
            CARD_SELECTED
        } else {
            CARD_BORDER.with_alpha(alpha)
        });
        for &child in children {
            if let Ok(mut color) = q_text.get_mut(child) {
                color.0 = TEXT.with_alpha(alpha);
            }
        }
    }
}

fn report_activation(activate: On<Activate>, q_edge: Query<(), With<GraphEdge>>) {
    if q_edge.contains(activate.entity) {
        info!("Activated edge {}", activate.entity);
    }
}
