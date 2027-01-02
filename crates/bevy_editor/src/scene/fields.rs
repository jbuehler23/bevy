//! The rows of the details panel for an entity of a scene, and writing their values.
//!
//! The text of the scene is what both read and change. The value of a component comes from the entries
//! of the scene, on top of the default of its type. The type is one of the app, or one that
//! [`SceneTypes`] describes.

use core::any::TypeId;

use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_asset::AssetServer;
use bevy_ecs::{
    component::Component,
    entity::Entity,
    name::Name,
    reflect::{AppTypeRegistry, ReflectComponent},
    world::World,
};
use bevy_inspector::{
    details_panel::{
        change_described_items, change_items, default_item, described_field_entry, field_entries,
        field_entry, has_same_items, write_described_field, write_field, ComponentKey,
        DetailsShownItems, FieldEntry, FieldMark, FieldMixed, FieldValue, ItemChange, ItemKey,
    },
    DetailsGroup,
};
use bevy_reflect::{
    list::DynamicList, prelude::ReflectDefault, FromReflect, PartialReflect, ReflectPath, TypePath,
};
use bevy_remote::schemas::{
    dynamic::{default_dynamic, OpaqueJson},
    reflect_json::JsonReader,
};
use bevy_scene_document::{
    component_with_path, edit_scene_items, has_scene_component, included_component, included_parts,
    is_field_written, preview_of, replace_scene_field, scene_parts, set_scene_field,
    unwritable_field_reason, AssetValue, ListChange, SceneComponent, SceneNode, ScenePart,
    SceneProblems, SceneTypes,
};

/// The groups of rows for `entity` of a scene.
pub(crate) fn details_groups(world: &World, entity: Entity) -> Vec<DetailsGroup> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let types = world.get_resource::<SceneTypes>();
    let shown = world.get_resource::<DetailsShownItems>().cloned();
    let shown = shown.unwrap_or_default();
    let text_group = |entry: usize, name: String, fields: Vec<FieldEntry>| DetailsGroup {
        key: format!("#entry {entry}").as_str().into(),
        name,
        fields: problem_rows(world, entity, &[entry])
            .into_iter()
            .chain(fields)
            .collect(),
    };
    let parts = scene_parts(world, entity).into_iter();
    parts
        .chain(included_parts(world, entity))
        .filter_map(|part| {
            Some(match part {
                ScenePart::Name { name, .. } => DetailsGroup {
                    key: Name::type_path().into(),
                    name: "Name".into(),
                    fields: field_entries(&name, &registry),
                },
                ScenePart::Include { entry, path } => text_group(
                    entry,
                    "Included scene".into(),
                    [FieldEntry::text("path", path)].into(),
                ),
                ScenePart::Component(part) => {
                    let table = registry.get(part.component)?.type_info().type_path_table();
                    let value = part.value().as_partial_reflect();
                    let fields = shown.field_entries(table.path(), value, &registry);
                    let component = SceneComponent::Own(part.component);
                    DetailsGroup {
                        key: table.path().into(),
                        name: table.short_path().into(),
                        fields: mark(world, entity, &component, &part.entries, value, fields),
                    }
                }
                ScenePart::Described(part) => {
                    let ty = types?.get(&part.type_path)?;
                    let key = part.type_path.as_str();
                    let fields = shown.described_field_entries(key, part.value(), ty);
                    let component = SceneComponent::Described(part.type_path.clone());
                    let value = part.value();
                    let mut rows = problem_rows(world, entity, &part.entries);
                    rows.extend(mark(
                        world,
                        entity,
                        &component,
                        &part.entries,
                        value,
                        fields,
                    ));
                    let own = registry.get_with_type_path(key);
                    let preview =
                        preview_of(world, entity).and_then(|it| world.get_entity(it).ok());
                    let is_drawn = own
                        .zip(preview)
                        .is_some_and(|(own, preview)| preview.contains_type_id(own.type_id()));
                    let text = match is_drawn {
                        true => "Drawn without the fields that only the project has",
                        false => "Not drawn",
                    };
                    rows.push(FieldEntry::text("preview", text.into()));
                    DetailsGroup {
                        key: ComponentKey::from(part.type_path.as_str()),
                        name: ty.short_path().into(),
                        fields: rows,
                    }
                }
                ScenePart::DescribedList { entry, name } => {
                    let text = "The entities in this list are not drawn".into();
                    text_group(entry, name, [FieldEntry::text("preview", text)].into())
                }
                ScenePart::Unresolved {
                    entry,
                    name,
                    fields,
                } => {
                    let fields = fields.into_iter();
                    let fields = fields.map(|(label, value)| FieldEntry::text(&label, value));
                    text_group(entry, name, fields.collect())
                }
            })
        })
        .collect()
}

/// A row for each problem of the entries at the positions `entries`.
fn problem_rows(world: &World, entity: Entity, entries: &[usize]) -> Vec<FieldEntry> {
    let Some(problems) = world.get::<SceneProblems>(entity) else {
        return Vec::new();
    };
    problems
        .0
        .iter()
        .filter(|problem| entries.contains(&problem.entry))
        .enumerate()
        .map(|(index, problem)| {
            let mut row = FieldEntry::text("problem", problem.message.clone());
            row.path = format!("#problem {index}");
            row
        })
        .collect()
}

/// Marks the rows that the scene sets, and makes those that have no text read-only.
fn mark(
    world: &World,
    entity: Entity,
    component: &SceneComponent,
    entries: &[usize],
    value: &dyn PartialReflect,
    fields: Vec<FieldEntry>,
) -> Vec<FieldEntry> {
    let Some(node) = world.get::<SceneNode>(entity) else {
        return fields;
    };
    let mut unwritable: Option<String> = None;
    fields
        .into_iter()
        .map(|mut field| {
            let is_inside = |path: &String| {
                field
                    .path
                    .strip_prefix(path.as_str())
                    .is_some_and(|rest| path.is_empty() || rest.starts_with(['.', '[']))
            };
            if unwritable.as_ref().is_some_and(is_inside) {
                return field.into_read_only();
            }
            if let Some(reason) = unwritable_field_reason(world, component, value, &field.path) {
                unwritable = Some(field.path.clone());
                let mut field = field.into_read_only();
                if let FieldValue::Label(text) = &mut field.value {
                    *text = match text.is_empty() {
                        true => reason,
                        false => format!("{text} ({reason})"),
                    };
                }
                return field;
            }
            if let Some(items) = &mut field.items
                && items.problem.is_none()
            {
                items.problem = no_new_item(world, component, value, &field.path);
            }
            let is_item = field.path.ends_with(']');
            if field.path.is_empty() || is_item || field.annotations.read_only {
                return field;
            }
            field.mark = if is_field_written(node, entries, value, &field.path) {
                FieldMark::Set
            } else if is_unknown(value, &field.path) {
                FieldMark::Missing
            } else {
                FieldMark::Default
            };
            field
        })
        .collect()
}

/// Why an item with the default of its type cannot be written in the list at `path`.
fn no_new_item(
    world: &World,
    component: &SceneComponent,
    value: &dyn PartialReflect,
    path: &str,
) -> Option<String> {
    let SceneComponent::Own(_) = component else {
        return None;
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    let item = default_item(field_at(value, path)?, &registry)?;
    if let Some(FieldValue::Asset { path: None, .. }) = field_entries(&*item, &registry)
        .first()
        .map(|field| &field.value)
    {
        return Some("An empty handle cannot be written in a scene".into());
    }
    let mut items = DynamicList::default();
    items.push_box(item);
    unwritable_field_reason(world, component, &items, "[0]")
}

fn change_value(
    registry: &AppTypeRegistry,
    types: Option<&SceneTypes>,
    component: &SceneComponent,
    value: &mut dyn PartialReflect,
    path: &str,
    change: &ItemChange,
) -> Result<(), String> {
    match component {
        SceneComponent::Own(_) => change_items(value, path, change, &registry.read()),
        SceneComponent::Described(type_path) => {
            let ty = types.and_then(|types| types.get(type_path));
            let ty = ty.ok_or("the type is not described")?;
            change_described_items(value, path, change, ty)
        }
    }
}

/// Whether the field at `path` is not written and has no known default.
fn is_unknown(value: &dyn PartialReflect, path: &str) -> bool {
    path.reflect_element(value).is_ok_and(|field| {
        let json = field.try_downcast_ref::<OpaqueJson>();
        json.is_some_and(|json| json.0.is_none())
    })
}

/// The component with the type path `key`, or with the short name `key` if it is the only one.
pub(crate) fn component_of_key(world: &World, key: &str) -> Result<SceneComponent, String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let types = world.get_resource::<SceneTypes>();
    component_with_path(&registry, types, key)
        .or_else(|| {
            let own = registry.iter().filter(|registration| {
                registration.contains::<ReflectComponent>()
                    && registration.type_info().type_path_table().short_path() == key
            });
            let own = own.map(|registration| registration.type_info().type_path());
            let described = types.into_iter().flat_map(SceneTypes::iter);
            let described =
                described.filter(|ty| ty.short_path() == key && ty.component_info().is_some());
            let mut named = own.chain(described.map(|ty| ty.type_path()));
            let path = named.next()?;
            named.all(|other| other == path).then_some(())?;
            component_with_path(&registry, types, path)
        })
        .ok_or_else(|| format!("no component, or more than one, has the name `{key}`"))
}

/// Whether the scene has an entry for the component, or the entity has it because of another one or from
/// the scene file it is placed from.
pub(crate) fn has_component(world: &World, entity: Entity, component: &SceneComponent) -> bool {
    has_scene_component(world, entity, component) || part_of(world, entity, component).is_some()
}

fn part_of(world: &World, entity: Entity, component: &SceneComponent) -> Option<ScenePart> {
    let mut parts = scene_parts(world, entity).into_iter();
    parts
        .find(|part| match (part, component) {
            (ScenePart::Component(part), SceneComponent::Own(id)) => part.component == *id,
            (ScenePart::Described(part), SceneComponent::Described(path)) => {
                part.type_path == *path
            }
            _ => false,
        })
        .or_else(|| included_component(world, entity, component))
}

fn value_of(part: &ScenePart) -> Option<&dyn PartialReflect> {
    match part {
        ScenePart::Component(part) => Some(part.value().as_partial_reflect()),
        ScenePart::Described(part) => Some(part.value()),
        _ => None,
    }
}

/// The component `C` that `entity` has in the scene.
pub(super) fn component_in_scene<C: Component + Clone>(world: &World, entity: Entity) -> Option<C> {
    let part = part_of(world, entity, &SceneComponent::Own(TypeId::of::<C>()))?;
    value_of(&part)?.try_downcast_ref::<C>().cloned()
}

/// The value of the field at `path` of a component.
pub(crate) fn field_value<T: FromReflect>(
    world: &World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
) -> Option<T> {
    let part = part_of(world, entity, component)?;
    T::from_reflect(field_at(value_of(&part)?, path)?)
}

/// Whether the field at `path` of a component is known to have `value`.
pub(crate) fn has_value(
    world: &World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
    value: &FieldValue,
) -> bool {
    let part = part_of(world, entity, component);
    let Some(field) = part.as_ref().and_then(value_of) else {
        return false;
    };
    let row = match component {
        SceneComponent::Own(_) => {
            let registry = world.resource::<AppTypeRegistry>().read();
            field_entry(field, path, &registry)
        }
        SceneComponent::Described(type_path) => {
            let types = world.get_resource::<SceneTypes>();
            let ty = types.and_then(|types| types.get(type_path));
            ty.and_then(|ty| described_field_entry(field, path, ty))
        }
    };
    row.is_some_and(|row| FieldMixed::of(&row.value, value).is_same())
}

/// Writes `value` into the field at `path` of a component. Returns whether the value fits the field.
pub(crate) fn write(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
    value: &FieldValue,
) -> Result<bool, String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let types = world.get_resource::<SceneTypes>().cloned();
    let assets = world.get_resource::<AssetServer>().cloned();
    if let FieldValue::Asset {
        path: file,
        value: kind,
        ..
    } = value
    {
        let part = part_of(world, entity, component).ok_or("the component has no value")?;
        let old = value_of(&part).and_then(|value| field_at(value, path));
        let old = old.ok_or_else(|| format!("there is no field `{path}`"))?;
        let held = old.try_downcast_ref::<AssetValue>();
        if let (Some(held), Some(kind)) = (held, kind)
            && held.value_type_path() == kind
        {
            return Ok(true);
        }
        let new = match (kind, file) {
            (Some(kind), _) => {
                let field = held.map_or_else(
                    || old.try_as_reflect().map(|old| old.as_any().type_id()),
                    AssetValue::field_type,
                );
                let value = default_asset_value(world, component, kind)
                    .ok_or_else(|| format!("`{kind}` has no default"))?;
                let is_own = matches!(component, SceneComponent::Own(_));
                let value = AssetValue::new(field.filter(|_| is_own), kind, value);
                Some(Box::new(value) as Box<dyn PartialReflect>)
            }
            (None, Some(file)) if let Some(held) = held => Some(match held.field_type() {
                Some(field) => JsonReader::new(&registry.read())
                    .with_assets(assets.as_ref())
                    .read(field, &file.as_str().into())
                    .map_err(|error| error.to_string())?
                    .into_partial_reflect(),
                None => Box::new(file.clone()),
            }),
            _ => None,
        };
        if let Some(new) = new {
            return replace_scene_field(world, entity, component, path, &*new)
                .map(|_| true)
                .map_err(|error| error.to_string());
        }
    }
    let mut fits = false;
    set_scene_field(world, entity, component, path, |target| {
        fits = match component {
            SceneComponent::Own(_) => {
                write_field(target, path, value, &registry.read(), assets.as_ref())
            }
            SceneComponent::Described(type_path) => types
                .as_ref()
                .and_then(|types| types.get(type_path))
                .is_some_and(|ty| write_described_field(target, path, value, ty)),
        };
    })
    .map_err(|error| error.to_string())?;
    Ok(fits)
}

/// The default of the type with the type path `kind`, for a field of `component`.
fn default_asset_value(
    world: &World,
    component: &SceneComponent,
    kind: &str,
) -> Option<Box<dyn PartialReflect>> {
    match component {
        SceneComponent::Own(_) => {
            let registry = world.resource::<AppTypeRegistry>().read();
            let default = registry
                .get_with_type_path(kind)?
                .data::<ReflectDefault>()?;
            Some(default.default().into_partial_reflect())
        }
        SceneComponent::Described(_) => {
            let ty = world.get_resource::<SceneTypes>()?.get(kind)?;
            ty.has_default().then(|| default_dynamic(ty))
        }
    }
}

/// Changes the items of the list at `path` of a component.
pub(crate) fn write_items(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    path: &str,
    change: &ItemChange,
) -> Result<(), String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let types = world.get_resource::<SceneTypes>().cloned();
    let mut changed = Ok(());
    edit_scene_items(world, entity, component, path, |target| {
        changed = change_value(&registry, types.as_ref(), component, target, path, change);
        changed.as_ref().ok()?;
        list_change(target, path, change)
    })
    .map_err(|error| error.to_string())?;
    changed
}

/// What `change` did to the list at `path` of `value`.
fn list_change(value: &dyn PartialReflect, path: &str, change: &ItemChange) -> Option<ListChange> {
    match change {
        ItemChange::Add => {
            let list = field_at(value, path)?.reflect_ref().as_list().ok()?;
            Some(ListChange::Add(list.len().checked_sub(1)?))
        }
        ItemChange::Remove(ItemKey::Index(index)) => Some(ListChange::Remove(*index)),
        ItemChange::Move { from, to } => Some(ListChange::Move {
            from: *from,
            to: *to,
        }),
        ItemChange::AddKey(_) | ItemChange::Remove(ItemKey::Key(_)) => None,
    }
}

fn field_at<'v>(value: &'v dyn PartialReflect, path: &str) -> Option<&'v dyn PartialReflect> {
    match path {
        "" => Some(value),
        path => path.reflect_element(value).ok(),
    }
}

/// Whether the lists at `path` of a component of `entities` have the same items.
pub(crate) fn have_same_items(
    world: &World,
    entities: &[Entity],
    component: &SceneComponent,
    path: &str,
) -> bool {
    let parts = entities
        .iter()
        .filter_map(|entity| part_of(world, *entity, component))
        .collect::<Vec<_>>();
    let mut values = parts.iter().filter_map(value_of);
    let first = values.next();
    first.is_none_or(|first| values.all(|value| has_same_items(first, value, path)))
}
