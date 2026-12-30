//! Marks of a tool that hides entities from its own views or protects them there.

use bevy_app::App;
use bevy_ecs::{
    component::Component,
    entity::Entity,
    hierarchy::ChildOf,
    lifecycle::{Add, Remove},
    observer::On,
    query::With,
    system::{Query, ResMut, SystemParam},
    world::World,
};
use bevy_reflect::{std_traits::ReflectDefault, Reflect};

use crate::{entity_tree::EntityTreeSync, StandIns};

/// Shows an entity as hidden in the entity tree, with everything below it, whatever its
/// [`Visibility`](bevy_camera::visibility::Visibility) is.
///
/// The tool that adds this has to leave the entities out of its views.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub struct InspectorHidden;

/// Keeps an entity and everything below it from being picked in the app. The entity tree can still
/// select it, and shows "locked" at the end of its row.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub struct InspectorLocked;

/// Finds out whether entities are locked, see [`InspectorLocked`].
#[derive(SystemParam)]
pub struct LockedEntities<'w, 's> {
    locked: Query<'w, 's, (), With<InspectorLocked>>,
    stand_ins: StandIns<'w, 's>,
    parents: Query<'w, 's, &'static ChildOf>,
}

impl LockedEntities<'_, '_> {
    /// Whether `entity`, the one it stands for or one above that is locked.
    pub fn contains(&self, entity: Entity) -> bool {
        if self.locked.is_empty() {
            return false;
        }
        let entity = self.stand_ins.in_inspector(entity);
        core::iter::once(entity)
            .chain(self.parents.iter_ancestors(entity))
            .any(|entity| self.locked.contains(entity))
    }
}

/// Whether `entity` or one above it has the component `C`, such as [`InspectorHidden`].
pub fn is_marked<C: Component>(world: &World, entity: Entity) -> bool {
    core::iter::successors(Some(entity), |entity| {
        world.get::<ChildOf>(*entity).map(ChildOf::parent)
    })
    .any(|entity| world.get::<C>(entity).is_some())
}

pub(crate) fn sync_tree_with_marks(app: &mut App) {
    fn sync_with<C: Component>(app: &mut App) {
        app.add_observer(|_: On<Add<C>>, mut sync: ResMut<EntityTreeSync>| sync.set_dirty())
            .add_observer(|_: On<Remove<C>>, mut sync: ResMut<EntityTreeSync>| sync.set_dirty());
    }
    sync_with::<InspectorHidden>(app);
    sync_with::<InspectorLocked>(app);
}
