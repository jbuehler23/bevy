use core::time::Duration;

use bevy_app::{App, Last, TaskPoolPlugin};
use bevy_asset::{AssetApp, AssetPlugin};
use bevy_camera::visibility::Visibility;
use bevy_camera::{
    Camera, ComputedCameraValues, NormalizedRenderTarget, RenderTarget, RenderTargetInfo,
};
use bevy_ecs::{
    entity::Entity,
    hierarchy::{ChildOf, Children},
    observer::On,
    query::Changed,
    resource::Resource,
    system::{Query, ResMut},
};
use bevy_input::{
    keyboard::{Key, KeyCode, KeyboardInput},
    mouse::MouseScrollUnit,
    touch::TouchPhase,
    ButtonInput, ButtonState,
};
use bevy_input_focus::FocusedInput;
use bevy_math::{Rect, UVec2, Vec2};
use bevy_picking::{
    backend::HitData,
    events::{
        Pointer, PointerClick, PointerDrag, PointerDragEnd, PointerDragStart, PointerMove,
        PointerOut, PointerScroll,
    },
    hover::Hovered,
    pointer::{Location, PointerButton, PointerId},
};
use bevy_ui::{
    percent, px, ComputedNode, FlexWrap, Node, PositionType, UiGlobalTransform, UiPlugin,
    UiTargetCamera, UiTransform, Val2,
};
use bevy_window::{PrimaryWindow, Window, WindowResolution};

use super::{canvas::GraphCanvasState, *};
use crate::Activate;

const SIZE: UVec2 = UVec2::new(800, 600);
const CARD: Vec2 = Vec2::new(100.0, 40.0);

#[derive(Resource, Default)]
struct PathChanges(usize);

/// Changes to layout inputs and outputs: `Node` styles anywhere, and card sizes.
#[derive(Resource, Default)]
struct LayoutChanges {
    styles: usize,
    sizes: usize,
}

#[derive(Resource, Default)]
struct Activated(Vec<Entity>);

fn count_path_changes(q: Query<(), Changed<EdgePath>>, mut changes: ResMut<PathChanges>) {
    changes.0 += q.iter().count();
}

fn count_layout_changes(
    q_style: Query<(), Changed<Node>>,
    q_size: Query<(), (bevy_ecs::query::With<GraphNode>, Changed<ComputedNode>)>,
    mut changes: ResMut<LayoutChanges>,
) {
    changes.styles += q_style.iter().count();
    changes.sizes += q_size.iter().count();
}

struct Fixture {
    app: App,
    canvas: Entity,
    window: Entity,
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
        .init_resource::<bevy_picking::hover::HoverMap>()
        .init_resource::<bevy_picking::events::PointerState>()
        .add_message::<bevy_picking::pointer::PointerInput>()
        .add_message::<bevy_picking::backend::PointerHits>()
        .init_resource::<bevy_time::Time<bevy_time::Real>>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<PathChanges>()
        .init_resource::<LayoutChanges>()
        .init_resource::<Activated>()
        .add_systems(Last, (count_path_changes, count_layout_changes))
        .add_observer(|activate: On<Activate>, mut activated: ResMut<Activated>| {
            activated.0.push(activate.entity);
        });
        let world = app.world_mut();
        let window = world
            .spawn((
                Window {
                    resolution: WindowResolution::new(SIZE.x, SIZE.y),
                    ..Default::default()
                },
                PrimaryWindow,
            ))
            .id();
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
        let canvas = world
            .spawn((
                UiTargetCamera(camera),
                GraphCanvas,
                Node {
                    width: px(SIZE.x as f32),
                    height: px(SIZE.y as f32),
                    ..Default::default()
                },
            ))
            .id();
        Self {
            app,
            canvas,
            window,
            camera,
        }
    }

    fn node(&mut self, x: f32, y: f32) -> Entity {
        let canvas = self.canvas;
        self.app
            .world_mut()
            .spawn((
                GraphNode { x, y },
                Node {
                    width: px(CARD.x),
                    height: px(CARD.y),
                    ..Default::default()
                },
                ChildOf(canvas),
            ))
            .id()
    }

    fn edge(&mut self, from: Entity, to: Entity) -> Entity {
        let canvas = self.canvas;
        self.app
            .world_mut()
            .spawn((GraphEdge, EdgeFrom(from), EdgeTo(to), ChildOf(canvas)))
            .id()
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.app.update();
        }
        self.app.world_mut().resource_mut::<PathChanges>().0 = 0;
    }

    fn changes_after_update(&mut self) -> usize {
        self.app.world_mut().resource_mut::<PathChanges>().0 = 0;
        self.app.update();
        self.app.world().resource::<PathChanges>().0
    }

    /// Updates once and returns how many `Node` styles and card sizes changed.
    fn layout_changes_after_update(&mut self) -> (usize, usize) {
        *self.app.world_mut().resource_mut::<LayoutChanges>() = LayoutChanges::default();
        self.app.update();
        let changes = self.app.world().resource::<LayoutChanges>();
        (changes.styles, changes.sizes)
    }

    /// The rectangle a UI node covers on screen, from its layout size and global transform.
    fn screen_rect(&self, entity: Entity) -> Rect {
        let world = self.app.world();
        let computed = world.get::<ComputedNode>(entity).unwrap();
        let transform = world.get::<UiGlobalTransform>(entity).unwrap();
        let half = computed.size() / 2.0;
        Rect::from_corners(
            transform.transform_point2(-half),
            transform.transform_point2(half),
        )
    }

    /// Sets the camera's scale factor, keeping the window's size in logical pixels.
    fn set_scale_factor(&mut self, scale: f32) {
        let camera = self.camera;
        let mut camera = self.app.world_mut().get_mut::<Camera>(camera).unwrap();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: (SIZE.as_vec2() * scale).as_uvec2(),
            scale_factor: scale,
        });
    }

    fn view(&self) -> GraphView {
        *self.app.world().get::<GraphView>(self.canvas).unwrap()
    }

    fn set_view(&mut self, view: GraphView) {
        let canvas = self.canvas;
        *self.app.world_mut().get_mut::<GraphView>(canvas).unwrap() = view;
    }

    fn path(&self, edge: Entity) -> EdgePath {
        self.app.world().get::<EdgePath>(edge).unwrap().clone()
    }

    fn position(&self, node: Entity) -> Vec2 {
        self.app.world().get::<GraphNode>(node).unwrap().position()
    }

    fn layers(&self) -> GraphCanvasLayers {
        *self
            .app
            .world()
            .get::<GraphCanvasLayers>(self.canvas)
            .unwrap()
    }

    fn selected(&self) -> Option<Entity> {
        self.app
            .world()
            .get::<GraphSelected>(self.canvas)
            .map(|s| s.node)
    }

    fn keys(&mut self) -> bevy_ecs::world::Mut<'_, ButtonInput<KeyCode>> {
        self.app.world_mut().resource_mut::<ButtonInput<KeyCode>>()
    }
}

fn pointer(position: Vec2) -> Pointer {
    Pointer::new(
        PointerId::Mouse,
        Location {
            target: NormalizedRenderTarget::None {
                width: SIZE.x,
                height: SIZE.y,
            },
            position,
        },
    )
}

fn hit() -> HitData {
    HitData::new(Entity::PLACEHOLDER, 0.0, None, None)
}

fn drag(f: &mut Fixture, target: Entity, button: PointerButton, from: Vec2, distance: Vec2) {
    let world = f.app.world_mut();
    world.trigger(PointerDragStart {
        entity: target,
        pointer: pointer(from),
        button,
        hit: hit(),
    });
    world.trigger(PointerDrag {
        entity: target,
        pointer: pointer(from + distance),
        button,
        distance,
        delta: distance,
    });
    world.flush();
}

fn release(f: &mut Fixture, target: Entity, button: PointerButton, at: Vec2, distance: Vec2) {
    let world = f.app.world_mut();
    world.trigger(PointerClick {
        entity: target,
        pointer: pointer(at),
        button,
        hit: hit(),
        duration: Duration::ZERO,
        count: 1,
    });
    world.trigger(PointerDragEnd {
        entity: target,
        pointer: pointer(at),
        button,
        distance,
    });
    world.flush();
}

fn click(f: &mut Fixture, target: Entity, at: Vec2) {
    let world = f.app.world_mut();
    world.trigger(PointerClick {
        entity: target,
        pointer: pointer(at),
        button: PointerButton::Primary,
        hit: hit(),
        duration: Duration::ZERO,
        count: 1,
    });
    world.flush();
}

fn assert_near(a: Vec2, b: Vec2) {
    assert!(a.distance(b) < 1e-3, "{a} != {b}");
}

#[test]
fn zoom_about_keeps_the_point_under_the_cursor() {
    let view = GraphView {
        pan: Vec2::new(30.0, -20.0),
        zoom: 0.3,
    };
    let cursor = Vec2::new(250.0, 140.0);
    let content = (cursor - view.pan) / view.zoom;
    let zoomed = zoom_about(view, cursor, 0.8, &GraphZoomLimits::default());
    assert_eq!(zoomed.zoom, 0.8);
    assert_near(zoomed.pan + content * zoomed.zoom, cursor);
}

#[test]
fn zoom_about_clamps_to_the_zoom_range() {
    let view = GraphView::default();
    let limits = GraphZoomLimits::default();
    assert_eq!(zoom_about(view, Vec2::ZERO, 10.0, &limits).zoom, MAX_ZOOM);
    assert_eq!(zoom_about(view, Vec2::ZERO, 0.001, &limits).zoom, MIN_ZOOM);
    let wider = GraphZoomLimits { max: 2.0, ..limits };
    assert_eq!(zoom_about(view, Vec2::ZERO, 10.0, &wider).zoom, 2.0);
}

fn fit(bounds: Rect, panel: Vec2, flow: GraphFlow) -> GraphView {
    fit_to_content(
        bounds,
        panel,
        FIT_PADDING,
        &GraphZoomLimits::default(),
        flow,
    )
}

#[test]
fn fit_to_content_frames_and_centers_bounds() {
    let view = fit(
        Rect::new(0.0, 0.0, 840.0, 100.0),
        Vec2::new(500.0, 400.0),
        GraphFlow::LeftToRight,
    );
    assert_eq!(view.zoom, 420.0 / 840.0);
    assert_near(
        view.pan + view.zoom * Vec2::new(420.0, 50.0),
        Vec2::new(250.0, 200.0),
    );

    let point = fit(
        Rect::new(10.0, 10.0, 10.0, 10.0),
        Vec2::splat(300.0),
        GraphFlow::LeftToRight,
    );
    assert_eq!(point.zoom, 1.0);
}

#[test]
fn content_too_large_for_the_fit_floor_shows_its_start_along_the_flow() {
    let panel = Vec2::new(500.0, 400.0);
    let wide = Rect::new(-100.0, 50.0, 1e5, 250.0);
    let tall = Rect::new(30.0, -60.0, 230.0, 1e5);
    let start = FIT_PADDING;
    let screen = |view: GraphView, point: Vec2| view.pan + view.zoom * point;
    for (flow, bounds, along_start, along_end) in [
        (GraphFlow::LeftToRight, wide, Some(start), None),
        (GraphFlow::RightToLeft, wide, None, Some(panel.x - start)),
        (GraphFlow::TopToBottom, tall, Some(start), None),
        (GraphFlow::BottomToTop, tall, None, Some(panel.y - start)),
    ] {
        let view = fit(bounds, panel, flow);
        assert_eq!(view.zoom, FIT_FLOOR, "{flow:?}");
        let min = screen(view, bounds.min);
        let max = screen(view, bounds.max);
        let horizontal = matches!(flow, GraphFlow::LeftToRight | GraphFlow::RightToLeft);
        let (along_min, along_max, across) = if horizontal {
            (min.x, max.x, (min.y + max.y) / 2.0 - panel.y / 2.0)
        } else {
            (min.y, max.y, (min.x + max.x) / 2.0 - panel.x / 2.0)
        };
        if let Some(start) = along_start {
            assert!(
                (along_min - start).abs() < 1e-2,
                "{flow:?} starts at the start"
            );
        }
        if let Some(end) = along_end {
            assert!((along_max - end).abs() < 1e-2, "{flow:?} starts at the end");
        }
        assert!(across.abs() < 1e-2, "{flow:?} is centered across the flow");
    }

    let wide_but_short_flow = fit(wide, panel, GraphFlow::TopToBottom);
    assert_eq!(wide_but_short_flow.zoom, FIT_FLOOR);
    assert_near(screen(wide_but_short_flow, wide.center()), panel / 2.0);

    let limits = GraphZoomLimits {
        fit_floor: 0.0,
        ..Default::default()
    };
    let lowest = fit_to_content(wide, panel, FIT_PADDING, &limits, GraphFlow::LeftToRight);
    assert_eq!(
        lowest.zoom, MIN_ZOOM,
        "without a floor the fit stops at the minimum"
    );
}

#[test]
fn a_canvas_with_a_higher_maximum_zooms_past_one() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let canvas = f.canvas;
    f.app
        .world_mut()
        .entity_mut(canvas)
        .insert(GraphZoomLimits {
            max: 2.0,
            ..Default::default()
        });
    f.settle();
    f.set_view(GraphView {
        pan: Vec2::ZERO,
        zoom: 1.8,
    });
    f.app.update();
    assert_eq!(f.view().zoom, 1.8);
    assert_near(f.screen_rect(a).size(), CARD * 1.8);
    f.set_view(GraphView {
        pan: Vec2::ZERO,
        zoom: 3.0,
    });
    f.app.update();
    assert_eq!(f.view().zoom, 2.0);
    let cursor = Vec2::new(100.0, 100.0);
    f.set_view(GraphView {
        pan: Vec2::ZERO,
        zoom: 1.5,
    });
    f.app.world_mut().trigger(PointerScroll {
        entity: canvas,
        pointer: pointer(cursor),
        unit: MouseScrollUnit::Line,
        x: 0.0,
        y: 1.0,
        hit: hit(),
        phase: TouchPhase::Moved,
    });
    assert!((f.view().zoom - 1.5 * ZOOM_WHEEL_BASE).abs() < 1e-5);
}

#[test]
fn cards_and_pan_land_on_whole_physical_pixels() {
    for scale in [1.0, 1.5, 2.0] {
        let mut f = Fixture::new();
        f.set_scale_factor(scale);
        let a = f.node(123.4, 20.3);
        let b = f.node(-61.7, 300.45);
        f.settle();
        f.set_view(GraphView {
            pan: Vec2::new(10.37, -4.81),
            zoom: 1.0,
        });
        f.app.update();
        for card in [a, b] {
            let min = f.screen_rect(card).min;
            assert_near(min, min.round());
        }
        f.set_view(GraphView {
            pan: Vec2::new(10.37, -4.81),
            zoom: 0.37,
        });
        f.app.update();
        let content = f.layers().content();
        let origin = f
            .app
            .world()
            .get::<UiGlobalTransform>(content)
            .unwrap()
            .translation;
        assert_near(origin, origin.round());
        assert_eq!(
            f.position(a),
            Vec2::new(123.4, 20.3),
            "positions stay unrounded"
        );
    }
}

#[test]
fn dragging_by_fractions_never_drifts() {
    let mut f = Fixture::new();
    let a = f.node(100.0, 100.0);
    f.settle();
    f.set_view(GraphView {
        pan: Vec2::ZERO,
        zoom: 0.7,
    });
    f.app.update();
    let start = Vec2::new(80.0, 80.0);
    let world = f.app.world_mut();
    world.trigger(PointerDragStart {
        entity: a,
        pointer: pointer(start),
        button: PointerButton::Primary,
        hit: hit(),
    });
    let mut distance = Vec2::ZERO;
    for _ in 0..50 {
        distance += Vec2::new(0.33, -0.27);
        world.trigger(PointerDrag {
            entity: a,
            pointer: pointer(start + distance),
            button: PointerButton::Primary,
            distance,
            delta: Vec2::new(0.33, -0.27),
        });
    }
    world.flush();
    f.app.update();
    assert_near(f.position(a), Vec2::new(100.0, 100.0) + distance / 0.7);
    let translation = f.app.world().get::<UiTransform>(a).unwrap().translation;
    let expected = (Vec2::new(100.0, 100.0) + distance / 0.7).round();
    assert_eq!(translation, Val2::px(expected.x, expected.y));
}

#[test]
fn a_replaced_card_transform_gets_its_translation_back() {
    let mut f = Fixture::new();
    let a = f.node(140.0, 60.0);
    f.settle();
    let turn = bevy_math::Rot2::degrees(10.0);
    f.app
        .world_mut()
        .entity_mut(a)
        .insert(UiTransform::from_rotation(turn));
    f.app.update();
    let transform = *f.app.world().get::<UiTransform>(a).unwrap();
    assert_eq!(transform.translation, Val2::px(140.0, 60.0));
    assert_eq!(transform.rotation, turn);
    f.app.world_mut().get_mut::<Node>(a).unwrap().left = px(5.0);
    f.app.update();
    assert_eq!(f.app.world().get::<Node>(a).unwrap().left, percent(50));
}

#[test]
fn the_canvas_clips_and_adds_nothing_to_a_scroll_container() {
    let mut f = Fixture::new();
    let camera = f.camera;
    let world = f.app.world_mut();
    let scroller = world
        .spawn((
            UiTargetCamera(camera),
            Node {
                width: px(500.0),
                height: px(400.0),
                overflow: bevy_ui::Overflow::scroll(),
                ..Default::default()
            },
        ))
        .id();
    let canvas = world
        .spawn((
            GraphCanvas,
            Node {
                width: px(400.0),
                height: px(300.0),
                ..Default::default()
            },
            ChildOf(scroller),
        ))
        .id();
    world.spawn((
        GraphNode { x: 900.0, y: 700.0 },
        Node {
            width: px(CARD.x),
            height: px(CARD.y),
            ..Default::default()
        },
        ChildOf(canvas),
    ));
    f.settle();
    let world = f.app.world();
    assert_eq!(
        world.get::<Node>(canvas).unwrap().overflow,
        bevy_ui::Overflow::clip()
    );
    let content = world.get::<ComputedNode>(scroller).unwrap().content_size;
    assert!(
        content.cmple(Vec2::new(400.0, 300.0)).all(),
        "scrollable size {content}"
    );
}

#[test]
fn fit_frames_scaled_cards_inside_the_padding() {
    let mut f = Fixture::new();
    let nodes = [f.node(0.0, 0.0), f.node(1500.0, 0.0), f.node(700.0, 1100.0)];
    let canvas = f.canvas;
    f.app.world_mut().entity_mut(canvas).insert(GraphAutoFit);
    f.settle();
    f.app.update();
    let view = f.view();
    assert!(view.zoom < 1.0);
    let framed = nodes
        .iter()
        .map(|&node| f.screen_rect(node))
        .reduce(|a, b| a.union(b))
        .unwrap();
    let panel = SIZE.as_vec2();
    assert!(framed.min.cmpge(Vec2::splat(FIT_PADDING - 0.5)).all());
    assert!(framed.max.cmple(panel - FIT_PADDING + 0.5).all());
    assert!(
        framed.center().distance(panel / 2.0) <= 0.75,
        "centered to the pixel"
    );
    let filled = framed.size().cmpge(panel - 2.0 * FIT_PADDING - 0.01);
    assert!(filled.any(), "one axis fills the panel");
    assert_near(f.screen_rect(nodes[1]).size(), CARD * view.zoom);
}

#[test]
fn canvas_moves_nodes_and_edges_into_its_layers() {
    let mut f = Fixture::new();
    let a = f.node(10.0, 20.0);
    let b = f.node(300.0, 20.0);
    let label = f.edge(a, b);
    f.app.world_mut().entity_mut(label).insert(Node::default());
    let plain = f.edge(a, b);
    f.settle();
    let layers = f.layers();
    let world = f.app.world();
    assert_eq!(world.get::<ChildOf>(a).unwrap().parent(), layers.content());
    assert_eq!(
        world.get::<ChildOf>(label).unwrap().parent(),
        layers.edges()
    );
    assert_eq!(
        world.get::<ChildOf>(plain).unwrap().parent(),
        layers.edges()
    );
    for entity in [a, b, label, plain] {
        assert_eq!(
            world.get::<InGraphCanvas>(entity).unwrap().canvas(),
            f.canvas
        );
    }
    assert_eq!(
        world.get::<Children>(f.canvas).unwrap()[0],
        layers.content()
    );
    assert_eq!(
        &world.get::<Children>(layers.content()).unwrap()[..2],
        &[layers.underlay(), layers.edges()]
    );
    let node = world.get::<Node>(a).unwrap();
    assert_eq!(node.position_type, PositionType::Absolute);
    assert_eq!((node.left, node.top), (percent(50), percent(50)));
    assert_eq!(
        world.get::<UiTransform>(a).unwrap().translation,
        Val2::px(10.0, 20.0)
    );
    assert_eq!(f.screen_rect(a).min, Vec2::new(10.0, 20.0));

    let label_node = world.get::<Node>(label).unwrap();
    let point = f.path(label).label_point().unwrap();
    assert_eq!(
        (label_node.left, label_node.top),
        (px(point.x), px(point.y))
    );
    assert_eq!(
        world.get::<UiTransform>(label).unwrap().translation,
        Val2::percent(-50, -50)
    );
}

#[test]
fn zoom_scales_the_content_about_its_origin() {
    let mut f = Fixture::new();
    let a = f.node(100.0, 40.0);
    let b = f.node(-60.0, 300.0);
    f.settle();
    let view = GraphView {
        pan: Vec2::new(30.0, 20.0),
        zoom: 0.5,
    };
    f.set_view(view);
    f.app.update();
    for (node, position) in [(a, Vec2::new(100.0, 40.0)), (b, Vec2::new(-60.0, 300.0))] {
        let rect = f.screen_rect(node);
        assert_near(rect.min, view.pan + view.zoom * position);
        assert_near(rect.max, view.pan + view.zoom * (position + CARD));
        let computed = f.app.world().get::<ComputedNode>(node).unwrap();
        assert_eq!(
            computed.size(),
            CARD,
            "the card's layout size does not change"
        );
    }
}

#[test]
fn card_size_depends_on_neither_its_position_nor_the_canvas_width() {
    let mut f = Fixture::new();
    let canvas = f.canvas;
    let wrapping_card = |f: &mut Fixture, x: f32| {
        f.app
            .world_mut()
            .spawn((
                GraphNode { x, y: 0.0 },
                Node {
                    flex_wrap: FlexWrap::Wrap,
                    ..Default::default()
                },
                ChildOf(canvas),
                bevy_ecs::children![
                    Node {
                        width: px(150.0),
                        height: px(20.0),
                        ..Default::default()
                    },
                    Node {
                        width: px(150.0),
                        height: px(20.0),
                        ..Default::default()
                    },
                ],
            ))
            .id()
    };
    let left = wrapping_card(&mut f, 10.0);
    let right = wrapping_card(&mut f, SIZE.x as f32 - 40.0);
    f.settle();
    let size = |f: &Fixture, card: Entity| f.app.world().get::<ComputedNode>(card).unwrap().size();
    assert_eq!(size(&f, left), Vec2::new(300.0, 20.0));
    assert_eq!(size(&f, right), Vec2::new(300.0, 20.0));

    f.app.world_mut().get_mut::<GraphNode>(left).unwrap().x = 5000.0;
    f.app.world_mut().get_mut::<Node>(canvas).unwrap().width = px(120.0);
    f.settle();
    assert_eq!(size(&f, left), Vec2::new(300.0, 20.0));
    assert_eq!(size(&f, right), Vec2::new(300.0, 20.0));
}

#[test]
fn pan_moves_the_content_parent_and_recomputes_no_edge() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 100.0);
    let c = f.node(300.0, 300.0);
    f.edge(a, b);
    f.edge(a, c);
    f.edge(b, c);
    f.settle();
    let translation_before = f.app.world().get::<UiTransform>(a).unwrap().translation;
    f.set_view(GraphView {
        pan: Vec2::new(70.0, -30.0),
        zoom: 1.0,
    });
    assert_eq!(f.changes_after_update(), 0);
    assert_eq!(f.changes_after_update(), 0);
    let content = f.layers().content();
    let world = f.app.world();
    assert_eq!(
        *world.get::<UiTransform>(content).unwrap(),
        UiTransform {
            translation: Val2::px(70.0, -30.0),
            ..UiTransform::IDENTITY
        }
    );
    assert_eq!(
        world.get::<UiTransform>(a).unwrap().translation,
        translation_before
    );
}

#[test]
fn zoom_recomputes_no_edge_or_layout_and_a_drag_only_the_dragged_nodes() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 100.0);
    let c = f.node(300.0, 300.0);
    let d = f.node(600.0, 200.0);
    f.edge(a, b);
    f.edge(a, b);
    f.edge(b, c);
    f.edge(c, d);
    f.edge(b, d);
    f.settle();

    let content = f.layers().content();
    let before = f.screen_rect(d);
    for step in 1..=60 {
        let zoom = 1.0 - 0.015 * step as f32;
        f.set_view(GraphView {
            pan: Vec2::new(3.0 * step as f32, 0.0),
            zoom,
        });
        assert_eq!(f.layout_changes_after_update(), (0, 0), "zoom {zoom}");
        assert_eq!(f.app.world().resource::<PathChanges>().0, 0, "zoom {zoom}");
        assert_eq!(
            f.app.world().get::<UiTransform>(content).unwrap().scale,
            Vec2::splat(zoom)
        );
    }
    assert_ne!(f.screen_rect(d), before, "the cards moved on screen");

    f.app.world_mut().get_mut::<GraphNode>(a).unwrap().x = 12.0;
    assert_eq!(f.changes_after_update(), 2);
    assert_eq!(f.changes_after_update(), 0);

    f.app.world_mut().get_mut::<GraphNode>(d).unwrap().y = 260.0;
    assert_eq!(f.changes_after_update(), 2);
}

#[test]
fn card_size_change_recomputes_its_edges() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 100.0);
    let c = f.node(300.0, 300.0);
    f.edge(a, b);
    f.edge(b, c);
    f.settle();
    f.app.world_mut().get_mut::<Node>(c).unwrap().height = px(80.0);
    f.app.update();
    assert_eq!(f.changes_after_update(), 1);
}

#[test]
fn edge_paths_live_in_content_space() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 100.0);
    let edge = f.edge(a, b);
    f.settle();
    assert_eq!(
        f.path(edge).tips(),
        [Vec2::new(100.0, 20.0), Vec2::new(300.0, 120.0)]
    );
    f.set_view(GraphView {
        pan: Vec2::new(40.0, 40.0),
        zoom: 0.5,
    });
    f.app.update();
    assert_eq!(
        f.path(edge).tips(),
        [Vec2::new(100.0, 20.0), Vec2::new(300.0, 120.0)]
    );
}

#[test]
fn parallel_edges_get_their_own_lanes() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    let first = f.edge(a, b);
    let second = f.edge(a, b);
    f.settle();
    let mut starts = [f.path(first).tips()[0].y, f.path(second).tips()[0].y];
    starts.sort_by(f32::total_cmp);
    assert_eq!(starts, [16.0, 24.0]);
    f.app.world_mut().despawn(second);
    f.app.update();
    assert_eq!(f.path(first).tips()[0], Vec2::new(100.0, 20.0));
}

#[test]
fn edges_despawn_with_their_nodes() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    let edge = f.edge(a, b);
    f.settle();
    f.app.world_mut().despawn(b);
    f.app.update();
    assert!(f.app.world().get_entity(edge).is_err());
}

#[test]
fn left_drag_moves_a_node_by_the_delta_over_zoom() {
    let mut f = Fixture::new();
    let a = f.node(100.0, 100.0);
    f.settle();
    f.set_view(GraphView {
        pan: Vec2::ZERO,
        zoom: 0.5,
    });
    f.app.update();
    drag(
        &mut f,
        a,
        PointerButton::Primary,
        Vec2::new(60.0, 60.0),
        Vec2::new(60.6, -30.2),
    );
    assert_near(f.position(a), Vec2::new(221.2, 39.6));
    release(
        &mut f,
        a,
        PointerButton::Primary,
        Vec2::new(120.6, 29.8),
        Vec2::new(60.6, -30.2),
    );
    assert_eq!(f.selected(), Some(a));
    f.app.update();
    assert_near(f.position(a), Vec2::new(221.2, 39.6));
    assert_near(f.screen_rect(a).min, 0.5 * Vec2::new(221.2, 39.6).round());
}

#[test]
fn middle_drag_pans_from_where_it_began() {
    let mut f = Fixture::new();
    let a = f.node(100.0, 100.0);
    f.settle();
    f.set_view(GraphView {
        pan: Vec2::new(10.0, 10.0),
        zoom: 1.0,
    });
    let canvas = f.canvas;
    drag(
        &mut f,
        canvas,
        PointerButton::Middle,
        Vec2::new(400.0, 300.0),
        Vec2::new(60.0, 40.0),
    );
    assert_eq!(f.view().pan, Vec2::new(70.0, 50.0));
    drag(
        &mut f,
        a,
        PointerButton::Middle,
        Vec2::new(150.0, 120.0),
        Vec2::new(-20.0, 5.0),
    );
    assert_eq!(f.view().pan, Vec2::new(50.0, 55.0));
    assert_eq!(f.position(a), Vec2::new(100.0, 100.0));
}

#[test]
fn space_hands_a_node_drag_to_the_pan() {
    let mut f = Fixture::new();
    let a = f.node(100.0, 100.0);
    f.settle();
    f.keys().press(KeyCode::Space);
    drag(
        &mut f,
        a,
        PointerButton::Primary,
        Vec2::new(120.0, 110.0),
        Vec2::new(50.0, 30.0),
    );
    assert_eq!(f.position(a), Vec2::new(100.0, 100.0));
    assert_eq!(f.view().pan, Vec2::new(50.0, 30.0));
}

#[test]
fn a_pan_release_does_not_clear_the_selection() {
    let mut f = Fixture::new();
    let a = f.node(100.0, 100.0);
    f.settle();
    click(&mut f, a, Vec2::new(120.0, 110.0));
    assert_eq!(f.selected(), Some(a));
    f.keys().press(KeyCode::Space);
    let canvas = f.canvas;
    drag(
        &mut f,
        canvas,
        PointerButton::Primary,
        Vec2::new(700.0, 500.0),
        Vec2::new(20.0, 20.0),
    );
    release(
        &mut f,
        canvas,
        PointerButton::Primary,
        Vec2::new(720.0, 520.0),
        Vec2::new(20.0, 20.0),
    );
    assert_eq!(f.selected(), Some(a));
    assert_eq!(f.view().pan, Vec2::new(20.0, 20.0));
    f.keys().release(KeyCode::Space);
    click(&mut f, canvas, Vec2::new(700.0, 500.0));
    assert_eq!(f.selected(), None);
}

#[test]
fn clicking_an_unselectable_node_keeps_the_selection() {
    let mut f = Fixture::new();
    let a = f.node(100.0, 100.0);
    let b = f.node(300.0, 100.0);
    f.app
        .world_mut()
        .entity_mut(b)
        .insert(GraphNodeUnselectable);
    f.settle();
    click(&mut f, a, Vec2::new(120.0, 110.0));
    click(&mut f, b, Vec2::new(320.0, 110.0));
    f.app.update();
    assert_eq!(f.selected(), Some(a));
}

#[test]
fn a_space_pan_that_starts_on_a_card_does_not_select_it() {
    let mut f = Fixture::new();
    let a = f.node(100.0, 100.0);
    f.settle();
    f.keys().press(KeyCode::Space);
    drag(
        &mut f,
        a,
        PointerButton::Primary,
        Vec2::new(120.0, 110.0),
        Vec2::new(30.0, 0.0),
    );
    release(
        &mut f,
        a,
        PointerButton::Primary,
        Vec2::new(150.0, 110.0),
        Vec2::new(30.0, 0.0),
    );
    assert_eq!(f.view().pan, Vec2::new(30.0, 0.0));
    assert_eq!(f.selected(), None);
}

#[test]
fn selection_sets_node_states_and_dims_other_edges() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    let c = f.node(300.0, 300.0);
    let d = f.node(600.0, 300.0);
    let ab = f.edge(a, b);
    let bc = f.edge(b, c);
    let cd = f.edge(c, d);
    f.settle();
    let state = |f: &Fixture, e: Entity| *f.app.world().get::<GraphNodeState>(e).unwrap();
    let edge = |f: &Fixture, e: Entity| *f.app.world().get::<EdgeState>(e).unwrap();
    assert!(state(&f, a).connected && !state(&f, a).selected);
    assert_eq!(edge(&f, ab), EdgeState::default());

    click(&mut f, b, Vec2::new(320.0, 10.0));
    f.app.update();
    assert!(state(&f, b).selected && state(&f, b).connected);
    assert!(state(&f, a).connected && state(&f, c).connected);
    assert!(!state(&f, d).connected && !state(&f, a).selected);
    assert!(edge(&f, ab).emphasized && !edge(&f, ab).dimmed);
    assert!(edge(&f, bc).emphasized);
    assert!(edge(&f, cd).dimmed && !edge(&f, cd).emphasized);

    let canvas = f.canvas;
    click(&mut f, canvas, Vec2::new(700.0, 100.0));
    f.app.update();
    assert_eq!(f.selected(), None);
    assert_eq!(state(&f, d), GraphNodeState::default());
    assert_eq!(edge(&f, cd), EdgeState::default());
}

#[test]
fn a_hub_above_the_emphasis_cap_dims_nothing() {
    let mut f = Fixture::new();
    let hub = f.node(0.0, 0.0);
    let other = f.node(0.0, 300.0);
    let far = f.node(300.0, 300.0);
    let unrelated = f.edge(other, far);
    let canvas = f.canvas;
    f.app
        .world_mut()
        .get_mut::<EdgeRouting>(canvas)
        .unwrap()
        .max_emphasized = 2;
    let leaves: Vec<Entity> = (0..3).map(|i| f.node(300.0, 60.0 * i as f32)).collect();
    for &leaf in &leaves {
        f.edge(hub, leaf);
    }
    f.settle();
    click(&mut f, hub, Vec2::new(10.0, 10.0));
    f.app.update();
    assert_eq!(
        *f.app.world().get::<EdgeState>(unrelated).unwrap(),
        EdgeState::default()
    );
    let far_state = *f.app.world().get::<GraphNodeState>(far).unwrap();
    assert_eq!(far_state, GraphNodeState::default(), "no partial dimming");
    assert!(f.app.world().get::<GraphNodeState>(hub).unwrap().selected);
    f.app.world_mut().despawn(leaves[0]);
    f.app.update();
    assert!(f.app.world().get::<EdgeState>(unrelated).unwrap().dimmed);
    assert!(!f.app.world().get::<GraphNodeState>(far).unwrap().connected);
}

#[test]
fn wheel_zooms_about_the_cursor() {
    let mut f = Fixture::new();
    f.node(0.0, 0.0);
    f.settle();
    let canvas = f.canvas;
    f.set_view(GraphView {
        pan: Vec2::ZERO,
        zoom: 0.5,
    });
    let cursor = Vec2::new(200.0, 150.0);
    f.app.world_mut().trigger(PointerScroll {
        entity: canvas,
        pointer: pointer(cursor),
        unit: MouseScrollUnit::Line,
        x: 0.0,
        y: 2.0,
        hit: hit(),
        phase: TouchPhase::Moved,
    });
    let view = f.view();
    let factor = ZOOM_WHEEL_BASE * ZOOM_WHEEL_BASE;
    assert!((view.zoom - 0.5 * factor).abs() < 1e-5);
    assert_near(view.pan, cursor - cursor * factor);
}

fn press_f(f: &mut Fixture, focused: Entity) {
    let window = f.window;
    f.app.world_mut().trigger(FocusedInput::new(
        focused,
        KeyboardInput {
            key_code: KeyCode::KeyF,
            logical_key: Key::Character("f".into()),
            state: ButtonState::Pressed,
            text: Some("f".into()),
            repeat: false,
            window,
        },
        window,
    ));
    f.app.world_mut().flush();
}

#[test]
fn f_fits_the_canvas_under_the_pointer() {
    let mut f = Fixture::new();
    f.node(0.0, 0.0);
    f.node(1400.0, 900.0);
    f.settle();
    let (canvas, window) = (f.canvas, f.window);
    press_f(&mut f, window);
    assert_eq!(f.view(), GraphView::default(), "only a hovered canvas fits");

    f.app.world_mut().entity_mut(canvas).insert(Hovered(true));
    press_f(&mut f, window);
    assert!(f.view().zoom < 1.0, "nothing focused: the canvas takes F");

    f.set_view(GraphView::default());
    press_f(&mut f, canvas);
    assert!(f.view().zoom < 1.0, "the focused canvas takes F");
}

#[test]
fn f_typed_into_a_focused_text_input_does_not_fit() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    f.node(1400.0, 900.0);
    let field = f.app.world_mut().spawn((crate::TextInput, ChildOf(a))).id();
    f.settle();
    let canvas = f.canvas;
    f.app.world_mut().entity_mut(canvas).insert(Hovered(true));
    press_f(&mut f, field);
    f.app.update();
    assert_eq!(f.view(), GraphView::default());
}

#[test]
fn auto_fit_hides_content_until_it_frames_and_follows_resizes() {
    let mut f = Fixture::new();
    let canvas = f.canvas;
    f.app.world_mut().entity_mut(canvas).insert(GraphAutoFit);
    f.node(0.0, 0.0);
    f.node(1400.0, 900.0);
    f.app.update();
    let content = f.layers().content();
    assert_eq!(
        f.app.world().get::<Visibility>(content),
        Some(&Visibility::Hidden)
    );
    f.settle();
    assert_eq!(
        f.app.world().get::<Visibility>(content),
        Some(&Visibility::Inherited)
    );
    let fitted = f.view();
    assert!(fitted.zoom < 1.0);

    f.app.world_mut().get_mut::<Node>(canvas).unwrap().width = px(400.0);
    f.settle();
    let refitted = f.view();
    assert!(
        refitted.zoom < fitted.zoom,
        "a resize before any view change refits"
    );

    f.set_view(GraphView::default());
    f.app.update();
    f.app.world_mut().get_mut::<Node>(canvas).unwrap().width = px(800.0);
    f.settle();
    assert_eq!(
        f.view(),
        GraphView::default(),
        "a changed view is never overridden"
    );
}

#[test]
fn inserting_auto_fit_again_frames_a_changed_view() {
    let mut f = Fixture::new();
    let canvas = f.canvas;
    f.app.world_mut().entity_mut(canvas).insert(GraphAutoFit);
    f.node(0.0, 0.0);
    f.node(1400.0, 900.0);
    f.settle();
    let fitted = f.view();
    f.set_view(GraphView::default());
    f.app.update();
    assert_eq!(f.view(), GraphView::default());

    f.app.world_mut().entity_mut(canvas).insert(GraphAutoFit);
    f.settle();
    assert_eq!(f.view(), fitted);
}

fn hover(f: &mut Fixture, at: Vec2) {
    let canvas = f.canvas;
    f.app.world_mut().trigger(PointerMove {
        entity: canvas,
        pointer: pointer(at),
        hit: hit(),
        delta: Vec2::ONE,
    });
    f.app.update();
}

fn hovered(f: &Fixture) -> Option<Entity> {
    f.app.world().get::<HoveredEdge>(f.canvas).unwrap().0
}

#[test]
fn pointer_over_an_edge_hovers_it_and_a_click_activates_it() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    let edge = f.edge(a, b);
    f.settle();
    let canvas = f.canvas;
    let on_edge = Vec2::new(200.0, 22.0);
    hover(&mut f, on_edge);
    assert_eq!(hovered(&f), Some(edge));
    assert!(f.app.world().get::<EdgeState>(edge).unwrap().hovered);

    f.set_view(GraphView {
        pan: Vec2::new(0.0, 50.0),
        zoom: 1.0,
    });
    f.app.update();
    assert_eq!(
        hovered(&f),
        None,
        "hover follows the graph under a still pointer"
    );
    f.set_view(GraphView::default());
    f.app.update();
    assert_eq!(hovered(&f), Some(edge));

    f.app.world_mut().get_mut::<GraphNode>(b).unwrap().y = 100.0;
    f.app.update();
    assert_eq!(
        hovered(&f),
        None,
        "a node moved by code moves the edge away"
    );
    f.app.world_mut().get_mut::<GraphNode>(b).unwrap().y = 0.0;
    f.app.update();
    assert_eq!(hovered(&f), Some(edge));

    f.app.world_mut().trigger(PointerOut {
        entity: canvas,
        pointer: pointer(on_edge),
        hit: hit(),
    });
    f.app.update();
    assert_eq!(hovered(&f), None);

    click(&mut f, a, Vec2::new(10.0, 10.0));
    hover(&mut f, on_edge);
    click(&mut f, canvas, on_edge);
    assert_eq!(f.app.world().resource::<Activated>().0, [edge]);
    assert_eq!(f.selected(), Some(a), "an edge click keeps the selection");
    hover(&mut f, Vec2::new(200.0, 60.0));
    click(&mut f, canvas, Vec2::new(200.0, 60.0));
    assert_eq!(f.app.world().resource::<Activated>().0.len(), 1);
    assert_eq!(f.selected(), None);
}

#[test]
fn edge_hit_tolerance_is_constant_on_screen() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    let edge = f.edge(a, b);
    f.settle();
    for zoom in [1.0, 0.25, 0.05] {
        f.set_view(GraphView {
            pan: Vec2::new(10.0, 30.0),
            zoom,
        });
        f.app.update();
        let on_screen = Vec2::new(10.0, 30.0) + zoom * Vec2::new(200.0, 20.0);
        hover(&mut f, on_screen + Vec2::new(0.0, 3.5));
        assert_eq!(hovered(&f), Some(edge), "3.5 px away at zoom {zoom}");
        hover(&mut f, on_screen + Vec2::new(0.0, 4.5));
        assert_eq!(hovered(&f), None, "4.5 px away at zoom {zoom}");
    }
}

#[test]
fn despawning_the_hovered_edge_clears_the_hover() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    let edge = f.edge(a, b);
    f.settle();
    hover(&mut f, Vec2::new(200.0, 20.0));
    assert_eq!(hovered(&f), Some(edge));
    f.app.world_mut().despawn(edge);
    f.app.update();
    assert_eq!(hovered(&f), None);
}

#[test]
fn later_edges_in_the_edge_layer_win_hit_test_ties() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    let c = f.node(0.0, 0.0);
    let d = f.node(300.0, 0.0);
    let first = f.edge(a, b);
    let second = f.edge(c, d);
    f.settle();
    assert_eq!(f.path(first), f.path(second));
    hover(&mut f, Vec2::new(200.0, 20.0));
    assert_eq!(hovered(&f), Some(second));
    let edges = f.layers().edges();
    f.app.world_mut().entity_mut(edges).add_child(first);
    f.app.update();
    assert_eq!(hovered(&f), Some(first));
}

#[test]
fn despawning_a_selected_node_without_edges_clears_the_selection() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    let c = f.node(300.0, 300.0);
    f.edge(b, c);
    f.settle();
    click(&mut f, a, Vec2::new(10.0, 10.0));
    f.app.update();
    assert!(!f.app.world().get::<GraphNodeState>(b).unwrap().connected);
    f.app.world_mut().despawn(a);
    f.app.update();
    f.app.update();
    assert_eq!(f.selected(), None);
    assert_eq!(
        *f.app.world().get::<GraphNodeState>(b).unwrap(),
        GraphNodeState::default()
    );
}

fn second_canvas(f: &mut Fixture) -> Entity {
    let camera = f.camera;
    f.app
        .world_mut()
        .spawn((
            UiTargetCamera(camera),
            GraphCanvas,
            Node {
                width: px(400.0),
                height: px(300.0),
                ..Default::default()
            },
        ))
        .id()
}

#[test]
fn reparenting_a_selected_node_moves_its_state_with_it() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    f.settle();
    let other = second_canvas(&mut f);
    click(&mut f, a, Vec2::new(10.0, 10.0));
    f.app.update();
    assert!(!f.app.world().get::<GraphNodeState>(b).unwrap().connected);
    f.app.world_mut().entity_mut(a).insert(ChildOf(other));
    f.settle();
    let world = f.app.world();
    assert_eq!(world.get::<InGraphCanvas>(a).unwrap().canvas(), other);
    assert_eq!(f.selected(), None);
    assert_eq!(
        *world.get::<GraphNodeState>(a).unwrap(),
        GraphNodeState::default()
    );
    assert_eq!(
        *world.get::<GraphNodeState>(b).unwrap(),
        GraphNodeState::default()
    );
    assert!(world.get::<GraphSelected>(other).is_none());
}

#[test]
fn reparenting_an_edge_moves_it_between_canvas_indexes() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    let c = f.node(300.0, 300.0);
    let edge = f.edge(b, c);
    f.settle();
    click(&mut f, a, Vec2::new(10.0, 10.0));
    f.app.update();
    assert!(f.app.world().get::<EdgeState>(edge).unwrap().dimmed);
    let other = second_canvas(&mut f);
    f.app.world_mut().entity_mut(edge).insert(ChildOf(other));
    f.settle();
    let canvas = f.canvas;
    let world = f.app.world();
    assert_eq!(world.get::<InGraphCanvas>(edge).unwrap().canvas(), other);
    assert!(!world
        .get::<GraphCanvasState>(canvas)
        .unwrap()
        .has_edge(edge));
    assert!(world.get::<GraphCanvasState>(other).unwrap().has_edge(edge));
    assert_eq!(*world.get::<EdgeState>(edge).unwrap(), EdgeState::default());
    click(&mut f, b, Vec2::new(310.0, 10.0));
    f.app.update();
    assert_eq!(
        *f.app.world().get::<EdgeState>(edge).unwrap(),
        EdgeState::default(),
        "the old canvas no longer writes its state"
    );
}

#[test]
fn clicking_a_label_activates_its_edge() {
    let mut f = Fixture::new();
    let a = f.node(0.0, 0.0);
    let b = f.node(300.0, 0.0);
    let edge = f.edge(a, b);
    f.app.world_mut().entity_mut(edge).insert(Node::default());
    f.settle();
    click(&mut f, edge, Vec2::new(200.0, 20.0));
    assert_eq!(f.app.world().resource::<Activated>().0, [edge]);
}

fn laid_out(layout: GraphLayout) -> Fixture {
    let mut f = Fixture::new();
    f.app.add_plugins(GraphLayoutPlugin);
    let canvas = f.canvas;
    f.app.world_mut().entity_mut(canvas).insert(layout);
    f
}

fn layout_runs(f: &Fixture) -> u32 {
    f.app
        .world()
        .get::<layout::GraphLayoutState>(f.canvas)
        .unwrap()
        .runs
}

fn assert_cards_apart(f: &Fixture, nodes: &[Entity]) {
    for (index, &a) in nodes.iter().enumerate() {
        for &b in &nodes[index + 1..] {
            let (pa, pb) = (f.position(a), f.position(b));
            let apart = pa.x + CARD.x <= pb.x
                || pb.x + CARD.x <= pa.x
                || pa.y + CARD.y <= pb.y
                || pb.y + CARD.y <= pa.y;
            assert!(apart, "{pa} and {pb} overlap");
        }
    }
}

#[test]
fn layout_waits_for_card_sizes_and_skips_view_and_pointer_changes() {
    let mut f = laid_out(GraphLayout::default());
    let a = f.node(0.0, 0.0);
    let b = f.node(0.0, 0.0);
    let c = f.node(0.0, 0.0);
    f.edge(a, b);
    f.edge(a, c);
    f.app.update();
    assert_eq!(layout_runs(&f), 0);
    let content = f.layers().content();
    assert_eq!(
        f.app.world().get::<Visibility>(content),
        Some(&Visibility::Hidden),
        "content is hidden until the first layout"
    );
    f.settle();
    assert_eq!(layout_runs(&f), 1);
    assert_eq!(
        f.app.world().get::<Visibility>(content),
        Some(&Visibility::Inherited)
    );
    assert_cards_apart(&f, &[a, b, c]);
    assert!(f.position(b).x > f.position(a).x + CARD.x);

    f.set_view(GraphView {
        pan: Vec2::new(40.0, -30.0),
        zoom: 0.6,
    });
    f.settle();
    let at = (f.position(a) + CARD / 2.0) * 0.6 + Vec2::new(40.0, -30.0);
    click(&mut f, a, at);
    f.settle();
    assert_eq!(f.selected(), Some(a));
    hover(&mut f, at + Vec2::new(150.0, 0.0));
    f.settle();
    assert_eq!(layout_runs(&f), 1);
}

#[test]
fn adding_or_removing_nodes_and_edges_lays_out_again() {
    let mut f = laid_out(GraphLayout::default());
    let a = f.node(0.0, 0.0);
    let b = f.node(0.0, 0.0);
    f.edge(a, b);
    f.settle();
    assert_eq!(layout_runs(&f), 1);

    let c = f.node(0.0, 0.0);
    f.settle();
    assert_eq!(layout_runs(&f), 2);
    assert_cards_apart(&f, &[a, b, c]);

    let edge = f.edge(b, c);
    f.settle();
    assert_eq!(layout_runs(&f), 3);
    assert!(f.position(c).x > f.position(b).x + CARD.x);

    f.app.world_mut().despawn(edge);
    f.settle();
    assert_eq!(layout_runs(&f), 4);

    f.app.world_mut().get_mut::<Node>(c).unwrap().width = px(180.0);
    f.settle();
    assert_eq!(layout_runs(&f), 5, "a card size change lays out again");
}

#[test]
fn pinned_and_dragged_nodes_keep_their_place() {
    let mut f = laid_out(GraphLayout::tree());
    let a = f.node(0.0, 0.0);
    let b = f.node(0.0, 0.0);
    let pinned = f.node(500.0, 400.0);
    f.app
        .world_mut()
        .entity_mut(pinned)
        .insert(GraphLayoutPinned);
    f.edge(a, b);
    f.edge(a, pinned);
    f.settle();
    assert_eq!(layout_runs(&f), 1);
    assert_eq!(f.position(pinned), Vec2::new(500.0, 400.0));

    let start = f.position(b);
    let grab = start + CARD / 2.0;
    drag(
        &mut f,
        b,
        PointerButton::Primary,
        grab,
        Vec2::new(60.0, 200.0),
    );
    release(
        &mut f,
        b,
        PointerButton::Primary,
        grab,
        Vec2::new(60.0, 200.0),
    );
    f.settle();
    let dragged = f.position(b);
    assert_eq!(dragged, start + Vec2::new(60.0, 200.0));
    assert!(f.app.world().get::<GraphLayoutPinned>(b).is_some());

    let c = f.node(0.0, 0.0);
    f.edge(a, c);
    f.settle();
    assert_eq!(layout_runs(&f), 2);
    assert_eq!(f.position(b), dragged);
    assert_eq!(f.position(pinned), Vec2::new(500.0, 400.0));

    f.app
        .world_mut()
        .entity_mut(b)
        .remove::<GraphLayoutPinned>();
    f.settle();
    assert_eq!(layout_runs(&f), 3);
    assert_ne!(f.position(b), dragged, "an unpinned node is laid out again");
}

#[test]
fn auto_fit_frames_the_first_layout() {
    let mut f = laid_out(GraphLayout::default());
    let canvas = f.canvas;
    f.app.world_mut().entity_mut(canvas).insert(GraphAutoFit);
    let nodes: Vec<Entity> = (0..12).map(|_| f.node(0.0, 0.0)).collect();
    for pair in nodes.windows(2) {
        f.edge(pair[0], pair[1]);
    }
    f.settle();
    assert_eq!(layout_runs(&f), 1);
    let bounds = |f: &Fixture, nodes: &[Entity]| {
        nodes
            .iter()
            .map(|&n| Rect::from_corners(f.position(n), f.position(n) + CARD))
            .reduce(|a, b| a.union(b))
            .unwrap()
    };
    let fitted = fit(bounds(&f, &nodes), SIZE.as_vec2(), GraphFlow::LeftToRight);
    assert!(fitted.zoom < 1.0);
    assert_eq!(f.view(), fitted);
    f.app.update();
    let rects: Vec<Rect> = nodes.iter().map(|&n| f.screen_rect(n)).collect();
    for (index, a) in rects.iter().enumerate() {
        for b in &rects[index + 1..] {
            assert!(
                a.intersect(*b).is_empty(),
                "{a:?} and {b:?} overlap on screen"
            );
        }
    }

    let extra = f.node(0.0, 0.0);
    f.edge(nodes[11], extra);
    f.settle();
    let all: Vec<Entity> = nodes.iter().copied().chain([extra]).collect();
    assert_eq!(
        f.view(),
        fit(bounds(&f, &all), SIZE.as_vec2(), GraphFlow::LeftToRight),
        "an untouched view follows later layouts"
    );
}

fn visibility(f: &Fixture, entity: Entity) -> Visibility {
    *f.app.world().get::<Visibility>(entity).unwrap()
}

#[test]
fn cards_without_a_size_are_left_out_until_they_have_one() {
    let mut f = laid_out(GraphLayout::default());
    let a = f.node(0.0, 0.0);
    let b = f.node(0.0, 0.0);
    let canvas = f.canvas;
    let empty = f
        .app
        .world_mut()
        .spawn((GraphNode::default(), Node::default(), ChildOf(canvas)))
        .id();
    f.edge(a, b);
    f.edge(b, empty);
    f.settle();
    assert_eq!(layout_runs(&f), 1);
    assert_eq!(
        visibility(&f, f.layers().content()),
        Visibility::Inherited,
        "a card without a size does not keep the content hidden"
    );
    assert!(f.position(b).x > f.position(a).x + CARD.x);

    let mut node = f.app.world_mut().get_mut::<Node>(empty).unwrap();
    node.width = px(CARD.x);
    node.height = px(CARD.y);
    f.settle();
    assert_eq!(layout_runs(&f), 2);
    assert!(f.position(empty).x > f.position(b).x + CARD.x);
}

#[test]
fn an_empty_laid_out_canvas_is_not_hidden() {
    let mut f = laid_out(GraphLayout::default());
    f.settle();
    assert_eq!(visibility(&f, f.layers().content()), Visibility::Inherited);
    assert_eq!(layout_runs(&f), 0);
    let a = f.node(0.0, 0.0);
    f.settle();
    assert_eq!(layout_runs(&f), 1);
    assert_eq!(visibility(&f, a), Visibility::Inherited);
}

#[test]
fn size_changes_under_half_a_pixel_are_ignored_and_larger_ones_lay_out() {
    let mut f = laid_out(GraphLayout::default());
    let a = f.node(0.0, 0.0);
    let b = f.node(0.0, 0.0);
    f.edge(a, b);
    f.settle();
    assert_eq!(layout_runs(&f), 1);

    f.app.world_mut().get_mut::<Node>(a).unwrap().width = px(CARD.x + 0.3);
    f.settle();
    assert_eq!(layout_runs(&f), 1, "a change under half a pixel is ignored");

    for step in 1..=4 {
        f.app.world_mut().get_mut::<Node>(a).unwrap().width = px(CARD.x + 10.0 * step as f32);
        f.settle();
        assert_eq!(layout_runs(&f), 1 + step, "each real size change lays out");
    }
    f.settle();
    assert_eq!(
        layout_runs(&f),
        5,
        "a layout moves cards without resizing them"
    );
}

#[test]
fn layout_follows_spawn_order_whatever_the_edge_components() {
    let mut f = laid_out(GraphLayout::tree());
    let canvas = f.canvas;
    let a = f.node(0.0, 0.0);
    let b = f.node(0.0, 0.0);
    let c = f.node(0.0, 0.0);
    let plain = f.edge(a, b);
    f.settle();
    f.app.world_mut().despawn(plain);
    f.settle();
    let labeled = |f: &mut Fixture, from, to| {
        f.app
            .world_mut()
            .spawn((
                GraphEdge,
                EdgeFrom(from),
                EdgeTo(to),
                bevy_ui::widget::Text::new("tree"),
                ChildOf(canvas),
            ))
            .id()
    };
    let to_b = labeled(&mut f, a, b);
    let to_c = labeled(&mut f, a, c);
    let cross = f.edge(c, b);
    f.settle();
    let layer: Vec<Entity> = f
        .app
        .world()
        .get::<Children>(f.layers().edges())
        .unwrap()
        .to_vec();
    assert_eq!(layer, [to_b, to_c, cross]);
    assert_eq!(
        f.position(b).x,
        f.position(c).x,
        "b hangs under a, its first edge, and not under the cross link"
    );
}

#[test]
fn a_view_change_in_the_frame_of_a_layout_wins_over_the_fit() {
    let mut f = laid_out(GraphLayout::default());
    let canvas = f.canvas;
    f.app.world_mut().entity_mut(canvas).insert(GraphAutoFit);
    let nodes: Vec<Entity> = (0..6).map(|_| f.node(0.0, 0.0)).collect();
    for pair in nodes.windows(2) {
        f.edge(pair[0], pair[1]);
    }
    f.settle();
    let chosen = GraphView {
        pan: Vec2::new(12.0, 34.0),
        zoom: 0.7,
    };
    f.node(0.0, 0.0);
    f.settle();
    let runs = layout_runs(&f);
    f.edge(nodes[5], nodes[0]);
    f.app.update();
    f.set_view(chosen);
    f.settle();
    assert_eq!(layout_runs(&f), runs + 1);
    assert_eq!(f.view(), chosen);
}

#[test]
fn a_node_added_later_stays_hidden_until_it_is_placed() {
    let mut f = laid_out(GraphLayout::default());
    let a = f.node(0.0, 0.0);
    let b = f.node(0.0, 0.0);
    f.edge(a, b);
    f.settle();
    let c = f.node(0.0, 0.0);
    f.edge(b, c);
    f.app.update();
    assert_eq!(visibility(&f, c), Visibility::Hidden);
    assert_eq!(layout_runs(&f), 1);
    f.settle();
    assert_eq!(layout_runs(&f), 2);
    assert_eq!(visibility(&f, c), Visibility::Inherited);
    assert!(f.position(c).x > f.position(b).x + CARD.x);

    let hidden = f.node(0.0, 0.0);
    f.app
        .world_mut()
        .entity_mut(hidden)
        .insert(Visibility::Hidden);
    f.settle();
    assert_eq!(
        visibility(&f, hidden),
        Visibility::Hidden,
        "a card hidden by the app stays hidden"
    );
}
