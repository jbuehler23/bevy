use crate::{
    asset_values::{has_asset_value, AssetValues},
    described::{component_mistake, is_relationship_target, read_component, FindError},
    edit::{is_entry_of, SceneComponent},
    value_text, DescribedPart, SceneNode, SceneTypes,
};
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use bevy_asset::{AssetId, AssetPath, AssetServer, Assets, Handle, LoadState};
use bevy_bsn::types::{Bsn, BsnEntry, BsnFields, BsnScene, BsnType, Commented, Location, Path};
use bevy_ecs::{
    name::Name,
    prelude::*,
    reflect::{AppTypeRegistry, ReflectFromTemplate, ReflectRelationshipTarget},
    template::ErasedTemplate,
};
use bevy_platform::collections::HashSet;
use bevy_reflect::{PartialReflect, ReflectFromPtr, TypeRegistry};
use bevy_remote::schemas::dynamic::clone_dynamic;
use bevy_scene::{
    find_include_cycle, BsnConverter, DynamicSceneError, DynamicSceneErrorKind, ResolveContext,
    ResolveSceneError, ResolvedScene, ResolvedSceneRoot, Scene, ScenePatch,
};
use core::{any::TypeId, cell::RefCell};

/// What is wrong with an entry of a [`SceneNode`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneProblem {
    /// The position of the entry in the node.
    pub entry: usize,
    /// What is wrong.
    pub message: String,
    /// Where the entry was in the text of the scene when it was opened.
    pub location: Option<Location>,
}

/// The scene that a node includes.
#[derive(Clone)]
pub(crate) struct Include {
    pub path: String,
    /// `None` for a path that is not valid.
    pub handle: Option<Handle<ScenePatch>>,
    /// The scene as it was when it was last loaded without an error.
    pub scene: Option<Arc<ResolvedSceneRoot>>,
    /// The entries for the entity itself in `scene` and in the scenes that it includes, in the order
    /// they are applied.
    pub entries: Arc<Vec<Commented<BsnEntry>>>,
    /// The hashes of the texts that `entries` are from, the outermost one first.
    pub texts: Vec<Option<u64>>,
    pub failure: Option<String>,
}

impl Include {
    pub fn is_same_scene(&self, scene: &Option<Arc<ResolvedSceneRoot>>) -> bool {
        match (&self.scene, scene) {
            (Some(own), Some(other)) => Arc::ptr_eq(own, other),
            (None, None) => true,
            _ => false,
        }
    }

    /// Looks up the loaded scene and the reason if it could not be loaded.
    pub fn look_up(
        &self,
        assets: &AssetServer,
        patches: &Assets<ScenePatch>,
    ) -> (Option<Arc<ResolvedSceneRoot>>, Option<String>) {
        let Some(handle) = &self.handle else {
            return (None, self.failure.clone());
        };
        let loaded = patches.get(handle).and_then(|patch| patch.resolved.clone());
        let failure = match assets.get_load_state(handle) {
            Some(LoadState::Failed(error)) => Some(error.to_string()),
            _ if assets
                .get_recursive_dependency_load_state(handle)
                .is_some_and(|state| state.is_failed()) =>
            {
                Some("A scene that this scene includes cannot be loaded".to_string())
            }
            _ if loaded.is_none() => find_cycle(handle.id(), patches, &mut HashSet::default())
                .map(|cycle| format!("The scene includes itself: {cycle}")),
            _ => None,
        };
        (loaded.or_else(|| self.scene.clone()), failure)
    }

    /// Looks up the loaded scene again.
    pub fn update(&mut self, assets: &AssetServer, patches: &Assets<ScenePatch>) {
        let (scene, failure) = self.look_up(assets, patches);
        if !self.is_same_scene(&scene)
            && let Some(handle) = &self.handle
        {
            let mut entries = Vec::new();
            self.texts.clear();
            included_entries(handle.id(), assets, patches, &mut entries, &mut self.texts);
            self.entries = Arc::new(entries);
        }
        self.scene = scene;
        self.failure = failure;
    }
}

/// Finds a scene that includes itself among the one with this id and those that it includes.
fn find_cycle(
    id: AssetId<ScenePatch>,
    patches: &Assets<ScenePatch>,
    visited: &mut HashSet<AssetId<ScenePatch>>,
) -> Option<String> {
    if !visited.insert(id) {
        return None;
    }
    find_include_cycle(id, patches).or_else(|| {
        let mut included = patches.get(id)?.dependencies.iter();
        included.find_map(|handle| find_cycle(handle.id().try_typed().ok()?, patches, visited))
    })
}

fn included_entries(
    id: AssetId<ScenePatch>,
    assets: &AssetServer,
    patches: &Assets<ScenePatch>,
    entries: &mut Vec<Commented<BsnEntry>>,
    texts: &mut Vec<Option<u64>>,
) {
    let patch = patches.get(id);
    texts.push(patch.and_then(|patch| patch.text));
    let Some(bsn) = patch.and_then(|patch| patch.bsn.as_ref()) else {
        return;
    };
    let include = bsn.0.entries.first().and_then(|entry| match &entry.node {
        BsnEntry::CachedScene(BsnScene::Asset(path)) => AssetPath::try_parse(&path.0).ok(),
        _ => None,
    });
    if let Some(handle) = include.and_then(|path| assets.get_handle::<ScenePatch>(path)) {
        included_entries(handle.id(), assets, patches, entries, texts);
    }
    let own = bsn.0.entries.iter();
    let own = own.filter(|entry| matches!(entry.node, BsnEntry::FromTemplatePatch(_)));
    entries.extend(own.cloned());
}

/// What the entries of a node are applied to.
#[derive(Clone, Copy)]
pub(crate) enum Base<'a> {
    /// The default of each type.
    Default,
    /// The values from an included scene.
    Included(&'a [Commented<BsnEntry>]),
    /// The values from an included scene that is not loaded.
    Unknown,
}

pub(crate) fn base_of<'a>(node: &SceneNode, include: Option<&'a Include>) -> Base<'a> {
    match include {
        _ if include_path(node).is_none() => Base::Default,
        Some(include) if include.scene.is_some() => Base::Included(&include.entries),
        _ => Base::Unknown,
    }
}

/// The path of the scene a node includes.
pub(crate) fn include_path(node: &SceneNode) -> Option<&str> {
    match &node.entries.first()?.node {
        BsnEntry::CachedScene(BsnScene::Asset(path)) => Some(&path.0),
        _ => None,
    }
}

/// The entries of a node that write to the same component.
pub(crate) struct Part {
    pub component: TypeId,
    pub template_type: TypeId,
    pub entries: Vec<usize>,
    pub template: Box<dyn ErasedTemplate>,
}

#[derive(Default)]
pub(crate) struct Resolved {
    pub parts: Vec<Part>,
    pub described: Vec<DescribedPart>,
    pub problems: Vec<SceneProblem>,
    /// The assets that are written in the entries. The templates have handles that stand for them.
    pub values: AssetValues,
}

fn problem(entry: usize, error: DynamicSceneError) -> SceneProblem {
    SceneProblem {
        entry,
        message: error.kind.to_string(),
        location: error.location,
    }
}

/// Finds the values that the entries of `node` give to components, and why entries cannot be used.
/// The entities in scene lists are not part of this.
pub(crate) fn resolve(world: &World, node: &SceneNode, include: Option<&Include>) -> Resolved {
    let (Some(registry), Some(assets), Some(patches)) = (
        world.get_resource::<AppTypeRegistry>(),
        world.get_resource::<AssetServer>(),
        world.get_resource::<Assets<ScenePatch>>(),
    ) else {
        return Resolved::default();
    };
    let registry = registry.read();
    let mut context = ResolveContext { assets, patches };
    let (described, mut mistakes) = described_parts(world, &registry, node, include);
    let (partial, unknown) = described.iter().partition::<Vec<_>, _>(|part| {
        let own = registry.get_with_type_path(&part.type_path);
        own.is_some()
    });
    let entries = |parts: Vec<&DescribedPart>| {
        let entries = parts.into_iter().flat_map(|part| part.entries.clone());
        entries.collect::<Vec<_>>()
    };
    let (partial, mut skipped) = (entries(partial), entries(unknown));
    let lists = 0..node.entries.len();
    skipped.extend(lists.filter(|entry| is_described_list(world, node, *entry)));
    skipped.extend(mistakes.iter().map(|problem| problem.entry));
    let mut failed: Vec<SceneProblem> = Vec::new();
    loop {
        match resolve_entries(&registry, &mut context, node, include, &skipped, &partial) {
            Ok(mut resolved) => {
                resolved.described = described;
                resolved.problems.append(&mut mistakes);
                resolved.problems.extend(failed);
                resolved.problems.sort_by_key(|problem| problem.entry);
                return resolved;
            }
            Err(problem) => {
                skipped.push(problem.entry);
                if !partial.contains(&problem.entry) {
                    failed.push(problem);
                }
            }
        }
    }
}

/// Reads the entries of types that are not the same in the app as in [`SceneTypes`], and finds the
/// mistakes in them.
fn described_parts(
    world: &World,
    registry: &TypeRegistry,
    node: &SceneNode,
    include: Option<&Include>,
) -> (Vec<DescribedPart>, Vec<SceneProblem>) {
    let mut problems = Vec::new();
    let mut found: Vec<(&str, Vec<usize>)> = Vec::new();
    let Some(types) = world.get_resource::<SceneTypes>() else {
        return Default::default();
    };
    for (index, entry) in node.entries.iter().enumerate() {
        let BsnEntry::FromTemplatePatch(patch) = &entry.node else {
            continue;
        };
        let message = match types.find_type_and_variant(patch) {
            Ok((ty, _)) if types.own_type(registry, ty.type_path()).is_some() => continue,
            Ok((ty, _)) => match component_mistake(ty) {
                Some(message) => message,
                None => {
                    match found.iter_mut().find(|(known, _)| *known == ty.type_path()) {
                        Some((_, entries)) => entries.push(index),
                        None => found.push((ty.type_path(), alloc::vec![index])),
                    }
                    continue;
                }
            },
            Err(FindError::Unknown) => continue,
            Err(FindError::Ambiguous(message)) => message,
        };
        problems.push(SceneProblem {
            entry: index,
            message,
            location: entry.location,
        });
    }
    let parts = found
        .into_iter()
        .filter_map(|(type_path, entries)| {
            let (base, ty) = (base_of(node, include), types.get(type_path)?);
            let (part, mistakes) = read_component(types, node, entries, ty, base);
            problems.extend(mistakes.into_iter().map(|(entry, (location, message))| {
                SceneProblem {
                    entry,
                    message,
                    location,
                }
            }));
            Some(part)
        })
        .collect();
    (parts, problems)
}

/// Whether an entry is a scene list for a relationship that only [`SceneTypes`] has.
fn is_described_list(world: &World, node: &SceneNode, entry: usize) -> bool {
    let BsnEntry::RelatedSceneList {
        relationship_target_path: path,
        ..
    } = &node.entries[entry].node
    else {
        return false;
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    world.get_resource::<SceneTypes>().is_some_and(|types| {
        types.find(&path.to_type_path()).is_ok_and(|ty| {
            is_relationship_target(ty) && registry.get_with_type_path(ty.type_path()).is_none()
        })
    })
}

/// Fails when the value of an entry cannot be applied, as a part of it can be left behind then. The
/// entry has to be in `skipped` the next time. Of the entries in `partial` only those fields are used
/// that the types of the app have.
fn resolve_entries(
    registry: &TypeRegistry,
    context: &mut ResolveContext,
    node: &SceneNode,
    include: Option<&Include>,
    skipped: &[usize],
    partial: &[usize],
) -> Result<Resolved, SceneProblem> {
    let mut assets = context.assets;
    let values = RefCell::new(AssetValues::default());
    let mut add = |handle: &_, value| Ok(values.borrow_mut().push(handle, value));
    let mut add_partial = add;
    let converter = BsnConverter::new(registry, &mut assets);
    let mut converter = converter.add_asset_values(&mut add);
    let (mut assets, mut on_unknown) = (context.assets, |_| {});
    let partial_converter = BsnConverter::new(registry, &mut assets);
    let partial_converter = partial_converter.add_asset_values(&mut add_partial);
    let mut partial_converter = partial_converter.leave_out_unknown_fields(&mut on_unknown);
    let mut scene = include_only(include);
    let mut resolved = Resolved::default();
    let mut types: Vec<(TypeId, TypeId, Vec<usize>)> = Vec::new();
    for (index, entry) in node.entries.iter().enumerate() {
        if skipped.contains(&index) {
            continue;
        }
        let found = match &entry.node {
            BsnEntry::CachedScene(BsnScene::Asset(path)) => {
                let message = if index > 0 {
                    let path = path.0.clone();
                    Some(DynamicSceneErrorKind::LateCachedScene { path }.to_string())
                } else {
                    include.and_then(|include| include.failure.clone())
                };
                resolved
                    .problems
                    .extend(message.map(|message| SceneProblem {
                        entry: index,
                        message,
                        location: entry.location,
                    }));
                continue;
            }
            BsnEntry::RelatedSceneList {
                relationship_target_path,
                ..
            } => {
                if let Err(kind) = relationship(&converter, relationship_target_path) {
                    let location = entry.location;
                    let error = DynamicSceneError { location, kind };
                    resolved.problems.push(problem(index, error));
                }
                continue;
            }
            BsnEntry::Name(_) => Ok((TypeId::of::<Name>(), TypeId::of::<Name>())),
            BsnEntry::FromTemplatePatch(patch) => component_types(&converter, patch),
        };
        let is_partial = partial.contains(&index);
        let converter = match is_partial {
            true => &mut partial_converter,
            false => &mut converter,
        };
        let converted = found.and_then(|types| Ok((types, converter.convert_entry(entry)?)));
        let ((component, template), converted) = match converted {
            Ok(converted) => converted,
            Err(_) if is_partial => continue,
            Err(mut error) => {
                error.location = entry.location.map(|entry| error.location.unwrap_or(entry));
                resolved.problems.push(problem(index, error));
                continue;
            }
        };
        if let Err(error) = converted.resolve(context, &mut scene) {
            return Err(match error {
                ResolveSceneError::DynamicSceneError(mut error) => {
                    error.location = entry.location.and(error.location);
                    problem(index, error)
                }
                error => SceneProblem {
                    entry: index,
                    message: error.to_string(),
                    location: entry.location,
                },
            });
        }
        match types.iter_mut().find(|(known, ..)| *known == component) {
            Some((.., entries)) => entries.push(index),
            None => types.push((component, template, alloc::vec![index])),
        }
    }
    resolved.parts = types
        .into_iter()
        .filter_map(|(component, template_type, entries)| {
            Some(Part {
                component,
                template_type,
                entries,
                template: scene
                    .get_direct_erased_template(template_type)?
                    .clone_template(),
            })
        })
        .collect();
    resolved.values = values.into_inner();
    Ok(resolved)
}

/// A scene with nothing but the included scene.
pub(crate) fn include_only(include: Option<&Include>) -> ResolvedScene {
    let mut scene = ResolvedScene::default();
    if let Some((handle, included)) =
        include.and_then(|include| Some((include.handle.clone()?, include.scene.clone()?)))
    {
        scene
            .include_cached(handle, included)
            .expect("an empty scene can include another one");
    }
    scene
}

/// The component that a patch writes to, and its template.
pub(crate) fn component_types(
    converter: &BsnConverter,
    patch: &BsnType,
) -> Result<(TypeId, TypeId), DynamicSceneError> {
    let (registration, _) = converter.find_type_and_variant(patch)?;
    let component = registration.type_id();
    let template = registration
        .data::<ReflectFromTemplate>()
        .map_or(component, ReflectFromTemplate::template_type_id);
    Ok((component, template))
}

/// Finds the relationship of a scene list.
pub(crate) fn relationship(
    converter: &BsnConverter,
    path: &Path,
) -> Result<ReflectRelationshipTarget, DynamicSceneErrorKind> {
    let registration = converter.find_type(&path.to_type_path())?;
    registration
        .data::<ReflectRelationshipTarget>()
        .cloned()
        .ok_or_else(|| DynamicSceneErrorKind::MissingTypeData {
            type_path: registration.type_info().type_path(),
            type_data: "ReflectRelationshipTarget",
        })
}

/// What one or more entries of a [`SceneNode`] stand for, see [`scene_parts`].
pub enum ScenePart {
    /// The name of the entity.
    Name {
        /// The position of the entry.
        entry: usize,
        /// The name.
        name: String,
    },
    /// Another scene that is included.
    Include {
        /// The position of the entry.
        entry: usize,
        /// The asset path of the scene.
        path: String,
    },
    /// A component of a type the app has.
    Component(ComponentPart),
    /// A component of a type that is read with [`SceneTypes`]. The preview has it only as far as the
    /// app has its type.
    Described(DescribedPart),
    /// A scene list for a relationship that only [`SceneTypes`] has. The entities in it are not in
    /// the preview.
    DescribedList {
        /// The position of the entry.
        entry: usize,
        /// The type as it is written.
        name: String,
    },
    /// An entry that cannot be used, for example because the app does not have its type.
    Unresolved {
        /// The position of the entry.
        entry: usize,
        /// The type as it is written.
        name: String,
        /// The name or index of each field, and its value as text.
        fields: Vec<(String, String)>,
    },
}

/// A component of a type the app has, with the value a scene gives it.
pub struct ComponentPart {
    /// The positions of the entries for the component.
    pub entries: Vec<usize>,
    /// The type of the component.
    pub component: TypeId,
    pub(crate) template: Box<dyn ErasedTemplate>,
    pub(crate) from_ptr: ReflectFromPtr,
    /// The value if it is not that of the template, for example because assets are written in the entries.
    shown: Option<Box<dyn PartialReflect>>,
}

impl ComponentPart {
    /// The value of the component, or of its template if it has a separate one. Fields that are not
    /// written have the value they get from an included scene or from the default.
    ///
    /// If an asset is written in the scene, this is a dynamic value with an [`AssetValue`](crate::AssetValue) in place
    /// of the handle.
    pub fn value(&self) -> &dyn PartialReflect {
        if let Some(shown) = &self.shown {
            return &**shown;
        }
        let value = self.from_ptr.as_reflect(self.template.as_any());
        let value = value.expect("the template has the type it is registered with");
        value.as_partial_reflect()
    }

    pub(crate) fn value_mut(&mut self) -> &mut dyn PartialReflect {
        if let Some(shown) = &mut self.shown {
            return &mut **shown;
        }
        let value = self.from_ptr.as_reflect_mut(self.template.as_any_mut());
        let value = value.expect("the template has the type it is registered with");
        value.as_partial_reflect_mut()
    }

    pub(crate) fn set_value(&mut self, value: Box<dyn PartialReflect>) {
        self.shown = Some(value);
    }

    pub(crate) fn duplicate(&self) -> Self {
        Self {
            entries: self.entries.clone(),
            component: self.component,
            template: self.template.clone_template(),
            from_ptr: self.from_ptr.clone(),
            shown: self.shown.as_deref().map(clone_dynamic),
        }
    }
}

pub(crate) struct Parts {
    pub own: Vec<ComponentPart>,
    pub described: Vec<DescribedPart>,
    pub problems: Vec<SceneProblem>,
}

pub(crate) fn component_parts(world: &World, node: &SceneNode, include: Option<&Include>) -> Parts {
    let resolved = resolve(world, node, include);
    let registry = world.resource::<AppTypeRegistry>().read();
    let is_described = |part: &Part| {
        let mut described = resolved.described.iter();
        described.any(|described| described.entries.contains(&part.entries[0]))
    };
    let own = resolved
        .parts
        .into_iter()
        .filter(|part| !is_described(part))
        .filter_map(|part| {
            let from_ptr = registry.get_type_data::<ReflectFromPtr>(part.template_type)?;
            let mut part = ComponentPart {
                entries: part.entries,
                component: part.component,
                template: part.template,
                from_ptr: from_ptr.clone(),
                shown: None,
            };
            part.shown = included_assets(world, node, include, &part)
                .or_else(|| resolved.values.shown(part.value(), &registry));
            Some(part)
        })
        .collect();
    Parts {
        own,
        described: resolved.described,
        problems: resolved.problems,
    }
}

/// The value of a component whose entries in the included scene have assets in them. The loaded scene only has the handles
/// of these, so the entries are read again.
fn included_assets(
    world: &World,
    node: &SceneNode,
    include: Option<&Include>,
    part: &ComponentPart,
) -> Option<Box<dyn PartialReflect>> {
    let Base::Included(included) = base_of(node, include) else {
        return None;
    };
    let component = SceneComponent::Own(part.component);
    let included = included.iter();
    let included = included.filter(|entry| is_entry_of(world, &entry.node, &component));
    let mut entries = included.cloned().collect::<Vec<_>>();
    if !entries.iter().any(|entry| has_asset_value(&entry.node)) {
        return None;
    }
    entries.extend(
        part.entries
            .iter()
            .map(|entry| node.entries[*entry].clone()),
    );
    let node = SceneNode(Bsn { entries }.into());
    let mut parts = component_parts(world, &node, None).own.into_iter();
    parts.next()?.shown
}

/// Lists what the entries of `entity` stand for, in the order they are written. Entries for the same
/// component are one part. Scene lists are left out, except for those that cannot be used.
pub fn scene_parts(world: &World, entity: Entity) -> Vec<ScenePart> {
    let Some(node) = world.get::<SceneNode>(entity) else {
        return Vec::new();
    };
    let include = crate::preview::include_of(world, entity, node);
    let Parts {
        mut own,
        described,
        problems,
    } = component_parts(world, node, include.as_ref());
    own.retain(|part| part.component != TypeId::of::<Name>());
    let described_entries = described.iter().flat_map(|part| part.entries.clone());
    let described_entries = described_entries.collect::<Vec<_>>();
    let mut own = own.into_iter().peekable();
    let mut described = described.into_iter().peekable();
    let mut parts = Vec::new();
    for (index, entry) in node.entries.iter().enumerate() {
        match &entry.node {
            BsnEntry::Name(name) => parts.push(ScenePart::Name {
                entry: index,
                name: name.0.clone(),
            }),
            BsnEntry::CachedScene(BsnScene::Asset(path)) => parts.push(ScenePart::Include {
                entry: index,
                path: path.0.clone(),
            }),
            BsnEntry::FromTemplatePatch(patch) => {
                if let Some(part) = own.next_if(|part| part.entries[0] == index) {
                    parts.push(ScenePart::Component(part));
                } else if let Some(part) = described.next_if(|part| part.entries[0] == index) {
                    parts.push(ScenePart::Described(part));
                } else if !described_entries.contains(&index)
                    && problems.iter().any(|problem| problem.entry == index)
                {
                    parts.push(ScenePart::Unresolved {
                        entry: index,
                        name: path_text(patch),
                        fields: field_texts(&patch.fields),
                    });
                }
            }
            BsnEntry::RelatedSceneList {
                relationship_target_path,
                ..
            } => {
                if is_described_list(world, node, index) {
                    parts.push(ScenePart::DescribedList {
                        entry: index,
                        name: relationship_target_path.to_type_path(),
                    });
                } else if problems.iter().any(|problem| problem.entry == index) {
                    parts.push(ScenePart::Unresolved {
                        entry: index,
                        name: relationship_target_path.to_type_path(),
                        fields: Vec::new(),
                    });
                }
            }
        }
    }
    parts
}

fn path_text(patch: &BsnType) -> String {
    let mut path = patch.path.to_type_path();
    if let Some(variant) = &patch.variant {
        path.push_str("::");
        path.push_str(&variant.0);
    }
    path
}

fn field_texts(fields: &BsnFields) -> Vec<(String, String)> {
    match fields {
        BsnFields::NamedFields(fields) => fields
            .iter()
            .map(|field| (field.name.clone(), value_text(&field.value)))
            .collect(),
        BsnFields::UnnamedFields(items) => items
            .iter()
            .enumerate()
            .map(|(index, item)| (index.to_string(), value_text(item)))
            .collect(),
        BsnFields::Unit => Vec::new(),
    }
}
