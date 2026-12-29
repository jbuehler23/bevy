use crate::{
    bundle::BundleWriter,
    component::ComponentsRegistrator,
    entity::Entity,
    relationship::{Relationship, RelationshipTarget},
};
use bevy_reflect::CreateTypeData;
use core::any::{type_name, TypeId};

/// Type data for a [`RelationshipTarget`], which makes it possible to spawn related entities without knowing its type.
///
/// Add it to a type with `#[reflect(RelationshipTarget)]`.
#[derive(Clone)]
pub struct ReflectRelationshipTarget {
    /// The [`TypeId`] of the [`RelationshipTarget::Relationship`].
    pub relationship_type_id: TypeId,
    /// The type name of the [`RelationshipTarget::Relationship`].
    pub relationship_name: &'static str,
    /// Pushes the [`RelationshipTarget::Relationship`] with the given target entity.
    ///
    /// # Safety
    ///
    /// The [`ComponentsRegistrator`] must be from the World that the [`BundleWriter`] has been and will be used with.
    pub insert_relationship: unsafe fn(&mut BundleWriter, &mut ComponentsRegistrator, Entity),
    /// Pushes an empty [`RelationshipTarget`] with the given capacity.
    ///
    /// # Safety
    ///
    /// The [`ComponentsRegistrator`] must be from the World that the [`BundleWriter`] has been and will be used with.
    pub insert_relationship_target: unsafe fn(&mut BundleWriter, &mut ComponentsRegistrator, usize),
}

impl<T: RelationshipTarget> CreateTypeData<T> for ReflectRelationshipTarget {
    fn create_type_data(_input: ()) -> Self {
        Self {
            relationship_type_id: TypeId::of::<T::Relationship>(),
            relationship_name: type_name::<T::Relationship>(),
            insert_relationship: |bundle_writer, components, target| {
                let relationship = <T::Relationship as Relationship>::from(target);
                // SAFETY: the caller only uses `components` that match the World of `bundle_writer`
                unsafe { bundle_writer.push_component(components, relationship) };
            },
            insert_relationship_target: |bundle_writer, components, capacity| {
                // SAFETY: the caller only uses `components` that match the World of `bundle_writer`
                unsafe { bundle_writer.push_component(components, T::with_capacity(capacity)) };
            },
        }
    }
}
