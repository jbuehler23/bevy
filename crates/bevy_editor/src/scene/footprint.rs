//! Finds what is above and below the points that something stands on.

use alloc::vec::Vec;

use bevy_camera::primitives::Aabb;
use bevy_math::{Affine3A, Vec2, Vec3, Vec3Swizzles};
use bevy_mesh::{Indices, Mesh, PrimitiveTopology};
use bevy_transform::components::GlobalTransform;

use crate::viewport::{bounds::corners, surfaces::SurfacePoint};

/// How many points along each side of a footprint are looked at.
const SIDE: usize = 8;
/// How far the points at the edge are moved in, so that nothing lies on what is only beside it.
const EDGE: f32 = 0.001;
/// How far something can reach into the surface it falls on.
const TOLERANCE: f32 = 0.05;
/// How often something that went up is lifted out of what it is in then.
const MAX_LIFTS: usize = 8;

/// The triangles of a box with the corners in the order of [`corners`].
const BOX: [[usize; 3]; 12] = [
    [0, 1, 2],
    [1, 2, 3],
    [4, 5, 6],
    [5, 6, 7],
    [0, 1, 4],
    [1, 4, 5],
    [2, 3, 6],
    [3, 6, 7],
    [0, 2, 4],
    [2, 4, 6],
    [1, 3, 5],
    [3, 5, 7],
];

/// A vertical line through a part of a footprint.
struct Column {
    at: Vec2,
    /// The lowest point of what stands on the footprint.
    bottom: Option<f32>,
    surfaces: Vec<SurfacePoint>,
}

/// The area that something covers, seen from above.
pub(super) struct Footprint {
    min: Vec3,
    max: Vec3,
    cell: Vec2,
    /// One for each cell that something can stand on, and one below the origin.
    columns: [Option<Column>; SIDE * SIDE + 1],
}

impl Footprint {
    /// The footprint of something made of `points`.
    pub(super) fn new(points: &[Vec3], origin: Vec3) -> Self {
        let (min, max) = extent(points);
        let mut footprint = Self {
            min,
            max,
            cell: (max - min).xz() / SIDE as f32,
            columns: [const { None }; SIDE * SIDE + 1],
        };
        let mut lowest = [None::<Vec3>; SIDE * SIDE];
        for point in points {
            let [x, z] = footprint.cell_of(point.xz());
            let lowest = &mut lowest[x + SIDE * z];
            if lowest.is_none_or(|lowest| point.y < lowest.y) {
                *lowest = Some(*point);
            }
        }
        let is_flat = footprint.cell.min_element() <= 0.0;
        for (index, lowest) in lowest.into_iter().enumerate() {
            let cell = Vec2::new((index % SIDE) as f32, (index / SIDE) as f32);
            let middle = min.xz() + (cell + 0.5) * footprint.cell;
            if lowest.is_some() || !is_flat {
                let at = lowest.map_or(middle, Vec3Swizzles::xz);
                let bottom = lowest.map(|lowest| lowest.y);
                footprint.columns[index] = Some(footprint.column(at, bottom));
            }
        }
        footprint.columns[SIDE * SIDE] = Some(footprint.column(origin.xz(), None));
        footprint
    }

    fn column(&self, at: Vec2, bottom: Option<f32>) -> Column {
        let edge = Vec2::splat(EDGE).min(self.cell * 0.5);
        Column {
            at: match self.contains(at) {
                true => at.clamp(self.min.xz() + edge, self.max.xz() - edge),
                false => at,
            },
            bottom,
            surfaces: Vec::new(),
        }
    }

    fn contains(&self, at: Vec2) -> bool {
        at.cmpge(self.min.xz()).all() && at.cmple(self.max.xz()).all()
    }

    fn cell_of(&self, at: Vec2) -> [usize; 2] {
        let offset = at - self.min.xz();
        [(offset.x, self.cell.x), (offset.y, self.cell.y)].map(|(offset, size)| match size > 0.0 {
            true => ((offset / size) as usize).min(SIDE - 1),
            false => 0,
        })
    }

    /// Whether something in a box can hold what stands on the footprint.
    pub(super) fn is_over(&self, aabb: &Aabb, transform: &GlobalTransform) -> bool {
        let (min, max) = extent(&corners(aabb, transform));
        min.cmple(self.max).all() && max.xz().cmpge(self.min.xz()).all()
    }

    /// Calls `met` for each column that goes through a triangle, with the height there.
    fn cut(&mut self, triangle: [Vec3; 3], mut met: impl FnMut(&mut Column, f32)) {
        let [a, b, c] = triangle.map(Vec3Swizzles::xz);
        let (min, max) = (a.min(b).min(c) - EDGE, a.max(b).max(c) + EDGE);
        let ([left, near], [right, far]) = (self.cell_of(min), self.cell_of(max));
        let cells = (near..=far).flat_map(|z| (left..=right).map(move |x| x + SIDE * z));
        for index in cells.chain([SIDE * SIDE]) {
            let Some(column) = &mut self.columns[index] else {
                continue;
            };
            let at = column.at;
            let area = (b - a).perp_dot(c - a);
            let weights = Vec3::new(
                (b - at).perp_dot(c - at),
                (c - at).perp_dot(a - at),
                (a - at).perp_dot(b - at),
            ) / area;
            if weights.is_finite() && weights.min_element() >= -1e-5 {
                let height = weights.dot(Vec3::from_array(triangle.map(|corner| corner.y)));
                met(column, height);
            }
        }
    }

    /// Adds a part of what stands on the footprint. Without its triangles it counts as a box.
    pub(super) fn add_own(
        &mut self,
        mesh: Option<&Mesh>,
        aabb: Option<&Aabb>,
        at: &GlobalTransform,
    ) {
        let mut add = |triangle| {
            self.cut(triangle, |column, height| {
                column.bottom = Some(column.bottom.map_or(height, |bottom| bottom.min(height)));
            });
        };
        if let Some(mesh) = mesh.filter(|mesh| positions(mesh).is_some()) {
            each_triangle(mesh, &at.affine(), Vec2::NEG_INFINITY, Vec2::INFINITY, add);
        } else if let Some(aabb) = aabb {
            let corners = corners(aabb, at);
            for triangle in BOX {
                add(triangle.map(|index| corners[index]));
            }
        }
    }

    /// Adds the surfaces of a mesh. Those that face down hold nothing, unless it `has_backfaces`.
    pub(super) fn add_surfaces(&mut self, mesh: &Mesh, at: &GlobalTransform, has_backfaces: bool) {
        let at = at.affine();
        let side = match at.matrix3.determinant() < 0.0 {
            true => -1.0,
            false => 1.0,
        };
        let (min, max) = (self.min.xz(), self.max.xz());
        each_triangle(mesh, &at, min, max, |triangle| {
            let [a, b, c] = triangle;
            let normal = (b - a).cross(c - a);
            let Some(normal) = normal.try_normalize() else {
                return;
            };
            if normal.y * side <= 0.0 && !has_backfaces {
                return;
            }
            self.cut(triangle, |column, height| {
                column.surfaces.push(SurfacePoint {
                    point: Vec3::new(column.at.x, height, column.at.y),
                    normal: Some(normal * normal.y.signum()),
                });
            });
        });
    }

    /// How far what stands on the footprint has to go up to lie on what it comes to, and the first
    /// point it lies on. `from` is the height of its origin.
    pub(super) fn landing(&self, from: f32) -> Option<(f32, SurfacePoint)> {
        let mut landing = self.landing_after(0.0, from)?;
        for _ in 0..MAX_LIFTS {
            let (up, _) = landing;
            match self.landing_after(up, from) {
                Some((further, surface)) if up > 0.0 && further > EDGE => {
                    landing = (up + further, surface);
                }
                _ => break,
            }
        }
        Some(landing)
    }

    /// Like [`Self::landing`], for one that went up by `lift` before.
    fn landing_after(&self, lift: f32, from: f32) -> Option<(f32, SurfacePoint)> {
        self.columns[..SIDE * SIDE]
            .iter()
            .flatten()
            .filter_map(|column| self.landing_in(column, lift, from))
            .max_by(|(left, _), (right, _)| left.total_cmp(right))
    }

    /// The surface that is below the origin then.
    pub(super) fn under_origin(&self, from: f32) -> Option<SurfacePoint> {
        let column = self.columns[SIDE * SIDE].as_ref()?;
        self.landing_in(column, 0.0, from)
            .map(|(_, surface)| surface)
    }

    /// Lower parts that are below a surface go up to it, if that is nearer than the next one below them.
    fn landing_in(&self, column: &Column, lift: f32, from: f32) -> Option<(f32, SurfacePoint)> {
        let bottom = column.bottom? + lift;
        let top = self.max.y + lift;
        let from = from.clamp(self.min.y, self.max.y) + lift + TOLERANCE;
        let start = from.max(bottom + TOLERANCE);
        let heights = column
            .surfaces
            .iter()
            .map(|surface| (surface.point.y - bottom, *surface));
        let below = heights
            .clone()
            .filter(|(_, surface)| surface.point.y <= start)
            .max_by(|(left, _), (right, _)| left.total_cmp(right));
        let above = heights
            .filter(|(_, surface)| {
                bottom <= from && surface.point.y > start && surface.point.y <= top
            })
            .min_by(|(left, _), (right, _)| left.total_cmp(right));
        match (below, above) {
            (Some((down, _)), Some((up, surface))) if up < -down => Some((up, surface)),
            (None, above) => above,
            (below, _) => below,
        }
    }
}

pub(super) fn extent(points: &[Vec3]) -> (Vec3, Vec3) {
    points
        .iter()
        .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(min, max), point| {
            (min.min(*point), max.max(*point))
        })
}

/// The points of a mesh, or `None` if they are not kept in the main world.
pub(super) fn positions(mesh: &Mesh) -> Option<&[[f32; 3]]> {
    let positions = mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()?;
    positions.as_float3()
}

/// Calls `found` with the triangles that can be above or below the area from `min` to `max`.
fn each_triangle(
    mesh: &Mesh,
    transform: &Affine3A,
    min: Vec2,
    max: Vec2,
    mut found: impl FnMut([Vec3; 3]),
) {
    let Some(positions) = positions(mesh) else {
        return;
    };
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return;
    }
    let sides = positions.iter().map(|position| {
        let at = transform.transform_point3(Vec3::from(*position)).xz();
        at.cmplt(min).bitmask() | (at.cmpgt(max).bitmask() << 2)
    });
    let sides = sides.map(|side| side as u8).collect::<Vec<_>>();
    let mut add = |corners: [usize; 3]| {
        let [Some(a), Some(b), Some(c)] = corners.map(|index| sides.get(index)) else {
            return;
        };
        if a & b & c == 0 {
            found(corners.map(|index| transform.transform_point3(Vec3::from(positions[index]))));
        }
    };
    match mesh.try_indices().ok() {
        Some(Indices::U16(indices)) => {
            let triangles = indices.as_chunks().0.iter();
            triangles.for_each(|triangle: &[u16; 3]| add(triangle.map(usize::from)));
        }
        Some(Indices::U32(indices)) => {
            let triangles = indices.as_chunks().0.iter();
            triangles.for_each(|triangle: &[u32; 3]| add(triangle.map(|index| index as usize)));
        }
        None => (0..positions.len() / 3).for_each(|index| add([0, 1, 2].map(|of| 3 * index + of))),
    }
}
