use alloc::{format, string::String, vec::Vec};
use core::any::TypeId;
use std::fs;

use bevy_asset::{AssetId, Handle, ReflectAsset, ReflectHandle, UntypedHandle};
use bevy_ecs::{
    component::ComponentId,
    prelude::*,
    reflect::{AppTypeRegistry, ReflectComponent},
};
use bevy_image::Image;
use bevy_reflect::{
    prelude::ReflectDefault, PartialReflect, ReflectMut, ReflectRef, TypeInfo, TypeRegistration,
    TypeRegistry,
};
use bevy_scene_document::{value_text, value_to_bsn};

use crate::ProjectFiles;

/// The module of the component that gives a mesh a material of any type.
pub(crate) const MATERIALS: &str = "bevy_pbr::mesh_material";

/// A material in the world, of any type.
#[derive(Clone)]
pub(super) struct HeldMaterial {
    pub(super) handle: UntypedHandle,
    asset: ReflectAsset,
}

impl HeldMaterial {
    pub(super) fn get<'w>(&self, world: &'w World) -> Option<&'w dyn PartialReflect> {
        let material = self.asset.get(world, self.handle.id())?;
        Some(material.as_partial_reflect())
    }

    /// Whether the material at `handle` has the same values.
    pub(super) fn is_same(&self, world: &World, handle: &UntypedHandle) -> bool {
        let other = self.asset.get(world, handle.id());
        let other = other.map(PartialReflect::as_partial_reflect);
        let value = self.get(world);
        value.is_some_and(|value| {
            other.is_some_and(|other| value.reflect_partial_eq(other) != Some(false))
        })
    }

    /// Copies `material` over the one at `handle`.
    pub(super) fn copy_to(&self, world: &mut World, handle: &UntypedHandle) -> bool {
        let Some(material) = self.get(world) else {
            return false;
        };
        let copy = material.reflect_clone();
        let copy = copy.map(PartialReflect::into_partial_reflect);
        let Ok(material) = copy.or_else(|_| material.to_dynamic()) else {
            return false;
        };
        self.asset.insert(world, handle, &*material).is_ok()
    }
}

/// The components that hold a material.
pub(super) fn material_components(world: &World) -> Vec<ComponentId> {
    let Some(registry) = world.get_resource::<AppTypeRegistry>() else {
        return Vec::new();
    };
    let registry = registry.read();
    let types = registry.iter().filter(|ty| is_material(ty));
    types
        .filter_map(|ty| world.components().get_id(ty.type_id()))
        .collect()
}

/// The materials of `entity`, by the component that holds them.
pub(super) fn held_materials(world: &World, entity: Entity) -> Vec<HeldMaterial> {
    let Ok(entity) = world.get_entity(entity) else {
        return Vec::new();
    };
    let Some(registry) = world.get_resource::<AppTypeRegistry>() else {
        return Vec::new();
    };
    let registry = registry.read();
    let types = entity.archetype().components().iter();
    let types = types.filter_map(|id| world.components().get_info(*id)?.type_id());
    types
        .filter_map(|component| {
            let ty = registry.get(component)?;
            let value = ty
                .data::<ReflectComponent>()?
                .reflect(entity)
                .filter(|_| is_material(ty))?;
            held_in(&registry, value.as_partial_reflect())
        })
        .collect()
}

fn held_in(registry: &TypeRegistry, value: &dyn PartialReflect) -> Option<HeldMaterial> {
    let ReflectRef::TupleStruct(fields) = value.reflect_ref() else {
        return None;
    };
    let handle = fields.field(0)?.try_as_reflect()?.as_any();
    let reflect_handle = registry.get_type_data::<ReflectHandle>(handle.type_id())?;
    Some(HeldMaterial {
        handle: reflect_handle.downcast_handle_untyped(handle)?,
        asset: registry
            .get_type_data::<ReflectAsset>(reflect_handle.asset_type_id())?
            .clone(),
    })
}

/// Gives `entity` the material of `handle`, whatever its type is. Returns whether there is a component for it.
pub(crate) fn give_material(world: &mut World, entity: Entity, handle: &UntypedHandle) -> bool {
    let Some(registry) = world.get_resource::<AppTypeRegistry>().cloned() else {
        return false;
    };
    let registry = registry.read();
    let component = registry.iter().filter(|ty| is_material(ty)).find_map(|ty| {
        let TypeInfo::TupleStruct(info) = ty.type_info() else {
            return None;
        };
        let reflect_handle =
            registry.get_type_data::<ReflectHandle>(info.field_at(0)?.type_id())?;
        let holds_it = reflect_handle.asset_type_id() == handle.type_id();
        let mut value = ty.data::<ReflectDefault>().filter(|_| holds_it)?.default();
        let ReflectMut::TupleStruct(fields) = value.reflect_mut() else {
            return None;
        };
        let held = reflect_handle.typed(handle.clone()).into_partial_reflect();
        fields.field_mut(0)?.try_apply(&*held).ok()?;
        Some((ty.data::<ReflectComponent>()?.clone(), value))
    });
    let Some((component, value)) = component else {
        return false;
    };
    let Ok(mut entity) = world.get_entity_mut(entity) else {
        return false;
    };
    component.insert(&mut entity, value.as_partial_reflect(), &registry);
    true
}

/// The type of the material in a file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MaterialType {
    pub(crate) asset: TypeId,
    /// The type path of the asset.
    pub(crate) asset_path: &'static str,
    /// The type path of the component that holds the material.
    pub(crate) component: &'static str,
}

/// The type of the material whose text is in the file at `path` in the asset folder.
pub(crate) fn material_type(world: &World, path: &str) -> Option<MaterialType> {
    let file = world.get_resource::<ProjectFiles>()?.place(path);
    let text = fs::read_to_string(file).ok()?;
    let lines = text.lines().map(str::trim);
    let mut lines = lines.filter(|line| !line.is_empty() && !line.starts_with("//"));
    let is_name = |letter: char| letter.is_alphanumeric() || matches!(letter, '_' | ':');
    let name = lines.next()?.split(|letter| !is_name(letter)).next()?;
    let registry = world.get_resource::<AppTypeRegistry>()?.read();
    let mut types = registry.iter().filter(|ty| is_material(ty));
    types.find_map(|ty| {
        let TypeInfo::TupleStruct(info) = ty.type_info() else {
            return None;
        };
        let handle = registry.get_type_data::<ReflectHandle>(info.field_at(0)?.type_id())?;
        let asset = registry.get(handle.asset_type_id())?.type_info();
        let table = asset.type_path_table();
        (table.path() == name || table.short_path() == name).then(|| MaterialType {
            asset: asset.type_id(),
            asset_path: table.path(),
            component: ty.type_info().type_path(),
        })
    })
}

fn is_material(ty: &TypeRegistration) -> bool {
    ty.type_info().type_path_table().module_path() == Some(MATERIALS)
}

/// Whether an image of `changed` is in `value` or in a field of it.
pub(super) fn has_image(value: &dyn PartialReflect, changed: &[AssetId<Image>]) -> bool {
    if let Some(image) = value.try_downcast_ref::<Handle<Image>>() {
        return changed.contains(&image.id());
    }
    match value.reflect_ref() {
        ReflectRef::Struct(fields) => (0..fields.field_len())
            .filter_map(|index| fields.field_at(index))
            .any(|field| has_image(field, changed)),
        ReflectRef::TupleStruct(fields) => {
            fields.iter_fields().any(|field| has_image(field, changed))
        }
        ReflectRef::List(items) => items.iter().any(|item| has_image(item, changed)),
        ReflectRef::Enum(fields) => fields
            .iter_fields()
            .any(|field| has_image(field.value(), changed)),
        _ => false,
    }
}

/// The text of a file with `material`. Only the fields that differ from the default are in it.
pub(super) fn material_text(
    world: &World,
    material: &dyn PartialReflect,
) -> Result<String, String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let info = material.get_represented_type_info();
    let info = info.ok_or("The type of the material is not known")?;
    let ty = registry.get(info.type_id());
    let default = ty.and_then(|ty| ty.data::<ReflectDefault>());
    let default = default.map(ReflectDefault::default);
    let ReflectRef::Struct(fields) = material.reflect_ref() else {
        return Err("The material has no fields".into());
    };
    let starts = default.as_ref().map(|default| default.reflect_ref());
    let table = info.type_path_table();
    let is_plain = registry
        .get_with_short_type_path(table.short_path())
        .is_some();
    let name = match is_plain {
        true => table.short_path(),
        false => table.path(),
    };
    let mut lines = Vec::new();
    for index in 0..fields.field_len() {
        let (Some(name), Some(value)) = (fields.name_at(index), fields.field_at(index)) else {
            continue;
        };
        let start = match &starts {
            Some(ReflectRef::Struct(start)) => start.field(name),
            _ => None,
        };
        if start.is_some_and(|start| value.reflect_partial_eq(start) == Some(true)) {
            continue;
        }
        let value = value_to_bsn(value, &registry);
        let value = value.map_err(|error| format!("`{name}` cannot be written: {error}"))?;
        let start = start.and_then(|start| value_to_bsn(start, &registry).ok());
        let text = value_text(&value);
        if start.is_none_or(|start| value_text(&start) != text) {
            lines.push(format!("    {name}: {text},\n"));
        }
    }
    Ok(match lines.is_empty() {
        true => format!("{name}\n"),
        false => format!("{name} {{\n{}}}\n", lines.concat()),
    })
}
