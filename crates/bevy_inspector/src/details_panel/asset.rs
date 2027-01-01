//! Fields that point to an asset.

use alloc::{
    boxed::Box,
    string::{String, ToString},
    sync::Arc,
};
use core::{any::TypeId, fmt};

use bevy_asset::{
    AssetId, AssetPath, AssetServer, LoadFromPath, LoadedFolder, ReflectHandle, UntypedAssetId,
    UntypedHandle,
};
use bevy_ecs::{
    component::Component, entity::Entity, reflect::ReflectComponent, resource::Resource,
    world::World,
};
use bevy_reflect::{
    convert::ReflectConvert, enums::DynamicEnum, prelude::ReflectDefault, tuple::DynamicTuple,
    PartialReflect, Reflect, ReflectFromReflect, ReflectRef, TypeRegistry,
};
use bevy_remote::schemas::{asset_value::AssetValue, index::TypeSchema};
use bevy_text::EditableText;
use bevy_utils::prelude::ShortName;

use super::{edit::FieldWrite, rows::show_text, types::FieldType, FieldValue};

pub(super) const HANDLE_TEMPLATE_PREFIX: &str = "bevy_asset::handle::HandleTemplate<";

/// The asset that a field of the details panel points to. It is on the node that an
/// [`AssetFieldWidget`] fills, together with the [`InspectorField`](super::InspectorField).
#[derive(Component, Debug, Default, Clone, PartialEq, Eq, Reflect)]
#[reflect(Component, Debug, Default, Clone, PartialEq)]
pub struct InspectorAsset {
    /// The type path of the asset, or an empty text if it is not known.
    pub asset_type: String,
    /// The path of the asset, if there is one.
    pub path: Option<String>,
    /// The type path of the value that is in place of the asset, if there is one. See [`AssetValue`].
    pub value: Option<String>,
    /// Whether the selected entities point to different assets.
    pub mixed: bool,
}

/// Fills the nodes of the fields that point to an asset. Without this resource they are text inputs for
/// the path of the asset.
#[derive(Resource, Clone)]
pub struct AssetFieldWidget(Arc<dyn Fn(&mut World, Entity) + Send + Sync>);

impl AssetFieldWidget {
    /// `fill` gets a node with an [`InspectorAsset`] each time another asset has to be shown in it. A
    /// widget changes the field with a [`FieldEdit`](super::FieldEdit).
    pub fn new(fill: impl Fn(&mut World, Entity) + Send + Sync + 'static) -> Self {
        Self(Arc::new(fill))
    }
}

impl fmt::Debug for AssetFieldWidget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AssetFieldWidget").finish_non_exhaustive()
    }
}

/// The text for an asset in a row that cannot be edited.
pub(super) fn asset_text(asset_type: &str, path: Option<String>, value: Option<String>) -> String {
    let value = value.map(|value| ShortName(&value).to_string());
    path.or(value)
        .unwrap_or_else(|| alloc::format!("Handle<{}>", ShortName(asset_type)))
}

/// The asset that the handle `value` of the type `ty` points to, or the [`AssetValue`] in place of it. The handle can
/// be in an `Option`. Returns `None` if it is something else, or a handle of an asset that has no path.
pub(super) fn asset_of(value: &dyn PartialReflect, ty: FieldType<'_>) -> Option<FieldValue> {
    if let Some(handle) = ty.optional_handle(value) {
        let ReflectRef::Enum(option) = value.reflect_ref() else {
            return None;
        };
        return match option.field_at(0) {
            Some(held) => asset_of(held, ty.field(value, 0).0),
            None => Some(FieldValue::Asset {
                asset_type: asset_type_in(handle),
                path: None,
                value: None,
            }),
        };
    }
    let held = value.try_downcast_ref::<AssetValue>();
    let path = match ty {
        _ if held.is_some() => None,
        FieldType::Reflected(registry) => held_path(value, registry)?,
        FieldType::Described(ty) => {
            ty.filter(TypeSchema::is_asset_handle)?;
            let path = value.try_downcast_ref::<String>()?;
            (!path.is_empty()).then(|| path.clone())
        }
    };
    let handle = match (ty, held) {
        (FieldType::Reflected(registry), Some(held)) => held
            .field_type()
            .and_then(|field| registry.get(field))
            .map(|field| field.type_info().type_path()),
        _ => ty.type_path(value),
    };
    Some(FieldValue::Asset {
        asset_type: asset_type_in(handle?),
        path,
        value: held.map(|held| held.value_type_path().to_string()),
    })
}

/// The type path of the asset of a handle with the type path `handle`.
fn asset_type_in(handle: &str) -> String {
    let (_, asset_type) = handle.split_once('<').unwrap_or_default();
    asset_type.strip_suffix('>').unwrap_or_default().to_string()
}

/// Points the handle in `option`, which has the type `ty`, to the asset at `path`. Without a path the option
/// becomes `None`. Returns `None` if there is no handle in it.
pub(super) fn write_optional_asset(
    option: &mut dyn PartialReflect,
    path: Option<&str>,
    ty: FieldType<'_>,
    assets: Option<&AssetServer>,
) -> Option<FieldWrite> {
    ty.optional_handle(option)?;
    let ReflectRef::Enum(current) = option.reflect_ref() else {
        return None;
    };
    let is_held = match (asset_of(option, ty), current.field_len()) {
        (
            Some(FieldValue::Asset {
                path: held, value, ..
            }),
            fields,
        ) => held.as_deref() == path && value.is_none() && (path.is_some() || fields == 0),
        _ => false,
    };
    if is_held {
        return Some(FieldWrite::Unchanged);
    }
    let new = match path {
        Some(path) => ty.some_handle(option, path, assets),
        None => Some(DynamicEnum::new("None", ())),
    };
    Some(
        match new.is_some_and(|new| option.try_apply(&new).is_ok()) {
            true => FieldWrite::Written,
            false => FieldWrite::Rejected,
        },
    )
}

/// A handle of the type `handle` that points to the asset at `path`, which starts to load.
pub(super) fn handle_at(
    handle: TypeId,
    path: &str,
    registry: &TypeRegistry,
    assets: Option<&AssetServer>,
) -> Option<Box<dyn Reflect>> {
    let registration = registry.get(handle)?;
    if let Some(handle) = registration.data::<ReflectHandle>() {
        return load(handle, path, assets);
    }
    let convert = registration.data::<ReflectConvert>()?;
    convert.try_convert_from(Box::new(path.to_string())).ok()
}

fn load(
    handle: &ReflectHandle,
    path: &str,
    assets: Option<&AssetServer>,
) -> Option<Box<dyn Reflect>> {
    let path = AssetPath::try_parse(path).ok()?.into_owned();
    let mut assets = assets?;
    let assets: &mut dyn LoadFromPath = &mut assets;
    Some(handle.typed(assets.load_from_path_erased(handle.asset_type_id(), path)))
}

fn held_path(value: &dyn PartialReflect, registry: &TypeRegistry) -> Option<Option<String>> {
    if let Some(path) = value.try_downcast_ref::<AssetPath<'static>>() {
        return Some(Some(path.to_string()));
    }
    if let ReflectRef::Enum(template) = value.reflect_ref()
        && value
            .reflect_type_path()
            .starts_with(HANDLE_TEMPLATE_PREFIX)
    {
        return held_path(template.field_at(0)?, registry);
    }
    let value = value.try_as_reflect()?.as_any();
    let handle = registry
        .get_type_data::<ReflectHandle>(value.type_id())?
        .downcast_handle_untyped(value)?;
    let path = handle.path().map(ToString::to_string);
    let is_empty = matches!(
        handle.id(),
        UntypedAssetId::Uuid { uuid, .. } if uuid == AssetId::<LoadedFolder>::DEFAULT_UUID
    );
    (path.is_some() || is_empty).then_some(path)
}

/// Points the handle `field` to the asset at `path`, which starts to load, or to none.
pub(super) fn write_asset(
    field: &mut dyn PartialReflect,
    path: Option<&str>,
    registry: &TypeRegistry,
    assets: Option<&AssetServer>,
) -> FieldWrite {
    if held_path(field, registry).is_some_and(|held| held.as_deref() == path) {
        return FieldWrite::Unchanged;
    }
    let Some(field) = field.try_as_reflect_mut() else {
        return FieldWrite::Rejected;
    };
    let new = new_handle(field, path, registry, assets);
    match new.is_some_and(|new| field.set(new).is_ok()) {
        true => FieldWrite::Written,
        false => FieldWrite::Rejected,
    }
}

fn new_handle(
    field: &dyn Reflect,
    path: Option<&str>,
    registry: &TypeRegistry,
    assets: Option<&AssetServer>,
) -> Option<Box<dyn Reflect>> {
    let registration = registry.get(field.as_any().type_id())?;
    let handle = registration.data::<ReflectHandle>();
    match (path, handle) {
        (Some(path), _) => handle_at(field.as_any().type_id(), path, registry, assets),
        (None, Some(handle)) => Some(empty_handle(handle)),
        (None, None) => {
            let variants = registration.type_info().as_enum().ok()?;
            let inner = variants.variant("Handle")?.as_tuple_variant().ok()?;
            let handle = registry.get_type_data::<ReflectHandle>(inner.field_at(0)?.type_id())?;
            let mut fields = DynamicTuple::default();
            fields.insert_boxed(empty_handle(handle).into_partial_reflect());
            let template = DynamicEnum::new("Handle", fields);
            registration
                .data::<ReflectFromReflect>()?
                .from_reflect(&template)
        }
    }
}

fn empty_handle(handle: &ReflectHandle) -> Box<dyn Reflect> {
    handle.typed(UntypedHandle::default_for_type(handle.asset_type_id()))
}

/// Shows an asset in the `widget` of its field.
pub(super) fn show_asset(world: &mut World, widget: Entity, asset: InspectorAsset) {
    if world.get::<EditableText>(widget).is_some() {
        let hint = asset.value.as_ref().unwrap_or(&asset.asset_type);
        let hint = ShortName(hint).to_string();
        let text = asset.path.as_deref().unwrap_or_default();
        show_text(world, Some(widget), text, asset.mixed, Some(hint));
        return;
    }
    if let Ok(mut node) = world.get_entity_mut(widget) {
        node.insert(asset);
    }
    if let Some(shown) = world.get_resource::<AssetFieldWidget>().cloned() {
        (shown.0)(world, widget);
    }
}
