use bevy_camera::visibility::RenderLayers;
use bevy_ecs::prelude::*;
use bevy_inspector::entity_tree::InspectorUi;
use bevy_light::{light_consts::lux, DirectionalLight, PointLight, RectLight, SpotLight};
use bevy_math::Vec3;
use bevy_scene_document::PreviewScene;
use bevy_transform::components::Transform;

use super::{EditorViewportCamera, GRID_LAYER};

/// The light an [`EditorViewportCamera`] carries while the open scene has none. Only the cameras of the
/// viewports have its render layer.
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
    lights: Query<(), (AnyLight, Without<ViewportLight>)>,
    cameras: Query<Entity, With<EditorViewportCamera>>,
    carried: Query<(Entity, &ChildOf), With<ViewportLight>>,
    mut commands: Commands,
) {
    if scenes.is_empty() || !lights.is_empty() {
        for (light, _) in &carried {
            commands.entity(light).despawn();
        }
        return;
    }
    for camera in &cameras {
        if carried.iter().any(|(_, parent)| parent.parent() == camera) {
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
            RenderLayers::layer(GRID_LAYER),
            ChildOf(camera),
        ));
    }
}
