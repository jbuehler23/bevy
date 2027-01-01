//! Builds reflected values of types that are only known by their schema.
//!
//! Structs, enums, lists and the like become dynamic values such as [`DynamicStruct`]. Numbers,
//! strings and colors become values of their own type, and an asset handle becomes the path of its
//! asset. Everything else, such as a map, is kept as [`OpaqueJson`].
use alloc::{borrow::Cow, boxed::Box, string::String, vec::Vec};
use bevy_color::{
    Color, Hsla, Hsva, Hwba, Laba, Lcha, LinearRgba, Okhsla, Okhsva, Okhwba, Oklaba, Oklcha, Srgba,
    Xyza,
};
use bevy_reflect::{
    array::DynamicArray,
    enums::{DynamicEnum, DynamicVariant, VariantType},
    list::DynamicList,
    structs::DynamicStruct,
    tuple::DynamicTuple,
    tuple_struct::{DynamicTupleStruct, TupleStruct},
    Access, FromReflect, PartialReflect, Reflect, ReflectRef, TypePath,
};
use serde_json::Value;

use crate::schemas::{
    asset_value::AssetValue,
    index::{SchemaField, SchemaVariant, TypeSchema},
    json_schema::SchemaKind,
};

/// The deepest nesting of a value. A schema can refer to itself.
const MAX_DEPTH: usize = 64;

/// The largest number of values that are built from a schema alone.
const MAX_VALUES: usize = 1 << 16;

/// The types around the one that is built from a schema alone, and the number of values so far. A type
/// that contains itself or is too large is not followed.
#[derive(Default)]
struct Visited<'a> {
    types: Vec<&'a str>,
    values: usize,
}

impl<'a> Visited<'a> {
    fn enter<T>(&mut self, ty: TypeSchema<'a>, visit: impl FnOnce(&mut Self) -> T) -> Option<T> {
        let type_path = ty.type_path();
        if self.types.len() >= MAX_DEPTH
            || self.values >= MAX_VALUES
            || self.types.contains(&type_path)
        {
            return None;
        }
        self.values += 1;
        self.types.push(type_path);
        let result = visit(self);
        self.types.pop();
        Some(result)
    }
}

/// The JSON of a value that has no reflected form, or `None` for a value that is not known.
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(opaque, Clone, Debug, PartialEq)]
pub struct OpaqueJson(pub Option<Value>);

/// Builds a value of the type `ty` from the JSON it is serialized as.
///
/// Parts that do not fit the schema are [`OpaqueJson`].
pub fn json_to_dynamic(json: &Value, ty: TypeSchema<'_>) -> Box<dyn PartialReflect> {
    from_json(json, ty, 0)
}

/// Builds the default value of the type `ty`. What the schema does not tell is an empty
/// [`OpaqueJson`].
pub fn default_dynamic(ty: TypeSchema<'_>) -> Box<dyn PartialReflect> {
    match ty.default_value() {
        Some(json) => from_json(json, ty, 0),
        None => unknown_dynamic(ty),
    }
}

/// Builds a value of the type `ty` of which nothing is known. The structs in it have their fields, and
/// everything else is an empty [`OpaqueJson`].
pub fn unknown_dynamic(ty: TypeSchema<'_>) -> Box<dyn PartialReflect> {
    unknown(ty, &mut Visited::default())
}

/// Builds `variant` with the default value of each field, or `None` if one of them has no known
/// default.
pub fn default_variant(variant: SchemaVariant<'_>) -> Option<DynamicEnum> {
    let fields = variant
        .fields()
        .map(|field| {
            let ty = field.ty?;
            Some((field, from_json(ty.default_value()?, ty, 0)))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(DynamicEnum::new(
        variant.name,
        variant_value(variant, fields),
    ))
}

/// Puts the fields of a variant together, in the order they are declared.
pub fn variant_value(
    variant: SchemaVariant<'_>,
    fields: Vec<(SchemaField<'_>, Box<dyn PartialReflect>)>,
) -> DynamicVariant {
    match variant.kind() {
        VariantType::Unit => DynamicVariant::Unit,
        VariantType::Tuple => {
            DynamicVariant::Tuple(fields.into_iter().map(|(_, value)| value).collect())
        }
        VariantType::Struct => {
            let mut value = DynamicStruct::default();
            for (field, field_value) in fields {
                value.insert_boxed(field.name.into_owned(), field_value);
            }
            DynamicVariant::Struct(value)
        }
    }
}

/// Clones a value that can have dynamic values in it. Values of their own type keep it, and dynamic values stand
/// for the same types as before.
pub fn clone_dynamic(value: &dyn PartialReflect) -> Box<dyn PartialReflect> {
    match value.reflect_clone() {
        Ok(clone) => clone.into_partial_reflect(),
        Err(_) => rebuild(value, &mut |_, _, value| clone_dynamic(value)),
    }
}

/// The fields and items of a value, each with what leads to it. The keys and values of maps and sets are left out.
pub fn parts(value: &dyn PartialReflect) -> Vec<(Access<'_>, &dyn PartialReflect)> {
    let items = |(index, item)| (Access::ListIndex(index), item);
    let unnamed = |(index, field)| (Access::TupleIndex(index), field);
    match value.reflect_ref() {
        ReflectRef::Struct(value) => {
            let fields = value.iter_fields();
            fields
                .map(|(name, field)| (Access::Field(name.into()), field))
                .collect()
        }
        ReflectRef::TupleStruct(value) => value.iter_fields().enumerate().map(unnamed).collect(),
        ReflectRef::Tuple(value) => value.iter_fields().enumerate().map(unnamed).collect(),
        ReflectRef::List(value) => value.iter().enumerate().map(items).collect(),
        ReflectRef::Array(value) => value.iter().enumerate().map(items).collect(),
        ReflectRef::Enum(value) => {
            let fields = value.iter_fields().enumerate();
            fields
                .map(|(index, field)| match field.name() {
                    Some(name) => (Access::Field(name.to_owned().into()), field.value()),
                    None => (Access::TupleIndex(index), field.value()),
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Clones a value like [`clone_dynamic`], with `new` in place of what is at `path`. Unlike with
/// [`PartialReflect::apply`], the new part can have another type.
pub fn replace_dynamic(
    value: &dyn PartialReflect,
    path: &[Access],
    new: &dyn PartialReflect,
) -> Box<dyn PartialReflect> {
    let Some((access, path)) = path.split_first() else {
        return clone_dynamic(new);
    };
    rebuild(value, &mut |index, name, field| {
        let is_on_path = match access {
            Access::Field(access) => name == Some(access),
            Access::FieldIndex(access) | Access::TupleIndex(access) | Access::ListIndex(access) => {
                *access == index
            }
            Access::Key(_) => false,
        };
        match is_on_path {
            true => replace_dynamic(field, path, new),
            false => clone_dynamic(field),
        }
    })
}

/// Builds a dynamic value for the same type from what `field` makes of the index, name and value of each field.
fn rebuild(
    value: &dyn PartialReflect,
    field: &mut dyn FnMut(usize, Option<&str>, &dyn PartialReflect) -> Box<dyn PartialReflect>,
) -> Box<dyn PartialReflect> {
    if let Some(asset) = value.try_downcast_ref::<AssetValue>() {
        let value = field(0, None, asset.value());
        return Box::new(AssetValue::new(
            asset.field_type(),
            asset.value_type_path(),
            value,
        ));
    }
    match value.reflect_ref() {
        ReflectRef::Struct(value) => {
            let mut new = DynamicStruct::default();
            new.set_represented_type(value.get_represented_type_info());
            for (index, (name, value)) in value.iter_fields().enumerate() {
                new.insert_boxed(name.to_owned(), field(index, Some(name), value));
            }
            Box::new(new)
        }
        ReflectRef::TupleStruct(value) => {
            let fields = value.iter_fields().enumerate();
            let fields = fields.map(|(index, value)| field(index, None, value));
            let mut new = fields.collect::<DynamicTupleStruct>();
            new.set_represented_type(value.get_represented_type_info());
            Box::new(new)
        }
        ReflectRef::Tuple(value) => {
            let fields = value.iter_fields().enumerate();
            let fields = fields.map(|(index, value)| field(index, None, value));
            let mut new = fields.collect::<DynamicTuple>();
            new.set_represented_type(value.get_represented_type_info());
            Box::new(new)
        }
        ReflectRef::List(value) => {
            let items = value.iter().enumerate();
            let items = items.map(|(index, value)| field(index, None, value));
            let mut new = items.collect::<DynamicList>();
            new.set_represented_type(value.get_represented_type_info());
            Box::new(new)
        }
        ReflectRef::Array(value) => {
            let items = value.iter().enumerate();
            let items = items.map(|(index, value)| field(index, None, value));
            let mut new = DynamicArray::new(items.collect());
            new.set_represented_type(value.get_represented_type_info());
            Box::new(new)
        }
        ReflectRef::Enum(value) => {
            let fields = value.iter_fields().enumerate();
            let variant = match value.variant_type() {
                VariantType::Unit => DynamicVariant::Unit,
                VariantType::Tuple => DynamicVariant::Tuple(
                    fields
                        .map(|(index, value)| field(index, None, value.value()))
                        .collect(),
                ),
                VariantType::Struct => {
                    let mut new = DynamicStruct::default();
                    for (index, value) in fields {
                        let name = value.name().unwrap_or_default();
                        new.insert_boxed(name.to_owned(), field(index, Some(name), value.value()));
                    }
                    DynamicVariant::Struct(new)
                }
            };
            let mut new = DynamicEnum::new(value.variant_name(), variant);
            new.set_represented_type(value.get_represented_type_info());
            Box::new(new)
        }
        _ => clone_opaque(value),
    }
}

/// An opaque value that cannot be cloned is not known in the clone.
fn clone_opaque(value: &dyn PartialReflect) -> Box<dyn PartialReflect> {
    match value.reflect_clone() {
        Ok(clone) => clone.into_partial_reflect(),
        Err(_) => Box::new(OpaqueJson(None)),
    }
}

/// Builds a value to start from for a type that may have no known default: zero, an empty text or
/// list, or the first variant. Fields with a default have that. Returns `None` for a type that has
/// no such value.
pub fn starting_dynamic(ty: TypeSchema<'_>) -> Option<Box<dyn PartialReflect>> {
    starting(ty, &mut Visited::default())
}

fn starting<'a>(ty: TypeSchema<'a>, visited: &mut Visited<'a>) -> Option<Box<dyn PartialReflect>> {
    if let Some(json) = ty.default_value() {
        return Some(from_json(json, ty, 0));
    }
    visited.enter(ty, |visited| starting_value(ty, visited))?
}

fn starting_value<'a>(
    ty: TypeSchema<'a>,
    visited: &mut Visited<'a>,
) -> Option<Box<dyn PartialReflect>> {
    match ty.kind() {
        _ if ty.is_asset_handle() => Some(Box::new(String::new())),
        SchemaKind::Value => [Value::from(0), Value::from(false), Value::from("")]
            .iter()
            .find_map(|json| leaf(json, ty.type_path())),
        SchemaKind::Struct => {
            let mut value = DynamicStruct::default();
            for (field, field_value) in starting_fields(ty.fields(), visited)? {
                value.insert_boxed(field.name.into_owned(), field_value);
            }
            Some(concrete_color(Box::new(value), ty))
        }
        SchemaKind::TupleStruct => {
            let fields = starting_fields(ty.fields(), visited)?;
            Some(Box::new(tuple_struct(fields.into_iter())))
        }
        SchemaKind::List => Some(Box::new(DynamicList::default())),
        SchemaKind::Array => {
            let before = visited.values;
            let item = starting(ty.items()?, visited)?;
            let length = ty.length()?;
            let size = (visited.values - before).max(1).checked_mul(length)?;
            visited.values = before
                .checked_add(size)
                .filter(|values| *values <= MAX_VALUES)?;
            let items = (0..length).map(|_| clone_dynamic(&*item));
            Some(Box::new(DynamicArray::new(items.collect())))
        }
        SchemaKind::Enum => ty.variants().find_map(|variant| {
            let fields = starting_fields(variant.fields(), visited)?;
            let value = DynamicEnum::new(variant.name, variant_value(variant, fields));
            Some(concrete_color(Box::new(value), ty))
        }),
        SchemaKind::Tuple | SchemaKind::Map | SchemaKind::Set => None,
    }
}

fn starting_fields<'a>(
    fields: impl Iterator<Item = SchemaField<'a>>,
    visited: &mut Visited<'a>,
) -> Option<Vec<(SchemaField<'a>, Box<dyn PartialReflect>)>> {
    fields
        .map(|field| {
            let value = starting(field.ty?, visited)?;
            Some((field, value))
        })
        .collect()
}

/// Turns a dynamic color into a value of its own type, and returns other values as they are.
pub fn concrete_color(
    value: Box<dyn PartialReflect>,
    ty: TypeSchema<'_>,
) -> Box<dyn PartialReflect> {
    macro_rules! color {
        ($($color:ty),*) => {
            $(if ty.type_path() == <$color as TypePath>::type_path() {
                return match <$color>::from_reflect(&*value) {
                    Some(color) => Box::new(color),
                    None => value,
                };
            })*
        };
    }
    color!(
        Color, Srgba, LinearRgba, Hsla, Hsva, Hwba, Laba, Lcha, Oklaba, Oklcha, Xyza, Okhsla,
        Okhsva, Okhwba
    );
    value
}

/// The id in a handle that points to no asset.
const EMPTY_HANDLE: &str = "97128bb1-2588-480b-bdc6-87b4adbec477";

/// The name that BSN and JSON have for an [`AssetValue`].
pub const ASSET_VALUE: &str = "asset_value";

/// The type path and the value in the JSON of an [`AssetValue`].
pub fn asset_value_json(json: &Value) -> Option<(&str, &Value)> {
    let held = json.as_object().filter(|object| object.len() == 1)?;
    let held = held.get(ASSET_VALUE)?.as_object()?;
    let (name, value) = held.iter().next().filter(|_| held.len() == 1)?;
    Some((name, value))
}

fn from_json(json: &Value, ty: TypeSchema<'_>, depth: usize) -> Box<dyn PartialReflect> {
    let opaque = || -> Box<dyn PartialReflect> { Box::new(OpaqueJson(Some(json.clone()))) };
    if depth >= MAX_DEPTH {
        return opaque();
    }
    let field_value = |field: &SchemaField<'_>, json: Option<&Value>| match (field.ty, json) {
        (Some(ty), Some(json)) => from_json(json, ty, depth + 1),
        (Some(ty), None) => unknown_dynamic(ty),
        (None, json) => Box::new(OpaqueJson(json.cloned())),
    };
    let item_values = || {
        let (items, ty) = (json.as_array()?, ty.items()?);
        Some(items.iter().map(move |item| from_json(item, ty, depth + 1)))
    };
    let is_empty_handle = || json.get("Uuid").and_then(Value::as_str) == Some(EMPTY_HANDLE);
    if ty.is_asset_handle() && (json.is_string() || json.is_null() || is_empty_handle()) {
        return Box::new(String::from(json.as_str().unwrap_or_default()));
    }
    if ty.is_asset_handle()
        && let Some((name, json)) = asset_value_json(json)
        && let Some(value_type) = ty.named(name)
    {
        let name = value_type.type_path();
        let value = from_json(json, value_type, depth + 1);
        return Box::new(AssetValue::new(None, name, value));
    }
    match ty.kind() {
        SchemaKind::Value => leaf(json, ty.type_path()).unwrap_or_else(opaque),
        SchemaKind::Struct => {
            if let Value::Array(items) = json {
                let fits = leaf_count(ty, &mut Visited::default()) == Some(items.len());
                return match fits {
                    true => from_leaves(&mut items.iter(), ty),
                    false => unknown_dynamic(ty),
                };
            }
            let mut value = DynamicStruct::default();
            for field in ty.fields() {
                let json = json.get(field.name.as_ref());
                let field_value = match json {
                    None if field.ty.is_some_and(|ty| ty.is_option()) && !ty.has_default() => {
                        Box::new(DynamicEnum::new("None", DynamicVariant::Unit))
                    }
                    json => field_value(&field, json),
                };
                value.insert_boxed(field.name.into_owned(), field_value);
            }
            concrete_color(Box::new(value), ty)
        }
        SchemaKind::TupleStruct if ty.is_newtype() => Box::new(
            ty.fields()
                .map(|field| field_value(&field, Some(json)))
                .collect::<DynamicTupleStruct>(),
        ),
        SchemaKind::TupleStruct => Box::new(tuple_struct(ty.fields().enumerate().map(
            |(position, field)| {
                let value = field_value(&field, json.get(position));
                (field, value)
            },
        ))),
        SchemaKind::Tuple => Box::new(
            ty.fields()
                .enumerate()
                .map(|(position, field)| field_value(&field, json.get(position)))
                .collect::<DynamicTuple>(),
        ),
        SchemaKind::List => match item_values() {
            Some(items) => Box::new(items.collect::<DynamicList>()),
            None => opaque(),
        },
        SchemaKind::Array => match item_values() {
            Some(items) => Box::new(DynamicArray::new(items.collect())),
            None => opaque(),
        },
        SchemaKind::Map | SchemaKind::Set => opaque(),
        SchemaKind::Enum => match enum_from_json(json, ty, depth) {
            Some(value) => concrete_color(Box::new(value), ty),
            None => opaque(),
        },
    }
}

fn enum_from_json(json: &Value, ty: TypeSchema<'_>, depth: usize) -> Option<DynamicEnum> {
    let (name, payload) = match json {
        Value::Null if ty.is_option() => ("None", None),
        _ if ty.is_option() => ("Some", Some(json)),
        Value::String(name) => (name.as_str(), None),
        Value::Object(object) if object.len() == 1 => {
            let (name, payload) = object.iter().next()?;
            (name.as_str(), Some(payload))
        }
        _ => return None,
    };
    let variant = ty.variants().find(|variant| variant.name == name)?;
    let fields: Vec<_> = variant.fields().collect();
    let is_single = fields.len() == 1;
    let fields = fields
        .into_iter()
        .enumerate()
        .map(|(position, field)| {
            let json = match variant.kind() {
                VariantType::Tuple if is_single => payload,
                VariantType::Tuple => payload.and_then(|payload| payload.get(position)),
                _ => payload.and_then(|payload| payload.get(field.name.as_ref())),
            };
            let value = match (field.ty, json) {
                (Some(ty), Some(json)) => from_json(json, ty, depth + 1),
                (Some(ty), None) => unknown_dynamic(ty),
                (None, json) => Box::new(OpaqueJson(json.cloned())),
            };
            (field, value)
        })
        .collect();
    Some(DynamicEnum::new(name, variant_value(variant, fields)))
}

fn unknown<'a>(ty: TypeSchema<'a>, visited: &mut Visited<'a>) -> Box<dyn PartialReflect> {
    let value = visited.enter(ty, |visited| {
        let mut fields = ty.fields().map(|field| {
            let value = match field.ty {
                Some(ty) => unknown(ty, visited),
                None => Box::new(OpaqueJson(None)),
            };
            (field, value)
        });
        let value: Box<dyn PartialReflect> = match ty.kind() {
            _ if ty.is_asset_handle() => Box::new(String::new()),
            SchemaKind::Struct => {
                let mut value = DynamicStruct::default();
                for (field, field_value) in fields {
                    value.insert_boxed(field.name.into_owned(), field_value);
                }
                Box::new(value)
            }
            SchemaKind::TupleStruct => Box::new(tuple_struct(&mut fields)),
            _ => Box::new(OpaqueJson(None)),
        };
        value
    });
    value.unwrap_or_else(|| Box::new(OpaqueJson(None)))
}

/// Puts the fields at their index, with an unknown value for each one that the schema leaves out.
pub fn tuple_struct<'a>(
    fields: impl Iterator<Item = (SchemaField<'a>, Box<dyn PartialReflect>)>,
) -> DynamicTupleStruct {
    let mut value = DynamicTupleStruct::default();
    for (field, field_value) in fields {
        for _ in value.field_len()..field.index.unwrap_or_default() {
            value.insert_boxed(Box::new(OpaqueJson(None)));
        }
        value.insert_boxed(field_value);
    }
    value
}

/// The number of values in a struct that is serialized as one flat array, such as a matrix.
fn leaf_count<'a>(ty: TypeSchema<'a>, visited: &mut Visited<'a>) -> Option<usize> {
    visited.enter(ty, |visited| match ty.kind() {
        SchemaKind::Value => Some(1),
        SchemaKind::Struct | SchemaKind::TupleStruct => ty
            .fields()
            .map(|field| leaf_count(field.ty?, visited))
            .sum(),
        _ => None,
    })?
}

fn from_leaves<'j>(
    leaves: &mut impl Iterator<Item = &'j Value>,
    ty: TypeSchema<'_>,
) -> Box<dyn PartialReflect> {
    match ty.kind() {
        SchemaKind::Struct => {
            let mut value = DynamicStruct::default();
            for field in ty.fields() {
                if let Some(ty) = field.ty {
                    value.insert_boxed(field.name.into_owned(), from_leaves(leaves, ty));
                }
            }
            Box::new(value)
        }
        SchemaKind::TupleStruct => Box::new(
            ty.fields()
                .filter_map(|field| Some(from_leaves(leaves, field.ty?)))
                .collect::<DynamicTupleStruct>(),
        ),
        _ => {
            let json = leaves.next();
            json.and_then(|json| leaf(json, ty.type_path()))
                .unwrap_or_else(|| Box::new(OpaqueJson(json.cloned())))
        }
    }
}

/// The value of a type that has a widget of its own in tools: a number, a string or a `bool`.
fn leaf(json: &Value, type_path: &str) -> Option<Box<dyn PartialReflect>> {
    macro_rules! integer {
        ($($integer:ty),*) => {
            $(if type_path == <$integer as TypePath>::type_path() {
                let number = match json.as_i64() {
                    Some(number) => <$integer>::try_from(number).ok(),
                    None => <$integer>::try_from(json.as_u64()?).ok(),
                };
                return Some(Box::new(number?));
            })*
        };
    }
    integer!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);
    if type_path == f32::type_path() {
        return Some(Box::new(json.as_f64()? as f32));
    }
    if type_path == f64::type_path() {
        return Some(Box::new(json.as_f64()?));
    }
    if type_path == bool::type_path() {
        return Some(Box::new(json.as_bool()?));
    }
    if type_path == String::type_path() {
        return Some(Box::new(String::from(json.as_str()?)));
    }
    if type_path == <Cow<'static, str>>::type_path() {
        return Some(Box::new(Cow::<'static, str>::Owned(json.as_str()?.into())));
    }
    if type_path == char::type_path() {
        let mut text = json.as_str()?.chars();
        return Some(Box::new(text.next().filter(|_| text.next().is_none())?));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schemas::{index::SchemaRegistry, json_schema::export_type, SchemaTypesMetadata};
    use bevy_ecs::component::Components;
    use bevy_math::{Mat4, Vec3};
    use bevy_platform::collections::HashMap;
    use bevy_reflect::{prelude::ReflectDefault, GetTypeRegistration, TypeRegistry};
    use core::time::Duration;

    #[derive(Reflect, Clone, Debug, PartialEq)]
    #[reflect(Default)]
    struct Everything {
        small: i8,
        lowest: i64,
        highest: u64,
        ratio: f32,
        letter: char,
        text: Cow<'static, str>,
        shape: Shape,
        some: Option<Shape>,
        none: Option<f32>,
        list: Vec<Meters>,
        array: [u8; 2],
        pair: (u8, String),
        place: Vec3,
        matrix: Mat4,
        color: Color,
        table: HashMap<String, u8>,
        wait: Duration,
    }

    #[derive(Reflect, Clone, Debug, PartialEq, Default)]
    #[reflect(Default)]
    enum Shape {
        #[default]
        Empty,
        Circle(f32),
        Line(f32, u8),
        Rect {
            width: f32,
            limit: Bound,
        },
    }

    #[derive(Reflect, Clone, Debug, PartialEq, Default)]
    #[reflect(Default)]
    struct Meters(f32);

    #[derive(Reflect, Clone, Debug, PartialEq)]
    struct Bound(f32);

    impl Default for Bound {
        fn default() -> Self {
            Self(1.0)
        }
    }

    impl Default for Everything {
        fn default() -> Self {
            Self {
                small: -3,
                lowest: i64::MIN,
                highest: u64::MAX,
                ratio: 0.1,
                letter: 'x',
                text: "a \"b\"".into(),
                shape: Shape::Line(0.3, 7),
                some: Some(Shape::Rect {
                    width: 2.0,
                    limit: Bound(4.0),
                }),
                none: None,
                list: vec![Meters(1.0), Meters(2.0)],
                array: [1, 2],
                pair: (1, "one".into()),
                place: Vec3::new(1.0, 2.0, 3.0),
                matrix: Mat4::from_translation(Vec3::X),
                color: Color::srgb(0.1, 0.2, 0.3),
                table: HashMap::from_iter([("a".into(), 1)]),
                wait: Duration::from_secs(1),
            }
        }
    }

    #[derive(Reflect)]
    struct NoDefault {
        size: f32,
        inner: Meters,
    }

    fn schemas<T: GetTypeRegistration>() -> SchemaRegistry {
        let mut registry = TypeRegistry::default();
        registry.register::<T>();
        SchemaRegistry::from_type_registry(
            &registry,
            &SchemaTypesMetadata::default(),
            &Components::default(),
        )
    }

    #[test]
    fn a_default_is_read_back_from_its_schema() {
        let schemas = schemas::<Everything>();
        let ty = schemas.get(Everything::type_path()).unwrap();
        let value = default_dynamic(ty);
        let ReflectRef::Struct(fields) = value.reflect_ref() else {
            panic!("a struct should be a struct");
        };
        for name in ["table", "wait"] {
            let field = fields.field(name).unwrap();
            let json = field.try_downcast_ref::<OpaqueJson>().unwrap();
            assert!(json.0.is_some(), "{name}");
        }
        let expected = Everything::default();
        let mut found = Everything {
            small: 0,
            lowest: 0,
            highest: 0,
            ratio: 0.0,
            letter: ' ',
            text: "".into(),
            shape: Shape::Empty,
            some: None,
            none: Some(1.0),
            list: Vec::new(),
            array: [0, 0],
            pair: (0, String::new()),
            place: Vec3::ZERO,
            matrix: Mat4::ZERO,
            color: Color::BLACK,
            ..expected.clone()
        };
        let mut known = DynamicStruct::default();
        for (name, field) in fields.iter_fields() {
            if !field.represents::<OpaqueJson>() {
                known.insert_boxed(name.to_string(), field.to_dynamic().unwrap());
            }
        }
        found.apply(&known);
        assert_eq!(found, expected);
        let clone = clone_dynamic(&*value);
        assert_eq!(clone.reflect_partial_eq(&*value), Some(true));
        assert!(clone
            .reflect_ref()
            .as_struct()
            .unwrap()
            .field("color")
            .unwrap()
            .represents::<Color>());
    }

    #[test]
    fn a_part_of_an_asset_value_is_replaced() {
        let asset = AssetValue::new(None, Bound::type_path(), Box::new(Bound(1.0)));
        let new = replace_dynamic(
            &asset,
            &[Access::TupleIndex(0), Access::TupleIndex(0)],
            &2.0f32,
        );
        let new = new.try_downcast_ref::<AssetValue>().unwrap();
        assert_eq!(new.value_type_path(), Bound::type_path());
        assert_eq!(new.value().reflect_partial_eq(&Bound(2.0)), Some(true));
    }

    #[test]
    fn unknown_defaults_are_empty() {
        let schemas = schemas::<NoDefault>();
        let ty = schemas.get(NoDefault::type_path()).unwrap();
        let value = default_dynamic(ty);
        let ReflectRef::Struct(fields) = value.reflect_ref() else {
            panic!("a struct should be a struct");
        };
        let size = fields.field("size").unwrap();
        assert_eq!(size.try_downcast_ref(), Some(&OpaqueJson(None)));
        assert!(matches!(
            fields.field("inner").unwrap().reflect_ref(),
            ReflectRef::TupleStruct(_)
        ));
    }

    fn schema(name: &str, kind: SchemaKind, fields: &[(&str, &str)]) -> (String, Value) {
        let property = |index: usize, ty: &str| {
            let reference = format!("#/{ty}");
            serde_json::json!({ "$ref": reference, "fieldIndex": index })
        };
        let named = fields.iter().enumerate();
        let named = named.map(|(index, (name, ty))| (name.to_string(), property(index, ty)));
        let schema = serde_json::json!({
            "shortPath": name,
            "typePath": name,
            "kind": kind,
            "properties": named.collect::<serde_json::Map<_, _>>(),
        });
        (name.to_owned(), schema)
    }

    fn registry(schemas: impl IntoIterator<Item = (String, Value)>) -> SchemaRegistry {
        let schemas = schemas.into_iter();
        SchemaRegistry::from_schemas(
            schemas.map(|(name, schema)| (name, serde_json::from_value(schema).unwrap())),
        )
    }

    #[test]
    fn a_type_that_contains_itself_is_cut_off() {
        let schemas = registry([
            schema(
                "Wide",
                SchemaKind::Struct,
                &[("a", "Wide"), ("b", "Wide"), ("c", "f32")],
            ),
            schema("f32", SchemaKind::Value, &[]),
        ]);
        let ty = schemas.get("Wide").unwrap();
        let value = default_dynamic(ty);
        let fields = value.reflect_ref().as_struct().unwrap();
        for (_, field) in fields.iter_fields() {
            assert_eq!(field.try_downcast_ref(), Some(&OpaqueJson(None)));
        }
        assert!(starting_dynamic(ty).is_none());
        let flat = json_to_dynamic(&serde_json::json!([1.0, 2.0]), ty);
        assert_eq!(flat.reflect_partial_eq(&*value), Some(true));
    }

    #[test]
    fn a_type_with_too_many_parts_is_cut_off() {
        let name = |level: usize| format!("Level{level}");
        let schemas = registry((0..60).map(|level| {
            let next = name(level + 1);
            schema(
                &name(level),
                SchemaKind::Struct,
                &[("a", &next), ("b", &next)],
            )
        }));
        let ty = schemas.get("Level0").unwrap();
        assert!(default_dynamic(ty).reflect_ref().as_struct().is_ok());
        assert!(starting_dynamic(ty).is_none());

        let mut array = schema("Array", SchemaKind::Array, &[]);
        array.1["items"] = serde_json::json!({ "$ref": "#/f32" });
        array.1["maxItems"] = Value::from(u64::MAX);
        let schemas = registry([array, schema("f32", SchemaKind::Value, &[])]);
        assert!(starting_dynamic(schemas.get("Array").unwrap()).is_none());
    }

    #[test]
    fn a_field_index_that_is_too_large_is_ignored() {
        let mut pair = schema("Pair", SchemaKind::TupleStruct, &[]);
        pair.1["prefixItems"] = serde_json::json!([
            { "$ref": "#/f32", "fieldIndex": 0 },
            { "$ref": "#/f32", "fieldIndex": 3_000_000_000_u64 },
        ]);
        let schemas = registry([pair, schema("f32", SchemaKind::Value, &[])]);
        let value = default_dynamic(schemas.get("Pair").unwrap());
        assert_eq!(
            value.reflect_ref().as_tuple_struct().unwrap().field_len(),
            2
        );
    }

    /// Replaces the value at `position`, counting each value in `value` in order.
    fn replace_nth(value: &mut Value, position: &mut usize, new: &Value) {
        if *position == 0 {
            *value = new.clone();
        }
        *position = position.wrapping_sub(1);
        match value {
            Value::Object(fields) => {
                for field in fields.values_mut() {
                    replace_nth(field, position, new);
                }
            }
            Value::Array(items) => {
                for item in items {
                    replace_nth(item, position, new);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn a_description_with_any_mistake_can_be_used() {
        let mut types = TypeRegistry::default();
        types.register::<Everything>();
        let (metadata, components) = (SchemaTypesMetadata::default(), Components::default());
        let schemas = types.iter().map(|ty| {
            let (path, schema) = export_type(ty, &metadata, &components, &types);
            (path, serde_json::to_value(schema).unwrap())
        });
        let schemas = schemas.collect::<Vec<_>>();
        let mistakes = serde_json::json!([
            null, -1, 0, 3, 1.5, "x", false, [], {}, { "$ref": "#/$defs/nothing" },
            "Struct", "TupleStruct", "Enum", "Tuple", "List", "Array", "Value"
        ]);
        let mut count = 0;
        for (index, (_, schema)) in schemas.iter().enumerate() {
            for (number, mistake) in mistakes.as_array().unwrap().iter().enumerate() {
                for position in (number..200).step_by(31) {
                    let mut broken = schema.clone();
                    replace_nth(&mut broken, &mut position.clone(), mistake);
                    if broken == *schema {
                        break;
                    }
                    let read = schemas.iter().enumerate().map(|(other, (path, schema))| {
                        let schema = if other == index { &broken } else { schema };
                        Some((
                            path.to_string(),
                            serde_json::from_value(schema.clone()).ok()?,
                        ))
                    });
                    let Some(read) = read.collect::<Option<Vec<_>>>() else {
                        continue;
                    };
                    count += 1;
                    let schemas = SchemaRegistry::from_schemas(read);
                    for ty in schemas.iter() {
                        default_dynamic(ty);
                        unknown_dynamic(ty);
                        starting_dynamic(ty);
                    }
                }
            }
        }
        assert!(count > 100, "{count}");
    }

    #[test]
    fn a_part_can_be_replaced_by_another_type() {
        let schemas = schemas::<NoDefault>();
        let ty = schemas.get(NoDefault::type_path()).unwrap();
        let value = default_dynamic(ty);
        let path = |path| [Access::Field(Cow::Borrowed(path)), Access::TupleIndex(0)];
        let new = replace_dynamic(&*value, &path("size")[..1], &2.0f32);
        let new = replace_dynamic(&*new, &path("inner"), &3.0f32);
        let mut found = NoDefault {
            size: 0.0,
            inner: Meters(0.0),
        };
        found.apply(&*new);
        assert_eq!((found.size, found.inner), (2.0, Meters(3.0)));

        found = NoDefault {
            size: 1.0,
            inner: Meters(1.0),
        };
        found.apply(&*starting_dynamic(ty).unwrap());
        assert_eq!((found.size, found.inner), (0.0, Meters(0.0)));
    }

    #[test]
    fn a_variant_needs_the_defaults_of_its_fields() {
        let schemas = schemas::<Shape>();
        let ty = schemas.get(Shape::type_path()).unwrap();
        let built = |name| {
            let variant = ty.variants().find(|variant| variant.name == name).unwrap();
            default_variant(variant).is_some()
        };
        assert!(built("Empty"));
        assert!(built("Circle"));
        assert!(built("Line"));
        assert!(!built("Rect"));
    }

    #[cfg(feature = "bevy_asset")]
    #[test]
    fn the_default_of_a_handle_is_an_empty_path() {
        #[derive(bevy_asset::Asset, Reflect)]
        struct Sound;

        #[derive(Reflect, Default)]
        #[reflect(Default)]
        struct Bell {
            sound: bevy_asset::Handle<Sound>,
        }

        let mut registry = TypeRegistry::default();
        registry.register::<Bell>();
        registry.register_type_data::<bevy_asset::Handle<Sound>, bevy_asset::ReflectHandle>();
        let schemas = SchemaRegistry::from_type_registry(
            &registry,
            &SchemaTypesMetadata::default(),
            &Components::default(),
        );
        let bell = default_dynamic(schemas.get(Bell::type_path()).unwrap());
        let ReflectRef::Struct(bell) = bell.reflect_ref() else {
            panic!("{bell:?}");
        };
        let sound = bell.field("sound").unwrap();
        assert_eq!(sound.try_downcast_ref::<String>(), Some(&String::new()));
    }
}
