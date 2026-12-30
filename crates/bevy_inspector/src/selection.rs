use bevy_ecs::{
    change_detection::DetectChanges,
    reflect::ReflectResource,
    resource::Resource,
    system::{Res, ResMut},
};
use bevy_reflect::{prelude::ReflectDefault, Reflect};

use crate::{InspectableEntity, InspectorSelection};

/// The entities that are selected besides the [`InspectorSelection`], which is the one chosen last.
///
/// They stay selected until [`InspectorSelection`] is set to another entity by other means than the
/// methods of this resource.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq, Reflect)]
#[reflect(Resource, Debug, Default, Clone, PartialEq)]
pub struct InspectorAlsoSelected {
    entities: Vec<InspectableEntity>,
    selection: Option<InspectableEntity>,
}

impl InspectorAlsoSelected {
    /// The entities selected besides `selection`, in the order they were chosen.
    pub fn besides(&self, selection: &InspectorSelection) -> &[InspectableEntity] {
        if selection.0.is_some() && self.selection == selection.0 {
            &self.entities
        } else {
            &[]
        }
    }

    /// All selected entities in the order they were chosen, `selection` last.
    pub fn all<'a>(
        &'a self,
        selection: &'a InspectorSelection,
    ) -> impl DoubleEndedIterator<Item = &'a InspectableEntity> + Clone {
        self.besides(selection).iter().chain(&selection.0)
    }

    /// Selects `entities` and no others. The last one becomes the `selection`.
    pub fn select(
        &mut self,
        selection: &mut InspectorSelection,
        entities: impl IntoIterator<Item = InspectableEntity>,
    ) {
        let mut chosen = bevy_platform::collections::HashSet::new();
        self.entities = entities.into_iter().collect();
        self.entities.reverse();
        self.entities.retain(|entity| chosen.insert(entity.clone()));
        self.entities.reverse();
        selection.0 = self.entities.pop();
        self.selection = selection.0.clone();
    }

    /// Selects `entity` in addition to the others, or takes it out of the selection.
    pub fn toggle(&mut self, selection: &mut InspectorSelection, entity: InspectableEntity) {
        let mut entities: Vec<_> = self.all(selection).cloned().collect();
        let count = entities.len();
        entities.retain(|selected| *selected != entity);
        if entities.len() == count {
            entities.push(entity);
        }
        self.select(selection, entities);
    }
}

/// Forgets the other entities once the selection was set without them.
pub(crate) fn forget_also_selected(
    selection: Res<InspectorSelection>,
    mut also: ResMut<InspectorAlsoSelected>,
) {
    if selection.is_changed() && also.selection != selection.0 && !also.entities.is_empty() {
        *also = InspectorAlsoSelected::default();
    }
}

#[cfg(test)]
mod tests {
    use bevy_ecs::{entity::Entity, system::RunSystemOnce, world::World};

    use super::*;
    use crate::InspectorSource;

    fn entities<const N: usize>(world: &mut World) -> [InspectableEntity; N] {
        core::array::from_fn(|_| entity(world.spawn_empty().id()))
    }

    fn entity(entity: Entity) -> InspectableEntity {
        InspectableEntity::new(entity, InspectorSource::Local)
    }

    #[test]
    fn the_entity_chosen_last_is_the_selection() {
        let [a, b, c] = entities(&mut World::new());
        let mut selection = InspectorSelection::default();
        let mut also = InspectorAlsoSelected::default();
        for entity in [&a, &b, &c, &b] {
            also.toggle(&mut selection, entity.clone());
        }
        assert_eq!(selection.0, Some(c.clone()));
        assert_eq!(also.all(&selection).collect::<Vec<_>>(), [&a, &c]);
        also.toggle(&mut selection, c.clone());
        also.toggle(&mut selection, a);
        assert_eq!(selection.0, None);
        also.select(&mut selection, [b.clone(), c.clone(), b.clone()]);
        assert_eq!(also.all(&selection).collect::<Vec<_>>(), [&c, &b]);
    }

    #[test]
    fn setting_the_selection_alone_selects_one_entity() {
        let mut world = World::new();
        let [a, b, c] = entities(&mut world);
        world.init_resource::<InspectorSelection>();
        world.init_resource::<InspectorAlsoSelected>();
        world.resource_scope(
            |world, mut also: bevy_ecs::world::Mut<InspectorAlsoSelected>| {
                also.select(
                    &mut world.resource_mut::<InspectorSelection>(),
                    [a, b.clone()],
                );
            },
        );
        for selected in [c, b] {
            world.resource_mut::<InspectorSelection>().0 = Some(selected);
            let selection = world.resource::<InspectorSelection>();
            let also = world.resource::<InspectorAlsoSelected>();
            assert_eq!(also.all(selection).count(), 1);
            world.run_system_once(forget_also_selected).unwrap();
        }
    }
}
