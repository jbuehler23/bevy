use crate::{
    dynamic_scene::{
        from_reflect, DynamicEnumValue, DynamicStructValue, DynamicValue, TemplateSource,
    },
    DynamicPatch, DynamicRelatedScenes, DynamicScene, DynamicSceneEntry,
};
use alloc::borrow::Cow;
use bevy_asset::{AssetPath, LoadFromPath, ParseAssetPathError, ReflectHandle, UntypedHandle};
use bevy_bsn::types::{
    Bsn, BsnEntry, BsnFields, BsnScene, BsnType, BsnValue, Commented, Location, Path,
};
use bevy_ecs::{
    name::Name,
    reflect::{ReflectComponent, ReflectFromTemplate, ReflectRelationshipTarget, ReflectTemplate},
};
use bevy_platform::collections::HashSet;
use bevy_reflect::{
    convert::ReflectConvert, enums::VariantInfo, list::DynamicList, std_traits::ReflectDefault,
    NamedField, Reflect, ReflectFromPtr, ReflectFromReflect, TypeData, TypeInfo, TypeRegistration,
    TypeRegistry, UnnamedField,
};
use core::{
    any::TypeId,
    fmt::{Display, Formatter},
};
use thiserror::Error;

/// Converts parsed BSN to a [`DynamicScene`], with the types of a [`TypeRegistry`].
///
/// A type can be written as its full type path, or as its short type path if only one registered type has it. The same goes
/// for the generic arguments of a type.
///
/// A component can be used if it is registered with [`ReflectComponent`] and [`ReflectDefault`]. Without [`ReflectDefault`]
/// every field must be written. A type that has a separate [`Template`](bevy_ecs::template::Template) can be registered with
/// [`ReflectFromTemplate`] to be patched as that template instead.
///
/// Asset paths in handle fields start loading during the conversion. A handle field can also have an asset that is written in
/// the scene, as in `asset_value(Cuboid { half_size: Vec3 { x: 1.0, y: 1.0, z: 1.0 } })`, see
/// [`add_asset_values`](Self::add_asset_values).
pub struct BsnConverter<'a> {
    type_registry: &'a TypeRegistry,
    load_from_path: &'a mut dyn LoadFromPath,
    add_asset_value: Option<&'a mut AddAssetValue<'a>>,
    on_unknown: Option<&'a mut dyn FnMut(DynamicSceneError)>,
}

/// Adds a value as an asset of the type of the handle, or returns it if that is not possible. The value can have another type
/// than the asset, see [`convert_to_asset`].
pub type AddAssetValue<'a> =
    dyn FnMut(&ReflectHandle, Box<dyn Reflect>) -> Result<UntypedHandle, Box<dyn Reflect>> + 'a;

/// Converts `value` to the type with the id `asset` by its registered conversions, if it is of another type. Returns the value
/// if that fails.
pub fn convert_to_asset(
    type_registry: &TypeRegistry,
    asset: TypeId,
    value: Box<dyn Reflect>,
) -> Result<Box<dyn Reflect>, Box<dyn Reflect>> {
    if value.as_any().type_id() == asset {
        return Ok(value);
    }
    match type_registry.get_type_data::<ReflectConvert>(asset) {
        Some(convert) => convert.try_convert_from(value),
        None => Err(value),
    }
}

/// An error that occurs when a [`DynamicScene`] is created or resolved.
#[derive(Error, Debug)]
pub struct DynamicSceneError {
    /// Where the error is in the text of the scene, if the scene was parsed from text.
    pub location: Option<Location>,
    /// What is wrong.
    pub kind: DynamicSceneErrorKind,
}

impl Display for DynamicSceneError {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.kind)?;
        if let Some(location) = self.location {
            write!(f, ". Line {}, column {}", location.line, location.column)?;
        }
        Ok(())
    }
}

/// The kinds of [`DynamicSceneError`].
#[derive(Error, Debug)]
pub enum DynamicSceneErrorKind {
    /// No registered type has the path.
    #[error("The type `{path}` is not registered{}", CandidateList(". Registered types with that name", .candidates))]
    UnknownType {
        /// The path in the scene.
        path: String,
        /// The type paths of registered types with the same name.
        candidates: Vec<&'static str>,
    },
    /// More than one registered type has the short type path.
    #[error("The type `{path}` is ambiguous{}", CandidateList(". Use one of the full paths", .candidates))]
    AmbiguousType {
        /// The path in the scene.
        path: String,
        /// The type paths of the types.
        candidates: Vec<&'static str>,
    },
    /// A type that is needed for another type is not registered.
    #[error("The type `{type_path}` is not registered")]
    MissingRegistration {
        /// The path of the type.
        type_path: &'static str,
    },
    /// A type is registered without type data that is needed to use it in a scene.
    #[error("The type `{type_path}` is registered without `{type_data}`")]
    MissingTypeData {
        /// The path of the type.
        type_path: &'static str,
        /// The name of the type data.
        type_data: &'static str,
    },
    /// The type has no such variant, or is not an enum.
    #[error("The type `{type_path}` has no variant `{variant}`")]
    UnknownVariant {
        /// The path of the type.
        type_path: &'static str,
        /// The variant in the scene.
        variant: String,
    },
    /// An enum is written without a variant.
    #[error("The enum `{type_path}` needs a variant")]
    MissingVariant {
        /// The path of the enum.
        type_path: &'static str,
    },
    /// The type has no such field.
    #[error("The type `{type_path}` has no field `{field}`")]
    UnknownField {
        /// The path of the type.
        type_path: &'static str,
        /// The name or index of the field, after the variant for an enum.
        field: String,
    },
    /// A field is written more than once.
    #[error("The field `{field}` of `{type_path}` is written twice")]
    DuplicateField {
        /// The path of the type.
        type_path: &'static str,
        /// The name of the field, after the variant for an enum.
        field: String,
    },
    /// The fields are written in another form than the type has.
    #[error("The type `{type_path}` has {expected}")]
    WrongFields {
        /// The path of the type.
        type_path: &'static str,
        /// The form of the fields of the type.
        expected: &'static str,
    },
    /// A field has to be written, as there is no default for it.
    #[error("The field `{field}` of `{type_path}` is missing and has no reflected `Default`")]
    MissingField {
        /// The path of the type.
        type_path: &'static str,
        /// The name or index of the field, after the variant for an enum.
        field: String,
    },
    /// The value is not of the type that is needed.
    #[error("Expected `{expected}`, found {found}")]
    WrongValue {
        /// The path of the type.
        expected: &'static str,
        /// A description of the value in the scene.
        found: String,
    },
    /// The number of items does not match the length of the array.
    #[error("Expected {expected} items for `{type_path}`, found {found}")]
    WrongLength {
        /// The path of the array type.
        type_path: &'static str,
        /// The length of the array.
        expected: usize,
        /// The number of items in the scene.
        found: usize,
    },
    /// The type cannot be created from its fields.
    #[error(
        "The type `{type_path}` has no reflected `Default` or `FromReflect` to create it with"
    )]
    CannotConstruct {
        /// The path of the type.
        type_path: &'static str,
    },
    /// The text is not an asset path.
    #[error("Invalid asset path \"{path}\": {error}")]
    InvalidAssetPath {
        /// The text in the scene.
        path: String,
        /// The reason.
        error: ParseAssetPathError,
    },
    /// A handle field has a call of a function that is not `asset_value`.
    #[error("There is no function `{name}`. A handle can be an asset path or `asset_value(..)`")]
    UnknownFunction {
        /// The name in the scene.
        name: String,
    },
    /// `asset_value` is written without a value or with several.
    #[error("`asset_value` needs a single value, found {found}")]
    WrongArguments {
        /// The number of values in the scene.
        found: usize,
    },
    /// The value in `asset_value` is not the asset and cannot be converted to it.
    #[error("The value `{type_path}` cannot become the asset of a `{handle}`")]
    WrongAsset {
        /// The path of the type of the value.
        type_path: &'static str,
        /// The path of the type of the handle.
        handle: &'static str,
    },
    /// The value is not the asset that is needed and cannot be converted to it.
    #[error("The value `{type_path}` cannot become a `{expected}`")]
    WrongAssetType {
        /// The path of the type of the value.
        type_path: &'static str,
        /// The path of the type of the asset.
        expected: &'static str,
    },
    /// Nothing was set to add the values in `asset_value` with.
    #[error("Assets cannot be written in this scene")]
    NoAssetValues,
    /// A relationship target, such as `Children`, is written like a component.
    #[error("`{path}` needs a list of related entities, such as `{path} [ #Name ]`")]
    MissingRelatedEntities {
        /// The path in the scene.
        path: String,
    },
    /// A scene is included after other entries.
    #[error("The scene \"{path}\" must be included before all other entries of the entity")]
    LateCachedScene {
        /// The path of the included scene.
        path: String,
    },
    /// An error in the value of a field.
    #[error("In the field `{field}` of `{type_path}`: {error}")]
    InField {
        /// The path of the type that has the field.
        type_path: &'static str,
        /// The name or index of the field, after the variant for an enum.
        field: String,
        /// The error.
        error: Box<DynamicSceneErrorKind>,
    },
}

impl DynamicSceneErrorKind {
    /// Whether a field or variant that a scene uses is not part of the type.
    fn is_unknown_part(&self) -> bool {
        match self {
            Self::UnknownField { .. } | Self::UnknownVariant { .. } => true,
            Self::InField { error, .. } => error.is_unknown_part(),
            _ => false,
        }
    }
}

struct CandidateList<'a>(&'static str, &'a [&'static str]);

impl Display for CandidateList<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        if self.0.is_empty() || self.1.is_empty() {
            return Ok(());
        }
        write!(f, "{}: `{}`", self.0, self.1.join("`, `"))
    }
}

impl From<DynamicSceneErrorKind> for DynamicSceneError {
    fn from(kind: DynamicSceneErrorKind) -> Self {
        Self {
            location: None,
            kind,
        }
    }
}

impl DynamicSceneError {
    pub(crate) fn or_at(mut self, location: Option<Location>) -> Self {
        self.location = self.location.or(location);
        self
    }

    fn in_field(self, type_info: &TypeInfo, field: impl Into<String>) -> Self {
        Self {
            location: self.location,
            kind: DynamicSceneErrorKind::InField {
                type_path: type_info.type_path(),
                field: field.into(),
                error: Box::new(self.kind),
            },
        }
    }
}

type Result<T, E = DynamicSceneError> = core::result::Result<T, E>;

/// The fields that a struct or an enum variant has.
struct FieldInfos {
    form: &'static str,
    /// The name or index, the type path and the type of each field.
    infos: Vec<(Cow<'static, str>, &'static str, Option<&'static TypeInfo>)>,
}

impl FieldInfos {
    const NAMED: &'static str = "named fields";
    const UNNAMED: &'static str = "unnamed fields";
    const NONE: &'static str = "no fields that can be written";

    fn named<'a>(fields: impl Iterator<Item = &'a NamedField>) -> Self {
        Self {
            form: Self::NAMED,
            infos: fields
                .map(|field| (field.name().into(), field.type_path(), field.type_info()))
                .collect(),
        }
    }

    fn unnamed<'a>(fields: impl Iterator<Item = &'a UnnamedField>) -> Self {
        Self {
            form: Self::UNNAMED,
            infos: fields
                .map(|field| {
                    let name = field.index().to_string().into();
                    (name, field.type_path(), field.type_info())
                })
                .collect(),
        }
    }

    fn none() -> Self {
        Self {
            form: Self::NONE,
            infos: Vec::new(),
        }
    }
}

impl<'a> BsnConverter<'a> {
    /// Creates a converter that finds types in `type_registry` and loads assets with `load_from_path`.
    pub fn new(type_registry: &'a TypeRegistry, load_from_path: &'a mut dyn LoadFromPath) -> Self {
        Self {
            type_registry,
            load_from_path,
            add_asset_value: None,
            on_unknown: None,
        }
    }

    /// Calls `add` for each asset that is written in the scene as `asset_value(..)`. Without this they are errors.
    pub fn add_asset_values(mut self, add: &'a mut AddAssetValue<'a>) -> Self {
        self.add_asset_value = Some(add);
        self
    }

    /// Leaves out the fields that a type does not have and those with a variant that an enum does not have, and calls
    /// `on_unknown` for each of them.
    pub fn leave_out_unknown_fields(
        mut self,
        on_unknown: &'a mut dyn FnMut(DynamicSceneError),
    ) -> Self {
        self.on_unknown = Some(on_unknown);
        self
    }

    /// Converts a scene. The first entry that cannot be converted is an error.
    pub fn convert_scene(&mut self, bsn: &Bsn) -> Result<DynamicScene> {
        self.convert_scene_with(bsn, &mut |_, error| Err(error))
    }

    /// Converts a scene, and calls `on_error` for each entry that cannot be converted, including the entries of related
    /// entities. The entry is left out if `on_error` returns [`Ok`].
    pub fn convert_scene_with(
        &mut self,
        bsn: &Bsn,
        on_error: &mut dyn FnMut(&Commented<BsnEntry>, DynamicSceneError) -> Result<()>,
    ) -> Result<DynamicScene> {
        let mut scene = DynamicScene::default();
        for entry in &bsn.entries {
            let converted = match (&entry.node, scene.entries.is_empty()) {
                (BsnEntry::CachedScene(BsnScene::Asset(path)), false) => Err(DynamicSceneError {
                    location: entry.location,
                    kind: DynamicSceneErrorKind::LateCachedScene {
                        path: path.0.clone(),
                    },
                }),
                _ => self.convert_entry_with(entry, on_error),
            };
            match converted {
                Ok(entry) => scene.entries.push(entry),
                Err(error) => on_error(entry, error)?,
            }
        }
        Ok(scene)
    }

    /// Converts a single entry of a scene.
    pub fn convert_entry(&mut self, entry: &Commented<BsnEntry>) -> Result<DynamicSceneEntry> {
        self.convert_entry_with(entry, &mut |_, error| Err(error))
    }

    /// Converts a single entry of a scene. `on_error` is called for the entries of related entities, as in
    /// [`Self::convert_scene_with`].
    pub fn convert_entry_with(
        &mut self,
        entry: &Commented<BsnEntry>,
        on_error: &mut dyn FnMut(&Commented<BsnEntry>, DynamicSceneError) -> Result<()>,
    ) -> Result<DynamicSceneEntry> {
        let converted = match &entry.node {
            BsnEntry::Name(name) => Ok(DynamicSceneEntry::Name(Name::new(name.0.clone()))),
            BsnEntry::CachedScene(BsnScene::Asset(path)) => {
                asset_path(&path.0).map(|path| DynamicSceneEntry::CachedScene(path.into()))
            }
            BsnEntry::FromTemplatePatch(bsn_type) => self.convert_patch(bsn_type).map(|patch| {
                DynamicSceneEntry::Patch(DynamicPatch {
                    location: entry.location,
                    ..patch
                })
            }),
            BsnEntry::RelatedSceneList {
                relationship_target_path,
                scene_list,
            } => {
                self.relationship_target(relationship_target_path)
                    .and_then(|relationship_target| {
                        let scenes = scene_list
                            .0
                             .0
                            .iter()
                            .map(|scene| self.convert_scene_with(scene, on_error))
                            .collect::<Result<_>>()?;
                        Ok(DynamicSceneEntry::Related(DynamicRelatedScenes {
                            relationship_target,
                            scenes,
                        }))
                    })
            }
        };
        converted.map_err(|error| error.or_at(entry.location))
    }

    /// Finds the registered type that a path in a scene stands for.
    pub fn find_type(&self, path: &str) -> Result<&'a TypeRegistration, DynamicSceneErrorKind> {
        if let Some(registration) = self
            .type_registry
            .get_with_type_path(path)
            .or_else(|| self.type_registry.get_with_short_type_path(path))
        {
            return Ok(registration);
        }
        let parsed = path.parse::<Path>().ok();
        let last = parsed.as_ref().and_then(|path| path.segments.last());
        let has_generics = last.is_some_and(|last| !last.generics.is_empty());
        let mut named = self
            .type_registry
            .iter()
            .filter(|registration| {
                let table = registration.type_info().type_path_table();
                last.is_some_and(|last| table.ident() == Some(&last.ident.0))
            })
            .collect::<Vec<_>>();
        named.sort_unstable_by_key(|registration| registration.type_info().type_path());
        let matching = named.iter().copied().filter(|registration| {
            let table = registration.type_info().type_path_table();
            if !has_generics {
                return table.short_path() == path;
            }
            let full = table.path().parse::<Path>();
            full.is_ok_and(|full| parsed.as_ref().is_some_and(|path| path.is_path_of(&full)))
        });
        let matching = matching.collect::<Vec<_>>();
        let type_paths = |registrations: Vec<&TypeRegistration>| {
            let infos = registrations.iter().map(|it| it.type_info());
            infos.map(TypeInfo::type_path).collect()
        };
        let path = path.to_string();
        match matching.as_slice() {
            [registration] => Ok(registration),
            [] => Err(DynamicSceneErrorKind::UnknownType {
                path,
                candidates: type_paths(named),
            }),
            _ => Err(DynamicSceneErrorKind::AmbiguousType {
                path,
                candidates: type_paths(matching),
            }),
        }
    }

    fn relationship_target(&self, path: &Path) -> Result<ReflectRelationshipTarget> {
        let registration = self.find_type(&path.to_type_path())?;
        Ok(
            type_data::<ReflectRelationshipTarget>(registration, "ReflectRelationshipTarget")?
                .clone(),
        )
    }

    /// Converts a patch of a component.
    pub(crate) fn convert_patch(&mut self, bsn_type: &BsnType) -> Result<DynamicPatch> {
        let (registration, variant) = self.find_type_and_variant(bsn_type)?;
        if registration.contains::<ReflectRelationshipTarget>() {
            return Err(DynamicSceneErrorKind::MissingRelatedEntities {
                path: bsn_type.path.to_type_path(),
            }
            .into());
        }
        let (registration, source) =
            if let Some(from_template) = registration.data::<ReflectFromTemplate>() {
                let registration = self
                    .type_registry
                    .get(from_template.template_type_id())
                    .ok_or(DynamicSceneErrorKind::MissingRegistration {
                        type_path: from_template.template_type_name(),
                    })?;
                let template = type_data::<ReflectTemplate>(registration, "ReflectTemplate")?;
                (registration, TemplateSource::Template(template.clone()))
            } else {
                let component = type_data::<ReflectComponent>(registration, "ReflectComponent")?;
                let source = TemplateSource::Component {
                    component: component.clone(),
                    from_reflect: registration.data::<ReflectFromReflect>().cloned(),
                };
                (registration, source)
            };
        let from_ptr = type_data::<ReflectFromPtr>(registration, "ReflectFromPtr")?.clone();
        let default = registration.data::<ReflectDefault>().cloned();
        let mut value = self.convert_fields(
            &bsn_type.fields,
            variant.as_deref(),
            registration.type_info(),
        )?;
        if default.is_none() {
            let whole = value.build()?.try_into_reflect();
            value = DynamicValue::Whole(whole.expect("a component should be a whole value"));
        }
        Ok(DynamicPatch {
            type_id: registration.type_id(),
            from_ptr,
            source,
            default,
            value,
            location: None,
        })
    }

    /// Finds the registered type that a patch or value stands for, and the variant if its path ends with one.
    pub fn find_type_and_variant(
        &self,
        bsn_type: &BsnType,
    ) -> Result<(&'a TypeRegistration, Option<String>)> {
        let path = bsn_type.path.to_type_path();
        if let Some(variant) = &bsn_type.variant {
            return Ok((self.find_type(&path)?, Some(variant.0.clone())));
        }
        let error = match self.find_type(&path) {
            Ok(registration) => return Ok((registration, None)),
            Err(error) => error,
        };
        if let Some((enum_path, variant)) = bsn_type.path.split_variant() {
            match self.find_type(&enum_path.to_type_path()) {
                Ok(registration) => return Ok((registration, Some(variant.0.clone()))),
                Err(error @ DynamicSceneErrorKind::AmbiguousType { .. }) => {
                    return Err(error.into())
                }
                Err(_) => {}
            }
        }
        Err(error.into())
    }

    /// Converts the fields of a struct, or of an enum if there is a `variant`.
    fn convert_fields(
        &mut self,
        fields: &BsnFields,
        variant: Option<&str>,
        type_info: &'static TypeInfo,
    ) -> Result<DynamicValue> {
        let type_path = type_info.type_path();
        if let TypeInfo::Enum(info) = type_info {
            let variant = variant.ok_or(DynamicSceneErrorKind::MissingVariant { type_path })?;
            let variant =
                info.variant(variant)
                    .ok_or_else(|| DynamicSceneErrorKind::UnknownVariant {
                        type_path,
                        variant: variant.to_string(),
                    })?;
            let field_infos = match variant {
                VariantInfo::Struct(info) => FieldInfos::named(info.iter()),
                VariantInfo::Tuple(info) => FieldInfos::unnamed(info.iter()),
                VariantInfo::Unit(_) => FieldInfos::none(),
            };
            let fields = self.convert_field_list(fields, &field_infos, type_info, Some(variant))?;
            let mut defaults = Vec::new();
            for (index, (name, _, info)) in field_infos.infos.iter().enumerate() {
                if fields.iter().any(|(field, _)| *field == index) {
                    continue;
                }
                let default = info.and_then(|info| self.type_data(info)).ok_or_else(|| {
                    DynamicSceneErrorKind::MissingField {
                        type_path,
                        field: format!("{}.{name}", variant.name()),
                    }
                })?;
                defaults.push((index, default));
            }
            let value = DynamicValue::Enum(DynamicEnumValue {
                type_info,
                variant,
                fields,
                defaults,
                from_reflect: self.type_data(type_info),
            });
            value.check_build()?;
            return Ok(value);
        }
        if let Some(variant) = variant {
            return Err(DynamicSceneErrorKind::UnknownVariant {
                type_path,
                variant: variant.to_string(),
            }
            .into());
        }
        let field_infos = match type_info {
            TypeInfo::Struct(info) => FieldInfos::named(info.iter()),
            TypeInfo::TupleStruct(info) => FieldInfos::unnamed(info.iter()),
            _ => FieldInfos::none(),
        };
        Ok(DynamicValue::Struct(DynamicStructValue {
            type_info,
            fields: self.convert_field_list(fields, &field_infos, type_info, None)?,
            default: self.type_data(type_info),
            from_reflect: self.type_data(type_info),
        }))
    }

    fn convert_field_list(
        &mut self,
        fields: &BsnFields,
        field_infos: &FieldInfos,
        type_info: &'static TypeInfo,
        variant: Option<&VariantInfo>,
    ) -> Result<Vec<(usize, DynamicValue)>> {
        let type_path = type_info.type_path();
        let is_any_form = field_infos.infos.is_empty() && self.on_unknown.is_some();
        let is_form = |form| is_any_form || field_infos.form == form;
        let fields: Vec<(Cow<str>, &BsnValue, Option<Location>)> = match fields {
            BsnFields::Unit => Vec::new(),
            BsnFields::NamedFields(fields) if is_form(FieldInfos::NAMED) => fields
                .iter()
                .map(|field| (field.name.as_str().into(), &field.value, field.location))
                .collect(),
            BsnFields::UnnamedFields(fields) if is_form(FieldInfos::UNNAMED) => fields
                .iter()
                .enumerate()
                .map(|(index, field)| (index.to_string().into(), &field.node, field.location))
                .collect(),
            _ => {
                return Err(DynamicSceneErrorKind::WrongFields {
                    type_path,
                    expected: field_infos.form,
                }
                .into())
            }
        };
        let mut written = <HashSet<usize>>::default();
        fields
            .into_iter()
            .map(|(name, value, location)| {
                let index = field_infos
                    .infos
                    .iter()
                    .position(|(info, ..)| *info == name);
                let field = match variant {
                    Some(variant) => format!("{}.{name}", variant.name()),
                    None => name.into_owned(),
                };
                let Some(index) = index else {
                    return self.leave_out(DynamicSceneError {
                        location,
                        kind: DynamicSceneErrorKind::UnknownField { type_path, field },
                    });
                };
                if !written.insert(index) {
                    return Err(DynamicSceneError {
                        location,
                        kind: DynamicSceneErrorKind::DuplicateField { type_path, field },
                    });
                }
                let (_, field_type_path, info) = field_infos.infos[index];
                info.ok_or_else(|| wrong_value(field_type_path, value))
                    .and_then(|info| self.convert_value(value, info))
                    .and_then(|value| {
                        if variant.is_some() {
                            value.check_build()?;
                        }
                        Ok(Some((index, value)))
                    })
                    .map_err(|error| error.or_at(location).in_field(type_info, field))
                    .or_else(|error| self.leave_out(error))
            })
            .filter_map(Result::transpose)
            .collect()
    }

    /// Fails if the error is not about an unknown field or variant that is left out.
    fn leave_out<T>(&mut self, error: DynamicSceneError) -> Result<Option<T>> {
        match &mut self.on_unknown {
            Some(on_unknown) if error.kind.is_unknown_part() => {
                on_unknown(error);
                Ok(None)
            }
            _ => Err(error),
        }
    }

    fn convert_value(
        &mut self,
        value: &BsnValue,
        type_info: &'static TypeInfo,
    ) -> Result<DynamicValue> {
        let whole = |value: Box<dyn Reflect>| Ok(DynamicValue::Whole(value));
        match value {
            BsnValue::Type(bsn_type) => {
                if let Some((function, arguments)) = function_call(bsn_type)
                    && let Some((handle, handle_info)) = self.handle_type(type_info)
                {
                    if function != ASSET_VALUE {
                        let name = function.to_string();
                        return Err(DynamicSceneErrorKind::UnknownFunction { name }.into());
                    }
                    let value = self.convert_asset_value(arguments, &handle, handle_info)?;
                    return match self.type_data::<ReflectConvert>(type_info) {
                        Some(convert) => whole(
                            convert
                                .try_convert_from(value)
                                .unwrap_or_else(|value| value),
                        ),
                        None => whole(value),
                    };
                }
                return self.convert_type_value(value, bsn_type, type_info);
            }
            BsnValue::List(items) => {
                let item_info = match type_info {
                    TypeInfo::List(info) => info.item_info(),
                    TypeInfo::Array(info) => info.item_info(),
                    _ => None,
                };
                if let Some(item_info) = item_info {
                    return self.convert_list(items, item_info, type_info);
                }
            }
            BsnValue::String(string) => {
                if let Some(handle) = self.type_data::<ReflectHandle>(type_info) {
                    let handle_type_id = handle.asset_type_id();
                    let untyped = self
                        .load_from_path
                        .load_from_path_erased(handle_type_id, asset_path(string)?);
                    return whole(handle.typed(untyped));
                }
                if type_info.is::<Cow<'static, str>>() {
                    return whole(Box::new(Cow::<'static, str>::Owned(string.clone())));
                }
            }
            _ => {}
        }
        if let Some(value) = literal(value, type_info.type_id()) {
            return whole(value);
        }
        if let Some(input) = default_literal(value)
            && let Some(convert) = self.type_data::<ReflectConvert>(type_info)
            && let Ok(value) = convert.try_convert_from(input)
        {
            return whole(value);
        }
        self.convert_some(value, type_info)
            .unwrap_or_else(|| Err(wrong_value(type_info.type_path(), value)))
    }

    /// The [`Handle`](bevy_asset::Handle) that values of a type are, or can be converted from.
    fn handle_type(
        &self,
        type_info: &'static TypeInfo,
    ) -> Option<(ReflectHandle, &'static TypeInfo)> {
        if let Some(handle) = self.type_data(type_info) {
            return Some((handle, type_info));
        }
        let convert = self.type_data::<ReflectConvert>(type_info)?;
        convert.source_types().find_map(|source| {
            let registration = self.type_registry.get(source)?;
            let handle = registration.data::<ReflectHandle>()?;
            Some((handle.clone(), registration.type_info()))
        })
    }

    /// Like [`find_type_and_variant`](Self::find_type_and_variant). Of several types with a short type path, this finds the
    /// one that the asset can be made from.
    fn find_asset_source(
        &self,
        bsn_type: &BsnType,
        handle: &ReflectHandle,
    ) -> Result<(&'a TypeRegistration, Option<String>)> {
        self.find_type_and_variant(bsn_type).or_else(|error| {
            let DynamicSceneErrorKind::AmbiguousType { path, .. } = &error.kind else {
                return Err(error);
            };
            let Some(source) = handle.find_source(self.type_registry, path) else {
                return Err(error);
            };
            let is_whole = *path == bsn_type.path.to_type_path();
            let variant = match &bsn_type.variant {
                None if !is_whole => bsn_type.path.split_variant().map(|(_, variant)| variant),
                variant => variant.as_ref(),
            };
            Ok((source, variant.map(|variant| variant.0.clone())))
        })
    }

    /// Converts a value such as `Cuboid { half_size: Vec3 { x: 1.0, y: 1.0, z: 1.0 } }` to an asset of the type with the id
    /// `asset`. The value can have another type than the asset, see [`convert_to_asset`].
    pub fn convert_asset(&mut self, value: &BsnType, asset: TypeId) -> Result<Box<dyn Reflect>> {
        let (registration, variant) = self.find_type_and_variant(value)?;
        let type_info = registration.type_info();
        let value = self.convert_fields(&value.fields, variant.as_deref(), type_info)?;
        let wrong_asset = || DynamicSceneErrorKind::WrongAssetType {
            type_path: type_info.type_path(),
            expected: self
                .type_registry
                .get_type_info(asset)
                .map_or("", TypeInfo::type_path),
        };
        let value = value.build()?.try_into_reflect();
        let value = value.map_err(|_| wrong_asset())?;
        Ok(convert_to_asset(self.type_registry, asset, value).map_err(|_| wrong_asset())?)
    }

    /// Adds the asset in `asset_value(..)` and returns its handle.
    fn convert_asset_value(
        &mut self,
        arguments: &[Commented<BsnValue>],
        handle: &ReflectHandle,
        handle_info: &'static TypeInfo,
    ) -> Result<Box<dyn Reflect>> {
        let [argument] = arguments else {
            let found = arguments.len();
            return Err(DynamicSceneErrorKind::WrongArguments { found }.into());
        };
        let asset = handle.asset_type_id();
        let at =
            |error: DynamicSceneErrorKind| DynamicSceneError::from(error).or_at(argument.location);
        let wrong_asset = |type_path| {
            let handle = handle_info.type_path();
            at(DynamicSceneErrorKind::WrongAsset { type_path, handle })
        };
        let value = match &argument.node {
            BsnValue::Type(bsn_type) => {
                let found = self.find_asset_source(bsn_type, handle);
                let (registration, variant) =
                    found.map_err(|error| error.or_at(argument.location))?;
                let type_info = registration.type_info();
                if !handle.can_be_made_from(self.type_registry, registration.type_id()) {
                    return Err(wrong_asset(type_info.type_path()));
                }
                self.convert_fields(&bsn_type.fields, variant.as_deref(), type_info)
            }
            value => match self.type_registry.get_type_info(asset) {
                Some(type_info) => self.convert_value(value, type_info),
                None => Err(wrong_value(handle_info.type_path(), value)),
            },
        };
        let value = value.map_err(|error| error.or_at(argument.location))?;
        let value = value.build().map_err(at)?;
        let value = value.try_into_reflect().map_err(|value| {
            wrong_asset(
                value
                    .get_represented_type_info()
                    .map_or("", TypeInfo::type_path),
            )
        })?;
        let Some(add) = &mut self.add_asset_value else {
            return Err(at(DynamicSceneErrorKind::NoAssetValues));
        };
        match add(handle, value) {
            Ok(untyped) => Ok(handle.typed(untyped)),
            Err(value) => Err(wrong_asset(value.reflect_type_info().type_path())),
        }
    }

    /// Converts a value to an [`Option`] that has the value, if the type is an [`Option`].
    fn convert_some(
        &mut self,
        value: &BsnValue,
        type_info: &'static TypeInfo,
    ) -> Option<Result<DynamicValue>> {
        let TypeInfo::Enum(info) = type_info else {
            return None;
        };
        if !is_core_enum(type_info) {
            return None;
        }
        let variant = info.variant("Some")?;
        let VariantInfo::Tuple(some) = variant else {
            return None;
        };
        let item_info = some.field_at(0)?.type_info()?;
        Some(self.convert_value(value, item_info).and_then(|value| {
            value.check_build()?;
            Ok(DynamicValue::Enum(DynamicEnumValue {
                type_info,
                variant,
                fields: vec![(0, value)],
                defaults: Vec::new(),
                from_reflect: self.type_data(type_info),
            }))
        }))
    }

    fn convert_type_value(
        &mut self,
        value: &BsnValue,
        bsn_type: &BsnType,
        type_info: &'static TypeInfo,
    ) -> Result<DynamicValue> {
        let path = bsn_type.path.to_type_path();
        let is_type = |path: &str| {
            let table = type_info.type_path_table();
            path == table.path()
                || path == table.short_path()
                || Some(path) == table.ident()
                || self
                    .find_type(path)
                    .is_ok_and(|registration| registration.type_id() == type_info.type_id())
        };
        if let TypeInfo::Enum(info) = type_info
            && bsn_type.variant.is_none()
        {
            let variant = match bsn_type.path.split_variant() {
                Some((path, variant)) => is_type(&path.to_type_path()).then(|| variant.0.clone()),
                None => is_core_enum(type_info).then(|| path.clone()),
            };
            if let Some(variant) = variant
                && (info.contains_variant(&variant) || !is_core_enum(type_info))
            {
                return self.convert_fields(&bsn_type.fields, Some(&variant), type_info);
            }
        }
        let has_fields = matches!(
            type_info,
            TypeInfo::Struct(_) | TypeInfo::TupleStruct(_) | TypeInfo::Enum(_)
        );
        if !has_fields || !is_type(&path) {
            return self
                .convert_some(value, type_info)
                .unwrap_or_else(|| Err(wrong_value(type_info.type_path(), value)));
        }
        let variant = bsn_type.variant.as_ref().map(|variant| variant.0.as_str());
        self.convert_fields(&bsn_type.fields, variant, type_info)
    }

    fn convert_list(
        &mut self,
        items: &[Commented<BsnValue>],
        item_info: &'static TypeInfo,
        type_info: &'static TypeInfo,
    ) -> Result<DynamicValue> {
        let mut values = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let value = self.convert_value(item, item_info).map_err(|error| {
                error
                    .or_at(item.location)
                    .in_field(type_info, index.to_string())
            })?;
            values.push(value);
        }
        if let TypeInfo::Array(info) = type_info {
            if values.len() != info.capacity() {
                return Err(DynamicSceneErrorKind::WrongLength {
                    type_path: type_info.type_path(),
                    expected: info.capacity(),
                    found: values.len(),
                }
                .into());
            }
            return Ok(DynamicValue::Array(values));
        }
        let mut list = DynamicList::default();
        for (index, value) in values.into_iter().enumerate() {
            list.push_box(value.build().map_err(|error| {
                DynamicSceneError::from(error)
                    .or_at(items[index].location)
                    .in_field(type_info, index.to_string())
            })?);
        }
        Ok(DynamicValue::Whole(from_reflect(
            type_info,
            &self.type_data(type_info),
            &list,
        )?))
    }

    fn type_data<T: TypeData + Clone>(&self, type_info: &TypeInfo) -> Option<T> {
        self.type_registry
            .get_type_data::<T>(type_info.type_id())
            .cloned()
    }
}

fn type_data<'a, T: TypeData>(
    registration: &'a TypeRegistration,
    name: &'static str,
) -> Result<&'a T, DynamicSceneErrorKind> {
    registration
        .data::<T>()
        .ok_or_else(|| DynamicSceneErrorKind::MissingTypeData {
            type_path: registration.type_info().type_path(),
            type_data: name,
        })
}

const ASSET_VALUE: &str = "asset_value";

/// The name and the arguments of a value that is written like a call of a function.
fn function_call(bsn_type: &BsnType) -> Option<(&str, &[Commented<BsnValue>])> {
    let [segment] = bsn_type.path.segments.as_slice() else {
        return None;
    };
    let name = segment.ident.0.as_str();
    match &bsn_type.fields {
        BsnFields::UnnamedFields(fields) if name.starts_with(char::is_lowercase) => {
            Some((name, fields))
        }
        _ => None,
    }
}

fn asset_path(path: &str) -> Result<AssetPath<'static>> {
    match AssetPath::try_parse(path) {
        Ok(path) => Ok(path.into_owned()),
        Err(error) => Err(DynamicSceneErrorKind::InvalidAssetPath {
            path: path.to_string(),
            error,
        }
        .into()),
    }
}

/// Whether the variants of an enum can be written without the enum, like `Some` and `None`.
fn is_core_enum(type_info: &TypeInfo) -> bool {
    let table = type_info.type_path_table();
    table.crate_name() == Some("core") && matches!(table.ident(), Some("Option" | "Result"))
}

fn literal(value: &BsnValue, type_id: TypeId) -> Option<Box<dyn Reflect>> {
    macro_rules! int {
        ($value:expr, $($int:ty),*) => {
            $(if type_id == TypeId::of::<$int>() {
                return Some(Box::new(<$int>::try_from($value).ok()?));
            })*
        };
    }
    match value {
        BsnValue::Int(value) => {
            int!(*value, i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);
        }
        BsnValue::Float(value) if type_id == TypeId::of::<f32>() => {
            let number = *value as f32;
            let is_in_range = number.is_finite() && (number != 0.0 || *value == 0.0);
            return is_in_range.then(|| Box::new(number) as Box<dyn Reflect>);
        }
        BsnValue::Float(value) if type_id == TypeId::of::<f64>() => {
            return Some(Box::new(*value));
        }
        BsnValue::Bool(value) if type_id == TypeId::of::<bool>() => {
            return Some(Box::new(*value));
        }
        BsnValue::String(value) if type_id == TypeId::of::<String>() => {
            return Some(Box::new(value.clone()));
        }
        _ => {}
    }
    None
}

/// The value of a literal as the type that is used for conversions to other types.
fn default_literal(value: &BsnValue) -> Option<Box<dyn Reflect>> {
    let type_id = match value {
        BsnValue::Int(_) => TypeId::of::<i32>(),
        BsnValue::Float(_) => TypeId::of::<f32>(),
        BsnValue::Bool(_) => TypeId::of::<bool>(),
        BsnValue::String(_) => TypeId::of::<String>(),
        BsnValue::Type(_) | BsnValue::List(_) => return None,
    };
    literal(value, type_id)
}

fn wrong_value(expected: &'static str, value: &BsnValue) -> DynamicSceneError {
    let found = match value {
        BsnValue::Float(value) => format!("the number `{value:?}`"),
        BsnValue::Int(value) => format!("the integer `{value}`"),
        BsnValue::Bool(value) => format!("`{value}`"),
        BsnValue::String(value) => format!("the string {value:?}"),
        BsnValue::Type(value) if function_call(value).is_some() => {
            format!("the function `{}`", value.path.to_type_path())
        }
        BsnValue::Type(value) => format!("the path `{}`", value.path.to_type_path()),
        BsnValue::List(_) => "a list".to_string(),
    };
    DynamicSceneErrorKind::WrongValue { expected, found }.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_asset::UntypedHandle;
    use bevy_bsn::{parse_stream::ParseStream, span::Span, types::BsnRoot};
    use bevy_ecs::prelude::*;
    use bevy_reflect::{FromReflect, Reflect};

    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    struct Known(u32);

    struct NoAssets;

    impl LoadFromPath for NoAssets {
        fn load_from_path_erased(&mut self, _: TypeId, path: AssetPath<'static>) -> UntypedHandle {
            panic!("{path} should not be loaded");
        }
    }

    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    enum Choice {
        #[default]
        First,
        Second,
    }

    #[derive(Component, Reflect)]
    #[reflect(Component)]
    struct Holder<T: bevy_reflect::TypePath + Send + Sync + Default> {
        value: T,
    }

    #[derive(Reflect, Default)]
    enum Maybe<T: Default> {
        #[default]
        Nothing,
        Just(T),
    }

    mod other {
        #[derive(bevy_reflect::Reflect, Default)]
        pub struct Known;
    }

    #[test]
    fn finds_types_with_generic_arguments() {
        let mut type_registry = TypeRegistry::default();
        type_registry.register::<Holder<f32>>();
        type_registry.register::<Holder<Maybe<Known>>>();
        type_registry.register::<Holder<other::Known>>();
        let mut assets = NoAssets;
        let converter = BsnConverter::new(&type_registry, &mut assets);
        let find = |path: &str| {
            let patch = BsnType::path(path.parse::<Path>().unwrap());
            let found = converter.find_type_and_variant(&patch);
            found.map(|(registration, variant)| (registration.type_id(), variant))
        };
        let own = concat!(module_path!(), "::");
        let nested = TypeId::of::<Holder<Maybe<Known>>>();
        for path in [
            "Holder<Maybe<Known>>".to_string(),
            format!("{own}Holder<Maybe<Known>>"),
            format!("Holder<Maybe<{own}Known>>"),
            format!("{own}Holder::<{own}Maybe::<{own}Known>>"),
        ] {
            assert_eq!(find(&path).unwrap(), (nested, None), "{path}");
        }
        assert_eq!(
            find("Maybe<Known>::Just").unwrap(),
            (TypeId::of::<Maybe<Known>>(), Some("Just".to_string()))
        );
        assert_eq!(
            find("Holder<Known>").unwrap(),
            (TypeId::of::<Holder<other::Known>>(), None)
        );
        let error = find("Holder").unwrap_err().to_string();
        assert!(
            error.starts_with(
                "The type `Holder` is not registered. Registered types with that name: `"
            ),
            "{error}"
        );
        assert!(error.contains("Holder<f32>`"), "{error}");
    }

    #[test]
    fn finds_the_type_and_variant_of_a_patch() {
        let mut type_registry = TypeRegistry::default();
        type_registry.register::<Known>();
        type_registry.register::<Choice>();
        let mut assets = NoAssets;
        let converter = BsnConverter::new(&type_registry, &mut assets);
        let find = |path: &str| {
            let path = path.split("::").map(Into::into).collect::<Vec<_>>();
            let (registration, variant) =
                converter.find_type_and_variant(&BsnType::path(path)).ok()?;
            Some((registration.type_id(), variant))
        };
        assert_eq!(find("Known"), Some((TypeId::of::<Known>(), None)));
        assert_eq!(
            find("Choice::Second"),
            Some((TypeId::of::<Choice>(), Some("Second".into())))
        );
        assert_eq!(find("Gone"), None);
    }

    #[test]
    fn entries_that_cannot_be_converted_can_be_left_out() {
        let mut type_registry = TypeRegistry::default();
        type_registry.register::<Known>();
        type_registry.register::<Children>();
        let text = "Gone Known(1)\nChildren [\n    Lost { a: 1 } Known(2)\n    --\n    Gone\n]\nOther [ Known(3) ]";
        let bsn = ParseStream::from(Span::from(text))
            .parse::<BsnRoot>()
            .unwrap()
            .0;

        let mut assets = NoAssets;
        let mut converter = BsnConverter::new(&type_registry, &mut assets);
        let error = converter.convert_scene(&bsn).err().unwrap();
        assert_eq!(
            error.to_string(),
            "The type `Gone` is not registered. Line 1, column 1"
        );

        let mut left_out = Vec::new();
        let scene = converter
            .convert_scene_with(&bsn, &mut |entry, error| match error.kind {
                DynamicSceneErrorKind::UnknownType { path, .. } => {
                    left_out.push((path, entry.location.unwrap().line));
                    Ok(())
                }
                _ => Err(error),
            })
            .unwrap();
        assert_eq!(
            left_out,
            [
                ("Gone".to_string(), 1),
                ("Lost".to_string(), 3),
                ("Gone".to_string(), 5),
                ("Other".to_string(), 7)
            ]
        );
        let [DynamicSceneEntry::Patch(_), DynamicSceneEntry::Related(children)] =
            scene.entries.as_slice()
        else {
            panic!("the known entries should be converted");
        };
        assert_eq!(children.scenes.len(), 2);
        assert_eq!(children.scenes[0].entries.len(), 1);
        assert!(children.scenes[1].entries.is_empty());
    }

    #[derive(Component, Reflect, Default, PartialEq, Debug)]
    #[reflect(Component, Default)]
    struct Lamp {
        power: f32,
        mood: Mood,
        bulbs: Vec<Bulb>,
    }

    #[derive(Reflect, Default, PartialEq, Debug)]
    #[reflect(Default)]
    struct Bulb {
        size: f32,
    }

    #[derive(Reflect, Default, PartialEq, Debug)]
    #[reflect(Default)]
    enum Mood {
        #[default]
        Calm,
        Warm,
    }

    #[test]
    fn unknown_fields_and_variants_can_be_left_out() {
        let mut type_registry = TypeRegistry::default();
        type_registry.register::<Lamp>();
        let left_out = |text: &str| {
            let mut text = ParseStream::from(Span::from(text));
            let bsn = text.parse::<BsnRoot>().unwrap().0;
            let mut left_out = Vec::new();
            let mut on_unknown = |error: DynamicSceneError| left_out.push(error.to_string());
            let mut assets = NoAssets;
            let converter = BsnConverter::new(&type_registry, &mut assets);
            let mut converter = converter.leave_out_unknown_fields(&mut on_unknown);
            let BsnEntry::FromTemplatePatch(patch) = &bsn.entries[0].node else {
                panic!("the text should be a component");
            };
            let value = converter.convert_patch(patch).and_then(|patch| {
                let value = patch.value.build()?;
                Ok(Lamp::from_reflect(&*value).unwrap())
            });
            (value.map_err(|error| error.to_string()), left_out)
        };

        let (lamp, messages) = left_out(
            "Lamp { soft: true, power: 2.0, mood: Mood::Cold, bulbs: [Bulb { size: 3.0, glow: 1.0 }] }",
        );
        let lamp = lamp.unwrap();
        assert_eq!((lamp.power, lamp.mood), (2.0, Mood::Calm));
        assert_eq!(lamp.bulbs, [Bulb { size: 3.0 }]);
        assert_eq!(messages.len(), 3, "{messages:?}");
        assert!(messages[0].contains("has no field `soft`. Line 1, column"));
        assert!(messages[1].contains("has no variant `Cold`"));
        assert!(messages[2].contains("has no field `glow`"));

        let (lamp, messages) = left_out("Lamp { soft: true, power: true }");
        assert!(lamp.unwrap_err().contains("In the field `power`"));
        assert_eq!(messages.len(), 1);
    }
}
