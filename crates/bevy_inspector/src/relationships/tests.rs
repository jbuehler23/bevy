use super::*;
use crate::entity_tree::InspectorUi;
use alloc::vec;
use bevy_ecs::{
    component::Component,
    hierarchy::{ChildOf, Children},
};

#[derive(Component)]
#[relationship(relationship_target = TargetedBy)]
struct Targets(Entity);

#[derive(Component)]
#[relationship_target(relationship = Targets)]
struct TargetedBy(Vec<Entity>);

fn options(depth: usize) -> RelationshipGraphOptions {
    RelationshipGraphOptions {
        depth,
        ..Default::default()
    }
}

fn entities(graph: &RelationshipGraph) -> Vec<(Entity, usize)> {
    graph
        .nodes
        .iter()
        .map(|node| (node.entity, node.depth))
        .collect()
}

fn edge(kind: ComponentId, from: Entity, to: Entity) -> RelationshipEdge {
    RelationshipEdge { kind, from, to }
}

#[test]
fn each_child_gives_one_edge_to_its_parent() {
    let mut world = World::new();
    let root = world.spawn_empty().id();
    let a = world.spawn(ChildOf(root)).id();
    let b = world.spawn(ChildOf(root)).id();
    let child_of = world.component_id::<ChildOf>().unwrap();

    let graph = relationship_graph(&world, root, &options(2));
    assert_eq!(entities(&graph), [(root, 0), (a, 1), (b, 1)]);
    assert_eq!(
        graph.edges,
        [edge(child_of, a, root), edge(child_of, b, root)]
    );
    assert_eq!(graph.kinds.len(), 1);
    assert_eq!(graph.kinds[0].id, child_of);
    assert_eq!(graph.kinds[0].name, "ChildOf");
    assert_eq!((graph.found, graph.left_out, graph.beyond_depth), (2, 0, 0));

    let from_child = relationship_graph(&world, a, &options(2));
    assert_eq!(entities(&from_child), [(a, 0), (root, 1), (b, 2)]);
    assert_eq!(from_child.edges.len(), 2);
}

#[test]
fn the_depth_bounds_the_walk_and_counts_what_lies_past_it() {
    let mut world = World::new();
    let root = world.spawn_empty().id();
    let middle = world.spawn(ChildOf(root)).id();
    let leaf = world.spawn(ChildOf(middle)).id();
    let deeper = world.spawn(ChildOf(leaf)).id();

    let graph = relationship_graph(&world, root, &options(1));
    assert_eq!(entities(&graph), [(root, 0), (middle, 1)]);
    assert_eq!((graph.found, graph.beyond_depth), (1, 1));

    let graph = relationship_graph(&world, root, &options(3));
    assert_eq!(
        entities(&graph),
        [(root, 0), (middle, 1), (leaf, 2), (deeper, 3)]
    );
    assert_eq!((graph.found, graph.beyond_depth), (3, 0));
}

#[test]
fn kinds_cross_the_hierarchy_in_both_directions_sorted_by_name() {
    let mut world = World::new();
    let shelf = world.spawn_empty().id();
    let book = world.spawn(ChildOf(shelf)).id();
    let guard = world.spawn(Targets(shelf)).id();
    let child_of = world.component_id::<ChildOf>().unwrap();
    let targets = world.component_id::<Targets>().unwrap();

    let graph = relationship_graph(&world, book, &options(2));
    assert_eq!(entities(&graph), [(book, 0), (shelf, 1), (guard, 2)]);
    assert_eq!(
        graph.edges,
        [edge(child_of, book, shelf), edge(targets, guard, shelf)]
    );
    let names: Vec<&str> = graph.kinds.iter().map(|kind| kind.name.as_str()).collect();
    assert_eq!(names, ["ChildOf", "Targets"]);
}

#[test]
fn an_entity_past_its_cap_counts_the_rest_as_more() {
    let mut world = World::new();
    let root = world.spawn_empty().id();
    for _ in 0..5 {
        world.spawn(ChildOf(root));
    }
    let child_of = world.component_id::<ChildOf>().unwrap();
    let graph = relationship_graph(
        &world,
        root,
        &RelationshipGraphOptions {
            max_related: 3,
            ..Default::default()
        },
    );
    assert_eq!(graph.nodes.len(), 4);
    assert_eq!(graph.edges.len(), 3);
    assert_eq!(
        graph.more,
        [MoreRelated {
            entity: root,
            kind: child_of,
            side: RelationshipSide::Target,
            count: 2,
        }]
    );
    assert_eq!((graph.found, graph.left_out), (5, 2));
}

#[test]
fn the_node_cap_holds_across_entities() {
    let mut world = World::new();
    let root = world.spawn_empty().id();
    let a = world.spawn(ChildOf(root)).id();
    let b = world.spawn(ChildOf(root)).id();
    for parent in [a, b] {
        for _ in 0..3 {
            world.spawn(ChildOf(parent));
        }
    }
    let graph = relationship_graph(
        &world,
        root,
        &RelationshipGraphOptions {
            max_nodes: 5,
            ..Default::default()
        },
    );
    assert_eq!(graph.nodes.len(), 5);
    let counts: Vec<(Entity, usize)> = graph
        .more
        .iter()
        .map(|more| (more.entity, more.count))
        .collect();
    assert_eq!(counts, [(a, 1), (b, 3)]);
    assert_eq!((graph.found, graph.left_out), (8, 4));
    assert!(graph.complete);
}

#[test]
fn a_hidden_kind_is_listed_but_not_followed() {
    let mut world = World::new();
    let shelf = world.spawn_empty().id();
    let book = world.spawn(ChildOf(shelf)).id();
    let guard = world.spawn(Targets(shelf)).id();
    let child_of = world.component_id::<ChildOf>().unwrap();

    let graph = relationship_graph(
        &world,
        shelf,
        &RelationshipGraphOptions {
            hidden: vec![child_of],
            ..Default::default()
        },
    );
    assert_eq!(entities(&graph), [(shelf, 0), (guard, 1)]);
    assert!(graph.edges.iter().all(|edge| edge.kind != child_of));
    assert_eq!(graph.kinds.len(), 2);
    assert!(!entities(&graph).contains(&(book, 1)));
}

#[test]
fn the_inspectors_own_entities_are_left_out() {
    let mut world = World::new();
    let target = world.spawn_empty().id();
    let panel = world.spawn(InspectorUi).id();
    world.spawn((Targets(target), ChildOf(panel)));
    let graph = relationship_graph(&world, target, &options(2));
    assert_eq!(entities(&graph), [(target, 0)]);
    assert!(graph.edges.is_empty());
}

#[test]
fn a_missing_start_gives_an_empty_graph() {
    let mut world = World::new();
    let gone = world.spawn_empty().id();
    world.despawn(gone);
    assert_eq!(
        relationship_graph(&world, gone, &options(2)),
        RelationshipGraph::default()
    );
}

#[test]
fn a_self_relationship_gives_one_loop() {
    #[derive(Component)]
    #[relationship(relationship_target = LikedBy, allow_self_referential)]
    struct Likes(Entity);

    #[derive(Component)]
    #[relationship_target(relationship = Likes)]
    struct LikedBy(Vec<Entity>);

    let mut world = World::new();
    let entity = world.spawn_empty().id();
    world.entity_mut(entity).insert(Likes(entity));
    let likes = world.component_id::<Likes>().unwrap();
    let graph = relationship_graph(&world, entity, &options(2));
    assert_eq!(entities(&graph), [(entity, 0)]);
    assert_eq!(graph.edges, [edge(likes, entity, entity)]);
}

#[test]
fn related_entities_reads_either_side_up_to_the_limit() {
    let mut world = World::new();
    let parent = world.spawn_empty().id();
    let children: Vec<Entity> = (0..3).map(|_| world.spawn(ChildOf(parent)).id()).collect();
    let child_of = world.component_id::<ChildOf>().unwrap();
    let children_id = world.component_id::<Children>().unwrap();

    assert_eq!(
        related_entities(&world, children[0], child_of, 2),
        Some(RelatedEntities::Target(parent))
    );
    assert_eq!(
        related_entities(&world, parent, children_id, 2),
        Some(RelatedEntities::Sources {
            shown: children[..2].to_vec(),
            total: 3,
        })
    );
    assert_eq!(related_entities(&world, parent, child_of, 2), None);
    assert_eq!(
        relationship_component(&world, children_id),
        Some(RelationshipComponent {
            kind: child_of,
            side: RelationshipSide::Target,
        })
    );
}

#[test]
fn the_parent_is_kept_before_a_large_collection() {
    let mut world = World::new();
    let parent = world.spawn_empty().id();
    let entity = world.spawn(ChildOf(parent)).id();
    for _ in 0..30 {
        world.spawn(ChildOf(entity));
    }
    let child_of = world.component_id::<ChildOf>().unwrap();
    let graph = relationship_graph(&world, entity, &options(1));
    assert_eq!(graph.nodes[1].entity, parent);
    assert_eq!(graph.nodes.len(), 1 + MAX_RELATED_PER_ENTITY);
    assert_eq!(
        graph.more,
        [MoreRelated {
            entity,
            kind: child_of,
            side: RelationshipSide::Target,
            count: 30 - (MAX_RELATED_PER_ENTITY - 1),
        }]
    );
}

#[test]
fn two_large_collections_share_the_cap() {
    let mut world = World::new();
    let entity = world.spawn_empty().id();
    let mut children = Vec::new();
    let mut guards = Vec::new();
    for _ in 0..20 {
        children.push(world.spawn(ChildOf(entity)).id());
        guards.push(world.spawn(Targets(entity)).id());
    }
    let graph = relationship_graph(&world, entity, &options(1));
    let kept = |list: &[Entity]| {
        graph
            .nodes
            .iter()
            .filter(|node| list.contains(&node.entity))
            .count()
    };
    assert_eq!(kept(&children), MAX_RELATED_PER_ENTITY / 2);
    assert_eq!(kept(&guards), MAX_RELATED_PER_ENTITY / 2);
    let counts: Vec<usize> = graph.more.iter().map(|more| more.count).collect();
    assert_eq!(counts, [14, 14]);
    assert_eq!(graph.found, 40);
}

#[test]
fn a_cap_short_of_the_depth_makes_the_count_a_lower_bound() {
    let mut world = World::new();
    let root = world.spawn_empty().id();
    for _ in 0..4 {
        let child = world.spawn(ChildOf(root)).id();
        world.spawn(ChildOf(child));
    }
    let graph = relationship_graph(
        &world,
        root,
        &RelationshipGraphOptions {
            depth: 2,
            max_related: 2,
            ..Default::default()
        },
    );
    assert!(!graph.complete);
    assert_eq!(graph.left_out, 2);
}
