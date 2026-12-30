use alloc::{string::String, vec::Vec};

use bevy_ecs::prelude::*;
use bevy_feathers::{
    constants::{icons, size},
    controls::{ButtonVariant, FeathersTab, FeathersTabList, FeathersToolButton},
    display::{caption, icon},
    font_styles::InheritableFont,
    theme::{ThemeBackgroundColor, ThemeTextColor},
    tokens,
};
use bevy_input::mouse::MouseScrollPixelsPerLine;
use bevy_inspector::operation_tooltip::{described_tooltip, TooltipParts};
use bevy_log::warn;
use bevy_math::Vec2;
use bevy_operations::run::OperationsCommandsExt;
use bevy_picking::{
    events::{PointerClick, PointerScroll},
    pointer::PointerButton,
    Pickable,
};
use bevy_scene::prelude::*;
use bevy_ui::{
    px, widget::Text, AlignItems, AlignSelf, BorderRadius, ComputedNode, Display, FlexDirection,
    Node, Overflow, ScrollIntoView, ScrollIntoViewContainer, ScrollPosition, UiRect,
};
use bevy_ui_widgets::{popover::PopoverSide, Activate, SelectedTab, ValueChange};

use super::{
    activate_document, is_document_unsaved, CloseDocument, EditorDocument, EditorDocuments,
};

/// The width that is left to the strip when the title bar is too narrow for everything in it.
const SMALLEST_STRIP: f32 = 130.0;

/// Marker for the strip in the title bar with the tabs of the open documents.
#[derive(Component, Clone, Debug, Default)]
pub struct EditorDocumentTabs;

/// The tab of a document.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentTab(pub Entity);

/// What the strip shows now, and the tab of each document.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct ShownTabs {
    looks: Vec<TabLook>,
    tabs: Vec<Entity>,
    selected: Option<Entity>,
}

#[derive(Clone, Debug, PartialEq)]
struct TabLook {
    document: Entity,
    name: String,
    note: String,
    is_unsaved: bool,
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

/// Marker for the dot in the tab of a document with unsaved changes.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct UnsavedDot;

pub(crate) fn document_tabs() -> impl Scene {
    bsn! {
        @FeathersTabList
        EditorDocumentTabs
        ShownTabs
        TabInView
        ScrollPosition
        Node {
            display: Display::None,
            align_self: AlignSelf::End,
            min_width: px(SMALLEST_STRIP),
            min_height: px(0),
            flex_shrink: 1.0,
            margin: UiRect::left(px(8)),
            padding: UiRect::horizontal(px(8)),
            border: UiRect::ZERO,
            overflow: Overflow::scroll_x(),
        }
        ThemeBackgroundColor(tokens::PANE_HEADER_BG)
        on(scroll_tabs)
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
fn scroll_tabs(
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
                @caption("")
                TabName
                --
                @caption("")
                TabNote
                ThemeTextColor(tokens::TEXT_ACCENT)
                --
                UnsavedDot
                Node {
                    display: Display::None,
                    width: px(6),
                    height: px(6),
                    flex_shrink: 0.0,
                    border_radius: BorderRadius::all(px(3)),
                }
                ThemeBackgroundColor(tokens::TEXT_MAIN)
                Pickable::IGNORE
                --
                @FeathersToolButton {
                    @variant: ButtonVariant::Plain,
                    @caption: bsn! { @icon(icons::X) },
                }
                Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    flex_grow: 0.0,
                    flex_shrink: 0.0,
                    height: px(18),
                    min_width: px(18),
                    padding: UiRect::ZERO,
                }
                on(move |_: On<Activate>, mut commands: Commands| {
                    commands.run_operation_with::<CloseDocument>(CloseDocument::args(document));
                })
            },
        }
        Node {
            flex_shrink: 0.0,
            padding: UiRect {
                left: px(10),
                right: px(4),
            },
        }
        InheritableFont {
            font_size: size::COMPACT_FONT,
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
    mut commands: Commands,
) {
    let looks = documents
        .iter()
        .filter_map(|document| {
            Some(TabLook {
                document,
                name: tab_name(world, document),
                note: world.get::<EditorDocument>(document)?.note.clone(),
                is_unsaved: is_document_unsaved(world, document),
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

fn show_tabs(world: &mut World, strip: Entity, looks: Vec<TabLook>, selected: Option<Entity>) {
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

fn show_look(world: &mut World, tab: Entity, look: &TabLook) {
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
            (None, look.is_unsaved)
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
