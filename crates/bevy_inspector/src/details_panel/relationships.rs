//! The section of the details panel listing the relationships the selected entity takes part in.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::{
    component::ComponentId,
    entity::Entity,
    relationship::RelationshipAccessor,
    world::{EntityRef, World},
};

use super::{ComponentDetails, ComponentKey, FieldAnnotations, FieldEntry, FieldValue, MAX_ITEMS};

pub(super) const SECTION_KEY: &str = "#relationships";

pub(super) fn prepend_relationship_section(
    world: &World,
    entity: Entity,
    components: &mut Vec<ComponentDetails>,
) {
    if let Some(section) = relationship_section(world, entity) {
        components.insert(0, section);
    }
}

enum Related {
    Target(Entity),
    Sources { shown: Vec<Entity>, total: usize },
}

struct RelationshipRow {
    key: ComponentKey,
    name: String,
    related: Related,
}

fn relationship_section(world: &World, entity: Entity) -> Option<ComponentDetails> {
    let entity_ref = world.get_entity(entity).ok()?;
    let mut rows: Vec<RelationshipRow> = entity_ref
        .archetype()
        .iter_components()
        .filter_map(|id| {
            Some(RelationshipRow {
                related: related(world, entity_ref, id)?,
                key: ComponentKey::of(world, id),
                name: crate::component_short_name(world, id),
            })
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    rows.sort_by(|left, right| (&left.name, &left.key).cmp(&(&right.name, &right.key)));
    Some(ComponentDetails {
        key: ComponentKey::from(SECTION_KEY),
        name: "Relationships".to_string(),
        memory: String::new(),
        fields: rows.into_iter().flat_map(entries).collect(),
        ticks: None,
    })
}

fn entries(row: RelationshipRow) -> Vec<FieldEntry> {
    let path = row.key.0.to_string();
    match row.related {
        Related::Target(target) => {
            alloc::vec![entry(path, row.name, 0, FieldValue::Entity(target))]
        }
        Related::Sources { shown, total } => {
            let header = format!("{} ({total})", row.name);
            if total == 0 {
                return alloc::vec![entry(path, header, 0, FieldValue::Label("none".into()))];
            }
            let mut entries = alloc::vec![entry(
                path.clone(),
                header,
                0,
                FieldValue::Label(String::new())
            )];
            let count = shown.len();
            entries.extend(shown.into_iter().enumerate().map(|(index, source)| {
                entry(
                    format!("{path}[{index}]"),
                    index.to_string(),
                    1,
                    FieldValue::Entity(source),
                )
            }));
            if total > count {
                entries.push(entry(
                    format!("{path}[more]"),
                    String::new(),
                    1,
                    FieldValue::Label(format!("{} more", total - count)),
                ));
            }
            entries
        }
    }
}

fn entry(path: String, label: String, depth: usize, value: FieldValue) -> FieldEntry {
    FieldEntry {
        path,
        label,
        depth,
        value,
        limit: None,
        annotations: FieldAnnotations {
            read_only: true,
            ..Default::default()
        },
        unit_enum: false,
    }
}

#[expect(
    unsafe_code,
    reason = "Reads the entities of a relationship through its type-erased accessor."
)]
fn related(world: &World, entity: EntityRef, id: ComponentId) -> Option<Related> {
    let accessor = world.components().get_info(id)?.relationship_accessor()?;
    let ptr = entity.get_by_id(id).ok()?;
    match *accessor {
        RelationshipAccessor::Relationship {
            entity_field_offset,
            ..
        } => {
            // SAFETY: `ptr` points to the value of the component `id` and `accessor` is the one
            // registered for `id`. Registering it requires `entity_field_offset` to be the offset
            // of an `Entity` field of that component, so the offset pointer stays inside the value,
            // is aligned for `Entity`, points to an initialized `Entity` and lives as long as `ptr`.
            let target = unsafe { *ptr.byte_add(entity_field_offset).deref::<Entity>() };
            Some(Related::Target(target))
        }
        RelationshipAccessor::RelationshipTarget { iter, .. } => {
            // SAFETY: `ptr` points to the value of the component `id`, and `iter` comes from the
            // accessor registered for `id`, so it reads the type it was registered for.
            let mut entities = unsafe { iter(ptr) };
            let shown: Vec<Entity> = entities.by_ref().take(MAX_ITEMS).collect();
            let total = shown.len() + entities.count();
            Some(Related::Sources { shown, total })
        }
    }
}
