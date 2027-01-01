//! Reads and writes reflected values as JSON that is meant to be written by hand.
//!
//! A struct is an object with its fields and an enum is the name of its variant, or an object with that
//! name and what the variant holds. A struct with one unnamed field is that field, an [`Option`] is its
//! value or `null`, the handle of an asset is the path of the asset, and an [`Entity`] is its id as
//! text. An [`AssetValue`] is an object such as `{"asset_value": {"my_game::Ball": {"size": 1.0}}}`. A
//! value is changed with an object that has only the fields to change.
//!
//! ```
//! # use bevy_reflect::{prelude::ReflectDefault, Reflect, TypeRegistry};
//! # use bevy_remote::schemas::reflect_json::{value_to_json, JsonReader};
//! # use serde_json::json;
//! #[derive(Reflect, Default)]
//! #[reflect(Default)]
//! struct Lamp {
//!     color: [f32; 3],
//!     range: f32,
//! }
//!
//! let mut registry = TypeRegistry::new();
//! registry.register::<Lamp>();
//! let mut lamp = Lamp::default();
//! JsonReader::new(&registry)
//!     .change(&mut lamp, &json!({ "range": 5 }))
//!     .unwrap();
//! assert_eq!(value_to_json(&lamp, &registry), json!({ "color": [0.0, 0.0, 0.0], "range": 5.0 }));
//! ```
use alloc::{
    borrow::Cow,
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};
#[cfg(feature = "bevy_asset")]
use bevy_asset::{AssetPath, AssetServer, ReflectHandle};
use bevy_ecs::entity::Entity;
use bevy_reflect::{
    convert::ReflectConvert,
    enums::{DynamicEnum, DynamicVariant, Enum, EnumInfo, VariantInfo, VariantType},
    prelude::ReflectDefault,
    serde::{TypedReflectDeserializer, TypedReflectSerializer},
    structs::DynamicStruct,
    tuple::DynamicTuple,
    Access, PartialReflect, Reflect, ReflectFromReflect, ReflectMut, ReflectRef, TypeInfo,
    TypeRegistration, TypeRegistry,
};
use core::{any::TypeId, fmt};
use serde::de::DeserializeSeed;
use serde_json::{Map, Value};

use crate::schemas::{
    asset_value::AssetValue,
    dynamic::{
        asset_value_json, clone_dynamic, json_to_dynamic, replace_dynamic, starting_dynamic,
        OpaqueJson, ASSET_VALUE,
    },
    index::{SchemaField, TypeSchema},
    json_schema::SchemaKind,
};

/// Why JSON does not fit a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonMismatch {
    /// The path of the field, or an empty text for the whole value.
    pub path: String,
    /// What is wrong with it.
    pub message: String,
}

impl fmt::Display for JsonMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.path.is_empty() {
            write!(f, "`{}`: ", self.path)?;
        }
        f.write_str(&self.message)
    }
}

impl core::error::Error for JsonMismatch {}

impl JsonMismatch {
    fn new(message: impl Into<String>) -> Self {
        Self {
            path: String::new(),
            message: message.into(),
        }
    }

    fn inside(mut self, field: &str) -> Self {
        self.path = match self.path.is_empty() {
            true => field.to_string(),
            false => format!("{field}.{}", self.path),
        };
        self
    }
}

type Result<T, E = JsonMismatch> = core::result::Result<T, E>;

/// Turns a value into JSON. What is not known or has no JSON is `null`.
pub fn value_to_json(value: &dyn PartialReflect, registry: &TypeRegistry) -> Value {
    let to_json = |value: &dyn PartialReflect| value_to_json(value, registry);
    if let Some(json) = value.try_downcast_ref::<OpaqueJson>() {
        return json.0.clone().unwrap_or_default();
    }
    if let Some(asset) = value.try_downcast_ref::<AssetValue>() {
        let object = |name: &str, value| Value::Object(Map::from_iter([(name.to_string(), value)]));
        let value = object(asset.value_type_path(), to_json(asset.value()));
        return object(ASSET_VALUE, value);
    }
    #[cfg(feature = "bevy_asset")]
    if let Some(path) = asset_path(value, registry) {
        return path.map_or(Value::Null, Value::String);
    }
    match value.reflect_ref() {
        ReflectRef::Struct(value) => {
            let fields = value.iter_fields();
            Value::Object(
                fields
                    .map(|(name, field)| (name.to_string(), to_json(field)))
                    .collect(),
            )
        }
        ReflectRef::TupleStruct(value) => match value.field_len() {
            1 => value.field(0).map(to_json).unwrap_or_default(),
            _ => value.iter_fields().map(to_json).collect(),
        },
        ReflectRef::Tuple(value) => value.iter_fields().map(to_json).collect(),
        ReflectRef::List(value) => value.iter().map(to_json).collect(),
        ReflectRef::Array(value) => value.iter().map(to_json).collect(),
        ReflectRef::Enum(value) => enum_to_json(value, registry),
        _ => opaque_to_json(value, registry),
    }
}

fn enum_to_json(value: &dyn Enum, registry: &TypeRegistry) -> Value {
    let to_json = |value: &dyn PartialReflect| value_to_json(value, registry);
    #[cfg(feature = "bevy_asset")]
    if is_handle_template(value) {
        return value.field_at(0).map(to_json).unwrap_or_default();
    }
    let name = value.variant_name();
    let fields = value.iter_fields().collect::<Vec<_>>();
    let held = match fields.as_slice() {
        [] if name == "None" => return Value::Null,
        [] => return Value::String(name.to_string()),
        [field] if name == "Some" => return to_json(field.value()),
        [field] if field.name().is_none() => to_json(field.value()),
        [field, ..] if field.name().is_none() => {
            fields.iter().map(|field| to_json(field.value())).collect()
        }
        _ => {
            let fields = fields.iter();
            let fields = fields.filter_map(|field| {
                let name = field.name()?.to_string();
                Some((name, to_json(field.value())))
            });
            Value::Object(fields.collect())
        }
    };
    Value::Object(Map::from_iter([(name.to_string(), held)]))
}

fn opaque_to_json(value: &dyn PartialReflect, registry: &TypeRegistry) -> Value {
    if let Some(number) = value.try_downcast_ref::<f32>() {
        let number = number.to_string().parse::<f64>().ok();
        return number.map(Value::from).unwrap_or_default();
    }
    macro_rules! literal {
        ($($ty:ty),*) => {
            $(if let Some(value) = value.try_downcast_ref::<$ty>() {
                return serde_json::to_value(value).unwrap_or_default();
            })*
        };
    }
    literal!(
        bool,
        char,
        i8,
        i16,
        i32,
        i64,
        isize,
        u8,
        u16,
        u32,
        u64,
        usize,
        f64,
        String,
        Cow<'static, str>,
        Entity
    );
    let json = serde_json::to_value(TypedReflectSerializer::new(value, registry));
    json.unwrap_or_default()
}

/// Whether `value` is a [`HandleTemplate`](bevy_asset::HandleTemplate), which is written like a handle.
#[cfg(feature = "bevy_asset")]
fn is_handle_template(value: &dyn Enum) -> bool {
    let info = value.get_represented_type_info();
    info.is_some_and(|info| {
        let path = info.type_path_table();
        path.crate_name() == Some("bevy_asset") && path.ident() == Some("HandleTemplate")
    })
}

/// The path of the asset if `value` is a handle, or `Some(None)` for a handle without a path.
#[cfg(feature = "bevy_asset")]
fn asset_path(value: &dyn PartialReflect, registry: &TypeRegistry) -> Option<Option<String>> {
    if let Some(path) = value.try_downcast_ref::<AssetPath<'static>>() {
        return Some(Some(path.to_string()));
    }
    let any = value.try_as_reflect()?.as_any();
    let handle = registry.get_type_data::<ReflectHandle>(any.type_id())?;
    let handle = handle.downcast_handle_untyped(any)?;
    Some(handle.path().map(ToString::to_string))
}

/// Reads the values of registered types from JSON.
#[derive(Clone, Copy)]
pub struct JsonReader<'a> {
    registry: &'a TypeRegistry,
    #[cfg(feature = "bevy_asset")]
    assets: Option<&'a AssetServer>,
}

impl<'a> JsonReader<'a> {
    /// A reader for the types in `registry`.
    pub fn new(registry: &'a TypeRegistry) -> Self {
        Self {
            registry,
            #[cfg(feature = "bevy_asset")]
            assets: None,
        }
    }

    /// Loads the assets that handles are given as the paths of. Without this they cannot be read.
    #[cfg(feature = "bevy_asset")]
    pub fn with_assets(mut self, assets: Option<&'a AssetServer>) -> Self {
        self.assets = assets;
        self
    }

    /// Changes what `json` has of `value`. Fields that are not in an object stay as they are. If this
    /// fails, a part of the value can have changed.
    pub fn change(&self, value: &mut dyn PartialReflect, json: &Value) -> Result<()> {
        if let Some(asset) = value.try_downcast_mut::<AssetValue>() {
            *asset = self.asset_value(asset.field_type(), Some(asset), json)?;
            return Ok(());
        }
        let info = value
            .get_represented_type_info()
            .ok_or_else(|| JsonMismatch::new("The type is not known"))?;
        if let Some(whole) = self.converted(info.type_id(), json)? {
            return replace(value, whole);
        }
        match value.reflect_mut() {
            ReflectMut::Struct(value) => match json {
                Value::Object(fields) => {
                    for (name, json) in fields {
                        let Some(field) = value.field_mut(name) else {
                            let names = value.iter_fields().map(|(name, _)| name.to_string());
                            return Err(no_field(name, names.collect()));
                        };
                        self.change(field, json)
                            .map_err(|error| error.inside(name))?;
                    }
                    Ok(())
                }
                Value::Array(items)
                    if items.len() == value.field_len() && items.iter().all(Value::is_number) =>
                {
                    for (index, json) in items.iter().enumerate() {
                        if let Some(field) = value.field_at_mut(index) {
                            self.change(field, json)
                                .map_err(|error| error.inside(&index.to_string()))?;
                        }
                    }
                    Ok(())
                }
                _ => Err(expected("an object with fields", json)),
            },
            ReflectMut::TupleStruct(value) => {
                let count = value.field_len();
                if count == 1
                    && let Some(field) = value.field_mut(0)
                {
                    return self.change(field, json);
                }
                change_items(count, json, |index, json| match value.field_mut(index) {
                    Some(field) => self.change(field, json),
                    None => Ok(()),
                })
            }
            ReflectMut::Tuple(value) => {
                let count = value.field_len();
                change_items(count, json, |index, json| match value.field_mut(index) {
                    Some(field) => self.change(field, json),
                    None => Ok(()),
                })
            }
            ReflectMut::Array(value) => {
                let count = value.len();
                change_items(count, json, |index, json| match value.get_mut(index) {
                    Some(item) => self.change(item, json),
                    None => Ok(()),
                })
            }
            ReflectMut::List(value) => {
                let TypeInfo::List(info) = info else {
                    return Err(JsonMismatch::new("The type of the items is not known"));
                };
                let items = json.as_array().ok_or_else(|| expected("a list", json))?;
                let mut new = Vec::with_capacity(items.len());
                for (index, json) in items.iter().enumerate() {
                    let item = self.read(info.item_ty().id(), json);
                    new.push(item.map_err(|error| error.inside(&index.to_string()))?);
                }
                while value.pop().is_some() {}
                for item in new {
                    value.push(item.into_partial_reflect());
                }
                Ok(())
            }
            ReflectMut::Enum(value) => {
                let TypeInfo::Enum(info) = info else {
                    return Err(JsonMismatch::new("The variants are not known"));
                };
                self.change_enum(value, info, json)
            }
            _ => {
                let registration = self.registration(info.type_id())?;
                replace(value, self.deserialize(registration, json)?)
            }
        }
    }

    /// Clones `value` and changes it like [`JsonReader::change`]. Here a handle can become an [`AssetValue`], and an
    /// [`AssetValue`] can become a handle.
    pub fn changed(
        &self,
        value: &dyn PartialReflect,
        json: &Value,
    ) -> Result<Box<dyn PartialReflect>> {
        let mut replaced = Vec::new();
        self.find_replaced(value, json, &mut Vec::new(), &mut replaced)?;
        let mut new = clone_dynamic(value);
        for (path, part) in replaced {
            new = replace_dynamic(&*new, &path, &*part);
        }
        self.change(&mut *new, json)?;
        Ok(new)
    }

    /// Finds the handles for which `json` has an asset, and the assets for which it has a path.
    fn find_replaced(
        &self,
        value: &dyn PartialReflect,
        json: &Value,
        path: &mut Vec<Access<'static>>,
        replaced: &mut Vec<(Vec<Access<'static>>, Box<dyn PartialReflect>)>,
    ) -> Result<()> {
        if let Some(asset) = value.try_downcast_ref::<AssetValue>() {
            if let Some(field) = asset.field_type()
                && asset_value_json(json).is_none()
            {
                let handle = self.read(field, json)?;
                replaced.push((path.clone(), handle.into_partial_reflect()));
            }
            return Ok(());
        }
        #[cfg(feature = "bevy_asset")]
        if asset_value_json(json).is_some() {
            let info = value.get_represented_type_info();
            if info.is_some_and(|info| self.is_handle(info)) {
                let field = info.map(TypeInfo::type_id);
                let asset = self.asset_value(field, None, json)?;
                replaced.push((path.clone(), Box::new(asset)));
                return Ok(());
            }
            if let Some(TypeInfo::Enum(info)) = info
                && let ReflectRef::Enum(option) = value.reflect_ref()
                && option.variant_name() == "None"
                && let Some(VariantInfo::Tuple(some)) = info.variant("Some")
                && let Some(field) = some
                    .field_at(0)
                    .and_then(bevy_reflect::UnnamedField::type_info)
                && self.is_handle(field)
            {
                let asset = self.asset_value(Some(field.type_id()), None, json)?;
                let mut some = DynamicTuple::default();
                some.insert(asset);
                let mut option = DynamicEnum::new("Some", some);
                option.set_represented_type(value.get_represented_type_info());
                replaced.push((path.clone(), Box::new(option)));
                return Ok(());
            }
        }
        let mut find = |access: Access<'_>, field: &dyn PartialReflect, json: &Value| {
            let name = access.to_string();
            path.push(access.into_owned());
            let found = self.find_replaced(field, json, path, replaced);
            path.pop();
            found.map_err(|error| error.inside(name.trim_start_matches('.')))
        };
        match (value.reflect_ref(), json) {
            (ReflectRef::Struct(value), Value::Object(given)) => {
                for (name, json) in given {
                    if let Some(field) = value.field(name) {
                        find(Access::Field(name.clone().into()), field, json)?;
                    }
                }
            }
            (ReflectRef::TupleStruct(value), json) if value.field_len() == 1 => {
                if let Some(field) = value.field(0) {
                    path.push(Access::TupleIndex(0));
                    let found = self.find_replaced(field, json, path, replaced);
                    path.pop();
                    found?;
                }
            }
            (ReflectRef::TupleStruct(value), Value::Array(given)) => {
                for (index, (field, json)) in value.iter_fields().zip(given).enumerate() {
                    find(Access::TupleIndex(index), field, json)?;
                }
            }
            (ReflectRef::Enum(value), json) if value.variant_name() == "Some" => {
                if let Some(field) = value.field_at(0)
                    && !json.is_null()
                {
                    path.push(Access::TupleIndex(0));
                    let found = self.find_replaced(field, json, path, replaced);
                    path.pop();
                    found?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    #[cfg(feature = "bevy_asset")]
    fn is_handle(&self, info: &TypeInfo) -> bool {
        let path = info.type_path_table();
        self.registry
            .get_type_data::<ReflectHandle>(info.type_id())
            .is_some()
            || path.crate_name() == Some("bevy_asset") && path.ident() == Some("HandleTemplate")
    }

    /// The type with a short type path that the asset of a handle type can be made from.
    fn find_source(&self, handle: TypeId, name: &str) -> Option<&'a TypeRegistration> {
        #[cfg(feature = "bevy_asset")]
        {
            let convert = self.registry.get_type_data::<ReflectConvert>(handle);
            let sources = convert.into_iter().flat_map(ReflectConvert::source_types);
            let mut handles = [handle].into_iter().chain(sources);
            let handle = handles.find_map(|ty| self.registry.get_type_data::<ReflectHandle>(ty))?;
            handle.find_source(self.registry, name)
        }
        #[cfg(not(feature = "bevy_asset"))]
        {
            let _ = (handle, name);
            None
        }
    }

    /// Reads an [`AssetValue`]. Fields that are not in `json` are those of `old` if it has the same type, or else have their
    /// default.
    fn asset_value(
        &self,
        field: Option<TypeId>,
        old: Option<&AssetValue>,
        json: &Value,
    ) -> Result<AssetValue> {
        let (name, json) = asset_value_json(json)
            .ok_or_else(|| expected("an object with an `asset_value`", json))?;
        let registration = self.registry.get_with_type_path(name);
        let registration = registration
            .or_else(|| self.registry.get_with_short_type_path(name))
            .or_else(|| self.find_source(field?, name))
            .ok_or_else(|| JsonMismatch::new(format!("There is no type `{name}`")))?;
        let type_path = registration.type_info().type_path();
        let value = match old.filter(|old| old.value_type_path() == type_path) {
            Some(old) => self.changed(old.value(), json),
            None => match registration.data::<ReflectDefault>() {
                Some(default) => self.changed(default.default().as_partial_reflect(), json),
                None => {
                    let value = self.read(registration.type_id(), json);
                    value.map(PartialReflect::into_partial_reflect)
                }
            },
        };
        let value = value.map_err(|error| error.inside(name))?;
        Ok(AssetValue::new(field, type_path, value))
    }

    /// Builds a value of the type `ty`. Fields that are not in `json` have their default.
    pub fn read(&self, ty: TypeId, json: &Value) -> Result<Box<dyn Reflect>> {
        if let Some(whole) = self.converted(ty, json)? {
            return Ok(whole);
        }
        let registration = self.registration(ty)?;
        if let Some(default) = registration.data::<ReflectDefault>() {
            let mut value = default.default();
            self.change(value.as_partial_reflect_mut(), json)?;
            return Ok(value);
        }
        let dynamic: Box<dyn PartialReflect> = match registration.type_info() {
            TypeInfo::Struct(info) => {
                let fields = info.iter().map(|field| (field.name(), field.type_id()));
                Box::new(self.named_fields(fields.collect(), json)?)
            }
            TypeInfo::Enum(info) => Box::new(self.read_enum(info, json)?),
            TypeInfo::TupleStruct(_) | TypeInfo::Tuple(_) | TypeInfo::List(_) => {
                self.deserialize_partial(registration, json)?
            }
            _ => return self.deserialize(registration, json),
        };
        concrete(registration, dynamic)
    }

    fn registration(&self, ty: TypeId) -> Result<&'a TypeRegistration> {
        self.registry
            .get(ty)
            .ok_or_else(|| JsonMismatch::new("The type is not registered"))
    }

    /// The value for JSON that stands for a whole value, such as the path of an asset.
    fn converted(&self, ty: TypeId, json: &Value) -> Result<Option<Box<dyn Reflect>>> {
        #[cfg(feature = "bevy_asset")]
        if let Some(handle) = self.registry.get_type_data::<ReflectHandle>(ty) {
            let path = json
                .as_str()
                .ok_or_else(|| expected("the path of an asset", json))?;
            let path = AssetPath::try_parse(path)
                .map_err(|error| JsonMismatch::new(error.to_string()))?
                .into_owned();
            let mut assets = self
                .assets
                .ok_or_else(|| JsonMismatch::new("There are no assets"))?;
            let loader: &mut dyn bevy_asset::LoadFromPath = &mut assets;
            let loaded = loader.load_from_path_erased(handle.asset_type_id(), path);
            return Ok(Some(handle.typed(loaded)));
        }
        let Value::String(text) = json else {
            return Ok(None);
        };
        if ty == TypeId::of::<String>() {
            return Ok(Some(Box::new(text.clone())));
        }
        if ty == TypeId::of::<Cow<'static, str>>() {
            return Ok(Some(Box::new(Cow::<'static, str>::Owned(text.clone()))));
        }
        let convert = self.registry.get_type_data::<ReflectConvert>(ty);
        Ok(convert.and_then(|convert| convert.try_convert_from(Box::new(text.clone())).ok()))
    }

    fn change_enum(&self, value: &mut dyn Enum, info: &EnumInfo, json: &Value) -> Result<()> {
        let (variant, held) = variant_of(info, json)?;
        if let Some(held) = held
            && value.variant_name() == variant.name()
        {
            let count = value.field_len();
            return match variant {
                VariantInfo::Struct(_) => {
                    let fields = held
                        .as_object()
                        .ok_or_else(|| expected("an object with fields", held))?;
                    for (name, json) in fields {
                        let Some(field) = value.field_mut(name) else {
                            let names = (0..count).filter_map(|index| value.name_at(index));
                            return Err(no_field(name, names.map(ToString::to_string).collect()));
                        };
                        self.change(field, json)
                            .map_err(|error| error.inside(name))?;
                    }
                    Ok(())
                }
                _ => match value.field_at_mut(0) {
                    Some(field) if count == 1 => self.change(field, held),
                    _ => change_items(count, held, |index, json| match value.field_at_mut(index) {
                        Some(field) => self.change(field, json),
                        None => Ok(()),
                    }),
                },
            };
        }
        let new = self.variant(variant, held)?;
        value
            .try_apply(&new)
            .map_err(|error| JsonMismatch::new(error.to_string()))
    }

    fn read_enum(&self, info: &EnumInfo, json: &Value) -> Result<DynamicEnum> {
        let (variant, held) = variant_of(info, json)?;
        self.variant(variant, held)
    }

    fn variant(&self, variant: &VariantInfo, held: Option<&Value>) -> Result<DynamicEnum> {
        let none = Value::Object(Map::new());
        let fields = match variant {
            VariantInfo::Unit(_) => DynamicVariant::Unit,
            VariantInfo::Struct(info) => {
                let fields = info.iter().map(|field| (field.name(), field.type_id()));
                let held = held.unwrap_or(&none);
                DynamicVariant::Struct(self.named_fields(fields.collect(), held)?)
            }
            VariantInfo::Tuple(info) => {
                let held = held.ok_or_else(|| {
                    JsonMismatch::new(format!("The variant `{}` needs a value", variant.name()))
                })?;
                let mut fields = DynamicTuple::default();
                let mut read = |index: usize, json: &Value| {
                    let field = info
                        .field_at(index)
                        .expect("the variant has this many fields");
                    fields.insert_boxed(self.read(field.type_id(), json)?.into_partial_reflect());
                    Ok(())
                };
                match info.field_len() {
                    1 => read(0, held)?,
                    count => change_items(count, held, read)?,
                }
                DynamicVariant::Tuple(fields)
            }
        };
        Ok(DynamicEnum::new(variant.name().to_string(), fields))
    }

    /// Reads all of `fields` from an object. One that it does not have needs a type with a default.
    fn named_fields(&self, fields: Vec<(&str, TypeId)>, json: &Value) -> Result<DynamicStruct> {
        let given = json
            .as_object()
            .ok_or_else(|| expected("an object with fields", json))?;
        if let Some(name) = given
            .keys()
            .find(|name| !fields.iter().any(|(field, _)| field == name))
        {
            let names = fields.iter().map(|(name, _)| (*name).to_string());
            return Err(no_field(name, names.collect()));
        }
        let mut value = DynamicStruct::default();
        for (name, ty) in fields {
            let field = match given.get(name) {
                Some(json) => self.read(ty, json).map_err(|error| error.inside(name))?,
                None => self
                    .registry
                    .get_type_data::<ReflectDefault>(ty)
                    .map(ReflectDefault::default)
                    .or_else(|| self.read(ty, &Value::Null).ok())
                    .ok_or_else(|| JsonMismatch::new("The field is missing").inside(name))?,
            };
            value.insert_boxed(name.to_string(), field.into_partial_reflect());
        }
        Ok(value)
    }

    fn deserialize_partial(
        &self,
        registration: &TypeRegistration,
        json: &Value,
    ) -> Result<Box<dyn PartialReflect>> {
        TypedReflectDeserializer::new(registration, self.registry)
            .deserialize(json)
            .map_err(|error| JsonMismatch::new(error.to_string()))
    }

    fn deserialize(
        &self,
        registration: &TypeRegistration,
        json: &Value,
    ) -> Result<Box<dyn Reflect>> {
        concrete(registration, self.deserialize_partial(registration, json)?)
    }
}

/// Changes a value of a type that is only known by its schema, like [`JsonReader::change`]. `value` is
/// made of dynamic values, see [`json_to_dynamic`].
pub fn change_dynamic(
    value: &dyn PartialReflect,
    json: &Value,
    ty: TypeSchema<'_>,
) -> Result<Box<dyn PartialReflect>> {
    let old = value_to_json(value, &TypeRegistry::empty());
    Ok(json_to_dynamic(&changed(old, json, ty)?, ty))
}

/// The JSON `old` of a value of the type `ty` with what `json` has of it.
fn changed(old: Value, json: &Value, ty: TypeSchema<'_>) -> Result<Value> {
    let change_fields = |old: Value, given: &Map<String, Value>, known: Vec<SchemaField>| {
        let mut fields = match old {
            Value::Object(fields) => fields,
            _ => Map::new(),
        };
        for (name, json) in given {
            let Some(field) = known.iter().find(|field| field.name == name.as_str()) else {
                let names = known.iter().map(|field| field.name.to_string());
                return Err(no_field(name, names.collect()));
            };
            let old = fields.remove(name).unwrap_or_default();
            let new = match field.ty {
                Some(ty) => changed(old, json, ty).map_err(|error| error.inside(name))?,
                None => json.clone(),
            };
            fields.insert(name.clone(), new);
        }
        Ok(Value::Object(fields))
    };
    if ty.is_asset_handle() {
        return match json {
            Value::String(_) | Value::Null => Ok(json.clone()),
            _ => {
                let (name, given) =
                    asset_value_json(json).ok_or_else(|| expected("the path of an asset", json))?;
                let ty = ty.named(name);
                let ty =
                    ty.ok_or_else(|| JsonMismatch::new(format!("There is no type `{name}`")))?;
                let name = ty.type_path();
                let old = match asset_value_json(&old) {
                    Some((old_name, old)) if old_name == name => old.clone(),
                    _ => starting_dynamic(ty)
                        .map(|value| value_to_json(&*value, &TypeRegistry::empty()))
                        .unwrap_or_default(),
                };
                let value = changed(old, given, ty).map_err(|error| error.inside(name))?;
                let value = Map::from_iter([(name.to_string(), value)]);
                let value = Map::from_iter([(ASSET_VALUE.to_string(), Value::Object(value))]);
                Ok(Value::Object(value))
            }
        };
    }
    match (ty.kind(), json) {
        (SchemaKind::Struct, Value::Object(given)) => {
            change_fields(old, given, ty.fields().collect())
        }
        (SchemaKind::Struct, Value::Array(items))
            if items.len() == ty.fields().count() && items.iter().all(Value::is_number) =>
        {
            let fields = ty.fields().zip(items);
            Ok(fields
                .map(|(field, json)| (field.name.into_owned(), json.clone()))
                .collect())
        }
        (SchemaKind::Struct, _) => Err(expected("an object with fields", json)),
        (SchemaKind::TupleStruct, _) if ty.is_newtype() => {
            match ty.fields().next().and_then(|field| field.ty) {
                Some(field) => changed(old, json, field),
                None => Ok(json.clone()),
            }
        }
        (SchemaKind::Enum, _) if !ty.is_option() => {
            let (name, held) = match json {
                Value::String(name) => (name.as_str(), None),
                Value::Object(object) if object.len() == 1 => {
                    let (name, held) = object.iter().next().expect("the object has a field");
                    (name.as_str(), Some(held))
                }
                _ => ("", None),
            };
            let Some(variant) = ty.variants().find(|variant| variant.name == name) else {
                let names = ty
                    .variants()
                    .map(|variant| variant.name)
                    .collect::<Vec<_>>();
                let names = names.join("`, `");
                return Err(expected(&format!("one of the variants `{names}`"), json));
            };
            let (VariantType::Struct, Some(Value::Object(given))) = (variant.kind(), held) else {
                return Ok(json.clone());
            };
            let old = match old {
                Value::Object(mut old) => old.remove(name),
                _ => None,
            };
            let start = || {
                let fields = variant.fields().filter_map(|field| {
                    let value = starting_dynamic(field.ty?)?;
                    let value = value_to_json(&*value, &TypeRegistry::empty());
                    Some((field.name.into_owned(), value))
                });
                fields.collect()
            };
            let old = old.unwrap_or_else(start);
            let held = change_fields(old, given, variant.fields().collect())
                .map_err(|error| error.inside(name))?;
            Ok(Value::Object(Map::from_iter([(name.to_string(), held)])))
        }
        (SchemaKind::List | SchemaKind::Array, _) if !json.is_array() => {
            Err(expected("a list", json))
        }
        (SchemaKind::Value, _) => {
            let is_unfit = json_to_dynamic(json, ty)
                .try_downcast_ref::<OpaqueJson>()
                .is_some()
                && starting_dynamic(ty).is_some();
            match is_unfit {
                true => Err(expected(
                    &format!("a value of the type `{}`", ty.short_path()),
                    json,
                )),
                false => Ok(json.clone()),
            }
        }
        _ => Ok(json.clone()),
    }
}

fn change_items(
    count: usize,
    json: &Value,
    mut change: impl FnMut(usize, &Value) -> Result<()>,
) -> Result<()> {
    let items = json.as_array().filter(|items| items.len() == count);
    let items = items.ok_or_else(|| expected(&format!("a list of {count} values"), json))?;
    for (index, json) in items.iter().enumerate() {
        change(index, json).map_err(|error| error.inside(&index.to_string()))?;
    }
    Ok(())
}

fn concrete(
    registration: &TypeRegistration,
    value: Box<dyn PartialReflect>,
) -> Result<Box<dyn Reflect>> {
    let value = match value.try_into_reflect() {
        Ok(value) => return Ok(value),
        Err(value) => value,
    };
    registration
        .data::<ReflectFromReflect>()
        .and_then(|from| from.from_reflect(&*value))
        .ok_or_else(|| {
            let name = registration.type_info().type_path_table().short_path();
            JsonMismatch::new(format!("The value is not a whole `{name}`"))
        })
}

fn replace(value: &mut dyn PartialReflect, new: Box<dyn Reflect>) -> Result<()> {
    let result = match value.try_as_reflect_mut() {
        Some(value) => value
            .set(new)
            .map_err(|_| "The type is another one".to_string()),
        None => value
            .try_apply(new.as_partial_reflect())
            .map_err(|error| error.to_string()),
    };
    result.map_err(JsonMismatch::new)
}

/// The variant that `json` names, and what it holds.
fn variant_of<'i, 'j>(
    info: &'i EnumInfo,
    json: &'j Value,
) -> Result<(&'i VariantInfo, Option<&'j Value>)> {
    let path = info.type_path_table();
    let is_option = path.crate_name() == Some("core") && path.ident() == Some("Option");
    let (name, held) = match json {
        Value::Null if is_option => ("None", None),
        _ if is_option => ("Some", Some(json)),
        Value::String(name) => (name.as_str(), None),
        Value::Object(object) if object.len() == 1 => {
            let (name, held) = object.iter().next().expect("the object has a field");
            (name.as_str(), Some(held))
        }
        _ => ("", None),
    };
    info.variant(name)
        .map(|variant| (variant, held))
        .ok_or_else(|| {
            let names = info.variant_names().join("`, `");
            expected(&format!("one of the variants `{names}`"), json)
        })
}

fn no_field(name: &str, names: Vec<String>) -> JsonMismatch {
    let message = match names.is_empty() {
        true => format!("There is no field `{name}`"),
        false => format!("There is no field `{name}`, only `{}`", names.join("`, `")),
    };
    JsonMismatch::new(message)
}

fn expected(what: &str, json: &Value) -> JsonMismatch {
    let mut text = json.to_string();
    if text.len() > 60 {
        let end = (0..=60).rev().find(|end| text.is_char_boundary(*end));
        text.truncate(end.unwrap_or_default());
        text.push_str("...");
    }
    JsonMismatch::new(format!("Expected {what}, not {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schemas::index::SchemaRegistry;
    use bevy_math::{Quat, Vec3};
    use serde_json::json;

    #[derive(Reflect, Clone, Debug, PartialEq, Default)]
    #[reflect(Default)]
    struct Lamp {
        name: String,
        place: Vec3,
        turn: Quat,
        range: Meters,
        shape: Shape,
        color: Option<Meters>,
        steps: Vec<Vec3>,
        limits: [f32; 2],
        size: (u8, f32),
    }

    #[derive(Reflect, Clone, Debug, PartialEq, Default)]
    #[reflect(Default)]
    struct Meters(f32);

    #[derive(Reflect, Clone, Debug, PartialEq, Default)]
    #[reflect(Default)]
    enum Shape {
        #[default]
        Point,
        Ball(f32),
        Tube(f32, f32),
        Panel {
            width: f32,
            height: f32,
        },
    }

    #[derive(Reflect, Clone, Debug, PartialEq)]
    struct Strict {
        count: u8,
        place: Vec3,
    }

    fn registry() -> TypeRegistry {
        let mut registry = TypeRegistry::new();
        registry.register::<Lamp>();
        registry.register::<Strict>();
        registry
    }

    fn changes() -> [Value; 9] {
        [
            json!({ "name": "Door", "range": 4 }),
            json!({ "place": { "y": 2.5 } }),
            json!({ "place": [1, 2, 3], "turn": [0, 1, 0, 0] }),
            json!({ "shape": { "Panel": { "width": 3 } } }),
            json!({ "shape": { "Panel": { "height": 1.5 } } }),
            json!({ "shape": { "Tube": [1, 2] } }),
            json!({ "shape": { "Ball": 0.1 }, "color": 3 }),
            json!({ "shape": "Point", "color": null }),
            json!({ "steps": [{ "x": 1, "y": 0, "z": 0 }], "limits": [1, 2], "size": [3, 0.5] }),
        ]
    }

    #[test]
    fn a_value_changes_where_the_json_has_a_field() {
        let registry = registry();
        let reader = JsonReader::new(&registry);
        let mut lamp = Lamp::default();
        let mut shapes = Vec::new();
        for json in changes() {
            reader.change(&mut lamp, &json).unwrap();
            shapes.push(lamp.shape.clone());
        }
        assert_eq!(
            shapes[3..7],
            [
                Shape::Panel {
                    width: 3.0,
                    height: 0.0
                },
                Shape::Panel {
                    width: 3.0,
                    height: 1.5
                },
                Shape::Tube(1.0, 2.0),
                Shape::Ball(0.1),
            ]
        );
        let expected = Lamp {
            name: "Door".into(),
            place: Vec3::new(1.0, 2.0, 3.0),
            turn: Quat::from_xyzw(0.0, 1.0, 0.0, 0.0),
            range: Meters(4.0),
            shape: Shape::Point,
            color: None,
            steps: Vec::from([Vec3::X]),
            limits: [1.0, 2.0],
            size: (3, 0.5),
        };
        assert_eq!(lamp, expected);
        let json = value_to_json(&lamp, &registry);
        let read = reader.read(TypeId::of::<Lamp>(), &json).unwrap();
        assert_eq!(read.downcast_ref::<Lamp>(), Some(&expected));
    }

    #[test]
    fn a_value_known_by_its_schema_changes_in_the_same_way() {
        let registry = registry();
        let world = bevy_ecs::world::World::new();
        let types = SchemaRegistry::from_type_registry(
            &registry,
            &crate::schemas::SchemaTypesMetadata::default(),
            world.components(),
        );
        let ty = types
            .get(<Lamp as bevy_reflect::TypePath>::type_path())
            .unwrap();
        let mut own = Lamp::default();
        let mut dynamic = crate::schemas::dynamic::default_dynamic(ty);
        for json in changes() {
            JsonReader::new(&registry).change(&mut own, &json).unwrap();
            dynamic = change_dynamic(&*dynamic, &json, ty).unwrap();
            assert_eq!(
                value_to_json(&*dynamic, &registry),
                value_to_json(&own, &registry)
            );
        }
        for json in mistakes() {
            assert!(change_dynamic(&*dynamic, &json, ty).is_err(), "{json}");
        }
    }

    fn mistakes() -> [Value; 5] {
        [
            json!({ "lamp_name": 1 }),
            json!({ "place": { "w": 1 } }),
            json!({ "range": "far" }),
            json!({ "shape": "Cube" }),
            json!({ "steps": 3 }),
        ]
    }

    #[test]
    fn a_mistake_names_the_field() {
        let registry = registry();
        let reader = JsonReader::new(&registry);
        let messages = mistakes().map(|json| {
            let error = reader.change(&mut Lamp::default(), &json).unwrap_err();
            error.to_string()
        });
        assert!(messages[0].starts_with("There is no field `lamp_name`, only `name`, `place`"));
        assert_eq!(
            messages[1],
            "`place`: There is no field `w`, only `x`, `y`, `z`"
        );
        assert!(messages[2].starts_with("`range`: "), "{}", messages[2]);
        assert_eq!(
            messages[3],
            "`shape`: Expected one of the variants `Point`, `Ball`, `Tube`, `Panel`, not \"Cube\""
        );
        assert_eq!(messages[4], "`steps`: Expected a list, not 3");
    }

    #[cfg(feature = "bevy_asset")]
    #[test]
    fn the_template_of_a_handle_is_written_as_the_path() {
        use bevy_asset::{Asset, HandleTemplate};

        #[derive(Asset, Reflect)]
        struct Model;

        let template = HandleTemplate::<Model>::Path("models/lamp.glb#Scene0".into());
        let mut registry = TypeRegistry::new();
        registry.register::<HandleTemplate<Model>>();
        let written = value_to_json(&template, &registry);
        assert_eq!(written, json!("models/lamp.glb#Scene0"));
    }

    #[test]
    fn a_type_without_a_default_needs_all_fields() {
        let registry = registry();
        let reader = JsonReader::new(&registry);
        let read = |json| reader.read(TypeId::of::<Strict>(), &json);
        let strict = read(json!({ "count": 3, "place": [0, 1, 0] })).unwrap();
        let expected = Strict {
            count: 3,
            place: Vec3::Y,
        };
        assert_eq!(strict.downcast_ref::<Strict>(), Some(&expected));
        assert!(read(json!({ "count": 300, "place": [0, 1, 0] })).is_err());
        assert!(read(json!([])).is_err());
    }

    #[cfg(feature = "bevy_asset")]
    mod assets {
        use super::*;
        use bevy_asset::{Asset, Assets, Handle, ReflectAsset};
        use bevy_reflect::{ReflectPath, TypePath};

        #[derive(Asset, Reflect, Clone, Debug, Default)]
        #[reflect(Default)]
        struct Model {
            weight: f32,
        }

        #[derive(Reflect, Clone, Debug, PartialEq, Default)]
        #[reflect(Default)]
        struct Ball {
            size: f32,
            place: Vec3,
        }

        #[derive(Reflect, Clone, Debug, Default)]
        #[reflect(Default)]
        struct Prop {
            model: Handle<Model>,
            spare: Option<Handle<Model>>,
            size: f32,
        }

        fn registry() -> TypeRegistry {
            let mut registry = TypeRegistry::new();
            registry.register::<Ball>();
            registry.register::<Prop>();
            registry.register_type_data::<Handle<Model>, ReflectHandle>();
            registry.register::<Model>();
            registry.register_type_data::<Model, ReflectAsset>();
            registry
        }

        fn ball(path: &str, size: f32, place: Vec3) -> Value {
            let place = json!({ "x": place.x, "y": place.y, "z": place.z });
            json!({ "asset_value": { path: { "size": size, "place": place } } })
        }

        #[test]
        fn a_handle_becomes_an_asset_value_that_changes_by_field() {
            let registry = registry();
            let reader = JsonReader::new(&registry);
            let path = Ball::type_path();
            let json = json!({ "model": { "asset_value": { "Ball": { "size": 2 } } }, "size": 3 });
            let prop = reader.changed(&Prop::default(), &json).unwrap();
            let written = json!({
                "model": ball(path, 2.0, Vec3::ZERO), "spare": null, "size": 3.0
            });
            assert_eq!(value_to_json(&*prop, &registry), written);
            let field = "model".reflect_element(&*prop).unwrap();
            let asset = field.try_downcast_ref::<AssetValue>().unwrap();
            assert_eq!(asset.field_type(), Some(TypeId::of::<Handle<Model>>()));
            assert_eq!(asset.value_type_path(), path);

            let json = json!({ "model": { "asset_value": { path: { "place": { "y": 1 } } } } });
            let prop = reader.changed(&*prop, &json).unwrap();
            let json = json!({ "spare": { "asset_value": { "Model": { "weight": 4 } } } });
            let prop = reader.changed(&*prop, &json).unwrap();
            let weight = "spare.0.0.weight".reflect_element(&*prop).unwrap();
            assert_eq!(weight.try_downcast_ref(), Some(&4.0f32));
            assert_eq!(
                value_to_json(&*prop, &registry)["model"],
                ball(path, 2.0, Vec3::Y)
            );
            assert_eq!(
                prop.get_represented_type_info().unwrap().type_id(),
                TypeId::of::<Prop>()
            );
        }

        #[test]
        fn a_mistake_in_an_asset_value_has_its_place() {
            let registry = registry();
            let reader = JsonReader::new(&registry);
            for (json, expected) in [
                (
                    json!({ "model": { "asset_value": { "Cone": {} } } }),
                    "`model`: There is no type `Cone`",
                ),
                (
                    json!({ "model": { "asset_value": { "Ball": { "size": "x" } } } }),
                    "`model.Ball.size`:",
                ),
                (
                    json!({ "model": { "asset_value": { "Ball": { "gone": 1 } } } }),
                    "gone",
                ),
            ] {
                let error = reader.changed(&Prop::default(), &json).unwrap_err();
                let error = error.to_string();
                assert!(error.contains(expected), "{error}");
            }
        }

        #[test]
        fn an_asset_value_known_by_its_schema_changes_in_the_same_way() {
            let registry = registry();
            let world = bevy_ecs::world::World::new();
            let types = SchemaRegistry::from_type_registry(
                &registry,
                &crate::schemas::SchemaTypesMetadata::default(),
                world.components(),
            );
            let ty = types.get(Prop::type_path()).unwrap();
            let mut prop = crate::schemas::dynamic::default_dynamic(ty);
            for json in [
                json!({ "model": { "asset_value": { "Ball": { "size": 2 } } } }),
                json!({ "model": { "asset_value": { "Ball": { "place": { "y": 1 } } } } }),
            ] {
                prop = change_dynamic(&*prop, &json, ty).unwrap();
            }
            let field = "model".reflect_element(&*prop).unwrap();
            assert!(field.try_downcast_ref::<AssetValue>().is_some());
            let written = value_to_json(&*prop, &registry);
            assert_eq!(written["model"], ball(Ball::type_path(), 2.0, Vec3::Y));
            let prop = change_dynamic(&*prop, &json!({ "model": "a.model" }), ty).unwrap();
            assert_eq!(value_to_json(&*prop, &registry)["model"], json!("a.model"));
        }

        #[test]
        fn an_asset_value_becomes_a_handle() {
            let mut app = bevy_app::App::new();
            app.add_plugins((
                bevy_app::TaskPoolPlugin::default(),
                bevy_asset::AssetPlugin::default(),
            ));
            bevy_asset::AssetApp::init_asset::<Model>(&mut app);
            assert!(app.world().contains_resource::<Assets<Model>>());
            let registry = registry();
            let server = app.world().resource::<AssetServer>();
            let reader = JsonReader::new(&registry).with_assets(Some(server));
            let json = json!({ "model": { "asset_value": { "Ball": {} } } });
            let prop = reader.changed(&Prop::default(), &json).unwrap();
            let prop = reader
                .changed(&*prop, &json!({ "model": "a.model" }))
                .unwrap();
            let handle = "model".reflect_element(&*prop).unwrap();
            let handle = handle.try_downcast_ref::<Handle<Model>>().unwrap();
            assert_eq!(handle.path().unwrap().to_string(), "a.model");
        }
    }
}
