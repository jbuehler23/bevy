use alloc::vec::Vec;
use core::f32::consts::FRAC_PI_2;

use bevy_asset::{AssetPath, AssetServer, Assets, Handle, UntypedAssetId, UntypedHandle};
use bevy_camera::{
    visibility::{InheritedVisibility, RenderLayers, Visibility},
    Camera, Camera3d, ClearColorConfig, Exposure, PerspectiveProjection, Projection, RenderTarget,
};
use bevy_color::Color;
use bevy_ecs::prelude::*;
use bevy_image::Image;
use bevy_inspector::entity_tree::InspectorUi;
use bevy_light::{AmbientLight, DirectionalLight, EnvironmentMapLight};
use bevy_math::{ops, EulerRot, Quat, UVec2, Vec2, Vec3};
use bevy_mesh::{Mesh, Mesh3d, MeshBuilder, Meshable};
use bevy_picking::{
    events::{PointerDrag, PointerScroll},
    pointer::PointerButton,
    Pickable,
};
use bevy_reflect::Reflect;
use bevy_render::{render_resource::TextureFormat, view::Tonemapping};
use bevy_scene_document::preview_of;
use bevy_shape::{Cuboid, Plane3d};
use bevy_transform::components::{GlobalTransform, Transform};
use bevy_ui::{widget::ImageNode, ComputedNode};

use super::value::{give_material, held_materials};
use crate::files::{corners, preview_sphere};

/// The render layer that only the preview is on.
const LAYER: usize = 200;
const FIELD_OF_VIEW: f32 = 0.5;
const EXPOSURE: Exposure = Exposure { ev100: 0.0 };
/// The largest picture in pixels.
const LARGEST: u32 = 1024;
/// A model with more meshes is not shown in the preview.
const MOST_MESHES: usize = 500;

/// Where the strongest light comes from, its strength, and that of the light from everywhere.
const LIGHTS: [(Vec3, f32, f32); 3] = [
    (Vec3::new(-0.6, 0.9, 0.8), 3.6, 1.0),
    (Vec3::new(0.9, 0.35, 0.1), 4.5, 0.35),
    (Vec3::new(-0.3, 0.6, -1.0), 5.0, 0.5),
];
const BACKGROUNDS: [Color; 3] = [
    Color::srgb(0.125, 0.13, 0.15),
    Color::srgb(0.42, 0.44, 0.47),
    Color::srgb(0.85, 0.86, 0.88),
];

/// What the Material panel shows a material on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum PreviewShape {
    /// A sphere.
    #[default]
    Sphere,
    /// A cube.
    Cube,
    /// A flat square.
    Plane,
    /// The selected object.
    Selected,
}

/// How the large preview of the Material panel looks.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct MaterialPreview {
    /// What the material is shown on.
    pub shape: PreviewShape,
    light: usize,
    background: usize,
    yaw: f32,
    pitch: f32,
    distance: f32,
}

impl Default for MaterialPreview {
    fn default() -> Self {
        Self {
            shape: PreviewShape::Sphere,
            light: 0,
            background: 0,
            yaw: 0.55,
            pitch: 0.4,
            distance: 1.0,
        }
    }
}

impl MaterialPreview {
    pub(super) fn next_light(&mut self) {
        self.light = (self.light + 1) % LIGHTS.len();
    }

    pub(super) fn next_background(&mut self) {
        self.background = (self.background + 1) % BACKGROUNDS.len();
    }
}

/// The node with the preview.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct PreviewNode;

/// The material and the object that the preview shows.
#[derive(Resource, Clone, Default)]
pub(super) struct Previewed {
    pub(super) material: Option<UntypedHandle>,
    /// The file that the material is the content of.
    pub(super) file: Option<String>,
    /// The entity of the preview of a scene that [`PreviewShape::Selected`] shows.
    pub(super) object: Option<Entity>,
}

#[derive(Clone, Debug, PartialEq)]
struct ShownKey {
    shape: PreviewShape,
    material: Option<UntypedAssetId>,
    parts: Vec<(UntypedAssetId, Option<UntypedAssetId>, GlobalTransform)>,
}

/// The root of what the preview draws.
#[derive(Component)]
pub(super) struct PreviewRoot {
    camera: Entity,
    light: Entity,
    size: UVec2,
    shown: Option<ShownKey>,
    parts: Vec<Entity>,
}

pub(super) fn turn_preview(mut drag: On<PointerDrag>, mut preview: ResMut<MaterialPreview>) {
    if drag.button == PointerButton::Primary {
        drag.propagate(false);
        preview.yaw -= drag.delta.x * 0.01;
        preview.pitch = (preview.pitch + drag.delta.y * 0.01).clamp(-1.5, 1.5);
    }
}

pub(super) fn zoom_preview(mut scroll: On<PointerScroll>, mut preview: ResMut<MaterialPreview>) {
    scroll.propagate(false);
    let factor = if scroll.y > 0.0 { 0.9 } else { 1.1 };
    preview.distance = (preview.distance * factor).clamp(0.3, 3.0);
}

/// Draws the preview into its node while that can be seen.
pub(super) fn draw_preview(
    world: &mut World,
    nodes: &mut QueryState<
        (Entity, &ComputedNode, Option<&InheritedVisibility>),
        With<PreviewNode>,
    >,
    roots: &mut QueryState<Entity, With<PreviewRoot>>,
) {
    let node = nodes.iter(world).find(|(_, node, visibility)| {
        node.size().min_element() >= 1.0 && visibility.is_none_or(|it| it.get())
    });
    let node = node.map(|(node, computed, _)| (node, computed.size()));
    let root = roots.iter(world).next();
    let has_material = world.resource::<Previewed>().material.is_some();
    let Some((node, size)) = node.filter(|_| has_material) else {
        if let Some(root) = root {
            set_active(world, root, false);
        }
        return;
    };
    let size = drawn_size(size);
    let root = root.unwrap_or_else(|| spawn_root(world));
    let image = world.get::<ImageNode>(node).map(|image| image.image.id());
    let is_known = image.is_some_and(|image| world.resource::<Assets<Image>>().contains(image));
    if world.get::<PreviewRoot>(root).unwrap().size != size || !is_known {
        let format = TextureFormat::Rgba8UnormSrgb;
        let target = Image::new_target_texture(size.x, size.y, format, None);
        let target = world.resource_mut::<Assets<Image>>().add(target);
        world
            .entity_mut(node)
            .insert(ImageNode::new(target.clone()));
        let mut root = world.get_mut::<PreviewRoot>(root).unwrap();
        root.size = size;
        let camera = root.camera;
        world
            .entity_mut(camera)
            .insert(RenderTarget::Image(target.into()));
    }
    show_object(world, root);
    place_camera(world, root);
    set_active(world, root, true);
}

fn drawn_size(size: Vec2) -> UVec2 {
    let scale = (LARGEST as f32 / size.max_element()).min(1.0);
    (size * scale).round().as_uvec2().max(UVec2::ONE)
}

fn set_active(world: &mut World, root: Entity, is_active: bool) {
    let camera = world.get::<PreviewRoot>(root).map(|root| root.camera);
    let camera = camera.and_then(|camera| world.get_mut::<Camera>(camera));
    if let Some(mut camera) = camera.filter(|camera| camera.is_active != is_active) {
        camera.is_active = is_active;
    }
}

fn spawn_root(world: &mut World) -> Entity {
    let light = world.spawn((
        Name::new("Material Preview Light"),
        InspectorUi,
        DirectionalLight::default(),
        Transform::default(),
        RenderLayers::from_layers(&[LAYER]),
    ));
    let light = light.id();
    let sky = Color::srgb(0.95, 0.97, 1.0);
    let middle = Color::srgb(0.42, 0.44, 0.48);
    let ground = Color::srgb(0.16, 0.15, 0.14);
    let mut images = world.resource_mut::<Assets<Image>>();
    let around = EnvironmentMapLight::hemispherical_gradient(&mut images, sky, middle, ground);
    let camera = world.spawn((
        Name::new("Material Preview Camera"),
        InspectorUi,
        Camera3d::default(),
        Camera {
            order: isize::MIN + 100,
            is_active: false,
            ..Default::default()
        },
        RenderLayers::from_layers(&[LAYER]),
        Tonemapping::Linear,
        EXPOSURE,
        AmbientLight {
            brightness: 0.0,
            ..Default::default()
        },
        around,
    ));
    let camera = camera.id();
    let root = PreviewRoot {
        camera,
        light,
        size: UVec2::ZERO,
        shown: None,
        parts: Vec::new(),
    };
    let root = world.spawn((
        Name::new("Material Preview"),
        InspectorUi,
        root,
        Transform::default(),
        Visibility::Visible,
    ));
    root.id()
}

/// A mesh of the object in the scene with its material.
struct Part {
    mesh: Handle<Mesh>,
    material: Option<UntypedHandle>,
    transform: GlobalTransform,
}

fn parts_of(world: &World, object: Entity) -> Vec<Part> {
    let base = world.get::<GlobalTransform>(object).copied();
    let base = base.unwrap_or_default();
    let mut parts = Vec::new();
    let mut waiting = Vec::from([object]);
    while let Some(entity) = waiting.pop() {
        waiting.extend(world.get::<Children>(entity).into_iter().flatten());
        let transform = world.get::<GlobalTransform>(entity).copied();
        if let (Some(mesh), Some(transform)) = (world.get::<Mesh3d>(entity), transform) {
            let material = held_materials(world, entity).into_iter().next();
            parts.push(Part {
                mesh: mesh.0.clone(),
                material: material.map(|material| material.handle),
                transform: transform.reparented_to(&base).into(),
            });
        }
        if parts.len() > MOST_MESHES {
            return Vec::new();
        }
    }
    parts
}

fn shape_mesh(shape: PreviewShape) -> Mesh {
    let mut mesh = match shape {
        PreviewShape::Sphere | PreviewShape::Selected => return preview_sphere(),
        PreviewShape::Cube => Cuboid::from_length(0.8).mesh().build(),
        PreviewShape::Plane => Plane3d::new(Vec3::Y, Vec2::splat(0.55)).mesh().build(),
    };
    let _ = mesh.generate_tangents();
    mesh
}

fn show_object(world: &mut World, root: Entity) {
    let Previewed {
        material,
        file,
        object,
    } = world.resource::<Previewed>().clone();
    let shape = world.resource::<MaterialPreview>().shape;
    let object = object.filter(|_| shape == PreviewShape::Selected);
    let object = object.filter(|object| world.get_entity(*object).is_ok());
    let mut parts = object.map_or_else(Vec::new, |object| parts_of(world, object));
    let file = file.map(AssetPath::from);
    let assets = world.resource::<AssetServer>();
    let is_same = |own: &UntypedHandle, other: &UntypedHandle| {
        own.id() == other.id() || file.is_some() && assets.get_path(own.id()) == file
    };
    if let Some(material) = &material {
        let is_used = parts.iter().any(|part| {
            let own = part.material.as_ref();
            own.is_some_and(|own| is_same(own, material))
        });
        for part in &mut parts {
            if !is_used {
                part.material = Some(material.clone());
            }
        }
    }
    let key = ShownKey {
        shape,
        material: material.as_ref().map(UntypedHandle::id),
        parts: parts
            .iter()
            .map(|part| {
                let material = part.material.as_ref().map(UntypedHandle::id);
                (part.mesh.id().untyped(), material, part.transform)
            })
            .collect(),
    };
    let mut shown = world.get_mut::<PreviewRoot>(root).unwrap();
    if shown.shown.as_ref() == Some(&key) {
        return;
    }
    shown.shown = Some(key);
    for part in core::mem::take(&mut shown.parts) {
        world.entity_mut(part).despawn();
    }
    if parts.is_empty() {
        let mesh = world.resource_mut::<Assets<Mesh>>().add(shape_mesh(shape));
        parts.push(Part {
            mesh,
            material,
            transform: GlobalTransform::IDENTITY,
        });
    }
    let parts = parts.into_iter().map(|part| {
        let spawned = world.spawn((
            InspectorUi,
            Mesh3d(part.mesh),
            part.transform.compute_transform(),
            RenderLayers::from_layers(&[LAYER]),
            Pickable::IGNORE,
            ChildOf(root),
        ));
        let spawned = spawned.id();
        if let Some(material) = part.material {
            give_material(world, spawned, &material);
        }
        spawned
    });
    let parts = parts.collect();
    world.get_mut::<PreviewRoot>(root).unwrap().parts = parts;
}

fn place_camera(world: &mut World, root: Entity) {
    let preview = world.resource::<MaterialPreview>().clone();
    let shown = world.get::<PreviewRoot>(root).unwrap();
    let (camera, light, size) = (shown.camera, shown.light, shown.size);
    let corners = corners(world, &shown.parts);
    let min = corners.iter().copied().reduce(Vec3::min);
    let max = corners.iter().copied().reduce(Vec3::max);
    let (Some(min), Some(max)) = (min, max) else {
        return;
    };
    let middle = (min + max) / 2.0;
    let radius = match preview.shape {
        PreviewShape::Selected => (max - min).length() / 2.0,
        PreviewShape::Sphere => 0.66,
        PreviewShape::Cube | PreviewShape::Plane => 0.64,
    };
    let radius = radius.max(0.001);
    let aspect_ratio = size.x as f32 / size.y as f32;
    let half = ops::atan(ops::tan(FIELD_OF_VIEW / 2.0) * aspect_ratio.min(1.0));
    let distance = radius / ops::sin(half) * preview.distance;
    let pitch = preview.pitch.clamp(-FRAC_PI_2, FRAC_PI_2);
    let rotation = Quat::from_euler(EulerRot::YXZ, preview.yaw, -pitch, 0.0);
    let transform = Transform {
        translation: middle + rotation * Vec3::Z * distance,
        rotation,
        ..Default::default()
    };
    let projection = PerspectiveProjection {
        fov: FIELD_OF_VIEW,
        aspect_ratio,
        near: (distance * 0.02).max(0.0001),
        far: distance + radius * 4.0,
        ..Default::default()
    };
    let (from, illuminance, around) = LIGHTS[preview.light];
    let background = ClearColorConfig::Custom(BACKGROUNDS[preview.background]);
    let mut entity = world.entity_mut(camera);
    entity.insert((transform, Projection::Perspective(projection)));
    entity.get_mut::<Camera>().unwrap().clear_color = background;
    entity.get_mut::<EnvironmentMapLight>().unwrap().intensity = around;
    world.entity_mut(light).insert((
        DirectionalLight {
            illuminance,
            ..Default::default()
        },
        Transform::from_translation(from).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

/// The entity of the preview of a scene that draws `entity`.
pub(super) fn object_of(world: &World, entity: Entity) -> Option<Entity> {
    preview_of(world, entity)
}
