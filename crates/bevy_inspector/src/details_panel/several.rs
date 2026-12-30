//! Showing and editing the fields of several selected entities at once.

use alloc::{borrow::Cow, string::ToString, vec::Vec};

use bevy_ecs::{
    component::{ComponentId, ComponentInfo},
    entity::Entity,
    reflect::{AppTypeRegistry, ReflectComponent},
    world::World,
};
use bevy_math::{BVec3, DVec3};
use bevy_reflect::TypeRegistry;

use super::{
    edit::same_value, rotation::shown_angle, walk::field_entries, ComponentDetails, ComponentKey,
    DetailsIndex, FieldEntry, FieldMark, FieldValue, OtherAngles,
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
                    .and_then(|id| rows_of(world, &registry, other, id, local))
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

/// The rows of the component `id` of `entity`, or `None` if it does not have the component.
fn rows_of(
    world: &World,
    registry: &TypeRegistry,
    entity: Entity,
    id: ComponentId,
    local: bool,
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
    let rows = value.map(|value| field_entries(value.as_partial_reflect(), registry));
    let rows = rows.unwrap_or_default();
    let is_editable = local && info.is_some_and(ComponentInfo::mutable);
    Some(match is_editable {
        true => rows,
        false => rows.into_iter().map(FieldEntry::into_read_only).collect(),
    })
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
