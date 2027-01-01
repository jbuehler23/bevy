//! A read-only index over a set of [`JsonSchemaBevyType`] schemas.
//!
//! The index can be built from a local [`TypeRegistry`] or from a `registry.schema` response,
//! so local and remote inspectors can read type structure through the same API.
use alloc::{
    borrow::Cow,
    string::{String, ToString},
    vec::Vec,
};
use bevy_ecs::component::Components;
use bevy_platform::collections::{HashMap, HashSet};
use bevy_reflect::{
    enums::{VariantInfo, VariantType},
    serde::SerializationData,
    NamedField, TypeInfo, TypeRegistry, UnnamedField,
};
use core::any::TypeId;
use serde_json::Value;

use crate::schemas::{
    json_schema::{
        export_type, ComponentMetadata, JsonSchemaBevyType, SchemaAnnotations, SchemaKind,
    },
    SchemaTypesMetadata,
};

const REF_PREFIX: &str = "#/";

/// The largest number of fields of a type. A `fieldIndex` above it is ignored.
const MAX_FIELDS: usize = 4096;

/// A set of [`JsonSchemaBevyType`] schemas indexed by type path, resolving `$ref`s between them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SchemaRegistry {
    schemas: HashMap<String, JsonSchemaBevyType>,
}

impl SchemaRegistry {
    /// Builds an index from schemas keyed by type path.
    ///
    /// For a `registry.schema` response, pass the `schema` map of the parsed
    /// [`BrpJsonSchemaResponse`](crate::builtin_methods::BrpJsonSchemaResponse).
    pub fn from_schemas(schemas: impl IntoIterator<Item = (String, JsonSchemaBevyType)>) -> Self {
        Self {
            schemas: schemas.into_iter().collect(),
        }
    }

    /// Builds an index of every type in a local [`TypeRegistry`].
    pub fn from_type_registry(
        registry: &TypeRegistry,
        metadata: &SchemaTypesMetadata,
        components: &Components,
    ) -> Self {
        Self::from_schemas(registry.iter().map(|reg| {
            let (path, schema) = export_type(reg, metadata, components, registry);
            (path.into_owned(), schema)
        }))
    }

    /// Returns the schema of the type with the given type path.
    pub fn get(&self, type_path: &str) -> Option<TypeSchema<'_>> {
        self.schemas.get(type_path).map(|schema| TypeSchema {
            registry: self,
            schema,
        })
    }

    /// Returns the schemas of all types, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = TypeSchema<'_>> {
        self.schemas.values().map(|schema| TypeSchema {
            registry: self,
            schema,
        })
    }

    fn resolve<'a>(&'a self, value: &Value) -> Option<TypeSchema<'a>> {
        self.resolve_ref(value.get("$ref")?.as_str()?)
    }

    fn resolve_ref(&self, reference: &str) -> Option<TypeSchema<'_>> {
        self.get(reference.strip_prefix(REF_PREFIX)?)
    }

    fn named_fields<'a>(
        &'a self,
        properties: impl Iterator<Item = (&'a String, &'a Value)>,
    ) -> Vec<SchemaField<'a>> {
        let mut fields: Vec<_> = properties
            .map(|(name, property)| SchemaField {
                name: Cow::Borrowed(name),
                index: field_index(property),
                ty: self.resolve(property),
                annotations: annotations(property),
            })
            .collect();
        fields.sort_by(|a, b| {
            (a.index.is_none(), a.index, &a.name).cmp(&(b.index.is_none(), b.index, &b.name))
        });
        fields
    }

    fn unnamed_fields<'a>(&'a self, items: &'a [Value]) -> Vec<SchemaField<'a>> {
        items
            .iter()
            .enumerate()
            .map(|(position, item)| {
                let index = field_index(item).unwrap_or(position);
                SchemaField {
                    name: Cow::Owned(index.to_string()),
                    index: Some(index),
                    ty: self.resolve(item),
                    annotations: annotations(item),
                }
            })
            .collect()
    }
}

fn field_index(value: &Value) -> Option<usize> {
    let index = usize::try_from(value.get("fieldIndex")?.as_u64()?).ok()?;
    (index < MAX_FIELDS).then_some(index)
}

fn annotations(value: &Value) -> Option<SchemaAnnotations> {
    serde_json::from_value(value.get("annotations")?.clone()).ok()
}

/// The schema of a single type, borrowed from a [`SchemaRegistry`].
#[derive(Debug, Clone, Copy)]
pub struct TypeSchema<'a> {
    registry: &'a SchemaRegistry,
    schema: &'a JsonSchemaBevyType,
}

impl<'a> TypeSchema<'a> {
    /// The type with the given type path from the same program.
    pub fn other(&self, type_path: &str) -> Option<TypeSchema<'a>> {
        self.registry.get(type_path)
    }

    /// The type with the given type path from the same program, or the only one with this short path.
    pub fn named(&self, name: &str) -> Option<TypeSchema<'a>> {
        self.other(name).or_else(|| {
            let mut named = self.registry.iter().filter(|ty| ty.short_path() == name);
            let ty = named.next()?;
            named.next().is_none().then_some(ty)
        })
    }

    /// The full type path of the type.
    pub fn type_path(&self) -> &'a str {
        &self.schema.type_path
    }

    /// Whether no other type of the program has the same short path.
    pub fn has_own_short_path(&self) -> bool {
        let mut types = self.registry.iter();
        types.all(|ty| ty.short_path() != self.short_path() || ty.type_path() == self.type_path())
    }

    /// The type path without the modules, such as `Option<Vec3>`.
    pub fn short_path(&self) -> &'a str {
        &self.schema.short_path
    }

    /// The name of the crate the type is part of.
    pub fn crate_name(&self) -> Option<&'a str> {
        self.schema.crate_name.as_deref()
    }

    /// The names of the traits the type reflects, such as `Component` or `Default`.
    pub fn reflect_types(&self) -> &'a [String] {
        &self.schema.reflect_types
    }

    /// How the type is stored as a component, and the components it requires.
    pub fn component_info(&self) -> Option<&'a ComponentMetadata> {
        self.schema.component_info.as_ref()
    }

    /// The kind of the type.
    pub fn kind(&self) -> &'a SchemaKind {
        &self.schema.kind
    }

    /// Whether the type is an [`Option`].
    pub fn is_option(&self) -> bool {
        self.type_path().starts_with("core::option::Option<")
    }

    /// Whether the type is a handle of an asset.
    pub fn is_asset_handle(&self) -> bool {
        self.reflect_types()
            .iter()
            .any(|name| name == "AssetHandle")
    }

    /// Whether the type is a tuple struct that serializes as its only field.
    pub fn is_newtype(&self) -> bool {
        self.schema.kind == SchemaKind::TupleStruct && self.schema.reference.is_some()
    }

    /// Whether the type reflects [`Default`]. The [`default_value`](Self::default_value) can be
    /// missing anyway, if it cannot be serialized.
    pub fn has_default(&self) -> bool {
        self.reflect_types().iter().any(|name| name == "Default")
    }

    /// Whether the type serializes to JSON of unknown shape.
    pub fn raw_json(&self) -> bool {
        self.schema.raw_json
    }

    /// The fields of a struct, tuple struct or tuple, in declaration order.
    ///
    /// Tuple-like fields are named by their position. Struct fields without a `fieldIndex`
    /// come after the indexed ones, sorted by name.
    ///
    /// A newtype, whose schema is a `$ref` to its inner type, has a single field `0` that
    /// carries the newtype's annotations, merged from its type and field annotations.
    pub fn fields(&self) -> impl Iterator<Item = SchemaField<'a>> + use<'a> {
        let fields = match (&self.schema.kind, &self.schema.reference) {
            (SchemaKind::Struct, _) => self.registry.named_fields(self.schema.properties.iter()),
            (SchemaKind::TupleStruct, Some(reference)) => vec![SchemaField {
                name: Cow::Borrowed("0"),
                index: Some(0),
                ty: self.registry.resolve_ref(reference),
                annotations: self.schema.annotations.clone(),
            }],
            (SchemaKind::Tuple | SchemaKind::TupleStruct, None) => {
                self.registry.unnamed_fields(&self.schema.prefix_items)
            }
            _ => Vec::new(),
        };
        fields.into_iter()
    }

    /// The names of the fields that the type has but does not serialize. [`fields`](Self::fields) leaves
    /// them out.
    pub fn skipped_fields(&self) -> &'a [String] {
        &self.schema.skipped_fields
    }

    /// The variants of an enum, in declaration order.
    pub fn variants(&self) -> impl Iterator<Item = SchemaVariant<'a>> + use<'a> {
        let registry = self.registry;
        let variants = match self.schema.kind {
            SchemaKind::Enum => self.schema.one_of.as_slice(),
            _ => &[],
        };
        variants.iter().filter_map(move |variant| {
            let name = variant
                .as_str()
                .or_else(|| variant.get("shortPath")?.as_str())?;
            Some(SchemaVariant {
                name,
                registry,
                variant,
            })
        })
    }

    /// The element type of a list, array or set.
    pub fn items(&self) -> Option<TypeSchema<'a>> {
        match self.schema.kind {
            SchemaKind::List | SchemaKind::Array | SchemaKind::Set => {
                self.registry.resolve(self.schema.items.as_ref()?)
            }
            _ => None,
        }
    }

    /// The number of items of an array.
    pub fn length(&self) -> Option<usize> {
        match self.schema.kind {
            SchemaKind::Array => self.schema.max_items,
            _ => None,
        }
    }

    /// The key and value types of a map.
    pub fn key_value(&self) -> Option<(TypeSchema<'a>, TypeSchema<'a>)> {
        let key = self.registry.resolve(self.schema.key_type.as_ref()?)?;
        let value = self.registry.resolve(self.schema.value_type.as_ref()?)?;
        Some((key, value))
    }

    /// Whether the type serializes with the same fields and variants as the type of `info` in `registry`,
    /// at any depth. Two builds of a type can differ, for example because of a cargo feature.
    pub fn is_same_shape(&self, info: &'static TypeInfo, registry: &TypeRegistry) -> bool {
        self.is_same_as(info, registry, &mut HashSet::default())
    }

    fn is_same_as(
        &self,
        info: &'static TypeInfo,
        registry: &TypeRegistry,
        visited: &mut HashSet<TypeId>,
    ) -> bool {
        if self.type_path() != info.type_path() {
            return false;
        }
        if !visited.insert(info.type_id()) {
            return true;
        }
        let mut is_same_type = |ty: Option<TypeSchema>, own: Option<&'static TypeInfo>| {
            ty.zip(own)
                .is_none_or(|(ty, own)| ty.is_same_as(own, registry, visited))
        };
        let data = registry.get_type_data::<SerializationData>(info.type_id());
        let is_sent = |index: usize| !data.is_some_and(|data| data.is_field_skipped(index));
        let mut is_same_fields = |fields: Vec<SchemaField>, own: Vec<OwnField>| {
            fields.len() == own.len()
                && own.into_iter().all(|(name, type_path, info)| {
                    fields.iter().any(|field| {
                        field.name == name
                            && field.ty.is_none_or(|ty| ty.type_path() == type_path)
                            && is_same_type(field.ty, info)
                    })
                })
        };
        match (info, self.kind()) {
            (TypeInfo::Struct(info), SchemaKind::Struct) => {
                let own = info.iter().enumerate();
                let own = own.filter(|(index, _)| is_sent(*index));
                let own = own.map(|(_, field)| own_named(field));
                is_same_fields(self.fields().collect(), own.collect())
            }
            (TypeInfo::TupleStruct(info), SchemaKind::TupleStruct) => {
                let own = info.iter().filter(|field| is_sent(field.index()));
                is_same_fields(self.fields().collect(), own.map(own_unnamed).collect())
            }
            (TypeInfo::Tuple(info), SchemaKind::Tuple) => {
                let own = info.iter().map(own_unnamed);
                is_same_fields(self.fields().collect(), own.collect())
            }
            (TypeInfo::Enum(info), SchemaKind::Enum) => {
                let variants = self.variants().collect::<Vec<_>>();
                variants.len() == info.variant_len()
                    && variants.into_iter().all(|variant| {
                        let Some(own) = info.variant(variant.name) else {
                            return false;
                        };
                        let fields = match own {
                            VariantInfo::Struct(own) => own.iter().map(own_named).collect(),
                            VariantInfo::Tuple(own) => own.iter().map(own_unnamed).collect(),
                            VariantInfo::Unit(_) => Vec::new(),
                        };
                        variant.kind() == own.variant_type()
                            && is_same_fields(variant.fields().collect(), fields)
                    })
            }
            (TypeInfo::List(info), SchemaKind::List) => {
                is_same_type(self.items(), info.item_info())
            }
            (TypeInfo::Array(info), SchemaKind::Array) => {
                is_same_type(self.items(), info.item_info())
            }
            (TypeInfo::Map(info), SchemaKind::Map) => {
                let (key, value) = self.key_value().unzip();
                is_same_type(key, info.key_info()) && is_same_type(value, info.value_info())
            }
            (TypeInfo::Set(_), SchemaKind::Set) | (TypeInfo::Opaque(_), _) => true,
            _ => false,
        }
    }

    /// The default value of the type, if it registers `ReflectDefault`.
    pub fn default_value(&self) -> Option<&'a Value> {
        self.schema.default.as_ref()
    }

    /// Help text for the type, from its `Tooltip` annotation or its doc comment.
    pub fn description(&self) -> Option<&'a str> {
        self.schema.description.as_deref()
    }

    /// The type's annotations, such as `tooltip` or `readOnly`.
    pub fn annotations(&self) -> Option<&'a SchemaAnnotations> {
        self.schema.annotations.as_ref()
    }
}

/// The name, type path and type of a field of a registered type.
type OwnField = (String, &'static str, Option<&'static TypeInfo>);

fn own_named(field: &NamedField) -> OwnField {
    (
        field.name().to_string(),
        field.type_path(),
        field.type_info(),
    )
}

fn own_unnamed(field: &UnnamedField) -> OwnField {
    (
        field.index().to_string(),
        field.type_path(),
        field.type_info(),
    )
}

/// A field of a struct, tuple, or enum variant.
#[derive(Debug, Clone)]
pub struct SchemaField<'a> {
    /// The field name, or its position for tuple-like fields.
    pub name: Cow<'a, str>,
    /// The position of the field in its declaration, if known.
    pub index: Option<usize>,
    /// The type of the field, or `None` if its `$ref` does not resolve.
    pub ty: Option<TypeSchema<'a>>,
    /// The field's annotations, such as `range` or `unit`.
    pub annotations: Option<SchemaAnnotations>,
}

/// A variant of an enum.
#[derive(Debug, Clone, Copy)]
pub struct SchemaVariant<'a> {
    /// The variant name.
    pub name: &'a str,
    registry: &'a SchemaRegistry,
    variant: &'a Value,
}

impl<'a> SchemaVariant<'a> {
    /// Whether the variant has named fields, unnamed fields or none.
    pub fn kind(&self) -> VariantType {
        match self.variant.get("kind").and_then(Value::as_str) {
            Some("Struct") => VariantType::Struct,
            Some("Tuple") => VariantType::Tuple,
            _ => VariantType::Unit,
        }
    }

    /// The variant's annotations, such as `displayName`.
    pub fn annotations(&self) -> Option<SchemaAnnotations> {
        annotations(self.variant)
    }

    /// The fields of a struct or tuple variant, in declaration order.
    ///
    /// A single-field tuple variant, whose payload is a `$ref`, has one field named `0`.
    pub fn fields(&self) -> impl Iterator<Item = SchemaField<'a>> + use<'a> {
        let payload = self
            .variant
            .get("properties")
            .and_then(|properties| properties.get(self.name))
            .unwrap_or(self.variant);
        let fields = if let Some(Value::Object(properties)) = payload.get("properties") {
            self.registry.named_fields(properties.iter())
        } else if let Some(Value::Array(items)) = payload.get("prefixItems") {
            self.registry.unnamed_fields(items)
        } else if payload.get("$ref").is_some() {
            self.registry.unnamed_fields(core::slice::from_ref(payload))
        } else {
            Vec::new()
        };
        fields.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin_methods::BrpJsonSchemaResponse;
    use bevy_annotations::{Step, Tooltip, Unit};
    use bevy_ecs::reflect::AppTypeRegistry;
    use bevy_platform::collections::HashMap;
    use bevy_reflect::{prelude::ReflectDefault, GetTypeRegistration, Reflect, TypePath, Typed};
    use serde_json::json;

    #[derive(Reflect, Default)]
    #[reflect(Default, @Tooltip("Inner settings"))]
    struct Inner {
        #[reflect(@Unit("m"))]
        value: f32,
    }

    #[derive(Reflect, Default)]
    #[reflect(Default)]
    struct Outer {
        zeta: u8,
        inner: Inner,
        alpha: Option<i32>,
    }

    #[derive(Reflect, Default)]
    #[reflect(Default)]
    enum Shape {
        #[default]
        Empty,
        Circle(f32),
        Segment(f32, #[reflect(@Unit("m"))] Inner),
        Rect {
            width: f32,
            height: f32,
        },
    }

    #[derive(Reflect)]
    struct Meters(#[reflect(@Unit("m"))] f32);

    #[derive(Reflect)]
    #[reflect(@Tooltip("Newtype tooltip"))]
    struct Labeled(#[reflect(@Unit("m"))] Inner);

    #[derive(Reflect)]
    enum Mode {
        Fast,
        Slow,
    }

    #[derive(Reflect)]
    struct Pair(#[reflect(@Step(2.0))] u8, Inner);

    #[derive(Reflect)]
    struct Partial {
        #[reflect(skip_serializing)]
        hidden: u8,
        shown: u8,
    }

    #[derive(Reflect)]
    struct Sparse(u8, #[reflect(skip_serializing)] u16, f32);

    #[derive(Reflect)]
    struct Collections {
        list: Vec<Inner>,
        map: HashMap<String, Inner>,
    }

    fn type_registry() -> AppTypeRegistry {
        let registry = AppTypeRegistry::default();
        {
            let mut registry = registry.write();
            registry.register::<Outer>();
            registry.register::<Shape>();
            registry.register::<Pair>();
            registry.register::<Collections>();
            registry.register::<Meters>();
            registry.register::<Labeled>();
            registry.register::<Mode>();
            registry.register::<Sparse>();
            registry.register::<Partial>();
        }
        registry
    }

    #[test]
    fn lists_types_with_their_crate_and_reflected_traits() {
        let index = local_index();
        let outer = index
            .iter()
            .find(|schema| schema.short_path() == "Outer")
            .unwrap();
        assert_eq!(outer.type_path(), Outer::type_path());
        assert_eq!(outer.crate_name(), Some("bevy_remote"));
        assert_eq!(outer.reflect_types(), ["Default"]);
        assert_eq!(outer.component_info(), None);
    }

    fn local_index() -> SchemaRegistry {
        SchemaRegistry::from_type_registry(
            &type_registry().read(),
            &SchemaTypesMetadata::default(),
            &Components::default(),
        )
    }

    fn field_names<'a>(fields: impl Iterator<Item = SchemaField<'a>>) -> Vec<String> {
        fields.map(|field| field.name.into_owned()).collect()
    }

    #[test]
    fn skipped_tuple_struct_fields_keep_positions() {
        let index = local_index();
        let sparse = index.get(Sparse::type_path()).unwrap();
        assert_eq!(
            describe_fields(sparse.fields()),
            [
                ("0".to_owned(), Some(0), "u8"),
                ("2".to_owned(), Some(2), "f32"),
            ]
        );
        assert_eq!(sparse.skipped_fields(), ["1"]);
    }

    #[test]
    fn skipped_struct_fields_are_named() {
        let index = local_index();
        let partial = index.get(Partial::type_path()).unwrap();
        assert_eq!(partial.skipped_fields(), ["hidden"]);
        assert_eq!(
            describe_fields(partial.fields()),
            [("shown".to_owned(), Some(1), "u8")]
        );
        assert!(index
            .get(Inner::type_path())
            .unwrap()
            .skipped_fields()
            .is_empty());
    }

    fn describe(schema: TypeSchema<'_>) -> Vec<String> {
        let field = |prefix: &str, field: SchemaField<'_>| {
            format!(
                "{prefix}{}:{}:{:?}",
                field.name,
                field.ty.map_or("?", |ty| ty.type_path()),
                field.annotations
            )
        };
        let mut out: Vec<_> = schema.fields().map(|f| field("", f)).collect();
        for variant in schema.variants() {
            out.push(variant.name.to_owned());
            out.extend(variant.fields().map(|f| field("  ", f)));
        }
        out.extend(schema.items().map(|ty| ty.type_path().to_owned()));
        out.extend(
            schema
                .key_value()
                .map(|(k, v)| format!("{}=>{}", k.type_path(), v.type_path())),
        );
        out
    }

    fn describe_fields<'a>(
        fields: impl Iterator<Item = SchemaField<'a>>,
    ) -> Vec<(String, Option<usize>, &'a str)> {
        fields
            .map(|field| {
                (
                    field.name.into_owned(),
                    field.index,
                    field.ty.map_or("?", |ty| ty.type_path()),
                )
            })
            .collect()
    }

    fn field_type<'a>(schema: TypeSchema<'a>, name: &str) -> Option<TypeSchema<'a>> {
        schema.fields().find(|field| field.name == name)?.ty
    }

    #[test]
    fn local_and_round_tripped_schemas_match() {
        let local = local_index();
        let response = BrpJsonSchemaResponse {
            id: "urn:bevy-remote:registry".into(),
            schema: local.schemas.clone().into_iter().collect(),
        };
        let json = serde_json::to_string(&response).expect("Should serialize");
        let remote: BrpJsonSchemaResponse =
            serde_json::from_str(&json).expect("Should deserialize");
        let remote = SchemaRegistry::from_schemas(remote.schema);
        assert_eq!(local, remote);

        for path in [
            Outer::type_path(),
            Shape::type_path(),
            Pair::type_path(),
            Collections::type_path(),
            Meters::type_path(),
            Labeled::type_path(),
            Mode::type_path(),
            Option::<i32>::type_path(),
        ] {
            let (local, remote) = (local.get(path).unwrap(), remote.get(path).unwrap());
            assert!(!describe(local).is_empty(), "{path}");
            assert_eq!(describe(local), describe(remote), "{path}");
            assert_eq!(local.default_value(), remote.default_value());
        }
    }

    #[test]
    fn fields_follow_declaration_order() {
        let index = local_index();
        let outer = index.get(Outer::type_path()).unwrap();
        assert_eq!(outer.kind(), &SchemaKind::Struct);
        assert_eq!(field_names(outer.fields()), ["zeta", "inner", "alpha"]);
        assert_eq!(
            outer.fields().map(|field| field.index).collect::<Vec<_>>(),
            [Some(0), Some(1), Some(2)]
        );

        let shape = index.get(Shape::type_path()).unwrap();
        let rect = shape
            .variants()
            .find(|variant| variant.name == "Rect")
            .unwrap();
        assert_eq!(field_names(rect.fields()), ["width", "height"]);
    }

    #[test]
    fn refs_resolve_to_nested_types() {
        let index = local_index();
        let outer = index.get(Outer::type_path()).unwrap();
        let inner = field_type(outer, "inner").unwrap();
        assert_eq!(inner.type_path(), Inner::type_path());
        let value = field_type(inner, "value").unwrap();
        assert_eq!(value.type_path(), "f32");
        assert_eq!(value.kind(), &SchemaKind::Value);

        let pair = index.get(Pair::type_path()).unwrap();
        assert_eq!(field_names(pair.fields()), ["0", "1"]);
        assert_eq!(
            field_type(pair, "1").unwrap().type_path(),
            Inner::type_path()
        );
    }

    #[test]
    fn unknown_ref_gives_none() {
        let schema = JsonSchemaBevyType {
            type_path: "Broken".into(),
            properties: [(
                "missing".into(),
                json!({ "$ref": "#/does::not::Exist", "fieldIndex": 0 }),
            )]
            .into(),
            ..Default::default()
        };
        let index = SchemaRegistry::from_schemas([("Broken".into(), schema)]);
        let field = index.get("Broken").unwrap().fields().next().unwrap();
        assert_eq!(field.name, "missing");
        assert!(field.ty.is_none());
        assert!(index.get("does::not::Exist").is_none());
    }

    #[test]
    fn annotations_on_types_and_fields() {
        let index = local_index();
        let inner = index.get(Inner::type_path()).unwrap();
        assert_eq!(
            inner.annotations().and_then(|a| a.tooltip.as_deref()),
            Some("Inner settings")
        );
        assert_eq!(inner.description(), Some("Inner settings"));
        let value = inner.fields().next().unwrap();
        assert_eq!(value.annotations.and_then(|a| a.unit), Some("m".to_owned()));

        let pair = index.get(Pair::type_path()).unwrap();
        let steps: Vec<_> = pair
            .fields()
            .map(|field| field.annotations.and_then(|a| a.step))
            .collect();
        assert_eq!(steps, [Some(2.0), None]);
        assert!(index
            .get(Outer::type_path())
            .unwrap()
            .annotations()
            .is_none());
    }

    #[test]
    fn enum_variants_with_fields() {
        let index = local_index();
        let shape = index.get(Shape::type_path()).unwrap();
        assert_eq!(shape.kind(), &SchemaKind::Enum);
        let variants: Vec<_> = shape
            .variants()
            .map(|variant| (variant.name, field_names(variant.fields())))
            .collect();
        assert_eq!(
            variants,
            [
                ("Empty", Vec::<String>::new()),
                ("Circle", vec!["0".to_owned()]),
                ("Segment", vec!["0".to_owned(), "1".to_owned()]),
                ("Rect", vec!["width".to_owned(), "height".to_owned()]),
            ]
        );
        let circle = shape.variants().nth(1).unwrap();
        let radius = circle.fields().next().unwrap();
        assert_eq!(radius.index, Some(0));
        assert_eq!(radius.ty.unwrap().type_path(), "f32");

        let segment = shape.variants().nth(2).unwrap();
        let fields: Vec<_> = segment.fields().collect();
        assert_eq!(fields[0].ty.unwrap().type_path(), "f32");
        assert_eq!(fields[1].ty.unwrap().type_path(), Inner::type_path());
        assert_eq!(
            fields[1]
                .annotations
                .as_ref()
                .and_then(|a| a.unit.as_deref()),
            Some("m")
        );

        let rect = shape.variants().nth(3).unwrap();
        assert!(rect
            .fields()
            .all(|field| field.ty.unwrap().type_path() == "f32"));
    }

    #[test]
    fn unit_only_enum_variants() {
        let index = local_index();
        let mode = index.get(Mode::type_path()).unwrap();
        assert_eq!(mode.kind(), &SchemaKind::Enum);
        let variants: Vec<_> = mode
            .variants()
            .map(|variant| (variant.name, variant.fields().count()))
            .collect();
        assert_eq!(variants, [("Fast", 0), ("Slow", 0)]);
    }

    #[test]
    fn option_variants() {
        let index = local_index();
        let outer = index.get(Outer::type_path()).unwrap();
        let option = field_type(outer, "alpha").unwrap();
        assert_eq!(option.type_path(), Option::<i32>::type_path());
        assert_eq!(option.kind(), &SchemaKind::Enum);
        let variants: Vec<_> = option
            .variants()
            .map(|variant| (variant.name, describe_fields(variant.fields())))
            .collect();
        assert_eq!(
            variants,
            [
                ("None", Vec::new()),
                ("Some", vec![("0".to_owned(), Some(0), "i32")]),
            ]
        );
    }

    #[test]
    fn newtype_has_one_positional_field() {
        let index = local_index();
        let meters = index.get(Meters::type_path()).unwrap();
        assert_eq!(meters.kind(), &SchemaKind::TupleStruct);
        assert_eq!(
            describe_fields(meters.fields()),
            [("0".to_owned(), Some(0), "f32")]
        );
        let field = meters.fields().next().unwrap();
        assert_eq!(field.annotations.and_then(|a| a.unit), Some("m".to_owned()));
        assert!(meters.variants().next().is_none());
        assert!(meters.items().is_none());

        let labeled = index.get(Labeled::type_path()).unwrap();
        let field = labeled.fields().next().unwrap();
        assert_eq!(field.ty.unwrap().type_path(), Inner::type_path());
        let annotations = field.annotations.unwrap();
        assert_eq!(annotations.tooltip.as_deref(), Some("Newtype tooltip"));
        assert_eq!(annotations.unit.as_deref(), Some("m"));
    }

    #[test]
    fn list_items_and_map_key_value() {
        let index = local_index();
        let collections = index.get(Collections::type_path()).unwrap();

        let list = field_type(collections, "list").unwrap();
        assert_eq!(list.kind(), &SchemaKind::List);
        assert_eq!(list.items().unwrap().type_path(), Inner::type_path());
        assert!(list.key_value().is_none());

        let map = field_type(collections, "map").unwrap();
        assert_eq!(map.kind(), &SchemaKind::Map);
        let (key, value) = map.key_value().unwrap();
        assert_eq!(key.type_path(), String::type_path());
        assert_eq!(value.type_path(), Inner::type_path());
        assert!(map.items().is_none());
    }

    #[test]
    fn default_value_is_present() {
        let index = local_index();
        let outer = index.get(Outer::type_path()).unwrap();
        assert_eq!(
            outer.default_value(),
            Some(&json!({ "zeta": 0, "inner": { "value": 0.0 }, "alpha": null }))
        );
        assert!(index
            .get(Collections::type_path())
            .unwrap()
            .default_value()
            .is_none());
    }

    #[test]
    fn opaque_types_describe_serialized_form() {
        use crate::schemas::json_schema::SchemaType;
        use bevy_reflect::ReflectSerialize;
        use core::time::Duration;

        #[derive(Reflect, Clone, serde::Serialize)]
        #[reflect(opaque, Clone, Serialize)]
        struct Blob(u8, u8);

        let registry = AppTypeRegistry::default();
        {
            let mut registry = registry.write();
            registry.register::<Duration>();
            registry.register::<Blob>();
        }
        let local = SchemaRegistry::from_type_registry(
            &registry.read(),
            &SchemaTypesMetadata::default(),
            &Components::default(),
        );
        let json = serde_json::to_string(&local.schemas).expect("Should serialize");
        let remote = SchemaRegistry::from_schemas(
            serde_json::from_str::<HashMap<String, JsonSchemaBevyType>>(&json)
                .expect("Should deserialize"),
        );
        assert_eq!(local, remote);

        let duration = remote.get(Duration::type_path()).unwrap();
        assert_eq!(duration.kind(), &SchemaKind::Value);
        assert_eq!(duration.schema.schema_type, Some(SchemaType::Object));
        assert!(!duration.raw_json());

        let blob = remote.get(Blob::type_path()).unwrap();
        assert!(blob.raw_json());
        assert!(blob.schema.schema_type.is_none());
    }

    #[test]
    fn missing_field_index_falls_back_to_name_order() {
        let index = local_index();
        let mut schemas = index.schemas.clone();
        let outer = schemas.get_mut(Outer::type_path()).unwrap();
        for property in outer.properties.values_mut() {
            property.as_object_mut().unwrap().remove("fieldIndex");
        }
        let index = SchemaRegistry::from_schemas(schemas);
        let outer = index.get(Outer::type_path()).unwrap();
        assert_eq!(field_names(outer.fields()), ["alpha", "inner", "zeta"]);
        assert!(outer.fields().all(|field| field.index.is_none()));
    }

    /// Two builds of the same types.
    macro_rules! build {
        ($name:ident, [$($field:tt)*], [$($variant:tt)*]) => {
            mod $name {
                use bevy_reflect::Reflect;

                #[derive(Reflect)]
                #[type_path = "game"]
                pub struct Lamp {
                    power: f32,
                    bulbs: Vec<Option<Bulb>>,
                    #[reflect(skip_serializing)]
                    heat: f32,
                }

                #[derive(Reflect)]
                #[type_path = "game"]
                pub struct Bulb {
                    size: f32,
                    $($field)*
                }

                #[derive(Reflect)]
                #[type_path = "game"]
                pub enum Shade {
                    Open,
                    Closed(f32),
                    $($variant)*
                }
            }
        };
    }

    build!(plain, [], []);
    build!(more, [glow: f32,], [Torn { at: f32 },]);
    build!(changed, [], [Torn { at: u32 },]);

    #[test]
    fn a_type_has_the_shape_of_the_build_that_described_it() {
        fn registry<T: GetTypeRegistration>() -> TypeRegistry {
            let mut registry = TypeRegistry::empty();
            registry.register::<T>();
            registry
        }
        fn is_same<Own: Reflect + Typed + GetTypeRegistration, Described: GetTypeRegistration>(
        ) -> bool {
            let index = SchemaRegistry::from_type_registry(
                &registry::<Described>(),
                &SchemaTypesMetadata::default(),
                &Components::default(),
            );
            let schema = index.get(Own::type_path()).unwrap();
            schema.is_same_shape(Own::type_info(), &registry::<Own>())
        }
        assert!(is_same::<plain::Lamp, plain::Lamp>());
        assert!(is_same::<more::Lamp, more::Lamp>());
        assert!(!is_same::<plain::Lamp, more::Lamp>());
        assert!(!is_same::<more::Lamp, plain::Lamp>());

        assert!(is_same::<more::Shade, more::Shade>());
        assert!(!is_same::<plain::Shade, more::Shade>());
        assert!(!is_same::<more::Shade, plain::Shade>());
        assert!(!is_same::<changed::Shade, more::Shade>());

        assert!(is_same::<Outer, Outer>());
        assert!(is_same::<Shape, Shape>());
        assert!(is_same::<Collections, Collections>());
        assert!(is_same::<Sparse, Sparse>());
        assert!(is_same::<Labeled, Labeled>());
        assert!(is_same::<(u8, Inner), (u8, Inner)>());
    }
}
