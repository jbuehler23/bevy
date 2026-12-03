use alloc::{vec, vec::Vec};
use core::mem;

use bevy_math::Vec2;

use super::arrange::arrange;
use crate::graph::{GraphFlow, GraphLayoutSpacing};

/// Places a graph as a tidy tree along `flow`: each parent centered over its children, and
/// subtrees side by side without overlapping.
///
/// `sizes` holds each node's card size and `edges` links node indices; edges with an end out of
/// range are ignored. Each node hangs under the source of its first incoming edge, so a caller
/// lists tree edges before cross links. Where those first edges form a cycle, its node of the
/// lowest index becomes a root. Other edges are ignored for placement. Children keep the order
/// of their edges. The trees of one connected part sit side by side in the order of their roots,
/// and the parts are packed in rows in the order of their first node.
///
/// The cost is about `O(V * D + E)` for `V` nodes of depth up to `D` and `E` edges.
pub fn tree_layout(
    sizes: &[Vec2],
    edges: &[(usize, usize)],
    flow: GraphFlow,
    spacing: &GraphLayoutSpacing,
) -> Vec<Vec2> {
    let mut local = vec![0; sizes.len()];
    arrange(sizes, edges, flow, spacing, |nodes, part_edges, extents| {
        for (index, &node) in nodes.iter().enumerate() {
            local[node] = index;
        }
        let count = nodes.len();
        let mut parent = vec![usize::MAX; count];
        for &edge in part_edges {
            let (from, to) = (local[edges[edge].0], local[edges[edge].1]);
            if from != to && parent[to] == usize::MAX {
                parent[to] = from;
            }
        }
        let mut walk = vec![usize::MAX; count];
        for start in 0..count {
            let mut node = start;
            while node != usize::MAX && walk[node] == usize::MAX {
                walk[node] = start;
                node = parent[node];
            }
            if node != usize::MAX && walk[node] == start {
                let mut lowest = node;
                let mut next = parent[node];
                while next != node {
                    lowest = lowest.min(next);
                    next = parent[next];
                }
                parent[lowest] = usize::MAX;
            }
        }
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut attached = vec![false; count];
        for &edge in part_edges {
            let (from, to) = (local[edges[edge].0], local[edges[edge].1]);
            if parent[to] == from && !attached[to] {
                attached[to] = true;
                children[from].push(to);
            }
        }
        let roots: Vec<usize> = (0..count)
            .filter(|&node| parent[node] == usize::MAX)
            .collect();
        let mut depth = vec![0usize; count];
        let mut order = roots.clone();
        let mut head = 0;
        while head < order.len() {
            let node = order[head];
            head += 1;
            for &child in &children[node] {
                depth[child] = depth[node] + 1;
                order.push(child);
            }
        }

        let extent = |node: usize| extents[nodes[node]];
        let mut contours: Vec<Vec<(f32, f32)>> = vec![Vec::new(); count];
        let mut offset = vec![0.0f32; count];
        for &node in order.iter().rev() {
            let below = merge(&children[node], &mut contours, &mut offset, spacing.node);
            let half = extent(node).x / 2.0;
            let mut contour = Vec::with_capacity(below.len() + 1);
            contour.push((-half, half));
            contour.extend(below);
            contours[node] = contour;
        }
        merge(&roots, &mut contours, &mut offset, spacing.node);

        let deepest = depth.iter().max().map_or(0, |&max| max + 1);
        let mut bands = vec![0.0f32; deepest];
        for node in 0..count {
            bands[depth[node]] = bands[depth[node]].max(extent(node).y);
        }
        let mut band_starts = Vec::with_capacity(deepest);
        let mut start = 0.0;
        for &band in &bands {
            band_starts.push(start);
            start += band + spacing.layer;
        }
        let mut center = vec![0.0f32; count];
        let mut positions = vec![Vec2::ZERO; count];
        for &node in &order {
            center[node] = offset[node]
                + if parent[node] == usize::MAX {
                    0.0
                } else {
                    center[parent[node]]
                };
            let size = extent(node);
            positions[node] = Vec2::new(
                center[node] - size.x / 2.0,
                band_starts[depth[node]] + (bands[depth[node]] - size.y) / 2.0,
            );
        }
        (positions, Vec::new())
    })
    .0
}

/// Places the subtrees of `children` side by side, each as close to the one before as their
/// contours allow, and centers the first and last on 0. Sets each child's `offset` and
/// returns the combined contour, one `(min, max)` cross extent per depth below the parent.
fn merge(
    children: &[usize],
    contours: &mut [Vec<(f32, f32)>],
    offset: &mut [f32],
    gap: f32,
) -> Vec<(f32, f32)> {
    let mut combined: Vec<(f32, f32)> = Vec::new();
    for (index, &child) in children.iter().enumerate() {
        let contour = mem::take(&mut contours[child]);
        let shift = if index == 0 {
            0.0
        } else {
            contour
                .iter()
                .zip(&combined)
                .fold(f32::NEG_INFINITY, |shift, (&(min, _), &(_, max))| {
                    shift.max(max - min + gap)
                })
        };
        for (depth, &(min, max)) in contour.iter().enumerate() {
            if let Some(level) = combined.get_mut(depth) {
                level.1 = max + shift;
            } else {
                combined.push((min + shift, max + shift));
            }
        }
        offset[child] = shift;
    }
    let (Some(&first), Some(&last)) = (children.first(), children.last()) else {
        return combined;
    };
    let middle = (offset[first] + offset[last]) / 2.0;
    for &child in children {
        offset[child] -= middle;
    }
    for level in &mut combined {
        level.0 -= middle;
        level.1 -= middle;
    }
    combined
}
