use crate::{
    CachedSceneAsset, DynamicSceneError, DynamicSceneErrorKind, ResolveContext, ResolveSceneError,
    ResolvedScene, Scene, SceneDependencies, SceneOrigin,
};
use bevy_bsn::types::Location;
use bevy_ecs::{
    bundle::BundleWriter,
    error::BevyError,
    name::Name,
    reflect::{ReflectComponent, ReflectRelationshipTarget, ReflectTemplate},
    template::{ErasedTemplate, TemplateContext},
};
use bevy_reflect::{
    array::DynamicArray,
    enums::{DynamicEnum, DynamicVariant, VariantInfo},
    std_traits::ReflectDefault,
    structs::DynamicStruct,
    tuple::DynamicTuple,
    tuple_struct::DynamicTupleStruct,
    PartialReflect, Reflect, ReflectFromPtr, ReflectFromReflect, ReflectMut, TypeInfo,
};
use core::any::{Any, TypeId};

/// A [`Scene`] that is put together at runtime. This is what a `.bsn` file is loaded as.
///
/// See [`BsnConverter`](crate::BsnConverter) for a way to create one from parsed BSN.
#[derive(Default)]
pub struct DynamicScene {
    /// The entries of the scene, in the order they are applied.
    pub entries: Vec<DynamicSceneEntry>,
}

/// An entry of a [`DynamicScene`].
pub enum DynamicSceneEntry {
    /// Sets the [`Name`] of the entity.
    Name(Name),
    /// Includes another scene asset.
    CachedScene(CachedSceneAsset),
    /// Adds a component, or patches it if the entity already has it.
    Patch(DynamicPatch),
    /// Adds related entities, such as children.
    Related(DynamicRelatedScenes),
    /// Sets the [`SceneOrigin`] of the entity.
    Origin(SceneOrigin),
}

impl Scene for DynamicScene {
    fn resolve(
        self,
        context: &mut ResolveContext,
        scene: &mut ResolvedScene,
    ) -> Result<(), ResolveSceneError> {
        for entry in self.entries {
            entry.resolve(context, scene)?;
        }
        Ok(())
    }

    fn register_dependencies(&self, dependencies: &mut SceneDependencies) {
        for entry in &self.entries {
            entry.register_dependencies(dependencies);
        }
    }
}

impl Scene for DynamicSceneEntry {
    fn resolve(
        self,
        context: &mut ResolveContext,
        scene: &mut ResolvedScene,
    ) -> Result<(), ResolveSceneError> {
        match self {
            Self::Name(name) => {
                *scene.get_or_insert_template::<Name>() = name;
                Ok(())
            }
            Self::CachedScene(cached) => cached.resolve(context, scene),
            Self::Patch(patch) => patch.resolve(context, scene),
            Self::Related(related) => related.resolve(context, scene),
            Self::Origin(origin) => {
                origin.replace(scene.get_or_insert_template::<SceneOrigin>());
                Ok(())
            }
        }
    }

    fn register_dependencies(&self, dependencies: &mut SceneDependencies) {
        match self {
            Self::CachedScene(cached) => cached.register_dependencies(dependencies),
            Self::Related(related) => related.register_dependencies(dependencies),
            Self::Name(_) | Self::Patch(_) | Self::Origin(_) => {}
        }
    }
}

/// Related entities in a [`DynamicScene`].
pub struct DynamicRelatedScenes {
    /// The relationship between the entity and the related entities.
    pub(crate) relationship_target: ReflectRelationshipTarget,
    /// The scenes of the related entities.
    pub(crate) scenes: Vec<DynamicScene>,
}

impl Scene for DynamicRelatedScenes {
    fn resolve(
        self,
        context: &mut ResolveContext,
        scene: &mut ResolvedScene,
    ) -> Result<(), ResolveSceneError> {
        let related =
            scene.get_or_insert_reflected_related_resolved_scenes(&self.relationship_target);
        for scene in self.scenes {
            let mut resolved_scene = ResolvedScene::default();
            scene.resolve(context, &mut resolved_scene)?;
            related.scenes.push(resolved_scene);
        }
        Ok(())
    }

    fn register_dependencies(&self, dependencies: &mut SceneDependencies) {
        for scene in &self.scenes {
            scene.register_dependencies(dependencies);
        }
    }
}

/// A patch of a component in a [`DynamicScene`]. Fields that are not part of the patch keep their value, or get their
/// default value if the entity does not have the component yet.
pub struct DynamicPatch {
    /// The type of the template, or of the component if it is its own template.
    pub(crate) type_id: TypeId,
    pub(crate) from_ptr: ReflectFromPtr,
    pub(crate) source: TemplateSource,
    /// Creates the value to patch. If this is `None`, `value` is a whole value.
    pub(crate) default: Option<ReflectDefault>,
    pub(crate) value: DynamicValue,
    pub(crate) location: Option<Location>,
}

/// How a reflected value becomes an [`ErasedTemplate`].
pub(crate) enum TemplateSource {
    Template(ReflectTemplate),
    Component {
        component: ReflectComponent,
        from_reflect: Option<ReflectFromReflect>,
    },
}

impl Scene for DynamicPatch {
    fn resolve(
        self,
        _context: &mut ResolveContext,
        scene: &mut ResolvedScene,
    ) -> Result<(), ResolveSceneError> {
        let Self {
            type_id,
            from_ptr,
            source,
            default,
            value,
            location,
        } = self;
        let error = |kind| DynamicSceneError { location, kind };
        let (initial, patch) = match &default {
            Some(default) => (default.default(), Some(value)),
            None => {
                let value = value.build().map_err(error)?.try_into_reflect();
                (value.expect("a component should be a whole value"), None)
            }
        };
        let mut initial = Some(initial);
        let template = scene.get_or_insert_erased_template(type_id, || {
            source.into_erased(initial.take().unwrap(), default)
        });
        let template = from_ptr
            .as_reflect_mut(template.as_any_mut())
            .expect("the template should have the type it is stored with");
        match (patch, initial) {
            (Some(patch), _) => patch.apply(template).map_err(error)?,
            (None, Some(value)) => template
                .set(value)
                .expect("the value should have the type of the template"),
            (None, None) => {}
        }
        Ok(())
    }
}

impl TemplateSource {
    fn into_erased(
        self,
        value: Box<dyn Reflect>,
        default: Option<ReflectDefault>,
    ) -> Box<dyn ErasedTemplate> {
        match self {
            Self::Template(template) => template
                .into_erased(value)
                .expect("the value should have the type of the template"),
            Self::Component {
                component,
                from_reflect,
            } => Box::new(ReflectedComponent {
                value,
                component,
                from_reflect,
                default,
            }),
        }
    }
}

/// A component value that acts as the template of the component. This is the counterpart of the [`Template`] impl for types
/// that are [`Clone`], for components that are only known through reflection.
///
/// [`Template`]: bevy_ecs::template::Template
struct ReflectedComponent {
    value: Box<dyn Reflect>,
    component: ReflectComponent,
    from_reflect: Option<ReflectFromReflect>,
    default: Option<ReflectDefault>,
}

impl ReflectedComponent {
    fn clone_value(&self) -> Box<dyn Reflect> {
        if let Ok(value) = self.value.reflect_clone() {
            return value;
        }
        let value = self.value.as_partial_reflect();
        if let Some(value) = self
            .from_reflect
            .as_ref()
            .and_then(|from_reflect| from_reflect.from_reflect(value))
        {
            return value;
        }
        let mut clone = self
            .default
            .as_ref()
            .expect("a component without a reflected default should have a reflected `FromReflect`")
            .default();
        clone.apply(value);
        clone
    }
}

impl ErasedTemplate for ReflectedComponent {
    unsafe fn apply(
        &self,
        context: &mut TemplateContext,
        bundle_writer: &mut BundleWriter,
    ) -> Result<(), BevyError> {
        let value = self.clone_value();
        context.entity.world_scope(|world| {
            // SAFETY: the caller always uses `bundle_writer` with the World of `context`
            unsafe {
                self.component.push_to_bundle(world, bundle_writer, value);
            }
        });
        Ok(())
    }

    fn clone_template(&self) -> Box<dyn ErasedTemplate> {
        Box::new(Self {
            value: self.clone_value(),
            component: self.component.clone(),
            from_reflect: self.from_reflect.clone(),
            default: self.default.clone(),
        })
    }

    fn component_type_id(&self) -> Option<TypeId> {
        Some(self.value.as_any().type_id())
    }

    fn as_any(&self) -> &dyn Any {
        self.value.as_any()
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self.value.as_any_mut()
    }
}

/// A value for a part of a component.
pub(crate) enum DynamicValue {
    /// Replaces the value.
    Whole(Box<dyn Reflect>),
    /// Sets some fields of a struct or tuple struct.
    Struct(DynamicStructValue),
    /// Sets the variant of an enum and some of its fields.
    Enum(DynamicEnumValue),
    /// Sets all items of an array.
    Array(Vec<DynamicValue>),
}

pub(crate) struct DynamicStructValue {
    pub type_info: &'static TypeInfo,
    pub fields: Vec<(usize, DynamicValue)>,
    pub default: Option<ReflectDefault>,
    pub from_reflect: Option<ReflectFromReflect>,
}

pub(crate) struct DynamicEnumValue {
    pub type_info: &'static TypeInfo,
    pub variant: &'static VariantInfo,
    pub fields: Vec<(usize, DynamicValue)>,
    /// Creates the fields that are not in `fields` if the enum has another variant.
    pub defaults: Vec<(usize, ReflectDefault)>,
    pub from_reflect: Option<ReflectFromReflect>,
}

impl DynamicValue {
    /// Changes `target`, which must be of the type that this value was created for.
    pub fn apply(self, target: &mut dyn PartialReflect) -> Result<(), DynamicSceneErrorKind> {
        match self {
            Self::Whole(value) => target
                .try_as_reflect_mut()
                .and_then(|target| target.set(value).ok())
                .expect("the value should have the type of the field"),
            Self::Struct(value) if value.fields.is_empty() => {}
            Self::Struct(value) => match target.reflect_mut() {
                ReflectMut::Struct(target) => {
                    for (index, value) in value.fields {
                        value.apply(target.field_at_mut(index).unwrap())?;
                    }
                }
                ReflectMut::TupleStruct(target) => {
                    for (index, value) in value.fields {
                        value.apply(target.field_mut(index).unwrap())?;
                    }
                }
                _ => unreachable!("the type info should match the value"),
            },
            Self::Array(values) => {
                let ReflectMut::Array(target) = target.reflect_mut() else {
                    unreachable!("the type info should match the value")
                };
                for (index, value) in values.into_iter().enumerate() {
                    value.apply(target.get_mut(index).unwrap())?;
                }
            }
            Self::Enum(value) => {
                let ReflectMut::Enum(target_enum) = target.reflect_mut() else {
                    unreachable!("the type info should match the value")
                };
                if target_enum.variant_name() == value.variant.name() {
                    for (index, value) in value.fields {
                        value.apply(target_enum.field_at_mut(index).unwrap())?;
                    }
                } else {
                    Self::Whole(value.build()?).apply(target)?;
                }
            }
        }
        Ok(())
    }

    /// Checks whether [`Self::build`] can create the value.
    pub fn check_build(&self) -> Result<(), DynamicSceneErrorKind> {
        match self {
            Self::Whole(_) => Ok(()),
            Self::Struct(value) => value.check_build(),
            Self::Enum(value) => check_from_reflect(value.type_info, &value.from_reflect),
            Self::Array(values) => values.iter().try_for_each(Self::check_build),
        }
    }

    /// Creates a value that does not depend on an existing one. An array becomes a [`DynamicArray`], as there is no general
    /// way to create the actual array.
    pub fn build(self) -> Result<Box<dyn PartialReflect>, DynamicSceneErrorKind> {
        Ok(match self {
            Self::Whole(value) => value.into_partial_reflect(),
            Self::Struct(value) => value.build()?.into_partial_reflect(),
            Self::Enum(value) => value.build()?.into_partial_reflect(),
            Self::Array(values) => {
                let values = values
                    .into_iter()
                    .map(Self::build)
                    .collect::<Result<_, _>>()?;
                Box::new(DynamicArray::new(values))
            }
        })
    }
}

impl DynamicStructValue {
    fn check_build(&self) -> Result<(), DynamicSceneErrorKind> {
        if self.default.is_some() {
            return Ok(());
        }
        let name = |index| match self.type_info {
            TypeInfo::Struct(info) => info.field_at(index).map(|field| field.name().to_string()),
            TypeInfo::TupleStruct(info) => info.field_at(index).map(|_| index.to_string()),
            _ => None,
        };
        for (index, field) in (0..).map_while(|index| Some((index, name(index)?))) {
            let Some((_, value)) = self.fields.iter().find(|(field, _)| *field == index) else {
                return Err(DynamicSceneErrorKind::MissingField {
                    type_path: self.type_info.type_path(),
                    field,
                });
            };
            value.check_build()?;
        }
        check_from_reflect(self.type_info, &self.from_reflect)
    }

    fn build(self) -> Result<Box<dyn Reflect>, DynamicSceneErrorKind> {
        if let Some(default) = &self.default {
            let mut value = default.default();
            DynamicValue::Struct(self).apply(value.as_partial_reflect_mut())?;
            return Ok(value);
        }
        match self.type_info {
            TypeInfo::Struct(info) => {
                let fields =
                    build_fields(self.type_info, info.field_len(), self.fields, |index| {
                        info.field_at(index).unwrap().name().to_string()
                    })?;
                let mut value = DynamicStruct::default();
                for (index, field) in fields.into_iter().enumerate() {
                    value.insert_boxed(info.field_at(index).unwrap().name(), field);
                }
                from_reflect(self.type_info, &self.from_reflect, &value)
            }
            TypeInfo::TupleStruct(info) => {
                let fields =
                    build_fields(self.type_info, info.field_len(), self.fields, |index| {
                        index.to_string()
                    })?;
                let mut value = DynamicTupleStruct::default();
                for field in fields {
                    value.insert_boxed(field);
                }
                from_reflect(self.type_info, &self.from_reflect, &value)
            }
            type_info => Err(DynamicSceneErrorKind::CannotConstruct {
                type_path: type_info.type_path(),
            }),
        }
    }
}

impl DynamicEnumValue {
    fn build(mut self) -> Result<Box<dyn Reflect>, DynamicSceneErrorKind> {
        let variant_name = self.variant.name();
        for (index, default) in self.defaults {
            self.fields
                .push((index, DynamicValue::Whole(default.default())));
        }
        let variant = match self.variant {
            VariantInfo::Struct(info) => {
                let fields =
                    build_fields(self.type_info, info.field_len(), self.fields, |index| {
                        format!("{variant_name}.{}", info.field_at(index).unwrap().name())
                    })?;
                let mut value = DynamicStruct::default();
                for (index, field) in fields.into_iter().enumerate() {
                    value.insert_boxed(info.field_at(index).unwrap().name(), field);
                }
                DynamicVariant::Struct(value)
            }
            VariantInfo::Tuple(info) => {
                let fields =
                    build_fields(self.type_info, info.field_len(), self.fields, |index| {
                        format!("{variant_name}.{index}")
                    })?;
                let mut value = DynamicTuple::default();
                for field in fields {
                    value.insert_boxed(field);
                }
                DynamicVariant::Tuple(value)
            }
            VariantInfo::Unit(_) => DynamicVariant::Unit,
        };
        from_reflect(
            self.type_info,
            &self.from_reflect,
            &DynamicEnum::new(variant_name, variant),
        )
    }
}

/// Builds the fields of a value in the order of their index.
fn build_fields(
    type_info: &'static TypeInfo,
    len: usize,
    fields: Vec<(usize, DynamicValue)>,
    name: impl Fn(usize) -> String,
) -> Result<Vec<Box<dyn PartialReflect>>, DynamicSceneErrorKind> {
    let mut built = core::iter::repeat_with(|| None)
        .take(len)
        .collect::<Vec<_>>();
    for (index, value) in fields {
        built[index] = Some(value.build()?);
    }
    built
        .into_iter()
        .enumerate()
        .map(|(index, field)| {
            field.ok_or_else(|| DynamicSceneErrorKind::MissingField {
                type_path: type_info.type_path(),
                field: name(index),
            })
        })
        .collect()
}

fn check_from_reflect(
    type_info: &'static TypeInfo,
    from_reflect: &Option<ReflectFromReflect>,
) -> Result<(), DynamicSceneErrorKind> {
    if from_reflect.is_some() {
        return Ok(());
    }
    Err(DynamicSceneErrorKind::CannotConstruct {
        type_path: type_info.type_path(),
    })
}

pub(crate) fn from_reflect(
    type_info: &'static TypeInfo,
    from_reflect: &Option<ReflectFromReflect>,
    value: &dyn PartialReflect,
) -> Result<Box<dyn Reflect>, DynamicSceneErrorKind> {
    from_reflect
        .as_ref()
        .and_then(|from_reflect| from_reflect.from_reflect(value))
        .ok_or_else(|| DynamicSceneErrorKind::CannotConstruct {
            type_path: type_info.type_path(),
        })
}
