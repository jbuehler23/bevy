//! Showing entities that are not the ones in the app, such as the entities of a file a tool edits.

use alloc::{string::String, vec::Vec};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    hierarchy::ChildOf,
    relationship::RelationshipTarget,
    resource::Resource,
    system::{Query, SystemParam},
    world::World,
};

use crate::details_panel::{ComponentDetails, ComponentKey, FieldEntry};

/// An entity in the app that stands for another one in the inspector. A click on it or on an entity
/// below it selects the other one, and it is outlined while the other one is selected.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[relationship(relationship_target = InspectorStandIns)]
pub struct InspectorStandIn(pub Entity);

/// The entities that stand for this one, see [`InspectorStandIn`].
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = InspectorStandIn)]
pub struct InspectorStandIns(Vec<Entity>);

/// The type paths of the components of an entity that does not hold them itself, such as one of a file
/// a tool edits. The app does not need to have the types.
///
/// The entity tree reads the icon and the visibility of such an entity from these and from its
/// [`InspectorStandIn`]. A click on its eye sends a
/// [`VisibilityEdit`](crate::entity_tree::VisibilityEdit) that an observer has to apply.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct InspectorComponents(pub Vec<String>);

impl InspectorComponents {
    /// Whether the component with this type path is one of them.
    pub fn contains(&self, type_path: &str) -> bool {
        self.0.iter().any(|component| component == type_path)
    }
}

/// The entity that has the components of `entity`: its stand-in if it has [`InspectorComponents`], or
/// else `entity` itself.
pub(crate) fn shown_as(world: &World, entity: Entity) -> Entity {
    let Ok(described) = world.get_entity(entity) else {
        return entity;
    };
    if !described.contains::<InspectorComponents>() {
        return entity;
    }
    described
        .get::<InspectorStandIns>()
        .and_then(|stand_ins| stand_ins.iter().next())
        .unwrap_or(entity)
}

/// Finds the entity that stands for another one, and the other way around.
#[derive(SystemParam)]
pub struct StandIns<'w, 's> {
    stand_ins: Query<'w, 's, &'static InspectorStandIns>,
    shown: Query<'w, 's, &'static InspectorStandIn>,
    parents: Query<'w, 's, &'static ChildOf>,
}

impl StandIns<'_, '_> {
    /// The entity in the app that stands for `entity`, or `entity` itself if there is none.
    pub fn in_app(&self, entity: Entity) -> Entity {
        let stand_ins = self.stand_ins.get(entity).ok();
        stand_ins
            .and_then(|stand_ins| stand_ins.iter().next())
            .unwrap_or(entity)
    }

    /// The entity that `entity` or its nearest ancestor stands for, or `entity` itself if there is
    /// none.
    pub fn in_inspector(&self, entity: Entity) -> Entity {
        core::iter::once(entity)
            .chain(self.parents.iter_ancestors(entity))
            .find_map(|entity| self.shown.get(entity).ok())
            .map_or(entity, |stand_in| stand_in.0)
    }
}

/// Limits the entity tree of the local world to some root entities and what is below them. Without
/// this resource all entities are shown.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct InspectorTreeRoots {
    /// The entities at the top of the tree.
    pub roots: Vec<Entity>,
    /// The text of the row above them.
    pub label: String,
}

/// Replaces the components that the details panel shows for an entity.
///
/// The [`FieldEdit`](crate::details_panel::FieldEdit)s of such an entity are not written into its
/// components. An observer has to apply them, for example with
/// [`write_field`](crate::details_panel::write_field).
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct InspectorDetails(pub Vec<DetailsGroup>);

/// A group of rows in the details panel, see [`InspectorDetails`].
#[derive(Clone, Debug, PartialEq)]
pub struct DetailsGroup {
    /// Identifies the group. The edits of its fields have this as their component.
    pub key: ComponentKey,
    /// The text in the header.
    pub name: String,
    /// The rows, see [`field_entries`](crate::details_panel::field_entries).
    pub fields: Vec<FieldEntry>,
}

impl From<&DetailsGroup> for ComponentDetails {
    fn from(group: &DetailsGroup) -> Self {
        Self {
            id: None,
            key: group.key.clone(),
            name: group.name.clone(),
            memory: String::new(),
            fields: group.fields.clone(),
            ticks: None,
        }
    }
}
