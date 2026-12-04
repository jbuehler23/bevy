use alloc::{vec, vec::Vec};
use std::time::Instant;

use bevy_math::Vec2;

use super::*;

const LAYERINGS: [GraphLayering; 2] = [GraphLayering::FromSources, GraphLayering::FromTargets];

const FLOWS: [GraphFlow; 4] = [
    GraphFlow::LeftToRight,
    GraphFlow::RightToLeft,
    GraphFlow::TopToBottom,
    GraphFlow::BottomToTop,
];
const EPSILON: f32 = 1e-3;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound.max(1) as u64) as usize
    }

    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (self.next() % 10_000) as f32 / 10_000.0 * (high - low)
    }
}

fn random_sizes(rng: &mut Rng, count: usize) -> Vec<Vec2> {
    (0..count)
        .map(|_| Vec2::new(rng.range(40.0, 220.0), rng.range(20.0, 120.0)))
        .collect()
}

/// A graph with cycles, self-loops, parallel edges and disconnected parts.
fn random_graph(seed: u64) -> (Vec<Vec2>, Vec<(usize, usize)>) {
    let mut rng = Rng(seed * 2 + 1);
    let count = rng.below(32);
    let sizes = random_sizes(&mut rng, count);
    let mut edges = Vec::new();
    if count > 0 {
        for _ in 0..rng.below(2 * count + 1) {
            let from = rng.below(count);
            let to = match rng.below(10) {
                0 => from,
                1 if !edges.is_empty() => {
                    let (a, b) = edges[rng.below(edges.len())];
                    edges.push((a, b));
                    continue;
                }
                _ => rng.below(count),
            };
            edges.push((from, to));
        }
    }
    (sizes, edges)
}

/// A connected graph: a random spanning tree plus random extra edges.
fn connected_graph(seed: u64, count: usize) -> (Vec<Vec2>, Vec<(usize, usize)>) {
    let mut rng = Rng(seed * 2 + 1);
    let sizes = random_sizes(&mut rng, count);
    let mut edges: Vec<(usize, usize)> = (1..count).map(|node| (rng.below(node), node)).collect();
    for _ in 0..count {
        edges.push((rng.below(count), rng.below(count)));
    }
    (sizes, edges)
}

/// A random forest whose edges point from parent to child. With `split`, about one node in
/// eight is a root.
fn random_forest(seed: u64, count: usize, split: bool) -> (Vec<Vec2>, Vec<(usize, usize)>) {
    let mut rng = Rng(seed * 2 + 1);
    let sizes = random_sizes(&mut rng, count);
    let mut edges = Vec::new();
    for node in 1..count {
        if !split || rng.below(8) != 0 {
            edges.push((rng.below(node), node));
        }
    }
    (sizes, edges)
}

fn assert_no_overlap(positions: &[Vec2], sizes: &[Vec2], context: &str) {
    for a in 0..positions.len() {
        assert!(
            positions[a].is_finite(),
            "{context}: node {a} is not finite"
        );
        for b in a + 1..positions.len() {
            let (min_a, max_a) = (positions[a], positions[a] + sizes[a]);
            let (min_b, max_b) = (positions[b], positions[b] + sizes[b]);
            let apart = min_a.x >= max_b.x - EPSILON
                || min_b.x >= max_a.x - EPSILON
                || min_a.y >= max_b.y - EPSILON
                || min_b.y >= max_a.y - EPSILON;
            assert!(apart, "{context}: nodes {a} and {b} overlap");
        }
    }
}

/// A node's start and end along the flow.
fn along(flow: GraphFlow, position: Vec2, size: Vec2) -> (f32, f32) {
    match flow {
        GraphFlow::LeftToRight => (position.x, position.x + size.x),
        GraphFlow::RightToLeft => (-(position.x + size.x), -position.x),
        GraphFlow::TopToBottom => (position.y, position.y + size.y),
        _ => (-(position.y + size.y), -position.y),
    }
}

/// A node's center across the flow.
fn across(flow: GraphFlow, position: Vec2, size: Vec2) -> f32 {
    let center = position + size / 2.0;
    match flow {
        GraphFlow::LeftToRight | GraphFlow::RightToLeft => center.y,
        _ => center.x,
    }
}

#[test]
fn no_two_cards_overlap_in_random_graphs() {
    let spacing = GraphLayoutSpacing::default();
    for seed in 0..300 {
        let (sizes, edges) = random_graph(seed);
        for flow in FLOWS {
            for layering in LAYERINGS {
                let layered = layered_layout(&sizes, &edges, flow, &spacing, layering);
                assert_eq!(layered.positions.len(), sizes.len());
                assert_no_overlap(
                    &layered.positions,
                    &sizes,
                    &alloc::format!("layered {seed} {flow:?} {layering:?}"),
                );
            }
            let tree = tree_layout(&sizes, &edges, flow, &spacing);
            assert_no_overlap(&tree, &sizes, &alloc::format!("tree {seed} {flow:?}"));
        }
    }
}

#[test]
fn empty_and_single_node_graphs_lay_out() {
    let spacing = GraphLayoutSpacing::default();
    let empty = layered_layout(
        &[],
        &[],
        GraphFlow::LeftToRight,
        &spacing,
        GraphLayering::FromSources,
    );
    assert!(empty.positions.is_empty() && empty.reversed.is_empty());
    assert!(tree_layout(&[], &[], GraphFlow::TopToBottom, &spacing).is_empty());

    let one = [Vec2::new(100.0, 40.0)];
    let looped = [(0, 0), (0, 0)];
    for flow in FLOWS {
        let layered = layered_layout(&one, &looped, flow, &spacing, GraphLayering::FromSources);
        assert_eq!(layered.positions, vec![Vec2::ZERO]);
        assert_eq!(layered.reversed, vec![false, false]);
        assert_eq!(tree_layout(&one, &looped, flow, &spacing), vec![Vec2::ZERO]);
    }
}

#[test]
fn edges_out_of_range_are_ignored() {
    let sizes = [Vec2::new(80.0, 30.0); 2];
    let layout = layered_layout(
        &sizes,
        &[(0, 1), (0, 7), (9, 1)],
        GraphFlow::LeftToRight,
        &GraphLayoutSpacing::default(),
        GraphLayering::FromSources,
    );
    assert_eq!(layout.reversed, vec![false; 3]);
    assert!(layout.positions[1].x > layout.positions[0].x);
}

#[test]
fn edges_point_along_the_flow_unless_reversed() {
    let spacing = GraphLayoutSpacing::default();
    for seed in 0..300 {
        let (sizes, edges) = random_graph(seed);
        for flow in FLOWS {
            let layout = layered_layout(&sizes, &edges, flow, &spacing, GraphLayering::FromSources);
            for (index, &(from, to)) in edges.iter().enumerate() {
                if from == to {
                    assert!(!layout.reversed[index]);
                    continue;
                }
                let (_, from_end) = along(flow, layout.positions[from], sizes[from]);
                let (to_start, to_end) = along(flow, layout.positions[to], sizes[to]);
                let (from_start, _) = along(flow, layout.positions[from], sizes[from]);
                if layout.reversed[index] {
                    assert!(
                        to_end <= from_start + EPSILON,
                        "{seed} {flow:?} edge {index}"
                    );
                } else {
                    assert!(
                        from_end <= to_start + EPSILON,
                        "{seed} {flow:?} edge {index}"
                    );
                }
            }
        }
    }
}

#[test]
fn acyclic_graphs_reverse_no_edges_and_a_cycle_reverses_one() {
    let spacing = GraphLayoutSpacing::default();
    for seed in 0..100 {
        let (sizes, edges) = random_forest(seed, 30, true);
        let mut rng = Rng(seed + 7);
        let mut dag = edges.clone();
        for _ in 0..20 {
            let (a, b) = (rng.below(30), rng.below(30));
            if a != b {
                dag.push((a.min(b), a.max(b)));
            }
        }
        let layout = layered_layout(
            &sizes,
            &dag,
            GraphFlow::LeftToRight,
            &spacing,
            GraphLayering::FromSources,
        );
        assert!(layout.reversed.iter().all(|&flip| !flip), "seed {seed}");
    }

    let sizes = [Vec2::new(80.0, 30.0); 5];
    let cycle = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 0)];
    let layout = layered_layout(
        &sizes,
        &cycle,
        GraphFlow::LeftToRight,
        &spacing,
        GraphLayering::FromSources,
    );
    assert_eq!(layout.reversed, vec![false, false, false, false, true]);
    assert_eq!(layout.layers, vec![0, 1, 2, 3, 4]);
}

#[test]
fn sources_sit_just_before_their_nearest_successor() {
    let sizes = [Vec2::new(80.0, 30.0); 5];
    let edges = [(0, 1), (1, 2), (2, 3), (4, 3)];
    let layout = layered_layout(
        &sizes,
        &edges,
        GraphFlow::LeftToRight,
        &GraphLayoutSpacing::default(),
        GraphLayering::FromSources,
    );
    assert_eq!(layout.layers, vec![0, 1, 2, 3, 2]);
}

#[test]
fn a_crossing_is_removed_by_ordering() {
    let sizes = [Vec2::new(80.0, 30.0); 4];
    let edges = [(0, 3), (1, 2)];
    let layout = layered_layout(
        &sizes,
        &edges,
        GraphFlow::LeftToRight,
        &GraphLayoutSpacing::default(),
        GraphLayering::FromSources,
    );
    let p = &layout.positions;
    assert_eq!(p[0].y < p[1].y, p[3].y < p[2].y);
}

#[test]
fn trees_center_parents_over_their_children() {
    let spacing = GraphLayoutSpacing::default();
    for seed in 0..100 {
        let (sizes, edges) = random_forest(seed, 25, true);
        for flow in FLOWS {
            let positions = tree_layout(&sizes, &edges, flow, &spacing);
            assert_no_overlap(&positions, &sizes, "tree");
            for parent in 0..sizes.len() {
                let children: Vec<usize> = edges
                    .iter()
                    .filter(|&&(from, _)| from == parent)
                    .map(|&(_, to)| to)
                    .collect();
                let (Some(&first), Some(&last)) = (children.first(), children.last()) else {
                    continue;
                };
                let center = |node: usize| across(flow, positions[node], sizes[node]);
                let middle = (center(first) + center(last)) / 2.0;
                assert!(
                    (center(parent) - middle).abs() < EPSILON,
                    "{seed} {flow:?} parent {parent}"
                );
                let (_, parent_end) = along(flow, positions[parent], sizes[parent]);
                for &child in &children {
                    let (child_start, _) = along(flow, positions[child], sizes[child]);
                    assert!(parent_end + spacing.layer <= child_start + EPSILON);
                }
                for pair in children.windows(2) {
                    assert!(
                        center(pair[0]) < center(pair[1]),
                        "children keep edge order"
                    );
                }
            }
        }
    }
}

#[test]
fn trees_ignore_cross_links_for_placement() {
    let spacing = GraphLayoutSpacing::default();
    let (sizes, edges) = random_forest(3, 25, false);
    let mut linked = edges.clone();
    linked.extend([(20, 2), (5, 5), (24, 1)]);
    let plain = tree_layout(&sizes, &edges, GraphFlow::TopToBottom, &spacing);
    let crossed = tree_layout(&sizes, &linked, GraphFlow::TopToBottom, &spacing);
    let shift = crossed[0] - plain[0];
    for (a, b) in plain.iter().zip(&crossed) {
        assert!((*b - *a - shift).length() < EPSILON);
    }
}

#[test]
fn layouts_are_deterministic() {
    let spacing = GraphLayoutSpacing::default();
    for seed in 0..50 {
        let (sizes, edges) = random_graph(seed);
        let flow = FLOWS[seed as usize % 4];
        for layering in LAYERINGS {
            assert_eq!(
                layered_layout(&sizes, &edges, flow, &spacing, layering),
                layered_layout(&sizes, &edges, flow, &spacing, layering)
            );
        }
        assert_eq!(
            tree_layout(&sizes, &edges, flow, &spacing),
            tree_layout(&sizes, &edges, flow, &spacing)
        );
    }
}

/// Each node's rank among the nodes of its layer, ordered across the flow.
fn ranks_in_layers(layout: &LayeredLayout, sizes: &[Vec2], nodes: usize) -> Vec<(usize, usize)> {
    let flow = GraphFlow::TopToBottom;
    (0..nodes)
        .map(|node| {
            let center = across(flow, layout.positions[node], sizes[node]);
            let before = (0..nodes)
                .filter(|&other| {
                    layout.layers[other] == layout.layers[node]
                        && across(flow, layout.positions[other], sizes[other]) < center
                })
                .count();
            (layout.layers[node], before)
        })
        .collect()
}

#[test]
fn adding_a_leaf_keeps_existing_layers() {
    let spacing = GraphLayoutSpacing::default();
    let flow = GraphFlow::TopToBottom;
    for seed in 0..100 {
        let (mut sizes, mut edges) = connected_graph(seed, 30);
        let before = layered_layout(&sizes, &edges, flow, &spacing, GraphLayering::FromSources);
        let Some(parent) = (0..30).find(|&node| edges.iter().any(|&(_, to)| to == node)) else {
            continue;
        };
        sizes.push(Vec2::new(90.0, 40.0));
        edges.push((parent, 30));
        let after = layered_layout(&sizes, &edges, flow, &spacing, GraphLayering::FromSources);
        assert_eq!(after.layers[..30], before.layers[..]);
        assert_eq!(after.reversed[..edges.len() - 1], before.reversed[..]);
    }
}

#[test]
fn adding_a_root_keeps_existing_layers_counted_from_the_targets() {
    let spacing = GraphLayoutSpacing::default();
    let flow = GraphFlow::TopToBottom;
    let from_end = |layout: &LayeredLayout| -> Vec<usize> {
        let last = layout.layers.iter().copied().max().unwrap_or(0);
        layout.layers.iter().map(|&layer| last - layer).collect()
    };
    for seed in 0..100 {
        let (mut sizes, mut edges) = connected_graph(seed, 30);
        let before = layered_layout(&sizes, &edges, flow, &spacing, GraphLayering::FromTargets);
        let Some(child) = (0..30).find(|&node| edges.iter().any(|&(from, _)| from == node)) else {
            continue;
        };
        sizes.push(Vec2::new(90.0, 40.0));
        edges.push((30, child));
        let after = layered_layout(&sizes, &edges, flow, &spacing, GraphLayering::FromTargets);
        assert_eq!(from_end(&after)[..30], from_end(&before)[..], "seed {seed}");
        assert_eq!(after.reversed[..edges.len() - 1], before.reversed[..]);
    }
}

#[test]
fn layering_from_the_targets_lines_up_what_points_at_one_target() {
    let sizes = [Vec2::new(80.0, 30.0); 8];
    let edges = [(1, 0), (2, 0), (3, 0), (4, 1), (5, 1), (6, 2), (7, 6)];
    let spacing = GraphLayoutSpacing::default();
    let flow = GraphFlow::BottomToTop;
    let sources = layered_layout(&sizes, &edges, flow, &spacing, GraphLayering::FromSources);
    assert_ne!(sources.layers[1], sources.layers[2]);
    let targets = layered_layout(&sizes, &edges, flow, &spacing, GraphLayering::FromTargets);
    assert_eq!(targets.layers, vec![3, 2, 2, 2, 1, 1, 1, 0]);
}

#[test]
fn adding_a_leaf_to_a_small_graph_keeps_its_order() {
    let spacing = GraphLayoutSpacing::default();
    let mut sizes = vec![Vec2::new(100.0, 40.0); 7];
    let mut edges = vec![
        (0, 1),
        (0, 2),
        (1, 3),
        (2, 4),
        (1, 4),
        (3, 5),
        (4, 6),
        (6, 0),
    ];
    let before = layered_layout(
        &sizes,
        &edges,
        GraphFlow::TopToBottom,
        &spacing,
        GraphLayering::FromSources,
    );
    sizes.push(Vec2::new(60.0, 40.0));
    edges.push((3, 7));
    let after = layered_layout(
        &sizes,
        &edges,
        GraphFlow::TopToBottom,
        &spacing,
        GraphLayering::FromSources,
    );
    assert_eq!(
        ranks_in_layers(&after, &sizes, 7),
        ranks_in_layers(&before, &sizes, 7)
    );
}

#[test]
fn adding_a_leaf_keeps_tree_depths_and_order() {
    let spacing = GraphLayoutSpacing::default();
    let flow = GraphFlow::LeftToRight;
    for seed in 0..50 {
        let (mut sizes, mut edges) = random_forest(seed, 30, false);
        let before = tree_layout(&sizes, &edges, flow, &spacing);
        let parent = Rng(seed + 3).below(30);
        sizes.push(Vec2::new(90.0, 40.0));
        edges.push((parent, 30));
        let after = tree_layout(&sizes, &edges, flow, &spacing);
        let depth = |positions: &[Vec2], node: usize| positions[node].x + sizes[node].x / 2.0;
        for a in 0..30 {
            assert_eq!(depth(&before, a), depth(&after, a), "{seed}");
            for b in 0..30 {
                if depth(&before, a) == depth(&before, b) {
                    assert_eq!(before[a].y < before[b].y, after[a].y < after[b].y, "{seed}");
                }
            }
        }
    }
}

fn turn(vector: Vec2) -> Vec2 {
    Vec2::new(vector.y, vector.x)
}

#[test]
fn flows_are_mirrors_and_turns_of_one_layout() {
    let spacing = GraphLayoutSpacing::default();
    for seed in 0..50 {
        let (sizes, edges) = connected_graph(seed, 20);
        let turned: Vec<Vec2> = sizes.iter().map(|&size| turn(size)).collect();
        let check = |run: &dyn Fn(&[Vec2], GraphFlow) -> Vec<Vec2>| {
            let right = run(&sizes, GraphFlow::LeftToRight);
            let left = run(&sizes, GraphFlow::RightToLeft);
            let down = run(&turned, GraphFlow::TopToBottom);
            let up = run(&turned, GraphFlow::BottomToTop);
            let width = (0..sizes.len()).fold(0.0f32, |w, n| w.max(right[n].x + sizes[n].x));
            let height = (0..sizes.len()).fold(0.0f32, |h, n| h.max(down[n].y + turned[n].y));
            for node in 0..sizes.len() {
                let mirrored = Vec2::new(width - right[node].x - sizes[node].x, right[node].y);
                assert!((left[node] - mirrored).length() < EPSILON, "{seed} mirror");
                assert!(
                    (down[node] - turn(right[node])).length() < EPSILON,
                    "{seed} turn"
                );
                let flipped = Vec2::new(down[node].x, height - down[node].y - turned[node].y);
                assert!((up[node] - flipped).length() < EPSILON, "{seed} flip");
            }
        };
        check(&|sizes, flow| {
            layered_layout(sizes, &edges, flow, &spacing, GraphLayering::FromSources).positions
        });
        check(&|sizes, flow| tree_layout(sizes, &edges, flow, &spacing));
    }
}

#[test]
fn disconnected_parts_are_packed_in_order() {
    let spacing = GraphLayoutSpacing::default();
    let sizes = vec![Vec2::new(100.0, 40.0); 9];
    let edges = [(0, 1), (1, 2), (3, 4), (3, 5), (6, 7), (7, 8), (8, 6)];
    let layout = layered_layout(
        &sizes,
        &edges,
        GraphFlow::LeftToRight,
        &spacing,
        GraphLayering::FromSources,
    );
    assert_no_overlap(&layout.positions, &sizes, "parts");
    assert_eq!(layout.positions[0], Vec2::ZERO);
    let start = |nodes: core::ops::Range<usize>| {
        nodes.fold(Vec2::INFINITY, |min, node| min.min(layout.positions[node]))
    };
    let (a, b, c) = (start(0..3), start(3..6), start(6..9));
    assert!(a.y <= b.y && b.y <= c.y);
    assert!(a.y < b.y || a.x < b.x);
    assert!(b.y < c.y || b.x < c.x);
}

/// A schedule-like graph: ordering edges mostly forward along node order, a few back.
fn schedule_graph(nodes: usize, edges: usize) -> (Vec<Vec2>, Vec<(usize, usize)>) {
    let mut rng = Rng(99);
    let sizes = random_sizes(&mut rng, nodes);
    let links = (0..edges)
        .map(|index| {
            let from = rng.below(nodes);
            let to = (from + 1 + rng.below(60)).min(nodes - 1);
            if index % 200 == 0 {
                (to, from)
            } else {
                (from, to)
            }
        })
        .collect();
    (sizes, links)
}

#[test]
fn a_large_schedule_graph_lays_out_in_bounded_time() {
    let (sizes, edges) = schedule_graph(1500, 6000);
    let start = Instant::now();
    let layout = layered_layout(
        &sizes,
        &edges,
        GraphFlow::LeftToRight,
        &GraphLayoutSpacing::default(),
        GraphLayering::FromSources,
    );
    let elapsed = start.elapsed();
    assert_eq!(layout.positions.len(), 1500);
    assert!(elapsed.as_secs_f32() < 5.0, "took {elapsed:?}");
}

#[test]
fn long_edges_get_lanes_clear_of_cards() {
    let spacing = GraphLayoutSpacing::default();
    let mut lanes_seen = 0;
    for seed in 0..200 {
        let (sizes, edges) = random_graph(seed);
        for (flow, layering) in FLOWS
            .into_iter()
            .flat_map(|flow| LAYERINGS.map(|l| (flow, l)))
        {
            let layout = layered_layout(&sizes, &edges, flow, &spacing, layering);
            assert_eq!(layout.lanes.len(), edges.len());
            for (index, &(from, to)) in edges.iter().enumerate() {
                let lane = &layout.lanes[index];
                let span = layout.layers[from].abs_diff(layout.layers[to]);
                if span <= 1 {
                    assert!(lane.is_empty());
                    continue;
                }
                assert!(
                    lane.is_empty() || lane.len() == span - 1,
                    "{seed} edge {index}"
                );
                lanes_seen += lane.len();
                let (_, from_end) = along(flow, layout.positions[from], sizes[from]);
                let (to_start, to_end) = along(flow, layout.positions[to], sizes[to]);
                let (from_start, _) = along(flow, layout.positions[from], sizes[from]);
                let mut previous = None;
                for &point in lane {
                    let (step, _) = along(flow, point, Vec2::ZERO);
                    if layout.reversed[index] {
                        assert!(step < from_start && step > to_end);
                        assert!(previous.is_none_or(|p| step < p));
                    } else {
                        assert!(step > from_end && step < to_start);
                        assert!(previous.is_none_or(|p| step > p));
                    }
                    previous = Some(step);
                    for (node, &position) in layout.positions.iter().enumerate() {
                        let inside = point.cmpgt(position + EPSILON).all()
                            && point.cmplt(position + sizes[node] - EPSILON).all();
                        assert!(
                            !inside,
                            "{seed} {flow:?} lane of {index} is inside node {node}"
                        );
                    }
                }
            }
        }
    }
    assert!(lanes_seen > 100);
}

#[test]
fn lanes_stay_within_their_budget() {
    let sizes = vec![Vec2::new(100.0, 30.0); 200];
    let mut edges: Vec<(usize, usize)> = (1..200).map(|node| (node - 1, node)).collect();
    edges.extend((0..100).map(|node| (node, node + 100)));
    let layout = layered_layout(
        &sizes,
        &edges,
        GraphFlow::LeftToRight,
        &GraphLayoutSpacing::default(),
        GraphLayering::FromSources,
    );
    let points: usize = layout.lanes.iter().map(Vec::len).sum();
    assert!(points <= 4 * (sizes.len() + edges.len()));
    assert!(points > 0);
}

#[test]
fn parts_of_similar_size_share_rows() {
    let sizes = vec![Vec2::new(100.0, 40.0); 27];
    let edges: Vec<(usize, usize)> = (0..9)
        .flat_map(|part| [(3 * part, 3 * part + 1), (3 * part + 1, 3 * part + 2)])
        .collect();
    let spacing = GraphLayoutSpacing::default();
    let layout = layered_layout(
        &sizes,
        &edges,
        GraphFlow::TopToBottom,
        &spacing,
        GraphLayering::FromSources,
    );
    assert_no_overlap(&layout.positions, &sizes, "rows");
    let tops: Vec<f32> = (0..9).map(|part| layout.positions[3 * part].y).collect();
    assert_eq!(
        tops[0], tops[1],
        "the first two parts share a row: {tops:?}"
    );
    assert!(
        tops[8] > tops[0],
        "the parts wrap into more than one row: {tops:?}"
    );
}
