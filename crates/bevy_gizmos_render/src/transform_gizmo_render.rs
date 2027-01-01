//! Rendering for the transform gizmo.
//!
//! The handles are drawn by the gizmo's camera itself, on top of its final image and below the UI.
//! They have their own depth and multisampled color textures, so they look the same with any
//! tonemapping, [`Hdr`](bevy_camera::Hdr) or [`Msaa`](bevy_render::view::Msaa) setting.

use core::ops::Range;

use bevy_app::{App, Plugin};
use bevy_asset::{embedded_asset, load_embedded_asset, AssetServer, Handle};
use bevy_camera::{Camera, CompositingSpace};
use bevy_color::{Color, ColorToComponents};
use bevy_core_pipeline::{
    blit::BlitPipeline, core_3d::CORE_3D_DEPTH_FORMAT, Core2d, Core2dSystems, Core3d, Core3dSystems,
};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    query::{With, Without},
    resource::Resource,
    schedule::{
        common_conditions::{not, resource_exists},
        IntoScheduleConfigs,
    },
    system::{Commands, Query, Res, ResMut, Single},
};
use bevy_gizmos::transform_gizmo::{
    effective_space, gizmo_rotation, ShowTransformGizmo, TransformGizmoAxis, TransformGizmoCamera,
    TransformGizmoFocus, TransformGizmoMode, TransformGizmoSettings, TransformGizmoState,
    AXIS_START_OFFSET, COLOR_VIEW, COLOR_X, COLOR_Y, COLOR_Z, CONE_HEIGHT, CONE_RADIUS,
    INACTIVE_ALPHA, ROTATE_RING_RADIUS, SCALE_CUBE_SIZE, SHAFT_LENGTH, SHAFT_RADIUS,
    VIEW_CIRCLE_MAJOR, VIEW_CIRCLE_MINOR, VIEW_RING_MAJOR, VIEW_RING_MINOR,
};
use bevy_image::ToExtents;
use bevy_math::{Mat4, Quat, Vec3, Vec4};
use bevy_mesh::{Mesh, VertexBufferLayout};
use bevy_render::{
    camera::ExtractedCamera,
    diagnostic::RecordDiagnostics,
    render_resource::{binding_types::uniform_buffer, *},
    renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
    sync_world::RenderEntity,
    texture::{CachedTexture, TextureCache},
    view::{ExtractedView, ResolvedCompositingSpace, ViewTarget},
    Extract, ExtractSchedule, GpuResourceAppExt, Render, RenderApp, RenderStartup, RenderSystems,
};
use bevy_shader::Shader;
use bevy_shape::{Cone, Cuboid, Cylinder, Torus};
use bevy_transform::components::{GlobalTransform, Transform};
use bevy_utils::default;
use bytemuck::cast_slice;

const COLOR_FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const SAMPLE_COUNT: u32 = 4;
const TUBE_RADIUS: f32 = 0.015;

/// Plugin that draws the handles of the transform gizmo.
///
/// It does nothing without the [`TransformGizmoPlugin`](bevy_gizmos::transform_gizmo::TransformGizmoPlugin),
/// which has the interaction logic (hover, drag, state).
pub struct TransformGizmoRenderPlugin;

impl Plugin for TransformGizmoRenderPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "transform_gizmo.wesl");
        embedded_asset!(app, "transform_gizmo_blend.wesl");

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_gpu_resource::<TransformGizmoUniforms>()
            .init_gpu_resource::<SpecializedRenderPipelines<TransformGizmoPipeline>>()
            .add_systems(RenderStartup, clear_transform_gizmo_pipeline)
            .add_systems(ExtractSchedule, extract_transform_gizmo)
            .add_systems(
                Render,
                (
                    init_transform_gizmo_pipeline
                        .run_if(resource_exists::<TransformGizmoIsUsed>)
                        .run_if(not(resource_exists::<TransformGizmoPipeline>)),
                    prepare_transform_gizmo.run_if(resource_exists::<TransformGizmoPipeline>),
                )
                    .chain()
                    .in_set(RenderSystems::PrepareResources),
            )
            .add_systems(Core3d, transform_gizmo_pass.in_set(Core3dSystems::Overlay))
            .add_systems(Core2d, transform_gizmo_pass.in_set(Core2dSystems::Overlay));
    }
}

/// Exists in the render world once the main world has the gizmo.
#[derive(Resource)]
struct TransformGizmoIsUsed;

/// The handles that a view shows.
#[derive(Component, Clone, Debug)]
struct ExtractedTransformGizmo {
    mode: TransformGizmoMode,
    world_from_gizmo: Transform,
    /// The transform of the parts for [`TransformGizmoAxis::View`].
    world_from_view_handle: Transform,
    colors: [Color; 4],
}

#[derive(ShaderType)]
struct TransformGizmoUniform {
    clip_from_gizmo: Mat4,
    clip_from_view_handle: Mat4,
    colors: [Vec4; 4],
}

/// The transforms and colors of the handles in each view.
#[derive(Resource, Default)]
pub struct TransformGizmoUniforms(DynamicUniformBuffer<TransformGizmoUniform>);

/// The pipelines and the geometry of the handles.
#[derive(Resource)]
pub struct TransformGizmoPipeline {
    layout: BindGroupLayoutDescriptor,
    pipeline: CachedRenderPipelineId,
    vertices: Buffer,
    indices: Buffer,
    /// The indices of each [`TransformGizmoMode`].
    ranges: [Range<u32>; 3],
    blend_layout: BindGroupLayoutDescriptor,
    blend_vertex: VertexState,
    blend_shader: Handle<Shader>,
}

/// The pipeline that blends the handles over a main texture.
impl SpecializedRenderPipeline for TransformGizmoPipeline {
    /// The format of the main texture and the compositing space of its view.
    type Key = (TextureFormat, Option<CompositingSpace>);

    fn specialize(&self, (format, space): Self::Key) -> RenderPipelineDescriptor {
        let shader_defs = match space {
            Some(CompositingSpace::Srgb) => vec!["COMPOSITING_SPACE_SRGB".into()],
            Some(CompositingSpace::Oklab) => vec!["COMPOSITING_SPACE_OKLAB".into()],
            Some(CompositingSpace::Linear) | None => Vec::new(),
        };
        RenderPipelineDescriptor {
            label: Some("transform_gizmo_blend_pipeline".into()),
            layout: vec![self.blend_layout.clone()],
            vertex: self.blend_vertex.clone(),
            fragment: Some(FragmentState {
                shader: self.blend_shader.clone(),
                shader_defs,
                targets: vec![Some(ColorTargetState {
                    format,
                    blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            ..default()
        }
    }
}

/// What [`transform_gizmo_pass`] needs to draw the handles in a view.
#[derive(Component)]
pub struct ViewTransformGizmo {
    mode: TransformGizmoMode,
    uniform_offset: u32,
    color: CachedTexture,
    resolved: CachedTexture,
    depth: CachedTexture,
    blend: CachedRenderPipelineId,
}

/// The triangles of all handles, in the space of the gizmo.
#[derive(Default)]
struct HandleGeometry {
    /// Positions, with the index of the [`TransformGizmoAxis`] as the last component.
    vertices: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

impl HandleGeometry {
    fn add(&mut self, mesh: impl Into<Mesh>, axis: TransformGizmoAxis, transform: Transform) {
        let mesh = mesh.into().transformed_by(transform);
        let first = self.vertices.len() as u32;
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|positions| positions.as_float3())
            .unwrap_or_default();
        self.vertices.extend(
            positions
                .iter()
                .map(|[x, y, z]| [*x, *y, *z, axis as u32 as f32]),
        );
        self.indices.extend(
            mesh.indices()
                .into_iter()
                .flat_map(|indices| indices.iter().map(|index| first + index as u32)),
        );
    }

    fn add_mode(&mut self, mode: TransformGizmoMode) -> Range<u32> {
        let start = self.indices.len() as u32;
        let axes = [
            (
                TransformGizmoAxis::X,
                Vec3::X,
                Quat::from_rotation_z(-core::f32::consts::FRAC_PI_2),
            ),
            (TransformGizmoAxis::Y, Vec3::Y, Quat::IDENTITY),
            (
                TransformGizmoAxis::Z,
                Vec3::Z,
                Quat::from_rotation_x(core::f32::consts::FRAC_PI_2),
            ),
        ];
        let torus = |minor_radius, major_radius| Torus {
            minor_radius,
            major_radius,
        };
        for (axis, direction, rotation) in axes {
            if mode == TransformGizmoMode::Rotate {
                self.add(
                    torus(TUBE_RADIUS, ROTATE_RING_RADIUS),
                    axis,
                    Transform::from_rotation(rotation),
                );
                continue;
            }
            self.add(
                Cylinder::new(SHAFT_RADIUS, SHAFT_LENGTH),
                axis,
                Transform::from_translation(direction * (AXIS_START_OFFSET + SHAFT_LENGTH / 2.0))
                    .with_rotation(rotation),
            );
            let tip = Transform::from_translation(
                direction * (AXIS_START_OFFSET + SHAFT_LENGTH + CONE_HEIGHT / 2.0),
            );
            if mode == TransformGizmoMode::Scale {
                self.add(Cuboid::from_length(SCALE_CUBE_SIZE), axis, tip);
            } else {
                let cone = Cone::new(CONE_RADIUS, CONE_HEIGHT);
                self.add(cone, axis, tip.with_rotation(rotation));
            }
        }
        let view: Mesh = match mode {
            TransformGizmoMode::Translate => torus(VIEW_CIRCLE_MINOR, VIEW_CIRCLE_MAJOR).into(),
            TransformGizmoMode::Rotate => torus(VIEW_RING_MINOR, VIEW_RING_MAJOR).into(),
            TransformGizmoMode::Scale => Cuboid::from_length(SCALE_CUBE_SIZE * 1.5).into(),
        };
        self.add(view, TransformGizmoAxis::View, Transform::IDENTITY);
        start..self.indices.len() as u32
    }
}

/// The pipeline belongs to the last render device when this runs again.
fn clear_transform_gizmo_pipeline(mut commands: Commands) {
    commands.remove_resource::<TransformGizmoPipeline>();
}

fn init_transform_gizmo_pipeline(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    pipeline_cache: Res<PipelineCache>,
    blit_pipeline: Res<BlitPipeline>,
    asset_server: Res<AssetServer>,
) {
    let mut geometry = HandleGeometry::default();
    let ranges = [
        TransformGizmoMode::Translate,
        TransformGizmoMode::Rotate,
        TransformGizmoMode::Scale,
    ]
    .map(|mode| geometry.add_mode(mode));
    let buffer = |label, contents, usage| {
        render_device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some(label),
            contents,
            usage,
        })
    };

    let layout = BindGroupLayoutDescriptor::new(
        "transform_gizmo_bind_group_layout",
        &BindGroupLayoutEntries::single(
            ShaderStages::VERTEX,
            uniform_buffer::<TransformGizmoUniform>(true),
        ),
    );
    let shader = load_embedded_asset!(asset_server.as_ref(), "transform_gizmo.wesl");
    let pipeline = pipeline_cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("transform_gizmo_pipeline".into()),
        layout: vec![layout.clone()],
        vertex: VertexState {
            shader: shader.clone(),
            buffers: vec![VertexBufferLayout::from_vertex_formats(
                VertexStepMode::Vertex,
                [VertexFormat::Float32x4],
            )],
            ..default()
        },
        depth_stencil: Some(DepthStencilState {
            format: CORE_3D_DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::GreaterEqual),
            stencil: default(),
            bias: default(),
        }),
        multisample: MultisampleState {
            count: SAMPLE_COUNT,
            ..default()
        },
        fragment: Some(FragmentState {
            shader,
            targets: vec![Some(COLOR_FORMAT.into())],
            ..default()
        }),
        ..default()
    });
    commands.insert_resource(TransformGizmoPipeline {
        layout,
        pipeline,
        vertices: buffer(
            "transform_gizmo_vertices",
            cast_slice(&geometry.vertices),
            BufferUsages::VERTEX,
        ),
        indices: buffer(
            "transform_gizmo_indices",
            cast_slice(&geometry.indices),
            BufferUsages::INDEX,
        ),
        ranges,
        blend_layout: blit_pipeline.layout.clone(),
        blend_vertex: blit_pipeline.fullscreen_shader.to_vertex_state(),
        blend_shader: load_embedded_asset!(asset_server.as_ref(), "transform_gizmo_blend.wesl"),
    });
}

fn scale_color(color: Color, factor: f32) -> Color {
    let color = color.to_srgba();
    Color::srgb(
        (color.red * factor).min(1.0),
        (color.green * factor).min(1.0),
        (color.blue * factor).min(1.0),
    )
}

fn handle_colors(state: &TransformGizmoState) -> [Color; 4] {
    let highlighted = if state.active {
        state.axis
    } else {
        state.hovered_axis
    };
    [
        (TransformGizmoAxis::X, COLOR_X),
        (TransformGizmoAxis::Y, COLOR_Y),
        (TransformGizmoAxis::Z, COLOR_Z),
        (TransformGizmoAxis::View, COLOR_VIEW),
    ]
    .map(|(axis, color)| {
        if highlighted == Some(axis) {
            scale_color(color, 1.4)
        } else if state.active {
            scale_color(color, INACTIVE_ALPHA)
        } else {
            color
        }
    })
}

fn extract_transform_gizmo(
    mut commands: Commands,
    focus: Extract<Option<Single<&GlobalTransform, With<TransformGizmoFocus>>>>,
    marked_cameras: Extract<Query<(Entity, &Camera, &GlobalTransform), With<TransformGizmoCamera>>>,
    all_cameras: Extract<Query<(Entity, &Camera, &GlobalTransform), Without<ShowTransformGizmo>>>,
    showing_cameras: Extract<Query<(Entity, &Camera, &GlobalTransform), With<ShowTransformGizmo>>>,
    render_entities: Extract<Query<RenderEntity>>,
    settings: Extract<Option<Res<TransformGizmoSettings>>>,
    state: Extract<Option<Res<TransformGizmoState>>>,
    shown: Query<Entity, With<ExtractedTransformGizmo>>,
    is_used: Option<Res<TransformGizmoIsUsed>>,
) {
    for view in &shown {
        commands
            .entity(view)
            .remove::<(ExtractedTransformGizmo, ViewTransformGizmo)>();
    }
    if settings.is_some() && is_used.is_none() {
        commands.insert_resource(TransformGizmoIsUsed);
    }
    let (Some(focus), Some(settings), Some(state)) = (&*focus, &*settings, &*state) else {
        return;
    };
    let colors = handle_colors(state);
    let rotation = gizmo_rotation(focus, effective_space(settings));
    let translation = focus.translation();
    let gizmo_camera = bevy_gizmos::resolve_gizmo_camera!(marked_cameras, all_cameras);
    for (entity, camera, camera_transform) in gizmo_camera.into_iter().chain(&showing_cameras) {
        let Ok(view) = render_entities.get(entity) else {
            continue;
        };
        let size = camera.physical_viewport_size().unwrap_or_default();
        if !camera.is_active || size.min_element() == 0 {
            continue;
        }
        let scale = if settings.screen_scale_factor > 0.0 {
            (camera_transform.translation() - translation).length() * settings.screen_scale_factor
        } else {
            1.0
        };
        let world_from_gizmo = Transform {
            translation,
            rotation,
            scale: Vec3::splat(scale),
        };
        let view_rotation = match settings.mode {
            TransformGizmoMode::Translate | TransformGizmoMode::Rotate => {
                camera_transform.rotation() * Quat::from_rotation_x(core::f32::consts::FRAC_PI_2)
            }
            TransformGizmoMode::Scale => rotation,
        };
        commands.entity(view).insert(ExtractedTransformGizmo {
            mode: settings.mode,
            world_from_gizmo,
            world_from_view_handle: world_from_gizmo.with_rotation(view_rotation),
            colors,
        });
    }
}

fn prepare_transform_gizmo(
    mut commands: Commands,
    views: Query<(
        Entity,
        &ExtractedTransformGizmo,
        &ExtractedCamera,
        &ExtractedView,
        Option<&ResolvedCompositingSpace>,
    )>,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    pipeline_cache: Res<PipelineCache>,
    gizmo_pipeline: Res<TransformGizmoPipeline>,
    mut blend_pipelines: ResMut<SpecializedRenderPipelines<TransformGizmoPipeline>>,
    mut texture_cache: ResMut<TextureCache>,
    mut uniforms: ResMut<TransformGizmoUniforms>,
) {
    uniforms.0.clear();
    for (entity, gizmo, camera, view, space) in &views {
        let Some(size) = camera.physical_viewport_size else {
            continue;
        };
        let clip_from_world = view.clip_from_world.unwrap_or_else(|| {
            view.clip_from_view * Mat4::from(view.world_from_view.affine().inverse())
        });
        let uniform_offset = uniforms.0.push(&TransformGizmoUniform {
            clip_from_gizmo: clip_from_world * gizmo.world_from_gizmo.to_matrix(),
            clip_from_view_handle: clip_from_world * gizmo.world_from_view_handle.to_matrix(),
            colors: gizmo.colors.map(|color| color.to_linear().to_vec4()),
        });
        let blend = blend_pipelines.specialize(
            &pipeline_cache,
            &gizmo_pipeline,
            (view.target_format, ResolvedCompositingSpace::space(space)),
        );
        let attachment = TextureUsages::RENDER_ATTACHMENT;
        let mut texture = |label, sample_count, format, usage| {
            texture_cache.get(
                &render_device,
                TextureDescriptor {
                    label: Some(label),
                    size: size.to_extents(),
                    mip_level_count: 1,
                    sample_count,
                    dimension: TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                },
            )
        };
        commands.entity(entity).insert(ViewTransformGizmo {
            mode: gizmo.mode,
            uniform_offset,
            color: texture(
                "transform_gizmo_color",
                SAMPLE_COUNT,
                COLOR_FORMAT,
                attachment,
            ),
            resolved: texture(
                "transform_gizmo_resolved",
                1,
                COLOR_FORMAT,
                attachment | TextureUsages::TEXTURE_BINDING,
            ),
            depth: texture(
                "transform_gizmo_depth",
                SAMPLE_COUNT,
                CORE_3D_DEPTH_FORMAT,
                attachment,
            ),
            blend,
        });
    }
    uniforms.0.write_buffer(&render_device, &render_queue);
}

/// Draws the handles over the main texture of a view.
///
/// It is in [`Core3d`] and [`Core2d`]. Add it to the schedule of a camera that has its own, after
/// tonemapping and before the UI.
pub fn transform_gizmo_pass(
    view: ViewQuery<(&ExtractedCamera, &ViewTarget, &ViewTransformGizmo)>,
    gizmo_pipeline: Option<Res<TransformGizmoPipeline>>,
    uniforms: Res<TransformGizmoUniforms>,
    blit_pipeline: Res<BlitPipeline>,
    pipeline_cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (camera, target, gizmo) = view.into_inner();
    let Some(gizmo_pipeline) = gizmo_pipeline else {
        return;
    };
    let (Some(pipeline), Some(blend), Some(uniforms)) = (
        pipeline_cache.get_render_pipeline(gizmo_pipeline.pipeline),
        pipeline_cache.get_render_pipeline(gizmo.blend),
        uniforms.0.binding(),
    ) else {
        return;
    };
    let uniforms = ctx.render_device().create_bind_group(
        "transform_gizmo_bind_group",
        &pipeline_cache.get_bind_group_layout(&gizmo_pipeline.layout),
        &BindGroupEntries::single(uniforms),
    );
    let handles = blit_pipeline.create_bind_group(
        ctx.render_device(),
        &gizmo.resolved.default_view,
        &pipeline_cache,
    );

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let time_span = diagnostics.time_span(ctx.command_encoder(), "transform_gizmo");
    {
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("transform_gizmo_handles"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &gizmo.color.default_view,
                depth_slice: None,
                resolve_target: Some(&gizmo.resolved.default_view),
                ops: Operations {
                    load: LoadOp::Clear(default()),
                    store: StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &gizmo.depth.default_view,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(0.0),
                    store: StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..default()
        });
        pass.set_render_pipeline(pipeline);
        pass.set_bind_group(0, &uniforms, &[gizmo.uniform_offset]);
        pass.set_vertex_buffer(0, gizmo_pipeline.vertices.slice(..));
        pass.set_index_buffer(gizmo_pipeline.indices.slice(..), IndexFormat::Uint32);
        let range = gizmo_pipeline.ranges[gizmo.mode as usize].clone();
        pass.draw_indexed(range, 0, 0..1);
    }
    {
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("transform_gizmo_blend"),
            color_attachments: &[Some(target.get_unsampled_color_attachment())],
            ..default()
        });
        if let Some(viewport) = &camera.viewport {
            pass.set_camera_viewport(viewport);
        }
        pass.set_render_pipeline(blend);
        pass.set_bind_group(0, &handles, &[]);
        pass.draw(0..3, 0..1);
    }
    time_span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_app::PreUpdate;
    use bevy_camera::{
        Camera3d, OrthographicProjection, PerspectiveProjection, Projection, RenderTargetInfo,
        ScalingMode, Viewport,
    };
    use bevy_ecs::{system::RunSystemOnce, world::World};
    use bevy_gizmos::transform_gizmo::TransformGizmoPlugin;
    use bevy_input::{mouse::MouseButton, ButtonInput};
    use bevy_math::UVec2;
    use bevy_render::MainWorld;
    use bevy_transform::TransformPlugin;
    use bevy_window::{PrimaryWindow, Window};
    use core::mem;

    const SIZE: UVec2 = UVec2::new(400, 300);

    fn compute_projections(mut cameras: Query<(&mut Camera, &mut Projection)>) {
        for (mut camera, mut projection) in &mut cameras {
            projection.update(SIZE.x as f32, SIZE.y as f32);
            camera.computed.clip_from_view = projection.get_clip_from_view();
            camera.computed.target_info = Some(RenderTargetInfo {
                physical_size: SIZE,
                scale_factor: 1.0,
            });
        }
    }

    struct TestApp {
        app: App,
        render_world: World,
    }

    impl TestApp {
        fn new() -> Self {
            let mut app = App::new();
            app.add_plugins((TransformPlugin, TransformGizmoPlugin))
                .init_resource::<ButtonInput<MouseButton>>()
                .add_systems(PreUpdate, compute_projections);
            app.world_mut()
                .spawn((TransformGizmoFocus, Transform::default()));
            let mut render_world = World::new();
            render_world.init_resource::<MainWorld>();
            Self { app, render_world }
        }

        fn spawn_camera(&mut self) -> Entity {
            let view = self.render_world.spawn_empty().id();
            self.app
                .world_mut()
                .spawn((
                    Camera3d::default(),
                    Transform::from_xyz(0.0, 0.0, 5.0),
                    RenderEntity::from(view),
                ))
                .id()
        }

        fn update(&mut self) {
            self.app.update();
            let main_world = self.app.world_mut();
            mem::swap(
                main_world,
                &mut self.render_world.resource_mut::<MainWorld>(),
            );
            self.render_world
                .run_system_once(extract_transform_gizmo)
                .unwrap();
            mem::swap(
                main_world,
                &mut self.render_world.resource_mut::<MainWorld>(),
            );
        }

        fn gizmo(&self, camera: Entity) -> Option<&ExtractedTransformGizmo> {
            let view = self.app.world().get::<RenderEntity>(camera).unwrap().id();
            self.render_world.get(view)
        }

        /// Puts the pointer on the handle for the X axis, where `camera` draws it.
        fn point_at_x_handle(&mut self, camera: Entity) {
            let gizmo = self.gizmo(camera).unwrap();
            let drawn = gizmo.world_from_gizmo * (Vec3::X * (AXIS_START_OFFSET + SHAFT_LENGTH));
            let world = self.app.world_mut();
            let camera = world.entity(camera);
            let position = camera
                .get::<Camera>()
                .unwrap()
                .world_to_viewport(camera.get().unwrap(), drawn)
                .unwrap();
            let mut window = Window {
                resolution: SIZE.into(),
                ..default()
            };
            window.set_cursor_position(Some(position));
            world.spawn((window, PrimaryWindow));
            self.update();
        }

        fn hovered(&self) -> Option<TransformGizmoAxis> {
            let state = self.app.world().resource::<TransformGizmoState>();
            state.hovered_axis
        }
    }

    #[test]
    fn a_single_camera_draws_the_handles_while_something_has_the_focus() {
        let mut app = TestApp::new();
        let camera = app.spawn_camera();
        app.update();
        assert!(app.gizmo(camera).is_some());

        let world = app.app.world_mut();
        let focused = world
            .query_filtered::<Entity, With<TransformGizmoFocus>>()
            .single(world)
            .unwrap();
        world.despawn(focused);
        app.update();
        assert!(app.gizmo(camera).is_none());
    }

    #[test]
    fn only_the_marked_camera_of_several_draws_the_handles() {
        let mut app = TestApp::new();
        let cameras = [app.spawn_camera(), app.spawn_camera()];
        app.update();
        assert!(cameras.iter().all(|camera| app.gizmo(*camera).is_none()));

        app.app
            .world_mut()
            .entity_mut(cameras[1])
            .insert(TransformGizmoCamera);
        app.update();
        assert!(app.gizmo(cameras[0]).is_none());
        assert!(app.gizmo(cameras[1]).is_some());
    }

    #[test]
    fn a_camera_can_show_the_handles_of_another_one() {
        let mut app = TestApp::new();
        let (camera, other) = (app.spawn_camera(), app.spawn_camera());
        let world = app.app.world_mut();
        world.entity_mut(camera).insert(TransformGizmoCamera);
        world
            .entity_mut(other)
            .insert((ShowTransformGizmo, Transform::from_xyz(0.0, 0.0, 10.0)));
        app.update();
        let [scale, other_scale] =
            [camera, other].map(|camera| app.gizmo(camera).unwrap().world_from_gizmo.scale);
        assert_eq!(scale * 2.0, other_scale);
    }

    #[test]
    fn a_camera_that_only_shows_the_handles_does_not_replace_the_only_other_one() {
        let mut app = TestApp::new();
        let (camera, other) = (app.spawn_camera(), app.spawn_camera());
        let world = app.app.world_mut();
        world
            .entity_mut(other)
            .insert((ShowTransformGizmo, Transform::from_xyz(5.0, 0.0, 0.0)));
        app.update();
        assert!(app.gizmo(camera).is_some());
        assert!(app.gizmo(other).is_some());
        app.point_at_x_handle(camera);
        assert_eq!(app.hovered(), Some(TransformGizmoAxis::X));

        let world = app.app.world_mut();
        world.entity_mut(other).insert(TransformGizmoCamera);
        app.update();
        assert!(app.gizmo(camera).is_none());
        assert!(app.gizmo(other).is_some());
        assert_eq!(app.hovered(), None);
    }

    #[test]
    fn an_inactive_camera_draws_no_handles() {
        let mut app = TestApp::new();
        let camera = app.spawn_camera();
        app.update();
        app.app
            .world_mut()
            .get_mut::<Camera>(camera)
            .unwrap()
            .is_active = false;
        app.update();
        assert!(app.gizmo(camera).is_none());
    }

    #[test]
    fn an_empty_viewport_has_no_handles() {
        let mut app = TestApp::new();
        let camera = app.spawn_camera();
        for (size, is_drawn) in [((0, 300), false), ((400, 0), false), ((1, 1), true)] {
            let world = app.app.world_mut();
            world.get_mut::<Camera>(camera).unwrap().viewport = Some(Viewport {
                physical_size: size.into(),
                ..default()
            });
            app.update();
            assert_eq!(app.gizmo(camera).is_some(), is_drawn, "{size:?}");
        }
    }

    #[test]
    fn the_pointer_hovers_a_handle_where_it_is_drawn() {
        for projection in [
            Projection::Perspective(PerspectiveProjection {
                fov: 1.5,
                ..default()
            }),
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::FixedVertical {
                    viewport_height: 6.0,
                },
                ..OrthographicProjection::default_3d()
            }),
        ] {
            let mut app = TestApp::new();
            let camera = app.spawn_camera();
            app.app.world_mut().entity_mut(camera).insert(projection);
            app.update();

            let gizmo = app.gizmo(camera).unwrap().clone();
            assert_eq!(gizmo.colors[TransformGizmoAxis::X as usize], COLOR_X);
            app.point_at_x_handle(camera);
            assert_eq!(app.hovered(), Some(TransformGizmoAxis::X));
            let gizmo = app.gizmo(camera).unwrap();
            assert_ne!(gizmo.colors[TransformGizmoAxis::X as usize], COLOR_X);
        }
    }

    #[test]
    fn the_pointer_hovers_the_view_ring_where_it_is_drawn() {
        let mut app = TestApp::new();
        app.app
            .world_mut()
            .resource_mut::<TransformGizmoSettings>()
            .mode = TransformGizmoMode::Rotate;
        let camera = app.spawn_camera();
        let transform = Transform::from_xyz(3.0, 4.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y);
        app.app.world_mut().entity_mut(camera).insert(transform);
        app.update();
        let drawn = app.gizmo(camera).unwrap().world_from_view_handle;
        let cursor = app
            .app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        for turn in 0..8 {
            let direction = Quat::from_rotation_y(turn as f32) * Vec3::X;
            let world = app.app.world_mut();
            let camera = world.entity(camera);
            let position = camera
                .get::<Camera>()
                .unwrap()
                .world_to_viewport(
                    camera.get().unwrap(),
                    drawn * (direction * (VIEW_RING_MAJOR + 0.1)),
                )
                .unwrap();
            let mut window = world.get_mut::<Window>(cursor).unwrap();
            window.resolution = SIZE.into();
            window.set_cursor_position(Some(position));
            app.update();
            let state = app.app.world().resource::<TransformGizmoState>();
            assert_eq!(state.hovered_axis, Some(TransformGizmoAxis::View));
        }
    }

    #[test]
    fn every_mode_has_handles_for_all_axes() {
        let mut geometry = HandleGeometry::default();
        for mode in [
            TransformGizmoMode::Translate,
            TransformGizmoMode::Rotate,
            TransformGizmoMode::Scale,
        ] {
            let range = geometry.add_mode(mode);
            let indices = &geometry.indices[range.start as usize..range.end as usize];
            for axis in 0..4 {
                let used = indices
                    .iter()
                    .filter(|index| geometry.vertices[**index as usize][3] == axis as f32);
                assert_ne!(used.count(), 0);
            }
        }
    }
}
