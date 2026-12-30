//! The boxes around what is drawn, in the world and on the screen.

use bevy_camera::primitives::Aabb;
use bevy_math::{Mat4, Rect, Vec2, Vec3, Vec4};
use bevy_transform::components::GlobalTransform;

/// The corners of `aabb` in the world. Two of them share an edge if one bit of their index differs.
pub(crate) fn corners(aabb: &Aabb, transform: &GlobalTransform) -> [Vec3; 8] {
    core::array::from_fn(|corner| {
        let sign = |bit: usize| if corner & bit == 0 { -1.0 } else { 1.0 };
        let offset = Vec3::new(sign(1), sign(2), sign(4)) * Vec3::from(aabb.half_extents);
        transform.transform_point(Vec3::from(aabb.center) + offset)
    })
}

/// A box as a camera sees it. What is in front of its near plane is cut off.
pub(super) struct Silhouette {
    points: [Vec2; 20],
    count: usize,
}

impl Silhouette {
    /// The box with these `corners` in the part of the screen the camera draws to, or `None` if it is
    /// not between the near and the far plane.
    pub(super) fn new(corners: [Vec3; 8], clip_from_world: Mat4, screen: Rect) -> Option<Self> {
        let corners = corners.map(|corner| clip_from_world * corner.extend(1.0));
        if corners.iter().all(|corner| corner.z < 0.0) {
            return None;
        }
        let mut seen = Self {
            points: [Vec2::ZERO; 20],
            count: 0,
        };
        let mut add = |point: Vec4| {
            let on_screen = Vec2::new(point.x, -point.y) / point.w * 0.5 + 0.5;
            seen.points[seen.count] = screen.min + on_screen * screen.size();
            seen.count += 1;
        };
        let depth = |corner: Vec4| corner.w - corner.z;
        for (index, corner) in corners.iter().enumerate() {
            if depth(*corner) >= 0.0 {
                add(*corner);
            }
            for other in [1, 2, 4].map(|bit| index | bit) {
                let other = corners[other];
                let (from, to) = (depth(*corner), depth(other));
                if (from < 0.0) != (to < 0.0) {
                    add(corner.lerp(other, from / (from - to)));
                }
            }
        }
        let points = seen.points();
        (!points.is_empty() && points.iter().all(|point| point.is_finite())).then_some(seen)
    }

    fn points(&self) -> &[Vec2] {
        &self.points[..self.count]
    }

    /// Whether it touches the rectangle `area`.
    pub(super) fn touches(&self, area: Rect) -> bool {
        let points = self.points();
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

    /// The smallest rectangle around it.
    pub(super) fn rect(&self) -> Rect {
        let (left, right) = extent(self.points(), Vec2::X);
        let (top, bottom) = extent(self.points(), Vec2::Y);
        Rect::new(left, top, right, bottom)
    }
}

fn extent(points: &[Vec2], axis: Vec2) -> (f32, f32) {
    points
        .iter()
        .map(|point| point.dot(axis))
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), at| {
            (min.min(at), max.max(at))
        })
}
