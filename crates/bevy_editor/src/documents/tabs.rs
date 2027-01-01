use alloc::{string::String, vec::Vec};

use bevy_asset::AssetServer;
use bevy_ecs::prelude::*;
use bevy_feathers::{
    constants::{icons, size},
    containers::flex_spacer,
    controls::{ButtonVariant, FeathersIconButton, FeathersTab, FeathersTabList, TabLook},
    display::{caption, icon, SvgIcon, ThemedIcon},
    theme::{ThemeBackgroundColor, ThemeTextColor},
    tokens,
};
use bevy_input::mouse::MouseScrollPixelsPerLine;
use bevy_inspector::{
    icons::ICON_SIZE,
    operation_tooltip::{described_tooltip, TooltipParts},
};
use bevy_log::warn;
use bevy_math::Vec2;
use bevy_operations::run::OperationsCommandsExt;
use bevy_picking::{
    events::{PointerClick, PointerScroll},
    hover::Hovered,
    pointer::PointerButton,
    Pickable,
};
use bevy_scene::prelude::*;
use bevy_ui::{
    px, widget::Text, AlignItems, AlignSelf, BorderRadius, ComputedNode, Display, JustifyContent,
    Node, Overflow, ScrollIntoView, ScrollIntoViewContainer, ScrollPosition, UiRect,
};
use bevy_ui_widgets::{popover::PopoverSide, Activate, SelectedTab, ValueChange};

use super::{
    activate_document, is_document_unsaved, CloseDocument, EditorDocument, EditorDocuments,
};

/// The width that is left to the strip when the title bar is too narrow for everything in it.
const SMALLEST_STRIP: f32 = 60.0;

const TAB_HEIGHT: f32 = 26.0;
/// The width of a tab with a short name.
const TAB_WIDTH: f32 = 164.0;

/// Marker for the strip in the title bar with the tabs of the open documents.
#[derive(Component, Clone, Debug, Default)]
pub struct EditorDocumentTabs;

/// The tab of a document.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentTab(pub Entity);

/// What the strip shows now, and the tab of each document.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct ShownTabs {
    looks: Vec<ShownTab>,
    tabs: Vec<Entity>,
    selected: Option<Entity>,
}

#[derive(Clone, Debug, PartialEq)]
struct ShownTab {
    document: Entity,
    name: String,
    icon: Option<String>,
    note: String,
    is_unsaved: bool,
    /// Whether the cross is shown in place of the dot.
    is_hovered: bool,
}

/// The selected tab that was scrolled into view last, with its size and the size of the strip.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub(super) struct TabInView(Option<(Entity, Vec2, Vec2)>);

/// Marker for the name of the document in its tab.
#[derive(Component, Clone, Debug, Default)]
struct TabName;

/// Marker for the [`EditorDocument::note`] in the tab.
#[derive(Component, Clone, Debug, Default)]
struct TabNote;

/// Marker for the [`EditorDocument::icon`] in the tab.
#[derive(Component, Clone, Debug, Default)]
struct TabIcon;

/// Marker for the button in the tab that closes the document.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct CloseButton;

/// Marker for the dot in the tab of a document with unsaved changes.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct UnsavedDot;

pub(crate) fn document_tabs() -> impl Scene {
    bsn! {
        @FeathersTabList {
            @look: TabLook::Separate,
        }
        EditorDocumentTabs
        ShownTabs
        TabInView
        ScrollPosition
        Node {
            display: Display::None,
            align_self: AlignSelf::Center,
            min_width: px(SMALLEST_STRIP),
            min_height: px(0),
            flex_shrink: 100.0,
            margin: UiRect::left(px(8)),
            padding: UiRect::ZERO,
            border: UiRect::ZERO,
            column_gap: px(4),
            overflow: Overflow::scroll_x(),
        }
        ThemeBackgroundColor(tokens::PANE_HEADER_BG)
        on(scroll_strip)
        on(|change: On<ValueChange<Option<Entity>>>, tabs: Query<&DocumentTab>, mut commands: Commands| {
            if let Some(DocumentTab(document)) = change.value.and_then(|tab| tabs.get(tab).ok()) {
                let document = *document;
                commands.queue(move |world: &mut World| {
                    activate_document(world, document);
                });
            }
        })
    }
}

/// Scrolls the strip with the wheel in either direction.
pub(crate) fn scroll_strip(
    mut scroll: On<PointerScroll>,
    mut strips: Query<(&ComputedNode, &mut ScrollPosition)>,
    pixels_per_line: Res<MouseScrollPixelsPerLine>,
) {
    if let Ok((node, mut position)) = strips.get_mut(scroll.entity) {
        scroll.propagate(false);
        let hidden = (node.content_size().x - node.size().x).max(0.0) * node.inverse_scale_factor;
        let moved = scroll.to_pixels(&pixels_per_line);
        position.x = (position.x - moved.x - moved.y).clamp(0.0, hidden);
    }
}

fn document_tab(document: Entity) -> impl Scene {
    bsn! {
        @FeathersTab {
            @caption: bsn_list! {
                Node {
                    width: px(3),
                    height: px(14),
                    flex_shrink: 0.0,
                }
                ThemeBackgroundColor(tokens::TAB_STRIPE_SELECTED)
                Pickable::IGNORE
                --
                TabIcon
                Node {
                    display: Display::None,
                    width: px(ICON_SIZE),
                    height: px(ICON_SIZE),
                    flex_shrink: 0.0,
                }
                SvgIcon
                ThemedIcon
                Pickable::IGNORE
                --
                @caption("")
                TabName
                --
                @caption("")
                TabNote
                ThemeTextColor(tokens::TEXT_ACCENT)
                --
                @flex_spacer()
                Pickable::IGNORE
                --
                UnsavedDot
                Node {
                    display: Display::None,
                    width: size::ICON_BUTTON,
                    height: size::ICON_BUTTON,
                    flex_shrink: 0.0,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                }
                Pickable::IGNORE
                Children [
                    Node {
                        width: px(6),
                        height: px(6),
                        border_radius: BorderRadius::all(px(3)),
                    }
                    ThemeBackgroundColor(tokens::TEXT_MAIN)
                    Pickable::IGNORE
                ]
                --
                @FeathersIconButton {
                    @variant: ButtonVariant::Plain,
                    @caption: bsn! { @icon(icons::X) },
                }
                CloseButton
                on(move |_: On<Activate>, mut commands: Commands| {
                    commands.run_operation_with::<CloseDocument>(CloseDocument::args(document));
                })
            },
        }
        Node {
            flex_shrink: 0.0,
            height: px(TAB_HEIGHT),
            min_height: px(TAB_HEIGHT),
            min_width: px(TAB_WIDTH),
            padding: UiRect {
                left: px(8),
                right: px(4),
            },
            column_gap: px(6),
        }
        @described_tooltip(PopoverSide::Bottom, move |_, world| tooltip(world, document))
        on(move |mut click: On<PointerClick>, mut commands: Commands| {
            if click.button == PointerButton::Middle {
                click.propagate(false);
                commands.run_operation_with::<CloseDocument>(CloseDocument::args(document));
            }
        })
    }
}

fn tooltip(world: &World, document: Entity) -> TooltipParts {
    let Some(open) = world.get::<EditorDocument>(document) else {
        return TooltipParts::default();
    };
    let label = match open.location.is_empty() {
        true => &open.name,
        false => &open.location,
    };
    let unsaved = is_document_unsaved(world, document);
    TooltipParts {
        label: Some(label.clone()),
        description: unsaved.then(|| "It has unsaved changes".into()),
        reason: Some(open.note.clone()).filter(|note| !note.is_empty()),
        ..Default::default()
    }
}

/// The name of `document`, or where it is kept if another document has the same name.
pub(super) fn tab_name(world: &World, document: Entity) -> String {
    let Some(open) = world.get::<EditorDocument>(document) else {
        return String::new();
    };
    let is_ambiguous = world
        .resource::<EditorDocuments>()
        .iter()
        .filter(|other| *other != document)
        .filter_map(|other| world.get::<EditorDocument>(other))
        .any(|other| other.name == open.name);
    match is_ambiguous && !open.location.is_empty() {
        true => open.location.clone(),
        false => open.name.clone(),
    }
}

/// Makes the tabs of each strip match the open documents.
pub(super) fn sync_tabs(
    world: &World,
    documents: Res<EditorDocuments>,
    strips: Query<(Entity, &ShownTabs)>,
    tabs: Query<(&DocumentTab, &Hovered)>,
    mut commands: Commands,
) {
    let looks = documents
        .iter()
        .filter_map(|document| {
            let open = world.get::<EditorDocument>(document);
            let open = open.filter(|open| open.has_tab())?;
            Some(ShownTab {
                document,
                name: tab_name(world, document),
                icon: open.icon.clone(),
                note: open.note.clone(),
                is_unsaved: is_document_unsaved(world, document),
                is_hovered: tabs
                    .iter()
                    .any(|(tab, hovered)| tab.0 == document && hovered.0),
            })
        })
        .collect::<Vec<_>>();
    for (strip, shown) in &strips {
        if shown.looks != looks || shown.selected != documents.active() {
            let (looks, selected) = (looks.clone(), documents.active());
            commands.queue(move |world: &mut World| show_tabs(world, strip, looks, selected));
        }
    }
}

/// Scrolls each strip to its selected tab when another is selected or the space for it changes.
pub(super) fn show_selected_tab(
    mut strips: Query<(&SelectedTab, &ComputedNode, &mut TabInView)>,
    tabs: Query<&ComputedNode>,
    mut commands: Commands,
) {
    for (selected, strip, mut in_view) in &mut strips {
        let shown = selected.0.and_then(|tab| {
            let size = tabs.get(tab).ok()?.size();
            (size != Vec2::ZERO).then_some((tab, size, strip.size()))
        });
        if in_view.set_if_neq(TabInView(shown))
            && let Some((entity, ..)) = shown
        {
            commands.trigger(ScrollIntoView {
                entity,
                container: ScrollIntoViewContainer::Nearest,
            });
        }
    }
}

fn show_tabs(world: &mut World, strip: Entity, looks: Vec<ShownTab>, selected: Option<Entity>) {
    let Some(shown) = world.get::<ShownTabs>(strip) else {
        return;
    };
    let mut old = shown.tabs.clone();
    let mut tabs = Vec::new();
    for look in &looks {
        let is_tab_of =
            |tab: &Entity| world.get::<DocumentTab>(*tab) == Some(&DocumentTab(look.document));
        let tab = match old.iter().position(is_tab_of) {
            Some(index) => old.remove(index),
            None => match world.spawn_scene(document_tab(look.document)) {
                Ok(mut tab) => tab.insert(DocumentTab(look.document)).id(),
                Err(error) => {
                    warn!("The tab of {} cannot be shown: {error}", look.name);
                    return;
                }
            },
        };
        show_look(world, tab, look);
        tabs.push(tab);
    }
    for tab in old {
        if let Ok(tab) = world.get_entity_mut(tab) {
            tab.despawn();
        }
    }
    let selected_tab = looks
        .iter()
        .position(|look| Some(look.document) == selected)
        .map(|index| tabs[index]);
    let mut strip = world.entity_mut(strip);
    if let Some(mut node) = strip.get_mut::<Node>() {
        node.display = match tabs.is_empty() {
            true => Display::None,
            false => Display::Flex,
        };
    }
    strip
        .insert((
            SelectedTab(selected_tab),
            ShownTabs {
                looks,
                tabs: tabs.clone(),
                selected,
            },
        ))
        .replace_children(&tabs);
}

fn show_look(world: &mut World, tab: Entity, look: &ShownTab) {
    let mut parts = Vec::from([tab]);
    let mut index = 0;
    while let Some(part) = parts.get(index) {
        parts.extend(world.get::<Children>(*part).into_iter().flatten());
        index += 1;
    }
    for part in parts {
        let mut part = world.entity_mut(part);
        let (text, is_shown) = if part.contains::<TabName>() {
            (Some(&look.name), true)
        } else if part.contains::<TabNote>() {
            (Some(&look.note), !look.note.is_empty())
        } else if part.contains::<UnsavedDot>() {
            (None, look.is_unsaved && !look.is_hovered)
        } else if part.contains::<CloseButton>() {
            (None, !look.is_unsaved || look.is_hovered)
        } else if part.contains::<TabIcon>() {
            if let Some(icon) = &look.icon {
                let svg = part.resource::<AssetServer>().load(icon.clone());
                part.insert(SvgIcon { svg });
            }
            (None, look.icon.is_some())
        } else {
            continue;
        };
        if let Some(text) = text
            && let Some(mut shown) = part.get_mut::<Text>()
        {
            shown.0.clone_from(text);
        }
        if let Some(mut node) = part.get_mut::<Node>() {
            node.display = match is_shown {
                true => Display::Flex,
                false => Display::None,
            };
        }
    }
}
