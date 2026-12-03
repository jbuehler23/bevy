use alloc::vec::Vec;

use bevy_curve::cubic_splines::CubicSegment;
use bevy_math::{Dir2, Rect, Vec2};

use super::{EdgeAnchor, EdgePath, EdgeTangent, GraphFlow, NodeSide};

/// The most cubic segments in an [`EdgePath`].
///
/// A routed path has at most five rounded turns with a straight piece before, between and after
/// them. A path around both cards, used when no route between them keeps clear, has at most six
/// turns and seven straight pieces.
pub const MAX_EDGE_SEGMENTS: usize = 13;

/// How far a routed path leaves each anchor before it turns.
const STUB: f32 = 24.0;
/// The largest corner radius of a routed path.
const CORNER_RADIUS: f32 = 24.0;
/// Handle length of a quarter-turn cubic, as a fraction of its radius.
const CORNER_HANDLE: f32 = 0.552;
/// Ends closer than this on different nodes give an empty path.
const MIN_SPAN: f32 = 0.5;
/// Lanes keep this much of the shorter anchor side free.
const LANE_MARGIN: f32 = 8.0;
/// The smallest clearance routing uses, whatever the settings say.
const MIN_CLEARANCE: f32 = 2.0;
/// How far the path around both cards keeps outside their clearance.
const AROUND_MARGIN: f32 = 1.0;
/// The most corners of a route polyline, ends included.
const MAX_POINTS: usize = 8;
const EPSILON: f32 = 1e-3;

/// Everything needed to shape one edge, in content space.
#[derive(Clone, Debug)]
pub(crate) struct EdgeGeometry {
    pub from_card: Rect,
    pub to_card: Rect,
    pub same_node: bool,
    pub from_anchor: EdgeAnchor,
    pub to_anchor: EdgeAnchor,
    pub from_tangent: EdgeTangent,
    pub to_tangent: EdgeTangent,
    pub flow: GraphFlow,
    pub min_handle: f32,
    pub clearance: f32,
    pub lane_spacing: f32,
    pub from_inset: f32,
    pub to_inset: f32,
    pub zoom: f32,
    pub lane: usize,
    pub lanes: usize,
}

impl Default for EdgeGeometry {
    fn default() -> Self {
        Self {
            from_card: Rect::default(),
            to_card: Rect::default(),
            same_node: false,
            from_anchor: EdgeAnchor::Auto,
            to_anchor: EdgeAnchor::Auto,
            from_tangent: EdgeTangent::Auto,
            to_tangent: EdgeTangent::Auto,
            flow: GraphFlow::LeftToRight,
            min_handle: 40.0,
            clearance: 16.0,
            lane_spacing: 8.0,
            from_inset: 0.0,
            to_inset: 0.0,
            zoom: 1.0,
            lane: 0,
            lanes: 1,
        }
    }
}

/// A routed path before it becomes an [`EdgePath`]: its corners and their radii.
#[derive(Clone, Debug)]
pub(crate) struct Route {
    #[cfg(test)]
    pub points: Vec<Vec2>,
    #[cfg(test)]
    pub radii: Vec<f32>,
    pub segments: Vec<[Vec2; 4]>,
    pub middle: Option<Vec2>,
}

/// A short polyline kept on the stack.
#[derive(Clone, Copy, Debug)]
struct Polyline {
    points: [Vec2; MAX_POINTS],
    len: usize,
}

impl Polyline {
    fn new() -> Self {
        Self {
            points: [Vec2::ZERO; MAX_POINTS],
            len: 0,
        }
    }

    /// Appends `point` unless it repeats the last one.
    fn push(&mut self, point: Vec2) {
        if self.len > 0 && self.points[self.len - 1].distance(point) < EPSILON {
            return;
        }
        if self.len < MAX_POINTS {
            self.points[self.len] = point;
            self.len += 1;
        }
    }

    fn as_slice(&self) -> &[Vec2] {
        &self.points[..self.len]
    }

    /// The same polyline with runs of legs in one direction joined into one leg.
    fn merged(&self) -> Self {
        let mut merged = Self::new();
        for &point in self.as_slice() {
            if merged.len >= 2 {
                let a = merged.points[merged.len - 2];
                let b = merged.points[merged.len - 1];
                if direction(a, b).dot(direction(b, point)) > 0.999 {
                    merged.points[merged.len - 1] = point;
                    continue;
                }
            }
            merged.push(point);
        }
        merged
    }

    fn doubles_back(&self) -> bool {
        self.as_slice()
            .windows(3)
            .any(|w| direction(w[0], w[1]).dot(direction(w[1], w[2])) < -0.5)
    }

    fn length(&self) -> f32 {
        self.as_slice()
            .windows(2)
            .map(|w| w[0].distance(w[1]))
            .sum()
    }

    /// The polyline moved sideways by `offset` along the right-hand normal of each leg, so
    /// that lanes stay parallel through every turn. `None` if a leg would reverse or vanish.
    fn offset(&self, offset: f32) -> Option<Self> {
        if offset == 0.0 {
            return Some(*self);
        }
        let points = self.as_slice();
        let mut moved = *self;
        for k in 0..points.len() {
            let before = (k > 0).then(|| direction(points[k - 1], points[k]));
            let after = (k + 1 < points.len()).then(|| direction(points[k], points[k + 1]));
            let shift = match (before, after) {
                (Some(u), Some(v)) if u.dot(v) < 0.5 => u.perp() + v.perp(),
                (Some(u), _) => u.perp(),
                (None, Some(v)) => v.perp(),
                (None, None) => Vec2::ZERO,
            };
            moved.points[k] = points[k] + offset * shift;
        }
        let reversed = (0..points.len().saturating_sub(1)).any(|k| {
            (moved.points[k + 1] - moved.points[k]).dot(direction(points[k], points[k + 1]))
                <= EPSILON
        });
        (!reversed).then_some(moved)
    }
}

impl GraphFlow {
    fn sides(self) -> (NodeSide, NodeSide) {
        match self {
            GraphFlow::LeftToRight => (NodeSide::Right, NodeSide::Left),
            GraphFlow::RightToLeft => (NodeSide::Left, NodeSide::Right),
            GraphFlow::TopToBottom => (NodeSide::Bottom, NodeSide::Top),
            GraphFlow::BottomToTop => (NodeSide::Top, NodeSide::Bottom),
        }
    }
}

impl NodeSide {
    /// The outward normal of this side, in UI space where y points down.
    pub fn normal(self) -> Dir2 {
        match self {
            NodeSide::Left => Dir2::NEG_X,
            NodeSide::Right => Dir2::X,
            NodeSide::Top => Dir2::NEG_Y,
            NodeSide::Bottom => Dir2::Y,
        }
    }

    /// The point `position` (0 to 1) along this side of `card`, from its top or left end.
    pub fn point(self, card: Rect, position: f32) -> Vec2 {
        let position = position.clamp(0.0, 1.0);
        match self {
            NodeSide::Left => Vec2::new(card.min.x, card.min.y + position * card.height()),
            NodeSide::Right => Vec2::new(card.max.x, card.min.y + position * card.height()),
            NodeSide::Top => Vec2::new(card.min.x + position * card.width(), card.min.y),
            NodeSide::Bottom => Vec2::new(card.min.x + position * card.width(), card.max.y),
        }
    }

    fn length(self, card: Rect) -> f32 {
        match self {
            NodeSide::Left | NodeSide::Right => card.height(),
            NodeSide::Top | NodeSide::Bottom => card.width(),
        }
    }
}

fn resolve_anchor(anchor: EdgeAnchor, auto: (NodeSide, f32)) -> (NodeSide, f32) {
    match anchor {
        EdgeAnchor::Side { side, position } => (side, position),
        _ => auto,
    }
}

fn finite_rect(rect: Rect) -> bool {
    rect.min.is_finite() && rect.max.is_finite() && rect.min.cmple(rect.max).all()
}

fn finite_anchor(anchor: EdgeAnchor) -> bool {
    match anchor {
        EdgeAnchor::Side { position, .. } => position.is_finite(),
        _ => true,
    }
}

fn finite_tangent(tangent: EdgeTangent) -> bool {
    match tangent {
        EdgeTangent::Handle(handle) => handle.is_finite(),
        _ => true,
    }
}

/// A non-negative setting, with anything that is not a number treated as zero.
fn setting(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// How far a ray from `origin` along `normal` runs before it enters `card`, or infinity.
fn free_distance(origin: Vec2, normal: Vec2, card: Rect, same_node: bool) -> f32 {
    if same_node {
        f32::INFINITY
    } else {
        ray_entry(origin, normal, card).unwrap_or(f32::INFINITY)
    }
}

/// Shapes one edge, following the routing rules of the graph canvas.
///
/// Unless a tangent is overridden, the path never enters either of the edge's own cards while
/// the cards are apart, whatever the settings. Settings out of range are clamped: clearance to
/// at least two pixels, and each end inset to half the free distance in front of its anchor.
pub(crate) fn edge_path(geometry: &EdgeGeometry) -> EdgePath {
    let g = geometry;
    if !finite_rect(g.from_card)
        || !finite_rect(g.to_card)
        || !g.zoom.is_finite()
        || !finite_anchor(g.from_anchor)
        || !finite_anchor(g.to_anchor)
        || !finite_tangent(g.from_tangent)
        || !finite_tangent(g.to_tangent)
    {
        return EdgePath::default();
    }
    let min_handle = setting(g.min_handle);
    let clearance = setting(g.clearance).max(MIN_CLEARANCE);
    let (exit, entry) = g.flow.sides();
    let (from_auto, to_auto) = if g.same_node {
        ((exit, 1.0 / 3.0), (exit, 2.0 / 3.0))
    } else {
        ((exit, 0.5), (entry, 0.5))
    };
    let (from_side, from_position) = resolve_anchor(g.from_anchor, from_auto);
    let (to_side, to_position) = resolve_anchor(g.to_anchor, to_auto);
    let n0 = from_side.normal().as_vec2();
    let n3 = to_side.normal().as_vec2();
    let base0 = from_side.point(g.from_card, from_position);
    let base3 = to_side.point(g.to_card, to_position);

    let lanes = lane_spacing(g, from_side, from_position, to_side, to_position);
    let offset = lanes.offset(g.lane);
    let a0 = g.from_card.clamp_point(base0 + offset * n0.perp());
    let a3 = g.to_card.clamp_point(base3 + offset * (-n3).perp());
    let inset = |anchor: Vec2, normal: Vec2, wanted: f32, other: Rect| {
        setting(wanted).min(free_distance(anchor, normal, other, g.same_node) / 2.0)
    };
    let p0 = a0 + inset(a0, n0, g.from_inset, g.to_card) * n0;
    let p3 = a3 + inset(a3, n3, g.to_inset, g.from_card) * n3;
    let fallback = [Dir2::new_unchecked(n0), Dir2::new_unchecked(-n3)];

    if !g.same_node && p0.distance(p3) < MIN_SPAN {
        return EdgePath::default();
    }

    let e0 = (p3 - p0).dot(n0);
    let e3 = (p0 - p3).dot(n3);
    let overridden =
        !matches!(g.from_tangent, EdgeTangent::Auto) || !matches!(g.to_tangent, EdgeTangent::Auto);
    if overridden {
        let h0 = override_handle(g.from_tangent, n0, p3 - p0, e0, min_handle, g.zoom);
        let h3 = override_handle(g.to_tangent, n3, p0 - p3, e3, min_handle, g.zoom);
        return one_cubic(p0, p0 + h0, p3 + h3, p3, fallback);
    }
    if !g.same_node && e0 >= 0.0 && e3 >= 0.0 {
        return facing_cubic(p0, n0, e0, p3, n3, e3, min_handle, fallback);
    }
    let center0 = base0 + inset(base0, n0, g.from_inset, g.to_card) * n0;
    let center3 = base3 + inset(base3, n3, g.to_inset, g.from_card) * n3;
    let group = RouteEnds {
        p0: center0,
        n0,
        p3: center3,
        n3,
        from_card: g.from_card,
        to_card: g.to_card,
        same_node: g.same_node,
    };
    let alone = RouteEnds { p0, p3, ..group };
    let routed = route(&group, clearance, lanes, g.lane)
        .or_else(|| route(&alone, clearance, Lanes::SINGLE, 0))
        .or_else(|| around(&alone, clearance));
    match routed {
        Some(route) => {
            let path = EdgePath::from_parts(route.segments, fallback, p0);
            let middle = route
                .middle
                .or_else(|| path.sample(0.5).map(|(point, _)| point))
                .unwrap_or(p0);
            path.with_label_point(middle)
        }
        None => facing_cubic(
            p0,
            n0,
            e0.max(0.0),
            p3,
            n3,
            e3.max(0.0),
            min_handle,
            fallback,
        ),
    }
}

/// The lanes between one pair of nodes: how many, and how far apart along the anchor sides.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Lanes {
    count: usize,
    spacing: f32,
}

impl Lanes {
    pub(crate) const SINGLE: Self = Self {
        count: 1,
        spacing: 0.0,
    };

    fn offset(self, lane: usize) -> f32 {
        (lane.min(self.count.max(1) - 1) as f32 - self.gaps() / 2.0) * self.spacing
    }

    fn gaps(self) -> f32 {
        self.count.max(1) as f32 - 1.0
    }

    fn spread(self) -> f32 {
        self.gaps() / 2.0 * self.spacing
    }

    fn offsets(self) -> impl Iterator<Item = f32> {
        (0..self.count.max(1)).map(move |lane| self.offset(lane))
    }
}

fn lane_spacing(
    g: &EdgeGeometry,
    from_side: NodeSide,
    from_position: f32,
    to_side: NodeSide,
    to_position: f32,
) -> Lanes {
    if g.lanes < 2 {
        return Lanes::SINGLE;
    }
    let gaps = (g.lanes - 1) as f32;
    let side_length = from_side.length(g.from_card).min(to_side.length(g.to_card));
    let mut spacing = setting(g.lane_spacing)
        .min((side_length - LANE_MARGIN) / gaps)
        .max(0.0);
    if g.same_node && from_side == to_side {
        let ear = (to_position - from_position).abs() * side_length;
        spacing = spacing.min(((ear - LANE_MARGIN / 2.0) / gaps).max(0.0));
    }
    Lanes {
        count: g.lanes,
        spacing,
    }
}

fn override_handle(
    tangent: EdgeTangent,
    normal: Vec2,
    toward_other: Vec2,
    extent: f32,
    min_handle: f32,
    zoom: f32,
) -> Vec2 {
    match tangent {
        EdgeTangent::Handle(handle) => handle * zoom,
        EdgeTangent::Direction(direction) => {
            let length = (toward_other.dot(*direction).abs() / 2.0).max(min_handle);
            *direction * length
        }
        _ => normal * (extent.abs() / 2.0).max(min_handle),
    }
}

fn one_cubic(p0: Vec2, p1: Vec2, p2: Vec2, p3: Vec2, fallback: [Dir2; 2]) -> EdgePath {
    let points = [p0, p1, p2, p3];
    let middle = CubicSegment::new_bezier(points).position(0.5);
    EdgePath::from_parts(alloc::vec![points], fallback, middle)
}

/// The handle length for a facing end: never longer than the distance it covers.
pub(crate) fn facing_handle(extent: f32, min_handle: f32) -> f32 {
    (extent / 2.0).max(extent.min(min_handle))
}

fn facing_cubic(
    p0: Vec2,
    n0: Vec2,
    e0: f32,
    p3: Vec2,
    n3: Vec2,
    e3: f32,
    min_handle: f32,
    fallback: [Dir2; 2],
) -> EdgePath {
    let p1 = p0 + facing_handle(e0, min_handle) * n0;
    let p2 = p3 + facing_handle(e3, min_handle) * n3;
    one_cubic(p0, p1, p2, p3, fallback)
}

/// The ends of a routed edge, in content space.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RouteEnds {
    pub p0: Vec2,
    pub n0: Vec2,
    pub p3: Vec2,
    pub n3: Vec2,
    pub from_card: Rect,
    pub to_card: Rect,
    pub same_node: bool,
}

/// Distance along a ray from `origin` in `direction` to where it enters `rect`.
fn ray_entry(origin: Vec2, direction: Vec2, rect: Rect) -> Option<f32> {
    let mut near = 0.0f32;
    let mut far = f32::INFINITY;
    for axis in 0..2 {
        if direction[axis].abs() < 1e-6 {
            if origin[axis] < rect.min[axis] || origin[axis] > rect.max[axis] {
                return None;
            }
        } else {
            let t0 = (rect.min[axis] - origin[axis]) / direction[axis];
            let t1 = (rect.max[axis] - origin[axis]) / direction[axis];
            near = near.max(t0.min(t1));
            far = far.min(t0.max(t1));
        }
    }
    (near <= far).then_some(near)
}

/// Whether the closed box `a`..`b` reaches into the open interior of `rect`.
fn box_enters(a: Vec2, b: Vec2, rect: Rect) -> bool {
    let min = a.min(b);
    let max = a.max(b);
    max.x > rect.min.x + EPSILON
        && min.x < rect.max.x - EPSILON
        && max.y > rect.min.y + EPSILON
        && min.y < rect.max.y - EPSILON
}

/// Whether `point` lies within the extent of the side of `card` that faces along `normal`.
fn on_side(point: Vec2, normal: Vec2, card: Rect) -> bool {
    let axis = usize::from(normal.x.abs() > normal.y.abs());
    point[axis] >= card.min[axis] - EPSILON && point[axis] <= card.max[axis] + EPSILON
}

/// How far `point` is outside `rect` along its farthest axis, negative inside.
fn outside(point: Vec2, rect: Rect) -> f32 {
    (rect.min - point).max(point - rect.max).max_element()
}

fn gap(a: (f32, f32), b: (f32, f32)) -> Option<(f32, f32)> {
    if a.1 <= b.0 {
        Some((a.1, b.0))
    } else if b.1 <= a.0 {
        Some((b.1, a.0))
    } else {
        None
    }
}

fn direction(a: Vec2, b: Vec2) -> Vec2 {
    (b - a).normalize_or_zero()
}

/// Whether the lane at `offset` keeps out of both cards. Stubs, the first and last legs when
/// `stubs` says they exist, leave their own card along its normal and are only tested against
/// the other card.
fn lane_clear(
    points: &Polyline,
    offset: f32,
    stubs: (bool, bool),
    ends: &RouteEnds,
    clearance: f32,
) -> bool {
    let Some(lane) = points.offset(offset) else {
        return false;
    };
    let lane = lane.as_slice();
    let last = lane.len() - 1;
    if !on_side(lane[0], ends.n0, ends.from_card) || !on_side(lane[last], ends.n3, ends.to_card) {
        return false;
    }
    let first_leg = usize::from(stubs.0);
    let end_leg = last - usize::from(stubs.1);
    if !ends.same_node
        && ((stubs.0 && box_enters(lane[0], lane[1], ends.to_card))
            || (stubs.1 && box_enters(lane[last - 1], lane[last], ends.from_card)))
    {
        return false;
    }
    if first_leg >= end_leg {
        return true;
    }
    let stub0 = if stubs.0 {
        lane[0].distance(lane[1])
    } else {
        0.0
    };
    let stub3 = if stubs.1 {
        lane[last - 1].distance(lane[last])
    } else {
        0.0
    };
    let mut grow = clearance.min(stub0).min(stub3);
    if !ends.same_node {
        grow = grow
            .min(outside(lane[first_leg], ends.to_card))
            .min(outside(lane[end_leg], ends.from_card))
            .max(0.0);
    }
    let cards = [ends.from_card.inflate(grow), ends.to_card.inflate(grow)];
    (first_leg..end_leg).all(|k| {
        cards
            .iter()
            .all(|&card| !box_enters(lane[k], lane[k + 1], card))
    })
}

/// A rounded orthogonal route that keeps out of both cards, for one of `lanes`, if one exists.
///
/// The route is chosen for the middle line of all lanes between the two nodes, with stubs and
/// outer corridors stepped out by the widest lane offset, and every lane must keep clear. The
/// lane then follows it at its offset. Candidates are weighed in place and only the best is
/// kept.
pub(crate) fn route(ends: &RouteEnds, clearance: f32, lanes: Lanes, lane: usize) -> Option<Route> {
    let RouteEnds {
        p0,
        n0,
        p3,
        n3,
        from_card,
        to_card,
        same_node,
    } = *ends;
    let spread = lanes.spread();
    let stub0 = (STUB + spread).min(free_distance(p0, n0, to_card, same_node) / 2.0);
    let stub3 = (STUB + spread).min(free_distance(p3, n3, from_card, same_node) / 2.0);
    let e0 = p0 + stub0 * n0;
    let e3 = p3 + stub3 * n3;
    let reach = clearance + spread;

    let top = from_card.min.y.min(to_card.min.y);
    let bottom = from_card.max.y.max(to_card.max.y);
    let left = from_card.min.x.min(to_card.min.x);
    let right = from_card.max.x.max(to_card.max.x);
    let middle_of = |axis: usize| {
        if same_node {
            return None;
        }
        let (a, b) = gap(
            (from_card.min[axis], from_card.max[axis]),
            (to_card.min[axis], to_card.max[axis]),
        )?;
        (b - a >= 2.0 * reach).then_some((a + b) / 2.0)
    };
    let rows = [middle_of(1), Some(top - reach), Some(bottom + reach)];
    let columns = [middle_of(0), Some(left - reach), Some(right + reach)];

    let stubs = (stub0 > EPSILON, stub3 > EPSILON);
    let mut best: Option<(f32, f32, f32, Polyline)> = None;
    let mut consider = |turns: &[Vec2]| {
        let mut points = Polyline::new();
        points.push(p0);
        points.push(e0);
        for &turn in turns {
            points.push(turn);
        }
        points.push(e3);
        points.push(p3);
        if points.len < 2 || points.doubles_back() {
            return;
        }
        let length = points.length();
        let slice = points.as_slice();
        let min_y = slice.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let min_x = slice.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
        let better = match &best {
            None => true,
            Some((best_length, best_y, best_x, _)) => {
                if (length - best_length).abs() > EPSILON {
                    length < *best_length
                } else if (min_y - best_y).abs() > EPSILON {
                    min_y < *best_y
                } else {
                    min_x < *best_x - EPSILON
                }
            }
        };
        if better
            && lanes
                .offsets()
                .all(|offset| lane_clear(&points, offset, stubs, ends, clearance))
        {
            best = Some((length, min_y, min_x, points));
        }
    };
    consider(&[Vec2::new(e3.x, e0.y)]);
    consider(&[Vec2::new(e0.x, e3.y)]);
    for y in rows.into_iter().flatten() {
        consider(&[Vec2::new(e0.x, y), Vec2::new(e3.x, y)]);
    }
    for x in columns.into_iter().flatten() {
        consider(&[Vec2::new(x, e0.y), Vec2::new(x, e3.y)]);
    }
    for y in rows.into_iter().flatten() {
        for x in columns.into_iter().flatten() {
            consider(&[Vec2::new(e0.x, y), Vec2::new(x, y), Vec2::new(x, e3.y)]);
            consider(&[Vec2::new(x, e0.y), Vec2::new(x, y), Vec2::new(e3.x, y)]);
        }
    }

    let (_, _, _, points) = best?;
    let center = points.merged();
    let offset = lanes.offset(lane);
    let lane_points = center.offset(offset)?;
    Some(round_corners(
        &center,
        &lane_points,
        offset,
        CORNER_RADIUS + spread,
        ends,
        clearance,
    ))
}

/// How far `point` can travel along the axis direction `toward` before it reaches the border
/// of `ring`, which contains it.
fn reach_ring(point: Vec2, toward: Vec2, ring: Rect) -> f32 {
    let distance = if toward.x > 0.0 {
        ring.max.x - point.x
    } else if toward.x < 0.0 {
        point.x - ring.min.x
    } else if toward.y > 0.0 {
        ring.max.y - point.y
    } else {
        point.y - ring.min.y
    };
    distance.max(0.0)
}

/// Where a path around both cards leaves one end: the end of its stub, and the point where it
/// meets the box `ring`.
///
/// When the stub faces the other card, the path turns along the gap between them, where no card
/// can be. Otherwise it carries on along the normal, which misses the other card.
fn leave(p: Vec2, normal: Vec2, other: Rect, same_node: bool, ring: Rect) -> (Vec2, Vec2) {
    let free = free_distance(p, normal, other, same_node);
    let e = p + STUB.min(free / 2.0) * normal;
    let toward = if free.is_finite() {
        let side = normal.perp();
        if reach_ring(e, side, ring) <= reach_ring(e, -side, ring) {
            side
        } else {
            -side
        }
    } else {
        normal
    };
    (e, e + toward * reach_ring(e, toward, ring))
}

/// Which side of `ring` a point on its border lies on: 0 left, 1 top, 2 right, 3 bottom.
fn ring_side(point: Vec2, ring: Rect) -> usize {
    let distances = [
        (point.x - ring.min.x).abs(),
        (point.y - ring.min.y).abs(),
        (point.x - ring.max.x).abs(),
        (point.y - ring.max.y).abs(),
    ];
    (0..4)
        .min_by(|&a, &b| distances[a].total_cmp(&distances[b]))
        .unwrap_or(0)
}

/// A path that keeps outside a box around both cards, for when no route between them keeps
/// clear. `None` when an end lies inside the other card, where no path can keep out.
fn around(ends: &RouteEnds, clearance: f32) -> Option<Route> {
    let RouteEnds {
        p0,
        n0,
        p3,
        n3,
        from_card,
        to_card,
        same_node,
    } = *ends;
    if !same_node && (outside(p0, to_card) <= 0.0 || outside(p3, from_card) <= 0.0) {
        return None;
    }
    let stub0 = p0 + STUB.min(free_distance(p0, n0, to_card, same_node) / 2.0) * n0;
    let stub3 = p3 + STUB.min(free_distance(p3, n3, from_card, same_node) / 2.0) * n3;
    let ring = from_card
        .union(to_card)
        .inflate(clearance)
        .union_point(stub0)
        .union_point(stub3)
        .inflate(AROUND_MARGIN);
    let (e0, f0) = leave(p0, n0, to_card, same_node, ring);
    let (e3, f3) = leave(p3, n3, from_card, same_node, ring);
    let corners = [
        ring.min,
        Vec2::new(ring.max.x, ring.min.y),
        ring.max,
        Vec2::new(ring.min.x, ring.max.y),
    ];
    let (s0, s3) = (ring_side(f0, ring), ring_side(f3, ring));
    let mut points = Polyline::new();
    for point in [p0, e0, f0] {
        points.push(point);
    }
    if s0 != s3 {
        let forward = |from: usize, to: usize| {
            let mut walk = Polyline::new();
            walk.push(f0);
            let mut side = from;
            while side != to {
                walk.push(corners[side]);
                side = (side + 1) % 4;
            }
            walk.push(f3);
            walk
        };
        let backward = |from: usize, to: usize| {
            let mut walk = Polyline::new();
            walk.push(f0);
            let mut side = from;
            while side != to {
                walk.push(corners[(side + 3) % 4]);
                side = (side + 3) % 4;
            }
            walk.push(f3);
            walk
        };
        let (a, b) = (forward(s0, s3), backward(s0, s3));
        let walk = if (a.len, a.length()) <= (b.len, b.length()) {
            a
        } else {
            b
        };
        for &point in walk.as_slice() {
            points.push(point);
        }
    }
    for point in [f3, e3, p3] {
        points.push(point);
    }
    let center = points.merged();
    Some(round_corners(
        &center,
        &center,
        0.0,
        CORNER_RADIUS,
        ends,
        clearance,
    ))
}

fn straight(a: Vec2, b: Vec2) -> [Vec2; 4] {
    [a, a + (b - a) / 3.0, a + (b - a) * (2.0 / 3.0), b]
}

/// Rounds each turn of the lane polyline `points`, which runs `offset` to the side of the
/// middle line `center`. Radii come from the middle line, so the turns of all lanes share
/// their centers.
fn round_corners(
    center: &Polyline,
    points: &Polyline,
    offset: f32,
    max_radius: f32,
    ends: &RouteEnds,
    clearance: f32,
) -> Route {
    let center = center.as_slice();
    let points = points.as_slice();
    let last = points.len() - 1;
    #[cfg(test)]
    let mut radii = Vec::new();
    let mut segments = Vec::with_capacity(MAX_EDGE_SEGMENTS);
    let mut longest: Option<(f32, Vec2)> = None;
    let mut cursor = points[0];
    let mut push_straight = |segments: &mut Vec<[Vec2; 4]>, a: Vec2, b: Vec2| {
        let length = a.distance(b);
        if length > EPSILON {
            segments.push(straight(a, b));
            if longest.is_none_or(|(best, _)| length > best + EPSILON) {
                longest = Some((length, (a + b) / 2.0));
            }
        }
    };
    let reach = |line: &[Vec2], k: usize, toward: usize| {
        let length = line[k].distance(line[toward]);
        if toward == 0 || toward == last {
            length
        } else {
            length / 2.0
        }
    };
    for k in 1..last {
        let corner = points[k];
        let u = direction(points[k - 1], corner);
        let v = direction(corner, points[k + 1]);
        let middle_radius = max_radius
            .min(reach(center, k, k - 1))
            .min(reach(center, k, k + 1));
        let mut r = (middle_radius - offset * u.perp().dot(v))
            .min(corner.distance(points[k - 1]))
            .min(corner.distance(points[k + 1]))
            .max(0.0);
        let touches = |r: f32| {
            let a = corner - r * u;
            let b = corner + r * v;
            box_enters(a, b, ends.from_card) || box_enters(a, b, ends.to_card)
        };
        if touches(r) {
            r = r.min(clearance);
            while touches(r) && r > EPSILON {
                r *= 0.5;
            }
        }
        #[cfg(test)]
        radii.push(r);
        let a = corner - r * u;
        let b = corner + r * v;
        push_straight(&mut segments, cursor, a);
        if r > EPSILON {
            segments.push([a, a + CORNER_HANDLE * r * u, b - CORNER_HANDLE * r * v, b]);
        }
        cursor = b;
    }
    push_straight(&mut segments, cursor, points[last]);
    Route {
        #[cfg(test)]
        radii,
        segments,
        middle: longest.map(|(_, middle)| middle),
        #[cfg(test)]
        points: points.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::new(x0, y0, x1, y1)
    }

    fn side(side: NodeSide, position: f32) -> EdgeAnchor {
        EdgeAnchor::Side { side, position }
    }

    fn geometry(from_card: Rect, from: EdgeAnchor, to_card: Rect, to: EdgeAnchor) -> EdgeGeometry {
        EdgeGeometry {
            from_card,
            to_card,
            from_anchor: from,
            to_anchor: to,
            ..Default::default()
        }
    }

    fn assert_points(actual: &[Vec2], expected: &[(f32, f32)]) {
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (a, &(x, y)) in actual.iter().zip(expected) {
            assert!(
                a.distance(Vec2::new(x, y)) < 1e-3,
                "{actual:?} != {expected:?}"
            );
        }
    }

    fn strictly_inside(point: Vec2, card: Rect) -> bool {
        point.x > card.min.x + 1e-3
            && point.x < card.max.x - 1e-3
            && point.y > card.min.y + 1e-3
            && point.y < card.max.y - 1e-3
    }

    fn first_inside(path: &EdgePath, cards: &[Rect], per_segment: usize) -> Option<Vec2> {
        for points in path.segments() {
            let segment = CubicSegment::new_bezier(*points);
            for i in 0..=per_segment {
                let p = segment.position(i as f32 / per_segment as f32);
                if cards.iter().any(|&card| strictly_inside(p, card)) {
                    return Some(p);
                }
            }
        }
        None
    }

    fn route_for(g: &EdgeGeometry) -> Route {
        let n0 = match g.from_anchor {
            EdgeAnchor::Side { side, .. } => side.normal().as_vec2(),
            _ => Vec2::X,
        };
        let n3 = match g.to_anchor {
            EdgeAnchor::Side { side, .. } => side.normal().as_vec2(),
            _ => Vec2::NEG_X,
        };
        let (p0, p3) = match (g.from_anchor, g.to_anchor) {
            (
                EdgeAnchor::Side {
                    side: s0,
                    position: q0,
                },
                EdgeAnchor::Side {
                    side: s3,
                    position: q3,
                },
            ) => (s0.point(g.from_card, q0), s3.point(g.to_card, q3)),
            _ => unreachable!(),
        };
        let ends = RouteEnds {
            p0,
            n0,
            p3,
            n3,
            from_card: g.from_card,
            to_card: g.to_card,
            same_node: g.same_node,
        };
        route(&ends, g.clearance, Lanes::SINGLE, 0).unwrap()
    }

    #[test]
    fn back_edge_between_cards_apart_vertically_uses_the_gap() {
        let g = geometry(
            card(-200.0, -30.0, 0.0, 30.0),
            side(NodeSide::Right, 0.5),
            card(-300.0, 70.0, -100.0, 130.0),
            side(NodeSide::Left, 0.5),
        );
        let route = route_for(&g);
        assert_points(
            &route.points,
            &[
                (0.0, 0.0),
                (24.0, 0.0),
                (24.0, 50.0),
                (-324.0, 50.0),
                (-324.0, 100.0),
                (-300.0, 100.0),
            ],
        );
        assert!(route.radii.iter().all(|&r| (r - 24.0).abs() < 1e-4));
        let first_turn = route.segments[0];
        assert!(first_turn.iter().all(|p| p.x >= 0.0 && p.x <= 24.0));
        let path = edge_path(&g);
        assert_eq!(first_inside(&path, &[g.from_card, g.to_card], 2000), None);
    }

    #[test]
    fn back_edge_between_cards_side_by_side_goes_above() {
        let g = geometry(
            card(300.0, 0.0, 400.0, 60.0),
            side(NodeSide::Right, 0.5),
            card(100.0, 0.0, 200.0, 60.0),
            side(NodeSide::Left, 0.5),
        );
        let route = route_for(&g);
        assert_points(
            &route.points,
            &[
                (400.0, 30.0),
                (424.0, 30.0),
                (424.0, -16.0),
                (76.0, -16.0),
                (76.0, 30.0),
                (100.0, 30.0),
            ],
        );
        assert!(route.radii.iter().all(|&r| (r - 23.0).abs() < 1e-4));
        for turn in [route.segments[1], route.segments[2]] {
            assert!(turn
                .iter()
                .all(|p| p.x >= 401.0 - 1e-4 && p.x <= 424.0 + 1e-4));
        }
        let path = edge_path(&g);
        assert_eq!(first_inside(&path, &[g.from_card, g.to_card], 2000), None);
    }

    #[test]
    fn same_side_anchors_route_above_both_cards() {
        let g = geometry(
            card(-100.0, -30.0, 0.0, 30.0),
            side(NodeSide::Right, 0.5),
            card(200.0, -10.0, 300.0, 50.0),
            side(NodeSide::Right, 0.5),
        );
        let route = route_for(&g);
        assert_points(
            &route.points,
            &[
                (0.0, 0.0),
                (24.0, 0.0),
                (24.0, -46.0),
                (324.0, -46.0),
                (324.0, 20.0),
                (300.0, 20.0),
            ],
        );
        let path = edge_path(&g);
        assert_eq!(first_inside(&path, &[g.from_card, g.to_card], 2000), None);
    }

    #[test]
    fn facing_anchors_give_one_cubic_with_capped_handles() {
        let g = geometry(
            card(0.0, 0.0, 100.0, 40.0),
            EdgeAnchor::Auto,
            card(130.0, 60.0, 230.0, 100.0),
            EdgeAnchor::Auto,
        );
        let path = edge_path(&g);
        assert_eq!(path.segments().len(), 1);
        let [p0, p1, p2, p3] = path.segments()[0];
        assert_eq!(p0, Vec2::new(100.0, 20.0));
        assert_eq!(p3, Vec2::new(130.0, 80.0));
        assert_eq!(p1, Vec2::new(130.0, 20.0));
        assert_eq!(p2, Vec2::new(100.0, 80.0));

        let far = geometry(
            card(0.0, 0.0, 100.0, 40.0),
            EdgeAnchor::Auto,
            card(400.0, 0.0, 500.0, 40.0),
            EdgeAnchor::Auto,
        );
        let [_, p1, p2, _] = edge_path(&far).segments()[0];
        assert_eq!(p1, Vec2::new(250.0, 20.0));
        assert_eq!(p2, Vec2::new(250.0, 20.0));
    }

    #[test]
    fn facing_handle_matches_the_forward_rule() {
        assert_eq!(facing_handle(0.0, 40.0), 0.0);
        assert_eq!(facing_handle(30.0, 40.0), 30.0);
        assert_eq!(facing_handle(60.0, 40.0), 40.0);
        assert_eq!(facing_handle(200.0, 40.0), 100.0);
    }

    #[test]
    fn auto_self_loop_makes_a_small_ear() {
        let g = EdgeGeometry {
            from_card: card(0.0, 0.0, 100.0, 30.0),
            to_card: card(0.0, 0.0, 100.0, 30.0),
            same_node: true,
            ..Default::default()
        };
        let path = edge_path(&g);
        assert_eq!(
            path.tips(),
            [Vec2::new(100.0, 10.0), Vec2::new(100.0, 20.0)]
        );
        assert_eq!(path.segments().len(), 4);
        let ends = RouteEnds {
            p0: Vec2::new(100.0, 10.0),
            n0: Vec2::X,
            p3: Vec2::new(100.0, 20.0),
            n3: Vec2::X,
            from_card: g.from_card,
            to_card: g.to_card,
            same_node: true,
        };
        let route = route(&ends, 16.0, Lanes::SINGLE, 0).unwrap();
        assert_eq!(route.radii.len(), 2);
        assert!(route.radii.iter().all(|&r| (r - 5.0).abs() < 1e-4));
        assert_eq!(first_inside(&path, &[g.from_card], 2000), None);
        assert_eq!(path.directions()[1], Dir2::NEG_X);
    }

    #[test]
    fn self_loop_with_facing_anchors_goes_around_above() {
        let card = card(0.0, 0.0, 100.0, 40.0);
        let g = EdgeGeometry {
            from_card: card,
            to_card: card,
            same_node: true,
            from_anchor: side(NodeSide::Right, 0.5),
            to_anchor: side(NodeSide::Left, 0.5),
            ..Default::default()
        };
        let route = route_for(&g);
        assert_points(
            &route.points,
            &[
                (100.0, 20.0),
                (124.0, 20.0),
                (124.0, -16.0),
                (-24.0, -16.0),
                (-24.0, 20.0),
                (0.0, 20.0),
            ],
        );
        assert_eq!(first_inside(&edge_path(&g), &[card], 2000), None);
    }

    #[test]
    fn handle_override_scales_with_zoom() {
        let g = EdgeGeometry {
            from_card: card(0.0, 0.0, 100.0, 40.0),
            to_card: card(300.0, 0.0, 400.0, 40.0),
            from_tangent: EdgeTangent::Handle(Vec2::new(0.0, 50.0)),
            zoom: 2.0,
            ..Default::default()
        };
        let [p0, p1, p2, p3] = edge_path(&g).segments()[0];
        assert_eq!(p1, p0 + Vec2::new(0.0, 100.0));
        assert_eq!(p2, p3 + Vec2::new(-100.0, 0.0));
    }

    #[test]
    fn direction_override_uses_the_projected_span() {
        let g = EdgeGeometry {
            from_card: card(0.0, 0.0, 100.0, 40.0),
            to_card: card(300.0, 200.0, 400.0, 240.0),
            to_tangent: EdgeTangent::Direction(Dir2::NEG_Y),
            ..Default::default()
        };
        let path = edge_path(&g);
        let [p0, p1, p2, p3] = path.segments()[0];
        assert_eq!(p3, Vec2::new(300.0, 220.0));
        assert_eq!(p2, p3 + Vec2::new(0.0, -100.0));
        assert_eq!(p1, p0 + Vec2::new(100.0, 0.0));
        assert_eq!(path.directions()[1], Dir2::Y);
    }

    #[test]
    fn override_skips_the_router() {
        let g = EdgeGeometry {
            from_card: card(300.0, 0.0, 400.0, 60.0),
            to_card: card(100.0, 0.0, 200.0, 60.0),
            to_tangent: EdgeTangent::Direction(Dir2::NEG_X),
            ..Default::default()
        };
        assert_eq!(edge_path(&g).segments().len(), 1);
    }

    #[test]
    fn parallel_lanes_are_offset_along_the_sides() {
        let mut g = geometry(
            card(0.0, 0.0, 100.0, 40.0),
            EdgeAnchor::Auto,
            card(300.0, 0.0, 400.0, 40.0),
            EdgeAnchor::Auto,
        );
        g.lanes = 2;
        let first = edge_path(&g);
        g.lane = 1;
        let second = edge_path(&g);
        assert_eq!(
            first.tips(),
            [Vec2::new(100.0, 16.0), Vec2::new(300.0, 16.0)]
        );
        assert_eq!(
            second.tips(),
            [Vec2::new(100.0, 24.0), Vec2::new(300.0, 24.0)]
        );
    }

    #[test]
    fn lanes_shrink_to_fit_a_short_side() {
        let mut g = geometry(
            card(0.0, 0.0, 100.0, 20.0),
            EdgeAnchor::Auto,
            card(300.0, 0.0, 400.0, 20.0),
            EdgeAnchor::Auto,
        );
        g.lanes = 4;
        g.lane = 3;
        let tips = edge_path(&g).tips();
        assert!((tips[0].y - 16.0).abs() < 1e-4);
    }

    fn closest_approach(a: &EdgePath, b: &EdgePath) -> f32 {
        let points = |path: &EdgePath| {
            let mut points = Vec::new();
            for p in path.segments() {
                let segment = CubicSegment::new_bezier(*p);
                for i in 0..=200 {
                    points.push(segment.position(i as f32 / 200.0));
                }
            }
            points
        };
        let (a, b) = (points(a), points(b));
        a.iter()
            .flat_map(|p| b.iter().map(move |q| p.distance(*q)))
            .fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn routed_lanes_keep_apart() {
        for (from_card, to_card, to) in [
            (
                card(300.0, 0.0, 400.0, 60.0),
                card(100.0, 0.0, 200.0, 60.0),
                EdgeAnchor::Auto,
            ),
            (
                card(-100.0, -30.0, 0.0, 30.0),
                card(200.0, -10.0, 300.0, 50.0),
                side(NodeSide::Right, 0.5),
            ),
            (
                card(0.0, 0.0, 100.0, 30.0),
                card(0.0, 0.0, 100.0, 30.0),
                EdgeAnchor::Auto,
            ),
        ] {
            let mut g = geometry(from_card, EdgeAnchor::Auto, to_card, to);
            g.same_node = from_card == to_card;
            g.lanes = 3;
            let paths: Vec<_> = (0..3)
                .map(|lane| {
                    g.lane = lane;
                    edge_path(&g)
                })
                .collect();
            for i in 0..3 {
                for j in i + 1..3 {
                    let gap = closest_approach(&paths[i], &paths[j]);

                    assert!(
                        gap > 2.0,
                        "lanes {i} and {j} of {from_card:?} come within {gap}"
                    );
                }
            }
        }
    }

    #[test]
    fn ends_closer_than_half_a_pixel_give_an_empty_path() {
        let g = geometry(
            card(0.0, 0.0, 100.0, 40.0),
            side(NodeSide::Right, 0.5),
            card(100.0, 0.0, 200.0, 40.0),
            side(NodeSide::Left, 0.5),
        );
        assert!(edge_path(&g).is_empty());
    }

    #[test]
    fn non_finite_input_gives_an_empty_path() {
        let mut g = geometry(
            card(0.0, 0.0, 100.0, 40.0),
            EdgeAnchor::Auto,
            card(300.0, 0.0, 400.0, 40.0),
            EdgeAnchor::Auto,
        );
        g.zoom = f32::NAN;
        assert!(edge_path(&g).is_empty());
        g.zoom = 1.0;
        g.to_card.max.x = f32::INFINITY;
        assert!(edge_path(&g).is_empty());
    }

    #[test]
    fn overlapping_cards_fall_back_to_one_cubic() {
        let g = geometry(
            card(0.0, 0.0, 100.0, 40.0),
            side(NodeSide::Right, 0.5),
            card(50.0, 0.0, 150.0, 40.0),
            side(NodeSide::Right, 0.5),
        );
        assert_eq!(edge_path(&g).segments().len(), 1);
    }

    #[test]
    fn route_label_point_is_the_middle_of_the_longest_leg() {
        let g = geometry(
            card(300.0, 0.0, 400.0, 60.0),
            side(NodeSide::Right, 0.5),
            card(100.0, 0.0, 200.0, 60.0),
            side(NodeSide::Left, 0.5),
        );
        let middle = edge_path(&g).label_point().unwrap();
        assert!(middle.distance(Vec2::new(250.0, -16.0)) < 1e-3);
    }

    struct Rng(u32);

    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            (self.0 >> 8) as f32 / (1u32 << 24) as f32
        }

        fn range(&mut self, min: f32, max: f32) -> f32 {
            min + (max - min) * self.next()
        }

        fn side(&mut self) -> NodeSide {
            [
                NodeSide::Left,
                NodeSide::Right,
                NodeSide::Top,
                NodeSide::Bottom,
            ][(self.next() * 4.0) as usize % 4]
        }
    }

    fn separated(a: Rect, b: Rect, gap: f32) -> bool {
        a.max.x + gap <= b.min.x
            || b.max.x + gap <= a.min.x
            || a.max.y + gap <= b.min.y
            || b.max.y + gap <= a.min.y
    }

    fn anchor(rng: &mut Rng) -> EdgeAnchor {
        let position = if rng.next() < 0.25 {
            if rng.next() < 0.5 {
                0.0
            } else {
                1.0
            }
        } else {
            rng.next()
        };
        side(rng.side(), position)
    }

    #[test]
    fn sampled_routes_never_enter_their_own_cards() {
        const CASES: usize = 20_000;
        let mut rng = Rng(0x9e37_79b9);
        let mut checked = 0;
        while checked < CASES {
            let from_card = Rect::from_center_size(
                Vec2::new(rng.range(-300.0, 300.0), rng.range(-300.0, 300.0)),
                Vec2::new(rng.range(30.0, 200.0), rng.range(20.0, 120.0)),
            );
            let same_node = rng.next() < 0.1;
            let to_card = if same_node {
                from_card
            } else {
                Rect::from_center_size(
                    Vec2::new(rng.range(-300.0, 300.0), rng.range(-300.0, 300.0)),
                    Vec2::new(rng.range(30.0, 200.0), rng.range(20.0, 120.0)),
                )
            };
            if !same_node && !separated(from_card, to_card, 0.5) {
                continue;
            }
            let lanes = if rng.next() < 0.2 { 3 } else { 1 };
            let clearance = if rng.next() < 0.25 {
                0.0
            } else {
                rng.range(0.0, 40.0)
            };
            let mut inset = || {
                if rng.next() < 0.5 {
                    0.0
                } else {
                    rng.range(0.0, 12.0)
                }
            };
            let (from_inset, to_inset) = (inset(), inset());
            let g = EdgeGeometry {
                from_card,
                to_card,
                same_node,
                from_anchor: anchor(&mut rng),
                to_anchor: anchor(&mut rng),
                clearance,
                from_inset,
                to_inset,
                lanes,
                lane: (rng.next() * lanes as f32) as usize % lanes,
                ..Default::default()
            };
            let path = edge_path(&g);
            if let Some(point) = first_inside(&path, &[from_card, to_card], 64) {
                panic!("{g:?} enters a card at {point}: {:?}", path.segments());
            }
            assert!(
                path.segments().len() <= MAX_EDGE_SEGMENTS,
                "{g:?} has {} segments",
                path.segments().len()
            );
            checked += 1;
        }
    }

    #[test]
    fn corner_self_loop_without_clearance_keeps_out_of_its_card() {
        let card = card(0.0, 0.0, 100.0, 40.0);
        let g = EdgeGeometry {
            from_card: card,
            to_card: card,
            same_node: true,
            from_anchor: side(NodeSide::Right, 0.0),
            to_anchor: side(NodeSide::Left, 1.0),
            clearance: 0.0,
            ..Default::default()
        };
        assert_eq!(first_inside(&edge_path(&g), &[card], 2000), None);
    }

    #[test]
    fn insets_shrink_to_fit_a_narrow_gap() {
        let g = EdgeGeometry {
            from_card: card(0.0, 0.0, 100.0, 40.0),
            to_card: card(105.9, 0.0, 205.9, 40.0),
            from_anchor: side(NodeSide::Right, 0.5),
            to_anchor: side(NodeSide::Left, 0.5),
            to_inset: 6.0,
            ..Default::default()
        };
        let path = edge_path(&g);
        assert_eq!(first_inside(&path, &[g.from_card, g.to_card], 2000), None);
        assert!((path.tips()[1].x - (105.9 - 2.95)).abs() < 1e-3);
    }

    #[test]
    fn path_around_both_cards_keeps_out_of_them() {
        let from_card = card(0.0, 0.0, 100.0, 40.0);
        let to_card = card(110.0, -200.0, 140.0, 240.0);
        let ends = RouteEnds {
            p0: Vec2::new(100.0, 20.0),
            n0: Vec2::X,
            p3: Vec2::new(140.0, 20.0),
            n3: Vec2::X,
            from_card,
            to_card,
            same_node: false,
        };
        let route = around(&ends, 16.0).unwrap();
        assert!(route.segments.len() <= MAX_EDGE_SEGMENTS);
        let path = EdgePath::from_parts(route.segments, [Dir2::X, Dir2::NEG_X], Vec2::ZERO);
        assert_eq!(first_inside(&path, &[from_card, to_card], 2000), None);
        assert_eq!(path.tips(), [ends.p0, ends.p3]);
    }
}
