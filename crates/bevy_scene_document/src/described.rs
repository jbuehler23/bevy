use crate::{asset_values::asset_value_arguments, resolve::Base, value_text, SceneNode};
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use bevy_bsn::types::{BsnEntry, BsnFields, BsnType, BsnValue, Commented, Location, Path};
use bevy_ecs::resource::Resource;
use bevy_platform::{
    collections::HashMap,
    sync::{PoisonError, RwLock},
};
use bevy_reflect::{
    array::DynamicArray,
    enums::{DynamicEnum, VariantType},
    list::DynamicList,
    structs::DynamicStruct,
    PartialReflect, ReflectRef, TypePath, TypeRegistration, TypeRegistry,
};
use bevy_remote::schemas::{
    asset_value::AssetValue,
    dynamic::{
        clone_dynamic, concrete_color, default_dynamic, tuple_struct, unknown_dynamic,
        variant_value, OpaqueJson, ASSET_VALUE,
    },
    index::{SchemaField, SchemaRegistry, SchemaVariant, TypeSchema},
    json_schema::{RelationshipKind, SchemaKind},
};
use core::any::TypeId;

/// The types of the program that a scene is for, as that program described them.
///
/// Entries of types that the app does not have are read and written with these, and so are those of
/// types that the app has with other fields or variants. The preview has the second ones without what
/// the type of the app lacks, and the first ones not at all.
#[derive(Resource, Clone, Default)]
pub struct SceneTypes(Arc<Described>);

#[derive(Default)]
struct Described {
    types: Arc<SchemaRegistry>,
    short_paths: HashMap<String, Vec<String>>,
    /// Whether types of the app are the same as the described ones.
    is_same: RwLock<HashMap<TypeId, bool>>,
}

/// Why no type is found for a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FindError {
    Unknown,
    /// More than one type has the short path.
    Ambiguous(String),
}

impl SceneTypes {
    /// Uses the types in `types`.
    pub fn new(types: Arc<SchemaRegistry>) -> Self {
        let mut short_paths = HashMap::<String, Vec<String>>::default();
        for schema in types.iter() {
            short_paths
                .entry(schema.short_path().to_string())
                .or_default()
                .push(schema.type_path().to_string());
        }
        Self(Arc::new(Described {
            types,
            short_paths,
            is_same: RwLock::default(),
        }))
    }

    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// The described type with this type path.
    pub fn get(&self, type_path: &str) -> Option<TypeSchema<'_>> {
        self.0.types.get(type_path)
    }

    /// The registration of the type with this type path, unless the program described it with other
    /// fields or variants.
    pub fn own_type<'a>(
        &self,
        registry: &'a TypeRegistry,
        type_path: &str,
    ) -> Option<&'a TypeRegistration> {
        let own = registry.get_with_type_path(type_path)?;
        let Some(ty) = self.get(type_path) else {
            return Some(own);
        };
        let known = {
            let known = self.0.is_same.read();
            let known = known.unwrap_or_else(PoisonError::into_inner);
            known.get(&own.type_id()).copied()
        };
        let is_same = known.unwrap_or_else(|| {
            let is_same = ty.is_same_shape(own.type_info(), registry);
            let known = self.0.is_same.write();
            let mut known = known.unwrap_or_else(PoisonError::into_inner);
            known.insert(own.type_id(), is_same);
            is_same
        });
        is_same.then_some(own)
    }

    /// The described types, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = TypeSchema<'_>> {
        self.0.types.iter()
    }

    /// Whether there are no types, for example because the program was not built yet.
    pub fn is_empty(&self) -> bool {
        self.0.short_paths.is_empty()
    }

    /// Finds the type that a path in a scene stands for.
    pub(crate) fn find(&self, path: &str) -> Result<TypeSchema<'_>, FindError> {
        if let Some(schema) = self.get(path) {
            return Ok(schema);
        }
        let named = self.0.short_paths.get(path).cloned();
        let type_paths = match named {
            Some(type_paths) => type_paths,
            None if path.contains('<') => self.find_generic(path),
            None => return Err(FindError::Unknown),
        };
        match type_paths.as_slice() {
            [type_path] => self.get(type_path).ok_or(FindError::Unknown),
            [] => Err(FindError::Unknown),
            _ => {
                let mut type_paths = type_paths;
                type_paths.sort_unstable();
                Err(FindError::Ambiguous(format!(
                    "The type `{path}` is ambiguous. Use one of the full paths: `{}`",
                    type_paths.join("`, `")
                )))
            }
        }
    }

    /// The type paths of the types with a short path.
    pub(crate) fn named(&self, short_path: &str) -> &[String] {
        self.0
            .short_paths
            .get(short_path)
            .map_or(&[], Vec::as_slice)
    }

    /// The type paths that a path with generic arguments stands for. Some of its types can be written with their modules.
    fn find_generic(&self, path: &str) -> Vec<String> {
        let Ok(path) = path.parse::<Path>() else {
            return Vec::new();
        };
        let paths = self.iter().map(|ty| ty.type_path());
        let paths = paths.filter(|full| {
            full.contains('<')
                && full
                    .parse::<Path>()
                    .is_ok_and(|full| path.is_path_of(&full))
        });
        paths.map(ToString::to_string).collect()
    }

    /// Whether `short_path` does not stand for another type than the one with the path `type_path`.
    pub(crate) fn allows(&self, short_path: &str, type_path: &str) -> bool {
        match self.find(short_path) {
            Ok(ty) => ty.type_path() == type_path,
            Err(FindError::Ambiguous(_)) => false,
            Err(FindError::Unknown) => true,
        }
    }

    /// Finds the type of a patch, and the variant if its path ends with one.
    pub(crate) fn find_type_and_variant<'a>(
        &'a self,
        patch: &BsnType,
    ) -> Result<(TypeSchema<'a>, Option<String>), FindError> {
        let path = patch.path.to_type_path();
        if let Some(variant) = &patch.variant {
            return Ok((self.find(&path)?, Some(variant.0.clone())));
        }
        let error = match self.find(&path) {
            Ok(schema) => return Ok((schema, None)),
            Err(error) => error,
        };
        match patch.path.split_variant() {
            Some((path, variant)) if error == FindError::Unknown => {
                Ok((self.find(&path.to_type_path())?, Some(variant.0.clone())))
            }
            _ => Err(error),
        }
    }
}

/// A component of a type that is read with [`SceneTypes`], with the value a scene gives it.
pub struct DescribedPart {
    /// The positions of the entries for the component.
    pub entries: Vec<usize>,
    /// The full type path of the component. [`SceneTypes`] has its description.
    pub type_path: String,
    pub(crate) value: Box<dyn PartialReflect>,
}

impl DescribedPart {
    /// The value of the component, made of dynamic values such as [`DynamicStruct`]. Fields that are
    /// not written have the value they get from an included scene or from the default, or an empty
    /// [`OpaqueJson`] if that is not known.
    pub fn value(&self) -> &dyn PartialReflect {
        &*self.value
    }

    pub(crate) fn duplicate(&self) -> Self {
        Self {
            entries: self.entries.clone(),
            type_path: self.type_path.clone(),
            value: clone_dynamic(&*self.value),
        }
    }
}

/// What is wrong in an entry, and where.
pub(crate) type Mistake = (Option<Location>, String);

/// Reads the value that `entries` of `node` give to a component, and what is wrong in each of them.
/// A field with a mistake keeps the value it has without it, and one that is not written has that
/// from `base`.
pub(crate) fn read_component(
    types: &SceneTypes,
    node: &SceneNode,
    entries: Vec<usize>,
    ty: TypeSchema<'_>,
    base: Base<'_>,
) -> (DescribedPart, Vec<(usize, Mistake)>) {
    let mut value = match base {
        Base::Unknown => unknown_dynamic(ty),
        _ => default_dynamic(ty),
    };
    let mut read = |written: &Commented<BsnEntry>| {
        let mut reader = Reader {
            types,
            is_base_unknown: matches!(base, Base::Unknown),
            at: Vec::new(),
            mistakes: Vec::new(),
        };
        if let BsnEntry::FromTemplatePatch(patch) = &written.node
            && let Ok((found, variant)) = types.find_type_and_variant(patch)
            && found.type_path() == ty.type_path()
            && let Some(read) = reader.fields(
                Some(&*value),
                &patch.fields,
                variant.as_deref(),
                ty,
                true,
                written.location,
            )
        {
            value = read;
        }
        reader.mistakes
    };
    if let Base::Included(included) = base {
        for written in included {
            read(written);
        }
    }
    let mut mistakes = Vec::new();
    for entry in &entries {
        let found = read(&node.entries[*entry]).into_iter();
        mistakes.extend(found.map(|mistake| (*entry, mistake)));
    }
    let part = DescribedPart {
        entries,
        type_path: ty.type_path().to_string(),
        value,
    };
    (part, mistakes)
}

/// Whether a described type can be written as a component of an entity.
pub(crate) fn component_mistake(ty: TypeSchema<'_>) -> Option<String> {
    let path = ty.short_path();
    if is_relationship_target(ty) {
        return Some(format!(
            "`{path}` needs a list of related entities, such as `{path} [ #Name ]`"
        ));
    }
    let is_component = ty.reflect_types().iter().any(|name| name == "Component");
    (!is_component).then(|| {
        format!(
            "The type `{}` is registered without `ReflectComponent`",
            ty.type_path()
        )
    })
}

pub(crate) fn is_relationship_target(ty: TypeSchema<'_>) -> bool {
    ty.component_info()
        .is_some_and(|info| info.relationship_kind == Some(RelationshipKind::RelationshipTarget))
}

struct Reader<'a> {
    types: &'a SceneTypes,
    /// Whether a part of the base that is not known can have any value, instead of the default.
    is_base_unknown: bool,
    /// The type and name of each field on the way to the value that is read.
    at: Vec<(&'a str, String)>,
    mistakes: Vec<Mistake>,
}

impl<'a> Reader<'a> {
    fn mistake(&mut self, location: Option<Location>, message: String) {
        let place = |message, (type_path, field): &(&str, String)| {
            format!("In the field `{field}` of `{type_path}`: {message}")
        };
        let message = self.at.iter().rev().fold(message, place);
        self.mistakes.push((location, message));
    }

    /// Reads the fields of a struct, or of an enum. Without a `base` the value starts from the
    /// default of its type. If `whole` is set and the type has no default, all fields have to be
    /// written.
    fn fields(
        &mut self,
        base: Option<&dyn PartialReflect>,
        fields: &BsnFields,
        variant: Option<&str>,
        ty: TypeSchema<'a>,
        whole: bool,
        location: Option<Location>,
    ) -> Option<Box<dyn PartialReflect>> {
        let type_path = ty.type_path();
        let is_unknown = self.is_base_unknown && base.is_some_and(is_unknown);
        if ty.kind() == &SchemaKind::Enum {
            let Some(name) = variant else {
                self.mistake(location, format!("The enum `{type_path}` needs a variant"));
                return None;
            };
            let Some(variant) = ty.variants().find(|variant| variant.name == name) else {
                let message = format!("The type `{type_path}` has no variant `{name}`");
                self.mistake(location, message);
                return None;
            };
            let own = variant.fields().collect::<Vec<_>>();
            let unknown = is_unknown.then(|| unknown_variant(variant));
            let base = base.filter(|base| variant_name(*base) == Some(name));
            let base = unknown.as_ref().map(|value| value as _).or(base);
            let kind = variant.kind();
            let values = self.field_list(base, fields, own, kind, ty, Some(variant), location);
            let value = DynamicEnum::new(name, variant_value(variant, values));
            return Some(concrete_color(Box::new(value), ty));
        }
        if let Some(variant) = variant {
            let message = format!("The type `{type_path}` has no variant `{variant}`");
            self.mistake(location, message);
            return None;
        }
        let own = ty.fields().collect::<Vec<_>>();
        let kind = match ty.kind() {
            SchemaKind::Struct if !own.is_empty() => VariantType::Struct,
            SchemaKind::TupleStruct if !own.is_empty() => VariantType::Tuple,
            _ => VariantType::Unit,
        };
        let start = match base {
            None => Some(default_dynamic(ty)),
            Some(_) if is_unknown => Some(unknown_dynamic(ty)),
            Some(_) => None,
        };
        let base = start.as_deref().or(base);
        if whole && !ty.has_default() {
            self.missing_fields(fields, &own, ty, location);
        }
        let values = self.field_list(base, fields, own, kind, ty, None, location);
        if ty.kind() == &SchemaKind::Struct {
            let mut value = DynamicStruct::default();
            for (field, field_value) in values {
                value.insert_boxed(field.name.into_owned(), field_value);
            }
            return Some(concrete_color(Box::new(value), ty));
        }
        Some(Box::new(tuple_struct(values.into_iter())))
    }

    fn missing_fields(
        &mut self,
        fields: &BsnFields,
        own: &[SchemaField<'_>],
        ty: TypeSchema<'_>,
        location: Option<Location>,
    ) {
        for field in own {
            if written_field(fields, field).is_none() {
                self.missing(&field.name, ty, location);
            }
        }
    }

    fn missing(&mut self, field: &str, ty: TypeSchema<'_>, location: Option<Location>) {
        let type_path = ty.type_path();
        let message = format!(
            "The field `{field}` of `{type_path}` is missing and has no reflected `Default`"
        );
        self.mistake(location, message);
    }

    fn field_list(
        &mut self,
        base: Option<&dyn PartialReflect>,
        fields: &BsnFields,
        own: Vec<SchemaField<'a>>,
        kind: VariantType,
        ty: TypeSchema<'a>,
        variant: Option<SchemaVariant<'_>>,
        location: Option<Location>,
    ) -> Vec<(SchemaField<'a>, Box<dyn PartialReflect>)> {
        let type_path = ty.type_path();
        let full_name = |name: &str| match variant {
            Some(variant) => format!("{}.{name}", variant.name),
            None => name.to_string(),
        };
        let expected = match (fields, kind) {
            (BsnFields::Unit, _)
            | (BsnFields::NamedFields(_), VariantType::Struct)
            | (BsnFields::UnnamedFields(_), VariantType::Tuple) => None,
            (_, VariantType::Struct) => Some("named fields"),
            (_, VariantType::Tuple) => Some("unnamed fields"),
            (_, VariantType::Unit) => Some("no fields that can be written"),
        };
        if let Some(expected) = expected {
            self.mistake(location, format!("The type `{type_path}` has {expected}"));
        }
        let mut known = Vec::new();
        for (name, _, location) in written_fields(fields).filter(|_| expected.is_none()) {
            let full_name = full_name(&name);
            if !own.iter().any(|field| field.name == name) {
                let message = format!("The type `{type_path}` has no field `{full_name}`");
                self.mistake(location, message);
            } else if known.contains(&name) {
                let message = format!("The field `{full_name}` of `{type_path}` is written twice");
                self.mistake(location, message);
            }
            known.push(name);
        }
        let mut values = Vec::new();
        for field in own {
            let position = field.index.unwrap_or(values.len());
            let base = base.and_then(|base| field_of(base, &field.name, position));
            let written = written_field(fields, &field).filter(|_| expected.is_none());
            let mut value = None;
            if let Some((written, own_location)) = written {
                self.at.push((type_path, full_name(&field.name)));
                let location = own_location.or(location);
                let whole = variant.is_some() || !ty.has_default();
                value = self.value(base, written, field.ty, whole, location);
                self.at.pop();
            }
            if variant.is_some()
                && !field.ty.is_some_and(|ty| ty.has_default())
                && written.is_none()
            {
                self.missing(&full_name(&field.name), ty, location);
            }
            let value = value
                .or_else(|| base.map(clone_dynamic))
                .or_else(|| field.ty.map(default_dynamic))
                .unwrap_or_else(|| Box::new(OpaqueJson(None)));
            values.push((field, value));
        }
        values
    }

    fn value(
        &mut self,
        base: Option<&dyn PartialReflect>,
        value: &BsnValue,
        ty: Option<TypeSchema<'a>>,
        whole: bool,
        location: Option<Location>,
    ) -> Option<Box<dyn PartialReflect>> {
        let text = || Box::new(OpaqueJson(Some(value_text(value).into())));
        let Some(ty) = ty else {
            return Some(text());
        };
        if let Some(value) = literal(value, ty) {
            return Some(value);
        }
        if ty.is_asset_handle()
            && let BsnValue::Type(patch) = value
            && let Some(arguments) = asset_value_arguments(patch)
        {
            return self.asset_value(arguments, ty, location);
        }
        if ty.kind() == &SchemaKind::Value && !is_literal(ty) {
            return Some(text());
        }
        match value {
            BsnValue::Type(patch) => {
                let path = patch.path.to_type_path();
                let is_core = is_core_enum(ty);
                let is_enum = ty.kind() == &SchemaKind::Enum;
                let split = patch.path.split_variant();
                let split = split.map(|(path, variant)| (path.to_type_path(), variant));
                let split = split
                    .as_ref()
                    .map(|(path, variant)| (path.as_str(), *variant));
                let (type_name, variant) = match (&patch.variant, split) {
                    (Some(variant), _) => (path.as_str(), Some(variant.0.as_str())),
                    (None, Some((path, variant))) if is_enum => (path, Some(variant.0.as_str())),
                    (None, None) if is_core => ("", Some(path.as_str())),
                    _ => (path.as_str(), None),
                };
                let names_type = (is_core && type_name.is_empty()) || self.is_type(type_name, ty);
                let has_variant = !is_core
                    || ty
                        .variants()
                        .any(|own| variant.is_some_and(|name| name == own.name));
                let has_fields = matches!(
                    ty.kind(),
                    SchemaKind::Struct | SchemaKind::TupleStruct | SchemaKind::Enum
                );
                if has_fields && names_type && has_variant {
                    return self.fields(base, &patch.fields, variant, ty, whole, location);
                }
            }
            BsnValue::List(items) => {
                if matches!(ty.kind(), SchemaKind::List | SchemaKind::Array) {
                    return self.items(items, ty, base, location);
                }
            }
            _ => {}
        }
        if ty.is_option() {
            let some = ty.variants().find(|variant| variant.name == "Some")?;
            let field = some.fields().next()?;
            let base = match base {
                Some(base) if self.is_base_unknown && is_unknown(base) => Some(base),
                Some(base) if variant_name(base) == Some("Some") => field_of(base, "0", 0),
                _ => None,
            };
            let value = self.value(base, value, field.ty, true, location)?;
            let some = variant_value(some, Vec::from([(field, value)]));
            return Some(Box::new(DynamicEnum::new("Some", some)));
        }
        let (expected, found) = (ty.type_path(), found(value));
        self.mistake(location, format!("Expected `{expected}`, found {found}"));
        None
    }

    /// Reads what is written in `asset_value(..)` for a field with the handle type `ty`. Whether the value can become the
    /// asset is not known.
    fn asset_value(
        &mut self,
        arguments: &[Commented<BsnValue>],
        ty: TypeSchema<'a>,
        location: Option<Location>,
    ) -> Option<Box<dyn PartialReflect>> {
        let [argument] = arguments else {
            let found = arguments.len();
            let message = format!("`{ASSET_VALUE}` needs a single value, found {found}");
            self.mistake(location, message);
            return None;
        };
        let location = argument.location.or(location);
        let BsnValue::Type(patch) = &argument.node else {
            let (expected, found) = (ty.type_path(), found(argument));
            self.mistake(location, format!("Expected `{expected}`, found {found}"));
            return None;
        };
        let (value_type, variant) = match self.types.find_type_and_variant(patch) {
            Ok(found) => found,
            Err(FindError::Ambiguous(message)) => {
                self.mistake(location, message);
                return None;
            }
            Err(FindError::Unknown) => {
                let path = patch.path.to_type_path();
                self.mistake(location, format!("The type `{path}` is not registered"));
                return None;
            }
        };
        let (fields, whole) = (&patch.fields, !value_type.has_default());
        let value = self.fields(
            None,
            fields,
            variant.as_deref(),
            value_type,
            whole,
            location,
        )?;
        Some(Box::new(AssetValue::new(
            None,
            value_type.type_path(),
            value,
        )))
    }

    fn items(
        &mut self,
        items: &[Commented<BsnValue>],
        ty: TypeSchema<'a>,
        base: Option<&dyn PartialReflect>,
        location: Option<Location>,
    ) -> Option<Box<dyn PartialReflect>> {
        let item_type = ty.items();
        let mut values = Vec::new();
        for (index, item) in items.iter().enumerate() {
            self.at.push((ty.type_path(), index.to_string()));
            let location = item.location.or(location);
            let value = self.value(None, item, item_type, true, location);
            self.at.pop();
            values.push(value.unwrap_or_else(|| match item_type {
                Some(ty) => default_dynamic(ty),
                None => Box::new(OpaqueJson(None)),
            }));
        }
        if ty.kind() == &SchemaKind::List {
            return Some(Box::new(values.into_iter().collect::<DynamicList>()));
        }
        let expected = match base.map(PartialReflect::reflect_ref) {
            Some(ReflectRef::Array(base)) => base.len(),
            _ => ty.length().unwrap_or(values.len()),
        };
        if expected != values.len() {
            let (type_path, found) = (ty.type_path(), values.len());
            let message = format!("Expected {expected} items for `{type_path}`, found {found}");
            self.mistake(location, message);
            return None;
        }
        Some(Box::new(DynamicArray::new(values.into())))
    }

    fn is_type(&self, path: &str, ty: TypeSchema<'_>) -> bool {
        path == ty.type_path()
            || path == ty.short_path()
            || type_name_of(ty).is_some_and(|name| name.to_type_path() == path)
            || self
                .types
                .find(path)
                .is_ok_and(|found| found.type_path() == ty.type_path())
    }
}

fn is_core_enum(ty: TypeSchema<'_>) -> bool {
    ty.is_option() || ty.type_path().starts_with("core::result::Result<")
}

/// The name a type is written with inside of a component. A type with parameters that are not named types has none.
pub(crate) fn type_name_of(ty: TypeSchema<'_>) -> Option<Path> {
    let short_path = ty.short_path();
    if short_path.contains('<') {
        return short_path.parse().ok();
    }
    Some(Path::from([short_path
        .rsplit("::")
        .next()
        .unwrap_or(short_path)]))
}

/// The name or position of each field, its value and its place.
fn written_fields(
    fields: &BsnFields,
) -> impl Iterator<Item = (String, &BsnValue, Option<Location>)> {
    let (named, unnamed) = match fields {
        BsnFields::NamedFields(fields) => (fields.as_slice(), &[][..]),
        BsnFields::UnnamedFields(items) => (&[][..], items.as_slice()),
        BsnFields::Unit => (&[][..], &[][..]),
    };
    let named = named
        .iter()
        .map(|field| (field.name.clone(), &field.value, field.location));
    let unnamed = unnamed.iter().enumerate();
    named.chain(unnamed.map(|(index, item)| (index.to_string(), &item.node, item.location)))
}

fn written_field<'b>(
    fields: &'b BsnFields,
    field: &SchemaField<'_>,
) -> Option<(&'b BsnValue, Option<Location>)> {
    match fields {
        BsnFields::NamedFields(fields) => fields
            .iter()
            .find(|own| own.name == field.name)
            .map(|field| (&field.value, field.location)),
        BsnFields::UnnamedFields(items) => {
            let item = items.get(field.name.parse::<usize>().ok()?)?;
            Some((&item.node, item.location))
        }
        BsnFields::Unit => None,
    }
}

/// Whether nothing is known about a value.
pub(crate) fn is_unknown(value: &dyn PartialReflect) -> bool {
    let json = value.try_downcast_ref::<OpaqueJson>();
    json.is_some_and(|json| json.0.is_none())
}

fn unknown_variant(variant: SchemaVariant<'_>) -> DynamicEnum {
    let fields = variant.fields().map(|field| {
        let value = match field.ty {
            Some(ty) => unknown_dynamic(ty),
            None => Box::new(OpaqueJson(None)),
        };
        (field, value)
    });
    let fields = fields.collect();
    DynamicEnum::new(variant.name, variant_value(variant, fields))
}

fn variant_name(value: &dyn PartialReflect) -> Option<&str> {
    match value.reflect_ref() {
        ReflectRef::Enum(value) => Some(value.variant_name()),
        _ => None,
    }
}

fn field_of<'v>(
    value: &'v dyn PartialReflect,
    name: &str,
    index: usize,
) -> Option<&'v dyn PartialReflect> {
    match value.reflect_ref() {
        ReflectRef::Struct(value) => value.field(name),
        ReflectRef::TupleStruct(value) => value.field(index),
        ReflectRef::Enum(value) => value.field(name).or_else(|| value.field_at(index)),
        _ => None,
    }
}

const INTEGERS: [&str; 12] = [
    "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
];
const STRING: &str = "alloc::string::String";
const COW: &str = "alloc::borrow::Cow<str>";

fn is_literal(ty: TypeSchema<'_>) -> bool {
    let type_path = ty.type_path();
    INTEGERS.contains(&type_path)
        || matches!(type_path, "f32" | "f64" | "bool" | STRING | COW)
        || ty.is_asset_handle()
}

fn literal(value: &BsnValue, ty: TypeSchema<'_>) -> Option<Box<dyn PartialReflect>> {
    let type_path = ty.type_path();
    macro_rules! integer {
        ($number:expr, $($integer:ty),*) => {
            $(if type_path == <$integer as TypePath>::type_path() {
                return Some(Box::new(<$integer>::try_from($number).ok()?));
            })*
        };
    }
    match value {
        BsnValue::Int(value) => {
            integer!(*value, i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);
            None
        }
        BsnValue::Float(value) if type_path == "f32" => {
            let number = *value as f32;
            let is_in_range = number.is_finite() && (number != 0.0 || *value == 0.0);
            is_in_range.then(|| Box::new(number) as Box<dyn PartialReflect>)
        }
        BsnValue::Float(value) if type_path == "f64" => Some(Box::new(*value)),
        BsnValue::Bool(value) if type_path == "bool" => Some(Box::new(*value)),
        BsnValue::String(value) if type_path == STRING || ty.is_asset_handle() => {
            Some(Box::new(value.clone()))
        }
        BsnValue::String(value) if type_path == COW => {
            Some(Box::new(alloc::borrow::Cow::<'static, str>::Owned(
                value.clone(),
            )))
        }
        _ => None,
    }
}

fn found(value: &BsnValue) -> String {
    match value {
        BsnValue::Float(value) => format!("the number `{value:?}`"),
        BsnValue::Int(value) => format!("the integer `{value}`"),
        BsnValue::Bool(value) => format!("`{value}`"),
        BsnValue::String(value) => format!("the string {value:?}"),
        BsnValue::Type(value) => format!("the path `{}`", value.path.to_type_path()),
        BsnValue::List(_) => "a list".to_string(),
    }
}

/// Why a value of a described type cannot be written in a scene. A struct can be written if some of
/// its fields cannot.
pub(crate) fn unwritable_reason(ty: TypeSchema<'_>) -> Option<String> {
    reason(ty, 0)
}

fn reason(ty: TypeSchema<'_>, depth: usize) -> Option<String> {
    let of_item = |item: Option<TypeSchema<'_>>| match item {
        Some(item) if depth < 16 => reason(item, depth + 1),
        Some(_) => None,
        None => Some("The project does not describe this type".to_string()),
    };
    match ty.kind() {
        _ if is_literal(ty) => None,
        SchemaKind::Map => Some("A map cannot be written in a scene".to_string()),
        SchemaKind::Set => Some("A set cannot be written in a scene".to_string()),
        SchemaKind::Tuple => Some("A tuple cannot be written in a scene".to_string()),
        SchemaKind::Value if ty.type_path() == "bevy_ecs::entity::Entity" => {
            Some("A reference to an entity cannot be written in a scene".to_string())
        }
        SchemaKind::Value => Some(format!(
            "A `{}` cannot be written in a scene",
            ty.short_path()
        )),
        SchemaKind::List | SchemaKind::Array => of_item(ty.items()),
        SchemaKind::Enum if ty.is_option() => of_item(
            ty.variants()
                .find(|variant| variant.name == "Some")
                .and_then(|some| some.fields().next()?.ty),
        ),
        _ if type_name_of(ty).is_none() => {
            Some("The type has a parameter that cannot be written in a scene".to_string())
        }
        _ => None,
    }
}
