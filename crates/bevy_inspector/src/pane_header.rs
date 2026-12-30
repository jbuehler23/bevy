//! The header row of each pane in the inspector overlay's dock.
//!
//! Every pane that holds tabs shows, in its tab strip, a [`PaneSelector`] before the tabs, then a
//! [`PaneMoreTabs`] menu, a [`PaneAddButton`], a [`PaneHeaderSlot`] with the header controls of the
//! active panel, and a [`PaneGrip`] at the far end. The selector shows the icon of the active panel,
//! lists the registered panels and makes the chosen one the active tab of the pane, moving it from
//! another pane or opening it there. The menu lists the tabs that have no room in a narrow pane. The
//! add button lists the closed panels and opens the chosen one in the pane. Dragging the grip drags
//! the active tab.
//!
//! A dock with an [`InspectorCenterHeader`] also shows a header row at the top of its center group
//! while that group holds no tabs, and one with an [`InspectorCenterBody`] fills the rest of it.

use alloc::{
    boxed::Box,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};

use bevy_asset::AssetServer;
use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    entity::Entity,
    hierarchy::Children,
    lifecycle::RemovedComponents,
    observer::On,
    query::{Added, Has, With, Without},
    system::{Commands, Query, Res},
};
use bevy_feathers::{
    constants::{fonts, icons, size},
    controls::{
        ButtonVariant, FeathersMenu, FeathersMenuIconButton, FeathersMenuItem, FeathersMenuPopup,
        FeathersTabListEndAdornment, FeathersTabListStartAdornment, FeathersTabOverflow,
    },
    display::{caption, icon, SvgIcon, ThemedIcon},
    font_styles::InheritableFont,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor},
    tokens,
};
use bevy_operations::ui::RunOperation;
use bevy_picking::{
    cursor::EntityCursor,
    events::{PointerDrag, PointerDragEnd, PointerDragStart},
    Pickable,
};
use bevy_scene::prelude::*;
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_ui::{
    px, widget::Text, AlignItems, AlignSelf, Checked, Display, FlexDirection, InteractionDisabled,
    JustifyContent, Node, Overflow, PositionType, UiRect, Val,
};
use bevy_ui_widgets::{
    popover::PopoverSide, DockNodeBinding, DockTabBinding, DockTree, DragForwardedFrom,
    SelectedTab, SplitPane, TabList,
};
use bevy_window::SystemCursorIcon;

use crate::{
    icons::ICON_SIZE,
    operation_tooltip::{described_tooltip, menu_item_tooltip, TooltipParts},
    operations::OpenPanel,
    overlay::{center_group, InspectorPanel, InspectorPanels, OverlayDock},
    panel_menu::{any_icon, check_menu_item, menu_icon, panel_entries, set_checked, PanelEntry},
};

/// One of the two parts the inspector overlay adds to the tab strip of a pane that holds tabs: the
/// part before the tabs and the part after them.
#[derive(Component, Clone, Copy, Debug)]
pub struct PaneHeader {
    /// The group entity of the pane, the one with the [`DockNodeBinding`].
    pub group: Entity,
}

/// The menu before a pane's tabs that lists the registered panels.
#[derive(Component, Clone, Copy, Debug)]
pub struct PaneSelector {
    /// The group entity of the pane.
    pub group: Entity,
}

/// The icon on a [`PaneSelector`]'s button, showing the icon of the pane's active panel. It takes
/// no space while that panel has no icon.
#[derive(Component, Clone, Debug)]
pub struct PaneSelectorIcon {
    /// The group entity of the pane.
    pub group: Entity,
    shown: Option<String>,
}

impl PaneSelectorIcon {
    /// The asset path of the icon shown, if any.
    pub fn shown(&self) -> Option<&str> {
        self.shown.as_deref()
    }
}

/// The menu after a pane's tabs that lists those that have no room and shows how many there are. It is
/// hidden while every tab is shown.
#[derive(Component, Clone, Copy, Debug)]
pub struct PaneMoreTabs {
    /// The group entity of the pane.
    pub group: Entity,
}

/// The menu button after a pane's tabs that lists the closed panels. It is disabled while every
/// panel is open.
#[derive(Component, Clone, Copy, Debug)]
pub struct PaneAddButton {
    /// The group entity of the pane.
    pub group: Entity,
}

/// The part of a pane header that shows the header scene of the active panel, set with
/// [`InspectorPanel::with_header`].
#[derive(Component, Clone, Debug)]
pub struct PaneHeaderSlot {
    /// The group entity of the pane.
    pub group: Entity,
    built: Option<(String, u64)>,
}

/// The handle at the end of a pane header. Dragging it drags the tab that is active in the pane
/// when the drag starts.
#[derive(Component, Clone, Copy, Debug)]
pub struct PaneGrip {
    /// The group entity of the pane.
    pub group: Entity,
    dragged: Option<Entity>,
}

/// A header row at the top of the group that shows the app, while that group holds no tabs.
///
/// Set it on a presentation with
/// [`with_center_header`](crate::overlay::RegisteredPresentation::with_center_header). The row is built from the scene once and catches the pointer, while
/// the rest of the center group stays see-through.
#[derive(Component, Clone)]
pub struct InspectorCenterHeader(Arc<dyn Fn() -> Box<dyn Scene> + Send + Sync>);

impl InspectorCenterHeader {
    /// Creates a header whose content is built by `scene`.
    pub fn new<S: Scene>(scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self(Arc::new(move || -> Box<dyn Scene> { Box::new(scene()) }))
    }
}

/// The row built from an [`InspectorCenterHeader`].
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct CenterHeaderRow;

/// A scene that fills the group that shows the app, below its header, while that group holds no
/// tabs.
///
/// Set it on a presentation with
/// [`with_center_body`](crate::overlay::RegisteredPresentation::with_center_body). It is built from
/// the scene once. The app shows through where the scene draws nothing, and gets the pointer where
/// the scene ignores it.
#[derive(Component, Clone)]
pub struct InspectorCenterBody(Arc<dyn Fn() -> Box<dyn Scene> + Send + Sync>);

impl InspectorCenterBody {
    /// Creates a body whose content is built by `scene`.
    pub fn new<S: Scene>(scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self(Arc::new(move || -> Box<dyn Scene> { Box::new(scene()) }))
    }
}

/// The node that holds what an [`InspectorCenterBody`] builds.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct CenterBodyNode;

#[derive(Component, Clone)]
pub(crate) struct PaneSelectorMenu {
    group: Entity,
    entries: Option<Vec<PanelEntry>>,
}

#[derive(Component, Clone)]
pub(crate) struct PaneSelectorItem {
    group: Entity,
    pub(crate) key: String,
}

#[derive(Component, Clone)]
pub(crate) struct PaneAddMenu {
    group: Entity,
    entries: Option<Vec<PanelEntry>>,
}

#[derive(Component, Clone, Default)]
pub(crate) struct PaneAddItem;

#[derive(Component, Clone)]
pub(crate) struct PaneMoreTabsMenu {
    group: Entity,
    entries: Vec<PanelEntry>,
}

/// The number on the button of a [`PaneMoreTabs`].
#[derive(Component, Clone, Copy)]
pub(crate) struct PaneMoreTabsCount {
    group: Entity,
}

const HEADER_GAP: f32 = 5.0;
const HEADER_PADDING: UiRect = UiRect::new(Val::Px(6.0), Val::Px(8.0), Val::ZERO, Val::ZERO);
const TAB_GAP: f32 = 6.0;
const GRIP_WIDTH: f32 = 12.0;
/// The width of the add button and the grip after the tabs.
const AFTER_TABS: f32 = TAB_GAP + 18.0 + 2.0 * HEADER_GAP + GRIP_WIDTH;
/// The width of the menu with the hidden tabs.
const MORE_TABS_WIDTH: f32 = 28.0 + HEADER_GAP;
const CENTER_HEADER_HEIGHT: f32 = 30.0;

fn header_tooltip(label: &'static str, description: &'static str) -> impl Scene {
    described_tooltip(PopoverSide::Top, move |_, _| TooltipParts {
        label: Some(label.into()),
        description: Some(description.into()),
        ..Default::default()
    })
}

fn add_button_tooltip() -> impl Scene {
    described_tooltip(PopoverSide::Top, |button, world| TooltipParts {
        label: Some("Add Panel".into()),
        description: Some("Opens a closed panel in this pane".into()),
        reason: world
            .get::<InteractionDisabled>(button)
            .map(|_| "Every panel is open".into()),
        ..Default::default()
    })
}

fn pane_header_start(group: Entity) -> impl Scene {
    let header = PaneHeader { group };
    let selector = PaneSelector { group };
    let menu = PaneSelectorMenu {
        group,
        entries: None,
    };
    let icon = PaneSelectorIcon { group, shown: None };
    bsn! {
        @FeathersTabListStartAdornment
        header
        Children [
            @FeathersMenu
            selector
            Node {
                align_self: AlignSelf::Center,
                height: size::ICON_BUTTON,
            }
            Children [
                @FeathersMenuIconButton {
                    @caption: bsn! {
                        icon
                        Node {
                            display: Display::None,
                            width: px(ICON_SIZE),
                            height: px(ICON_SIZE),
                            flex_shrink: 0.0,
                        }
                        SvgIcon
                        ThemedIcon
                        Pickable::IGNORE
                    },
                }
                @header_tooltip("Choose Panel", "Shows a panel in this pane")
                --
                @FeathersMenuPopup
                menu
            ]
        ]
    }
}

fn pane_header_end(group: Entity) -> impl Scene {
    let header = PaneHeader { group };
    let add = PaneAddButton { group };
    let menu = PaneAddMenu {
        group,
        entries: None,
    };
    let more = PaneMoreTabs { group };
    let more_count = PaneMoreTabsCount { group };
    let more_menu = PaneMoreTabsMenu {
        group,
        entries: Vec::new(),
    };
    let slot = PaneHeaderSlot { group, built: None };
    let grip = PaneGrip {
        group,
        dragged: None,
    };
    bsn! {
        @FeathersTabListEndAdornment
        header
        Node {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_width: px(0),
            column_gap: px(HEADER_GAP),
        }
        InheritableThemeTextColor(tokens::TAB_TEXT)
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        Children [
            @FeathersMenu
            more
            Node {
                display: Display::None,
                align_self: AlignSelf::Center,
                flex_shrink: 0.0,
                height: size::ICON_BUTTON,
            }
            Children [
                @FeathersMenuIconButton {
                    @caption: bsn! { @caption("") more_count },
                }
                @header_tooltip("More Tabs", "Shows a tab that has no room here")
                InheritableFont {
                    font: FontSourceTemplate::Families(fonts::SANS),
                    font_size: size::SMALL_FONT,
                    weight: FontWeight::NORMAL,
                }
                --
                @FeathersMenuPopup
                more_menu
            ]
            --
            @FeathersMenu
            Node {
                align_self: AlignSelf::Center,
                flex_shrink: 0.0,
                height: size::ICON_BUTTON,
            }
            Children [
                @FeathersMenuIconButton {
                    @caption: bsn! { @caption("+") },
                    @arrow: false,
                }
                add
                @add_button_tooltip()
                ButtonVariant::Plain
                InheritableThemeTextColor(tokens::TAB_TEXT)
                InheritableFont {
                    font: FontSourceTemplate::Families(fonts::SANS),
                    font_size: size::HEADER_FONT,
                    weight: FontWeight::NORMAL,
                }
                --
                @FeathersMenuPopup
                menu
            ]
            --
            slot
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_grow: 1.0,
                flex_shrink: 1.0,
                min_width: px(0),
                overflow: Overflow::clip_x(),
                column_gap: px(4),
            }
            --
            grip
            @header_tooltip("Move Panel", "Drag to move the active panel to another pane")
            Node {
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_shrink: 0.0,
                width: px(GRIP_WIDTH),
            }
            EntityCursor::System(SystemCursorIcon::Grab)
            InheritableThemeTextColor(tokens::TAB_TEXT)
            on(forward_grip_drag_start)
            on(forward_grip_drag)
            on(forward_grip_drag_end)
            Children [
                @icon(icons::GRIP_VERTICAL)
                Pickable::IGNORE
            ]
        ]
    }
}

/// Adds the header parts to the tab strip of each pane that holds tabs, and removes them when the
/// pane has none.
pub(crate) fn attach_pane_headers(
    docks: Query<(Entity, Ref<DockTree>), With<OverlayDock>>,
    groups: Query<(Entity, &DockNodeBinding, &Children), Without<SplitPane>>,
    lists: Query<Option<&Children>, With<TabList>>,
    headers: Query<(), With<PaneHeader>>,
    mut commands: Commands,
) {
    for (dock, tree) in &docks {
        if !tree.is_changed() {
            continue;
        }
        for (group, binding, parts) in &groups {
            if binding.dock != dock {
                continue;
            }
            let Some(list) = parts.iter().copied().find(|part| lists.contains(*part)) else {
                continue;
            };
            let has_tabs = tree
                .leaf(binding.node)
                .is_some_and(|leaf| !leaf.tabs().is_empty());
            let built: Vec<Entity> = lists
                .get(list)
                .ok()
                .flatten()
                .into_iter()
                .flatten()
                .copied()
                .filter(|child| headers.contains(*child))
                .collect();
            match (has_tabs, built.is_empty()) {
                (true, true) => {
                    let start = commands.spawn_scene(pane_header_start(group)).id();
                    let end = commands.spawn_scene(pane_header_end(group)).id();
                    commands
                        .entity(list)
                        .insert_children(0, &[start])
                        .add_child(end)
                        .insert(FeathersTabOverflow::new(AFTER_TABS, MORE_TABS_WIDTH))
                        .entry::<Node>()
                        .and_modify(|mut node| {
                            node.padding = HEADER_PADDING;
                            node.column_gap = px(TAB_GAP);
                        });
                }
                (false, false) => {
                    for part in built {
                        commands.entity(part).despawn();
                    }
                }
                _ => {}
            }
        }
    }
}

/// Spawns the [`InspectorCenterHeader`] row of each dock and shows it while the center group
/// holds no tabs.
pub(crate) fn attach_center_headers(
    docks: Query<(Entity, Ref<DockTree>, Ref<InspectorCenterHeader>), With<OverlayDock>>,
    mut removed: RemovedComponents<InspectorCenterHeader>,
    groups: Query<(Entity, &DockNodeBinding, Option<&Children>), Without<SplitPane>>,
    mut rows: Query<&mut Node, With<CenterHeaderRow>>,
    row_entities: Query<Entity, With<CenterHeaderRow>>,
    mut commands: Commands,
) {
    if removed.read().count() > 0 && docks.is_empty() {
        for row in &row_entities {
            commands.entity(row).despawn();
        }
    }
    for (dock, tree, header) in &docks {
        if !(tree.is_changed() || header.is_changed()) {
            continue;
        }
        let Some(center) = center_group(&tree) else {
            continue;
        };
        let Some((group, children)) = groups
            .iter()
            .find(|(_, binding, _)| binding.dock == dock && binding.node == center)
            .map(|(group, _, children)| (group, children))
        else {
            continue;
        };
        let display = match tree.leaf(center).is_some_and(|leaf| leaf.tabs().is_empty()) {
            true => Display::Flex,
            false => Display::None,
        };
        let existing = children
            .into_iter()
            .flatten()
            .copied()
            .find(|child| rows.contains(*child));
        match existing {
            Some(row) if !header.is_changed() => {
                if let Ok(mut node) = rows.get_mut(row)
                    && node.display != display
                {
                    node.display = display;
                }
            }
            existing => {
                if let Some(row) = existing {
                    commands.entity(row).despawn();
                }
                let content = (header.0)();
                let row = commands
                    .spawn_scene(bsn! {
                        CenterHeaderRow
                        Node {
                            display: {display},
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            flex_shrink: 0.0,
                            height: px(CENTER_HEADER_HEIGHT),
                            padding: HEADER_PADDING,
                            column_gap: px(HEADER_GAP),
                        }
                        ThemeBackgroundColor(tokens::TAB_STRIP_BG)
                        Children [ @{content} ]
                    })
                    .id();
                commands.entity(group).insert_children(0, &[row]);
            }
        }
    }
}

/// Spawns the [`InspectorCenterBody`] of each dock under the header of its center group and shows it
/// while that group holds no tabs.
///
/// It is placed over the empty content area, so that a tab can still be dropped there.
pub(crate) fn attach_center_bodies(
    docks: Query<
        (
            Entity,
            Ref<DockTree>,
            Ref<InspectorCenterBody>,
            Has<InspectorCenterHeader>,
        ),
        With<OverlayDock>,
    >,
    mut removed: RemovedComponents<InspectorCenterBody>,
    groups: Query<(Entity, &DockNodeBinding, Option<&Children>), Without<SplitPane>>,
    mut nodes: Query<(Entity, &mut Node), With<CenterBodyNode>>,
    mut commands: Commands,
) {
    if removed.read().count() > 0 && docks.is_empty() {
        for (entity, _) in &nodes {
            commands.entity(entity).despawn();
        }
    }
    for (dock, tree, body, has_header) in &docks {
        if !(tree.is_changed() || body.is_changed()) {
            continue;
        }
        let Some(center) = center_group(&tree) else {
            continue;
        };
        let Some((group, children)) = groups
            .iter()
            .find(|(_, binding, _)| binding.dock == dock && binding.node == center)
            .map(|(group, _, children)| (group, children))
        else {
            continue;
        };
        let display = match tree.leaf(center).is_some_and(|leaf| leaf.tabs().is_empty()) {
            true => Display::Flex,
            false => Display::None,
        };
        let existing = children
            .into_iter()
            .flatten()
            .copied()
            .find(|child| nodes.contains(*child));
        match existing {
            Some(existing) if !body.is_changed() => {
                if let Ok((_, mut node)) = nodes.get_mut(existing)
                    && node.display != display
                {
                    node.display = display;
                }
            }
            existing => {
                if let Some(existing) = existing {
                    commands.entity(existing).despawn();
                }
                let content = (body.0)();
                let top = if has_header {
                    CENTER_HEADER_HEIGHT
                } else {
                    0.0
                };
                let node = commands
                    .spawn_scene(bsn! {
                        CenterBodyNode
                        Node {
                            display: {display},
                            position_type: PositionType::Absolute,
                            left: px(0),
                            right: px(0),
                            top: {px(top)},
                            bottom: px(0),
                            flex_direction: FlexDirection::Column,
                        }
                        Pickable::IGNORE
                        Children [ @{content} ]
                    })
                    .id();
                commands
                    .entity(group)
                    .insert_children(usize::from(has_header), &[node]);
            }
        }
    }
}

/// Lists the hidden tabs of each pane in its [`PaneMoreTabs`] menu, which is shown while there are any.
pub(crate) fn sync_more_tabs(
    panels: Res<InspectorPanels>,
    docks: Query<&DockTree, With<OverlayDock>>,
    groups: Query<&Children, With<DockNodeBinding>>,
    lists: Query<&FeathersTabOverflow>,
    tabs: Query<&DockTabBinding>,
    mut menus: Query<(Entity, &mut PaneMoreTabsMenu)>,
    mut nodes: Query<(&PaneMoreTabs, &mut Node)>,
    mut counts: Query<(&PaneMoreTabsCount, &mut Text)>,
    mut commands: Commands,
) {
    for (popup, mut menu) in &mut menus {
        let group = menu.group;
        let Some(overflow) = groups
            .get(group)
            .ok()
            .and_then(|parts| parts.iter().find_map(|part| lists.get(*part).ok()))
        else {
            continue;
        };
        let entries: Vec<PanelEntry> = overflow
            .hidden()
            .iter()
            .filter_map(|tab| {
                let binding = tabs.get(*tab).ok()?;
                let mut shown = docks.get(binding.dock).ok()?.tabs();
                let (_, tab) = shown.find(|(_, tab)| tab.id == binding.tab)?;
                let key = tab.panel.as_str();
                let panel = panels.get(key)?;
                let icon = panel.icon().map(String::from);
                Some((key.into(), panel.title().into(), icon))
            })
            .collect();
        if menu.entries == entries {
            continue;
        }
        let reserve = any_icon(&entries);
        let items: Vec<_> = entries
            .iter()
            .map(|entry| open_panel_item(entry, group, reserve))
            .collect();
        for (more, mut node) in &mut nodes {
            if more.group == group {
                node.display = match entries.is_empty() {
                    true => Display::None,
                    false => Display::Flex,
                };
            }
        }
        for (count, mut text) in &mut counts {
            if count.group == group {
                text.0 = entries.len().to_string();
            }
        }
        menu.entries = entries;
        commands
            .entity(popup)
            .despawn_related::<Children>()
            .apply_scene(bsn! { Children [ {items} ] });
    }
}

/// A menu item that shows the panel of `entry` in `group`.
fn open_panel_item(
    (key, title, icon): &PanelEntry,
    group: Entity,
    reserve: bool,
) -> impl Scene + use<> {
    let run = RunOperation::new::<OpenPanel>().with_args(OpenPanel::args_in_group(key, group));
    let title = title.clone();
    let icon = menu_icon(icon.clone(), reserve);
    bsn! {
        @FeathersMenuItem {
            @caption: bsn_list! {
                @{icon}
                --
                @caption(title)
            },
        }
        run
        @menu_item_tooltip()
    }
}

fn active_panel<'a>(
    group: Entity,
    groups: &Query<&DockNodeBinding>,
    docks: &'a Query<Ref<DockTree>, With<OverlayDock>>,
) -> Option<&'a str> {
    let binding = groups.get(group).ok()?;
    let tree = docks.get(binding.dock).ok()?.into_inner();
    let tab = tree.leaf(binding.node)?.active_tab()?;
    Some(tab.panel.as_str())
}

/// Fills the selector and add menus of each pane header, and disables an add button while every
/// panel is open.
pub(crate) fn build_pane_menus(
    panels: Res<InspectorPanels>,
    mut selectors: Query<(Entity, &mut PaneSelectorMenu)>,
    mut adds: Query<(Entity, &mut PaneAddMenu)>,
    buttons: Query<(Entity, Ref<PaneAddButton>, Has<InteractionDisabled>)>,
    mut commands: Commands,
) {
    let added = selectors.iter_mut().any(|(_, menu)| menu.is_added())
        || adds.iter_mut().any(|(_, menu)| menu.is_added())
        || buttons.iter().any(|(_, button, _)| button.is_added());
    if !(panels.is_changed() || added) {
        return;
    }
    let all = panel_entries(&panels);
    let reserve = any_icon(&all);
    for (popup, mut menu) in &mut selectors {
        if menu.entries.as_ref() == Some(&all) {
            continue;
        }
        let group = menu.group;
        let items: Vec<_> = all
            .iter()
            .map(|(key, title, icon)| {
                let run = RunOperation::new::<OpenPanel>()
                    .with_args(OpenPanel::args_in_group(key, group));
                check_menu_item(
                    title.clone(),
                    menu_icon(icon.clone(), reserve),
                    PaneSelectorItem {
                        group,
                        key: key.clone(),
                    },
                    run,
                )
            })
            .collect();
        menu.entries = Some(all.clone());
        commands
            .entity(popup)
            .despawn_related::<Children>()
            .apply_scene(bsn! { Children [ {items} ] });
    }

    let closed: Vec<PanelEntry> = all
        .iter()
        .filter(|(key, ..)| !panels.is_open(key))
        .cloned()
        .collect();
    let reserve = any_icon(&closed);
    for (popup, mut menu) in &mut adds {
        if menu.entries.as_ref() == Some(&closed) {
            continue;
        }
        let group = menu.group;
        let items: Vec<_> = closed
            .iter()
            .map(|entry| {
                let item = open_panel_item(entry, group, reserve);
                bsn! { @{item} PaneAddItem }
            })
            .collect();
        menu.entries = Some(closed.clone());
        commands
            .entity(popup)
            .despawn_related::<Children>()
            .apply_scene(bsn! { Children [ {items} ] });
    }
    for (button, _, disabled) in &buttons {
        match (closed.is_empty(), disabled) {
            (true, false) => {
                commands.entity(button).insert(InteractionDisabled);
            }
            (false, true) => {
                commands.entity(button).remove::<InteractionDisabled>();
            }
            _ => {}
        }
    }
}

/// Checks the entry of each pane selector that names the pane's active tab.
pub(crate) fn sync_pane_selector_checks(
    docks: Query<Ref<DockTree>, With<OverlayDock>>,
    groups: Query<&DockNodeBinding>,
    added: Query<(), Added<PaneSelectorItem>>,
    items: Query<(Entity, &PaneSelectorItem, Has<Checked>)>,
    mut commands: Commands,
) {
    if added.is_empty() && !docks.iter().any(|tree| tree.is_changed()) {
        return;
    }
    for (item, PaneSelectorItem { group, key }, checked) in &items {
        let active = active_panel(*group, &groups, &docks) == Some(key.as_str());
        set_checked(&mut commands, item, checked, active);
    }
}

/// Shows the icon of each pane's active panel on its [`PaneSelectorIcon`].
pub(crate) fn sync_pane_selector_icons(
    panels: Res<InspectorPanels>,
    docks: Query<Ref<DockTree>, With<OverlayDock>>,
    groups: Query<&DockNodeBinding>,
    mut icons: Query<(&mut PaneSelectorIcon, &mut SvgIcon, &mut Node)>,
    asset_server: Res<AssetServer>,
) {
    let changed = panels.is_changed() || docks.iter().any(|tree| tree.is_changed());
    for (mut icon, mut shown, mut node) in &mut icons {
        if !(changed || icon.is_added()) {
            continue;
        }
        let wanted = active_panel(icon.group, &groups, &docks)
            .and_then(|key| panels.get(key))
            .and_then(InspectorPanel::icon);
        if icon.shown.as_deref() == wanted && !icon.is_added() {
            continue;
        }
        icon.shown = wanted.map(String::from);
        shown.svg = match wanted {
            Some(path) => asset_server.load(String::from(path)),
            None => Default::default(),
        };
        node.display = match wanted {
            Some(_) => Display::Flex,
            None => Display::None,
        };
    }
}

/// Shows the header scene of each pane's active panel in its [`PaneHeaderSlot`].
pub(crate) fn sync_pane_header_slots(
    panels: Res<InspectorPanels>,
    docks: Query<Ref<DockTree>, With<OverlayDock>>,
    groups: Query<&DockNodeBinding>,
    mut slots: Query<(Entity, &mut PaneHeaderSlot)>,
    mut commands: Commands,
) {
    let changed = panels.is_changed() || docks.iter().any(|tree| tree.is_changed());
    for (entity, mut slot) in &mut slots {
        if !(changed || slot.is_added()) {
            continue;
        }
        let wanted = active_panel(slot.group, &groups, &docks).and_then(|key| {
            let registered = panels.registered(key)?;
            registered
                .panel
                .has_header()
                .then(|| (String::from(key), registered.revision))
        });
        if slot.built == wanted {
            continue;
        }
        let scene = wanted.as_ref().and_then(|(key, _)| {
            panels
                .registered(key)
                .and_then(|registered| registered.panel.header_scene())
        });
        slot.built = wanted;
        let mut slot = commands.entity(entity);
        slot.despawn_related::<Children>();
        if let Some(scene) = scene {
            slot.apply_scene(bsn! { Children [ @{scene} ] });
        }
    }
}

fn forward_grip_drag_start(
    mut start: On<PointerDragStart>,
    mut grips: Query<&mut PaneGrip>,
    groups: Query<&Children>,
    lists: Query<&SelectedTab, With<TabList>>,
    tabs: Query<(), With<DockTabBinding>>,
    mut commands: Commands,
) {
    let grip = start.entity;
    let Ok(mut grip_state) = grips.get_mut(grip) else {
        return;
    };
    let tab = groups
        .get(grip_state.group)
        .ok()
        .and_then(|parts| parts.iter().find_map(|part| lists.get(*part).ok()))
        .and_then(|selected| selected.0)
        .filter(|tab| tabs.contains(*tab));
    let Some(tab) = tab else {
        return;
    };
    start.propagate(false);
    if let Some(previous) = grip_state.dragged.replace(tab) {
        commands.entity(previous).try_remove::<DragForwardedFrom>();
    }
    commands.entity(tab).insert(DragForwardedFrom(grip));
    let mut forwarded = start.event().clone();
    forwarded.entity = tab;
    commands.trigger(forwarded);
}

fn forward_grip_drag(mut drag: On<PointerDrag>, grips: Query<&PaneGrip>, mut commands: Commands) {
    let Some(tab) = grips.get(drag.entity).ok().and_then(|grip| grip.dragged) else {
        return;
    };
    drag.propagate(false);
    let mut forwarded = drag.event().clone();
    forwarded.entity = tab;
    commands.trigger(forwarded);
}

fn forward_grip_drag_end(
    mut end: On<PointerDragEnd>,
    mut grips: Query<&mut PaneGrip>,
    mut commands: Commands,
) {
    let Some(tab) = grips
        .get_mut(end.entity)
        .ok()
        .and_then(|mut grip| grip.dragged.take())
    else {
        return;
    };
    end.propagate(false);
    let mut forwarded = end.event().clone();
    forwarded.entity = tab;
    commands.trigger(forwarded);
    if let Ok(mut tab) = commands.get_entity(tab) {
        tab.try_remove::<DragForwardedFrom>();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        operations::ClosePanel,
        overlay::{tests::*, InspectorPanelAppExt, InspectorPanelPlacement},
    };
    use alloc::{vec, vec::Vec};
    use bevy_app::App;
    use bevy_ecs::entity::EntityHashMap;
    use bevy_ecs::{hierarchy::ChildOf, system::RunSystemOnce};
    use bevy_feathers::controls::TabOverflowPlugin;
    use bevy_math::Vec2;
    use bevy_picking::{
        backend::HitData,
        events::{DragEntry, Pointer, PointerState},
        hover::HoverMap,
        pointer::{Location, PointerButton, PointerId},
    };
    use bevy_ui::ComputedNode;
    use bevy_ui_widgets::{DockEdge, DockEdit, DockNodeId, TabDragging};

    fn move_tab(app: &mut App, panel: &str, to_leaf: DockNodeId) {
        let (_, tab) = dock_tree(app).find_panel(panel).unwrap();
        edit_dock(
            app,
            DockEdit::MoveTab {
                tab,
                to_leaf,
                index: None,
            },
        );
    }

    fn group_of(app: &mut App, node: DockNodeId) -> Entity {
        let world = app.world_mut();
        world
            .query_filtered::<(Entity, &DockNodeBinding), Without<SplitPane>>()
            .iter(world)
            .find(|(_, binding)| binding.node == node)
            .unwrap()
            .0
    }

    fn group_with(app: &mut App, panel: &str) -> Entity {
        let (leaf, _) = dock_tree(app).find_panel(panel).unwrap();
        group_of(app, leaf)
    }

    fn tab_list_of(app: &App, group: Entity) -> Entity {
        let world = app.world();
        world
            .get::<Children>(group)
            .unwrap()
            .iter()
            .copied()
            .find(|child| world.get::<TabList>(*child).is_some())
            .unwrap()
    }

    fn parts<C: Component>(app: &mut App, group_of: fn(&C) -> Entity) -> Vec<(Entity, Entity)> {
        let world = app.world_mut();
        world
            .query::<(Entity, &C)>()
            .iter(world)
            .map(|(entity, part)| (entity, group_of(part)))
            .collect()
    }

    fn assert_headers_follow_tabs(app: &mut App) {
        let tree = dock_tree(app);
        let selectors = parts::<PaneSelector>(app, |part| part.group);
        let adds = parts::<PaneAddButton>(app, |part| part.group);
        let grips = parts::<PaneGrip>(app, |part| part.group);
        let mut tabbed = 0;
        for (leaf, dock_leaf) in tree.leaves() {
            let group = group_of(app, leaf);
            let expected = usize::from(!dock_leaf.tabs().is_empty());
            tabbed += expected;
            let list = tab_list_of(app, group);
            for found in [&selectors, &adds, &grips] {
                let in_group: Vec<Entity> = found
                    .iter()
                    .filter(|(_, owner)| *owner == group)
                    .map(|(part, _)| *part)
                    .collect();
                assert_eq!(in_group.len(), expected);
                for part in in_group {
                    let world = app.world_mut();
                    let mut ancestors = world.query::<&ChildOf>();
                    let mut entity = part;
                    while let Ok(parent) = ancestors.get(world, entity) {
                        entity = parent.parent();
                        if entity == list {
                            break;
                        }
                    }
                    assert_eq!(entity, list);
                }
            }
        }
        for found in [&selectors, &adds, &grips] {
            assert_eq!(found.len(), tabbed);
        }
    }

    #[test]
    fn every_tabbed_pane_has_one_header_and_the_empty_center_has_none() {
        let mut app = test_app();
        press(&mut app);
        assert_headers_follow_tabs(&mut app);
        let tree = dock_tree(&mut app);
        let center = center_group(&tree).unwrap();
        let center_group = group_of(&mut app, center);
        assert!(parts::<PaneSelector>(&mut app, |part| part.group)
            .iter()
            .all(|(_, group)| *group != center_group));

        let (left, _) = tree.find_panel(ENTITIES).unwrap();
        let (_, resources) = tree.find_panel(RESOURCES).unwrap();
        edit_dock(
            &mut app,
            DockEdit::MoveToEdge {
                tab: resources,
                to_node: left,
                edge: DockEdge::Bottom,
            },
        );
        assert_ne!(dock_tree(&mut app).find_panel(RESOURCES).unwrap().0, left);
        assert_headers_follow_tabs(&mut app);

        move_tab(&mut app, RESOURCES, left);
        assert_headers_follow_tabs(&mut app);

        move_tab(&mut app, DETAILS, center);
        assert_eq!(parts::<PaneGrip>(&mut app, |part| part.group).len(), 2);
        assert_headers_follow_tabs(&mut app);

        let (_, details) = dock_tree(&mut app).find_panel(DETAILS).unwrap();
        let root = dock_tree(&mut app).root();
        edit_dock(
            &mut app,
            DockEdit::MoveToEdge {
                tab: details,
                to_node: root,
                edge: DockEdge::Right,
            },
        );
        assert_headers_follow_tabs(&mut app);
        let world = app.world();
        let center_list = tab_list_of(&app, center_group);
        assert!(world
            .get::<Children>(center_list)
            .is_none_or(|children| children.is_empty()));
    }

    fn selector_entries(app: &mut App, group: Entity) -> Vec<(String, bool)> {
        app.world_mut()
            .run_system_once(
                move |menus: Query<(&PaneSelectorMenu, &Children)>,
                      items: Query<(&PaneSelectorItem, Has<Checked>)>| {
                    let (_, children) = menus.iter().find(|(menu, _)| menu.group == group).unwrap();
                    children
                        .iter()
                        .map(|item| {
                            let (item, checked) = items.get(*item).unwrap();
                            (item.key.clone(), checked)
                        })
                        .collect::<Vec<_>>()
                },
            )
            .unwrap()
    }

    fn selector_item(app: &mut App, group: Entity, key: &str) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &PaneSelectorItem)>()
            .iter(world)
            .find(|(_, item)| item.group == group && item.key == key)
            .unwrap()
            .0
    }

    fn checked(key: &str, checked: bool) -> (String, bool) {
        (key.into(), checked)
    }

    #[test]
    fn the_selector_lists_every_panel_and_shows_the_chosen_one_in_its_pane() {
        let mut app = test_app();
        press(&mut app);
        let left = group_with(&mut app, ENTITIES);
        assert_eq!(
            selector_entries(&mut app, left),
            [
                checked(ENTITIES, true),
                checked(RESOURCES, false),
                checked(DETAILS, false)
            ]
        );
        let right = group_with(&mut app, DETAILS);
        assert_eq!(
            selector_entries(&mut app, right),
            [
                checked(ENTITIES, false),
                checked(RESOURCES, false),
                checked(DETAILS, true)
            ]
        );

        let item = selector_item(&mut app, left, DETAILS);
        choose_item(&mut app, item);
        app.update();
        assert_eq!(
            group_tabs(&mut app, DETAILS),
            (
                vec![ENTITIES.into(), RESOURCES.into(), DETAILS.into()],
                Some(DETAILS.into())
            )
        );
        assert_eq!(group_with(&mut app, DETAILS), left);
        assert_eq!(
            selector_entries(&mut app, left),
            [
                checked(ENTITIES, false),
                checked(RESOURCES, false),
                checked(DETAILS, true)
            ]
        );
        assert_headers_follow_tabs(&mut app);

        run::<ClosePanel>(&mut app, ClosePanel::args(RESOURCES));
        app.update();
        let item = selector_item(&mut app, left, RESOURCES);
        choose_item(&mut app, item);
        app.update();
        assert!(app.world().resource::<InspectorPanels>().is_open(RESOURCES));
        assert_eq!(group_with(&mut app, RESOURCES), left);
        assert_eq!(group_tabs(&mut app, RESOURCES).1, Some(RESOURCES.into()));
    }

    fn add_entries(app: &mut App, group: Entity) -> Vec<String> {
        app.world_mut()
            .run_system_once(
                move |menus: Query<(&PaneAddMenu, Option<&Children>)>,
                      items: Query<&RunOperation, With<PaneAddItem>>| {
                    let (_, children) = menus.iter().find(|(menu, _)| menu.group == group).unwrap();
                    children
                        .into_iter()
                        .flatten()
                        .map(|item| {
                            items
                                .get(*item)
                                .unwrap()
                                .args
                                .required::<String>("key")
                                .clone()
                        })
                        .collect::<Vec<_>>()
                },
            )
            .unwrap()
    }

    fn add_button_disabled(app: &mut App, group: Entity) -> bool {
        let world = app.world_mut();
        let (button, _) = world
            .query::<(Entity, &PaneAddButton)>()
            .iter(world)
            .find(|(_, button)| button.group == group)
            .unwrap();
        world.get::<InteractionDisabled>(button).is_some()
    }

    #[test]
    fn the_add_button_lists_closed_panels_and_opens_the_chosen_one_in_its_pane() {
        let mut app = test_app();
        press(&mut app);
        let left = group_with(&mut app, ENTITIES);
        assert!(add_entries(&mut app, left).is_empty());
        assert!(add_button_disabled(&mut app, left));

        run::<ClosePanel>(&mut app, ClosePanel::args(DETAILS));
        app.update();
        let left = group_with(&mut app, ENTITIES);
        assert_eq!(add_entries(&mut app, left), [DETAILS]);
        assert!(!add_button_disabled(&mut app, left));

        let world = app.world_mut();
        let item = world
            .query_filtered::<(Entity, &RunOperation), With<PaneAddItem>>()
            .iter(world)
            .find(|(_, run)| run.args.required::<String>("key") == DETAILS)
            .unwrap()
            .0;
        choose_item(&mut app, item);
        app.update();
        assert!(app.world().resource::<InspectorPanels>().is_open(DETAILS));
        assert_eq!(group_with(&mut app, DETAILS), left);
        assert_eq!(group_tabs(&mut app, DETAILS).1, Some(DETAILS.into()));
        assert!(add_entries(&mut app, left).is_empty());
        assert!(add_button_disabled(&mut app, left));
    }

    fn selector_icon(app: &mut App, group: Entity) -> (Option<String>, Option<String>, Display) {
        let world = app.world_mut();
        let (icon, shown, node) = world
            .query::<(&PaneSelectorIcon, &SvgIcon, &Node)>()
            .iter(world)
            .find(|(icon, ..)| icon.group == group)
            .unwrap();
        (
            icon.shown().map(String::from),
            shown.svg.path().map(ToString::to_string),
            node.display,
        )
    }

    fn icon_shown(path: &str) -> (Option<String>, Option<String>, Display) {
        (Some(path.into()), Some(path.into()), Display::Flex)
    }

    #[test]
    fn the_selector_shows_the_icon_of_the_active_panel() {
        let mut app = test_app();
        app.register_inspector_panel(
            "app.plain",
            InspectorPanel::new(
                "Plain",
                InspectorPanelPlacement::edge(DockEdge::Left),
                panel_body,
            ),
        );
        press(&mut app);
        let left = group_with(&mut app, ENTITIES);
        assert_eq!(
            selector_icon(&mut app, left),
            icon_shown(crate::icons::ENTITIES_PANEL)
        );
        let right = group_with(&mut app, DETAILS);
        assert_eq!(
            selector_icon(&mut app, right),
            icon_shown(crate::icons::DETAILS_PANEL)
        );

        activate(&mut app, RESOURCES);
        assert_eq!(
            selector_icon(&mut app, left),
            icon_shown(crate::icons::RESOURCES_PANEL)
        );

        activate(&mut app, "app.plain");
        let (shown, _, display) = selector_icon(&mut app, left);
        assert_eq!((shown, display), (None, Display::None));
    }

    #[test]
    fn tabs_without_room_are_in_a_menu_that_opens_them() {
        let mut app = test_app();
        app.add_plugins(TabOverflowPlugin);
        press(&mut app);
        let left = group_with(&mut app, ENTITIES);
        let list = tab_list_of(&app, left);
        let tabs = parts::<DockTabBinding>(&mut app, |tab| tab.dock);
        let sized = |width: f32| ComputedNode {
            size: Vec2::new(width, 30.0),
            ..Default::default()
        };
        app.world_mut().entity_mut(list).insert(sized(150.0));
        for (tab, _) in tabs {
            app.world_mut().entity_mut(tab).insert(sized(60.0));
        }
        let menu = |app: &mut App| {
            let world = app.world_mut();
            let (_, node) = world
                .query::<(&PaneMoreTabs, &Node)>()
                .iter(world)
                .find(|(more, _)| more.group == left)
                .unwrap();
            let shown = node.display == Display::Flex;
            let (popup, menu) = world
                .query::<(Entity, &PaneMoreTabsMenu)>()
                .iter(world)
                .find(|(_, menu)| menu.group == left)
                .unwrap();
            let keys = menu.entries.iter().map(|(key, ..)| key.to_string());
            (shown, keys.collect::<Vec<_>>(), popup)
        };
        app.update();
        app.update();
        let (shown, keys, popup) = menu(&mut app);
        assert_eq!((shown, keys), (true, vec![RESOURCES.to_string()]));

        let item = app.world().get::<Children>(popup).unwrap()[0];
        choose_item(&mut app, item);
        app.update();
        app.update();
        assert_eq!(group_tabs(&mut app, ENTITIES).1, Some(RESOURCES.into()));
        assert_eq!(menu(&mut app).1, [ENTITIES]);

        app.world_mut().entity_mut(list).insert(sized(400.0));
        app.update();
        app.update();
        let (shown, keys, _) = menu(&mut app);
        assert_eq!((shown, keys), (false, vec![]));
    }

    #[derive(Component, Clone, Default)]
    struct HeaderControls(&'static str);

    fn first_header() -> impl Scene {
        bsn! { HeaderControls("first") }
    }

    fn second_header() -> impl Scene {
        bsn! { HeaderControls("second") }
    }

    fn panel_body() -> impl Scene {
        bsn! { Node }
    }

    fn slot_controls(app: &mut App, group: Entity) -> Vec<&'static str> {
        app.world_mut()
            .run_system_once(
                move |slots: Query<(&PaneHeaderSlot, Option<&Children>)>,
                      controls: Query<&HeaderControls>| {
                    let (_, children) = slots.iter().find(|(slot, _)| slot.group == group).unwrap();
                    children
                        .into_iter()
                        .flatten()
                        .filter_map(|child| controls.get(*child).ok().map(|c| c.0))
                        .collect::<Vec<_>>()
                },
            )
            .unwrap()
    }

    #[test]
    fn a_panel_header_shows_while_its_tab_is_active() {
        let mut app = test_app();
        app.register_inspector_panel(
            "app.first",
            InspectorPanel::new(
                "First",
                InspectorPanelPlacement::edge(DockEdge::Left),
                panel_body,
            )
            .with_header(first_header),
        )
        .register_inspector_panel(
            "app.second",
            InspectorPanel::new(
                "Second",
                InspectorPanelPlacement::edge(DockEdge::Left),
                panel_body,
            )
            .with_header(second_header),
        );
        press(&mut app);
        let left = group_with(&mut app, ENTITIES);
        assert!(slot_controls(&mut app, left).is_empty());

        activate(&mut app, "app.first");
        assert_eq!(slot_controls(&mut app, left), ["first"]);

        activate(&mut app, "app.second");
        assert_eq!(slot_controls(&mut app, left), ["second"]);

        activate(&mut app, ENTITIES);
        assert!(slot_controls(&mut app, left).is_empty());
        let world = app.world_mut();
        assert_eq!(world.query::<&HeaderControls>().iter(world).count(), 0);
    }

    fn location() -> Location {
        Location {
            target: bevy_camera::NormalizedRenderTarget::None {
                width: 1,
                height: 1,
            },
            position: Vec2::ZERO,
        }
    }

    fn grip_of(app: &mut App, group: Entity) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &PaneGrip)>()
            .iter(world)
            .find(|(_, grip)| grip.group == group)
            .unwrap()
            .0
    }

    fn start_grip_drag(app: &mut App, grip: Entity) {
        app.init_resource::<bevy_picking::hover::PointerCaptureMap>();
        app.world_mut()
            .resource_mut::<PointerState>()
            .get_mut(PointerId::Mouse, PointerButton::Primary)
            .dragging
            .insert(
                grip,
                DragEntry {
                    start_pos: Vec2::ZERO,
                    latest_pos: Vec2::ZERO,
                },
            );
        app.world_mut().trigger(PointerDragStart {
            entity: grip,
            pointer: Pointer::new(PointerId::Mouse, location()),
            button: PointerButton::Primary,
            hit: HitData::new(grip, 0.0, None, None),
        });
        app.update();
    }

    fn move_grip_over(app: &mut App, grip: Entity, over: Entity) {
        let mut hits = EntityHashMap::default();
        hits.insert(over, HitData::new(over, 0.0, None, None));
        app.world_mut()
            .resource_mut::<HoverMap>()
            .insert(PointerId::Mouse, hits);
        app.world_mut().trigger(PointerDrag {
            entity: grip,
            pointer: Pointer::new(PointerId::Mouse, location()),
            button: PointerButton::Primary,
            distance: Vec2::new(20.0, 0.0),
            delta: Vec2::new(20.0, 0.0),
        });
        app.update();
    }

    fn end_grip_drag(app: &mut App, grip: Entity) {
        app.world_mut().trigger(PointerDragEnd {
            entity: grip,
            pointer: Pointer::new(PointerId::Mouse, location()),
            button: PointerButton::Primary,
            distance: Vec2::new(20.0, 0.0),
        });
        app.world_mut()
            .resource_mut::<PointerState>()
            .get_mut(PointerId::Mouse, PointerButton::Primary)
            .dragging
            .clear();
        app.update();
    }

    fn grip_test_app() -> App {
        let mut app = test_app();
        app.init_resource::<PointerState>();
        press(&mut app);
        app
    }

    #[test]
    fn dragging_the_grip_moves_the_active_tab_to_the_group_it_is_dropped_on() {
        let mut app = grip_test_app();
        let left = group_with(&mut app, ENTITIES);
        let right = group_with(&mut app, DETAILS);
        let grip = grip_of(&mut app, left);
        let target = tab_list_of(&app, right);
        let tab = app
            .world()
            .get::<SelectedTab>(tab_list_of(&app, left))
            .unwrap()
            .0
            .unwrap();

        start_grip_drag(&mut app, grip);
        move_grip_over(&mut app, grip, target);
        assert!(app.world().get::<TabDragging>(tab).is_some());
        assert_eq!(
            app.world().get::<DragForwardedFrom>(tab),
            Some(&DragForwardedFrom(grip))
        );
        end_grip_drag(&mut app, grip);

        assert_eq!(group_with(&mut app, ENTITIES), right);
        assert_eq!(group_tabs(&mut app, ENTITIES).0, [DETAILS, ENTITIES]);
        assert!(app.world().get::<TabDragging>(tab).is_none());
        assert!(app.world().get::<DragForwardedFrom>(tab).is_none());
        assert_headers_follow_tabs(&mut app);
    }

    #[test]
    fn a_grip_drag_keeps_the_tab_it_started_on_when_the_active_tab_changes() {
        let mut app = grip_test_app();
        let left = group_with(&mut app, ENTITIES);
        let right = group_with(&mut app, DETAILS);
        let grip = grip_of(&mut app, left);
        let target = tab_list_of(&app, right);

        start_grip_drag(&mut app, grip);
        move_grip_over(&mut app, grip, target);
        activate(&mut app, RESOURCES);
        move_grip_over(&mut app, grip, target);
        end_grip_drag(&mut app, grip);

        assert_eq!(group_with(&mut app, ENTITIES), right);
        assert_eq!(group_with(&mut app, RESOURCES), left);
        assert_eq!(group_tabs(&mut app, RESOURCES).0, [RESOURCES]);
    }

    #[derive(Component, Clone, Default)]
    struct CenterControls;

    fn center_controls() -> impl Scene {
        bsn! { CenterControls }
    }

    fn center_row_display(app: &mut App) -> Display {
        let world = app.world_mut();
        let row = world
            .query_filtered::<Entity, With<CenterHeaderRow>>()
            .single(world)
            .unwrap();
        world.get::<Node>(row).unwrap().display
    }

    #[test]
    fn the_overlay_center_has_no_header_row() {
        let mut app = test_app();
        press(&mut app);
        let world = app.world_mut();
        assert_eq!(
            world
                .query_filtered::<(), With<CenterHeaderRow>>()
                .iter(world)
                .count(),
            0
        );
    }

    #[test]
    fn a_center_header_shows_while_the_center_holds_no_tabs() {
        let mut app = test_app();
        press(&mut app);
        let dock = single::<With<OverlayDock>>(&mut app);
        app.world_mut()
            .entity_mut(dock)
            .insert(InspectorCenterHeader::new(center_controls));
        app.update();
        let tree = dock_tree(&mut app);
        let center = center_group(&tree).unwrap();
        let center_group = group_of(&mut app, center);
        let row = single::<With<CenterHeaderRow>>(&mut app);
        let world = app.world();
        assert_eq!(world.get::<Children>(center_group).unwrap()[0], row);
        assert!(world.get::<Pickable>(row).is_none());
        assert_eq!(world.get::<Pickable>(center_group), Some(&Pickable::IGNORE));
        single::<With<CenterControls>>(&mut app);
        assert_eq!(center_row_display(&mut app), Display::Flex);

        move_tab(&mut app, DETAILS, center);
        assert_eq!(center_row_display(&mut app), Display::None);
        assert_headers_follow_tabs(&mut app);

        let (_, details) = dock_tree(&mut app).find_panel(DETAILS).unwrap();
        let root = dock_tree(&mut app).root();
        edit_dock(
            &mut app,
            DockEdit::MoveToEdge {
                tab: details,
                to_node: root,
                edge: DockEdge::Right,
            },
        );
        assert_eq!(center_row_display(&mut app), Display::Flex);
        assert_eq!(single::<With<CenterHeaderRow>>(&mut app), row);
    }

    #[test]
    fn a_center_body_shows_while_the_center_holds_no_tabs() {
        let mut app = test_app();
        press(&mut app);
        let dock = single::<With<OverlayDock>>(&mut app);
        app.world_mut()
            .entity_mut(dock)
            .insert(InspectorCenterBody::new(center_controls));
        app.update();
        let center = center_group(&dock_tree(&mut app)).unwrap();
        let group = group_of(&mut app, center);
        let body = single::<With<CenterBodyNode>>(&mut app);
        let world = app.world();
        assert_eq!(world.get::<ChildOf>(body).unwrap().parent(), group);
        assert_eq!(world.get::<Pickable>(body), Some(&Pickable::IGNORE));
        assert_eq!(world.get::<Node>(body).unwrap().display, Display::Flex);
        let content = single::<With<CenterControls>>(&mut app);

        move_tab(&mut app, DETAILS, center);
        let display = |app: &App| app.world().get::<Node>(body).unwrap().display;
        assert_eq!(display(&app), Display::None);

        let (_, details) = dock_tree(&mut app).find_panel(DETAILS).unwrap();
        let root = dock_tree(&mut app).root();
        edit_dock(
            &mut app,
            DockEdit::MoveToEdge {
                tab: details,
                to_node: root,
                edge: DockEdge::Right,
            },
        );
        assert_eq!(display(&app), Display::Flex);
        assert_eq!(app.world().get::<ChildOf>(body).unwrap().parent(), group);
        assert_eq!(single::<With<CenterControls>>(&mut app), content);

        app.world_mut()
            .entity_mut(dock)
            .remove::<InspectorCenterBody>();
        app.update();
        assert!(app.world().get_entity(body).is_err());
    }
}
