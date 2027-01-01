use alloc::{
    borrow::Cow,
    string::{String, ToString},
    vec::Vec,
};
use bevy_asset::{AssetPath, ReflectHandle};
use bevy_bsn::types::{
    Bsn, BsnEntry, BsnFields, BsnNamedField, BsnRoot, BsnType, BsnValue, Commented, Comments, Path,
};
use bevy_ecs::entity::Entity;
use bevy_reflect::{
    enums::{Enum, VariantType},
    prelude::ReflectDefault,
    Access, PartialReflect, ReflectRef, TypeInfo, TypeRegistry,
};
use bevy_remote::schemas::{
    asset_value::AssetValue,
    dynamic::{default_dynamic, ASSET_VALUE},
    index::{SchemaField, TypeSchema},
};
use thiserror::Error;

use crate::{described::type_name_of, edit::is_same, SceneTypes};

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
    ValueType::Own(registry, None).write(value)
}

/// What an access of a path leads to.
pub(crate) fn child<'v>(
    value: Option<&'v dyn PartialReflect>,
    access: &Access,
) -> Option<&'v dyn PartialReflect> {
    match (value?.reflect_ref(), access) {
        (ReflectRef::Struct(value), Access::Field(name)) => value.field(name),
        (ReflectRef::Struct(value), Access::FieldIndex(index)) => value.field_at(*index),
        (ReflectRef::TupleStruct(value), Access::TupleIndex(index)) => value.field(*index),
        (ReflectRef::Enum(value), Access::Field(name)) => value.field(name),
        (ReflectRef::Enum(value), Access::TupleIndex(index)) => value.field_at(*index),
        (ReflectRef::List(value), Access::ListIndex(index)) => value.get(*index),
        (ReflectRef::Array(value), Access::ListIndex(index)) => value.get(*index),
        _ => None,
    }
}

/// What is known about the type of a value that is written.
#[derive(Clone, Copy)]
pub(crate) enum ValueType<'a> {
    /// The type is one of the app, so the value knows it.
    Own(&'a TypeRegistry, Option<&'a SceneTypes>),
    /// The type is only described, or not even that.
    Described(Option<TypeSchema<'a>>),
}

impl<'a> ValueType<'a> {
    /// The name the type is written with inside of a component.
    pub fn name(self, value: &dyn PartialReflect) -> Option<Path> {
        match self {
            Self::Own(..) => type_name(value),
            Self::Described(ty) => type_name_of(ty?),
        }
    }

    /// The shortest path that only the type of the value in `asset` has.
    fn asset_path(self, asset: &AssetValue) -> Option<Path> {
        let type_path = asset.value_type_path();
        let short_path = match self {
            Self::Own(registry, types) => {
                let short_path = registry
                    .get_with_type_path(type_path)?
                    .type_info()
                    .type_path_table()
                    .short_path();
                let handle = asset
                    .field_type()
                    .and_then(|field| registry.get_type_data::<ReflectHandle>(field));
                let is_own = registry
                    .get_with_short_type_path(short_path)
                    .or_else(|| handle?.find_source(registry, short_path))
                    .is_some_and(|ty| ty.type_info().type_path() == type_path);
                let mut others = types.into_iter().flat_map(|types| types.named(short_path));
                let is_known = |other: &String| registry.get_with_type_path(other).is_some();
                (is_own && others.all(is_known)).then_some(short_path)
            }
            Self::Described(ty) => {
                let ty = ty?.other(type_path)?;
                ty.has_own_short_path().then(|| ty.short_path())
            }
        };
        short_path.unwrap_or(type_path).parse().ok()
    }

    /// The text of an asset. With `only_changes`, fields of the value that have their default are left out.
    pub fn write_asset(
        self,
        asset: &AssetValue,
        only_changes: bool,
    ) -> Result<BsnValue, UnwritableValue> {
        let unwritable = || UnwritableValue {
            type_path: asset.value_type_path().to_string(),
        };
        let value = asset.value();
        let ty = self.field(asset, 0);
        let default = match ty {
            _ if !only_changes => None,
            Self::Own(registry, _) => registry
                .get_with_type_path(asset.value_type_path())
                .and_then(|ty| {
                    Some(
                        ty.data::<ReflectDefault>()?
                            .default()
                            .into_partial_reflect(),
                    )
                }),
            Self::Described(ty) => ty.filter(TypeSchema::has_default).map(default_dynamic),
        };
        let mut written = match (
            value.reflect_ref(),
            default.as_deref().map(|it| it.reflect_ref()),
        ) {
            (ReflectRef::Struct(new), Some(ReflectRef::Struct(old))) => {
                let mut fields = Vec::new();
                for (index, (name, field)) in new.iter_fields().enumerate() {
                    if old.field(name).is_some_and(|old| is_same(old, field)) {
                        continue;
                    }
                    let field = ty.field(value, index).write(field)?;
                    fields.push(BsnNamedField::new(name, field).into());
                }
                let fields = match fields.is_empty() {
                    true => BsnFields::Unit,
                    false => BsnFields::NamedFields(fields),
                };
                BsnValue::Type(BsnType::new(Path::from([ASSET_VALUE]), fields))
            }
            _ => ty.write(value)?,
        };
        if let BsnValue::Type(patch) = &mut written {
            let mut path = self.asset_path(asset).ok_or_else(unwritable)?;
            if let ReflectRef::Enum(_) = value.reflect_ref() {
                path.segments.extend(patch.path.segments.pop());
            }
            patch.path = path;
        }
        let arguments = BsnFields::UnnamedFields(alloc::vec![written.into()]);
        Ok(BsnValue::Type(BsnType::new([ASSET_VALUE], arguments)))
    }

    pub fn is_option(self, value: &dyn PartialReflect) -> bool {
        match self {
            Self::Own(..) => is_option(value.get_represented_type_info()),
            Self::Described(ty) => ty.is_some_and(|ty| ty.is_option()),
        }
    }

    /// The type of a field of `value`, which has this type.
    pub fn field(self, value: &dyn PartialReflect, index: usize) -> Self {
        let Self::Described(ty) = self else {
            return self;
        };
        if let Some(asset) = value.try_downcast_ref::<AssetValue>() {
            return Self::Described(ty.and_then(|ty| ty.other(asset.value_type_path())));
        }
        let named = |fields: &mut dyn Iterator<Item = SchemaField<'a>>, name: Option<&str>| {
            let mut fields = fields.enumerate();
            let is_field = |(position, field): &(usize, SchemaField<'a>)| match name {
                Some(name) => field.name == name,
                None => field.index.unwrap_or(*position) == index,
            };
            fields.find(is_field)?.1.ty
        };
        Self::Described(ty.and_then(|ty| match value.reflect_ref() {
            ReflectRef::Struct(value) => named(&mut ty.fields(), value.name_at(index)),
            ReflectRef::Enum(value) => {
                let mut variants = ty.variants();
                let variant = variants.find(|variant| variant.name == value.variant_name())?;
                named(&mut variant.fields(), value.name_at(index))
            }
            _ => named(&mut ty.fields(), None),
        }))
    }

    /// The type of what is at `path` in `value`, which has this type.
    pub fn at(self, value: &dyn PartialReflect, path: &[Access]) -> Self {
        let Some((access, path)) = path.split_first() else {
            return self;
        };
        let index = match (value.reflect_ref(), access) {
            (ReflectRef::Struct(value), Access::Field(name)) => value.index_of_name(name),
            (ReflectRef::Enum(value), Access::Field(name)) => value.index_of(name),
            (_, Access::FieldIndex(index) | Access::TupleIndex(index)) => Some(*index),
            _ => None,
        };
        let ty = match index {
            Some(index) => self.field(value, index),
            None => self.item(),
        };
        match child(Some(value), access) {
            Some(value) => ty.at(value, path),
            None => ty,
        }
    }

    /// The type of the items of a list or an array of this type.
    pub fn item(self) -> Self {
        match self {
            Self::Own(..) => self,
            Self::Described(ty) => Self::Described(ty.and_then(|ty| ty.items())),
        }
    }

    pub fn unwritable(self, value: &dyn PartialReflect) -> UnwritableValue {
        let type_path = match self {
            Self::Described(Some(ty)) => ty.type_path(),
            _ => value.reflect_type_path(),
        };
        UnwritableValue {
            type_path: type_path.to_string(),
        }
    }

    /// Turns a value of this type into BSN. All fields are written.
    pub fn write(self, value: &dyn PartialReflect) -> Result<BsnValue, UnwritableValue> {
        let unwritable = || self.unwritable(value);
        if let Some(literal) = literal(value) {
            return literal.ok_or_else(unwritable);
        }
        if let Some(asset) = value.try_downcast_ref::<AssetValue>() {
            return self.write_asset(asset, false);
        }
        if let Self::Own(registry, _) = self
            && let Some(path) = handle_path(value, registry)
        {
            return path.map(BsnValue::String).ok_or_else(unwritable);
        }
        let named = |fields| {
            let path = self.name(value).ok_or_else(unwritable)?;
            Ok(BsnValue::Type(BsnType::new(path, fields)))
        };
        match value.reflect_ref() {
            ReflectRef::Struct(fields) => named(self.write_named(value, fields.iter_fields())?),
            ReflectRef::TupleStruct(fields) => {
                named(self.write_unnamed(value, fields.iter_fields())?)
            }
            ReflectRef::Enum(fields) => {
                let variant = fields.variant_name().to_string();
                let path = if self.is_option(value) {
                    Path::from([variant])
                } else {
                    let mut path = self.name(value).ok_or_else(unwritable)?;
                    path.segments.push(variant.into());
                    path
                };
                Ok(BsnValue::Type(BsnType::new(
                    path,
                    self.write_variant(fields)?,
                )))
            }
            ReflectRef::List(items) => self.write_items(items.iter()),
            ReflectRef::Array(items) => self.write_items(items.iter()),
            _ => Err(unwritable()),
        }
    }

    /// The fields of the variant that `value` of this type has.
    pub fn write_variant(self, value: &dyn Enum) -> Result<BsnFields, UnwritableValue> {
        let whole = value.as_partial_reflect();
        let fields = value.iter_fields();
        match value.variant_type() {
            VariantType::Struct => {
                let fields = fields.filter_map(|field| Some((field.name()?, field.value())));
                self.write_named(whole, fields)
            }
            VariantType::Tuple => self.write_unnamed(whole, fields.map(|field| field.value())),
            VariantType::Unit => Ok(BsnFields::Unit),
        }
    }

    fn write_named<'v>(
        self,
        value: &dyn PartialReflect,
        fields: impl Iterator<Item = (&'v str, &'v dyn PartialReflect)>,
    ) -> Result<BsnFields, UnwritableValue> {
        let fields = fields
            .enumerate()
            .map(|(index, (name, field))| {
                let field = self.field(value, index).write(field)?;
                Ok(BsnNamedField::new(name, field).into())
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(match fields.is_empty() {
            true => BsnFields::Unit,
            false => BsnFields::NamedFields(fields),
        })
    }

    fn write_unnamed<'v>(
        self,
        value: &dyn PartialReflect,
        fields: impl Iterator<Item = &'v dyn PartialReflect>,
    ) -> Result<BsnFields, UnwritableValue> {
        let fields = fields
            .enumerate()
            .map(|(index, field)| Ok(self.field(value, index).write(field)?.into()))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(match fields.is_empty() {
            true => BsnFields::Unit,
            false => BsnFields::UnnamedFields(fields),
        })
    }

    fn write_items<'v>(
        self,
        items: impl Iterator<Item = &'v dyn PartialReflect>,
    ) -> Result<BsnValue, UnwritableValue> {
        items
            .map(|item| Ok(self.item().write(item)?.into()))
            .collect::<Result<_, _>>()
            .map(BsnValue::List)
    }
}

/// Why a value of a type of the app cannot be written in a scene. A struct can be written if some of
/// its fields cannot.
pub(crate) fn unwritable_value_reason(
    value: &dyn PartialReflect,
    registry: &TypeRegistry,
) -> Option<String> {
    if literal(value).is_some()
        || value.try_downcast_ref::<AssetValue>().is_some()
        || handle_path(value, registry).is_some()
    {
        return None;
    }
    match value.reflect_ref() {
        ReflectRef::Map(_) => Some("A map cannot be written in a scene".to_string()),
        ReflectRef::Set(_) => Some("A set cannot be written in a scene".to_string()),
        ReflectRef::Tuple(_) => Some("A tuple cannot be written in a scene".to_string()),
        ReflectRef::Struct(_) | ReflectRef::TupleStruct(_) if type_name(value).is_none() => {
            Some("The type has a parameter that cannot be written in a scene".to_string())
        }
        ReflectRef::Opaque(_) if value.try_downcast_ref::<Entity>().is_some() => {
            Some("A reference to an entity cannot be written in a scene".to_string())
        }
        ReflectRef::Opaque(_) => {
            let table = value.get_represented_type_info()?.type_path_table();
            let name = table.short_path();
            Some(alloc::format!("A `{name}` cannot be written in a scene"))
        }
        _ => None,
    }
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

pub(crate) fn is_handle_template(value: &dyn PartialReflect) -> bool {
    value.get_represented_type_info().is_some_and(|info| {
        let table = info.type_path_table();
        table.crate_name() == Some("bevy_asset") && table.ident() == Some("HandleTemplate")
    })
}

/// Returns `Some(None)` for a handle of an asset without a path.
fn handle_path(value: &dyn PartialReflect, registry: &TypeRegistry) -> Option<Option<String>> {
    if let ReflectRef::Enum(template) = value.reflect_ref()
        && is_handle_template(value)
    {
        let held = template.field_at(0)?;
        let path = held.try_downcast_ref::<AssetPath<'static>>();
        let path = path.map(ToString::to_string);
        return Some(path.or_else(|| handle_path(held, registry).flatten()));
    }
    let value = value.try_as_reflect()?.as_any();
    let handle = registry
        .get_type_data::<ReflectHandle>(value.type_id())?
        .downcast_handle_untyped(value)?;
    Some(handle.path().map(ToString::to_string))
}

/// The name a type is written with inside a component. A type with parameters that are not named types has none.
fn type_name(value: &dyn PartialReflect) -> Option<Path> {
    let table = value.get_represented_type_info()?.type_path_table();
    if table.path().contains('<') {
        return table.short_path().parse().ok();
    }
    Some(Path::from([table.ident().unwrap_or(table.short_path())]))
}

fn is_option(info: Option<&TypeInfo>) -> bool {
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
