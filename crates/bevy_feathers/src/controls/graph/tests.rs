use bevy_app::{App, Last, PostUpdate, TaskPoolPlugin};
use bevy_asset::{AssetApp, AssetEvent, AssetPlugin};
use bevy_camera::{Camera, ComputedCameraValues, RenderTarget, RenderTargetInfo};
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
use bevy_math::UVec2;
use bevy_ui::{px, Node, UiPlugin, UiSystems, UiTargetCamera};
use bevy_ui_render::ui_material::MaterialNode;
use bevy_ui_widgets::graph::{
    EdgeFrom, EdgeTo, GraphCanvas, GraphCanvasPlugin, GraphEdge, GraphNode, HoveredEdge,
};
use bevy_window::{PrimaryWindow, Window, WindowResolution};

use super::{
    add_graph_systems,
    backdrop::GraphBackdropMaterial,
    edges::{EdgeClassMaterial, EdgePathMaterial, EdgeStroke, FeathersEdge, GraphEdgeDraw},
    FeathersGraphCanvas, NoGraphDotGrid,
};
use crate::{dark_theme::create_dark_theme, theme::UiTheme, FeathersSystems};

const SIZE: UVec2 = UVec2::new(800, 600);

#[derive(Resource, Default)]
struct Reparents(usize);

fn count_reparents(
    q: Query<Ref<ChildOf>, bevy_ecs::query::With<super::edges::EdgeStrokeNode>>,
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
        .add_message::<bevy_picking::backend::PointerHits>()
        .init_resource::<bevy_time::Time<bevy_time::Real>>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<Reparents>()
        .insert_resource(UiTheme(create_dark_theme()))
        .configure_sets(PostUpdate, FeathersSystems.in_set(UiSystems::Content))
        .add_systems(Last, count_reparents);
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
