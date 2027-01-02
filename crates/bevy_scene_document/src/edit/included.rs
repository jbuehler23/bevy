use super::{
    component_of, find_part, has_entry, included_part, insert_component, is_entry_of, is_same,
    node_of, parse, patch_of, remove_scene_component, replace_scene_field, reset_scene_field,
    set_node, with_type, EditSceneError, FoundPart, SceneComponent,
};
use crate::{
    clear_locations, preview::include_of, resolve::component_parts, resolve::include_path,
    spawn_scene_entity, value::child, value_text, InSceneList, SceneNode, ScenePart,
};
use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use bevy_asset::Assets;
use bevy_bsn::types::{BsnEntry, BsnFields, BsnValue, Commented, Comments, Path};
use bevy_ecs::{name::Name, prelude::*};
use bevy_platform::collections::HashSet;
use bevy_reflect::{Access, PartialReflect, ReflectPath, ReflectRef};
use bevy_remote::schemas::dynamic::clone_dynamic;
use bevy_scene::ScenePatch;
use core::any::TypeId;
use thiserror::Error;

/// A value that an entity has in place of the one from the scene it includes, see [`include_changes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncludeChange {
    /// The component.
    pub component: SceneComponent,
    /// The path of the field within the component. It is empty for the whole component, which is the
    /// case for an enum and for a component that the included scene does not have.
    pub path: String,
    /// The text of the value in the included scene, or `None` if that has no such component.
    pub old: Option<String>,
    /// The text of the value that the entity has.
    pub new: String,
}

/// Why an entity cannot be separated from the scene it includes.
#[derive(Error, Clone, Debug, PartialEq, Eq)]
pub enum UnpackError {
    /// The entity includes no scene.
    #[error("The entity includes no scene")]
    NoInclude,
    /// The included scene is not loaded.
    #[error("{0} is not loaded")]
    NotLoaded(String),
}

/// Lists the values that `entity` writes over those of the scene it includes, in the order of its
/// entries. Its name and its scene lists are not part of this. Returns `None` if it includes no scene or
/// one that is not loaded.
///
/// The old values are only known if scenes are loaded with [`UnresolvedEntries::LeaveOut`].
///
/// [`UnresolvedEntries::LeaveOut`]: bevy_scene::UnresolvedEntries::LeaveOut
pub fn include_changes(world: &World, entity: Entity) -> Option<Vec<IncludeChange>> {
    let (node, include) = node_of(world, entity).ok()?;
    include.as_ref()?.scene.as_ref()?;
    let parts = component_parts(world, &node, include.as_ref());
    let own = parts.own.into_iter().map(FoundPart::Own);
    let described = parts.described.into_iter().map(FoundPart::Described);
    let mut found = own.chain(described).collect::<Vec<_>>();
    found.sort_by_key(|part| part.entries().first().copied());
    let mut changes = Vec::new();
    for part in found {
        let component = part.component();
        if component == SceneComponent::Own(TypeId::of::<Name>()) {
            continue;
        }
        let old = included_part(world, &node, include.as_ref(), &component);
        let old = old.as_ref().and_then(part_value);
        let new = part.value();
        for path in changed_paths(&node, part.entries(), new, old) {
            changes.push(IncludeChange {
                old: old.map(|old| text_at(world, &component, old, &path)),
                new: text_at(world, &component, new, &path),
                component: component.clone(),
                path,
            });
        }
    }
    Some(changes)
}

/// The components that `entity` gets from the scene it includes and does not write itself, with their
/// values.
pub fn included_parts(world: &World, entity: Entity) -> Vec<ScenePart> {
    let Ok((node, include)) = node_of(world, entity) else {
        return Vec::new();
    };
    let Some(include) = include.filter(|include| include.scene.is_some()) else {
        return Vec::new();
    };
    let entries = include.entries.iter();
    let components = entries.filter_map(|entry| match &entry.node {
        BsnEntry::FromTemplatePatch(patch) => component_of(world, patch),
        _ => None,
    });
    let mut listed = Vec::new();
    for component in components {
        if !listed.contains(&component) && !has_entry(world, &node, &component) {
            listed.push(component);
        }
    }
    let parts = listed.iter();
    parts
        .filter_map(|component| included_part(world, &node, Some(&include), component))
        .collect()
}

/// Gives the field at `path` of a component the value from the included scene again, or the whole
/// component if the path is empty. Returns whether anything changed.
pub fn reset_included_field(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
) -> Result<bool, EditSceneError> {
    if path.is_empty() {
        return remove_scene_component(world, entity, component);
    }
    if !reset_scene_field(world, entity, component, path)? {
        return Ok(false);
    }
    let (mut node, include) = node_of(world, entity)?;
    if included_part(world, &node, include.as_ref(), component).is_some() {
        node.entries.retain(|entry| {
            !is_entry_of(world, &entry.node, component)
                || !entry.comments.is_empty()
                || patch_of(entry) != Some(&BsnFields::Unit)
        });
        set_node(world, entity, node);
    }
    Ok(true)
}

/// Writes the value that `from` has in the field at `path` of a component to the same field of `to`, or
/// the whole component if the path is empty. Returns whether anything changed.
pub fn copy_scene_field(
    world: &mut World,
    from: Entity,
    to: Entity,
    component: &SceneComponent,
    path: &str,
) -> Result<bool, EditSceneError> {
    let (node, include) = node_of(world, from)?;
    let missing = || EditSceneError::Unusable(path.to_string());
    let found = find_part(world, &node, include.as_ref(), component).ok_or_else(missing)?;
    let (target, target_include) = node_of(world, to)?;
    let is_new = find_part(world, &target, target_include.as_ref(), component).is_none()
        && included_part(world, &target, target_include.as_ref(), component).is_none();
    if path.is_empty() && is_new {
        let entries = found.entries().iter();
        let entries = entries.map(|entry| node.entries[*entry].clone());
        insert_entries(world, to, entries.collect())?;
        return Ok(true);
    }
    let value = field_at(found.value(), path).ok_or_else(missing)?;
    replace_scene_field(world, to, component, path, &*clone_dynamic(value))
}

fn insert_entries(
    world: &mut World,
    entity: Entity,
    entries: Vec<Commented<BsnEntry>>,
) -> Result<(), EditSceneError> {
    let (mut node, _) = node_of(world, entity)?;
    for mut entry in entries {
        entry.location = None;
        insert_component(&mut node, entry);
    }
    set_node(world, entity, node);
    Ok(())
}

/// Replaces the include of `entity` with what the included scene is written with. The values of `entity`
/// stay as they are, and a scene that the included one includes stays an include.
pub fn unpack_scene(world: &mut World, entity: Entity) -> Result<(), UnpackError> {
    let node = world
        .get::<SceneNode>(entity)
        .cloned()
        .ok_or(UnpackError::NoInclude)?;
    let path = include_path(&node)
        .ok_or(UnpackError::NoInclude)?
        .to_string();
    let changes = include_changes(world, entity);
    let include = include_of(world, entity, &node);
    let patches = world.get_resource::<Assets<ScenePatch>>();
    let bsn = patches.and_then(|patches| patches.get(include?.handle.as_ref()?)?.bsn.clone());
    let (Some(changes), Some(bsn)) = (changes, bsn) else {
        return Err(UnpackError::NotLoaded(path));
    };
    let mut bsn = bsn.0.clone();
    clear_locations(&mut bsn);
    let unpacked = spawn_scene_entity(world, bsn);

    let mut lists = Vec::new();
    let mut merged = HashSet::new();
    for entry in node.entries.iter().skip(1) {
        match &entry.node {
            BsnEntry::Name(_) => set_name(world, unpacked, entry.clone()),
            BsnEntry::CachedScene(_) => {}
            BsnEntry::RelatedSceneList { .. } => lists.push(entry.clone()),
            BsnEntry::FromTemplatePatch(patch) => {
                let component = component_of(world, patch);
                let is_merged = component.clone().is_some_and(|component| {
                    let index = changes
                        .iter()
                        .position(|change| change.component == component);
                    index.is_some_and(|index| {
                        merged.contains(&index)
                            || merge(world, entity, unpacked, &changes[index..]) && {
                                merged.insert(index);
                                true
                            }
                    })
                });
                match component.filter(|_| is_merged) {
                    Some(component) => copy_comments(world, unpacked, &component, entry),
                    None => {
                        let _ = insert_entries(world, unpacked, Vec::from([entry.clone()]));
                    }
                }
            }
        }
    }
    move_lists(world, entity, unpacked, lists);
    let new = world.entity_mut(unpacked).take::<SceneNode>();
    world.despawn(unpacked);
    if let Some(mut new) = new {
        new.0.comments = node.0.comments.clone();
        add_comments(&mut new.0.comments, &node.entries[0].comments);
        new.0.location = node.0.location;
        set_node(world, entity, new);
    }
    Ok(())
}

/// Writes the `changes` of the component of the first one into `to`. If one cannot be written, `to`
/// stays as it is.
fn merge(world: &mut World, from: Entity, to: Entity, changes: &[IncludeChange]) -> bool {
    let Some(before) = world.get::<SceneNode>(to).cloned() else {
        return false;
    };
    let component = &changes[0].component;
    let mut changes = changes
        .iter()
        .filter(|change| change.component == *component);
    let is_written =
        changes.all(|change| copy_scene_field(world, from, to, component, &change.path).is_ok());
    if !is_written {
        set_node(world, to, before);
    }
    is_written
}

/// Adds the comments of `entry` and of its fields to those of the same component of `to`.
fn copy_comments(
    world: &mut World,
    to: Entity,
    component: &SceneComponent,
    entry: &Commented<BsnEntry>,
) {
    let Some(mut node) = world.get::<SceneNode>(to).cloned() else {
        return;
    };
    let mut entries = node.entries.iter_mut();
    let Some(written) = entries.rfind(|entry| is_entry_of(world, &entry.node, component)) else {
        return;
    };
    add_comments(&mut written.comments, &entry.comments);
    if let BsnEntry::FromTemplatePatch(patch) = &entry.node
        && let BsnFields::NamedFields(fields) = &patch.fields
    {
        for field in fields {
            let known = match &mut written.node {
                BsnEntry::FromTemplatePatch(patch) => match &mut patch.fields {
                    BsnFields::NamedFields(known) => {
                        known.iter_mut().find(|known| known.name == field.name)
                    }
                    _ => None,
                },
                _ => None,
            };
            match known {
                Some(known) => add_comments(&mut known.comments, &field.comments),
                None => add_comments(&mut written.comments, &field.comments),
            }
        }
    }
    set_node(world, to, node);
}

fn add_comments(to: &mut Comments, from: &Comments) {
    to.before.extend(from.before.iter().cloned());
    to.inside.extend(from.inside.iter().cloned());
    match to.after.is_empty() {
        true => to.after.clone_from(&from.after),
        false => to.before.extend(from.after.iter().cloned()),
    }
}

fn set_name(world: &mut World, entity: Entity, name: Commented<BsnEntry>) {
    let Some(mut node) = world.get_mut::<SceneNode>(entity) else {
        return;
    };
    let named = |entry: &Commented<BsnEntry>| matches!(entry.node, BsnEntry::Name(_));
    match node.entries.iter().rposition(named) {
        Some(index) => {
            add_comments(&mut node.entries[index].comments, &name.comments);
            node.entries[index].node = name.node;
        }
        None => {
            let index = usize::from(include_path(&node).is_some());
            node.entries.insert(index, name);
        }
    }
}

/// Moves the entities in the lists of `from` and then those in `lists` of `entity` below `entity`. They are
/// in the lists that `from` has afterwards.
fn move_lists(world: &mut World, entity: Entity, from: Entity, lists: Vec<Commented<BsnEntry>>) {
    let children = |world: &World, entity: Entity| {
        let children = world.get::<Children>(entity).into_iter().flatten();
        let children = children.filter_map(|child| {
            world.get::<SceneNode>(*child)?;
            Some((*child, world.get::<InSceneList>(*child)?.0))
        });
        children.collect::<Vec<_>>()
    };
    let (own, unpacked) = (children(world, entity), children(world, from));
    let mut indices = Vec::new();
    if let Some(mut node) = world.get_mut::<SceneNode>(from) {
        for list in lists {
            let known = node
                .lists()
                .position(|(_, path)| Some(path) == list_path(&list));
            indices.push(known.unwrap_or_else(|| node.lists().count()));
            let mut entries = node.entries.iter_mut();
            match entries
                .find(|entry| list_path(entry).is_some_and(|path| Some(path) == list_path(&list)))
            {
                Some(entry) => add_comments(&mut entry.comments, &list.comments),
                None => node.entries.push(list),
            }
        }
    }
    let own = own.into_iter().filter_map(|(child, list)| {
        let list = indices.get(list)?;
        Some((child, *list))
    });
    for (child, list) in unpacked.into_iter().chain(own) {
        world
            .entity_mut(child)
            .remove::<ChildOf>()
            .insert((InSceneList(list), ChildOf(entity)));
    }
}

fn list_path(entry: &Commented<BsnEntry>) -> Option<&Path> {
    match &entry.node {
        BsnEntry::RelatedSceneList {
            relationship_target_path,
            ..
        } => Some(relationship_target_path),
        _ => None,
    }
}

fn part_value(part: &ScenePart) -> Option<&dyn PartialReflect> {
    match part {
        ScenePart::Component(part) => Some(part.value()),
        ScenePart::Described(part) => Some(part.value()),
        _ => None,
    }
}

fn field_at<'v>(value: &'v dyn PartialReflect, path: &str) -> Option<&'v dyn PartialReflect> {
    match path {
        "" => Some(value),
        path => path.reflect_element(value).ok(),
    }
}

fn text_at(
    world: &World,
    component: &SceneComponent,
    value: &dyn PartialReflect,
    path: &str,
) -> String {
    let written = field_at(value, path).and_then(|field| {
        with_type(world, component, |ty| {
            ty.at(value, &parse(path)).write(field).ok()
        })
    });
    written.as_ref().map(value_text).unwrap_or_default()
}

/// The paths of the fields that the entries at the positions `entries` write. `new` is the value of the
/// component and `old` the one from the included scene.
fn changed_paths(
    node: &SceneNode,
    entries: &[usize],
    new: &dyn PartialReflect,
    old: Option<&dyn PartialReflect>,
) -> Vec<String> {
    let Some(old) = old else {
        return Vec::from([String::new()]);
    };
    if let ReflectRef::Enum(_) = new.reflect_ref() {
        return Vec::from([String::new()]);
    }
    let mut paths = Vec::new();
    for fields in entries
        .iter()
        .filter_map(|entry| patch_of(&node.entries[*entry]))
    {
        written_paths(fields, new, Some(old), "", &mut paths);
    }
    let mut known = HashSet::new();
    paths.retain(|path| known.insert(path.clone()));
    paths
}

/// Adds the paths of the values in `fields`, which are those of `new`. Vectors, lists and enums are one value.
fn written_paths(
    fields: &BsnFields,
    new: &dyn PartialReflect,
    old: Option<&dyn PartialReflect>,
    parent: &str,
    paths: &mut Vec<String>,
) {
    let join = |name: &str| match parent {
        "" => name.to_string(),
        _ => format!("{parent}.{name}"),
    };
    match fields {
        BsnFields::NamedFields(fields) => {
            for field in fields {
                let access = Access::Field(field.name.clone().into());
                let Some(new) = child(Some(new), &access) else {
                    continue;
                };
                let path = join(&field.name);
                match &field.value {
                    BsnValue::Type(value) if has_separate_fields(new) => {
                        written_paths(&value.fields, new, child(old, &access), &path, paths);
                    }
                    _ => paths.push(path),
                }
            }
        }
        BsnFields::UnnamedFields(items) => {
            for index in 0..items.len() {
                let access = Access::TupleIndex(index);
                let (new, old) = (child(Some(new), &access), child(old, &access));
                let is_kept = new.zip(old).is_some_and(|(new, old)| is_same(old, new));
                if new.is_some() && !is_kept {
                    paths.push(join(&index.to_string()));
                }
            }
        }
        BsnFields::Unit => {}
    }
}

fn has_separate_fields(value: &dyn PartialReflect) -> bool {
    let is_vector = value.get_represented_type_info().is_some_and(|info| {
        let table = info.type_path_table();
        table.crate_name() == Some("glam")
    });
    matches!(value.reflect_ref(), ReflectRef::Struct(_)) && !is_vector
}
