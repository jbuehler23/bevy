//! What the JSON that the game sent tells about a value.

use bevy::reflect::{
    serde::SerializationData, PartialReflect, ReflectRef, ReflectSerialize, TypeInfo,
    TypeRegistration, TypeRegistry, UnnamedField,
};
use bevy_remote::schemas::{
    asset_value::AssetValue, dynamic::OpaqueJson, index::TypeSchema, json_schema::SchemaKind,
};
use serde_json::Value;

const MAX_DEPTH: usize = 8;

/// Why a value that was read is not known to be the one in the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Doubt {
    /// A number is infinite or not a number, which JSON cannot say.
    NotFinite,
    /// There is no value, and the type can mean more than one thing by that.
    Unclear,
    /// It has a field that the type does not send.
    Hidden,
    /// A part was not sent.
    Missing,
}

/// The type of a value that the game sent.
#[derive(Clone, Copy)]
pub enum SentType<'a> {
    Own(&'a TypeInfo),
    Described(TypeSchema<'a>),
    Unknown,
}

impl<'a> SentType<'a> {
    /// The type of `value`, which is `ty` if only the game has it.
    pub fn of(value: &dyn PartialReflect, ty: Option<TypeSchema<'a>>) -> Self {
        match (ty, value.get_represented_type_info()) {
            (Some(ty), _) => Self::Described(ty),
            (None, Some(info)) => Self::Own(info),
            (None, None) => Self::Unknown,
        }
    }

    /// The type of the field at `index` of a value of this type.
    fn field(self, value: &dyn PartialReflect, index: usize, field: &dyn PartialReflect) -> Self {
        let Self::Described(ty) = self else {
            return Self::of(field, None);
        };
        let nth = |mut fields: Box<dyn Iterator<Item = Option<TypeSchema<'a>>> + 'a>| {
            fields.nth(index).flatten()
        };
        let found = match value.reflect_ref() {
            ReflectRef::Struct(value) => {
                let name = value.name_at(index);
                let mut fields = ty.fields();
                fields
                    .find(|field| Some(&*field.name) == name)
                    .and_then(|field| field.ty)
            }
            ReflectRef::Enum(value) => {
                let mut variants = ty.variants();
                let variant = variants.find(|variant| variant.name == value.variant_name());
                variant.and_then(|variant| nth(Box::new(variant.fields().map(|field| field.ty))))
            }
            ReflectRef::List(_) | ReflectRef::Array(_) => ty.items(),
            _ => nth(Box::new(ty.fields().map(|field| field.ty))),
        };
        found.map_or(Self::Unknown, Self::Described)
    }

    fn is_option(self) -> bool {
        match self {
            Self::Own(info) => is_option(info.type_path()),
            Self::Described(ty) => ty.is_option(),
            Self::Unknown => false,
        }
    }

    /// The type in an [`Option`] of this type.
    fn in_option(self) -> Self {
        match self {
            Self::Own(TypeInfo::Enum(info)) => {
                let some = info.variant("Some");
                let some = some.and_then(|some| some.as_tuple_variant().ok()?.field_at(0));
                some.and_then(UnnamedField::type_info)
                    .map_or(Self::Unknown, Self::Own)
            }
            Self::Described(ty) => {
                let mut variants = ty.variants();
                let some = variants.find(|variant| variant.name == "Some");
                some.and_then(|some| some.fields().next()?.ty)
                    .map_or(Self::Unknown, Self::Described)
            }
            _ => Self::Unknown,
        }
    }

    /// Whether a value of this type can be sent as `null`.
    fn can_be_null(self, registry: &TypeRegistry, depth: usize) -> bool {
        if depth > MAX_DEPTH {
            return true;
        }
        match self {
            Self::Own(info) => {
                let own = registry.get(info.type_id());
                let is_serialized_by_itself =
                    own.is_some_and(TypeRegistration::contains::<ReflectSerialize>);
                match info {
                    TypeInfo::Struct(info) => info.field_len() == 0,
                    TypeInfo::TupleStruct(info) if info.field_len() == 1 => {
                        let field = info.field_at(0).and_then(UnnamedField::type_info);
                        let field = field.map_or(Self::Unknown, Self::Own);
                        field.can_be_null(registry, depth + 1)
                    }
                    TypeInfo::TupleStruct(info) => info.field_len() == 0,
                    TypeInfo::Enum(_) => is_serialized_by_itself || self.is_option(),
                    TypeInfo::Opaque(_) => !is_plain(info.type_path()),
                    _ => false,
                }
            }
            Self::Described(ty) if ty.is_asset_handle() => true,
            Self::Described(ty) => match ty.kind() {
                SchemaKind::TupleStruct if ty.is_newtype() => {
                    let field = ty.fields().next().and_then(|field| field.ty);
                    let field = field.map_or(Self::Unknown, Self::Described);
                    field.can_be_null(registry, depth + 1)
                }
                SchemaKind::Struct | SchemaKind::TupleStruct => ty.fields().next().is_none(),
                SchemaKind::Enum => {
                    ty.is_option() || ty.reflect_types().iter().any(|name| name == "Serialize")
                }
                SchemaKind::Value => !is_plain(ty.type_path()),
                _ => false,
            },
            Self::Unknown => true,
        }
    }

    fn skipped(self, registry: &TypeRegistry) -> Option<&SerializationData> {
        match self {
            Self::Own(info) => registry.get(info.type_id())?.data(),
            _ => None,
        }
    }

    fn skips_fields(self, registry: &TypeRegistry) -> bool {
        match self {
            Self::Own(_) => self.skipped(registry).is_some_and(|data| !data.is_empty()),
            Self::Described(ty) => !ty.skipped_fields().is_empty(),
            Self::Unknown => false,
        }
    }
}

fn is_option(type_path: &str) -> bool {
    type_path.starts_with("core::option::Option<")
}

/// Whether the values of a type without fields are never sent as `null`.
fn is_plain(type_path: &str) -> bool {
    matches!(
        type_path,
        "bool"
            | "char"
            | "alloc::string::String"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
    )
}

/// Whether `json` is a list of numbers, also of those that are not finite.
pub fn is_numbers(json: &Value) -> bool {
    let items = json.as_array();
    items.is_some_and(|items| {
        items
            .iter()
            .all(|item| item.is_number() || item.is_null() || is_numbers(item))
    })
}

fn has_null(json: &Value) -> bool {
    match json {
        Value::Null => true,
        Value::Array(items) => items.iter().any(has_null),
        Value::Object(fields) => fields.values().any(has_null),
        _ => false,
    }
}

/// The parts of a value.
pub fn parts_of(value: &dyn PartialReflect) -> Vec<&dyn PartialReflect> {
    match value.reflect_ref() {
        ReflectRef::Struct(value) => value.iter_fields().map(|(_, field)| field).collect(),
        ReflectRef::TupleStruct(value) => value.iter_fields().collect(),
        ReflectRef::Tuple(value) => value.iter_fields().collect(),
        ReflectRef::List(value) => value.iter().collect(),
        ReflectRef::Array(value) => value.iter().collect(),
        ReflectRef::Enum(value) => value.iter_fields().map(|field| field.value()).collect(),
        ReflectRef::Map(value) => value.iter().flat_map(|(key, value)| [key, value]).collect(),
        ReflectRef::Set(value) => value.iter().collect(),
        _ => Vec::new(),
    }
}

/// Whether a part of the value is not known.
pub fn has_unknown(value: &dyn PartialReflect) -> bool {
    match value.try_downcast_ref::<OpaqueJson>() {
        Some(json) => json.0.is_none(),
        None => parts_of(value).into_iter().any(has_unknown),
    }
}

/// Whether a part of the value is an asset that is written in a scene.
pub fn has_asset_value(value: &dyn PartialReflect) -> bool {
    value.try_downcast_ref::<AssetValue>().is_some()
        || parts_of(value).into_iter().any(has_asset_value)
}

/// Why `value`, which was read from `json`, is not known to be the value in the game. An app leaves out
/// fields that are not serialized, and they are read as their defaults.
pub fn doubt(
    value: &dyn PartialReflect,
    json: Option<&Value>,
    ty: SentType<'_>,
    registry: &TypeRegistry,
) -> Option<Doubt> {
    if let Some(own) = value.try_downcast_ref::<OpaqueJson>() {
        return match &own.0 {
            None => Some(Doubt::Missing),
            Some(Value::Null) => Some(match ty {
                SentType::Described(ty) if matches!(ty.type_path(), "f32" | "f64") => {
                    Doubt::NotFinite
                }
                _ => Doubt::Unclear,
            }),
            Some(json) => has_null(json).then_some(Doubt::Unclear),
        };
    }
    let part = |index: usize, part: &dyn PartialReflect, json: Option<Option<&Value>>| match json {
        Some(None) => Some(Doubt::Missing),
        json => doubt(part, json.flatten(), ty.field(value, index, part), registry),
    };
    let items = |json: Option<&Value>| {
        let parts = parts_of(value);
        let items = json.map(|json| json.as_array().filter(|items| items.len() == parts.len()));
        if items == Some(None) {
            return Some(Doubt::Missing);
        }
        let parts = parts.into_iter().enumerate();
        parts
            .filter_map(|(index, item)| part(index, item, items.map(|items| items?.get(index))))
            .max()
    };
    let skipped = ty.skips_fields(registry).then_some(Doubt::Hidden);
    let inside = match value.reflect_ref() {
        ReflectRef::Struct(fields) => {
            let sent = match json {
                Some(Value::Object(fields)) => Some(fields),
                Some(json) if !is_numbers(json) && fields.field_len() > 0 => {
                    return Some(Doubt::Missing);
                }
                _ => None,
            };
            let fields = fields.iter_fields().enumerate();
            let skipped = ty.skipped(registry);
            fields
                .filter(|(index, _)| skipped.is_none_or(|data| !data.is_field_skipped(*index)))
                .filter_map(|(index, (name, field))| {
                    part(index, field, sent.map(|sent| sent.get(name)))
                })
                .max()
        }
        ReflectRef::TupleStruct(fields) if fields.field_len() == 1 => fields
            .field(0)
            .and_then(|field| part(0, field, json.map(Some))),
        ReflectRef::Enum(fields) => {
            let name = fields.variant_name();
            let is_named = fields.name_at(0).is_some();
            let held = json
                .and_then(Value::as_object)
                .and_then(|json| json.get(name));
            match (&*parts_of(value), held) {
                ([], _) => {
                    let is_unclear = json.is_some_and(Value::is_null)
                        && ty.is_option()
                        && ty.in_option().can_be_null(registry, 0);
                    is_unclear.then_some(Doubt::Unclear)
                }
                (_, Some(Value::Object(held))) if is_named => {
                    let fields = fields.iter_fields().enumerate();
                    fields
                        .filter_map(|(index, field)| {
                            let json = field.name().and_then(|name| held.get(name));
                            part(index, field.value(), Some(json))
                        })
                        .max()
                }
                ([only], _) if name == "Some" && ty.is_option() => part(0, *only, json.map(Some)),
                ([only], Some(held)) => part(0, *only, Some(Some(held))),
                (_, Some(held)) => items(Some(held)),
                (_, None) => json.map(|_| Doubt::Missing),
            }
        }
        ReflectRef::TupleStruct(_)
        | ReflectRef::Tuple(_)
        | ReflectRef::List(_)
        | ReflectRef::Array(_) => items(json),
        ReflectRef::Map(_) | ReflectRef::Set(_) => {
            json.is_some_and(has_null).then_some(Doubt::Unclear)
        }
        _ => None,
    };
    skipped.max(inside)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{ecs::component::Components, prelude::*, reflect::GetTypeRegistration};
    use bevy_remote::schemas::{
        dynamic::json_to_dynamic, index::SchemaRegistry, SchemaTypesMetadata,
    };
    use serde_json::json;

    #[derive(Reflect, Clone, Default)]
    #[reflect(Default)]
    struct Part {
        size: f32,
        limit: Option<f32>,
    }

    #[derive(Reflect, Clone, Default)]
    #[reflect(Default)]
    struct Worn {
        size: f32,
        #[reflect(skip_serializing)]
        age: f32,
    }

    /// What is in doubt in `json` for a type that the editor has, and for one that is described to it.
    fn doubts<T: Reflect + TypePath + GetTypeRegistration>(
        value: T,
        json: Value,
    ) -> [Option<Doubt>; 2] {
        let mut registry = TypeRegistry::new();
        registry.register::<T>();
        let own = doubt(&value, Some(&json), SentType::of(&value, None), &registry);
        let metadata = SchemaTypesMetadata::default();
        let types =
            SchemaRegistry::from_type_registry(&registry, &metadata, &Components::default());
        let ty = types.get(T::type_path()).unwrap();
        let value = json_to_dynamic(&json, ty);
        let sent = SentType::of(&*value, Some(ty));
        [own, doubt(&*value, Some(&json), sent, &registry)]
    }

    #[test]
    fn a_part_that_was_not_sent_is_missing() {
        let part = Part {
            size: 1.0,
            limit: Some(2.0),
        };
        let whole = json!({ "size": 1.0, "limit": 2.0 });
        assert_eq!(doubts(part.clone(), whole), [None; 2]);
        let missing = [Some(Doubt::Missing); 2];
        assert_eq!(doubts(part.clone(), json!({ "size": 1.0 })), missing);
        assert_eq!(
            doubts(vec![part.clone()], json!([{ "size": 1.0 }])),
            missing
        );
        assert_eq!(doubts(Some(part), json!({ "limit": 2.0 })), missing);
    }

    #[test]
    fn a_field_that_its_type_does_not_send_is_hidden() {
        let worn = Worn {
            size: 1.0,
            age: 2.0,
        };
        let hidden = [Some(Doubt::Hidden); 2];
        assert_eq!(doubts(worn.clone(), json!({ "size": 1.0 })), hidden);
        assert_eq!(doubts(vec![worn], json!([{ "size": 1.0 }])), hidden);
    }

    #[test]
    fn no_value_is_only_certain_for_types_that_always_have_one() {
        let unclear = [Some(Doubt::Unclear); 2];
        assert_eq!(doubts(None::<f32>, json!(null)), unclear);
        assert_eq!(doubts(None::<Option<u8>>, json!(null)), unclear);
        assert_eq!(doubts(vec![None::<f64>], json!([null])), unclear);
        assert_eq!(doubts(None::<u8>, json!(null)), [None; 2]);
        assert_eq!(doubts(None::<String>, json!(null)), [None; 2]);
        assert_eq!(doubts(None::<Part>, json!(null)), [None; 2]);
        assert_eq!(doubts(Some(1.0_f32), json!(1.0)), [None; 2]);
    }
}
