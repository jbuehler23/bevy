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
    relationship_type_id: TypeId,
    relationship_name: &'static str,
    push_relationship: unsafe fn(&mut BundleWriter, &mut ComponentsRegistrator, Entity),
    push_relationship_target: unsafe fn(&mut BundleWriter, &mut ComponentsRegistrator, usize),
}

impl ReflectRelationshipTarget {
    /// The [`TypeId`] of the [`RelationshipTarget::Relationship`].
    pub fn relationship_type_id(&self) -> TypeId {
        self.relationship_type_id
    }

    /// The type name of the [`RelationshipTarget::Relationship`].
    pub fn relationship_name(&self) -> &'static str {
        self.relationship_name
    }

    /// Pushes the [`RelationshipTarget::Relationship`] with the given target entity to a [`BundleWriter`].
    ///
    /// # Safety
    ///
    /// `components` must be from the World that `bundle_writer` has been and will be used with.
    pub unsafe fn push_relationship(
        &self,
        bundle_writer: &mut BundleWriter,
        components: &mut ComponentsRegistrator,
        target: Entity,
    ) {
        // SAFETY: the caller follows the contract of this function, which is the same
        unsafe { (self.push_relationship)(bundle_writer, components, target) };
    }

    /// Pushes an empty [`RelationshipTarget`] with the given capacity to a [`BundleWriter`].
    ///
    /// # Safety
    ///
    /// `components` must be from the World that `bundle_writer` has been and will be used with.
    pub unsafe fn push_relationship_target(
        &self,
        bundle_writer: &mut BundleWriter,
        components: &mut ComponentsRegistrator,
        capacity: usize,
    ) {
        // SAFETY: the caller follows the contract of this function, which is the same
        unsafe { (self.push_relationship_target)(bundle_writer, components, capacity) };
    }
}

impl<T: RelationshipTarget> CreateTypeData<T> for ReflectRelationshipTarget {
    fn create_type_data(_input: ()) -> Self {
        Self {
            relationship_type_id: TypeId::of::<T::Relationship>(),
            relationship_name: type_name::<T::Relationship>(),
            push_relationship: |bundle_writer, components, target| {
                let relationship = <T::Relationship as Relationship>::from(target);
                // SAFETY: the caller only uses `components` that match the World of `bundle_writer`
                unsafe { bundle_writer.push_component(components, relationship) };
            },
            push_relationship_target: |bundle_writer, components, capacity| {
                // SAFETY: the caller only uses `components` that match the World of `bundle_writer`
                unsafe { bundle_writer.push_component(components, T::with_capacity(capacity)) };
            },
        }
    }
}
