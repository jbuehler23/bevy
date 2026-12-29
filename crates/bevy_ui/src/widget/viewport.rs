use crate::{ComputedNode, Node, VisualBox};
#[cfg(feature = "bevy_picking")]
use crate::{ComputedUiTargetCamera, UiGlobalTransform};
use bevy_asset::Assets;
#[cfg(feature = "bevy_picking")]
use bevy_camera::Camera;
use bevy_camera::RenderTarget;
use bevy_ecs::{
    component::Component,
    entity::Entity,
    prelude::FromTemplate,
    query::{Changed, Or},
    reflect::ReflectComponent,
    system::{Query, ResMut},
};
#[cfg(feature = "bevy_picking")]
use bevy_ecs::{
    entity::EntityHashMap,
    message::MessageReader,
    system::{Commands, Res},
};
use bevy_image::{Image, ToExtents};
use bevy_log::warn_once;
use bevy_math::UVec2;
#[cfg(feature = "bevy_picking")]
use bevy_picking::{
    events::PointerState,
    hover::HoverMap,
    pointer::{Location, PointerAction, PointerId, PointerInput, PointerLocation},
};
use bevy_reflect::Reflect;
#[cfg(feature = "bevy_picking")]
use bevy_time::{Real, Time};

/// Component used to render a [`RenderTarget`]  to a node.
///
/// # See Also
///
/// [`update_viewport_render_target_size`]
#[derive(Component, Debug, Clone, Copy, Reflect, FromTemplate)]
#[reflect(Component, Debug)]
#[require(Node)]
#[cfg_attr(
    feature = "bevy_picking",
    require(PointerId::Custom(uuid::Uuid::new_v4()))
)]
pub struct ViewportNode {
    /// The entity representing the [`Camera`] associated with this viewport.
    ///
    /// Note: Removing the [`ViewportNode`] component will not despawn this
    /// entity.
    ///
    /// Note: Despawning the camera entity will leave a viewport node with an
    /// invalid camera. It will automatically be set to none when
    /// [`update_viewport_render_target_size`] runs next.
    #[template(built_in)]
    pub camera: Option<Entity>,
    /// Which region of the UI node the viewport should be drawn within.
    pub visual_box: VisualBox,
}

impl ViewportNode {
    /// Creates a new [`ViewportNode`] with a given `camera`.
    #[inline]
    pub const fn new(camera: Entity) -> Self {
        Self {
            camera: Some(camera),
            visual_box: VisualBox::PaddingBox,
        }
    }
}

#[cfg(feature = "bevy_picking")]
/// Handles viewport picking logic.
///
/// Viewport entities that are being hovered or dragged will have all pointer inputs sent to them.
pub fn viewport_picking(
    mut commands: Commands,
    mut viewport_query: Query<(
        Entity,
        &mut ViewportNode,
        &PointerId,
        &mut PointerLocation,
        &ComputedNode,
        &UiGlobalTransform,
        &ComputedUiTargetCamera,
    )>,
    camera_query: Query<(&Camera, &RenderTarget)>,
    hover_map: Res<HoverMap>,
    pointer_state: Res<PointerState>,
    mut pointer_inputs: MessageReader<PointerInput>,
    time: Res<Time<Real>>,
) {
    use bevy_camera::NormalizedRenderTarget;
    let inputs: Vec<&PointerInput> = pointer_inputs.read().collect();

    // Handle hovered entities.
    let mut viewport_picks: EntityHashMap<PointerId> = hover_map
        .iter()
        .flat_map(|(hover_pointer_id, hits)| {
            hits.iter()
                .filter(|(entity, _)| viewport_query.contains(**entity))
                .map(|(entity, _)| (*entity, *hover_pointer_id))
        })
        .collect();

    // Handle dragged entities, which need to be considered for dragging in and out of viewports.
    for ((pointer_id, _), pointer_state) in pointer_state.pointer_buttons.iter() {
        for &target in pointer_state
            .dragging
            .keys()
            .filter(|&entity| viewport_query.contains(*entity))
        {
            viewport_picks.insert(target, *pointer_id);
        }
    }

    for (
        viewport_entity,
        mut viewport,
        &viewport_pointer_id,
        mut viewport_pointer_location,
        computed_node,
        global_transform,
        ui_target_camera,
    ) in &mut viewport_query
    {
        let Some(pick_pointer_id) = viewport_picks.get(&viewport_entity) else {
            // Lift the viewport pointer if it's not being used.
            viewport_pointer_location.location = None;
            continue;
        };
        let Some(camera_entity) = viewport.camera else {
            continue;
        };
        let Ok((camera, render_target)) = camera_query.get(camera_entity) else {
            viewport.camera = None;
            continue;
        };
        let Some(cam_viewport_size) = camera.logical_viewport_size() else {
            continue;
        };

        let visual_box = match viewport.visual_box {
            VisualBox::ContentBox => computed_node.content_box(),
            VisualBox::PaddingBox => computed_node.padding_box(),
            VisualBox::BorderBox => computed_node.border_box(),
        };

        let Some((ui_camera, _)) = ui_target_camera
            .get()
            .and_then(|entity| camera_query.get(entity).ok())
        else {
            continue;
        };

        let Some(target @ NormalizedRenderTarget::Image(_)) = render_target.normalize(None) else {
            continue;
        };

        let window_to_node = global_transform.inverse();
        let scale_factor = ui_camera.target_scaling_factor().unwrap_or(1.);
        let node_to_viewport = cam_viewport_size / visual_box.size();

        for input in inputs
            .iter()
            .filter(|input| &input.pointer_id == pick_pointer_id)
        {
            let mut pointer_pos = input.location.position * scale_factor;
            if let Some(ui_viewport) = ui_camera.physical_viewport_rect() {
                pointer_pos -= ui_viewport.min.as_vec2();
            }
            let position =
                (window_to_node.transform_point2(pointer_pos) - visual_box.min) * node_to_viewport;
            let action = match input.action {
                PointerAction::Move { delta } => PointerAction::Move {
                    delta: window_to_node.transform_vector2(delta * scale_factor)
                        * node_to_viewport,
                },
                action => action,
            };

            let location = Location {
                position,
                target: target.clone(),
            };
            viewport_pointer_location.location = Some(location.clone());

            commands.write_message(PointerInput {
                location,
                pointer_id: viewport_pointer_id,
                action,
                timestamp: time.elapsed(),
            });
        }
    }
}

/// Updates the size of the associated render target for viewports when the node size changes.
pub fn update_viewport_render_target_size(
    mut viewport_query: Query<
        (&mut ViewportNode, &ComputedNode),
        Or<(Changed<ComputedNode>, Changed<ViewportNode>)>,
    >,
    camera_query: Query<&RenderTarget>,
    mut images: ResMut<Assets<Image>>,
) {
    for (mut viewport, computed_node) in &mut viewport_query {
        let Some(camera) = viewport.camera else {
            continue;
        };
        let Ok(render_target) = camera_query.get(camera) else {
            viewport.camera = None;
            continue;
        };
        let size = match viewport.visual_box {
            VisualBox::ContentBox => computed_node.content_box(),
            VisualBox::PaddingBox => computed_node.padding_box(),
            VisualBox::BorderBox => computed_node.border_box(),
        }
        .size()
        .as_uvec2()
        .max(UVec2::ONE);
        let Some(image_handle) = render_target.as_image() else {
            continue;
        };
        if let Some(mut image) = images.get_mut(image_handle) {
            if image.size() != size {
                image.resize(size.to_extents());
            }
        } else {
            warn_once!(
                "Skipping ViewportNode render target resize for camera {camera:?}: image {:?} is missing from Assets<Image>.",
                image_handle.id()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_asset::Handle;
    use bevy_ecs::{system::RunSystemOnce, world::World};
    use bevy_math::Vec2;

    fn setup_viewport(size: Vec2) -> (World, Entity, Handle<Image>) {
        let mut world = World::new();
        #[cfg(feature = "bevy_picking")]
        world.init_resource::<bevy_picking::pointer::PointerMap>();
        let mut images = Assets::<Image>::default();
        let image = images.add(Image::default());
        world.insert_resource(images);
        let camera = world.spawn(RenderTarget::from(image.clone())).id();
        let viewport = world
            .spawn((
                ViewportNode::new(camera),
                ComputedNode {
                    size,
                    ..Default::default()
                },
            ))
            .id();
        (world, viewport, image)
    }

    #[test]
    fn viewport_resize_skips_removed_images() {
        let (mut world, viewport, image) = setup_viewport(Vec2::new(64., 32.));
        world.resource_mut::<Assets<Image>>().remove(&image);

        world
            .run_system_once(update_viewport_render_target_size)
            .unwrap();

        assert!(world
            .get::<ViewportNode>(viewport)
            .unwrap()
            .camera
            .is_some());
    }

    #[test]
    fn viewport_resize_uses_node_size() {
        for (size, expected) in [
            (Vec2::new(64., 32.), UVec2::new(64, 32)),
            (Vec2::ZERO, UVec2::ONE),
        ] {
            let (mut world, _, image) = setup_viewport(size);

            world
                .run_system_once(update_viewport_render_target_size)
                .unwrap();

            assert_eq!(
                world
                    .resource::<Assets<Image>>()
                    .get(&image)
                    .unwrap()
                    .size(),
                expected
            );
        }
    }

    #[cfg(feature = "bevy_picking")]
    mod picking {
        use super::*;
        use bevy_camera::{ImageRenderTarget, NormalizedRenderTarget, RenderTargetInfo};
        use bevy_ecs::message::Messages;
        use bevy_picking::backend::HitData;

        fn camera(size: UVec2, scale_factor: f32) -> Camera {
            let mut camera = Camera::default();
            camera.computed.target_info = Some(RenderTargetInfo {
                physical_size: size,
                scale_factor,
            });
            camera
        }

        fn world() -> (World, Entity) {
            let mut world = World::new();
            world.init_resource::<bevy_picking::pointer::PointerMap>();
            world.init_resource::<HoverMap>();
            world.init_resource::<PointerState>();
            world.init_resource::<Time<Real>>();
            world.init_resource::<Messages<PointerInput>>();
            let ui_camera = world
                .spawn((
                    camera(UVec2::new(800, 600), 2.0),
                    RenderTarget::None { size: UVec2::ONE },
                ))
                .id();
            (world, ui_camera)
        }

        fn viewport(world: &mut World, ui_camera: Entity, center: Vec2) -> (Entity, RenderTarget) {
            let target = RenderTarget::Image(ImageRenderTarget {
                handle: Handle::default(),
                scale_factor: 2.0,
            });
            let camera = world
                .spawn((camera(UVec2::new(200, 100), 2.0), target.clone()))
                .id();
            let viewport = world
                .spawn((
                    ViewportNode::new(camera),
                    ComputedNode {
                        size: Vec2::new(200., 100.),
                        ..Default::default()
                    },
                    UiGlobalTransform::from_translation(center),
                    ComputedUiTargetCamera {
                        camera: Some(ui_camera),
                    },
                ))
                .id();
            (viewport, target)
        }

        fn mouse(world: &mut World, position: Vec2, action: PointerAction) {
            let location = Location {
                target: NormalizedRenderTarget::None {
                    width: 1,
                    height: 1,
                },
                position,
            };
            world.write_message(PointerInput::new(
                PointerId::Mouse,
                location,
                action,
                Default::default(),
            ));
        }

        fn forwarded(world: &mut World, viewport: Entity) -> Vec<PointerInput> {
            let id = *world.get::<PointerId>(viewport).unwrap();
            world.run_system_once(viewport_picking).unwrap();
            world
                .resource_mut::<Messages<PointerInput>>()
                .drain()
                .filter(|input| input.pointer_id == id)
                .collect()
        }

        #[test]
        fn viewport_input_uses_the_scale_factor_of_the_render_target() {
            let (mut world, ui_camera) = world();
            let (viewport, target) = viewport(&mut world, ui_camera, Vec2::new(300., 250.));
            world.resource_mut::<HoverMap>().insert(
                PointerId::Mouse,
                [(viewport, HitData::new(ui_camera, 0.0, None, None))]
                    .into_iter()
                    .collect(),
            );
            let delta = Vec2::new(4., 2.);
            mouse(
                &mut world,
                Vec2::new(125., 110.),
                PointerAction::Move { delta },
            );

            let inputs = forwarded(&mut world, viewport);
            assert_eq!(inputs.len(), 1);
            assert_eq!(
                Some(&inputs[0].location.target),
                target.normalize(None).as_ref()
            );
            assert_eq!(inputs[0].location.position, Vec2::new(25., 10.));
            assert!(matches!(
                inputs[0].action,
                PointerAction::Move { delta: moved } if moved == delta
            ));
        }

        #[test]
        fn a_drag_over_another_viewport_reaches_both() {
            let (mut world, ui_camera) = world();
            let (first, _) = viewport(&mut world, ui_camera, Vec2::new(100., 50.));
            let (second, _) = viewport(&mut world, ui_camera, Vec2::new(300., 50.));
            for (pointer, hovered) in [(PointerId::Mouse, first), (PointerId::Mouse, second)] {
                world
                    .resource_mut::<HoverMap>()
                    .entry(pointer)
                    .or_default()
                    .insert(hovered, HitData::new(ui_camera, 0.0, None, None));
            }
            mouse(
                &mut world,
                Vec2::new(150., 25.),
                PointerAction::Move { delta: Vec2::ONE },
            );
            let ids = [first, second].map(|entity| *world.get::<PointerId>(entity).unwrap());
            world.run_system_once(viewport_picking).unwrap();
            let inputs: Vec<_> = world
                .resource_mut::<Messages<PointerInput>>()
                .drain()
                .map(|input| input.pointer_id)
                .collect();
            for id in ids {
                assert!(inputs.contains(&id));
            }
        }
    }
}
