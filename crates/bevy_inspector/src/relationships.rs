//! Reading the relationships of the local world's entities.
//!
//! [`relationship_graph`] walks from one entity through every relationship it takes part in, in
//! both directions, and returns the entities it reaches and one edge for each relationship between
//! them. It reads any relationship through the accessor its components registered, as the details
//! panel's Relationships card does, and the
//! [`relationship_graph`](crate::relationship_graph) panel draws it.
//!
//! A relationship's kind is the component id of its relationship side, such as `ChildOf`, so
//! `ChildOf` and `Children` are one kind. An edge points from the entity that holds the
//! relationship component to the entity it names, such as from a child to its parent, and the two
//! sides of one relationship give one edge.

use alloc::{string::String, vec::Vec};

use bevy_ecs::{
    component::ComponentId, entity::Entity, relationship::RelationshipAccessor, world::World,
};
use bevy_platform::collections::{HashMap, HashSet};

use crate::entity_tree::is_excluded;

/// The depth a relationship graph walks to unless set otherwise.
pub const DEFAULT_GRAPH_DEPTH: usize = 2;

/// The most entities a relationship graph keeps unless set otherwise.
pub const MAX_GRAPH_NODES: usize = 150;

/// The most related entities a relationship graph adds for one entity unless set otherwise.
pub const MAX_RELATED_PER_ENTITY: usize = 12;

/// Which side of a relationship a component is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RelationshipSide {
    /// The relationship component, held by the entity that points at another, such as `ChildOf`.
    Source,
    /// The target component, held by the entity the others point at, such as `Children`.
    Target,
}

/// A component that is one side of a relationship, see [`relationship_component`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RelationshipComponent {
    pub(crate) kind: ComponentId,
    pub(crate) side: RelationshipSide,
}

/// Returns the kind and side of the relationship the component `id` is part of, or `None` when
/// it is part of none.
pub(crate) fn relationship_component(
    world: &World,
    id: ComponentId,
) -> Option<RelationshipComponent> {
    match *world.components().get_info(id)?.relationship_accessor()? {
        RelationshipAccessor::Relationship { .. } => Some(RelationshipComponent {
            kind: id,
            side: RelationshipSide::Source,
        }),
        RelationshipAccessor::RelationshipTarget { relationship, .. } => {
            Some(RelationshipComponent {
                kind: relationship,
                side: RelationshipSide::Target,
            })
        }
    }
}

/// The entities a relationship component holds, see [`related_entities`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RelatedEntities {
    /// The entity a relationship component points at.
    Target(Entity),
    /// The first entities that point at the holder of a target component, and how many there are.
    Sources { shown: Vec<Entity>, total: usize },
}

/// Reads the entities the relationship component `id` of `entity` holds in `world`, keeping at
/// most `limit` of a target component's sources. Returns `None` when `entity` does not have `id`
/// or `id` is part of no relationship.
pub(crate) fn related_entities(
    world: &World,
    entity: Entity,
    id: ComponentId,
    limit: usize,
) -> Option<RelatedEntities> {
    let mut shown = Vec::new();
    let mut total = 0;
    let side = for_each_related(world, entity, id, |related| {
        if shown.len() < limit.max(1) {
            shown.push(related);
        }
        total += 1;
        true
    })?;
    match side {
        RelationshipSide::Source => shown.first().copied().map(RelatedEntities::Target),
        RelationshipSide::Target => {
            shown.truncate(limit);
            Some(RelatedEntities::Sources { shown, total })
        }
    }
}

/// Calls `visit` with each entity the relationship component `id` of `entity` holds in `world`,
/// until it returns `false`. Returns the component's side, or `None` when `entity` does not have
/// `id` or `id` is part of no relationship.
#[expect(
    unsafe_code,
    reason = "Reads the entities of a relationship through its type-erased accessor."
)]
fn for_each_related(
    world: &World,
    entity: Entity,
    id: ComponentId,
    mut visit: impl FnMut(Entity) -> bool,
) -> Option<RelationshipSide> {
    let accessor = world.components().get_info(id)?.relationship_accessor()?;
    let ptr = world.get_entity(entity).ok()?.get_by_id(id).ok()?;
    match *accessor {
        RelationshipAccessor::Relationship {
            entity_field_offset,
            ..
        } => {
            // SAFETY: `ptr` and `accessor` both come from `world` for the component `id`, so `ptr`
            // points to a value of the type `accessor` was registered for. Registering it requires
            // `entity_field_offset` to be the offset of an `Entity` field of that type, so the
            // offset pointer stays inside the value and points to an initialized `Entity` that
            // lives as long as `ptr`. The read does not rely on that field being aligned.
            let target = unsafe {
                ptr.as_ptr()
                    .add(entity_field_offset)
                    .cast::<Entity>()
                    .read_unaligned()
            };
            visit(target);
            Some(RelationshipSide::Source)
        }
        RelationshipAccessor::RelationshipTarget { iter, .. } => {
            // SAFETY: `ptr` and `iter` both come from `world` for the component `id`, so `ptr`
            // points to a value of the type `iter` was registered to read.
            let entities = unsafe { iter(ptr) };
            for related in entities {
                if !visit(related) {
                    break;
                }
            }
            Some(RelationshipSide::Target)
        }
    }
}

/// The relationship components of `entity` in `world` whose kind is not in `hidden`, in the
/// order its archetype lists them, and every kind met added to `kinds`.
fn relationship_components(
    world: &World,
    entity: Entity,
    hidden: &[ComponentId],
    kinds: &mut HashSet<ComponentId>,
) -> Vec<(ComponentId, RelationshipComponent)> {
    let Ok(entity_ref) = world.get_entity(entity) else {
        return Vec::new();
    };
    entity_ref
        .archetype()
        .iter_components()
        .filter_map(|id| {
            let component = relationship_component(world, id)?;
            kinds.insert(component.kind);
            (!hidden.contains(&component.kind)).then_some((id, component))
        })
        .collect()
}

/// What [`relationship_graph`] follows and keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipGraphOptions {
    /// How many relationship steps from the start entity are followed.
    pub depth: usize,
    /// The most entities the graph keeps, the start entity included.
    pub max_nodes: usize,
    /// The most entities one entity adds. The entities its own relationship components point at
    /// are always added, and the rest is shared in turn between its target components.
    pub max_related: usize,
    /// The relationship kinds that are not followed.
    pub hidden: Vec<ComponentId>,
}

impl Default for RelationshipGraphOptions {
    fn default() -> Self {
        Self {
            depth: DEFAULT_GRAPH_DEPTH,
            max_nodes: MAX_GRAPH_NODES,
            max_related: MAX_RELATED_PER_ENTITY,
            hidden: Vec::new(),
        }
    }
}

/// An entity of a [`RelationshipGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphEntity {
    /// The entity.
    pub entity: Entity,
    /// The number of relationship steps from the start entity.
    pub depth: usize,
}

/// A relationship between two entities of a [`RelationshipGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RelationshipEdge {
    /// The relationship's kind.
    pub kind: ComponentId,
    /// The entity that holds the relationship component.
    pub from: Entity,
    /// The entity the relationship component names.
    pub to: Entity,
}

/// The entities related to an entity of a [`RelationshipGraph`] through one kind that the graph
/// left out for its caps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoreRelated {
    /// The graph's entity.
    pub entity: Entity,
    /// The relationship's kind.
    pub kind: ComponentId,
    /// The side `entity` is on: [`RelationshipSide::Target`] when the left out entities point at
    /// it.
    pub side: RelationshipSide,
    /// The number of entities left out.
    pub count: usize,
}

/// A relationship kind met in a [`RelationshipGraph`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipKind {
    /// The id of the relationship component.
    pub id: ComponentId,
    /// The short name of the relationship component.
    pub name: String,
}

/// The entities reachable from one entity through relationships, see [`relationship_graph`].
///
/// The counts of left out entities count an entity once for each kept entity and kind it is
/// related through. The counts from target components are their lengths less the kept entities,
/// so they may include the inspector's own entities.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelationshipGraph {
    /// The entities kept, the start entity first, in the order they were reached.
    pub nodes: Vec<GraphEntity>,
    /// One edge for each relationship between two kept entities.
    pub edges: Vec<RelationshipEdge>,
    /// The related entities left out of the graph for its caps, by entity and kind.
    pub more: Vec<MoreRelated>,
    /// Every kind met on a kept entity, hidden ones included, sorted by name.
    pub kinds: Vec<RelationshipKind>,
    /// The entities found within the depth, other than the start entity, kept or not.
    pub found: usize,
    /// Whether [`found`](Self::found) counts every entity within the depth. It is `false` when a
    /// cap left out entities whose own relationships were within the depth too, so more lie
    /// beyond them.
    pub complete: bool,
    /// The entities found within the depth that were left out for the caps.
    pub left_out: usize,
    /// The relationships of the deepest kept entities that lead to entities not kept.
    pub beyond_depth: usize,
}

/// Walks from `start` through the relationships of the local world, in both directions.
///
/// The walk goes breadth first, out to [`depth`](RelationshipGraphOptions::depth) steps, and
/// skips the kinds in [`hidden`](RelationshipGraphOptions::hidden). Each entity first adds the
/// entities its own relationship components point at, then the entities that point at it, taken
/// in turn from each of its target components, until it added
/// [`max_related`](RelationshipGraphOptions::max_related). No entity is added once the graph holds
/// [`max_nodes`](RelationshipGraphOptions::max_nodes). Related entities left out for these caps
/// are counted in [`RelationshipGraph::more`] for each entity and kind. The inspector's own
/// entities and the engine's bookkeeping entities are not added, other than `start`. The graph is
/// empty when `start` does not exist.
///
/// The cost is about the number of kept entities and their relationship components, plus one step
/// through each of their target components to count it: an entity with thousands of children
/// costs a count of them, not a lookup for each.
pub fn relationship_graph(
    world: &World,
    start: Entity,
    options: &RelationshipGraphOptions,
) -> RelationshipGraph {
    let mut graph = RelationshipGraph::default();
    if world.get_entity(start).is_err() {
        return graph;
    }
    let max_nodes = options.max_nodes.max(1);
    let mut index: HashMap<Entity, usize> = HashMap::default();
    index.insert(start, 0);
    graph.nodes.push(GraphEntity {
        entity: start,
        depth: 0,
    });
    let mut kinds: HashSet<ComponentId> = HashSet::default();

    let mut next = 0;
    while next < graph.nodes.len() {
        let GraphEntity { entity, depth } = graph.nodes[next];
        next += 1;
        if depth >= options.depth || graph.nodes.len() >= max_nodes {
            continue;
        }
        let mut targets = Vec::new();
        let mut collections: Vec<Vec<Entity>> = Vec::new();
        for (id, component) in relationship_components(world, entity, &options.hidden, &mut kinds) {
            match component.side {
                RelationshipSide::Source => {
                    for_each_related(world, entity, id, |target| {
                        targets.push(target);
                        true
                    });
                }
                RelationshipSide::Target => {
                    let mut candidates = Vec::new();
                    for_each_related(world, entity, id, |related| {
                        if !index.contains_key(&related) && !is_excluded(world, related) {
                            candidates.push(related);
                        }
                        candidates.len() < options.max_related
                    });
                    collections.push(candidates);
                }
            }
        }
        let nodes = &mut graph.nodes;
        let mut add = |related: Entity| {
            if nodes.len() >= max_nodes
                || index.contains_key(&related)
                || is_excluded(world, related)
            {
                return false;
            }
            index.insert(related, nodes.len());
            nodes.push(GraphEntity {
                entity: related,
                depth: depth + 1,
            });
            true
        };
        let mut budget = options.max_related;
        for target in targets {
            if add(target) {
                budget = budget.saturating_sub(1);
            }
        }
        let mut turn = 0;
        while budget > 0 && collections.iter().any(|candidates| turn < candidates.len()) {
            for candidates in &collections {
                if budget > 0
                    && let Some(&related) = candidates.get(turn)
                    && add(related)
                {
                    budget -= 1;
                }
            }
            turn += 1;
        }
    }

    let mut incoming: HashMap<(Entity, ComponentId), usize> = HashMap::default();
    let mut collections: Vec<(GraphEntity, ComponentId, ComponentId)> = Vec::new();
    let mut beyond_targets: HashSet<Entity> = HashSet::default();
    let mut beyond = 0;
    for &node in &graph.nodes {
        for (id, component) in
            relationship_components(world, node.entity, &options.hidden, &mut kinds)
        {
            if component.side == RelationshipSide::Target {
                collections.push((node, id, component.kind));
                continue;
            }
            for_each_related(world, node.entity, id, |target| {
                if index.contains_key(&target) {
                    graph.edges.push(RelationshipEdge {
                        kind: component.kind,
                        from: node.entity,
                        to: target,
                    });
                    *incoming.entry((target, component.kind)).or_default() += 1;
                } else if !is_excluded(world, target) {
                    if node.depth < options.depth {
                        graph.more.push(MoreRelated {
                            entity: node.entity,
                            kind: component.kind,
                            side: RelationshipSide::Source,
                            count: 1,
                        });
                    } else {
                        beyond_targets.insert(target);
                    }
                }
                true
            });
        }
    }
    for (node, id, kind) in collections {
        let mut total: usize = 0;
        for_each_related(world, node.entity, id, |_| {
            total += 1;
            true
        });
        let missing =
            total.saturating_sub(incoming.get(&(node.entity, kind)).copied().unwrap_or(0));
        if missing == 0 {
            continue;
        }
        if node.depth < options.depth {
            graph.more.push(MoreRelated {
                entity: node.entity,
                kind,
                side: RelationshipSide::Target,
                count: missing,
            });
        } else {
            beyond += missing;
        }
    }
    graph
        .more
        .sort_by_key(|more| index.get(&more.entity).copied().unwrap_or(usize::MAX));

    graph.kinds = kinds
        .into_iter()
        .map(|id| RelationshipKind {
            id,
            name: crate::component_short_name(world, id),
        })
        .collect();
    graph
        .kinds
        .sort_by(|left, right| (&left.name, left.id).cmp(&(&right.name, right.id)));
    graph.left_out = graph.more.iter().map(|more| more.count).sum();
    graph.found = graph.nodes.len() - 1 + graph.left_out;
    graph.complete = graph.more.iter().all(|more| {
        index
            .get(&more.entity)
            .is_none_or(|&node| graph.nodes[node].depth + 1 >= options.depth)
    });
    graph.beyond_depth = beyond_targets.len() + beyond;
    graph
}

#[cfg(test)]
mod tests;
