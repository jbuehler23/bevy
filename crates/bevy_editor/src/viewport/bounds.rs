//! The boxes around what is drawn, in the world and on the screen.

use bevy_camera::primitives::Aabb;
use bevy_math::{Mat4, Rect, Vec2, Vec3, Vec4};
use bevy_transform::components::GlobalTransform;

/// How far a camera without a near plane sees up close.
const NEAREST: f32 = 1e-3;

/// The corners of `aabb` in the world. Two of them share an edge if one bit of their index differs.
pub(super) fn corners(aabb: &Aabb, transform: &GlobalTransform) -> [Vec3; 8] {
    core::array::from_fn(|corner| {
        let sign = |bit: usize| if corner & bit == 0 { -1.0 } else { 1.0 };
        let offset = Vec3::new(sign(1), sign(2), sign(4)) * Vec3::from(aabb.half_extents);
        transform.transform_point(Vec3::from(aabb.center) + offset)
    })
}

/// Whether the box with these `corners` touches the rectangle `area` on a screen of the given `size`.
pub(super) fn is_in_area(
    corners: [Vec3; 8],
    clip_from_world: Mat4,
    near: Option<f32>,
    size: Vec2,
    area: Rect,
) -> bool {
    let near = near.unwrap_or(NEAREST);
    let corners = corners.map(|corner| clip_from_world * corner.extend(1.0));
    let mut points = [Vec2::ZERO; 20];
    let mut count = 0;
    let mut add = |point: Vec4| {
        let on_screen = Vec2::new(point.x, -point.y) / point.w * 0.5 + 0.5;
        points[count] = on_screen * size;
        count += 1;
    };
    for (index, corner) in corners.iter().enumerate() {
        if corner.w >= near {
            add(*corner);
        }
        for other in [1, 2, 4].map(|bit| index | bit) {
            let other = corners[other];
            if (corner.w < near) != (other.w < near) {
                add(corner.lerp(other, (near - corner.w) / (other.w - corner.w)));
            }
        }
    }
    let points = &points[..count];
    if points.is_empty() || !points.iter().all(|point| point.is_finite()) {
        return false;
    }
    let area_corners = [
        area.min,
        Vec2::new(area.max.x, area.min.y),
        area.max,
        Vec2::new(area.min.x, area.max.y),
    ];
    let is_apart = |axis: Vec2| {
        let (min, max) = extent(points, axis);
        let (area_min, area_max) = extent(&area_corners, axis);
        max < area_min || min > area_max
    };
    if is_apart(Vec2::X) || is_apart(Vec2::Y) {
        return false;
    }
    !points.iter().enumerate().any(|(index, from)| {
        points[index + 1..]
            .iter()
            .any(|to| is_apart((*to - *from).perp().normalize_or_zero()))
    })
}

fn extent(points: &[Vec2], axis: Vec2) -> (f32, f32) {
    points
        .iter()
        .map(|point| point.dot(axis))
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), at| {
            (min.min(at), max.max(at))
        })
}
