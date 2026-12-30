//! Which items of a long list, map or set the details panel has rows for.

use core::ops::Range;

use alloc::{
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::{
    change_detection::DetectChangesMut, component::Component, entity::Entity, hierarchy::ChildOf,
    observer::On, resource::Resource, system::Commands, world::World,
};
use bevy_feathers::{
    constants::{fonts, size},
    controls::{ButtonVariant, FeathersButton},
    display::caption,
};
use bevy_platform::collections::HashMap;
use bevy_reflect::{PartialReflect, TypeRegistry};
use bevy_remote::schemas::index::TypeSchema;
use bevy_scene::{bsn, on};
use bevy_text::{FontSourceTemplate, FontWeight, TextFont};
use bevy_ui::{px, ComputedNode, Node, ScrollIntoView, UiRect};
use bevy_ui_widgets::Activate;

use super::{
    rows::spawn_child_scene, sync::refresh_details_panel, types::FieldType, walk::walk_entries,
    ComponentDetails, ComponentKey, DetailsIndex, FieldEntry, ItemKey,
};
use crate::entity_tree::InspectorUi;

/// How many items are shown at first, and how many a button adds.
const PAGE: usize = 16;
/// The most items of one list that have rows at the same time.
const MOST_ITEMS: usize = 64;
/// For how many frames the row of an item may be missing before it is not scrolled to.
const REVEAL_FRAMES: u32 = 60;

/// The items of a list, map or set that have rows, while some have none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownItems {
    /// The positions of the items with rows.
    pub range: Range<usize>,
    /// The number of all items.
    pub len: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Window {
    range: Range<usize>,
    /// A key in a map, or an item of a set, that has a row wherever it is.
    key: Option<String>,
}

#[derive(Debug, Clone)]
struct Reveal {
    component: ComponentKey,
    path: String,
    item: ItemKey,
    frames: u32,
}

/// Which items of the long lists, maps and sets of the selected entity the details panel shows. Those
/// that are not in here show their first items.
#[derive(Resource, Debug, Clone, Default)]
pub struct DetailsShownItems {
    windows: HashMap<ComponentKey, HashMap<String, Window>>,
    reveal: Option<Reveal>,
}

impl DetailsShownItems {
    /// The rows of the component `key` like [`field_entries`](super::field_entries), with the items that
    /// are shown of it.
    pub fn field_entries(
        &self,
        key: &str,
        value: &dyn PartialReflect,
        registry: &TypeRegistry,
    ) -> Vec<FieldEntry> {
        walk_entries(
            value,
            FieldType::Reflected(registry),
            Shown::in_panel(self, key),
        )
    }

    /// The rows of the component `key` like
    /// [`described_field_entries`](super::described_field_entries), with the items that are shown of it.
    pub fn described_field_entries(
        &self,
        key: &str,
        value: &dyn PartialReflect,
        schema: TypeSchema<'_>,
    ) -> Vec<FieldEntry> {
        let ty = FieldType::Described(Some(schema));
        walk_entries(value, ty, Shown::in_panel(self, key))
    }

    /// Whether every list shows its first items.
    pub(super) fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.windows.clear();
    }

    /// Shows the item that is added to a list with `len` items, or with the key `key` to a map or set.
    pub(super) fn show_added(
        &mut self,
        component: &str,
        path: &str,
        now: Option<ShownItems>,
        len: usize,
        key: Option<String>,
    ) {
        let mut range = now.map_or(0..PAGE, |now| now.range);
        if key.is_none() {
            range.end = range.end.max(len + 1);
        }
        let item = key.clone().map_or(ItemKey::Index(len), ItemKey::Key);
        self.show(component, path, limited_to_end(range), key, item);
    }

    fn show(
        &mut self,
        component: &str,
        path: &str,
        range: Range<usize>,
        key: Option<String>,
        item: ItemKey,
    ) {
        let component = ComponentKey::from(component);
        let windows = self.windows.entry(component.clone()).or_default();
        windows.insert(path.to_string(), Window { range, key });
        self.reveal = Some(Reveal {
            component,
            path: path.to_string(),
            item,
            frames: 0,
        });
    }
}

fn limited_to_end(range: Range<usize>) -> Range<usize> {
    range.start.max(range.end.saturating_sub(MOST_ITEMS))..range.end
}

/// Which parts of a value are walked.
#[derive(Clone, Copy)]
pub(super) enum Shown<'a> {
    /// The rows on the way to the field at a path.
    To(&'a str),
    /// The rows of the details panel.
    Panel(Option<&'a HashMap<String, Window>>),
}

impl<'a> Shown<'a> {
    pub(super) const FIRST: Self = Self::Panel(None);

    fn in_panel(items: &'a DetailsShownItems, component: &str) -> Self {
        Self::Panel(items.windows.get(component))
    }

    pub(super) fn target(self) -> Option<&'a str> {
        match self {
            Self::To(path) => Some(path),
            Self::Panel(_) => None,
        }
    }

    /// The items of the list, map or set at `path` that have rows. `position` finds a key.
    pub(super) fn items(
        self,
        path: &str,
        len: usize,
        position: impl FnOnce(&str) -> Option<usize>,
    ) -> Range<usize> {
        let windows = match self {
            Self::Panel(windows) => windows,
            Self::To(target) => {
                let rest = target.strip_prefix(path);
                let Some(rest) = rest.and_then(|rest| rest.strip_prefix('[')) else {
                    return 0..0;
                };
                let index = rest.split(']').next();
                let index = index.and_then(|index| index.parse::<usize>().ok());
                return match index.filter(|index| *index < len) {
                    Some(index) => index..index + 1,
                    None => 0..len,
                };
            }
        };
        let window = windows.and_then(|windows| windows.get(path));
        let mut range = window.map_or(0..PAGE, |window| window.range.clone());
        let key = window.and_then(|window| window.key.as_deref());
        if let Some(position) = key.and_then(position) {
            if position < range.start {
                range = position..range.end.min(position + MOST_ITEMS);
            } else if position >= range.end {
                range = limited_to_end(range.start..position + 1);
            }
        }
        range.end = range.end.min(len);
        if range.start >= range.end {
            range.start = range.end.saturating_sub(PAGE);
        }
        range
    }
}

/// The number of `following` rows, after that of a list, map or set at `path`, that are for its items.
pub(super) fn item_rows<'a>(path: &str, following: impl Iterator<Item = &'a str>) -> usize {
    following
        .take_while(|row| {
            let rest = row.strip_prefix(path);
            rest.is_some_and(|rest| rest.starts_with('['))
        })
        .count()
}

/// A button that shows other items of a list, map or set that is too long to show all of them.
#[derive(Component, Debug, Clone)]
pub struct InspectorShowItemsButton {
    /// The key of the component.
    pub component: ComponentKey,
    /// The path of the list, map or set.
    pub path: String,
    /// Whether it shows the items before those that are shown, and not the next ones.
    pub before: bool,
}

/// Spawns a button that shows the items before or after those of `entry`.
pub(super) fn spawn_show_items(
    world: &mut World,
    container: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
    before: bool,
    padding: UiRect,
) {
    let label = if before { "Show Previous" } else { "Show More" };
    let row = Node {
        padding,
        min_width: px(0),
        flex_shrink: 0.0,
        ..Default::default()
    };
    let row = world.spawn((InspectorUi, row, ChildOf(container))).id();
    let button = spawn_child_scene(
        world,
        row,
        bsn! {
            InspectorUi
            @FeathersButton {
                @caption: bsn! {
                    @caption(label)
                    TextFont {
                        font: FontSourceTemplate::Families(fonts::SANS),
                        font_size: size::FIELD_NAME_FONT,
                        weight: FontWeight::NORMAL,
                    }
                },
                @variant: ButtonVariant::Plain,
            }
            Node {
                flex_grow: 1.0,
                height: size::ICON_BUTTON,
            }
            on(show_items)
        },
    );
    if let Some(button) = button {
        world.entity_mut(button).insert(InspectorShowItemsButton {
            component: component.key.clone(),
            path: entry.path.clone(),
            before,
        });
    }
}

fn show_items(activate: On<Activate>, mut commands: Commands) {
    let button = activate.entity;
    commands.queue(move |world: &mut World| {
        let Some(button) = world.get::<InspectorShowItemsButton>(button).cloned() else {
            return;
        };
        let InspectorShowItemsButton {
            component,
            path,
            before,
        } = button;
        let Some(now) = shown_at(world, &component.0, &path) else {
            return;
        };
        let (range, item) = match before {
            true => {
                let start = now.range.start.saturating_sub(PAGE);
                let end = now.range.end.min(start + MOST_ITEMS);
                (start..end, start)
            }
            false => {
                let end = (now.range.end + PAGE).min(now.len);
                (limited_to_end(now.range.start..end), now.range.end)
            }
        };
        let mut items = world.resource_mut::<DetailsShownItems>();
        items.show(&component.0, &path, range, None, ItemKey::Index(item));
        refresh_details_panel(world);
    });
}

/// The items that have rows of the list, map or set at `path`, if some have none.
pub(super) fn shown_at(world: &World, component: &str, path: &str) -> Option<ShownItems> {
    let index = world.get_resource::<DetailsIndex>()?;
    let mut rows = index.groups.get(component)?.layout.iter();
    rows.find(|row| row.path == path)?.shown.clone()
}

/// Scrolls to the item that a button has shown or added, as soon as its row has a size.
pub(crate) fn scroll_to_shown_item(world: &mut World) {
    let Some(reveal) = world.resource::<DetailsShownItems>().reveal.clone() else {
        return;
    };
    let row = row_of_item(world.resource::<DetailsIndex>(), &reveal);
    let row = row.filter(|row| {
        let node = world.get::<ComputedNode>(*row);
        node.is_some_and(|node| !node.is_empty())
    });
    let mut items = world.resource_mut::<DetailsShownItems>();
    let items = items.bypass_change_detection();
    if row.is_some() || reveal.frames >= REVEAL_FRAMES {
        items.reveal = None;
    } else if let Some(reveal) = &mut items.reveal {
        reveal.frames += 1;
    }
    if let Some(row) = row {
        world.trigger(ScrollIntoView::new(row));
    }
}

fn row_of_item(index: &DetailsIndex, reveal: &Reveal) -> Option<Entity> {
    let layout = &index.groups.get(&reveal.component)?.layout;
    let list = layout.iter().position(|row| row.path == reveal.path)?;
    let following = &layout[list + 1..];
    let paths = following.iter().map(|row| row.path.as_str());
    let rows = &following[..item_rows(&reveal.path, paths)];
    let depth = rows.first()?.depth;
    let mut items = rows.iter().filter(|row| row.depth == depth);
    let first = layout[list].shown.as_ref();
    let first = first.map_or(0, |shown| shown.range.start);
    let row = match &reveal.item {
        ItemKey::Index(position) => items.nth(position.checked_sub(first)?),
        key => items.find(|row| row.item.as_ref().is_some_and(|item| item.key == *key)),
    }?;
    let widget = index
        .fields
        .get(&(reveal.component.clone(), row.path.clone()))?;
    Some(widget.row.unwrap_or(widget.entity))
}
