//! The archetypes and tables of a world, read for the inspector and other tools to show.
//!
//! [`archetype_components`] names the components of an archetype and tells how each is stored,
//! [`component_path`] gives the full type path of a component,
//! [`archetype_table`] reads the table an archetype keeps its entities in, and [`archetype_totals`]
//! counts a world's archetypes, tables and entities. [`InternalComponents`] tells the archetypes
//! of the engine's bookkeeping entities by their components. [`InspectorEntities`] counts the
//! entities of each archetype that are part of the inspector's own UI: the entities the entity
//! tree leaves out as such, those below an entity with
//! [`InspectorUi`](crate::entity_tree::InspectorUi) and popups anchored to them.
//!
//! The entity count of an archetype is [`Archetype::len`], so counting costs as much as the world
//! has archetypes. Counting the inspector's entities walks the inspector's UI once, which costs as
//! much as that UI is large and nothing for the app's own entities.

use alloc::{format, string::String, vec::Vec};

use bevy_ecs::{
    archetype::{Archetype, ArchetypeId},
    component::{ComponentId, ComponentInfo, StorageType},
    observer::Observer,
    reflect::AppTypeRegistry,
    resource::IsResource,
    storage::{Table, TableId},
    system::SystemIdMarker,
    world::World,
};
use bevy_platform::collections::HashMap;
use bevy_utils::{prelude::ShortName, DebugName};

use crate::entity_tree::for_each_inspector_ui_entity;

/// The counts of a world's archetypes, tables and entities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArchetypeTotals {
    /// The number of archetypes, empty or not.
    pub archetypes: usize,
    /// The number of archetypes without entities.
    pub empty: usize,
    /// The number of tables.
    pub tables: usize,
    /// The number of entities in all archetypes.
    pub entities: u32,
}

/// The table an archetype stores the components of its entities in.
///
/// Archetypes that differ only by sparse-set components share a table, so it can hold more
/// entities than one archetype.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableReport {
    /// The id of the table.
    pub id: TableId,
    /// The number of entities in the table.
    pub entities: u32,
    /// The number of entities the table has room for before it grows.
    pub capacity: usize,
}

/// A component of an archetype.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchetypeComponent {
    /// The short name of the component type.
    pub name: String,
    /// Where the archetype stores the component.
    pub storage: StorageType,
}

/// Counts the archetypes, tables and entities of `world`.
pub fn archetype_totals(world: &World) -> ArchetypeTotals {
    let archetypes = world.archetypes();
    let mut totals = ArchetypeTotals {
        archetypes: archetypes.len(),
        tables: world.storages().tables.len(),
        ..Default::default()
    };
    for archetype in archetypes.iter() {
        totals.entities += archetype.len();
        if archetype.is_empty() {
            totals.empty += 1;
        }
    }
    totals
}

/// The table of `archetype` in `world`.
pub fn archetype_table(world: &World, archetype: &Archetype) -> TableReport {
    let id = archetype.table_id();
    let table = world.storages().tables.get(id);
    TableReport {
        id,
        entities: table.map_or(0, Table::entity_count),
        capacity: table.map_or(0, Table::capacity),
    }
}

/// The components of `archetype` in `world`, sorted by short name.
pub fn archetype_components(world: &World, archetype: &Archetype) -> Vec<ArchetypeComponent> {
    let mut components: Vec<ArchetypeComponent> = archetype
        .iter_components()
        .map(|id| ArchetypeComponent {
            name: ShortName(&component_path(world, id)).to_string(),
            storage: archetype.get_storage_type(id).unwrap_or(StorageType::Table),
        })
        .collect();
    components.sort_by(|a, b| a.name.cmp(&b.name));
    components
}

/// The full type path of component `id` in `world`.
///
/// It comes from the type registry where the type is registered, or else from the [`DebugName`]
/// of the component, which is only filled in with the `debug` cargo feature. Without either it is
/// `Component` and the index of `id`.
pub fn component_path(world: &World, id: ComponentId) -> String {
    let info = world.components().get_info(id);
    let registered = info.and_then(ComponentInfo::type_id).and_then(|type_id| {
        let registry = world.get_resource::<AppTypeRegistry>()?.read();
        let path = registry.get(type_id)?.type_info().type_path_table().path();
        Some(path.to_string())
    });
    match (registered, info) {
        (Some(path), _) => path,
        (None, Some(info)) if DebugName::ENABLED => ComponentInfo::name(info).to_string(),
        _ => format!("Component {}", id.index()),
    }
}

/// The components that mark the engine's bookkeeping entities, which the entity tree leaves out:
/// [`IsResource`] on the entity of each resource, [`Observer`] on each observer and
/// [`SystemIdMarker`] on each registered system.
#[derive(Clone, Copy, Debug)]
pub struct InternalComponents([Option<ComponentId>; 3]);

impl InternalComponents {
    /// Looks up the marker components in `world`.
    pub fn new(world: &World) -> Self {
        Self([
            world.component_id::<IsResource>(),
            world.component_id::<Observer>(),
            world.component_id::<SystemIdMarker>(),
        ])
    }

    /// Whether `archetype` holds bookkeeping entities, read from its components alone.
    pub fn marks(&self, archetype: &Archetype) -> bool {
        self.0.iter().flatten().any(|id| archetype.contains(*id))
    }
}

/// The number of entities of each archetype that are part of the inspector's UI. See the
/// [module docs](self) for what counting them costs.
#[derive(Clone, Debug, Default)]
pub struct InspectorEntities(HashMap<ArchetypeId, u32>);

impl InspectorEntities {
    /// Counts the inspector's UI entities of each archetype of `world`.
    pub fn count(world: &World) -> Self {
        let mut counts: HashMap<ArchetypeId, u32> = HashMap::default();
        for_each_inspector_ui_entity(world, |entity| {
            *counts.entry(entity.location().archetype_id).or_default() += 1;
        });
        Self(counts)
    }

    /// The number of entities of archetype `id` that are part of the inspector's UI.
    pub fn in_archetype(&self, id: ArchetypeId) -> u32 {
        self.0.get(&id).copied().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity_tree::InspectorUi;
    use bevy_ecs::{component::Component, hierarchy::ChildOf};
    use bevy_ui_widgets::popover::PopoverAnchor;

    #[derive(Component)]
    struct Health;

    #[derive(Component)]
    struct Armor;

    #[derive(Component)]
    #[component(storage = "SparseSet")]
    struct Stunned;

    fn archetype_of(world: &World, entity: bevy_ecs::entity::Entity) -> &Archetype {
        let id = world.entity(entity).location().archetype_id;
        world.archetypes().get(id).unwrap()
    }

    #[test]
    fn components_are_named_sorted_and_tell_their_storage() {
        let mut world = World::new();
        let entity = world.spawn((Health, Stunned, Armor)).id();
        let components = archetype_components(&world, archetype_of(&world, entity));
        let names: Vec<&str> = components.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Armor", "Health", "Stunned"]);
        let health = world.component_id::<Health>().unwrap();
        assert!(component_path(&world, health).ends_with("archetypes::tests::Health"));
        assert_eq!(components[1].storage, StorageType::Table);
        assert_eq!(components[2].storage, StorageType::SparseSet);
    }

    #[test]
    fn the_table_counts_entities_of_every_archetype_sharing_it() {
        let mut world = World::new();
        let plain = world.spawn(Health).id();
        let stunned = world.spawn((Health, Stunned)).id();
        world.spawn(Health);
        let plain = archetype_of(&world, plain);
        let stunned = archetype_of(&world, stunned);
        assert_ne!(plain.id(), stunned.id());
        assert_eq!(plain.len(), 2);
        assert_eq!(stunned.len(), 1);
        let table = archetype_table(&world, plain);
        assert_eq!(table, archetype_table(&world, stunned));
        assert_eq!(table.id, plain.table_id());
        assert_eq!(table.entities, 3);
        assert!(table.capacity >= 3);
    }

    #[test]
    fn totals_count_archetypes_tables_empty_archetypes_and_entities() {
        let mut world = World::new();
        let before = archetype_totals(&world);
        let entity = world.spawn(Health).id();
        world.entity_mut(entity).insert(Armor);
        world.spawn(Stunned);
        let totals = archetype_totals(&world);
        assert_eq!(totals.archetypes, world.archetypes().len());
        assert_eq!(totals.tables, world.storages().tables.len());
        assert_eq!(totals.entities, before.entities + 2);
        assert_eq!(totals.archetypes, before.archetypes + 3);
        assert_eq!(totals.empty, before.empty + 1);
        assert_eq!(
            totals.empty,
            world.archetypes().iter().filter(|a| a.is_empty()).count()
        );
    }

    #[test]
    fn resource_observer_and_registered_system_archetypes_are_internal() {
        let mut world = World::new();
        world.insert_resource(bevy_ecs::schedule::Schedules::default());
        world.add_observer(|_: bevy_ecs::observer::On<bevy_ecs::lifecycle::Add<Health>>| {});
        world.register_system(|| {});
        world.flush();
        let plain = world.spawn(Health).id();
        let internal = InternalComponents::new(&world);
        let marked = |component: Option<ComponentId>| {
            let component = component.unwrap();
            world
                .archetypes()
                .iter()
                .filter(|archetype| archetype.contains(component) && !archetype.is_empty())
                .all(|archetype| internal.marks(archetype))
        };
        assert!(marked(world.component_id::<IsResource>()));
        assert!(marked(world.component_id::<Observer>()));
        assert!(marked(world.component_id::<SystemIdMarker>()));
        assert!(!internal.marks(archetype_of(&world, plain)));
    }

    #[test]
    fn the_inspectors_ui_entities_are_counted_per_archetype() {
        let mut world = World::new();
        let panel = world.spawn(InspectorUi).id();
        let row = world.spawn((Health, ChildOf(panel))).id();
        world.spawn((Health, ChildOf(row)));
        let nested = world.spawn((InspectorUi, ChildOf(row))).id();
        world.spawn((Health, ChildOf(nested)));
        let app_parent = world.spawn_empty().id();
        let app_child = world.spawn((Health, ChildOf(app_parent))).id();
        let popup = world.spawn((Health, PopoverAnchor::Entity(row))).id();
        world.spawn((Health, PopoverAnchor::Entity(app_child)));

        let counts = InspectorEntities::count(&world);
        assert_eq!(archetype_of(&world, popup).len(), 2);
        assert_eq!(counts.in_archetype(archetype_of(&world, popup).id()), 1);
        let health = archetype_of(&world, app_child).id();
        assert_eq!(archetype_of(&world, app_child).len(), 3);
        assert_eq!(counts.in_archetype(health), 2);
        assert_eq!(counts.in_archetype(archetype_of(&world, panel).id()), 1);
        assert_eq!(
            counts.in_archetype(archetype_of(&world, app_parent).id()),
            0
        );
    }
}
