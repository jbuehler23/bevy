//! The surfaces that things are placed on.

use bevy_camera::{visibility::RenderLayers, Camera};
use bevy_camera_controller::pan_orbit_camera::prelude::PanOrbitCamera;
use bevy_ecs::{
    entity::{Entity, EntityHashSet},
    system::{Query, SystemParam},
};
use bevy_math::{Dir3, Quat, Vec2, Vec3};
use bevy_picking::mesh_picking::ray_cast::{
    MeshRayCast, MeshRayCastSettings, RayCastVisibility, RayMeshHit,
};
use bevy_shape::Ray3d;
use bevy_transform::components::GlobalTransform;

/// How far from the camera the ground can be found.
const FARTHEST_GROUND: f32 = 1000.0;
/// The smallest upward part of the normal of a surface that something stands on. It is pushed away from
/// steeper ones.
pub(crate) const FLATTEST: f32 = 0.5;

/// A point that something can be placed at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SurfacePoint {
    pub(crate) point: Vec3,
    /// The direction away from the surface, or `None` for a point in the air.
    pub(crate) normal: Option<Vec3>,
}

/// Finds the surfaces of what is drawn, and the ground.
#[derive(SystemParam)]
pub(crate) struct Surfaces<'w, 's> {
    cameras: Query<
        'w,
        's,
        (
            &'static Camera,
            &'static GlobalTransform,
            &'static RenderLayers,
            &'static PanOrbitCamera,
        ),
    >,
    layers: Query<'w, 's, &'static RenderLayers>,
    ray_cast: MeshRayCast<'w, 's>,
}

impl Surfaces<'_, '_> {
    /// What is seen at `position` of a viewport, or in its middle: a drawn mesh, the ground, or else
    /// the air at the distance that the camera turns around. `ignored` meshes are looked through.
    pub(crate) fn seen(
        &mut self,
        camera: Entity,
        position: Option<Vec2>,
        ignored: &EntityHashSet,
    ) -> Option<SurfacePoint> {
        let (camera, transform, camera_layers, orbit) = self.cameras.get(camera).ok()?;
        let position = match position {
            Some(position) => position,
            None => camera.logical_viewport_size()? / 2.0,
        };
        let ray = camera.viewport_to_world(transform, position).ok()?;
        let seen = |entity: Entity| {
            let layers = self.layers.get(entity);
            !ignored.contains(&entity)
                && camera_layers.intersects(layers.unwrap_or(&RenderLayers::default()))
        };
        let settings = MeshRayCastSettings::default().with_filter(&seen);
        if let Some((_, hit)) = self.ray_cast.cast_ray(ray, &settings).first() {
            return Some(surface_of(hit, ray.direction));
        }
        let to_ground = -ray.origin.y / ray.direction.y;
        if to_ground > 0.0 && to_ground < FARTHEST_GROUND {
            let point = ray.origin + ray.direction * to_ground;
            return Some(SurfacePoint {
                point: point.with_y(0.0),
                normal: Some(Vec3::Y),
            });
        }
        let ahead = transform.forward().dot(*ray.direction).max(0.1);
        let distance = (orbit.last_anchor_depth.abs() as f32) / ahead;
        Some(SurfacePoint {
            point: ray.origin + ray.direction * distance,
            normal: None,
        })
    }

    /// The first surface that a ray from `origin` meets among the visible entities on `layers` that
    /// `is_met` allows.
    pub(crate) fn along(
        &mut self,
        origin: Vec3,
        direction: Dir3,
        layers: &RenderLayers,
        is_met: impl Fn(Entity) -> bool + Send + Sync,
    ) -> Option<SurfacePoint> {
        let filter = |entity: Entity| {
            let own = self.layers.get(entity);
            is_met(entity) && layers.intersects(own.unwrap_or(&RenderLayers::default()))
        };
        let settings = MeshRayCastSettings::default()
            .with_visibility(RayCastVisibility::Visible)
            .with_filter(&filter);
        let ray = Ray3d::new(origin, direction);
        let hits = self.ray_cast.cast_ray(ray, &settings);
        hits.first().map(|(_, hit)| surface_of(hit, direction))
    }

    /// The surface nearest to `surface` whose point is above or below `at`, no farther than `reach`.
    pub(super) fn beside(
        &mut self,
        surface: SurfacePoint,
        at: Vec2,
        reach: f32,
        camera: Entity,
        ignored: &EntityHashSet,
    ) -> SurfacePoint {
        let Some(normal) = surface.normal.filter(|normal| normal.y >= FLATTEST) else {
            return surface;
        };
        let by = at - Vec2::new(surface.point.x, surface.point.z);
        let height = surface.point.y - (normal.x * by.x + normal.z * by.y) / normal.y;
        let on_plane = Vec3::new(at.x, height, at.y);
        let layers = self.cameras.get(camera).map(|(_, _, layers, _)| layers);
        let layers = layers.cloned().unwrap_or_default();
        let found = self.along(on_plane + Vec3::Y * reach, Dir3::NEG_Y, &layers, |entity| {
            !ignored.contains(&entity)
        });
        found
            .filter(|found| (found.point.y - height).abs() <= reach)
            .unwrap_or(SurfacePoint {
                point: on_plane,
                normal: Some(normal),
            })
    }
}

fn surface_of(hit: &RayMeshHit, direction: Dir3) -> SurfacePoint {
    let of_triangle = hit
        .triangle
        .and_then(|[a, b, c]| (b - a).cross(c - a).try_normalize());
    let normal = of_triangle.or_else(|| hit.normal.try_normalize());
    let normal = normal.unwrap_or(-*direction);
    SurfacePoint {
        point: hit.point,
        normal: Some(if normal.dot(*direction) > 0.0 {
            -normal
        } else {
            normal
        }),
    }
}

/// The smallest turn after which `up` is `normal`.
pub(crate) fn turn_to(up: Vec3, normal: Vec3) -> Quat {
    match (up.try_normalize(), normal.try_normalize()) {
        (Some(up), Some(normal)) if up.dot(normal) < 1.0 - 1e-6 => {
            Quat::from_rotation_arc(up, normal)
        }
        _ => Quat::IDENTITY,
    }
}

/// Where something is that rests on a surface with the lower side of its bounds, and how it is turned.
/// `corners` are those of the bounds as seen from its origin, before the turn. With `up` the turn
/// brings that direction to the normal of the surface.
pub(super) fn rest_on(
    point: Vec3,
    normal: Vec3,
    up: Option<Vec3>,
    corners: &[Vec3],
) -> (Vec3, Quat) {
    let turn = up.map_or(Quat::IDENTITY, |up| turn_to(up, normal));
    let away = match up.is_none() && normal.y >= FLATTEST {
        true => Vec3::Y,
        false => normal,
    };
    let lowest = corners.iter().map(|corner| (turn * corner).dot(away));
    let lowest = lowest.reduce(f32::min).unwrap_or_default();
    (point - away * lowest, turn)
}
