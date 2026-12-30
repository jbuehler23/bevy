//! Showing and editing the fields of several selected entities at once.

use alloc::{borrow::Cow, format, string::ToString, vec::Vec};

use bevy_ecs::{
    component::{Component, ComponentId, ComponentInfo},
    entity::Entity,
    lifecycle::Remove,
    observer::On,
    reflect::{AppTypeRegistry, ReflectComponent},
    system::Commands,
    world::World,
};
use bevy_feathers::controls::{HardLimit, NumberInputShift};
use bevy_math::{BVec3, DVec3};
use bevy_reflect::{PartialReflect, TypeRegistry};
use bevy_ui_widgets::NumericValue;

use super::{
    edit::same_value, items::has_same_items, rotation::shown_angle, ComponentDetails, ComponentKey,
    DetailsIndex, DetailsShownItems, FieldEdit, FieldEntry, FieldMark, FieldValue, OtherAngles,
};
use crate::{
    InspectableEntity, InspectorAlsoSelected, InspectorDetails, InspectorSelection, InspectorSource,
};

/// Whether the selected entities have different values in a field.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum FieldMixed {
    /// They have the same value.
    #[default]
    No,
    /// They have different values, or some do not have the field.
    Yes,
    /// Some of the angles of a rotation around the X, Y and Z axes are different.
    Angles(BVec3),
}

impl FieldMixed {
    /// Whether the entities have the same value.
    pub fn is_same(self) -> bool {
        self == Self::No
    }

    /// Whether the angle of a rotation around the axis at the index `axis` is different.
    pub fn angle(self, axis: usize) -> bool {
        match self {
            Self::No => false,
            Self::Yes => true,
            Self::Angles(angles) => angles.test(axis),
        }
    }

    pub(super) fn without_angle(self, axis: usize) -> Self {
        let mut angles = BVec3::from_array([0, 1, 2].map(|axis| self.angle(axis)));
        angles.set(axis, false);
        Self::of_angles(angles)
    }

    fn of_angles(angles: BVec3) -> Self {
        match angles.any() {
            true => Self::Angles(angles),
            false => Self::No,
        }
    }

    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::No, mixed) | (mixed, Self::No) => mixed,
            (Self::Angles(left), Self::Angles(right)) => Self::Angles(left | right),
            _ => Self::Yes,
        }
    }

    /// Compares two values of a field.
    pub fn of(left: &FieldValue, right: &FieldValue) -> Self {
        let is_same = match (left, right) {
            (FieldValue::Rotation(left), FieldValue::Rotation(right)) => {
                let shown = |angles: &DVec3| angles.to_array().map(shown_angle);
                return Self::of_angles(DVec3::from(shown(left)).cmpne(shown(right).into()));
            }
            (
                FieldValue::Variant { variants, selected },
                FieldValue::Variant {
                    variants: other_variants,
                    selected: other,
                },
            ) => variants.get(*selected) == other_variants.get(*other),
            _ => left == right || same_value(left, right),
        };
        match is_same {
            true => Self::No,
            false => Self::Yes,
        }
    }
}

/// Compares the rows `fields` of a component with those that another entity has for it. Sets
/// [`FieldEntry::mixed`] where they are different, and [`FieldEntry::mark`] to that of the field that
/// has a value of its own.
pub fn compare_fields(fields: &mut [FieldEntry], other: &[FieldEntry]) {
    let mut next = 0;
    for field in fields {
        let is_same = |other: &FieldEntry| other.path == field.path;
        let found = match other.get(next).is_some_and(is_same) {
            true => Some(next),
            false => other.iter().position(is_same),
        };
        let Some(found) = found else {
            field.mixed = FieldMixed::Yes;
            continue;
        };
        next = found + 1;
        let other = &other[found];
        field.mixed = field.mixed.or(FieldMixed::of(&field.value, &other.value));
        field.mark = match (field.mark, other.mark) {
            (FieldMark::None, _) => FieldMark::None,
            (FieldMark::Set, _) | (_, FieldMark::Set) => FieldMark::Set,
            (FieldMark::Missing, _) | (_, FieldMark::Missing) => FieldMark::Missing,
            (mark, _) => mark,
        };
    }
}

impl InspectorAlsoSelected {
    /// The entities that an edit of the `selection` is for too: those that are selected besides it
    /// and in the same world.
    pub fn edited_with<'a>(
        &'a self,
        selection: &'a InspectorSelection,
    ) -> impl Iterator<Item = Entity> + 'a {
        let source = selection.0.as_ref().map(|selection| &selection.source);
        self.besides(selection)
            .iter()
            .filter(move |entity| Some(&entity.source) == source)
            .map(|entity| entity.entity)
    }
}

/// The entities selected besides `selection` that the details panel compares it with. There are none
/// for a remote world, whose entities are known only while they are the selection.
pub(super) fn others(world: &World, selection: Option<&InspectableEntity>) -> Vec<Entity> {
    let also = world.get_resource::<InspectorAlsoSelected>();
    let is_local = |selection: &&InspectableEntity| selection.source == InspectorSource::Local;
    let Some((also, _)) = also.zip(selection.filter(is_local)) else {
        return Vec::new();
    };
    also.edited_with(world.resource::<InspectorSelection>())
        .collect()
}

/// Leaves only the components in `components` that each of the entities `others` has too, and compares
/// their fields. Returns the angles of the rotations of the others.
pub(super) fn compare_with(
    world: &World,
    others: &[Entity],
    local: bool,
    shown: &DetailsShownItems,
    components: &mut Vec<ComponentDetails>,
) -> OtherAngles {
    let mut angles = OtherAngles::default();
    let Some(registry) = world.get_resource::<AppTypeRegistry>() else {
        return angles;
    };
    let registry = registry.read();
    for &other in others {
        let Ok(entity) = world.get_entity(other) else {
            continue;
        };
        let details = entity.get::<InspectorDetails>().filter(|_| local);
        components.retain_mut(|component| {
            let rows = match details {
                Some(details) => {
                    let mut groups = details.0.iter();
                    let group = groups
                        .find(|group| group.key == component.key && group.name == component.name);
                    group.map(|group| Cow::Borrowed(group.fields.as_slice()))
                }
                None => component
                    .id
                    .and_then(|id| {
                        rows_of(
                            world,
                            &registry,
                            other,
                            (&component.key.0, id),
                            local,
                            shown,
                        )
                    })
                    .map(Cow::Owned),
            };
            let Some(rows) = rows else {
                return false;
            };
            compare_fields(&mut component.fields, &rows);
            for row in rows.iter() {
                if let FieldValue::Rotation(value) = row.value {
                    let key = (component.key.clone(), row.path.clone());
                    angles.entry(key).or_default().push((other, value));
                }
            }
            true
        });
    }
    angles
}

/// The rows of the component `id` with the key `key` of `entity`, or `None` if it does not have the component.
fn rows_of(
    world: &World,
    registry: &TypeRegistry,
    entity: Entity,
    (key, id): (&str, ComponentId),
    local: bool,
    shown: &DetailsShownItems,
) -> Option<Vec<FieldEntry>> {
    let entity = world.get_entity(entity).ok()?;
    if !entity.contains_id(id) {
        return None;
    }
    let info = world.components().get_info(id);
    let reflect = info
        .and_then(ComponentInfo::type_id)
        .and_then(|ty| registry.get_type_data::<ReflectComponent>(ty));
    let value = reflect.and_then(|reflect| reflect.reflect(entity));
    let rows = value.map(|value| shown.field_entries(key, value.as_partial_reflect(), registry));
    let rows = rows.unwrap_or_default();
    let is_editable = local && info.is_some_and(ComponentInfo::mutable);
    Some(match is_editable {
        true => rows,
        false => rows.into_iter().map(FieldEntry::into_read_only).collect(),
    })
}

/// Whether the lists at `path` of a component of `entity` and of each of `others` have different items,
/// as far as they are known.
pub(super) fn lists_differ(
    world: &World,
    component: &str,
    path: &str,
    entity: Entity,
    others: &[Entity],
) -> bool {
    others.iter().any(|other| {
        match (
            described_items(world, entity, component, path),
            described_items(world, *other, component, path),
        ) {
            (Some(rows), Some(other)) => {
                let is_same = |(row, other): (&&FieldEntry, &&FieldEntry)| {
                    row.path == other.path && FieldMixed::of(&row.value, &other.value).is_same()
                };
                rows.len() != other.len() || !rows.iter().zip(&other).all(is_same)
            }
            (None, None) => {
                let value = component_value(world, entity, component);
                let values = value.zip(component_value(world, *other, component));
                values.is_some_and(|(value, other)| !has_same_items(value, other, path))
            }
            _ => true,
        }
    })
}

/// The rows of the list at `path` and its items, if `entity` has [`InspectorDetails`].
fn described_items<'w>(
    world: &'w World,
    entity: Entity,
    component: &str,
    path: &str,
) -> Option<Vec<&'w FieldEntry>> {
    let details = world.get::<InspectorDetails>(entity)?;
    let groups = details.0.iter();
    let rows = groups
        .filter(|group| &*group.key.0 == component)
        .flat_map(|group| &group.fields)
        .filter(|row| {
            let below = row.path.strip_prefix(path);
            below.is_some_and(|below| below.is_empty() || below.starts_with('['))
        });
    Some(rows.collect())
}

fn component_value<'w>(
    world: &'w World,
    entity: Entity,
    component: &str,
) -> Option<&'w dyn PartialReflect> {
    let registry = world.get_resource::<AppTypeRegistry>()?.read();
    let registration = registry.get_with_type_path(component)?;
    let reflect = registration.data::<ReflectComponent>()?;
    let value = reflect.reflect(world.get_entity(entity).ok()?)?;
    Some(value.as_partial_reflect())
}

/// The value that the field at `path` of `entity` has in the local world.
fn value_of(world: &World, entity: Entity, component: &str, path: &str) -> Option<FieldValue> {
    let find = |rows: &[FieldEntry]| {
        let row = rows.iter().find(|row| row.path == path)?;
        Some(row.value.clone())
    };
    if let Some(details) = world.get::<InspectorDetails>(entity) {
        let mut groups = details.0.iter().filter(|group| &*group.key.0 == component);
        return groups.find_map(|group| find(&group.fields));
    }
    let registry = world.get_resource::<AppTypeRegistry>()?.read();
    let ty = registry.get_with_type_path(component)?.type_id();
    let id = world.components().get_id(ty)?;
    let shown = world.resource::<DetailsShownItems>();
    find(&rows_of(
        world,
        &registry,
        entity,
        (component, id),
        true,
        shown,
    )?)
}

/// The values from before the number input this is on was dragged.
#[derive(Component, Clone)]
pub(super) struct ValuesBefore {
    own: FieldValue,
    others: Vec<(Entity, FieldValue)>,
}

pub(super) fn forget_values_before(shift: On<Remove<NumberInputShift>>, mut commands: Commands) {
    commands.entity(shift.entity).try_remove::<ValuesBefore>();
}

/// Moves the value of each other entity in `edit` by the `shift` of the number input `widget`. The entity
/// of the edit had the value `own` before the last change.
pub(super) fn shift_values(
    world: &mut World,
    widget: Entity,
    axis: Option<usize>,
    shift: NumberInputShift,
    own: FieldValue,
    edit: &mut FieldEdit,
) {
    let before = world.get::<ValuesBefore>(widget).cloned();
    let before = before.unwrap_or_else(|| {
        let index = world.resource::<DetailsIndex>();
        let key = (
            ComponentKey::from(edit.component.as_str()),
            edit.path.clone(),
        );
        let others = match (&own, index.angles.get(&key)) {
            (FieldValue::Rotation(_), angles) => {
                let angles = angles.into_iter().flatten();
                angles
                    .map(|(entity, angles)| (*entity, FieldValue::Rotation(*angles)))
                    .collect()
            }
            _ => {
                let others = index.others.iter();
                others
                    .filter_map(|entity| {
                        let value = value_of(world, *entity, &edit.component, &edit.path)?;
                        Some((*entity, value))
                    })
                    .collect()
            }
        };
        let before = ValuesBefore { own, others };
        if let Ok(mut widget) = world.get_entity_mut(widget) {
            widget.insert(before.clone());
        }
        before
    });

    edit.is_at_start = shift.is_at_start;
    if edit.is_at_start {
        edit.value = before.own;
        edit.others = before.others;
    } else {
        let limit = world.get::<HardLimit>(widget);
        let others = before.others.into_iter();
        edit.others = others
            .filter_map(|(entity, value)| {
                let value = match (value, axis) {
                    (FieldValue::Rotation(mut angles), Some(axis)) => {
                        angles[axis] = shown_angle(angles[axis] + shift.by);
                        FieldValue::Rotation(angles)
                    }
                    (value, _) if value == before.own => edit.value.clone(),
                    (FieldValue::Number(number), _) => {
                        let number = shifted(number, shift.by);
                        FieldValue::Number(limit.map_or(number, |limit| limit.0.clamp(number)))
                    }
                    _ => return None,
                };
                Some((entity, value))
            })
            .collect();
    }

    let key = (
        ComponentKey::from(edit.component.as_str()),
        edit.path.clone(),
    );
    let mut index = world.resource_mut::<DetailsIndex>();
    let angles = index.angles.get_mut(&key).into_iter().flatten();
    for ((_, known), (_, value)) in angles.zip(&edit.others) {
        if let FieldValue::Rotation(angles) = value {
            *known = *angles;
        }
    }
}

/// Adds `by` to `value`, in the digits that are shown for a number.
fn shifted(value: NumericValue, by: f64) -> NumericValue {
    match value {
        NumericValue::I32(value) => NumericValue::I32(value.saturating_add(by as i32)),
        NumericValue::I64(value) => NumericValue::I64(value.saturating_add(by as i64)),
        NumericValue::F32(shown) => {
            let shown = shown.to_string().parse().unwrap_or(f64::from(shown));
            NumericValue::F32((shown + by) as f32)
        }
        NumericValue::F64(value) => {
            let sum = value + by;
            NumericValue::F64(format!("{sum:.13e}").parse().unwrap_or(sum))
        }
    }
}

impl DetailsIndex {
    /// Remembers the angles of the other entities, keeping those that were entered and still describe
    /// their rotation.
    pub(super) fn set_other_angles(&mut self, mut angles: OtherAngles) {
        for (key, angles) in &mut angles {
            let Some(known) = self.angles.get(key) else {
                continue;
            };
            for (index, (entity, angles)) in angles.iter_mut().enumerate() {
                let is_same = |(known, _): &&(Entity, DVec3)| known == entity;
                let known = known
                    .get(index)
                    .filter(is_same)
                    .or_else(|| known.iter().find(is_same));
                if let Some((_, known)) = known
                    && super::rotation::same_angles(*known, *angles)
                {
                    *angles = *known;
                }
            }
        }
        self.angles = angles;
    }

    /// The other entities that an edit of a field is for, with the value for each. It is `value`, or
    /// only its angle around `axis` for a rotation.
    pub(super) fn values_for_others(
        &mut self,
        component: &ComponentKey,
        path: &str,
        value: &FieldValue,
        axis: Option<usize>,
    ) -> Vec<(Entity, FieldValue)> {
        let (FieldValue::Rotation(new), Some(axis)) = (value, axis) else {
            let others = self.others.iter();
            return others.map(|entity| (*entity, value.clone())).collect();
        };
        let key = (component.clone(), path.to_string());
        let angles = self.angles.get_mut(&key).into_iter().flatten();
        angles
            .map(|(entity, angles)| {
                if new[axis] != shown_angle(angles[axis]) {
                    angles[axis] = new[axis];
                }
                (*entity, FieldValue::Rotation(*angles))
            })
            .collect()
    }
}
