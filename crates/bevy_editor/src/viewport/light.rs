use bevy_camera::visibility::RenderLayers;
use bevy_ecs::prelude::*;
use bevy_inspector::entity_tree::InspectorUi;
use bevy_light::{light_consts::lux, DirectionalLight, PointLight, RectLight, SpotLight};
use bevy_math::Vec3;
use bevy_scene_document::PreviewScene;
use bevy_transform::components::Transform;

use crate::scene::HiddenPreviews;

/// The render layer of the light that a camera of the editor carries while the open scene has none. Only
/// that camera has the layer.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct LightLayer(pub(crate) usize);

/// The light that a camera with a [`LightLayer`] carries.
#[derive(Component)]
pub(crate) struct ViewportLight;

type AnyLight = Or<(
    With<DirectionalLight>,
    With<PointLight>,
    With<SpotLight>,
    With<RectLight>,
)>;

pub(super) fn light_unlit_scene(
    scenes: Query<(), With<PreviewScene>>,
    lights: Query<Entity, (AnyLight, Without<InspectorUi>)>,
    hidden: Option<Res<HiddenPreviews>>,
    cameras: Query<(Entity, &LightLayer)>,
    carried: Query<(Entity, &ChildOf), With<ViewportLight>>,
    mut commands: Commands,
) {
    let is_hidden = |light| {
        hidden
            .as_ref()
            .is_some_and(|hidden| hidden.0.contains(&light))
    };
    if scenes.is_empty() || !lights.iter().all(is_hidden) {
        for (light, _) in &carried {
            commands.entity(light).despawn();
        }
        return;
    }
    for (entity, layer) in &cameras {
        if carried.iter().any(|(_, parent)| parent.parent() == entity) {
            continue;
        }
        commands.spawn((
            ViewportLight,
            InspectorUi,
            DirectionalLight {
                illuminance: lux::AMBIENT_DAYLIGHT / 2.0,
                ..Default::default()
            },
            Transform::from_xyz(-0.5, 1.0, 1.5).looking_at(Vec3::ZERO, Vec3::Y),
            RenderLayers::none().with(layer.0),
            ChildOf(entity),
        ));
    }
}
