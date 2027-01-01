//! The [`AssetValue`] of a field with the handle of an asset.
use alloc::{boxed::Box, string::String};
use bevy_reflect::{
    tuple_struct::{tuple_struct_debug, TupleStruct, TupleStructFieldIter},
    utility::NonGenericTypeInfoCell,
    ApplyError, OpaqueInfo, PartialReflect, Reflect, ReflectCloneError, ReflectKind, ReflectMut,
    ReflectOwned, ReflectRef, TypeInfo, TypePath, Typed,
};
use core::{any::Any, any::TypeId, fmt};

use crate::schemas::dynamic::clone_dynamic;

/// A value that an asset is made of, in place of the handle of the asset.
///
/// BSN writes this as `asset_value(..)`. It is a tuple struct with the value as its only field, so the path of
/// the radius in `Mesh3d(asset_value(Sphere { radius: 1.0 }))` is `0.0.radius`. It can only be a part of
/// dynamic values, as a field with a handle cannot hold it.
#[derive(TypePath)]
pub struct AssetValue {
    field: Option<TypeId>,
    type_path: String,
    value: Box<dyn PartialReflect>,
}

impl AssetValue {
    /// Puts `value`, which is or stands for a value of the type with the path `type_path`, in place of a field. `field` is
    /// the type of the field, or `None` if only its schema is known.
    pub fn new(
        field: Option<TypeId>,
        type_path: impl Into<String>,
        value: Box<dyn PartialReflect>,
    ) -> Self {
        Self {
            field,
            type_path: type_path.into(),
            value,
        }
    }

    /// The type of the field that this is in place of, if the app has it.
    pub fn field_type(&self) -> Option<TypeId> {
        self.field
    }

    /// The type path of the value.
    pub fn value_type_path(&self) -> &str {
        &self.type_path
    }

    /// The value.
    pub fn value(&self) -> &dyn PartialReflect {
        &*self.value
    }
}

impl Clone for AssetValue {
    fn clone(&self) -> Self {
        Self {
            field: self.field,
            type_path: self.type_path.clone(),
            value: clone_dynamic(&*self.value),
        }
    }
}

impl fmt::Debug for AssetValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        tuple_struct_debug(self, f)
    }
}

impl Typed for AssetValue {
    fn type_info() -> &'static TypeInfo {
        static CELL: NonGenericTypeInfoCell = NonGenericTypeInfoCell::new();
        CELL.get_or_set(|| TypeInfo::Opaque(OpaqueInfo::new::<Self>()))
    }
}

impl TupleStruct for AssetValue {
    fn field(&self, index: usize) -> Option<&dyn PartialReflect> {
        (index == 0).then_some(&*self.value)
    }

    fn field_mut(&mut self, index: usize) -> Option<&mut dyn PartialReflect> {
        match index {
            0 => Some(&mut *self.value),
            _ => None,
        }
    }

    fn field_len(&self) -> usize {
        1
    }

    fn iter_fields(&self) -> TupleStructFieldIter<'_> {
        TupleStructFieldIter::new(self)
    }
}

impl PartialReflect for AssetValue {
    fn get_represented_type_info(&self) -> Option<&'static TypeInfo> {
        None
    }

    fn into_partial_reflect(self: Box<Self>) -> Box<dyn PartialReflect> {
        self
    }

    fn as_partial_reflect(&self) -> &dyn PartialReflect {
        self
    }

    fn as_partial_reflect_mut(&mut self) -> &mut dyn PartialReflect {
        self
    }

    fn try_into_reflect(self: Box<Self>) -> Result<Box<dyn Reflect>, Box<dyn PartialReflect>> {
        Ok(self)
    }

    fn try_as_reflect(&self) -> Option<&dyn Reflect> {
        Some(self)
    }

    fn try_as_reflect_mut(&mut self) -> Option<&mut dyn Reflect> {
        Some(self)
    }

    fn try_apply(&mut self, value: &dyn PartialReflect) -> Result<(), ApplyError> {
        let Some(value) = value.try_downcast_ref::<Self>() else {
            return Err(ApplyError::MismatchedTypes {
                from_type: value.reflect_type_path().into(),
                to_type: Self::type_path().into(),
            });
        };
        *self = value.clone();
        Ok(())
    }

    fn reflect_kind(&self) -> ReflectKind {
        ReflectKind::TupleStruct
    }

    fn reflect_ref(&self) -> ReflectRef<'_> {
        ReflectRef::TupleStruct(self)
    }

    fn reflect_mut(&mut self) -> ReflectMut<'_> {
        ReflectMut::TupleStruct(self)
    }

    fn reflect_owned(self: Box<Self>) -> ReflectOwned {
        ReflectOwned::TupleStruct(self)
    }

    fn reflect_clone(&self) -> Result<Box<dyn Reflect>, ReflectCloneError> {
        Ok(Box::new(self.clone()))
    }

    fn reflect_partial_eq(&self, value: &dyn PartialReflect) -> Option<bool> {
        let Some(value) = value.try_downcast_ref::<Self>() else {
            return Some(false);
        };
        match self.type_path == value.type_path {
            true => self.value.reflect_partial_eq(&*value.value),
            false => Some(false),
        }
    }

    fn debug(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }

    fn is_dynamic(&self) -> bool {
        true
    }
}

impl Reflect for AssetValue {
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn into_reflect(self: Box<Self>) -> Box<dyn Reflect> {
        self
    }

    fn as_reflect(&self) -> &dyn Reflect {
        self
    }

    fn as_reflect_mut(&mut self) -> &mut dyn Reflect {
        self
    }

    fn set(&mut self, value: Box<dyn Reflect>) -> Result<(), Box<dyn Reflect>> {
        *self = value.take()?;
        Ok(())
    }
}
