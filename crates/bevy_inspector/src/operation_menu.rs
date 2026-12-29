//! Menus whose items run operations, drawn with `bevy_feathers`.
//!
//! [`operation_menu_scenes`] builds the items of a menu from [`OperationMenuItem`]s, for the editor's
//! menu bar and for context menus. An item shows the chord bound to its operation in the
//! [`OperationKeymap`] at its trailing edge. [`InspectorPlugin`](crate::InspectorPlugin) opens the
//! menu of a [`ShowOperationContextMenu`] at the point it asks for.

use alloc::{borrow::Cow, boxed::Box, string::ToString, vec::Vec};

use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    hierarchy::{ChildOf, Children},
    observer::On,
    system::{Commands, Query, Res},
};
use bevy_feathers::{
    controls::{context_menu, FeathersMenuDivider, FeathersMenuItem, FeathersSubmenuItem},
    display::caption,
    theme::ThemeTextColor,
    tokens,
};
use bevy_operations::{
    args::OperationArgs,
    keys::OperationKeymap,
    menu::{OperationMenuItem, ShowOperationContextMenu},
};
use bevy_scene::prelude::*;
use bevy_ui::{px, widget::Text, Display, Node, UiLayer, UiRect, Val};

use crate::{entity_tree::InspectorUi, operation_tooltip::menu_item_tooltip};

/// Marker for a menu item built from an [`OperationMenuItem::Operation`].
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct OperationMenuItemNode;

/// Shows the chord bound to an operation with its arguments in the [`OperationKeymap`], in the `Text`
/// it is on. The text is hidden while nothing is bound, and follows changes to the keymap.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct OperationShortcut {
    /// The id of the operation.
    pub id: Cow<'static, str>,
    /// The arguments it runs with.
    pub args: OperationArgs,
}

impl OperationShortcut {
    /// The shortcut of the operation registered under `id`, run with `args`.
    pub fn new(id: impl Into<Cow<'static, str>>, args: OperationArgs) -> Self {
        Self {
            id: id.into(),
            args,
        }
    }
}

/// A dimmed text at the trailing edge of a row that shows the chord of `shortcut`.
pub fn shortcut_label(shortcut: OperationShortcut) -> impl Scene {
    bsn! {
        Text("")
        ThemeTextColor(tokens::TEXT_DIM)
        Node {
            margin: UiRect::left(Val::Auto),
            padding: UiRect::left(px(24)),
            flex_shrink: 0.0,
            display: Display::None,
        }
        shortcut
    }
}

pub(crate) fn sync_operation_shortcuts(
    keymap: Res<OperationKeymap>,
    mut labels: Query<(Ref<OperationShortcut>, &mut Text, &mut Node)>,
) {
    let refresh = keymap.is_changed();
    for (shortcut, mut text, mut node) in &mut labels {
        if !(refresh || shortcut.is_added()) {
            continue;
        }
        let chord = keymap
            .chord_for(&shortcut.id, &shortcut.args)
            .map(|chord| chord.to_string())
            .unwrap_or_default();
        let display = if chord.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if text.0 != chord {
            text.0 = chord;
        }
        if node.display != display {
            node.display = display;
        }
    }
}

/// The scenes of the items of a menu built from `items`, in order.
///
/// An item that runs an operation shows the chord bound to it at its trailing edge, see
/// [`OperationShortcut`]. Its tooltip is the [`menu_item_tooltip`].
pub fn operation_menu_scenes(items: Vec<OperationMenuItem>) -> Vec<Box<dyn Scene>> {
    items.into_iter().map(operation_menu_scene).collect()
}

fn operation_menu_scene(item: OperationMenuItem) -> Box<dyn Scene> {
    match item {
        OperationMenuItem::Operation { label, run } => {
            let shortcut = OperationShortcut::new(run.id.clone(), run.args.clone());
            Box::new(bsn! {
                @FeathersMenuItem {
                    @caption: bsn_list! { @caption(label) },
                }
                OperationMenuItemNode
                run
                @menu_item_tooltip()
                Children [
                    @shortcut_label(shortcut)
                ]
            })
        }
        OperationMenuItem::Separator => Box::new(bsn! { @FeathersMenuDivider }),
        OperationMenuItem::Submenu { title, items } => {
            let items = operation_menu_scenes(items);
            Box::new(bsn! {
                @FeathersSubmenuItem {
                    @caption: bsn_list! { @caption(title) },
                    @items: bsn_list! { {items} },
                }
            })
        }
    }
}

pub(crate) fn show_operation_context_menu(
    show: On<ShowOperationContextMenu>,
    parents: Query<&ChildOf>,
    layers: Query<&UiLayer>,
    mut commands: Commands,
) {
    let menu = context_menu(&show.request, operation_menu_scenes(show.items.clone()));
    let root = parents.root_ancestor(show.request.entity);
    let layer = layers.get(root).copied().unwrap_or_default();
    commands.spawn_scene(bsn! {
        @{menu}
        InspectorUi
        layer
    });
}
