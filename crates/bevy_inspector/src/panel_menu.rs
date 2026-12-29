//! The Panel menu, which lists the panels of the inspector overlay.

use alloc::{boxed::Box, string::String, vec::Vec};

use bevy_ecs::{
    change_detection::DetectChanges,
    component::Component,
    entity::Entity,
    hierarchy::Children,
    query::{Added, Has},
    system::{Commands, Query, Res},
};
use bevy_feathers::{
    controls::{
        ButtonVariant, FeathersMenu, FeathersMenuButton, FeathersMenuItemCheckbox,
        FeathersMenuPopup,
    },
    display::{caption, ThemedIcon},
    font_styles::InheritableFont,
};
use bevy_operations::{menu::OperationMenuItem, operation::Operation, ui::RunOperation};
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_text::FontSize;
use bevy_ui::{px, widget::ImageNode, Checked, Display, Node, UiRect};

use crate::{
    operation_menu::operation_menu_scenes,
    operation_tooltip::menu_item_tooltip,
    operations::{ResetLayout, TogglePanel},
    overlay::InspectorPanels,
};

#[derive(Component, Clone, Default)]
pub(crate) struct PanelMenu {
    entries: Vec<PanelEntry>,
}

#[derive(Component, Clone, Default)]
pub(crate) struct PanelMenuItem(pub(crate) String);

/// A "Panel" menu listing the registered panels, with a check mark on the open ones.
///
/// Each entry runs [`TogglePanel`], and the last one runs [`ResetLayout`]. The menu button takes
/// `variant` and `font_size`, and shows a chevron after its caption when `arrow` is true.
pub fn panel_menu(variant: ButtonVariant, arrow: bool, font_size: FontSize) -> impl Scene {
    bsn! {
        @FeathersMenu
        Children [
            @FeathersMenuButton {
                @caption: bsn! { @caption("Panel") },
                @arrow: {arrow},
            }
            variant
            InheritableFont {
                font_size: {font_size},
            }
            --
            @FeathersMenuPopup
            PanelMenu
        ]
    }
}

/// A panel as a menu lists it: its key, title and icon.
pub(crate) type PanelEntry = (String, String, Option<String>);

pub(crate) fn panel_entries(panels: &InspectorPanels) -> Vec<PanelEntry> {
    panels
        .iter()
        .map(|(key, panel)| {
            (
                key.into(),
                panel.title().into(),
                panel.icon().map(String::from),
            )
        })
        .collect()
}

pub(crate) fn any_icon(entries: &[PanelEntry]) -> bool {
    entries.iter().any(|(.., icon)| icon.is_some())
}

pub(crate) fn build_panel_menu(
    panels: Res<InspectorPanels>,
    mut menus: Query<(Entity, &mut PanelMenu)>,
    mut commands: Commands,
) {
    for (menu, mut built) in &mut menus {
        if !(panels.is_changed() || built.is_added()) {
            continue;
        }
        let entries = panel_entries(&panels);
        if built.entries == entries {
            continue;
        }
        let reserve = any_icon(&entries);
        let mut items: Vec<Box<dyn Scene>> = entries
            .iter()
            .map(|(key, title, icon)| -> Box<dyn Scene> {
                Box::new(check_menu_item(
                    title.clone(),
                    menu_icon(icon.clone(), reserve),
                    PanelMenuItem(key.clone()),
                    RunOperation::new::<TogglePanel>().with_args(TogglePanel::args(key.clone())),
                ))
            })
            .collect();
        items.extend(operation_menu_scenes(alloc::vec![
            OperationMenuItem::Separator,
            OperationMenuItem::Operation {
                label: ResetLayout::LABEL.into(),
                run: RunOperation::new::<ResetLayout>(),
            },
        ]));
        built.entries = entries;
        commands
            .entity(menu)
            .despawn_related::<Children>()
            .apply_scene(bsn! { Children [ {items} ] });
    }
}

pub(crate) fn sync_panel_menu(
    panels: Res<InspectorPanels>,
    added: Query<(), Added<PanelMenuItem>>,
    items: Query<(Entity, &PanelMenuItem, Has<Checked>)>,
    mut commands: Commands,
) {
    if !panels.is_changed() && added.is_empty() {
        return;
    }
    for (item, PanelMenuItem(key), checked) in &items {
        set_checked(&mut commands, item, checked, panels.is_open(key));
    }
}

pub(crate) fn set_checked(commands: &mut Commands, item: Entity, checked: bool, want: bool) {
    match (want, checked) {
        (true, false) => {
            commands.entity(item).insert(Checked);
        }
        (false, true) => {
            commands.entity(item).remove::<Checked>();
        }
        _ => {}
    }
}

const MENU_ICON_SIZE: f32 = 16.0;

/// The slot before the title of a menu entry, showing `icon`. Without `reserve` it takes no space,
/// for menus where no entry has an icon.
pub(crate) fn menu_icon(icon: Option<String>, reserve: bool) -> impl Scene {
    let display = if reserve {
        Display::Flex
    } else {
        Display::None
    };
    let image = icon.map(|icon| {
        bsn! {
            ImageNode { image: {icon.clone()} }
            ThemedIcon
        }
    });
    bsn! {
        Node {
            display: {display},
            width: px(MENU_ICON_SIZE),
            height: px(MENU_ICON_SIZE),
            flex_shrink: 0.0,
            margin: UiRect::right(px(6)),
        }
        Pickable::IGNORE
        @{image}
    }
}

/// A menu item with a check mark, which `item` marks and `run` runs. The `icon` scene goes
/// between the check mark and the title.
pub(crate) fn check_menu_item<I, S>(
    title: String,
    icon: S,
    item: I,
    run: RunOperation,
) -> impl Scene
where
    I: Component + Clone + Unpin,
    S: Scene,
{
    bsn! {
        @FeathersMenuItemCheckbox {
            @caption: bsn_list! {
                @{icon}
                --
                @caption(title)
            }
        }
        item
        run
        @menu_item_tooltip()
    }
}
