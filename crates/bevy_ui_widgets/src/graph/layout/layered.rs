use alloc::{
    collections::{BTreeSet, VecDeque},
    vec,
    vec::Vec,
};

use bevy_math::Vec2;

use super::arrange::arrange;
use crate::graph::{GraphFlow, GraphLayering, GraphLayoutSpacing};

/// Down and up sweeps of crossing reduction.
const ORDER_SWEEPS: usize = 4;
/// Down and up passes of coordinate assignment.
const COORDINATE_PASSES: usize = 4;
/// How weakly a node with no neighbors on the reference side holds its place.
const LOOSE_WEIGHT: f32 = 1e-3;
/// Lane points allowed per node and edge of the input, which bounds the work for long edges.
const LANE_POINTS_PER_ITEM: usize = 4;

/// The result of [`layered_layout`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayeredLayout {
    /// The canvas-space top left corner of each node.
    pub positions: Vec<Vec2>,
    /// The layer of each node, counted along the flow from 0 within its connected part.
    pub layers: Vec<usize>,
    /// For each edge, whether it was reversed to break a cycle, so it points against the flow.
    /// Self-loops are never reversed.
    pub reversed: Vec<bool>,
    /// For each edge that spans more than one layer, the canvas-space points of its lane through
    /// the layers between its ends, from its source to its target. Empty for other edges, and
    /// for long edges beyond the lane budget.
    pub lanes: Vec<Vec<Vec2>>,
}

/// Places a directed graph in layers along `flow`, so most edges point forward.
///
/// `sizes` holds each node's card size and `edges` links node indices; edges with an end out of
/// range are ignored. First, cycles are broken by reversing the back edges of a depth-first
/// search, or the edges that point back in a greedy sequence of the nodes if those are fewer.
/// With [`GraphLayering::FromSources`], each node then takes the layer after its furthest
/// predecessor, and nodes with only outgoing edges move up to just before their nearest successor.
/// [`GraphLayering::FromTargets`] does the same from the other end: each node takes the layer
/// before its furthest successor, and nodes with only incoming edges move down to just after their
/// nearest predecessor. Sweeps of the barycenter heuristic
/// order each layer to reduce crossings, keeping the order with the fewest. Last, each node is
/// placed as close as its order allows to the mean of its neighbors. Ties keep input order.
/// Each connected part is laid out alone and the parts are packed in rows in the order of their
/// first node.
///
/// An edge that spans several layers takes a zero-width slot in each layer between its ends, so
/// ordering and placement keep a lane free for it; [`LayeredLayout::lanes`] holds the points.
/// Lanes go to the shortest long edges first, up to four points per node and edge of the input;
/// longer edges beyond that get no lane and may pass behind cards.
///
/// The cost is about `O(N log N)` for `N` nodes, edges and lane points, and lane points are at
/// most four times the nodes and edges.
pub fn layered_layout(
    sizes: &[Vec2],
    edges: &[(usize, usize)],
    flow: GraphFlow,
    spacing: &GraphLayoutSpacing,
    layering: GraphLayering,
) -> LayeredLayout {
    let mut reversed = vec![false; edges.len()];
    let mut layers = vec![0; sizes.len()];
    let mut local = vec![0; sizes.len()];
    let mut lane_slots: Vec<Vec<usize>> = vec![Vec::new(); edges.len()];
    let mut budget = LANE_POINTS_PER_ITEM * (sizes.len() + edges.len());
    let mut produced = 0;
    let (positions, points) = arrange(sizes, edges, flow, spacing, |nodes, part_edges, extents| {
        for (index, &node) in nodes.iter().enumerate() {
            local[node] = index;
        }
        let count = nodes.len();
        let links: Vec<(usize, usize, usize)> = part_edges
            .iter()
            .filter_map(|&edge| {
                let (from, to) = edges[edge];
                (from != to).then(|| (local[from], local[to], edge))
            })
            .collect();
        let flipped = break_cycles(count, &links);
        let dag: Vec<(usize, usize)> = links
            .iter()
            .zip(&flipped)
            .map(|(&(from, to, edge), &flip)| {
                reversed[edge] = flip;
                if flip {
                    (to, from)
                } else {
                    (from, to)
                }
            })
            .collect();
        let mut layer = {
            let (succ, pred) = adjacency(count, &dag);
            match layering {
                GraphLayering::FromSources => assign_layers(&succ, &pred),
                GraphLayering::FromTargets => {
                    let from_targets = assign_layers(&pred, &succ);
                    let last = from_targets.iter().copied().max().unwrap_or(0);
                    from_targets.iter().map(|&layer| last - layer).collect()
                }
            }
        };
        for (&node, &layer) in nodes.iter().zip(&layer) {
            layers[node] = layer;
        }

        let mut long: Vec<(usize, usize)> = dag
            .iter()
            .enumerate()
            .filter_map(|(link, &(from, to))| {
                let span = layer[to] - layer[from];
                (span > 1).then_some((span, link))
            })
            .collect();
        long.sort_unstable();
        let mut part_extents: Vec<Vec2> = nodes.iter().map(|&node| extents[node]).collect();
        let mut lane_of: Vec<Option<core::ops::Range<usize>>> = vec![None; dag.len()];
        for (span, link) in long {
            if budget < span - 1 {
                break;
            }
            budget -= span - 1;
            let start = layer.len();
            let from = dag[link].0;
            for step in 1..span {
                layer.push(layer[from] + step);
                part_extents.push(Vec2::ZERO);
            }
            lane_of[link] = Some(start..layer.len());
        }
        let mut chained = Vec::with_capacity(dag.len());
        for (&(from, to), lane) in dag.iter().zip(&lane_of) {
            let mut previous = from;
            for slot in lane.clone().into_iter().flatten() {
                chained.push((previous, slot));
                previous = slot;
            }
            chained.push((previous, to));
        }

        let (succ, pred) = adjacency(layer.len(), &chained);
        let deepest = layer.iter().max().map_or(0, |&max| max + 1);
        let mut ranks: Vec<Vec<usize>> = vec![Vec::new(); deepest];
        for (node, &layer) in layer.iter().enumerate() {
            ranks[layer].push(node);
        }
        order_layers(&mut ranks, &layer, &succ, &pred);
        let mut corners = coordinates(&ranks, &succ, &pred, &part_extents, spacing);

        let mut points = Vec::new();
        for ((lane, &(_, _, edge)), &flip) in lane_of.iter().zip(&links).zip(&flipped) {
            let Some(lane) = lane else {
                continue;
            };
            let start = produced + points.len();
            points.extend(lane.clone().map(|slot| corners[slot]));
            let mut slots: Vec<usize> = (start..start + lane.len()).collect();
            if flip {
                slots.reverse();
            }
            lane_slots[edge] = slots;
        }
        produced += points.len();
        corners.truncate(count);
        (corners, points)
    });
    let lanes = lane_slots
        .iter()
        .map(|slots| slots.iter().map(|&slot| points[slot]).collect())
        .collect();
    LayeredLayout {
        positions,
        layers,
        reversed,
        lanes,
    }
}

/// The links to reverse to make the graph acyclic: the smaller of the sets [`depth_first_cut`]
/// and [`greedy_cut`] find, the first on a tie.
fn break_cycles(count: usize, links: &[(usize, usize, usize)]) -> Vec<bool> {
    let depth_first = depth_first_cut(count, links);
    let flips = |cut: &[bool]| cut.iter().filter(|&&flip| flip).count();
    if flips(&depth_first) == 0 {
        return depth_first;
    }
    let greedy = greedy_cut(count, links);
    if flips(&greedy) < flips(&depth_first) {
        greedy
    } else {
        depth_first
    }
}

/// The links a depth-first search finds pointing back to a node on its stack. Searches start
/// from nodes with no incoming links, then from any node not yet reached, in index order.
fn depth_first_cut(count: usize, links: &[(usize, usize, usize)]) -> Vec<bool> {
    let mut out: Vec<Vec<(usize, usize)>> = vec![Vec::new(); count];
    let mut incoming = vec![0usize; count];
    for (link, &(from, to, _)) in links.iter().enumerate() {
        out[from].push((to, link));
        incoming[to] += 1;
    }
    let mut flipped = vec![false; links.len()];
    let mut state = vec![0u8; count];
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let roots = (0..count)
        .filter(|&node| incoming[node] == 0)
        .chain(0..count);
    for root in roots {
        if state[root] != 0 {
            continue;
        }
        state[root] = 1;
        stack.push((root, 0));
        while let Some(&(node, next)) = stack.last() {
            let Some(&(to, link)) = out[node].get(next) else {
                state[node] = 2;
                stack.pop();
                continue;
            };
            if let Some(top) = stack.last_mut() {
                top.1 += 1;
            }
            match state[to] {
                0 => {
                    state[to] = 1;
                    stack.push((to, 0));
                }
                1 => flipped[link] = true,
                _ => {}
            }
        }
    }
    flipped
}

/// The links pointing back in a greedy sequence of the nodes: sinks go to the back, sources to
/// the front, and otherwise the node with the most outgoing links over incoming links goes to
/// the front, lowest index first.
fn greedy_cut(count: usize, links: &[(usize, usize, usize)]) -> Vec<bool> {
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut inc: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(from, to, _) in links {
        out[from].push(to);
        inc[to].push(from);
    }
    let mut outgoing: Vec<isize> = out.iter().map(|o| o.len() as isize).collect();
    let mut incoming: Vec<isize> = inc.iter().map(|i| i.len() as isize).collect();
    let key = |node: usize, outgoing: &[isize], incoming: &[isize]| {
        (incoming[node] - outgoing[node], node)
    };
    let mut remaining: BTreeSet<(isize, usize)> = (0..count)
        .map(|node| key(node, &outgoing, &incoming))
        .collect();
    let mut sinks: VecDeque<usize> = (0..count).filter(|&n| outgoing[n] == 0).collect();
    let mut sources: VecDeque<usize> = (0..count).filter(|&n| incoming[n] == 0).collect();
    let mut removed = vec![false; count];
    let mut front = Vec::with_capacity(count);
    let mut back = Vec::new();
    while !remaining.is_empty() {
        let node = if let Some(node) = sinks.pop_front() {
            if removed[node] {
                continue;
            }
            back.push(node);
            node
        } else if let Some(node) = sources.pop_front() {
            if removed[node] {
                continue;
            }
            front.push(node);
            node
        } else if let Some(&(_, node)) = remaining.first() {
            front.push(node);
            node
        } else {
            break;
        };
        removed[node] = true;
        remaining.remove(&key(node, &outgoing, &incoming));
        for &to in &out[node] {
            if !removed[to] {
                remaining.remove(&key(to, &outgoing, &incoming));
                incoming[to] -= 1;
                remaining.insert(key(to, &outgoing, &incoming));
                if incoming[to] == 0 {
                    sources.push_back(to);
                }
            }
        }
        for &from in &inc[node] {
            if !removed[from] {
                remaining.remove(&key(from, &outgoing, &incoming));
                outgoing[from] -= 1;
                remaining.insert(key(from, &outgoing, &incoming));
                if outgoing[from] == 0 {
                    sinks.push_back(from);
                }
            }
        }
    }
    let mut rank = vec![0; count];
    for (index, &node) in front.iter().chain(back.iter().rev()).enumerate() {
        rank[node] = index;
    }
    links
        .iter()
        .map(|&(from, to, _)| rank[from] > rank[to])
        .collect()
}

fn adjacency(count: usize, links: &[(usize, usize)]) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
    let mut succ = vec![Vec::new(); count];
    let mut pred = vec![Vec::new(); count];
    for &(from, to) in links {
        succ[from].push(to);
        pred[to].push(from);
    }
    (succ, pred)
}

/// Longest-path layers of an acyclic graph, with sources moved up to just before their
/// nearest successor.
fn assign_layers(succ: &[Vec<usize>], pred: &[Vec<usize>]) -> Vec<usize> {
    let count = succ.len();
    let mut waiting: Vec<usize> = pred.iter().map(Vec::len).collect();
    let mut order: Vec<usize> = (0..count).filter(|&node| waiting[node] == 0).collect();
    let mut layer = vec![0usize; count];
    let mut head = 0;
    while head < order.len() {
        let node = order[head];
        head += 1;
        for &to in &succ[node] {
            layer[to] = layer[to].max(layer[node] + 1);
            waiting[to] -= 1;
            if waiting[to] == 0 {
                order.push(to);
            }
        }
    }
    for &node in order.iter().rev() {
        if pred[node].is_empty()
            && let Some(nearest) = succ[node].iter().map(|&to| layer[to]).min()
        {
            layer[node] = nearest - 1;
        }
    }
    layer
}

/// Orders each layer by sweeps of the barycenter heuristic and keeps the order with the
/// fewest crossings between adjacent layers.
fn order_layers(
    ranks: &mut [Vec<usize>],
    layer: &[usize],
    succ: &[Vec<usize>],
    pred: &[Vec<usize>],
) {
    let mut position = vec![0usize; layer.len()];
    for rank in ranks.iter() {
        for (index, &node) in rank.iter().enumerate() {
            position[node] = index;
        }
    }
    let mut best = ranks.to_vec();
    let mut fewest = crossings(ranks, layer, succ, &position);
    for _ in 0..ORDER_SWEEPS {
        if fewest == 0 {
            break;
        }
        for rank in ranks.iter_mut().skip(1) {
            sort_by_barycenter(rank, pred, &mut position);
        }
        for rank in ranks.iter_mut().rev().skip(1) {
            sort_by_barycenter(rank, succ, &mut position);
        }
        let count = crossings(ranks, layer, succ, &position);
        if count < fewest {
            fewest = count;
            best.clone_from_slice(ranks);
        }
    }
    ranks.clone_from_slice(&best);
}

/// Sorts a layer by the mean position of each node's neighbors. A node with none keeps its
/// own position as its key, and ties keep the current order.
fn sort_by_barycenter(rank: &mut [usize], neighbors: &[Vec<usize>], position: &mut [usize]) {
    let mut keyed: Vec<(f32, usize)> = rank
        .iter()
        .map(|&node| {
            let around = &neighbors[node];
            let key = if around.is_empty() {
                position[node] as f32
            } else {
                around
                    .iter()
                    .map(|&other| position[other] as f32)
                    .sum::<f32>()
                    / around.len() as f32
            };
            (key, node)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (index, (slot, (_, node))) in rank.iter_mut().zip(keyed).enumerate() {
        *slot = node;
        position[node] = index;
    }
}

/// The number of crossings between edges that join adjacent layers.
fn crossings(
    ranks: &[Vec<usize>],
    layer: &[usize],
    succ: &[Vec<usize>],
    position: &[usize],
) -> usize {
    let mut total = 0;
    let mut targets = Vec::new();
    let mut tree = Vec::new();
    for (index, pair) in ranks.windows(2).enumerate() {
        targets.clear();
        for &node in &pair[0] {
            let start = targets.len();
            targets.extend(
                succ[node]
                    .iter()
                    .filter(|&&to| layer[to] == index + 1)
                    .map(|&to| position[to]),
            );
            targets[start..].sort_unstable();
        }
        tree.clear();
        tree.resize(pair[1].len() + 1, 0usize);
        for (seen, &target) in targets.iter().enumerate() {
            let mut at_most = 0;
            let mut slot = target + 1;
            while slot > 0 {
                at_most += tree[slot];
                slot &= slot - 1;
            }
            total += seen - at_most;
            let mut slot = target + 1;
            while slot < tree.len() {
                tree[slot] += 1;
                slot += slot.isolate_lowest_one();
            }
        }
    }
    total
}

/// Frame-space top left corners: layers stacked down the main axis, each centered in a band as
/// thick as its thickest card, and nodes along the cross axis near the mean of their neighbors.
fn coordinates(
    ranks: &[Vec<usize>],
    succ: &[Vec<usize>],
    pred: &[Vec<usize>],
    extents: &[Vec2],
    spacing: &GraphLayoutSpacing,
) -> Vec<Vec2> {
    let mut center = vec![0.0f32; extents.len()];
    for rank in ranks {
        let total: f32 = rank.iter().map(|&node| extents[node].x).sum::<f32>()
            + spacing.node * rank.len().saturating_sub(1) as f32;
        let mut cursor = -total / 2.0;
        for &node in rank {
            center[node] = cursor + extents[node].x / 2.0;
            cursor += extents[node].x + spacing.node;
        }
    }
    let mut offsets = Vec::new();
    let mut blocks = Vec::new();
    for _ in 0..COORDINATE_PASSES {
        for rank in ranks.iter().skip(1) {
            settle(
                rank,
                pred,
                extents,
                spacing.node,
                &mut center,
                &mut offsets,
                &mut blocks,
            );
        }
        for rank in ranks.iter().rev().skip(1) {
            settle(
                rank,
                succ,
                extents,
                spacing.node,
                &mut center,
                &mut offsets,
                &mut blocks,
            );
        }
    }
    let mut positions = vec![Vec2::ZERO; extents.len()];
    let mut band_start = 0.0;
    for rank in ranks {
        let band = rank
            .iter()
            .fold(0.0f32, |band, &node| band.max(extents[node].y));
        for &node in rank {
            positions[node] = Vec2::new(
                center[node] - extents[node].x / 2.0,
                band_start + (band - extents[node].y) / 2.0,
            );
        }
        band_start += band + spacing.layer;
    }
    positions
}

/// Moves a layer's nodes as close to the mean of their neighbors as their order and spacing
/// allow, by least squares. A node with no neighbors holds its place loosely.
fn settle(
    rank: &[usize],
    neighbors: &[Vec<usize>],
    extents: &[Vec2],
    gap: f32,
    center: &mut [f32],
    offsets: &mut Vec<f32>,
    blocks: &mut Vec<(f32, f32, usize)>,
) {
    offsets.clear();
    blocks.clear();
    let mut offset = 0.0;
    let mut previous: Option<usize> = None;
    for &node in rank {
        if let Some(previous) = previous {
            offset += (extents[previous].x + extents[node].x) / 2.0 + gap;
        }
        previous = Some(node);
        let around = &neighbors[node];
        let (wanted, weight) = if around.is_empty() {
            (center[node], LOOSE_WEIGHT)
        } else {
            let sum: f32 = around.iter().map(|&other| center[other]).sum();
            (sum / around.len() as f32, 1.0)
        };
        offsets.push(offset);
        blocks.push((weight, weight * (wanted - offset), 1));
        while blocks.len() > 1 {
            let last = blocks[blocks.len() - 1];
            let before = blocks[blocks.len() - 2];
            if before.1 / before.0 <= last.1 / last.0 {
                break;
            }
            blocks.pop();
            let merged = blocks.last_mut().unwrap();
            merged.0 += last.0;
            merged.1 += last.1;
            merged.2 += last.2;
        }
    }
    let mut index = 0;
    for &(weight, sum, count) in blocks.iter() {
        let value = sum / weight;
        for _ in 0..count {
            center[rank[index]] = value + offsets[index];
            index += 1;
        }
    }
}
