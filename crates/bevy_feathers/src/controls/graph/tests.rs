use bevy_app::{App, Last, PostUpdate, TaskPoolPlugin};
use bevy_asset::{AssetApp, AssetEvent, AssetPlugin};
use bevy_camera::{
    visibility::InheritedVisibility, Camera, ComputedCameraValues, NormalizedRenderTarget,
    RenderTarget, RenderTargetInfo,
};
use bevy_ecs::{
    change_detection::DetectChanges,
    entity::Entity,
    hierarchy::ChildOf,
    message::Messages,
    resource::Resource,
    schedule::IntoScheduleConfigs,
    system::{Query, ResMut},
    world::Ref,
};
use bevy_input::{keyboard::KeyCode, ButtonInput};
use bevy_math::{UVec2, Vec2};
use bevy_picking::{
    backend::PointerHits,
    pointer::{Location, PointerId, PointerLocation},
};
use bevy_ui::{px, Node, Overflow, UiPlugin, UiSystems, UiTargetCamera, UiTransform};
use bevy_ui_render::ui_material::MaterialNode;
use bevy_ui_widgets::graph::{
    EdgeFrom, EdgeTo, GraphCanvas, GraphCanvasPlugin, GraphEdge, GraphNode, GraphView, HoveredEdge,
};
use bevy_window::{PrimaryWindow, Window, WindowResolution};

use super::{
    add_graph_systems,
    backdrop::GraphBackdropMaterial,
    edges::{
        EdgeClassMaterial, EdgePathMaterial, EdgeStroke, EdgeStrokeNode, FeathersEdge,
        GraphEdgeDraw,
    },
    FeathersGraphCanvas, FeathersGraphNode, NoGraphDotGrid, GRAPH_OVERVIEW_ZOOM,
};
use crate::{dark_theme::create_dark_theme, theme::UiTheme, FeathersSystems};

const SIZE: UVec2 = UVec2::new(800, 600);

#[derive(Resource, Default)]
struct Reparents(usize);

/// Writes the overview makes: outlines, visibilities and card backgrounds changed.
#[derive(Resource, Default)]
struct OverviewWrites(usize);

fn count_overview_writes(
    q: Query<
        (),
        bevy_ecs::query::Or<(
            bevy_ecs::query::Changed<bevy_ui::Outline>,
            bevy_ecs::query::Changed<bevy_camera::visibility::Visibility>,
            bevy_ecs::query::Changed<crate::theme::ThemeBackgroundColor>,
        )>,
    >,
    mut writes: ResMut<OverviewWrites>,
) {
    writes.0 += q.iter().count();
}

/// Writes to edge draw nodes: their `Node` styles and transforms.
#[derive(Resource, Default)]
struct StrokeWrites(usize);

fn count_stroke_writes(
    q: Query<
        (),
        (
            bevy_ecs::query::With<EdgeStrokeNode>,
            bevy_ecs::query::Or<(
                bevy_ecs::query::Changed<Node>,
                bevy_ecs::query::Changed<UiTransform>,
            )>,
        ),
    >,
    mut writes: ResMut<StrokeWrites>,
) {
    writes.0 += q.iter().count();
}

fn count_reparents(
    q: Query<Ref<ChildOf>, bevy_ecs::query::With<EdgeStrokeNode>>,
    mut reparents: ResMut<Reparents>,
) {
    reparents.0 += q
        .iter()
        .filter(|child_of| child_of.is_changed() && !child_of.is_added())
        .count();
}

struct Fixture {
    app: App,
    camera: Entity,
}

impl Fixture {
    fn new() -> Self {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin::default(),
            bevy_transform::TransformPlugin,
            bevy_text::TextPlugin,
            UiPlugin,
            GraphCanvasPlugin,
        ))
        .init_asset::<bevy_image::Image>()
        .init_asset::<bevy_image::TextureAtlasLayout>()
        .init_asset::<EdgeClassMaterial>()
        .init_asset::<EdgePathMaterial>()
        .init_asset::<GraphBackdropMaterial>()
        .init_resource::<bevy_picking::hover::HoverMap>()
        .init_resource::<bevy_picking::events::PointerState>()
        .add_message::<bevy_picking::pointer::PointerInput>()
        .add_message::<PointerHits>()
        .init_resource::<bevy_time::Time<bevy_time::Real>>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<Reparents>()
        .init_resource::<StrokeWrites>()
        .init_resource::<OverviewWrites>()
        .insert_resource(UiTheme(create_dark_theme()))
        .configure_sets(PostUpdate, FeathersSystems.in_set(UiSystems::Content))
        .add_systems(
            Last,
            (count_reparents, count_stroke_writes, count_overview_writes),
        );
        add_graph_systems(&mut app);
        let world = app.world_mut();
        world.spawn((
            Window {
                resolution: WindowResolution::new(SIZE.x, SIZE.y),
                ..Default::default()
            },
            PrimaryWindow,
        ));
        let camera = world
            .spawn((
                Camera {
                    computed: ComputedCameraValues {
                        target_info: Some(RenderTargetInfo {
                            physical_size: SIZE,
                            scale_factor: 1.0,
                        }),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                RenderTarget::None { size: SIZE },
            ))
            .id();
        Self { app, camera }
    }

    fn canvas(&mut self, feathers: bool) -> Entity {
        let camera = self.camera;
        let mut canvas = self.app.world_mut().spawn((
            UiTargetCamera(camera),
            Node {
                width: px(SIZE.x as f32),
                height: px(SIZE.y as f32),
                ..Default::default()
            },
        ));
        if feathers {
            canvas.insert(FeathersGraphCanvas);
        } else {
            canvas.insert(GraphCanvas);
        }
        canvas.id()
    }

    fn node(&mut self, canvas: Entity, x: f32, y: f32) -> Entity {
        self.app
            .world_mut()
            .spawn((
                GraphNode { x, y },
                Node {
                    width: px(100.0),
                    height: px(40.0),
                    ..Default::default()
                },
                ChildOf(canvas),
            ))
            .id()
    }

    fn edge(&mut self, canvas: Entity, from: Entity, to: Entity) -> Entity {
        self.app
            .world_mut()
            .spawn((GraphEdge, EdgeFrom(from), EdgeTo(to), ChildOf(canvas)))
            .id()
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.app.update();
        }
    }

    fn stroke_node(&self, edge: Entity) -> Entity {
        let stroke = self.app.world().get::<EdgeStroke>(edge).unwrap();
        stroke.node()
    }

    fn draw(&self, canvas: Entity) -> &GraphEdgeDraw {
        self.app.world().get::<GraphEdgeDraw>(canvas).unwrap()
    }

    fn parent(&self, entity: Entity) -> Entity {
        self.app.world().get::<ChildOf>(entity).unwrap().parent()
    }
}

#[test]
fn strokes_spawn_in_their_container_without_reparenting() {
    let mut f = Fixture::new();
    let canvas = f.canvas(true);
    let mut nodes = Vec::new();
    for i in 0..6 {
        nodes.push(f.node(canvas, 220.0 * (i % 3) as f32, 120.0 * (i / 3) as f32));
    }
    let forward = f.edge(canvas, nodes[0], nodes[1]);
    let back = f.edge(canvas, nodes[2], nodes[0]);
    f.edge(canvas, nodes[3], nodes[4]);
    f.edge(canvas, nodes[4], nodes[5]);
    f.settle();
    assert_eq!(f.app.world().resource::<Reparents>().0, 0);
    let forward_node = f.stroke_node(forward);
    let back_node = f.stroke_node(back);
    assert_eq!(f.parent(forward_node), f.draw(canvas).container(0));
    assert_eq!(f.parent(back_node), f.draw(canvas).base_container());
}

#[test]
fn edges_wait_for_a_path_before_getting_a_stroke() {
    let mut f = Fixture::new();
    let canvas = f.canvas(true);
    let a = f.node(canvas, 0.0, 0.0);
    let b = f.node(canvas, 300.0, 0.0);
    let edge = f.edge(canvas, a, b);
    f.app.update();
    assert!(f.app.world().get::<EdgeStroke>(edge).is_none());
    f.settle();
    assert!(f.app.world().get::<EdgeStroke>(edge).is_some());
}

#[test]
fn edge_moved_to_another_canvas_takes_its_class_material() {
    let mut f = Fixture::new();
    let first = f.canvas(true);
    let second = f.canvas(true);
    let a = f.node(first, 0.0, 0.0);
    let b = f.node(first, 300.0, 0.0);
    let edge = f.edge(first, a, b);
    f.settle();
    let node = f.stroke_node(edge);
    let first_class = f.draw(first).class(0).id();
    assert_eq!(
        f.app
            .world()
            .get::<MaterialNode<EdgeClassMaterial>>(node)
            .unwrap()
            .id(),
        first_class
    );
    for entity in [a, b, edge] {
        f.app.world_mut().entity_mut(entity).insert(ChildOf(second));
    }
    f.settle();
    let node = f.stroke_node(edge);
    let second_class = f.draw(second).class(0).id();
    assert_ne!(first_class, second_class);
    assert_eq!(
        f.app
            .world()
            .get::<MaterialNode<EdgeClassMaterial>>(node)
            .unwrap()
            .id(),
        second_class
    );
    assert_eq!(f.parent(node), f.draw(second).container(0));
}

#[test]
fn edges_on_a_plain_canvas_are_left_alone() {
    let mut f = Fixture::new();
    let canvas = f.canvas(false);
    let a = f.node(canvas, 0.0, 0.0);
    let b = f.node(canvas, 300.0, 0.0);
    let edge = f.edge(canvas, a, b);
    f.settle();
    assert!(f.app.world().get::<FeathersEdge>(edge).is_none());
    assert!(f.app.world().get::<EdgeStroke>(edge).is_none());
}

#[test]
fn edge_leaving_for_a_plain_canvas_loses_its_stroke() {
    let mut f = Fixture::new();
    let feathers = f.canvas(true);
    let plain = f.canvas(false);
    let a = f.node(feathers, 0.0, 0.0);
    let b = f.node(feathers, 300.0, 0.0);
    let edge = f.edge(feathers, a, b);
    f.settle();
    let node = f.stroke_node(edge);
    for entity in [a, b, edge] {
        f.app.world_mut().entity_mut(entity).insert(ChildOf(plain));
    }
    f.settle();
    assert!(f.app.world().get::<EdgeStroke>(edge).is_none());
    assert!(f.app.world().get_entity(node).is_err());
}

#[test]
fn hovered_edge_material_is_announced_in_the_same_frame() {
    let mut f = Fixture::new();
    let canvas = f.canvas(true);
    let a = f.node(canvas, 0.0, 0.0);
    let b = f.node(canvas, 300.0, 0.0);
    let edge = f.edge(canvas, a, b);
    f.settle();
    f.app
        .world_mut()
        .entity_mut(canvas)
        .insert(HoveredEdge(Some(edge)));
    f.app.update();
    let node = f.stroke_node(edge);
    let material = f
        .app
        .world()
        .get::<MaterialNode<EdgePathMaterial>>(node)
        .expect("the hovered edge has its own material")
        .id();
    let messages = f
        .app
        .world()
        .resource::<Messages<AssetEvent<EdgePathMaterial>>>();
    let announced = messages
        .iter_current_update_messages()
        .any(|event| *event == AssetEvent::Added { id: material });
    assert!(
        announced,
        "the new material reaches the renderer this frame"
    );
}

#[test]
fn dot_grid_is_added_once_and_left_alone_after() {
    let mut f = Fixture::new();
    let canvas = f.canvas(true);
    f.settle();
    assert!(f
        .app
        .world()
        .get::<MaterialNode<GraphBackdropMaterial>>(canvas)
        .is_some());
    f.app
        .world_mut()
        .entity_mut(canvas)
        .remove::<MaterialNode<GraphBackdropMaterial>>();
    f.settle();
    assert!(f
        .app
        .world()
        .get::<MaterialNode<GraphBackdropMaterial>>(canvas)
        .is_none());
}

#[test]
fn canvas_opted_out_of_the_dot_grid_draws_none() {
    let mut f = Fixture::new();
    let canvas = f.canvas(true);
    f.app.world_mut().entity_mut(canvas).insert(NoGraphDotGrid);
    f.settle();
    assert!(f
        .app
        .world()
        .get::<MaterialNode<GraphBackdropMaterial>>(canvas)
        .is_none());
}

fn modified<A: bevy_asset::Asset>(f: &Fixture) -> usize {
    f.app
        .world()
        .resource::<Messages<AssetEvent<A>>>()
        .iter_current_update_messages()
        .filter(|event| matches!(event, AssetEvent::Modified { .. }))
        .count()
}

#[test]
fn a_zoom_step_writes_no_edge_material_and_no_draw_node() {
    let mut f = Fixture::new();
    let canvas = f.canvas(true);
    let a = f.node(canvas, 0.0, 0.0);
    let b = f.node(canvas, 300.0, 100.0);
    let c = f.node(canvas, 300.0, 300.0);
    let forward = f.edge(canvas, a, b);
    let back = f.edge(canvas, c, a);
    f.edge(canvas, b, c);
    f.settle();
    let paint = |f: &Fixture, edge| {
        let node = f.stroke_node(edge);
        let world = f.app.world();
        (
            world.get::<MaterialNode<EdgeClassMaterial>>(node).is_some(),
            world.get::<MaterialNode<EdgePathMaterial>>(node).is_some(),
        )
    };
    assert_eq!(paint(&f, forward), (true, false));
    assert_eq!(paint(&f, back), (false, true));
    f.app.world_mut().resource_mut::<StrokeWrites>().0 = 0;
    for step in 1..=60 {
        let zoom = 1.0 - 0.0155 * step as f32;
        *f.app.world_mut().get_mut::<GraphView>(canvas).unwrap() = GraphView {
            pan: Vec2::new(2.0 * step as f32, step as f32),
            zoom,
        };
        f.app.update();
        assert_eq!(modified::<EdgeClassMaterial>(&f), 0, "zoom {zoom}");
        assert_eq!(modified::<EdgePathMaterial>(&f), 0, "zoom {zoom}");
        assert_eq!(
            modified::<GraphBackdropMaterial>(&f),
            1,
            "the dot grid follows the view"
        );
    }
    assert_eq!(f.app.world().resource::<StrokeWrites>().0, 0);
}

/// The entities the UI picking backend hits under a pointer at `position`.
fn picked(f: &mut Fixture, pointer: Entity, position: Vec2) -> Vec<Entity> {
    f.app
        .world_mut()
        .entity_mut(pointer)
        .insert(PointerLocation::new(Location {
            target: NormalizedRenderTarget::None {
                width: SIZE.x,
                height: SIZE.y,
            },
            position,
        }));
    f.app.update();
    f.app
        .world()
        .resource::<Messages<PointerHits>>()
        .iter_current_update_messages()
        .flat_map(|hits| hits.picks.iter().map(|(entity, _)| *entity))
        .collect()
}

#[test]
fn zoomed_cards_are_picked_where_they_show_and_clipped_at_the_canvas_edge() {
    let mut f = Fixture::new();
    let canvas = f.canvas(true);
    {
        let mut node = f.app.world_mut().get_mut::<Node>(canvas).unwrap();
        node.width = px(400.0);
        node.height = px(300.0);
        node.overflow = Overflow::clip();
    }
    let card = f.node(canvas, 440.0, 100.0);
    f.app.world_mut().entity_mut(canvas).insert(GraphView {
        pan: Vec2::new(160.0, 0.0),
        zoom: 0.5,
    });
    f.settle();
    let world = f.app.world_mut();
    let nodes: Vec<Entity> = world
        .query_filtered::<Entity, bevy_ecs::query::With<Node>>()
        .iter(world)
        .collect();
    for node in nodes {
        world.entity_mut(node).insert(InheritedVisibility::VISIBLE);
    }
    world.init_resource::<bevy_picking::pointer::PointerMap>();
    let pointer = f.app.world_mut().spawn(PointerId::Mouse).id();
    assert!(picked(&mut f, pointer, Vec2::new(390.0, 60.0)).contains(&card));
    assert!(
        !picked(&mut f, pointer, Vec2::new(420.0, 60.0)).contains(&card),
        "the part past the canvas edge is clipped"
    );
    assert!(
        !picked(&mut f, pointer, Vec2::new(390.0, 80.0)).contains(&card),
        "the card is half as tall on screen"
    );
    assert!(!picked(&mut f, pointer, Vec2::new(370.0, 60.0)).contains(&card));
}

/// Reads and clears the overview writes counted in the last update.
fn overview_writes(f: &mut Fixture) -> usize {
    core::mem::take(&mut f.app.world_mut().resource_mut::<OverviewWrites>().0)
}

#[test]
fn the_overview_writes_only_when_the_zoom_crosses_a_level() {
    use bevy_camera::visibility::Visibility;
    use bevy_text::TextSpan;
    use bevy_ui::{widget::Text, Outline};

    let mut f = Fixture::new();
    let canvas = f.canvas(true);
    let mut cards = Vec::new();
    let mut titles = Vec::new();
    for i in 0..3 {
        let title = f
            .app
            .world_mut()
            .spawn((Node::default(), TextSpan::default()))
            .id();
        let card = f
            .app
            .world_mut()
            .spawn((
                FeathersGraphNode,
                GraphNode {
                    x: 220.0 * i as f32,
                    y: 0.0,
                },
                Node {
                    width: px(100.0),
                    height: px(40.0),
                    ..Default::default()
                },
                crate::theme::ThemeBackgroundColor(crate::tokens::GRAPH_NODE_BG),
                crate::theme::ThemeBorderColor(crate::tokens::GRAPH_NODE_BORDER),
                crate::theme::InheritableThemeTextColor(crate::tokens::GRAPH_NODE_TEXT),
                bevy_picking::hover::Hovered::default(),
                ChildOf(canvas),
            ))
            .add_child(title)
            .id();
        cards.push(card);
        titles.push(title);
    }
    let label = f.edge(canvas, cards[0], cards[1]);
    f.app
        .world_mut()
        .entity_mut(label)
        .insert(Text::new("label"));
    f.settle();
    overview_writes(&mut f);
    let zoom_to = |f: &mut Fixture, zoom: f32| {
        f.app.world_mut().get_mut::<GraphView>(canvas).unwrap().zoom = zoom;
        f.app.update();
        overview_writes(f)
    };
    for zoom in [0.9, 0.7, 0.5, GRAPH_OVERVIEW_ZOOM + 0.01] {
        assert_eq!(zoom_to(&mut f, zoom), 0, "above the overview at {zoom}");
    }
    assert!(zoom_to(&mut f, 0.3) > 0, "crossing in writes once");
    let visibility = |f: &Fixture, entity| *f.app.world().get::<Visibility>(entity).unwrap();
    for &title in &titles {
        assert_eq!(visibility(&f, title), Visibility::Hidden);
    }
    assert_eq!(visibility(&f, label), Visibility::Hidden);
    let width = |f: &Fixture, card| f.app.world().get::<Outline>(card).map(|o| o.width);
    assert!(width(&f, cards[0]).is_some());
    for zoom in [0.3, 0.25, 0.2, 0.18] {
        assert_eq!(zoom_to(&mut f, zoom), 0, "within the first level at {zoom}");
    }
    let first = width(&f, cards[0]);
    assert_eq!(
        zoom_to(&mut f, 0.15),
        cards.len(),
        "a deeper level rewrites only outlines"
    );
    assert_ne!(width(&f, cards[0]), first);
    assert_eq!(zoom_to(&mut f, 0.15), 0);
    assert!(zoom_to(&mut f, 0.6) > 0, "crossing out writes once");
    assert_eq!(zoom_to(&mut f, 0.8), 0);
    for &title in &titles {
        assert_eq!(visibility(&f, title), Visibility::Inherited);
    }
    assert_eq!(visibility(&f, label), Visibility::Inherited);
    assert!(width(&f, cards[0]).is_none());
}

#[test]
fn a_selected_card_is_outlined_until_the_selection_moves() {
    use bevy_ui::Outline;
    use bevy_ui_widgets::graph::GraphSelected;

    let mut f = Fixture::new();
    let canvas = f.canvas(true);
    let mut cards = Vec::new();
    for i in 0..2 {
        let card = f
            .app
            .world_mut()
            .spawn((
                FeathersGraphNode,
                GraphNode {
                    x: 220.0 * i as f32,
                    y: 0.0,
                },
                Node {
                    width: px(100.0),
                    height: px(40.0),
                    ..Default::default()
                },
                crate::theme::ThemeBackgroundColor(crate::tokens::GRAPH_NODE_BG),
                crate::theme::ThemeBorderColor(crate::tokens::GRAPH_NODE_BORDER),
                crate::theme::InheritableThemeTextColor(crate::tokens::GRAPH_NODE_TEXT),
                bevy_picking::hover::Hovered::default(),
                ChildOf(canvas),
            ))
            .id();
        cards.push(card);
    }
    f.settle();
    let outlined = |f: &Fixture, card| f.app.world().get::<Outline>(card).is_some();
    assert!(!outlined(&f, cards[0]));

    f.app
        .world_mut()
        .entity_mut(canvas)
        .insert(GraphSelected { node: cards[0] });
    f.settle();
    assert!(outlined(&f, cards[0]));
    assert!(!outlined(&f, cards[1]));

    f.app
        .world_mut()
        .entity_mut(canvas)
        .insert(GraphSelected { node: cards[1] });
    f.settle();
    assert!(!outlined(&f, cards[0]));
    assert!(outlined(&f, cards[1]));
}
