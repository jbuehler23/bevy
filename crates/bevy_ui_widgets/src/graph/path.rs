use alloc::vec::Vec;

use bevy_curve::cubic_splines::{CubicCurve, CubicSegment};
use bevy_ecs::component::Component;
use bevy_math::{Dir2, Rect, Vec2};

/// Flattening tolerance for [`EdgePath::distance`], in logical pixels.
const FLATTEN_TOLERANCE: f32 = 0.5;
/// The most lines a segment is flattened into for [`EdgePath::distance`] before it is split.
const MAX_FLATTEN_LINES: f32 = 32.0;
/// The most pieces waiting to be measured while splitting one segment.
const SPLIT_DEPTH: usize = 32;

/// The computed shape of a [`GraphEdge`](super::GraphEdge), in the content space of its canvas.
///
/// The path is a chain of cubic Bezier segments, each stored as its four control points. An
/// empty path is neither drawn nor hit.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct EdgePath {
    segments: Vec<[Vec2; 4]>,
    bounds: Rect,
    tips: [Vec2; 2],
    directions: [Dir2; 2],
    middle: Vec2,
}

impl Default for EdgePath {
    fn default() -> Self {
        Self {
            segments: Vec::new(),
            bounds: Rect::default(),
            tips: [Vec2::ZERO; 2],
            directions: [Dir2::X; 2],
            middle: Vec2::ZERO,
        }
    }
}

impl EdgePath {
    /// Builds a path from joined segments. `fallback` gives the start and end directions used
    /// when an end handle is shorter than half a pixel, and `middle` is the label point.
    pub(crate) fn from_parts(segments: Vec<[Vec2; 4]>, fallback: [Dir2; 2], middle: Vec2) -> Self {
        let (Some(first), Some(last)) = (segments.first(), segments.last()) else {
            return Self::default();
        };
        let start = Dir2::new(first[1] - first[0])
            .ok()
            .filter(|_| first[1].distance(first[0]) > 0.5)
            .unwrap_or(fallback[0]);
        let end = Dir2::new(last[3] - last[2])
            .ok()
            .filter(|_| last[3].distance(last[2]) > 0.5)
            .unwrap_or(fallback[1]);
        let mut bounds = segment_bounds(first);
        for segment in &segments[1..] {
            bounds = bounds.union(segment_bounds(segment));
        }
        Self {
            tips: [first[0], last[3]],
            directions: [start, end],
            bounds,
            middle,
            segments,
        }
    }

    pub(crate) fn with_label_point(mut self, middle: Vec2) -> Self {
        self.middle = middle;
        self
    }

    /// The control points of each cubic Bezier segment, in order from the source end.
    pub fn segments(&self) -> &[[Vec2; 4]] {
        &self.segments
    }

    /// True when the path has no segments.
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// The tight box around every segment, unpadded.
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// The source and target ends of the path.
    pub fn tips(&self) -> [Vec2; 2] {
        self.tips
    }

    /// The direction of travel at the source end and at the target end.
    ///
    /// The target direction points into the target card, which is where an arrowhead points.
    pub fn directions(&self) -> [Dir2; 2] {
        self.directions
    }

    /// The point where a label sits: halfway along a single cubic, or the middle of the longest
    /// straight leg of a routed path. `None` for an empty path.
    pub fn label_point(&self) -> Option<Vec2> {
        (!self.is_empty()).then_some(self.middle)
    }

    /// The point and travel direction at `t` in `0..=1` over the whole path, with `t` split
    /// evenly across segments. `None` for an empty path.
    pub fn sample(&self, t: f32) -> Option<(Vec2, Dir2)> {
        let count = self.segments.len();
        if count == 0 {
            return None;
        }
        let scaled = t.clamp(0.0, 1.0) * count as f32;
        let index = (scaled as usize).min(count - 1);
        let local = scaled - index as f32;
        let segment = CubicSegment::new_bezier(self.segments[index]);
        let position = segment.position(local);
        let points = self.segments[index];
        let direction = Dir2::new(segment.velocity(local))
            .or_else(|_| Dir2::new(points[3] - points[0]))
            .unwrap_or(self.directions[0]);
        Some((position, direction))
    }

    /// The distance from `point` to the path, within half a pixel. Infinite for an empty path.
    ///
    /// Each segment is flattened into as many lines as Wang's bound asks for. A segment that
    /// would need more than 32 lines is split in half until each piece needs no more, so the
    /// accuracy holds for curves of any length. Pieces whose control points all lie farther
    /// away than the nearest line found so far are skipped.
    pub fn distance(&self, point: Vec2) -> f32 {
        let mut best = f32::INFINITY;
        for points in &self.segments {
            best = segment_distance(*points, point, best);
        }
        best
    }

    /// The path as one curve, with `t` running from 0 to the number of segments.
    pub fn curve(&self) -> Option<CubicCurve<Vec2>> {
        CubicCurve::from_segments(self.segments.iter().map(|p| CubicSegment::new_bezier(*p)))
    }
}

/// The lines Wang's bound asks for to flatten a cubic within the flattening tolerance.
fn flatten_count(points: &[Vec2; 4]) -> f32 {
    let [p0, p1, p2, p3] = *points;
    let m = (p0 - 2.0 * p1 + p2)
        .length()
        .max((p1 - 2.0 * p2 + p3).length());
    (0.75 * m / FLATTEN_TOLERANCE).sqrt().ceil().max(1.0)
}

/// Splits a cubic Bezier segment in half.
fn split(points: [Vec2; 4]) -> [[Vec2; 4]; 2] {
    let [p0, p1, p2, p3] = points;
    let a = (p0 + p1) / 2.0;
    let b = (p1 + p2) / 2.0;
    let c = (p2 + p3) / 2.0;
    let d = (a + b) / 2.0;
    let e = (b + c) / 2.0;
    let mid = (d + e) / 2.0;
    [[p0, a, d, mid], [mid, e, c, p3]]
}

/// The smaller of `best` and the distance from `point` to one segment.
fn segment_distance(points: [Vec2; 4], point: Vec2, mut best: f32) -> f32 {
    let mut stack = [[Vec2::ZERO; 4]; SPLIT_DEPTH];
    stack[0] = points;
    let mut len = 1;
    while len > 0 {
        len -= 1;
        let piece = stack[len];
        let hull = Rect::from_corners(piece[0], piece[3])
            .union_point(piece[1])
            .union_point(piece[2]);
        let away = (hull.min - point).max(point - hull.max).max(Vec2::ZERO);
        if away.length() > best {
            continue;
        }
        let lines = flatten_count(&piece);
        if lines > MAX_FLATTEN_LINES && len + 2 <= SPLIT_DEPTH {
            let [first, second] = split(piece);
            stack[len] = second;
            stack[len + 1] = first;
            len += 2;
            continue;
        }
        let lines = lines.min(MAX_FLATTEN_LINES) as usize;
        let segment = CubicSegment::new_bezier(piece);
        let mut previous = piece[0];
        for step in 1..=lines {
            let next = if step == lines {
                piece[3]
            } else {
                segment.position(step as f32 / lines as f32)
            };
            best = best.min(distance_to_line(point, previous, next));
            previous = next;
        }
    }
    best
}

fn distance_to_line(point: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let length_squared = ab.length_squared();
    let t = if length_squared > 0.0 {
        ((point - a).dot(ab) / length_squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    point.distance(a + ab * t)
}

/// The tight box of one cubic Bezier segment, from its ends and the roots of its derivative.
pub(crate) fn segment_bounds(points: &[Vec2; 4]) -> Rect {
    let [p0, p1, p2, p3] = *points;
    let segment = CubicSegment::new_bezier(*points);
    let mut bounds = Rect::from_corners(p0, p3);
    let a = 3.0 * (-p0 + 3.0 * p1 - 3.0 * p2 + p3);
    let b = 6.0 * (p0 - 2.0 * p1 + p2);
    let c = 3.0 * (p1 - p0);
    for axis in 0..2 {
        for t in quadratic_roots(a[axis], b[axis], c[axis])
            .into_iter()
            .flatten()
        {
            if t > 0.0 && t < 1.0 {
                bounds = bounds.union_point(segment.position(t));
            }
        }
    }
    bounds
}

fn quadratic_roots(a: f32, b: f32, c: f32) -> [Option<f32>; 2] {
    if a.abs() < 1e-6 {
        if b.abs() < 1e-6 {
            return [None, None];
        }
        return [Some(-c / b), None];
    }
    let discriminant = b * b - 4.0 * a * c;
    if discriminant < 0.0 {
        return [None, None];
    }
    let root = discriminant.sqrt();
    [Some((-b + root) / (2.0 * a)), Some((-b - root) / (2.0 * a))]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(segments: Vec<[Vec2; 4]>) -> EdgePath {
        EdgePath::from_parts(segments, [Dir2::X, Dir2::X], Vec2::ZERO)
    }

    fn wavy() -> EdgePath {
        path(alloc::vec![
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(80.0, -60.0),
                Vec2::new(40.0, 120.0),
                Vec2::new(150.0, 40.0),
            ],
            [
                Vec2::new(150.0, 40.0),
                Vec2::new(260.0, -40.0),
                Vec2::new(200.0, 90.0),
                Vec2::new(320.0, 70.0),
            ],
        ])
    }

    fn sampled(path: &EdgePath, per_segment: usize) -> Vec<Vec2> {
        let mut points = Vec::new();
        for p in path.segments() {
            let segment = CubicSegment::new_bezier(*p);
            for i in 0..=per_segment {
                points.push(segment.position(i as f32 / per_segment as f32));
            }
        }
        points
    }

    #[test]
    fn bounds_are_tight_around_sampled_points() {
        let path = wavy();
        let samples = sampled(&path, 4000);
        let mut brute = Rect::from_corners(samples[0], samples[0]);
        for &p in &samples {
            brute = brute.union_point(p);
        }
        let bounds = path.bounds();
        assert!((bounds.min - brute.min).abs().max_element() < 0.05);
        assert!((bounds.max - brute.max).abs().max_element() < 0.05);
    }

    #[test]
    fn distance_matches_brute_force_within_half_a_pixel() {
        let path = wavy();
        let samples = sampled(&path, 4000);
        let mut seed = 7u32;
        for _ in 0..500 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let x = (seed % 4000) as f32 / 10.0 - 40.0;
            let y = ((seed / 4000) % 2400) as f32 / 10.0 - 100.0;
            let point = Vec2::new(x, y);
            let brute = samples
                .iter()
                .map(|s| s.distance(point))
                .fold(f32::INFINITY, f32::min);
            let measured = path.distance(point);
            assert!(
                (measured - brute).abs() <= 0.55,
                "{point}: {measured} against {brute}"
            );
        }
    }

    #[test]
    fn distance_stays_accurate_on_a_very_long_curve() {
        let path = path(alloc::vec![[
            Vec2::new(0.0, 0.0),
            Vec2::new(4000.0, -6000.0),
            Vec2::new(6000.0, 9000.0),
            Vec2::new(10000.0, 0.0),
        ]]);
        let samples = sampled(&path, 400_000);
        for i in 0..50 {
            let point = Vec2::new(200.0 * i as f32, 1500.0 + 13.0 * (i % 17) as f32);
            let brute = samples
                .iter()
                .map(|s| s.distance(point))
                .fold(f32::INFINITY, f32::min);
            let measured = path.distance(point);
            assert!(
                (measured - brute).abs() <= 0.55,
                "{point}: {measured} against {brute}"
            );
        }
    }

    #[test]
    fn sample_runs_evenly_over_segments() {
        let path = wavy();
        let (start, _) = path.sample(0.0).unwrap();
        let (joint, _) = path.sample(0.5).unwrap();
        let (end, direction) = path.sample(1.0).unwrap();
        assert_eq!(start, Vec2::ZERO);
        assert!(joint.distance(Vec2::new(150.0, 40.0)) < 1e-3);
        assert!(end.distance(Vec2::new(320.0, 70.0)) < 1e-3);
        assert!(direction.dot(Vec2::new(120.0, -20.0).normalize()) > 0.999);
    }

    #[test]
    fn curve_matches_the_segments() {
        let path = wavy();
        let curve = path.curve().unwrap();
        assert_eq!(curve.segments().len(), 2);
        assert!(curve.position(2.0).distance(Vec2::new(320.0, 70.0)) < 1e-3);
    }

    #[test]
    fn empty_path_has_no_samples_and_infinite_distance() {
        let path = EdgePath::default();
        assert!(path.is_empty());
        assert!(path.sample(0.5).is_none());
        assert!(path.label_point().is_none());
        assert!(path.curve().is_none());
        assert_eq!(path.distance(Vec2::ZERO), f32::INFINITY);
    }

    #[test]
    fn short_end_handles_use_the_fallback_directions() {
        let path = EdgePath::from_parts(
            alloc::vec![[
                Vec2::ZERO,
                Vec2::new(0.2, 0.0),
                Vec2::new(100.0, 0.3),
                Vec2::new(100.0, 0.0),
            ]],
            [Dir2::Y, Dir2::NEG_Y],
            Vec2::ZERO,
        );
        assert_eq!(path.directions(), [Dir2::Y, Dir2::NEG_Y]);
    }
}
