//! Assets that are written in a scene as `asset_value(..)`.
//!
//! Reading the entries of a node makes no assets. Each value gets a handle that no asset has, which
//! [`AssetValues::shown`] turns into an [`AssetValue`] and [`AssetValues::add`] into an asset.

use crate::value::is_handle_template;
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};
use bevy_asset::{uuid::Uuid, ReflectHandle, UntypedHandle};
use bevy_bsn::types::{BsnEntry, BsnFields, BsnType, BsnValue, Commented};
use bevy_ecs::{reflect::AppTypeRegistry, world::World};
use bevy_reflect::{Access, PartialReflect, Reflect, ReflectMut, TypeRegistry};
use bevy_remote::schemas::{
    asset_value::AssetValue,
    dynamic::{clone_dynamic, parts, replace_dynamic, ASSET_VALUE},
};
use bevy_scene::convert_to_asset;

/// The ids of the handles start with this one.
const FIRST_ID: u128 = 0x5b1f_6c0e_8d4b_4f6a_9c52_0000_0000_0000;

/// The values of one node, in the order of their handles.
#[derive(Default)]
pub(crate) struct AssetValues(Vec<Option<Box<dyn Reflect>>>);

impl AssetValues {
    /// Keeps a value and returns the handle that stands for it.
    pub fn push(&mut self, handle: &ReflectHandle, value: Box<dyn Reflect>) -> UntypedHandle {
        self.0.push(Some(value));
        UntypedHandle::Uuid {
            type_id: handle.asset_type_id(),
            uuid: Uuid::from_u128(FIRST_ID + self.0.len() as u128 - 1),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The position of the value that a field with a handle stands for.
    fn index_of(&self, field: &dyn PartialReflect, registry: &TypeRegistry) -> Option<usize> {
        if is_handle_template(field) {
            let (_, held) = parts(field).pop()?;
            return self.index_of(held, registry);
        }
        let field = field.try_as_reflect()?.as_any();
        let handle = registry.get_type_data::<ReflectHandle>(field.type_id())?;
        let UntypedHandle::Uuid { uuid, .. } = handle.downcast_handle_untyped(field)? else {
            return None;
        };
        let index = uuid.as_u128().checked_sub(FIRST_ID)?;
        usize::try_from(index)
            .ok()
            .filter(|index| *index < self.0.len())
    }

    /// Clones `value` with an [`AssetValue`] in place of each handle that stands for one. Returns `None` if there are
    /// none.
    pub fn shown(
        &self,
        value: &dyn PartialReflect,
        registry: &TypeRegistry,
    ) -> Option<Box<dyn PartialReflect>> {
        if self.is_empty() {
            return None;
        }
        let mut found = Vec::new();
        self.find(value, registry, &mut Vec::new(), &mut found);
        let mut shown: Option<Box<dyn PartialReflect>> = None;
        for (path, asset) in found {
            shown = Some(replace_dynamic(
                shown.as_deref().unwrap_or(value),
                &path,
                &asset,
            ));
        }
        shown
    }

    fn find(
        &self,
        value: &dyn PartialReflect,
        registry: &TypeRegistry,
        path: &mut Vec<Access<'static>>,
        found: &mut Vec<(Vec<Access<'static>>, AssetValue)>,
    ) {
        if let Some(index) = self.index_of(value, registry) {
            if let Some(asset) = &self.0[index] {
                let type_path = asset.reflect_type_info().type_path();
                let asset = asset.as_partial_reflect();
                let shown = self.shown(asset, registry);
                let asset = shown.unwrap_or_else(|| clone_dynamic(asset));
                let field = value.try_as_reflect().map(|field| field.as_any().type_id());
                found.push((path.clone(), AssetValue::new(field, type_path, asset)));
            }
            return;
        }
        for (access, field) in parts(value) {
            path.push(access.into_owned());
            self.find(field, registry, path, found);
            path.pop();
        }
    }

    /// Adds an asset for each handle in `value` that stands for one and puts its handle there. Returns what is wrong if a
    /// value cannot become an asset.
    pub fn add(&mut self, world: &mut World, value: &mut dyn PartialReflect) -> Result<(), String> {
        if self.is_empty() {
            return Ok(());
        }
        let registry = world.resource::<AppTypeRegistry>().clone();
        self.add_in(world, &registry.read(), value)
    }

    fn add_in(
        &mut self,
        world: &mut World,
        registry: &TypeRegistry,
        value: &mut dyn PartialReflect,
    ) -> Result<(), String> {
        let is_template = is_handle_template(value);
        if !is_template && let Some(index) = self.index_of(value, registry) {
            let (Some(mut asset), Some(field)) = (self.0[index].take(), value.try_as_reflect_mut())
            else {
                return Ok(());
            };
            self.add_in(world, registry, asset.as_partial_reflect_mut())?;
            let handle = registry.get_type_data::<ReflectHandle>(field.as_any().type_id());
            let handle = handle.expect("the field has a handle");
            let added = convert_to_asset(registry, handle.asset_type_id(), asset)
                .and_then(|asset| handle.add(world, asset));
            let added = added.map_err(|value| {
                let type_path = value.reflect_type_info().type_path();
                format!("The value `{type_path}` cannot become an asset")
            })?;
            let _ = field.set(handle.typed(added));
            return Ok(());
        }
        let mut add = |field: Option<&mut dyn PartialReflect>| match field {
            Some(field) => self.add_in(world, registry, field),
            None => Ok(()),
        };
        match value.reflect_mut() {
            ReflectMut::Struct(value) => {
                (0..value.field_len()).try_for_each(|index| add(value.field_at_mut(index)))
            }
            ReflectMut::TupleStruct(value) => {
                (0..value.field_len()).try_for_each(|index| add(value.field_mut(index)))
            }
            ReflectMut::Tuple(value) => {
                (0..value.field_len()).try_for_each(|index| add(value.field_mut(index)))
            }
            ReflectMut::List(value) => {
                (0..value.len()).try_for_each(|index| add(value.get_mut(index)))
            }
            ReflectMut::Array(value) => {
                (0..value.len()).try_for_each(|index| add(value.get_mut(index)))
            }
            ReflectMut::Enum(value) => {
                (0..value.field_len()).try_for_each(|index| add(value.field_at_mut(index)))
            }
            _ => Ok(()),
        }
    }
}

/// The arguments if a value is written as `asset_value(..)`.
pub(crate) fn asset_value_arguments(value: &BsnType) -> Option<&[Commented<BsnValue>]> {
    match (value.path.segments.as_slice(), &value.fields) {
        ([name], BsnFields::UnnamedFields(arguments)) if name.ident.0 == ASSET_VALUE => {
            Some(arguments)
        }
        _ => None,
    }
}

/// Whether an asset is written in the fields of an entry.
pub(crate) fn has_asset_value(entry: &BsnEntry) -> bool {
    fn is_in(value: &BsnValue) -> bool {
        match value {
            BsnValue::Type(value) => {
                asset_value_arguments(value).is_some() || is_in_fields(&value.fields)
            }
            BsnValue::List(items) => items.iter().any(|item| is_in(item)),
            _ => false,
        }
    }
    fn is_in_fields(fields: &BsnFields) -> bool {
        match fields {
            BsnFields::NamedFields(fields) => fields.iter().any(|field| is_in(&field.value)),
            BsnFields::UnnamedFields(items) => items.iter().any(|item| is_in(item)),
            BsnFields::Unit => false,
        }
    }
    matches!(entry, BsnEntry::FromTemplatePatch(patch) if is_in_fields(&patch.fields))
}

/// Whether `asset` is of the type of the asset itself, and not of one that is converted to it.
pub(crate) fn is_asset_itself(asset: &AssetValue, registry: &TypeRegistry) -> bool {
    let field = asset.field_type().and_then(|field| registry.get(field));
    field.is_some_and(|field| {
        let handle = field.type_info().type_path().to_string();
        handle.ends_with(&format!("<{}>", asset.value_type_path()))
    })
}
