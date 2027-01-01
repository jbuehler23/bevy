//! What the details panel knows about the type of a value.

use core::any::TypeId;

use alloc::{
    borrow::Cow,
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_annotations::ValueRange;
use bevy_asset::AssetServer;
use bevy_reflect::{
    enums::{DynamicEnum, VariantInfo, VariantType},
    prelude::ReflectDefault,
    tuple::DynamicTuple,
    NamedField, PartialReflect, ReflectRef, Type, TypeInfo, TypeRegistry, UnnamedField,
};
use bevy_remote::schemas::{
    asset_value::AssetValue,
    dynamic::{default_variant, starting_dynamic},
    index::{SchemaField, TypeSchema},
    json_schema::{SchemaAnnotations, SchemaKind},
};
use bevy_utils::prelude::ShortName;

use super::{
    annotations::{annotations_of, FieldAnnotations},
    asset::{handle_at, HANDLE_TEMPLATE_PREFIX},
    edit::{default_fields, has_defaults},
    FieldValue, MAX_DEPTH,
};

/// The type of a value: one of the app, which the value knows, or one that is only described.
#[derive(Clone, Copy)]
pub(crate) enum FieldType<'a> {
    Reflected(&'a TypeRegistry),
    /// `None` for a type that the description does not have.
    Described(Option<TypeSchema<'a>>),
}

impl<'a> FieldType<'a> {
    /// The annotations a field inherits from its type, which are those of the type except its
    /// display name.
    pub fn annotations(self, value: &dyn PartialReflect) -> FieldAnnotations {
        match self {
            Self::Reflected(_) => {
                FieldAnnotations::of_field_type(value.get_represented_type_info())
            }
            Self::Described(ty) => FieldAnnotations {
                display_name: None,
                ..ty.map(FieldAnnotations::of_schema).unwrap_or_default()
            },
        }
    }

    /// The type of the field at `index` of `value`, which has this type, and the annotations of the
    /// field.
    pub fn field(self, value: &dyn PartialReflect, index: usize) -> (Self, FieldAnnotations) {
        if let Some(asset) = value.try_downcast_ref::<AssetValue>() {
            return (self.of_asset_value(asset), FieldAnnotations::default());
        }
        match self {
            Self::Reflected(_) => (self, reflected_annotations(value, index)),
            Self::Described(ty) => {
                let field = ty.and_then(|ty| described_field(ty, value, index));
                let annotations = field.as_ref().and_then(|field| field.annotations.clone());
                (
                    Self::Described(field.and_then(|field| field.ty)),
                    annotations.map(FieldAnnotations::from).unwrap_or_default(),
                )
            }
        }
    }

    /// The type of the value in `asset`, which is in place of a field of this type.
    fn of_asset_value(self, asset: &AssetValue) -> Self {
        match self {
            Self::Reflected(_) => self,
            Self::Described(ty) => {
                Self::Described(ty.and_then(|ty| ty.other(asset.value_type_path())))
            }
        }
    }

    /// The type of the items of a list, array or set of this type, or of the values of a map.
    pub fn item(self) -> Self {
        let item = |ty: TypeSchema<'a>| match ty.kind() {
            SchemaKind::Map => ty.key_value().map(|(_, value)| value),
            _ => ty.items(),
        };
        match self {
            Self::Reflected(_) => self,
            Self::Described(ty) => Self::Described(ty.and_then(item)),
        }
    }

    /// The default of the items of the list `value`, or of the values of a map.
    pub fn default_item(self, value: &dyn PartialReflect) -> Option<Box<dyn PartialReflect>> {
        match self {
            Self::Reflected(registry) => {
                let default = registry.get_type_data::<ReflectDefault>(item_type(value)?.id())?;
                Some(default.default().into_partial_reflect())
            }
            Self::Described(ty) => starting_dynamic(ty?.items().filter(|ty| has_default(*ty))?),
        }
    }

    /// Why [`Self::default_item`] has nothing for `value`.
    pub fn no_default_item(self, value: &dyn PartialReflect) -> Option<String> {
        let (name, has_default) = match self {
            Self::Reflected(registry) => {
                let ty = item_type(value);
                let has_default =
                    |ty: &Type| registry.get_type_data::<ReflectDefault>(ty.id()).is_some();
                (
                    ty.map(|ty| ShortName(ty.path()).to_string()),
                    ty.is_some_and(|ty| has_default(&ty)),
                )
            }
            Self::Described(ty) => {
                let ty = ty.and_then(|ty| ty.items());
                (
                    ty.map(|ty| ty.short_path().to_string()),
                    ty.is_some_and(has_default),
                )
            }
        };
        (!has_default).then(|| match name {
            Some(name) => format!("{name} has no default"),
            None => "The type of the items is not known".to_string(),
        })
    }

    pub fn is_option(self, value: &dyn PartialReflect) -> bool {
        match self {
            Self::Reflected(_) => value
                .get_represented_type_info()
                .is_some_and(|info| info.type_path().starts_with(OPTION_PREFIX)),
            Self::Described(ty) => ty.is_some_and(|ty| ty.is_option()),
        }
    }

    /// The type path of the handle in `value`, if this is the type of an optional handle.
    pub fn optional_handle(self, value: &dyn PartialReflect) -> Option<&'a str> {
        if !self.is_option(value) {
            return None;
        }
        match self {
            Self::Reflected(_) => {
                let path = optional_type(value)?.path();
                let is_handle = [ASSET_HANDLE_PREFIX, HANDLE_TEMPLATE_PREFIX]
                    .iter()
                    .any(|prefix| path.starts_with(prefix));
                is_handle.then_some(path)
            }
            Self::Described(ty) => {
                let some = ty?.variants().find(|variant| variant.name == "Some")?;
                let held = some.fields().next()?.ty?;
                held.is_asset_handle().then(|| held.type_path())
            }
        }
    }

    /// The value of `option`, whose type this is, when the handle in it points to the asset at `path`.
    pub fn some_handle(
        self,
        option: &dyn PartialReflect,
        path: &str,
        assets: Option<&AssetServer>,
    ) -> Option<DynamicEnum> {
        let mut fields = DynamicTuple::default();
        match self {
            Self::Reflected(registry) => {
                let handle = optional_type(option)?.id();
                let handle = handle_at(handle, path, registry, assets)?;
                fields.insert_boxed(handle.into_partial_reflect());
            }
            Self::Described(_) => fields.insert(path.to_string()),
        }
        Some(DynamicEnum::new("Some", fields))
    }

    /// Whether all fields of `value`, and those of the structs and tuples in it, are the same type
    /// of number.
    pub fn is_uniform(self, value: &dyn PartialReflect) -> bool {
        match self {
            Self::Reflected(_) => uniform_number(value.get_represented_type_info(), 0).is_some(),
            Self::Described(ty) => uniform_described(ty, 0).is_some(),
        }
    }

    /// The full path of this type, which `value` has.
    pub fn type_path(self, value: &dyn PartialReflect) -> Option<&'a str> {
        match self {
            Self::Reflected(_) => Some(value.get_represented_type_info()?.type_path()),
            Self::Described(ty) => Some(ty?.type_path()),
        }
    }

    /// The text for a value that is not editable because of its type, such as an asset handle.
    pub fn caption(self, value: &dyn PartialReflect) -> Option<String> {
        let Self::Reflected(_) = self else {
            return None;
        };
        let type_path = value.get_represented_type_info()?.type_path();
        type_path
            .starts_with(ASSET_HANDLE_PREFIX)
            .then(|| ShortName(type_path).to_string())
    }

    /// The variants an enum can switch to: its current variant, and every variant whose fields have
    /// defaults.
    ///
    /// Returns `None` for an enum with data that cannot switch to any other variant.
    pub fn variants(self, value: &dyn PartialReflect) -> Option<FieldValue> {
        let ReflectRef::Enum(reflected) = value.reflect_ref() else {
            return None;
        };
        let current = reflected.variant_name();
        let variants: Vec<String> = match self {
            Self::Reflected(registry) => {
                let TypeInfo::Enum(info) = value.get_represented_type_info()? else {
                    return None;
                };
                info.iter()
                    .filter(|variant| variant.name() == current || has_defaults(variant, registry))
                    .map(|variant| variant.name().to_string())
                    .collect()
            }
            Self::Described(ty) => ty?
                .variants()
                .filter(|variant| variant.name == current || default_variant(*variant).is_some())
                .map(|variant| variant.name.to_string())
                .collect(),
        };
        if !self.is_unit_enum(value) && variants.len() < 2 {
            return None;
        }
        let selected = variants.iter().position(|name| name == current)?;
        Some(FieldValue::Variant { variants, selected })
    }

    /// Whether `value` is an enum whose variants are all unit variants.
    pub fn is_unit_enum(self, value: &dyn PartialReflect) -> bool {
        match self {
            Self::Reflected(_) => match value.get_represented_type_info() {
                Some(TypeInfo::Enum(info)) => info
                    .iter()
                    .all(|variant| variant.variant_type() == VariantType::Unit),
                _ => false,
            },
            Self::Described(ty) => ty.is_some_and(|ty| {
                ty.kind() == &SchemaKind::Enum
                    && ty
                        .variants()
                        .all(|variant| variant.kind() == VariantType::Unit)
            }),
        }
    }

    /// The variant `name` of the enum `value`, with the defaults of its fields.
    pub fn default_variant(self, value: &dyn PartialReflect, name: &str) -> Option<DynamicEnum> {
        match self {
            Self::Reflected(registry) => {
                let TypeInfo::Enum(info) = value.get_represented_type_info()? else {
                    return None;
                };
                let fields = default_fields(info.variant(name)?, registry)?;
                Some(DynamicEnum::new(name, fields))
            }
            Self::Described(ty) => {
                default_variant(ty?.variants().find(|variant| variant.name == name)?)
            }
        }
    }
}

/// The type of what the `Option` `value` can hold.
fn optional_type(value: &dyn PartialReflect) -> Option<Type> {
    let TypeInfo::Enum(option) = value.get_represented_type_info()? else {
        return None;
    };
    let some = option.variant("Some")?.as_tuple_variant().ok()?;
    Some(*some.field_at(0)?.ty())
}

/// The type of the items of the list `value`, or of the values of a map.
fn item_type(value: &dyn PartialReflect) -> Option<Type> {
    match value.get_represented_type_info()? {
        TypeInfo::List(info) => Some(info.item_ty()),
        TypeInfo::Map(info) => Some(info.value_ty()),
        _ => None,
    }
}

fn has_default(ty: TypeSchema<'_>) -> bool {
    ty.default_value().is_some() || ty.is_asset_handle()
}

fn described_field<'a>(
    ty: TypeSchema<'a>,
    value: &dyn PartialReflect,
    index: usize,
) -> Option<SchemaField<'a>> {
    match value.reflect_ref() {
        ReflectRef::Struct(value) => {
            let name = value.name_at(index)?;
            ty.fields().find(|field| field.name == name)
        }
        ReflectRef::Enum(value) => {
            let mut variants = ty.variants();
            let variant = variants.find(|variant| variant.name == value.variant_name())?;
            let mut fields = variant.fields();
            match value.name_at(index) {
                Some(name) => fields.find(|field| field.name == name),
                None => fields.nth(index),
            }
        }
        _ => ty.fields().find(|field| field.index == Some(index)),
    }
}

fn reflected_annotations(value: &dyn PartialReflect, index: usize) -> FieldAnnotations {
    let info = value.get_represented_type_info();
    annotations_of(match (info, value.reflect_ref()) {
        (Some(TypeInfo::Struct(info)), _) => {
            info.field_at(index).map(NamedField::custom_attributes)
        }
        (Some(TypeInfo::TupleStruct(info)), _) => {
            info.field_at(index).map(UnnamedField::custom_attributes)
        }
        (Some(TypeInfo::Enum(info)), ReflectRef::Enum(value)) => {
            match info.variant(value.variant_name()) {
                Some(VariantInfo::Struct(info)) => {
                    info.field_at(index).map(NamedField::custom_attributes)
                }
                Some(VariantInfo::Tuple(info)) => {
                    info.field_at(index).map(UnnamedField::custom_attributes)
                }
                _ => None,
            }
        }
        _ => None,
    })
}

impl From<SchemaAnnotations> for FieldAnnotations {
    fn from(annotations: SchemaAnnotations) -> Self {
        Self {
            display_name: annotations.display_name.map(Cow::Owned),
            read_only: annotations.read_only,
            range: annotations.range.map(|[min, max]| ValueRange(min..=max)),
            step: annotations.step,
            precision: annotations.precision,
            unit: annotations.unit.map(Cow::Owned),
            scale: annotations.display_scale,
            category: annotations.category.map(Cow::Owned),
            linear_image: annotations.linear_image,
            variant_names: Vec::new(),
        }
    }
}

impl FieldAnnotations {
    /// The annotations of a described type, and of the variants of an enum.
    pub(super) fn of_schema(ty: TypeSchema<'_>) -> Self {
        let variant_names = ty
            .variants()
            .filter_map(|variant| {
                let label = variant.annotations()?.display_name?;
                Some((variant.name.to_string().into(), label.into()))
            })
            .collect();
        Self {
            variant_names,
            ..ty.annotations()
                .cloned()
                .map(Self::from)
                .unwrap_or_default()
        }
    }
}

pub(super) const ASSET_HANDLE_PREFIX: &str = "bevy_asset::handle::Handle<";

/// The type path prefix of `Option`, whose `Some` payload takes the constraints of its field.
const OPTION_PREFIX: &str = "core::option::Option<";

/// The type path of the number shared by every leaf of a described type, see [`uniform_number`].
fn uniform_described(ty: Option<TypeSchema<'_>>, depth: usize) -> Option<&str> {
    let ty = ty.filter(|_| depth <= MAX_DEPTH)?;
    match ty.kind() {
        SchemaKind::Struct | SchemaKind::TupleStruct | SchemaKind::Tuple => {
            let mut fields = ty.fields();
            let first = uniform_described(fields.next()?.ty, depth + 1)?;
            fields
                .all(|field| uniform_described(field.ty, depth + 1) == Some(first))
                .then_some(first)
        }
        SchemaKind::Value if depth > 0 => NUMBERS.contains(&ty.type_path()).then(|| ty.type_path()),
        _ => None,
    }
}

const NUMBERS: [&str; 14] = [
    "f32", "f64", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128",
    "usize",
];

/// The number type shared by every leaf of a struct, tuple struct or tuple type, reached through
/// the fields of nested structs, tuple structs and tuples, or `None` if the leaves differ.
fn uniform_number(info: Option<&'static TypeInfo>, depth: usize) -> Option<TypeId> {
    let info = info.filter(|_| depth <= MAX_DEPTH)?;
    match info {
        TypeInfo::Struct(info) => uniform_fields(info.iter().map(NamedField::type_info), depth),
        TypeInfo::TupleStruct(info) => {
            uniform_fields(info.iter().map(UnnamedField::type_info), depth)
        }
        TypeInfo::Tuple(info) => uniform_fields(info.iter().map(UnnamedField::type_info), depth),
        TypeInfo::Opaque(info) if depth > 0 && NUMBERS.contains(&info.type_path()) => {
            Some(info.type_id())
        }
        _ => None,
    }
}

fn uniform_fields(
    mut fields: impl Iterator<Item = Option<&'static TypeInfo>>,
    depth: usize,
) -> Option<TypeId> {
    let first = uniform_number(fields.next()?, depth + 1)?;
    fields
        .all(|field| uniform_number(field, depth + 1) == Some(first))
        .then_some(first)
}
