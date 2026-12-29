use crate::{
    preview::include_of,
    resolve::{component_parts, ComponentPart, Include},
    value::{is_option, type_name, value_to_bsn, variant_fields, UnwritableValue},
    SceneNode,
};
use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use bevy_asset::AssetServer;
use bevy_bsn::types::{
    BsnEntry, BsnFields, BsnNamedField, BsnType, BsnValue, Commented, Path, PathSegment,
};
use bevy_ecs::{prelude::*, reflect::AppTypeRegistry};
use bevy_reflect::{PartialReflect, Reflect, ReflectRef, TypeRegistry};
use bevy_scene::BsnConverter;
use core::any::TypeId;
use thiserror::Error;

/// Why a component of a scene cannot be edited.
#[derive(Error, Clone, Debug, PartialEq, Eq)]
pub enum EditSceneError {
    /// The entity has no [`SceneNode`].
    #[error("{0} is not an entity of a scene")]
    NotInScene(Entity),
    /// The type is not registered, or is [`Name`], which is not written like other components.
    #[error("The component cannot be edited by its type")]
    UnknownComponent,
    /// The entries for the component have no value that could be changed.
    #[error("The entry for `{0}` cannot be used")]
    Unusable(String),
    /// The new value has no text.
    #[error(transparent)]
    Unwritable(#[from] UnwritableValue),
    /// The text of the new value would not be read as the same value.
    #[error("The value of `{0}` would change when it is written")]
    NotKept(String),
}

/// How much is written of a field that is not in the scene yet.
#[derive(Clone, Copy, PartialEq)]
enum Missing {
    /// Only what differs from the value the field has without it.
    Changes,
    /// The whole value.
    Everything,
}

/// Changes the value that a scene gives to a component of `entity`. Only the fields that `change`
/// changes are written. An entry is added if there is none for the component. Returns whether
/// anything was written.
///
/// `change` gets the value of the component, or of its template if it has a separate one.
pub fn edit_component(
    world: &mut World,
    entity: Entity,
    component: TypeId,
    change: impl FnOnce(&mut dyn Reflect),
) -> Result<bool, EditSceneError> {
    let node = world
        .get::<SceneNode>(entity)
        .ok_or(EditSceneError::NotInScene(entity))?;
    let include = include_of(world, entity, node);
    let mut node = node.clone();
    if component == TypeId::of::<Name>() {
        return Err(EditSceneError::UnknownComponent);
    }
    let type_path = component_path(world, component).ok_or(EditSceneError::UnknownComponent)?;
    let type_name = type_path.to_type_path();
    let unusable = || EditSceneError::Unusable(type_name.clone());
    let old = match find_part(world, &node, include.as_ref(), component) {
        Some(part) => part,
        None => {
            let is_list = |entry: &Commented<BsnEntry>| {
                matches!(entry.node, BsnEntry::RelatedSceneList { .. })
            };
            let end = node.entries.iter().position(is_list);
            let entry = BsnEntry::FromTemplatePatch(BsnType::path(type_path));
            let end = end.unwrap_or(node.entries.len());
            node.entries.insert(end, entry.into());
            find_part(world, &node, include.as_ref(), component).ok_or_else(unusable)?
        }
    };
    let mut new = old.duplicate();
    change(new.value_mut());
    if is_same(
        old.value().as_partial_reflect(),
        new.value().as_partial_reflect(),
    ) {
        let compared = old
            .value()
            .reflect_partial_eq(new.value().as_partial_reflect());
        return match compared {
            Some(_) => Ok(false),
            None => Err(EditSceneError::NotKept(type_name)),
        };
    }

    let mut result = Err(EditSceneError::NotKept(type_name.clone()));
    for missing in [Missing::Changes, Missing::Everything] {
        let mut edited = node.clone();
        {
            let registry = world.resource::<AppTypeRegistry>().read();
            let writer = Writer {
                registry: &registry,
                missing,
            };
            writer.component(world, &mut edited, &old, &new)?;
        }
        let kept = find_part(world, &edited, include.as_ref(), component);
        if kept.is_some_and(|kept| {
            is_same(
                kept.value().as_partial_reflect(),
                new.value().as_partial_reflect(),
            )
        }) {
            result = Ok(edited);
            break;
        }
    }
    let edited = result?;
    *world
        .get_mut::<SceneNode>(entity)
        .expect("the entity had a node above") = edited;
    Ok(true)
}

fn find_part(
    world: &World,
    node: &SceneNode,
    include: Option<&Include>,
    component: TypeId,
) -> Option<ComponentPart> {
    let (parts, _) = component_parts(world, node, include);
    parts.into_iter().find(|part| part.component == component)
}

/// The shortest path that only the component has.
fn component_path(world: &World, component: TypeId) -> Option<Path> {
    let registry = world.get_resource::<AppTypeRegistry>()?.read();
    let table = registry.get(component)?.type_info().type_path_table();
    let is_unique = registry
        .get_with_short_type_path(table.short_path())
        .is_some_and(|registration| registration.type_id() == component);
    let path = match is_unique {
        true => table.short_path(),
        false => table.path(),
    };
    let segments = path.split("::").map(PathSegment::from);
    Some(segments.collect::<Vec<_>>().into())
}

/// Fields that cannot be compared count as the same, and do not hide a change in other fields.
fn is_same(old: &dyn PartialReflect, new: &dyn PartialReflect) -> bool {
    match (old.reflect_ref(), new.reflect_ref()) {
        (ReflectRef::Struct(old), ReflectRef::Struct(new)) => {
            let mut fields = old.iter_fields().zip(new.iter_fields());
            fields.all(|((_, old), (_, new))| is_same(old, new))
        }
        (ReflectRef::TupleStruct(old), ReflectRef::TupleStruct(new)) => {
            let mut fields = old.iter_fields().zip(new.iter_fields());
            fields.all(|(old, new)| is_same(old, new))
        }
        (ReflectRef::Enum(old), ReflectRef::Enum(new)) => {
            let mut fields = old.iter_fields().zip(new.iter_fields());
            old.variant_name() == new.variant_name()
                && fields.all(|(old, new)| is_same(old.value(), new.value()))
        }
        (ReflectRef::List(old), ReflectRef::List(new)) => {
            old.len() == new.len()
                && old
                    .iter()
                    .zip(new.iter())
                    .all(|(old, new)| is_same(old, new))
        }
        _ => old.reflect_partial_eq(new) != Some(false),
    }
}

struct Writer<'a> {
    registry: &'a TypeRegistry,
    missing: Missing,
}

impl Writer<'_> {
    fn component(
        &self,
        world: &World,
        node: &mut SceneNode,
        old: &ComponentPart,
        new: &ComponentPart,
    ) -> Result<(), EditSceneError> {
        let entries = old.entries.as_slice();
        let last = *entries.last().expect("a part has an entry");
        let (old, new) = (
            old.value().as_partial_reflect(),
            new.value().as_partial_reflect(),
        );
        match (old.reflect_ref(), new.reflect_ref()) {
            (ReflectRef::Struct(old), ReflectRef::Struct(new)) => {
                for index in 0..new.field_len() {
                    let (Some(name), Some(old), Some(new)) =
                        (new.name_at(index), old.field_at(index), new.field_at(index))
                    else {
                        continue;
                    };
                    if is_same(old, new) {
                        continue;
                    }
                    let has_field = |entry: &&usize| match patch_of(node, **entry) {
                        Some(BsnFields::NamedFields(fields)) => {
                            fields.iter().any(|field| field.name == name)
                        }
                        _ => false,
                    };
                    let entry = *entries.iter().rev().find(has_field).unwrap_or(&last);
                    self.named(&mut patch_mut(node, entry).fields, name, old, new)?;
                }
            }
            (ReflectRef::TupleStruct(old), ReflectRef::TupleStruct(whole)) => {
                for (index, (old, new)) in old.iter_fields().zip(whole.iter_fields()).enumerate() {
                    if is_same(old, new) {
                        continue;
                    }
                    let has_field = |entry: &&usize| match patch_of(node, **entry) {
                        Some(BsnFields::UnnamedFields(items)) => items.len() > index,
                        _ => false,
                    };
                    let entry = *entries.iter().rev().find(has_field).unwrap_or(&last);
                    let fields = &mut patch_mut(node, entry).fields;
                    self.unnamed(fields, index, old, new, |index| whole.field(index))?;
                }
            }
            (ReflectRef::Enum(_), ReflectRef::Enum(new)) => {
                let mut assets = world.resource::<AssetServer>();
                let converter = BsnConverter::new(self.registry, &mut assets);
                let patch = patch_mut(node, last);
                let has_variant = converter
                    .find_type_and_variant(patch)
                    .is_ok_and(|(_, variant)| variant.is_some());
                if patch.variant.take().is_none() && has_variant {
                    patch.path.segments.pop();
                }
                patch.path.segments.push(new.variant_name().into());
                patch.fields = variant_fields(new, self.registry)?;
            }
            _ => {
                return Err(UnwritableValue {
                    type_path: new.reflect_type_path().to_string(),
                }
                .into())
            }
        }
        Ok(())
    }

    fn named(
        &self,
        fields: &mut BsnFields,
        name: &str,
        old: &dyn PartialReflect,
        new: &dyn PartialReflect,
    ) -> Result<(), EditSceneError> {
        if !matches!(fields, BsnFields::NamedFields(_)) {
            *fields = BsnFields::NamedFields(Vec::new());
        }
        let BsnFields::NamedFields(fields) = fields else {
            unreachable!()
        };
        match fields.iter_mut().find(|field| field.name == name) {
            Some(field) => self.value(&mut field.value, old, new),
            None => {
                let value = self.missing(old, new)?;
                fields.push(BsnNamedField::new(name, value).into());
                Ok(())
            }
        }
    }

    fn unnamed<'v>(
        &self,
        fields: &mut BsnFields,
        index: usize,
        old: &dyn PartialReflect,
        new: &dyn PartialReflect,
        field: impl Fn(usize) -> Option<&'v dyn PartialReflect>,
    ) -> Result<(), EditSceneError> {
        if !matches!(fields, BsnFields::UnnamedFields(_)) {
            *fields = BsnFields::UnnamedFields(Vec::new());
        }
        let BsnFields::UnnamedFields(items) = fields else {
            unreachable!()
        };
        if let Some(item) = items.get_mut(index) {
            return self.value(item, old, new);
        }
        for value in (items.len()..index).filter_map(field) {
            items.push(value_to_bsn(value, self.registry)?.into());
        }
        items.push(self.missing(old, new)?.into());
        Ok(())
    }

    /// The text for a field that is not written yet.
    fn missing(
        &self,
        old: &dyn PartialReflect,
        new: &dyn PartialReflect,
    ) -> Result<BsnValue, EditSceneError> {
        if self.missing == Missing::Changes
            && let ReflectRef::Struct(_) = new.reflect_ref()
            && let Some(name) = type_name(new)
        {
            let mut value = BsnValue::Type(BsnType::path([name]));
            self.value(&mut value, old, new)?;
            return Ok(value);
        }
        Ok(value_to_bsn(new, self.registry)?)
    }

    /// Changes a value that is written already, and keeps the parts of it that stay the same.
    fn value(
        &self,
        value: &mut BsnValue,
        old: &dyn PartialReflect,
        new: &dyn PartialReflect,
    ) -> Result<(), EditSceneError> {
        match (value, old.reflect_ref(), new.reflect_ref()) {
            (BsnValue::Type(patch), ReflectRef::Struct(old), ReflectRef::Struct(new)) => {
                for index in 0..new.field_len() {
                    if let (Some(name), Some(old), Some(new)) =
                        (new.name_at(index), old.field_at(index), new.field_at(index))
                        && !is_same(old, new)
                    {
                        self.named(&mut patch.fields, name, old, new)?;
                    }
                }
            }
            (
                BsnValue::Type(patch),
                ReflectRef::TupleStruct(old),
                ReflectRef::TupleStruct(whole),
            ) => {
                for (index, (old, new)) in old.iter_fields().zip(whole.iter_fields()).enumerate() {
                    if !is_same(old, new) {
                        self.unnamed(&mut patch.fields, index, old, new, |index| {
                            whole.field(index)
                        })?;
                    }
                }
            }
            (BsnValue::Type(patch), ReflectRef::Enum(old), ReflectRef::Enum(whole))
                if old.variant_name() == whole.variant_name()
                    && !is_option(new.get_represented_type_info()) =>
            {
                for index in 0..whole.field_len() {
                    let (Some(old), Some(new)) = (old.field_at(index), whole.field_at(index))
                    else {
                        continue;
                    };
                    if is_same(old, new) {
                        continue;
                    }
                    match whole.name_at(index) {
                        Some(name) => self.named(&mut patch.fields, name, old, new)?,
                        None => self.unnamed(&mut patch.fields, index, old, new, |index| {
                            whole.field_at(index)
                        })?,
                    }
                }
            }
            (BsnValue::List(items), ReflectRef::List(old), ReflectRef::List(new))
                if items.len() == new.len() && old.len() == new.len() =>
            {
                self.items(items, old.iter().zip(new.iter()))?;
            }
            (BsnValue::List(items), ReflectRef::Array(old), ReflectRef::Array(new))
                if items.len() == new.len() =>
            {
                self.items(items, old.iter().zip(new.iter()))?;
            }
            (value, ..) => *value = value_to_bsn(new, self.registry)?,
        }
        Ok(())
    }

    fn items<'v>(
        &self,
        items: &mut [Commented<BsnValue>],
        values: impl Iterator<Item = (&'v dyn PartialReflect, &'v dyn PartialReflect)>,
    ) -> Result<(), EditSceneError> {
        for (item, (old, new)) in items.iter_mut().zip(values) {
            if !is_same(old, new) {
                self.value(item, old, new)?;
            }
        }
        Ok(())
    }
}

fn patch_of(node: &SceneNode, entry: usize) -> Option<&BsnFields> {
    match &node.entries[entry].node {
        BsnEntry::FromTemplatePatch(patch) => Some(&patch.fields),
        _ => None,
    }
}

fn patch_mut(node: &mut SceneNode, entry: usize) -> &mut BsnType {
    match &mut node.entries[entry].node {
        BsnEntry::FromTemplatePatch(patch) => patch,
        _ => panic!("only patches give a value to a component other than `Name`"),
    }
}
