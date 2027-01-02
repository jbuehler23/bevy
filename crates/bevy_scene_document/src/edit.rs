use crate::{
    described::{is_unknown, unwritable_reason},
    preview::include_of,
    resolve::{base_of, component_parts, Base, ComponentPart, Include},
    value::{child, unwritable_value_reason, UnwritableValue, ValueType},
    DescribedPart, RefusedEdit, SceneNode, ScenePart, SceneTypes,
};
use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use bevy_asset::AssetServer;
use bevy_bsn::types::{
    Bsn, BsnEntry, BsnFields, BsnNamedField, BsnType, BsnValue, Commented, Comments, Path,
    PathSegment,
};
use bevy_ecs::{prelude::*, reflect::AppTypeRegistry};
use bevy_reflect::{
    enums::Enum, prelude::ReflectDefault, Access, ParsedPath, PartialReflect, Reflect, ReflectPath,
    ReflectRef, TypeRegistry,
};
use bevy_remote::schemas::{
    asset_value::AssetValue,
    dynamic::{default_dynamic, replace_dynamic, starting_dynamic},
    json_schema::SchemaKind,
};
use bevy_scene::BsnConverter;
use core::any::TypeId;
use thiserror::Error;

mod included;

pub use included::*;

/// Why a component of a scene cannot be edited.
#[derive(Error, Clone, Debug, PartialEq, Eq)]
pub enum EditSceneError {
    /// The entity has no [`SceneNode`].
    #[error("{0} is not an entity of a scene")]
    NotInScene(Entity),
    /// The type is not registered, or is [`Name`], which is not written like other components.
    #[error("The component cannot be edited by its type")]
    UnknownComponent,
    /// The entries for the component have no value that could be changed.
    #[error("The entry for `{0}` cannot be used")]
    Unusable(String),
    /// The new value has no text.
    #[error(transparent)]
    Unwritable(#[from] UnwritableValue),
    /// The text of the new value would not be read as the same value.
    #[error("The value of `{0}` would change when it is written")]
    NotKept(String),
    /// The field has to be written, as its type does not have a default for it.
    #[error("The field `{0}` has no default")]
    Required(String),
    /// A part of the value is an asset that is written in the scene, so there is no value of the type itself.
    #[error("An asset is written in `{0}`, so it can only be changed by field")]
    HasAssetValue(String),
    /// The fields of a tuple struct are written in order, and the value of one before the changed one
    /// is not known.
    #[error("The value of the field `{0}` is not known, so the fields after it cannot be written")]
    AfterUnknown(usize),
    /// The scene could not be saved after the edit.
    #[error(transparent)]
    Refused(#[from] RefusedEdit),
}

/// How much is written of a field that is not in the scene yet.
#[derive(Clone, Copy, PartialEq)]
enum Missing {
    /// Only what differs from the value the field has without it.
    Changes,
    /// The whole value.
    Everything,
}

/// A component that an entity of a scene can have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneComponent {
    /// A component of a type the app has.
    Own(TypeId),
    /// The type path of a component that is read with [`SceneTypes`].
    Described(String),
}

/// How the items of a list change, for [`edit_scene_items`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListChange {
    /// There is a new item at this index.
    Add(usize),
    /// The item at this index is gone.
    Remove(usize),
    /// An item is at another index.
    Move {
        /// The index it had.
        from: usize,
        /// The index it has now.
        to: usize,
    },
}

impl ListChange {
    /// The old index of each item in a list that had `len` items, or `None` for a new item. Returns
    /// `None` if the list did not have the item.
    fn old_indices(self, len: usize) -> Option<Vec<Option<usize>>> {
        let mut indices = (0..len).map(Some).collect::<Vec<_>>();
        match self {
            Self::Add(index) if index <= len => indices.insert(index, None),
            Self::Remove(index) if index < len => {
                indices.remove(index);
            }
            Self::Move { from, to } if from.max(to) < len => {
                let item = indices.remove(from);
                indices.insert(to, item);
            }
            _ => return None,
        }
        Some(indices)
    }
}

/// Changes the value that a scene gives to a component of `entity`. Only the fields that `change`
/// changes are written. An entry is added if there is none for the component. Returns whether
/// anything was written.
///
/// `change` gets the value of the component, or of its template if it has a separate one.
pub fn edit_component(
    world: &mut World,
    entity: Entity,
    component: TypeId,
    change: impl FnOnce(&mut dyn Reflect),
) -> Result<bool, EditSceneError> {
    let component = SceneComponent::Own(component);
    let mut is_dynamic = false;
    let is_edited = edit_scene_component(world, entity, &component, |value| {
        match value.try_as_reflect_mut() {
            Some(value) => change(value),
            None => is_dynamic = true,
        }
    });
    if is_dynamic {
        let type_name = component_path(world, &component)?.to_type_path();
        return Err(EditSceneError::HasAssetValue(type_name));
    }
    is_edited
}

/// Like [`edit_component`], but also for a component that is read with [`SceneTypes`]. Its
/// value is made of dynamic values, see [`DescribedPart::value`].
pub fn edit_scene_component(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    change: impl FnOnce(&mut dyn PartialReflect),
) -> Result<bool, EditSceneError> {
    edit_part(world, entity, component, None, |part| {
        change(part.value_mut());
        None
    })
}

/// Like [`edit_scene_component`], for a `change` that sets the field at `path`. The field is also
/// written if it has the same value as before, but only because the included scene that it comes from
/// is not loaded.
pub fn set_scene_field(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
    change: impl FnOnce(&mut dyn PartialReflect),
) -> Result<bool, EditSceneError> {
    edit_part(world, entity, component, Some(path), |part| {
        change(part.value_mut());
        None
    })
}

/// Like [`set_scene_field`], for a `change` of the items of the list at `path`. It returns what it did, so
/// that each item keeps its own text and comments even if others are equal to it.
pub fn edit_scene_items(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
    change: impl FnOnce(&mut dyn PartialReflect) -> Option<ListChange>,
) -> Result<bool, EditSceneError> {
    edit_part(world, entity, component, Some(path), |part| {
        change(part.value_mut())
    })
}

/// Like [`set_scene_field`], but the new value can have another type than the old one. This puts an
/// [`AssetValue`] in place of a handle, or a handle in place of an [`AssetValue`].
pub fn replace_scene_field(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
    new: &dyn PartialReflect,
) -> Result<bool, EditSceneError> {
    edit_part(world, entity, component, Some(path), |part| {
        let value = replace_dynamic(part.value(), &parse(path), new);
        match &mut part.part {
            FoundPart::Own(part) => part.set_value(value),
            FoundPart::Described(part) => part.value = value,
        }
        None
    })
}

/// Like [`set_scene_field`], for a component that is read with [`SceneTypes`]. `change` returns
/// the new value of the component, whose fields can have other dynamic types than the old ones.
pub fn replace_described_field(
    world: &mut World,
    entity: Entity,
    type_path: &str,
    path: &str,
    change: impl FnOnce(&dyn PartialReflect) -> Box<dyn PartialReflect>,
) -> Result<bool, EditSceneError> {
    let component = SceneComponent::Described(type_path.to_string());
    edit_part(world, entity, &component, Some(path), |part| {
        if let FoundPart::Described(part) = &mut part.part {
            part.value = change(&*part.value);
        }
        None
    })
}

/// Writes a field that has no known default, with a value to start from such as zero or an empty
/// text. This is for a component that is read with [`SceneTypes`].
pub fn start_scene_field(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
) -> Result<bool, EditSceneError> {
    let (node, include) = node_of(world, entity)?;
    let accesses = parse(path);
    let start = find_part(world, &node, include.as_ref(), component).and_then(|part| {
        with_type(world, component, |ty| {
            match ty.at(part.value(), &accesses) {
                ValueType::Described(ty) => ty.and_then(starting_dynamic),
                ValueType::Own(..) => None,
            }
        })
    });
    let start = start.ok_or_else(|| EditSceneError::Required(path.to_string()))?;
    edit_part(world, entity, component, Some(path), |part| {
        if let FoundPart::Described(part) = &mut part.part {
            part.value = replace_dynamic(&*part.value, &accesses, &*start);
        }
        None
    })
}

/// Why the field at `path` of a component cannot be written in a scene, because of its type or that of a
/// field it is in. `value` is the value of the component.
pub fn unwritable_field_reason(
    world: &World,
    component: &SceneComponent,
    value: &dyn PartialReflect,
    path: &str,
) -> Option<String> {
    let accesses = parse(path);
    let reason = |ty: ValueType<'_>, accesses: &[Access<'static>]| match ty.at(value, accesses) {
        ValueType::Own(registry, _) => {
            let path = ParsedPath::from(accesses.to_vec());
            unwritable_value_reason(path.reflect_element(value).ok()?, registry)
        }
        ValueType::Described(Some(ty)) => unwritable_reason(ty),
        ValueType::Described(None) => Some("The project does not describe this type".to_string()),
    };
    with_type(world, component, |ty| {
        let mut lengths = accesses.len().min(1)..=accesses.len();
        lengths.find_map(|length| reason(ty, &accesses[..length]))
    })
}

/// Whether `entity` includes a scene that is not loaded, so that the values it gets from there are not
/// known.
pub fn is_include_unknown(world: &World, entity: Entity) -> bool {
    node_of(world, entity)
        .is_ok_and(|(node, include)| matches!(base_of(&node, include.as_ref()), Base::Unknown))
}

/// The component that `entity` gets from the scene it includes, without what its own entries change.
pub fn included_component(
    world: &World,
    entity: Entity,
    component: &SceneComponent,
) -> Option<ScenePart> {
    let (node, include) = node_of(world, entity).ok()?;
    included_part(world, &node, include.as_ref(), component)
}

pub(crate) fn included_part(
    world: &World,
    node: &SceneNode,
    include: Option<&Include>,
    component: &SceneComponent,
) -> Option<ScenePart> {
    let Base::Included(included) = base_of(node, include) else {
        return None;
    };
    let entries = included.iter();
    let entries = entries.filter(|entry| is_entry_of(world, &entry.node, component));
    let entries = entries.cloned().collect::<Vec<_>>();
    let node = SceneNode(Bsn { entries }.into());
    let found = find_part(world, &node, None, component)?;
    (found.mistakes == 0).then(|| match found.part {
        FoundPart::Own(mut part) => {
            part.entries.clear();
            ScenePart::Component(part)
        }
        FoundPart::Described(mut part) => {
            part.entries.clear();
            ScenePart::Described(part)
        }
    })
}

fn edit_part(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    path: Option<&str>,
    change: impl FnOnce(&mut Found) -> Option<ListChange>,
) -> Result<bool, EditSceneError> {
    let (mut node, include) = node_of(world, entity)?;
    let type_path = component_path(world, component)?;
    let type_name = type_path.to_type_path();
    let old = match find_part(world, &node, include.as_ref(), component) {
        Some(part) => part,
        None if has_entry(world, &node, component) => {
            return Err(EditSceneError::Unusable(type_name));
        }
        None => {
            insert_component(&mut node, component_entry(type_path));
            find_part(world, &node, include.as_ref(), component)
                .ok_or_else(|| EditSceneError::Unusable(type_name.clone()))?
        }
    };
    let mut new = old.duplicate();
    let list_change = change(&mut new);
    let is_base_unknown = matches!(base_of(&node, include.as_ref()), Base::Unknown);
    let forced = path
        .filter(|path| {
            is_base_unknown && !is_field_written(&node, old.entries(), old.value(), path)
        })
        .map(parse);
    let is_changed = !is_same(old.value(), new.value());
    let items = path
        .zip(list_change)
        .filter(|(path, _)| is_changed || is_field_written(&node, old.entries(), old.value(), path))
        .map(|(path, change)| (parse(path), change));
    if forced.is_none() && items.is_none() && !is_changed {
        return match old.value().reflect_partial_eq(new.value()) {
            Some(_) => Ok(false),
            None => Err(EditSceneError::NotKept(type_name)),
        };
    }

    for missing in [Missing::Changes, Missing::Everything] {
        let mut edited = node.clone();
        with_type(world, component, |ty| {
            let is_variant = |patch: &BsnType| names_variant(world, component, patch);
            let change = Change {
                old: old.value(),
                new: new.value(),
                ty,
                forced: forced.as_deref(),
                items: items.as_ref().map(|(path, change)| (&**path, *change)),
            };
            Writer { missing }.component(&mut edited, old.entries(), change, is_variant)
        })?;
        let kept = find_part(world, &edited, include.as_ref(), component);
        if kept
            .is_some_and(|kept| kept.mistakes <= old.mistakes && is_same(kept.value(), new.value()))
        {
            if edited == node {
                return Ok(false);
            }
            set_node(world, entity, edited);
            return Ok(true);
        }
    }
    Err(EditSceneError::NotKept(type_name))
}

/// Takes the field at `path` out of the entries for a component, so that it has its default again.
/// An item of a tuple struct that has other items after it gets the text of its default instead.
/// Returns whether anything changed.
pub fn reset_scene_field(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
) -> Result<bool, EditSceneError> {
    component_path(world, component)?;
    let (node, include) = node_of(world, entity)?;
    let find =
        |world: &World, node: &SceneNode| find_part(world, node, include.as_ref(), component);
    let Some(old) = find(world, &node) else {
        return Ok(false);
    };
    let accesses = parse(path);
    let mut edited = node.clone();
    let mut replaced = Vec::new();
    for entry in old.entries() {
        let fields = &mut patch_mut(&mut edited, *entry).fields;
        if let Reset::Truncated = remove_field(fields, old.value(), &accesses) {
            replaced.push(*entry);
        }
    }
    let required = || EditSceneError::Required(path.to_string());
    let new = find(world, &edited).ok_or_else(required)?;
    if new.mistakes > old.mistakes {
        return Err(required());
    }
    if !replaced.is_empty() {
        let default = path.reflect_element(new.value()).map_err(|_| required())?;
        let default = with_type(world, component, |ty| {
            let written = ty.at(new.value(), &accesses).write(default);
            written.map_err(|_| required())
        })?;
        for index in replaced {
            edited.entries[index] = node.entries[index].clone();
            let fields = &mut patch_mut(&mut edited, index).fields;
            if let Some(written) = written_mut(fields, old.value(), &accesses) {
                *written = default.clone();
            }
        }
    }
    if edited == node {
        return Ok(false);
    }
    set_node(world, entity, edited);
    Ok(true)
}

/// Whether the entries at the positions `entries` write the field at `path` of a component. `value`
/// is the value of the component.
pub fn is_field_written(
    node: &SceneNode,
    entries: &[usize],
    value: &dyn PartialReflect,
    path: &str,
) -> bool {
    let accesses = parse(path);
    entries.iter().any(|entry| {
        let fields = node.entries.get(*entry).and_then(patch_of);
        fields.is_some_and(|fields| written(fields, value, &accesses).is_some())
    })
}

/// Where the value of a field comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldSource {
    /// The scene writes it.
    Written,
    /// The scene that the entity includes writes it.
    Included,
    /// The default of the type.
    Default,
    /// The scene that the entity includes, which is not loaded.
    Unknown,
}

/// Finds where the fields at `paths` of a component of `entity` come from. `value` is the value of the
/// component and an empty path stands for all of it.
pub fn field_sources(
    world: &World,
    entity: Entity,
    component: &SceneComponent,
    value: &dyn PartialReflect,
    paths: &[String],
) -> Result<Vec<FieldSource>, EditSceneError> {
    let (node, include) = node_of(world, entity)?;
    let include = include.as_ref();
    Ok(sources_in(world, &node, include, component, value, paths))
}

pub(crate) fn sources_in(
    world: &World,
    node: &SceneNode,
    include: Option<&Include>,
    component: &SceneComponent,
    value: &dyn PartialReflect,
    paths: &[String],
) -> Vec<FieldSource> {
    let fields_in = |entries: &[Commented<BsnEntry>]| {
        let entries = entries.iter();
        let entries = entries.filter(|entry| is_entry_of(world, &entry.node, component));
        entries.filter_map(patch_of).cloned().collect::<Vec<_>>()
    };
    let own = fields_in(&node.entries);
    let base = base_of(node, include);
    let included = match base {
        Base::Included(entries) => fields_in(entries),
        _ => Vec::new(),
    };
    let writes = |fields: &[BsnFields], path: &[Access]| match path.is_empty() {
        true => !fields.is_empty(),
        false => fields
            .iter()
            .any(|fields| written(fields, value, path).is_some()),
    };
    let source = |path: &String| {
        let path = parse(path);
        match base {
            _ if writes(&own, &path) => FieldSource::Written,
            _ if writes(&included, &path) => FieldSource::Included,
            Base::Unknown => FieldSource::Unknown,
            _ => FieldSource::Default,
        }
    };
    paths.iter().map(source).collect()
}

/// Adds an entry for a component that `entity` does not have yet. All of its fields have their
/// default. Returns whether there was none.
pub fn add_scene_component(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
) -> Result<bool, EditSceneError> {
    let (mut node, include) = node_of(world, entity)?;
    let mut path = component_path(world, component)?;
    if find_part(world, &node, include.as_ref(), component).is_some() {
        return Ok(false);
    }
    if has_entry(world, &node, component) {
        return Err(EditSceneError::Unusable(path.to_type_path()));
    }
    if let Some(variant) = first_variant(world, component) {
        path.segments.push(variant.as_str().into());
    }
    let type_name = path.to_type_path();
    insert_component(&mut node, component_entry(path));
    find_part(world, &node, include.as_ref(), component)
        .ok_or(EditSceneError::Unusable(type_name))?;
    set_node(world, entity, node);
    Ok(true)
}

/// Removes all entries for a component from `entity`. Returns whether there was one.
pub fn remove_scene_component(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
) -> Result<bool, EditSceneError> {
    let (mut node, _) = node_of(world, entity)?;
    let count = node.entries.len();
    node.entries
        .retain(|entry| !is_entry_of(world, &entry.node, component));
    if node.entries.len() == count {
        return Ok(false);
    }
    set_node(world, entity, node);
    Ok(true)
}

/// Whether `entity` has an entry of its own for a component.
pub fn has_scene_component(world: &World, entity: Entity, component: &SceneComponent) -> bool {
    let node = world.get::<SceneNode>(entity);
    node.is_some_and(|node| has_entry(world, node, component))
}

fn has_entry(world: &World, node: &SceneNode, component: &SceneComponent) -> bool {
    let mut entries = node.entries.iter();
    entries.any(|entry| is_entry_of(world, &entry.node, component))
}

pub(crate) fn is_entry_of(world: &World, entry: &BsnEntry, component: &SceneComponent) -> bool {
    match entry {
        BsnEntry::FromTemplatePatch(patch) => {
            component_of(world, patch).as_ref() == Some(component)
        }
        _ => false,
    }
}

/// The component with a full type path, if its type is known.
pub fn component_with_path(
    registry: &TypeRegistry,
    types: Option<&SceneTypes>,
    type_path: &str,
) -> Option<SceneComponent> {
    let own = match types {
        Some(types) => types.own_type(registry, type_path),
        None => registry.get_with_type_path(type_path),
    };
    own.map(|own| SceneComponent::Own(own.type_id()))
        .or_else(|| {
            types?.get(type_path)?;
            Some(SceneComponent::Described(type_path.to_string()))
        })
}

/// The component that an entry of a scene is for, if its type is known.
pub fn component_of(world: &World, patch: &BsnType) -> Option<SceneComponent> {
    let registry = world.get_resource::<AppTypeRegistry>()?.read();
    let types = world.get_resource::<SceneTypes>();
    if let Some((ty, _)) = types.and_then(|types| types.find_type_and_variant(patch).ok()) {
        return component_with_path(&registry, types, ty.type_path());
    }
    let mut assets = world.get_resource::<AssetServer>()?;
    let converter = BsnConverter::new(&registry, &mut assets);
    let (registration, _) = converter.find_type_and_variant(patch).ok()?;
    Some(SceneComponent::Own(registration.type_id()))
}

fn node_of(world: &World, entity: Entity) -> Result<(SceneNode, Option<Include>), EditSceneError> {
    let node = world
        .get::<SceneNode>(entity)
        .ok_or(EditSceneError::NotInScene(entity))?;
    Ok((node.clone(), include_of(world, entity, node)))
}

fn set_node(world: &mut World, entity: Entity, node: SceneNode) {
    *world
        .get_mut::<SceneNode>(entity)
        .expect("the entity had a node before") = node;
}

fn component_entry(path: Path) -> Commented<BsnEntry> {
    BsnEntry::FromTemplatePatch(BsnType::path(path)).into()
}

/// Adds an entry before the first scene list.
fn insert_component(node: &mut SceneNode, entry: Commented<BsnEntry>) {
    let is_list =
        |entry: &Commented<BsnEntry>| matches!(entry.node, BsnEntry::RelatedSceneList { .. });
    let end = node.entries.iter().position(is_list);
    let end = end.unwrap_or(node.entries.len());
    node.entries.insert(end, entry);
}

/// The value of a component, and the number of mistakes in its entries.
struct Found {
    part: FoundPart,
    mistakes: usize,
}

enum FoundPart {
    Own(ComponentPart),
    Described(DescribedPart),
}

impl FoundPart {
    fn entries(&self) -> &[usize] {
        match self {
            Self::Own(part) => &part.entries,
            Self::Described(part) => &part.entries,
        }
    }

    fn value(&self) -> &dyn PartialReflect {
        match self {
            Self::Own(part) => part.value(),
            Self::Described(part) => part.value(),
        }
    }

    fn component(&self) -> SceneComponent {
        match self {
            Self::Own(part) => SceneComponent::Own(part.component),
            Self::Described(part) => SceneComponent::Described(part.type_path.clone()),
        }
    }
}

impl Found {
    fn entries(&self) -> &[usize] {
        self.part.entries()
    }

    fn value(&self) -> &dyn PartialReflect {
        self.part.value()
    }

    fn value_mut(&mut self) -> &mut dyn PartialReflect {
        match &mut self.part {
            FoundPart::Own(part) => part.value_mut(),
            FoundPart::Described(part) => &mut *part.value,
        }
    }

    fn duplicate(&self) -> Self {
        Self {
            part: match &self.part {
                FoundPart::Own(part) => FoundPart::Own(part.duplicate()),
                FoundPart::Described(part) => FoundPart::Described(part.duplicate()),
            },
            mistakes: self.mistakes,
        }
    }
}

fn find_part(
    world: &World,
    node: &SceneNode,
    include: Option<&Include>,
    component: &SceneComponent,
) -> Option<Found> {
    let parts = component_parts(world, node, include);
    let part = match component {
        SceneComponent::Own(component) => {
            let mut parts = parts.own.into_iter();
            FoundPart::Own(parts.find(|part| part.component == *component)?)
        }
        SceneComponent::Described(type_path) => {
            let mut parts = parts.described.into_iter();
            FoundPart::Described(parts.find(|part| part.type_path == *type_path)?)
        }
    };
    Some(Found {
        part,
        mistakes: parts.problems.len(),
    })
}

fn with_type<T>(
    world: &World,
    component: &SceneComponent,
    write: impl FnOnce(ValueType<'_>) -> T,
) -> T {
    match component {
        SceneComponent::Own(_) => {
            let types = world.get_resource::<SceneTypes>();
            let registry = world.resource::<AppTypeRegistry>().read();
            write(ValueType::Own(&registry, types))
        }
        SceneComponent::Described(type_path) => {
            let types = world.get_resource::<SceneTypes>();
            write(ValueType::Described(
                types.and_then(|types| types.get(type_path)),
            ))
        }
    }
}

/// Whether the path of an entry for a component ends with a variant.
fn names_variant(world: &World, component: &SceneComponent, patch: &BsnType) -> bool {
    if let SceneComponent::Described(_) = component {
        let types = world.get_resource::<SceneTypes>();
        return types.is_some_and(|types| {
            types
                .find_type_and_variant(patch)
                .is_ok_and(|(_, variant)| variant.is_some())
        });
    }
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut assets = world.resource::<AssetServer>();
    let converter = BsnConverter::new(&registry, &mut assets);
    converter
        .find_type_and_variant(patch)
        .is_ok_and(|(_, variant)| variant.is_some())
}

/// The variant that a new entry for an enum gets: the default one, or else the first one.
fn first_variant(world: &World, component: &SceneComponent) -> Option<String> {
    let variant_of = |value: &dyn PartialReflect| match value.reflect_ref() {
        ReflectRef::Enum(value) => Some(value.variant_name().to_string()),
        _ => None,
    };
    match component {
        SceneComponent::Own(component) => {
            let registry = world.get_resource::<AppTypeRegistry>()?.read();
            let registration = registry.get(*component)?;
            let info = registration.type_info().as_enum().ok()?;
            registration
                .data::<ReflectDefault>()
                .and_then(|default| variant_of(default.default().as_partial_reflect()))
                .or_else(|| Some(info.variant_names().first()?.to_string()))
        }
        SceneComponent::Described(type_path) => {
            let ty = world.get_resource::<SceneTypes>()?.get(type_path)?;
            if ty.kind() != &SchemaKind::Enum {
                return None;
            }
            variant_of(&*default_dynamic(ty))
                .or_else(|| Some(ty.variants().next()?.name.to_string()))
        }
    }
}

/// The shortest path that only the component has. A type with parameters that are not named types has none.
fn component_path(world: &World, component: &SceneComponent) -> Result<Path, EditSceneError> {
    let unknown = EditSceneError::UnknownComponent;
    let Some(registry) = world.get_resource::<AppTypeRegistry>() else {
        return Err(unknown);
    };
    let registry = registry.read();
    let types = world.get_resource::<SceneTypes>();
    let is_described = |short_path: &str, type_path: &str| {
        types.is_none_or(|types| types.allows(short_path, type_path))
    };
    let (short_path, type_path) = match component {
        SceneComponent::Own(component) if *component == TypeId::of::<Name>() => {
            return Err(unknown);
        }
        SceneComponent::Own(component) => {
            let registration = registry.get(*component).ok_or(unknown)?;
            let table = registration.type_info().type_path_table();
            let short_path = table.short_path();
            let is_unique = registry
                .get_with_short_type_path(short_path)
                .is_some_and(|registration| registration.type_id() == *component);
            (is_unique.then_some(short_path), table.path())
        }
        SceneComponent::Described(type_path) => {
            let ty = types.and_then(|types| types.get(type_path));
            (Some(ty.ok_or(unknown)?.short_path()), type_path.as_str())
        }
    };
    let path = short_path
        .filter(|short_path| is_described(short_path, type_path))
        .unwrap_or(type_path);
    path.parse().map_err(|_| {
        EditSceneError::Unwritable(UnwritableValue {
            type_path: type_path.to_string(),
        })
    })
}

/// One name or index of the path of a field.
fn parse(path: &str) -> Vec<Access<'static>> {
    let accesses = ParsedPath::parse(path)
        .map(|path| path.0)
        .unwrap_or_default();
    accesses.into_iter().map(|access| access.access).collect()
}

/// Whether a value is an option with a payload that is written without `Some`.
fn is_bare(written: &BsnValue, value: Option<&dyn PartialReflect>) -> bool {
    let is_some = value.is_some_and(|value| match value.reflect_ref() {
        ReflectRef::Enum(value) => value.variant_name() == "Some",
        _ => false,
    });
    let names_some = match written {
        BsnValue::Type(patch) => {
            let last = patch.path.segments.last();
            last.is_some_and(|last| last == &PathSegment::from("Some"))
        }
        _ => false,
    };
    is_some && !names_some
}

fn position(fields: &BsnFields, access: &Access) -> Option<usize> {
    match (fields, access) {
        (BsnFields::NamedFields(fields), Access::Field(name)) => {
            fields.iter().position(|field| field.name == **name)
        }
        (BsnFields::UnnamedFields(items), Access::TupleIndex(index)) => {
            (*index < items.len()).then_some(*index)
        }
        _ => None,
    }
}

/// The text at a path below `fields`, which are those of `value`.
fn written<'b>(
    fields: &'b BsnFields,
    value: &dyn PartialReflect,
    path: &[Access],
) -> Option<&'b BsnValue> {
    let (access, path) = path.split_first()?;
    let written = match fields {
        BsnFields::NamedFields(fields_) => &fields_[position(fields, access)?].value,
        BsnFields::UnnamedFields(items) => &items[position(fields, access)?].node,
        BsnFields::Unit => return None,
    };
    written_in(written, child(Some(value), access), path)
}

fn written_in<'b>(
    written_value: &'b BsnValue,
    value: Option<&dyn PartialReflect>,
    path: &[Access],
) -> Option<&'b BsnValue> {
    let Some((access, rest)) = path.split_first() else {
        return Some(written_value);
    };
    if is_bare(written_value, value) {
        return written_in(written_value, child(value, access), rest);
    }
    match written_value {
        BsnValue::Type(patch) => written(&patch.fields, value?, path),
        BsnValue::List(items) => match access {
            Access::ListIndex(index) => {
                written_in(&items.get(*index)?.node, child(value, access), rest)
            }
            _ => None,
        },
        _ => None,
    }
}

fn written_mut<'b>(
    fields: &'b mut BsnFields,
    value: &dyn PartialReflect,
    path: &[Access],
) -> Option<&'b mut BsnValue> {
    let (access, path) = path.split_first()?;
    let index = position(fields, access)?;
    let written = match fields {
        BsnFields::NamedFields(fields) => &mut fields[index].value,
        BsnFields::UnnamedFields(items) => &mut items[index].node,
        BsnFields::Unit => return None,
    };
    written_in_mut(written, child(Some(value), access), path)
}

fn written_in_mut<'b>(
    written: &'b mut BsnValue,
    value: Option<&dyn PartialReflect>,
    path: &[Access],
) -> Option<&'b mut BsnValue> {
    let Some((access, rest)) = path.split_first() else {
        return Some(written);
    };
    if is_bare(written, value) {
        return written_in_mut(written, child(value, access), rest);
    }
    match written {
        BsnValue::Type(patch) => written_mut(&mut patch.fields, value?, path),
        BsnValue::List(items) => match access {
            Access::ListIndex(index) => {
                written_in_mut(&mut items.get_mut(*index)?.node, child(value, access), rest)
            }
            _ => None,
        },
        _ => None,
    }
}

#[derive(PartialEq)]
enum Reset {
    /// The field was not written.
    Unwritten,
    Removed,
    /// Items after the field were removed with it.
    Truncated,
}

/// Removes the field at `path`, and the structs around it that have no other fields and comments.
fn remove_field(fields: &mut BsnFields, value: &dyn PartialReflect, path: &[Access]) -> Reset {
    let Some((access, rest)) = path.split_first() else {
        return Reset::Unwritten;
    };
    let Some(index) = position(fields, access) else {
        return Reset::Unwritten;
    };
    let below = child(Some(value), access);
    let mut result = Reset::Removed;
    match fields {
        BsnFields::NamedFields(named) => {
            let field = &mut named[index];
            let is_empty = rest.is_empty() || {
                result = remove_in(&mut field.value, below, rest);
                result == Reset::Removed
                    && field.comments == Comments::default()
                    && is_empty_struct(&field.value, below)
            };
            if is_empty {
                named.remove(index);
            }
            if named.is_empty() {
                *fields = BsnFields::Unit;
            }
        }
        BsnFields::UnnamedFields(items) => {
            if !rest.is_empty() {
                return remove_in(&mut items[index].node, below, rest);
            }
            if index + 1 < items.len() {
                result = Reset::Truncated;
            }
            items.truncate(index);
            if items.is_empty() {
                *fields = BsnFields::Unit;
            }
        }
        BsnFields::Unit => return Reset::Unwritten,
    }
    result
}

fn remove_in(written: &mut BsnValue, value: Option<&dyn PartialReflect>, path: &[Access]) -> Reset {
    let Some((access, rest)) = path.split_first() else {
        return Reset::Unwritten;
    };
    if is_bare(written, value) {
        if rest.is_empty() {
            *written = BsnValue::Type(BsnType::path(["Some"]));
            return Reset::Removed;
        }
        return remove_in(written, child(value, access), rest);
    }
    match (written, value) {
        (BsnValue::Type(patch), Some(value)) => remove_field(&mut patch.fields, value, path),
        (BsnValue::List(items), _) => match access {
            Access::ListIndex(index) if !rest.is_empty() && *index < items.len() => {
                remove_in(&mut items[*index].node, child(value, access), rest)
            }
            _ => Reset::Unwritten,
        },
        _ => Reset::Unwritten,
    }
}

fn is_empty_struct(written: &BsnValue, value: Option<&dyn PartialReflect>) -> bool {
    let is_struct = value.is_some_and(|value| {
        matches!(
            value.reflect_ref(),
            ReflectRef::Struct(_) | ReflectRef::TupleStruct(_)
        )
    });
    matches!(written, BsnValue::Type(patch) if patch.fields == BsnFields::Unit) && is_struct
}

/// Fields that cannot be compared count as the same, and do not hide a change in other fields.
pub(crate) fn is_same(old: &dyn PartialReflect, new: &dyn PartialReflect) -> bool {
    compare(old, new, true)
}

/// Like [`is_same`], but fields that cannot be compared count as different.
fn is_equal(old: &dyn PartialReflect, new: &dyn PartialReflect) -> bool {
    compare(old, new, false)
}

/// Compares two values. `unknown` is the result for fields that cannot be compared.
fn compare(old: &dyn PartialReflect, new: &dyn PartialReflect, unknown: bool) -> bool {
    let is_same = |old, new| compare(old, new, unknown);
    let asset = |value: &dyn PartialReflect| {
        let asset = value.try_downcast_ref::<AssetValue>()?;
        Some(asset.value_type_path().to_string())
    };
    if asset(old) != asset(new) {
        return false;
    }
    if is_handle(old) {
        return old.reflect_partial_eq(new).unwrap_or(unknown);
    }
    match (old.reflect_ref(), new.reflect_ref()) {
        (ReflectRef::Struct(old), ReflectRef::Struct(new)) => {
            let mut fields = old.iter_fields().zip(new.iter_fields());
            fields.all(|((_, old), (_, new))| is_same(old, new))
        }
        (ReflectRef::TupleStruct(old), ReflectRef::TupleStruct(new)) => {
            let mut fields = old.iter_fields().zip(new.iter_fields());
            fields.all(|(old, new)| is_same(old, new))
        }
        (ReflectRef::Enum(old), ReflectRef::Enum(new)) => {
            let mut fields = old.iter_fields().zip(new.iter_fields());
            old.variant_name() == new.variant_name()
                && fields.all(|(old, new)| is_same(old.value(), new.value()))
        }
        (ReflectRef::List(old), ReflectRef::List(new)) => {
            old.len() == new.len()
                && old
                    .iter()
                    .zip(new.iter())
                    .all(|(old, new)| is_same(old, new))
        }
        (ReflectRef::Array(old), ReflectRef::Array(new)) => {
            old.len() == new.len()
                && old
                    .iter()
                    .zip(new.iter())
                    .all(|(old, new)| is_same(old, new))
        }
        _ => old.reflect_partial_eq(new).unwrap_or(unknown) || (is_nan(old) && is_nan(new)),
    }
}

fn is_handle(value: &dyn PartialReflect) -> bool {
    value.get_represented_type_info().is_some_and(|info| {
        let table = info.type_path_table();
        table.crate_name() == Some("bevy_asset") && table.ident() == Some("Handle")
    })
}

fn is_nan(value: &dyn PartialReflect) -> bool {
    let small = value.try_downcast_ref::<f32>();
    let large = value.try_downcast_ref::<f64>();
    small.is_some_and(|value| value.is_nan()) || large.is_some_and(|value| value.is_nan())
}

struct Writer {
    missing: Missing,
}

/// The value of a field before and after a change, and what is known about its type.
#[derive(Clone, Copy)]
struct Change<'v> {
    old: &'v dyn PartialReflect,
    new: &'v dyn PartialReflect,
    ty: ValueType<'v>,
    /// The path below the field to one that is written even if it stays the same.
    forced: Option<&'v [Access<'static>]>,
    /// The path below the field to a list, and what is known about the change of its items.
    items: Option<(&'v [Access<'static>], ListChange)>,
}

impl Writer {
    fn component(
        &self,
        node: &mut SceneNode,
        entries: &[usize],
        change: Change<'_>,
        names_variant: impl Fn(&BsnType) -> bool,
    ) -> Result<(), EditSceneError> {
        let Change { new, ty, .. } = change;
        let last = *entries.last().expect("a part has an entry");
        if let (ReflectRef::Enum(old), ReflectRef::Enum(new)) =
            (change.old.reflect_ref(), new.reflect_ref())
        {
            let patch = patch_mut(node, last);
            if old.variant_name() != new.variant_name() {
                let has_variant = names_variant(patch);
                return self.variant(patch, new, ty, has_variant);
            }
        }
        for (access, field) in change.fields()? {
            let is_enum = matches!(new.reflect_ref(), ReflectRef::Enum(_));
            let has_field = |entry: &&usize| {
                patch_of(&node.entries[**entry])
                    .is_some_and(|fields| position(fields, &access).is_some())
            };
            let entry = entries.iter().rev().find(has_field);
            let entry = *entry.filter(|_| !is_enum).unwrap_or(&last);
            self.field(&mut patch_mut(node, entry).fields, access, field, change)?;
        }
        Ok(())
    }

    /// Writes another variant. Fields with a default are left out if possible.
    fn variant(
        &self,
        patch: &mut BsnType,
        new: &dyn Enum,
        ty: ValueType<'_>,
        has_variant: bool,
    ) -> Result<(), EditSceneError> {
        let is_option = ty.is_option(new.as_partial_reflect());
        let fields = match self.missing {
            Missing::Changes if !is_option => BsnFields::Unit,
            _ => ty.write_variant(new)?,
        };
        if patch.variant.take().is_none() && has_variant {
            patch.path.segments.pop();
        }
        patch.path.segments.push(new.variant_name().into());
        patch.fields = fields;
        Ok(())
    }

    fn field(
        &self,
        fields: &mut BsnFields,
        access: Access<'_>,
        field: Change<'_>,
        whole: Change<'_>,
    ) -> Result<(), EditSceneError> {
        if let Access::Field(name) = &access {
            if !matches!(fields, BsnFields::NamedFields(_)) {
                *fields = BsnFields::NamedFields(Vec::new());
            }
            let BsnFields::NamedFields(fields) = fields else {
                unreachable!()
            };
            return match fields.iter_mut().find(|field| field.name == **name) {
                Some(written) => self.value(&mut written.value, field),
                None => {
                    let value = self.missing(field)?;
                    fields.push(BsnNamedField::new(name.to_string(), value).into());
                    Ok(())
                }
            };
        }
        let Access::TupleIndex(index) = access else {
            return Ok(());
        };
        if !matches!(fields, BsnFields::UnnamedFields(_)) {
            *fields = BsnFields::UnnamedFields(Vec::new());
        }
        let BsnFields::UnnamedFields(items) = fields else {
            unreachable!()
        };
        if let Some(item) = items.get_mut(index) {
            return self.value(item, field);
        }
        for index in items.len()..index {
            if let Some(value) = child(Some(whole.new), &Access::TupleIndex(index)) {
                if is_unknown(value) {
                    return Err(EditSceneError::AfterUnknown(index));
                }
                items.push(whole.ty.field(whole.new, index).write(value)?.into());
            }
        }
        items.push(self.missing(field)?.into());
        Ok(())
    }

    /// The text for a field that is not written yet.
    fn missing(&self, change: Change<'_>) -> Result<BsnValue, EditSceneError> {
        let Change { old, new, ty, .. } = change;
        if let Some(asset) = new.try_downcast_ref::<AssetValue>() {
            return Ok(ty.write_asset(asset, self.missing == Missing::Changes)?);
        }
        if self.missing == Missing::Changes
            && let Some(name) = ty.name(new)
        {
            let changes = |name: Path| {
                let mut value = BsnValue::Type(BsnType::path(name));
                self.value(&mut value, change)?;
                Ok(value)
            };
            match (old.reflect_ref(), new.reflect_ref()) {
                (_, ReflectRef::Struct(_)) => return changes(name),
                (ReflectRef::TupleStruct(_), ReflectRef::TupleStruct(_)) => {
                    return ty.write(new).or_else(|_| changes(name));
                }
                (ReflectRef::Enum(old), ReflectRef::Enum(new))
                    if old.variant_name() != new.variant_name() && !ty.is_option(change.new) =>
                {
                    let mut patch = BsnType::path(name);
                    self.variant(&mut patch, new, ty, false)?;
                    return Ok(BsnValue::Type(patch));
                }
                _ => {}
            }
        }
        Ok(ty.write(new)?)
    }

    /// Changes a value that is written already, and keeps the parts of it that stay the same.
    fn value(&self, value: &mut BsnValue, change: Change<'_>) -> Result<(), EditSceneError> {
        let Change { old, new, ty, .. } = change;
        let old_asset = old.try_downcast_ref::<AssetValue>();
        if let Some(asset) = new.try_downcast_ref::<AssetValue>()
            && old_asset.is_none_or(|old| old.value_type_path() != asset.value_type_path())
        {
            *value = ty.write_asset(asset, self.missing == Missing::Changes)?;
            return Ok(());
        }
        match (value, old.reflect_ref(), new.reflect_ref()) {
            (value, ReflectRef::Enum(old), ReflectRef::Enum(_))
                if old.variant_name() == "Some"
                    && ty.is_option(new)
                    && is_bare(value, Some(new)) =>
            {
                for (_, field) in change.fields()? {
                    self.value(value, field)?;
                }
            }
            (BsnValue::Type(patch), ReflectRef::Enum(old), ReflectRef::Enum(new))
                if old.variant_name() != new.variant_name() && !ty.is_option(change.new) =>
            {
                self.variant(patch, new, ty, true)?;
            }
            (BsnValue::Type(patch), old, _) if is_same_form(&old, new) => {
                for (access, field) in change.fields()? {
                    self.field(&mut patch.fields, access, field, change)?;
                }
            }
            (BsnValue::List(items), ReflectRef::List(old), ReflectRef::List(new))
                if items.len() == old.len() =>
            {
                self.items(items, old.iter().collect(), new.iter().collect(), change)?;
            }
            (BsnValue::List(items), ReflectRef::Array(old), ReflectRef::Array(new))
                if items.len() == old.len() =>
            {
                self.items(items, old.iter().collect(), new.iter().collect(), change)?;
            }
            (value, ..) => *value = ty.write(new)?,
        }
        Ok(())
    }

    /// Changes the items of a list. Those that are only moved keep their text.
    fn items<'v>(
        &self,
        written: &mut Vec<Commented<BsnValue>>,
        old: Vec<&'v dyn PartialReflect>,
        new: Vec<&'v dyn PartialReflect>,
        list: Change<'v>,
    ) -> Result<(), EditSceneError> {
        let ty = list.ty.item();
        let is_resized = old.len() != new.len();
        let mut texts = written.drain(..).map(Some).collect::<Vec<_>>();
        if let Some(([], change)) = list.items
            && let Some(indices) = change.old_indices(old.len())
            && indices.len() == new.len()
        {
            for (index, new) in indices.into_iter().zip(new) {
                let text = index.and_then(|index| texts[index].take().zip(Some(old[index])));
                let Some((mut text, old)) = text else {
                    written.push(ty.write(new)?.into());
                    continue;
                };
                if !is_same(old, new) {
                    self.value(&mut text, Change::new(old, new, ty))?;
                }
                written.push(text);
            }
            return Ok(());
        }
        let below = |index: usize| {
            let (path, change) = list.items?;
            let (first, path) = path.split_first()?;
            (*first == Access::ListIndex(index)).then_some((path, change))
        };
        let mut items = new
            .iter()
            .enumerate()
            .map(|(index, new)| {
                let is_kept = old.get(index).is_some_and(|old| match is_resized {
                    true => is_equal(*old, *new),
                    false => is_same(*old, *new) && below(index).is_none(),
                });
                texts.get_mut(index).filter(|_| is_kept)?.take()
            })
            .collect::<Vec<_>>();
        for (index, (item, new)) in items.iter_mut().zip(&new).enumerate() {
            if item.is_none() && below(index).is_none() {
                let mut unused = texts.iter_mut().zip(&old);
                *item = unused
                    .find(|(text, old)| text.is_some() && is_equal(**old, *new))
                    .and_then(|(text, _)| text.take());
            }
        }
        for (index, (item, new)) in items.into_iter().zip(new).enumerate() {
            let text = texts.get_mut(index).and_then(Option::take);
            let item = match (item, text) {
                (Some(kept), _) => kept,
                (None, Some(mut text)) if !is_resized => {
                    let change = Change {
                        items: below(index),
                        ..Change::new(old[index], new, ty)
                    };
                    self.value(&mut text, change)?;
                    text
                }
                _ => ty.write(new)?.into(),
            };
            written.push(item);
        }
        Ok(())
    }
}

impl<'v> Change<'v> {
    fn new(old: &'v dyn PartialReflect, new: &'v dyn PartialReflect, ty: ValueType<'v>) -> Self {
        Self {
            old,
            new,
            ty,
            forced: None,
            items: None,
        }
    }

    /// The fields that are written, of a struct or of two enums with the same variant.
    fn fields(self) -> Result<Vec<(Access<'v>, Change<'v>)>, UnwritableValue> {
        let (ty, new) = (self.ty, self.new);
        let len = match new.reflect_ref() {
            ReflectRef::Struct(new) => new.field_len(),
            ReflectRef::TupleStruct(new) => new.field_len(),
            ReflectRef::Enum(new) => new.field_len(),
            _ => return Err(ty.unwritable(new)),
        };
        let field = |index| {
            let name = match new.reflect_ref() {
                ReflectRef::Struct(new) => new.name_at(index),
                ReflectRef::Enum(new) => new.name_at(index),
                _ => None,
            };
            let access = match name {
                Some(name) => Access::Field(name.to_string().into()),
                None => Access::TupleIndex(index),
            };
            let forced = self.forced.and_then(|path| path.split_first());
            let forced = forced.filter(|(first, _)| **first == access);
            let field = Change {
                old: child(Some(self.old), &access)?,
                new: child(Some(new), &access)?,
                ty: ty.field(new, index),
                forced: forced.map(|(_, path)| path),
                items: self.items.and_then(|(path, change)| {
                    let (first, path) = path.split_first()?;
                    (*first == access).then_some((path, change))
                }),
            };
            let is_changed =
                field.forced.is_some() || field.items.is_some() || !is_same(field.old, field.new);
            is_changed.then_some((access, field))
        };
        Ok((0..len).filter_map(field).collect())
    }
}

/// Whether two values have the same fields.
fn is_same_form(old: &ReflectRef, new: &dyn PartialReflect) -> bool {
    match (old, new.reflect_ref()) {
        (ReflectRef::Struct(_), ReflectRef::Struct(_))
        | (ReflectRef::TupleStruct(_), ReflectRef::TupleStruct(_)) => true,
        (ReflectRef::Enum(old), ReflectRef::Enum(new)) => old.variant_name() == new.variant_name(),
        _ => false,
    }
}

fn patch_of(entry: &Commented<BsnEntry>) -> Option<&BsnFields> {
    match &entry.node {
        BsnEntry::FromTemplatePatch(patch) => Some(&patch.fields),
        _ => None,
    }
}

fn patch_mut(node: &mut SceneNode, entry: usize) -> &mut BsnType {
    match &mut node.entries[entry].node {
        BsnEntry::FromTemplatePatch(patch) => patch,
        _ => panic!("only patches give a value to a component other than `Name`"),
    }
}
