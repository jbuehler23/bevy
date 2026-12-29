use alloc::{
    borrow::Cow,
    string::{String, ToString},
    vec::Vec,
};
use bevy_asset::ReflectHandle;
use bevy_bsn::types::{
    Bsn, BsnEntry, BsnFields, BsnNamedField, BsnRoot, BsnType, BsnValue, Commented, Comments, Path,
};
use bevy_reflect::{
    enums::{Enum, VariantType},
    PartialReflect, ReflectRef, TypeInfo, TypeRegistry,
};
use thiserror::Error;

/// A value that BSN has no text for, such as a map, a tuple or a reference to an entity.
#[derive(Error, Clone, Debug, PartialEq, Eq)]
#[error("A value of the type `{type_path}` cannot be written in a scene")]
pub struct UnwritableValue {
    /// The type of the value.
    pub type_path: String,
}

/// Turns a reflected value into BSN. All fields are written.
pub fn value_to_bsn(
    value: &dyn PartialReflect,
    registry: &TypeRegistry,
) -> Result<BsnValue, UnwritableValue> {
    let unwritable = || UnwritableValue {
        type_path: value.reflect_type_path().to_string(),
    };
    if let Some(literal) = literal(value) {
        return literal.ok_or_else(unwritable);
    }
    if let Some(path) = handle_path(value, registry) {
        return path.map(BsnValue::String).ok_or_else(unwritable);
    }
    let named = |fields| {
        let path = type_name(value).ok_or_else(unwritable)?;
        Ok(BsnValue::Type(BsnType::new([path], fields)))
    };
    match value.reflect_ref() {
        ReflectRef::Struct(fields) => named(named_fields(fields.iter_fields(), registry)?),
        ReflectRef::TupleStruct(fields) => named(unnamed_fields(fields.iter_fields(), registry)?),
        ReflectRef::Enum(fields) => {
            let variant = fields.variant_name().to_string();
            let path = if is_option(value.get_represented_type_info()) {
                Path::from([variant])
            } else {
                Path::from([type_name(value).ok_or_else(unwritable)?, variant])
            };
            Ok(BsnValue::Type(BsnType::new(
                path,
                variant_fields(fields, registry)?,
            )))
        }
        ReflectRef::List(items) => list(items.iter(), registry),
        ReflectRef::Array(items) => list(items.iter(), registry),
        _ => Err(unwritable()),
    }
}

pub(crate) fn variant_fields(
    value: &dyn Enum,
    registry: &TypeRegistry,
) -> Result<BsnFields, UnwritableValue> {
    match value.variant_type() {
        VariantType::Struct => named_fields(
            value
                .iter_fields()
                .filter_map(|field| Some((field.name()?, field.value()))),
            registry,
        ),
        VariantType::Tuple => {
            unnamed_fields(value.iter_fields().map(|field| field.value()), registry)
        }
        VariantType::Unit => Ok(BsnFields::Unit),
    }
}

fn named_fields<'a>(
    fields: impl Iterator<Item = (&'a str, &'a dyn PartialReflect)>,
    registry: &TypeRegistry,
) -> Result<BsnFields, UnwritableValue> {
    let fields = fields
        .map(|(name, field)| Ok(BsnNamedField::new(name, value_to_bsn(field, registry)?).into()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(match fields.is_empty() {
        true => BsnFields::Unit,
        false => BsnFields::NamedFields(fields),
    })
}

fn unnamed_fields<'a>(
    fields: impl Iterator<Item = &'a dyn PartialReflect>,
    registry: &TypeRegistry,
) -> Result<BsnFields, UnwritableValue> {
    let fields = fields
        .map(|field| Ok(value_to_bsn(field, registry)?.into()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(match fields.is_empty() {
        true => BsnFields::Unit,
        false => BsnFields::UnnamedFields(fields),
    })
}

fn list<'a>(
    items: impl Iterator<Item = &'a dyn PartialReflect>,
    registry: &TypeRegistry,
) -> Result<BsnValue, UnwritableValue> {
    items
        .map(|item| Ok(value_to_bsn(item, registry)?.into()))
        .collect::<Result<_, _>>()
        .map(BsnValue::List)
}

/// Returns `Some(None)` for a number that BSN has no text for.
fn literal(value: &dyn PartialReflect) -> Option<Option<BsnValue>> {
    macro_rules! int {
        ($($int:ty),*) => {
            $(if let Some(number) = value.try_downcast_ref::<$int>() {
                return Some(i128::try_from(*number).ok().map(BsnValue::Int));
            })*
        };
    }
    int!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);
    if let Some(number) = value.try_downcast_ref::<f32>() {
        let number = number.to_string().parse::<f64>().ok();
        return Some(
            number
                .filter(|number| number.is_finite())
                .map(BsnValue::Float),
        );
    }
    if let Some(number) = value.try_downcast_ref::<f64>() {
        return Some(number.is_finite().then_some(BsnValue::Float(*number)));
    }
    if let Some(value) = value.try_downcast_ref::<bool>() {
        return Some(Some(BsnValue::Bool(*value)));
    }
    let text = value
        .try_downcast_ref::<String>()
        .cloned()
        .or_else(|| Some(value.try_downcast_ref::<Cow<'static, str>>()?.to_string()));
    text.map(|text| Some(BsnValue::String(text)))
}

/// Returns `Some(None)` for a handle of an asset without a path.
fn handle_path(value: &dyn PartialReflect, registry: &TypeRegistry) -> Option<Option<String>> {
    let value = value.try_as_reflect()?.as_any();
    let handle = registry
        .get_type_data::<ReflectHandle>(value.type_id())?
        .downcast_handle_untyped(value)?;
    Some(handle.path().map(ToString::to_string))
}

/// The name a type is written with inside a component. A type with parameters has none.
pub(crate) fn type_name(value: &dyn PartialReflect) -> Option<String> {
    let table = value.get_represented_type_info()?.type_path_table();
    (!table.path().contains('<')).then(|| table.ident().unwrap_or(table.short_path()).to_string())
}

pub(crate) fn is_option(info: Option<&TypeInfo>) -> bool {
    info.is_some_and(|info| {
        let table = info.type_path_table();
        table.crate_name() == Some("core") && table.ident() == Some("Option")
    })
}

/// Prints a value on one line, without its comments.
pub fn value_text(value: &BsnValue) -> String {
    let mut value = value.clone();
    remove_comments(&mut value);
    let wrapped = BsnType::new(["V"], BsnFields::UnnamedFields(alloc::vec![value.into()]));
    let entry = BsnEntry::FromTemplatePatch(wrapped);
    let bsn = Bsn {
        entries: alloc::vec![entry.into()],
    };
    let Ok(text) = BsnRoot(bsn.into()).to_text() else {
        return String::new();
    };
    let lines = text.lines().map(str::trim).collect::<Vec<_>>();
    let text = match lines.as_slice() {
        [line] => line.to_string(),
        lines => lines.join(" "),
    };
    text.strip_prefix("V(")
        .and_then(|text| text.strip_suffix(')'))
        .map(|text| text.trim().trim_end_matches(',').to_string())
        .unwrap_or(text)
}

fn remove_comments(value: &mut BsnValue) {
    match value {
        BsnValue::Type(value) => match &mut value.fields {
            BsnFields::NamedFields(fields) => {
                for field in fields {
                    field.comments = Comments::default();
                    remove_comments(&mut field.value);
                }
            }
            BsnFields::UnnamedFields(items) => remove_item_comments(items),
            BsnFields::Unit => {}
        },
        BsnValue::List(items) => remove_item_comments(items),
        _ => {}
    }
}

fn remove_item_comments(items: &mut [Commented<BsnValue>]) {
    for item in items {
        item.comments = Comments::default();
        remove_comments(item);
    }
}
