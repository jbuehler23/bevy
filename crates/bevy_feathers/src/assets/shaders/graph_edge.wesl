//! Draws a graph canvas edge: cubic Bezier segments stroked at an even width, ending in an
//! open chevron. With `EDGE_CLASS` the shader rebuilds one forward cubic from the node's size;
//! otherwise it reads the control points from its uniform. Lengths in the uniforms are in
//! physical pixels at zoom 1, the node's local units.
//!
//! The draw node sits inside the canvas's scaled content, so the shader measures the screen
//! pixel in local units from the derivatives of the local position. Stroke widths and the
//! smallest arrowhead are held on screen down to a zoom set by the uniform, and shrink with the
//! content below it. Distances are turned into screen pixels before antialiasing. Further out
//! the edge fades away before its stroke could outgrow the node.
import bevy_ui_render::ui_vertex_output::UiVertexOutput;

@if(EDGE_CLASS)
struct EdgeClass {
    color: vec4<f32>,
    /// x: stroke half width, y: box padding, z: longest automatic handle, w: arrow length.
    params: vec4<f32>,
    /// x, y: cosine and sine of the arrow spread, z: shortest arrow on screen, w: most local
    /// units per screen pixel that widths are held for.
    arrow: vec4<f32>,
    /// x: local units per screen pixel where the fade starts, y: where it ends.
    fade: vec4<f32>,
}

@if(EDGE_CLASS)
@group(1) @binding(0) var<uniform> edge: EdgeClass;

@if(!EDGE_CLASS)
struct EdgePath {
    color: vec4<f32>,
    /// x: stroke half width, y: arrow length, z, w: cosine and sine of the arrow spread.
    params: vec4<f32>,
    /// x, y: arrow tip, z, w: travel direction at the tip.
    tip: vec4<f32>,
    /// x: segment count, y: shortest arrow on screen, z: most local units per screen pixel that
    /// widths are held for.
    info: vec4<f32>,
    /// x: local units per screen pixel where the fade starts, y: where it ends.
    fade: vec4<f32>,
    /// Control points, two per vector: segment `s` uses points `3s` to `3s + 3`.
    points: array<vec4<f32>, 20>,
}

@if(!EDGE_CLASS)
@group(1) @binding(0) var<uniform> edge: EdgePath;

/// Largest chord error allowed when a curve is split into lines, in screen pixels.
const FLATTEN_TOLERANCE: f32 = 0.2;
/// Lines per piece before a curve is cut into more pieces.
const PIECE_LINES: f32 = 8.0;
const MAX_PIECES: f32 = 8.0;
const MAX_LINES: f32 = 48.0;

fn line_distance(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

fn cubic_point(p0: vec2<f32>, p1: vec2<f32>, p2: vec2<f32>, p3: vec2<f32>, t: f32) -> vec2<f32> {
    let u = 1.0 - t;
    return u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
}

fn cubic_velocity(p0: vec2<f32>, p1: vec2<f32>, p2: vec2<f32>, p3: vec2<f32>, t: f32) -> vec2<f32> {
    let u = 1.0 - t;
    return 3.0 * (u * u * (p1 - p0) + 2.0 * u * t * (p2 - p1) + t * t * (p3 - p2));
}

/// The smaller of `best` and the distance from `p` to the cubic.
///
/// The cubic is cut into pieces of equal parameter span, and a piece whose control box lies
/// farther than `reach` or `best` is skipped. Each remaining piece is split into as many lines
/// as Wang's bound asks for, so the chord error stays under `tolerance` while the curve needs
/// no more than `MAX_PIECES * MAX_LINES` lines in all.
fn cubic_distance(
    p: vec2<f32>,
    p0: vec2<f32>,
    p1: vec2<f32>,
    p2: vec2<f32>,
    p3: vec2<f32>,
    reach: f32,
    tolerance: f32,
    best_so_far: f32,
) -> f32 {
    let m = max(length(p0 - 2.0 * p1 + p2), length(p1 - 2.0 * p2 + p3));
    let total = max(ceil(sqrt(0.75 * m / tolerance)), 1.0);
    let pieces = u32(clamp(ceil(total / PIECE_LINES), 1.0, MAX_PIECES));
    let lines = u32(clamp(ceil(total / f32(pieces)), 1.0, MAX_LINES));
    let span = 1.0 / f32(pieces);
    let step = span / f32(lines);
    var best = best_so_far;
    for (var k = 0u; k < pieces; k++) {
        let a = f32(k) * span;
        let q0 = cubic_point(p0, p1, p2, p3, a);
        let q3 = cubic_point(p0, p1, p2, p3, a + span);
        let q1 = q0 + cubic_velocity(p0, p1, p2, p3, a) * (span / 3.0);
        let q2 = q3 - cubic_velocity(p0, p1, p2, p3, a + span) * (span / 3.0);
        let low = min(min(q0, q1), min(q2, q3));
        let high = max(max(q0, q1), max(q2, q3));
        let away = length(max(max(low - p, p - high), vec2(0.0)));
        if away > min(reach, best) {
            continue;
        }
        var previous = q0;
        for (var i = 1u; i <= lines; i++) {
            let next = cubic_point(p0, p1, p2, p3, a + f32(i) * step);
            best = min(best, line_distance(p, previous, next));
            previous = next;
        }
    }
    return best;
}

fn chevron_distance(p: vec2<f32>, tip: vec2<f32>, direction: vec2<f32>, size: f32, spread: vec2<f32>) -> f32 {
    let back = -direction;
    let left = vec2(back.x * spread.x - back.y * spread.y, back.x * spread.y + back.y * spread.x);
    let right = vec2(back.x * spread.x + back.y * spread.y, back.y * spread.x - back.x * spread.y);
    return min(line_distance(p, tip, tip + left * size), line_distance(p, tip, tip + right * size));
}

/// How much of a one pixel wide box filter centered `distance` from a stroke's center line the
/// stroke covers, all in screen pixels. Strokes thinner than a pixel fade instead of breaking up.
fn coverage(distance: f32, half_width: f32) -> f32 {
    return clamp(half_width - distance + 0.5, 0.0, 1.0) - clamp(-half_width - distance + 0.5, 0.0, 1.0);
}

/// The size of one screen pixel in local units. The node is only translated, turned, flipped and
/// scaled evenly, so both derivatives have the same length.
fn pixel_size(p: vec2<f32>) -> f32 {
    return 0.5 * (length(dpdx(p)) + length(dpdy(p)));
}

/// How much of an edge shows at `unit` local units per screen pixel.
fn fade_out(unit: f32, range: vec2<f32>) -> f32 {
    return clamp((range.y - unit) / (range.y - range.x), 0.0, 1.0);
}

/// Stroke half width, arrow length and early-out reach in local units, for one pixel of `unit`
/// local units, from widths given at zoom 1 and the shortest arrow on screen.
fn stroke_sizes(unit: f32, half_width: f32, arrow: f32, min_arrow: f32, max_unit: f32) -> vec3<f32> {
    let held = min(unit, max_unit);
    let local_half_width = half_width * held;
    return vec3(local_half_width, max(arrow, min_arrow * held), local_half_width + unit);
}

@if(EDGE_CLASS)
@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let p = in.uv * in.size;
    let unit = pixel_size(p);
    let shown = fade_out(unit, edge.fade.xy);
    if shown <= 0.0 {
        return vec4(0.0);
    }
    let sizes = stroke_sizes(unit, edge.params.x, edge.params.w, edge.arrow.z, edge.arrow.w);
    let pad = edge.params.y;
    let span = max(in.size - vec2(2.0 * pad), vec2(0.0));
    let handle = max(0.5 * span.x, min(span.x, edge.params.z));
    let p0 = vec2(pad);
    let p3 = p0 + span;
    let arrow = chevron_distance(p, p3, vec2(1.0, 0.0), sizes.y, edge.arrow.xy);
    let best = cubic_distance(
        p, p0, p0 + vec2(handle, 0.0), p3 - vec2(handle, 0.0), p3, sizes.z, FLATTEN_TOLERANCE * unit, arrow,
    );
    return vec4(edge.color.rgb, edge.color.a * shown * coverage(best / unit, sizes.x / unit));
}

@if(!EDGE_CLASS)
fn path_point(index: u32) -> vec2<f32> {
    let pair = edge.points[index / 2u];
    return select(pair.zw, pair.xy, index % 2u == 0u);
}

@if(!EDGE_CLASS)
@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let p = in.uv * in.size;
    let unit = pixel_size(p);
    let shown = fade_out(unit, edge.fade.xy);
    if shown <= 0.0 {
        return vec4(0.0);
    }
    let sizes = stroke_sizes(unit, edge.params.x, edge.params.y, edge.info.y, edge.info.z);
    let reach = sizes.z;
    let tolerance = FLATTEN_TOLERANCE * unit;
    var best = chevron_distance(p, edge.tip.xy, edge.tip.zw, sizes.y, edge.params.zw);
    let count = u32(edge.info.x);
    for (var s = 0u; s < count; s++) {
        let p0 = path_point(3u * s);
        let p1 = path_point(3u * s + 1u);
        let p2 = path_point(3u * s + 2u);
        let p3 = path_point(3u * s + 3u);
        let low = min(min(p0, p1), min(p2, p3)) - vec2(reach);
        let high = max(max(p0, p1), max(p2, p3)) + vec2(reach);
        if any(p < low) || any(p > high) {
            continue;
        }
        best = cubic_distance(p, p0, p1, p2, p3, reach, tolerance, best);
    }
    return vec4(edge.color.rgb, edge.color.a * shown * coverage(best / unit, sizes.x / unit));
}
