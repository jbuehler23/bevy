//! The section of the details panel listing the relationships the selected entity takes part in.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::{
    component::{Component, ComponentId},
    entity::Entity,
    hierarchy::{ChildOf, Children},
    observer::On,
    relationship::RelationshipAccessor,
    resource::Resource,
    system::{Query, ResMut},
    world::{EntityRef, World},
};
use bevy_feathers::{
    controls::FeathersDisclosureToggle,
    display::caption,
    theme::{ThemeBorderColor, ThemeTextColor, ThemedText},
    tokens,
};
use bevy_platform::collections::{HashMap, HashSet};
use bevy_text::{LineBreak, TextLayout};
use bevy_ui::{px, AlignItems, Checked, Display, FlexDirection, Node, Overflow, UiRect};
use bevy_ui_widgets::ValueChange;

use super::{
    entity_value::show_entity_value,
    rows::{
        descendant_with, row_padding, set_text, spawn_child_scene, spawn_field_group,
        spawn_row_label, spawn_value_caption,
    },
    ticks::{UNWRITTEN_BAR, WRITE_BAR_WIDTH},
    ComponentDetails, ComponentKey, DetailsColumnSplits, DetailsIndex, InspectorDetailsComponent,
    InspectorDetailsFields, MAX_ITEMS,
};
use crate::{column_split::ColumnSplit, entity_tree::InspectorUi};

pub(super) const SECTION_KEY: &str = "#relationships";

pub(super) struct RelationshipRow {
    key: ComponentKey,
    name: String,
    related: Related,
}

enum Related {
    Target(Entity),
    Sources { shown: Vec<Entity>, total: usize },
}

pub(super) fn relationship_rows(world: &World, entity: Entity) -> Vec<RelationshipRow> {
    let Ok(entity_ref) = world.get_entity(entity) else {
        return Vec::new();
    };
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
    rows.sort_by(|left, right| (&left.name, &left.key).cmp(&(&right.name, &right.key)));
    rows
}

pub(super) fn prepend_relationship_section(
    rows: &[RelationshipRow],
    components: &mut Vec<ComponentDetails>,
) {
    if rows.is_empty() {
        return;
    }
    components.insert(
        0,
        ComponentDetails {
            key: ComponentKey::from(SECTION_KEY),
            name: "Relationships".to_string(),
            memory: String::new(),
            fields: Vec::new(),
            ticks: None,
        },
    );
}

#[derive(Resource, Default)]
pub(super) struct RelationshipWidgets {
    container: Option<Entity>,
    rows: Vec<(ComponentKey, RowWidget)>,
    collapsed: HashSet<ComponentKey>,
}

impl RelationshipWidgets {
    #[cfg(test)]
    pub(super) fn link(&self, key: &str, index: Option<usize>) -> Option<Entity> {
        let (_, widget) = self.rows.iter().find(|(shown, _)| &*shown.0 == key)?;
        match (widget, index) {
            (RowWidget::Target { value, .. }, None) => Some(*value),
            (RowWidget::Sources { items, .. }, Some(index)) => Some(items.get(index)?.1),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn block(&self, key: &str) -> Option<(Entity, Entity, Option<Entity>)> {
        let (_, widget) = self.rows.iter().find(|(shown, _)| &*shown.0 == key)?;
        match widget {
            RowWidget::Sources {
                block, count, more, ..
            } => Some((*block, *count, more.map(|(_, text)| text))),
            RowWidget::Target { .. } => None,
        }
    }

    #[cfg(test)]
    pub(super) fn values(&self) -> Vec<Entity> {
        self.rows
            .iter()
            .flat_map(|(_, widget)| match widget {
                RowWidget::Target { value, .. } => alloc::vec![*value],
                RowWidget::Sources {
                    count, items, more, ..
                } => core::iter::once(*count)
                    .chain(items.iter().map(|(_, value)| *value))
                    .chain(more.map(|(_, text)| text))
                    .collect(),
            })
            .collect()
    }
}

enum RowWidget {
    Target {
        row: Entity,
        value: Entity,
    },
    Sources {
        block: Entity,
        count: Entity,
        body: Entity,
        items: Vec<(Entity, Entity)>,
        more: Option<(Entity, Entity)>,
    },
}

impl RowWidget {
    fn root(&self) -> Entity {
        match self {
            RowWidget::Target { row, .. } => *row,
            RowWidget::Sources { block, .. } => *block,
        }
    }

    fn fits(&self, related: &Related) -> bool {
        matches!(
            (self, related),
            (RowWidget::Target { .. }, Related::Target(_))
                | (RowWidget::Sources { .. }, Related::Sources { .. })
        )
    }
}

#[derive(Component, Clone, Debug)]
struct RelationshipBlockToggle(ComponentKey);

pub(super) fn sync_relationship_rows(world: &mut World, rows: &[RelationshipRow]) {
    let container = section_container(world);
    let mut widgets = world
        .remove_resource::<RelationshipWidgets>()
        .unwrap_or_default();
    if widgets.container != container {
        widgets.rows.clear();
        widgets.container = container;
        if let Some(container) = container {
            let key = ComponentKey::from(SECTION_KEY);
            let mut split = ColumnSplit::default();
            if let Some(&fraction) = world.resource::<DetailsColumnSplits>().0.get(&key) {
                split.fraction = fraction;
            }
            world
                .entity_mut(container)
                .insert((InspectorDetailsComponent(key), split));
        }
    }
    if let Some(container) = container {
        update_rows(world, &mut widgets, container, rows);
    }
    world.insert_resource(widgets);
}

fn section_container(world: &World) -> Option<Entity> {
    let group = world
        .resource::<DetailsIndex>()
        .groups
        .get(SECTION_KEY)
        .filter(|group| group.expanded)?
        .entity;
    descendant_with::<InspectorDetailsFields>(world, group)
}

fn update_rows(
    world: &mut World,
    widgets: &mut RelationshipWidgets,
    container: Entity,
    rows: &[RelationshipRow],
) {
    let mut existing: HashMap<ComponentKey, RowWidget> = widgets.rows.drain(..).collect();
    let mut order: Vec<(ComponentKey, RowWidget)> = Vec::with_capacity(rows.len());
    let mut moved = existing.len() != rows.len();
    for (position, row) in rows.iter().enumerate() {
        let kept = match existing.remove(&row.key) {
            Some(widget) if widget.fits(&row.related) => Some(widget),
            Some(widget) => {
                despawn(world, widget.root());
                None
            }
            None => None,
        };
        let mut widget = match kept {
            Some(widget) => widget,
            None => {
                moved = true;
                spawn_row(world, container, row, widgets.collapsed.contains(&row.key))
            }
        };
        moved |= world
            .get::<Children>(container)
            .and_then(|children| children.get(position))
            != Some(&widget.root());
        update_row(world, &mut widget, &row.related);
        order.push((row.key.clone(), widget));
    }
    for widget in existing.into_values() {
        despawn(world, widget.root());
    }
    if moved {
        let positions: HashMap<Entity, usize> = order
            .iter()
            .enumerate()
            .map(|(position, (_, widget))| (widget.root(), position))
            .collect();
        if let Some(mut children) = world.get_mut::<Children>(container) {
            children.sort_by_key(|child| positions.get(child).copied().unwrap_or(usize::MAX));
        }
    }
    widgets.rows = order;
}

fn despawn(world: &mut World, entity: Entity) {
    if let Ok(entity) = world.get_entity_mut(entity) {
        entity.despawn();
    }
}

fn spawn_row(
    world: &mut World,
    container: Entity,
    row: &RelationshipRow,
    collapsed: bool,
) -> RowWidget {
    if let Related::Target(_) = row.related {
        let (row, value) = spawn_link_row(world, container, row.name.clone());
        return RowWidget::Target { row, value };
    }
    let (block, body) = spawn_field_group(world, container, &row.name, 0)
        .unwrap_or_else(|| (world.spawn(ChildOf(container)).id(), container));
    let header = world
        .get::<Children>(block)
        .and_then(|children| children.first().copied())
        .unwrap_or(block);
    let count = spawn_child_scene(world, header, caption(String::new()))
        .unwrap_or_else(|| world.spawn(ChildOf(header)).id());
    world
        .entity_mut(count)
        .insert(ThemeTextColor(tokens::TEXT_DIM));
    if let Some(toggle) = descendant_with::<FeathersDisclosureToggle>(world, header) {
        let mut toggle = world.entity_mut(toggle);
        toggle
            .insert(RelationshipBlockToggle(row.key.clone()))
            .observe(relationship_block_toggled);
        if collapsed {
            toggle.remove::<Checked>();
        }
    }
    if collapsed && let Some(mut node) = world.get_mut::<Node>(body) {
        node.display = Display::None;
    }
    RowWidget::Sources {
        block,
        count,
        body,
        items: Vec::new(),
        more: None,
    }
}

fn spawn_link_row(world: &mut World, parent: Entity, label: String) -> (Entity, Entity) {
    let row = world
        .spawn((
            InspectorUi,
            ThemedText,
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(6),
                padding: row_padding(0),
                border: UiRect::right(px(WRITE_BAR_WIDTH)),
                min_width: px(0),
                flex_shrink: 1.0,
                overflow: Overflow::clip_x(),
                ..Default::default()
            },
            ThemeBorderColor(UNWRITTEN_BAR),
            ChildOf(parent),
        ))
        .id();
    spawn_row_label(world, row, label, true);
    let value = spawn_value_caption(world, row, String::new())
        .unwrap_or_else(|| world.spawn(ChildOf(row)).id());
    world.entity_mut(value).insert(TextLayout {
        linebreak: LineBreak::AnyCharacter,
        ..Default::default()
    });
    (row, value)
}

fn update_row(world: &mut World, widget: &mut RowWidget, related: &Related) {
    match (widget, related) {
        (RowWidget::Target { value, .. }, Related::Target(target)) => {
            show_entity_value(world, *value, *target);
        }
        (
            RowWidget::Sources {
                count,
                body,
                items,
                more,
                ..
            },
            Related::Sources { shown, total },
        ) => {
            set_text(world, Some(*count), format!("({total})"));
            while items.len() > shown.len() {
                if let Some((row, _)) = items.pop() {
                    despawn(world, row);
                }
            }
            while items.len() < shown.len() {
                let label = items.len().to_string();
                items.push(spawn_link_row(world, *body, label));
            }
            for ((_, value), target) in items.iter().zip(shown) {
                show_entity_value(world, *value, *target);
            }
            update_more(world, *body, more, total.saturating_sub(shown.len()));
        }
        _ => {}
    }
}

fn update_more(
    world: &mut World,
    body: Entity,
    more: &mut Option<(Entity, Entity)>,
    hidden: usize,
) {
    if hidden == 0 {
        if let Some((row, _)) = more.take() {
            despawn(world, row);
        }
        return;
    }
    let (row, text) = *more.get_or_insert_with(|| {
        let (row, text) = spawn_link_row(world, body, String::new());
        world
            .entity_mut(text)
            .insert(ThemeTextColor(tokens::TEXT_DIM));
        (row, text)
    });
    set_text(world, Some(text), format!("{hidden} more"));
    if let Some(mut children) = world.get_mut::<Children>(body)
        && children.last() != Some(&row)
    {
        children.sort_by_key(|child| *child == row);
    }
}

fn relationship_block_toggled(
    change: On<ValueChange<bool>>,
    toggles: Query<&RelationshipBlockToggle>,
    widgets: Option<ResMut<RelationshipWidgets>>,
) {
    let (Ok(toggle), Some(mut widgets)) = (toggles.get(change.source), widgets) else {
        return;
    };
    if change.value {
        widgets.collapsed.remove(&toggle.0);
    } else {
        widgets.collapsed.insert(toggle.0.clone());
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
            // of an `Entity` field of that component, so the offset pointer stays inside the value
            // and points to an initialized `Entity` that lives as long as `ptr`. The read does not
            // rely on that field being aligned.
            let target = unsafe {
                ptr.as_ptr()
                    .add(entity_field_offset)
                    .cast::<Entity>()
                    .read_unaligned()
            };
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
