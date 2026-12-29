use crate::template::{ErasedTemplate, FromTemplate, SceneEffect, Template};
use alloc::boxed::Box;
use bevy_reflect::{CreateTypeData, Reflect};
use core::any::{type_name, TypeId};

/// Type data for a [`FromTemplate`] type, which leads to its [`Template`].
///
/// A type that is not its own [`Template`] needs this to be patched as a [`Template`] through reflection. The [`Template`]
/// must be registered with [`ReflectTemplate`] and [`ReflectDefault`].
///
/// [`ReflectDefault`]: bevy_reflect::std_traits::ReflectDefault
#[derive(Clone)]
pub struct ReflectFromTemplate {
    template_type_id: TypeId,
    template_type_name: &'static str,
}

impl ReflectFromTemplate {
    /// The [`TypeId`] of the [`FromTemplate::Template`].
    pub fn template_type_id(&self) -> TypeId {
        self.template_type_id
    }

    /// The type name of the [`FromTemplate::Template`].
    pub fn template_type_name(&self) -> &'static str {
        self.template_type_name
    }
}

impl<T: FromTemplate<Template: 'static>> CreateTypeData<T> for ReflectFromTemplate {
    fn create_type_data(_input: ()) -> Self {
        Self {
            template_type_id: TypeId::of::<T::Template>(),
            template_type_name: type_name::<T::Template>(),
        }
    }
}

/// Type data for a [`Template`], which turns a reflected value into an [`ErasedTemplate`].
#[derive(Clone)]
pub struct ReflectTemplate {
    into_erased: fn(Box<dyn Reflect>) -> Result<Box<dyn ErasedTemplate>, Box<dyn Reflect>>,
}

impl ReflectTemplate {
    /// Turns the value into an [`ErasedTemplate`]. Returns the value if it is not of the [`Template`] type.
    pub fn into_erased(
        &self,
        template: Box<dyn Reflect>,
    ) -> Result<Box<dyn ErasedTemplate>, Box<dyn Reflect>> {
        (self.into_erased)(template)
    }
}

impl<T: Template<Output: SceneEffect> + Reflect + Send + Sync> CreateTypeData<T>
    for ReflectTemplate
{
    fn create_type_data(_input: ()) -> Self {
        Self {
            into_erased: |template| Ok(template.downcast::<T>()?),
        }
    }
}
