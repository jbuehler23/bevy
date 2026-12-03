use alloc::{vec, vec::Vec};

use bevy_math::{ops, Vec2};

use crate::graph::{GraphFlow, GraphLayoutSpacing};

/// The layout's own frame: depth runs down the main axis (`y`) and nodes of one depth sit along
/// the cross axis (`x`). Each flow is one transform of this frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct Frame(pub(super) GraphFlow);

impl Frame {
    /// A canvas-space card size as its cross and main extents.
    pub(super) fn extent(self, size: Vec2) -> Vec2 {
        match self.0 {
            GraphFlow::LeftToRight | GraphFlow::RightToLeft => Vec2::new(size.y, size.x),
            _ => size,
        }
    }

    /// The canvas-space top left corner of a card whose frame-space top left corner is
    /// `position` and whose frame extent is `extent`.
    pub(super) fn place(self, position: Vec2, extent: Vec2) -> Vec2 {
        match self.0 {
            GraphFlow::LeftToRight => Vec2::new(position.y, position.x),
            GraphFlow::RightToLeft => Vec2::new(-(position.y + extent.y), position.x),
            GraphFlow::BottomToTop => Vec2::new(position.x, -(position.y + extent.y)),
            _ => position,
        }
    }
}

/// The weakly connected parts of a graph, each as its node indices and edge indices in
/// ascending order, ordered by their first node. Edges with an end out of range are left out.
pub(super) fn components(count: usize, edges: &[(usize, usize)]) -> Vec<(Vec<usize>, Vec<usize>)> {
    let mut parent: Vec<usize> = (0..count).collect();
    let find = |parent: &mut Vec<usize>, mut node: usize| {
        while parent[node] != node {
            parent[node] = parent[parent[node]];
            node = parent[node];
        }
        node
    };
    for &(from, to) in edges {
        if from < count && to < count {
            let (a, b) = (find(&mut parent, from), find(&mut parent, to));
            if a != b {
                parent[a.max(b)] = a.min(b);
            }
        }
    }
    let mut slot = vec![usize::MAX; count];
    let mut parts: Vec<(Vec<usize>, Vec<usize>)> = Vec::new();
    for node in 0..count {
        let root = find(&mut parent, node);
        if slot[root] == usize::MAX {
            slot[root] = parts.len();
            parts.push((Vec::new(), Vec::new()));
        }
        parts[slot[root]].0.push(node);
    }
    for (index, &(from, to)) in edges.iter().enumerate() {
        if from < count && to < count {
            parts[slot[find(&mut parent, from)]].1.push(index);
        }
    }
    parts
}

/// The width over height that packed parts aim for, about that of a typical panel.
const PACK_ASPECT: f32 = 1.6;

/// Places boxes of the given sizes in rows, left to right and then top to bottom, in order,
/// with `gap` between them. Of the row widths that end a row after a whole number of boxes, the
/// one whose result is closest to [`PACK_ASPECT`] wins, the narrowest on a tie.
pub(super) fn pack(sizes: &[Vec2], gap: f32) -> Vec<Vec2> {
    let mut best: Option<(f32, Vec<Vec2>)> = None;
    let mut width = 0.0f32;
    let mut candidates: Vec<f32> = Vec::with_capacity(sizes.len());
    for (index, size) in sizes.iter().enumerate() {
        width += size.x + if index > 0 { gap } else { 0.0 };
        candidates.push(width);
    }
    let widest = sizes.iter().fold(0.0f32, |widest, size| widest.max(size.x));
    for row_width in candidates {
        if row_width < widest {
            continue;
        }
        let (positions, extent) = rows(sizes, gap, row_width);
        let miss = ops::ln(extent.x.max(1.0) / extent.y.max(1.0) / PACK_ASPECT).abs();
        if best.as_ref().is_none_or(|(fewest, _)| miss < *fewest) {
            best = Some((miss, positions));
        }
    }
    best.map(|(_, positions)| positions)
        .unwrap_or_else(|| rows(sizes, gap, widest).0)
}

/// Places boxes in rows that wrap at `row_width`, and returns their positions and the extent
/// of the whole.
fn rows(sizes: &[Vec2], gap: f32, row_width: f32) -> (Vec<Vec2>, Vec2) {
    let mut positions = Vec::with_capacity(sizes.len());
    let mut cursor = Vec2::ZERO;
    let mut row_height = 0.0f32;
    let mut extent = Vec2::ZERO;
    for &size in sizes {
        if cursor.x > 0.0 && cursor.x + size.x > row_width + 1e-3 {
            cursor = Vec2::new(0.0, cursor.y + row_height + gap);
            row_height = 0.0;
        }
        positions.push(cursor);
        extent = extent.max(cursor + size);
        cursor.x += size.x + gap;
        row_height = row_height.max(size.y);
    }
    (positions, extent)
}

/// Lays out each weakly connected part with `place`, turns it to the flow and packs the
/// parts. `place` gets a part's node and edge indices and the frame extent of every node, and
/// returns the frame-space top left corner of each of the part's nodes and any extra
/// frame-space points that move with the part. Returns the canvas-space node positions and the
/// extra points, in the order `place` gave them.
pub(super) fn arrange(
    sizes: &[Vec2],
    edges: &[(usize, usize)],
    flow: GraphFlow,
    spacing: &GraphLayoutSpacing,
    mut place: impl FnMut(&[usize], &[usize], &[Vec2]) -> (Vec<Vec2>, Vec<Vec2>),
) -> (Vec<Vec2>, Vec<Vec2>) {
    let frame = Frame(flow);
    let extents: Vec<Vec2> = sizes.iter().map(|&size| frame.extent(size)).collect();
    let mut positions = vec![Vec2::ZERO; sizes.len()];
    let mut points = Vec::new();
    let mut point_ranges = Vec::new();
    let mut boxes = Vec::new();
    let parts = components(sizes.len(), edges);
    for (nodes, part_edges) in &parts {
        let (corners, extra) = place(nodes, part_edges, &extents);
        let mut min = Vec2::INFINITY;
        let mut max = Vec2::NEG_INFINITY;
        for (&node, &corner) in nodes.iter().zip(&corners) {
            let position = frame.place(corner, extents[node]);
            positions[node] = position;
            min = min.min(position);
            max = max.max(position + sizes[node]);
        }
        let start = points.len();
        for point in extra {
            let point = frame.place(point, Vec2::ZERO);
            min = min.min(point);
            max = max.max(point);
            points.push(point);
        }
        for &node in nodes {
            positions[node] -= min;
        }
        for point in &mut points[start..] {
            *point -= min;
        }
        point_ranges.push(start..points.len());
        boxes.push(max - min);
    }
    let offsets = pack(&boxes, spacing.component);
    for (((nodes, _), offset), range) in parts.iter().zip(offsets).zip(point_ranges) {
        for &node in nodes {
            positions[node] += offset;
        }
        for point in &mut points[range] {
            *point += offset;
        }
    }
    (positions, points)
}
