use bevy_app::{App, Plugin, PostUpdate};
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    entity::{Entity, EntityHashMap},
    event::EntityEvent,
    hierarchy::{ChildOf, Children},
    observer::On,
    query::{With, Without},
    reflect::{ReflectComponent, ReflectEvent},
    schedule::{IntoScheduleConfigs, SystemSet},
    system::{Commands, Query},
    world::World,
};
use bevy_log::warn_once;
use bevy_platform::collections::HashSet;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_ui::{
    percent, px, ComputedNode, Node, Overflow, PositionType, ScrollPosition, UiSystems, Val,
};
use core::ops::Range;

use crate::{split_pane::update_split_pane_layout, ScrollArea};

/// A scrolled node for a large number of items of the same height, which has entities only for the
/// items that can be seen.
///
/// The widget spawns a [`VirtualListItem`] for each of them and despawns it when it is scrolled out
/// of view. It has the place and size of the item and no content. The app adds the content in a
/// system after [`VirtualListSystems`]. If the items change, the app gives new content to those that
/// are there.
///
/// The node needs a size that does not depend on its content.
#[derive(Component, Debug, Clone, Copy, PartialEq, Reflect)]
#[require(ScrollArea, Node = scrolled_node(), VirtualListView)]
#[reflect(Component, Default, Clone, PartialEq)]
pub struct VirtualList {
    /// The number of items.
    pub count: usize,
    /// The height of an item in logical pixels.
    pub item_height: f32,
    /// The least width of an item in logical pixels. As many items as fit are next to each other. If
    /// it is `None`, each item has the whole width.
    pub min_item_width: Option<f32>,
}

impl Default for VirtualList {
    fn default() -> Self {
        Self {
            count: 0,
            item_height: 24.0,
            min_item_width: None,
        }
    }
}

fn scrolled_node() -> Node {
    Node {
        overflow: Overflow::scroll_y(),
        ..Default::default()
    }
}

/// What a [`VirtualList`] shows. The widget updates it.
#[derive(Component, Debug, Clone, PartialEq, Eq, Reflect)]
#[reflect(Component, Default, Clone, PartialEq)]
pub struct VirtualListView {
    /// The number of items next to each other.
    pub columns: usize,
    /// The number of rows that fit into the node, at least one.
    pub visible_rows: usize,
    /// The items that have an entity.
    pub items: Range<usize>,
}

impl Default for VirtualListView {
    fn default() -> Self {
        Self {
            columns: 1,
            visible_rows: 1,
            items: 0..0,
        }
    }
}

/// An item of a [`VirtualList`] that can be seen.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Reflect)]
#[component(immutable)]
#[reflect(Component, Clone, PartialEq)]
pub struct VirtualListItem {
    /// The entity with the [`VirtualList`].
    pub list: Entity,
    /// The number of the item, from zero.
    pub index: usize,
}

/// Scrolls a [`VirtualList`] by the least distance that brings an item into view.
#[derive(EntityEvent, Debug, Clone, Copy, PartialEq, Eq, Reflect)]
#[reflect(Event, Clone, PartialEq)]
pub struct ScrollToVirtualItem {
    /// The entity with the [`VirtualList`].
    #[event_target]
    pub list: Entity,
    /// The number of the item.
    pub index: usize,
}

/// The node with the height of all items of a [`VirtualList`].
#[derive(Component)]
struct VirtualListContent;

/// The system in [`PostUpdate`] that spawns and despawns the items of each [`VirtualList`]. It runs
/// before the layout.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct VirtualListSystems;

/// Plugin that keeps the items of each [`VirtualList`] up to date.
pub struct VirtualListPlugin;

impl Plugin for VirtualListPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(scroll_to_item).add_systems(
            PostUpdate,
            sync_virtual_lists
                .in_set(VirtualListSystems)
                .after(update_split_pane_layout)
                .before(UiSystems::Prepare),
        );
    }
}

impl VirtualList {
    fn columns(&self, width: f32) -> usize {
        let fit = self
            .min_item_width
            .map_or(1.0, |least| width / least.max(1.0));
        (fit as usize).max(1)
    }

    fn view(&self, width: f32, height: f32, scrolled: f32) -> VirtualListView {
        let columns = self.columns(width);
        let rows = self.count.div_ceil(columns);
        let end = (rows as f32 * self.item_height - height).max(0.0);
        let top = scrolled.clamp(0.0, end);
        let first = ((top / self.item_height) as usize).saturating_sub(1);
        let last = (((top + height) / self.item_height).ceil() as usize + 1).min(rows);
        VirtualListView {
            columns,
            visible_rows: ((height / self.item_height) as usize).max(1),
            items: if height > 0.0 && width > 0.0 {
                first * columns..(last * columns).min(self.count)
            } else {
                0..0
            },
        }
    }

    fn item_node(&self, index: usize, columns: usize) -> Node {
        let width = 100.0 / columns as f32;
        Node {
            position_type: PositionType::Absolute,
            left: percent((index % columns) as f32 * width),
            top: px((index / columns) as f32 * self.item_height),
            width: percent(width),
            height: px(self.item_height),
            ..Default::default()
        }
    }
}

fn inner_size(node: &ComputedNode) -> (f32, f32) {
    let size = node.content_box().size() * node.inverse_scale_factor();
    (size.x, size.y)
}

fn sync_virtual_lists(
    mut lists: Query<(
        Entity,
        &VirtualList,
        &ComputedNode,
        &ScrollPosition,
        &mut VirtualListView,
        Option<&Children>,
    )>,
    mut contents: Query<(&mut Node, Option<&Children>), With<VirtualListContent>>,
    mut items: Query<(&VirtualListItem, &mut Node), Without<VirtualListContent>>,
    mut commands: Commands,
) {
    for (list, settings, computed, scroll, mut view, children) in &mut lists {
        if settings.item_height.is_nan() || settings.item_height < 1.0 {
            warn_once!("the items of the virtual list {list} have no height");
            continue;
        }
        let (width, height) = inner_size(computed);
        let shown = settings.view(width, height, scroll.y);
        let content = children
            .into_iter()
            .flatten()
            .copied()
            .find(|child| contents.contains(*child));
        let rows = settings.count.div_ceil(shown.columns);
        let total = Val::Px(rows as f32 * settings.item_height);

        let mut present = HashSet::<usize>::default();
        let content = match content {
            Some(content) => {
                let Ok((mut node, children)) = contents.get_mut(content) else {
                    continue;
                };
                if node.height != total {
                    node.height = total;
                }
                for child in children.into_iter().flatten() {
                    let Ok((item, mut node)) = items.get_mut(*child) else {
                        continue;
                    };
                    if !shown.items.contains(&item.index) {
                        commands.entity(*child).despawn();
                        continue;
                    }
                    present.insert(item.index);
                    node.set_if_neq(settings.item_node(item.index, shown.columns));
                }
                content
            }
            None => commands
                .spawn((
                    VirtualListContent,
                    Node {
                        width: percent(100),
                        height: total,
                        flex_shrink: 0.0,
                        ..Default::default()
                    },
                    ChildOf(list),
                ))
                .id(),
        };
        let is_first = present.is_empty();
        let mut is_added = false;
        for index in shown.items.clone() {
            if !present.contains(&index) {
                is_added = true;
                commands.spawn((
                    VirtualListItem { list, index },
                    settings.item_node(index, shown.columns),
                    ChildOf(content),
                ));
            }
        }
        if is_added && !is_first {
            commands.queue(move |world: &mut World| sort_items(world, content));
        }
        view.set_if_neq(shown);
    }
}

/// Puts the items in the order in which they are shown.
fn sort_items(world: &mut World, content: Entity) {
    let Some(children) = world.get::<Children>(content) else {
        return;
    };
    let index_of = |child: &Entity| Some(world.get::<VirtualListItem>(*child)?.index);
    let places = children
        .iter()
        .map(|child| (*child, index_of(child)))
        .collect::<EntityHashMap<_>>();
    if let Some(mut children) = world.get_mut::<Children>(content) {
        children.sort_by_key(|child| places[child]);
    }
}

fn scroll_to_item(
    scroll_to: On<ScrollToVirtualItem>,
    mut lists: Query<(&VirtualList, &ComputedNode, &mut ScrollPosition)>,
) {
    let Ok((list, computed, mut scroll)) = lists.get_mut(scroll_to.list) else {
        return;
    };
    let (width, height) = inner_size(computed);
    let top = (scroll_to.index / list.columns(width)) as f32 * list.item_height;
    let shown = scroll
        .y
        .max(top + list.item_height - height)
        .min(top)
        .max(0.0);
    if scroll.y != shown {
        scroll.y = shown;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_math::Vec2;

    fn list_app(list: VirtualList, size: Vec2) -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins(VirtualListPlugin);
        let list = app
            .world_mut()
            .spawn((
                list,
                ComputedNode {
                    size,
                    ..Default::default()
                },
            ))
            .id();
        app.update();
        app.update();
        (app, list)
    }

    fn indices(world: &mut World) -> Vec<usize> {
        let mut items = world.query::<&VirtualListItem>();
        let mut indices = items.iter(world).map(|item| item.index).collect::<Vec<_>>();
        indices.sort();
        indices
    }

    fn scroll(app: &mut App, list: Entity, y: f32) {
        app.world_mut().get_mut::<ScrollPosition>(list).unwrap().0.y = y;
        app.update();
    }

    #[test]
    fn only_the_items_in_view_have_entities() {
        let list = VirtualList {
            count: 10_000,
            item_height: 20.0,
            min_item_width: None,
        };
        let (mut app, list) = list_app(list, Vec2::new(200.0, 100.0));
        assert_eq!(indices(app.world_mut()), (0..6).collect::<Vec<_>>());
        scroll(&mut app, list, 1010.0);
        assert_eq!(indices(app.world_mut()), (49..57).collect::<Vec<_>>());
        scroll(&mut app, list, f32::MAX);
        assert_eq!(indices(app.world_mut()), (9994..10_000).collect::<Vec<_>>());

        app.world_mut().get_mut::<VirtualList>(list).unwrap().count = 3;
        app.update();
        assert_eq!(indices(app.world_mut()), [0, 1, 2]);
        let content = app.world().get::<Children>(list).unwrap()[0];
        assert_eq!(app.world().get::<Node>(content).unwrap().height, px(60));
    }

    #[test]
    fn items_fill_as_many_columns_as_fit() {
        let list = VirtualList {
            count: 100,
            item_height: 50.0,
            min_item_width: Some(60.0),
        };
        let (mut app, list) = list_app(list, Vec2::new(200.0, 100.0));
        assert_eq!(app.world().get::<VirtualListView>(list).unwrap().columns, 3);
        assert_eq!(indices(app.world_mut()), (0..9).collect::<Vec<_>>());
        let world = app.world_mut();
        let mut items = world.query::<(&VirtualListItem, &Node)>();
        let (_, node) = items.iter(world).find(|(item, _)| item.index == 4).unwrap();
        assert_eq!(node.top, px(50));
        assert_eq!(node.left, percent(100.0 / 3.0));

        world.get_mut::<ComputedNode>(list).unwrap().size.x = 130.0;
        app.update();
        let world = app.world_mut();
        let mut items = world.query::<(&VirtualListItem, &Node)>();
        let (_, node) = items.iter(world).find(|(item, _)| item.index == 4).unwrap();
        assert_eq!(node.top, px(100));
        assert_eq!(node.left, percent(0));
    }

    #[test]
    fn an_item_is_scrolled_into_view() {
        let list = VirtualList {
            count: 100,
            item_height: 20.0,
            min_item_width: None,
        };
        let (mut app, list) = list_app(list, Vec2::new(200.0, 100.0));
        for (index, scrolled) in [(4, 0.0), (10, 120.0), (8, 120.0), (5, 100.0), (0, 0.0)] {
            app.world_mut().trigger(ScrollToVirtualItem { list, index });
            let position = app.world().get::<ScrollPosition>(list).unwrap();
            assert_eq!(position.y, scrolled, "item {index}");
        }
    }

    #[test]
    fn items_stay_in_order_when_the_list_is_scrolled() {
        let list = VirtualList {
            count: 100,
            item_height: 20.0,
            min_item_width: None,
        };
        let (mut app, list) = list_app(list, Vec2::new(200.0, 100.0));
        for y in [1000.0, 940.0, 400.0, 460.0] {
            scroll(&mut app, list, y);
            let world = app.world();
            let content = world.get::<Children>(list).unwrap()[0];
            let items = world.get::<Children>(content).unwrap().iter();
            let items = items.map(|item| world.get::<VirtualListItem>(*item).unwrap().index);
            let items = items.collect::<Vec<_>>();
            assert!(items.is_sorted(), "{items:?}");
        }
    }
}
