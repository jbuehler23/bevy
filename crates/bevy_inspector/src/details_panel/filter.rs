//! The filter box of the details panel, which hides the component cards whose names do not match.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{Propagate, PropagateOver};
use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    entity::Entity,
    event::EntityEvent,
    hierarchy::Children,
    observer::On,
    query::With,
    reflect::ReflectResource,
    resource::Resource,
    system::{Query, Res, ResMut},
    template::template,
    world::World,
};
use bevy_feathers::{
    constants::{fonts, size},
    controls::{FeathersTextInput, FeathersTextInputContainer},
    display::icon,
    theme::{SurfaceLevel, ThemeContext, ThemeTextColor},
    tokens,
};
use bevy_fuzzy::FuzzyPattern;
use bevy_platform::collections::HashMap;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, on, Scene};
use bevy_text::{
    EditableText, FontSize, FontSourceTemplate, FontWeight, Placeholder, TextEdit, TextEditChange,
    TextFont,
};
use bevy_ui::{px, widget::Text, Display, Node, UiRect};

use super::{
    rows::{descendant_with, set_text},
    sync::InspectorDetailsName,
    ComponentDetails, ComponentKey, DetailsIndex,
};
use crate::entity_tree::{write_label, InspectorRowLabel, FILTER_ICON};

/// The query filtering the details panel to the cards whose component name fuzzy matches it (see
/// [`FuzzyPattern`]), or whose type path holds its words. Blank shows every card.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq, Reflect)]
#[reflect(Resource, Debug, Default, Clone, PartialEq)]
pub struct DetailsFilter(pub String);

#[derive(Resource, Debug, Default)]
pub(crate) struct AppliedDetailsFilter(String);

#[derive(Component, Debug, Default, Clone, Copy)]
pub(crate) struct DetailsFilterInput;

#[derive(Component, Debug, Default, Clone, Copy)]
pub(super) struct DetailsFilterStatus;

const SECTION_PREFIX: char = '#';

const PATH_MATCH_SCORE: f32 = 0.75;

pub(super) fn details_filter_box() -> impl Scene {
    bsn! {
        @FeathersTextInputContainer
        Node {
            flex_grow: 0.0,
            flex_shrink: 0.0,
            padding: UiRect {
                left: px(8.0),
            },
            margin: UiRect {
                top: px(6),
                left: px(6),
                right: px(6),
            },
        }
        Propagate::<ThemeContext>(ThemeContext(SurfaceLevel::Base))
        Children [
            @icon(FILTER_ICON)
            --
            DetailsFilterInput
            @FeathersTextInput
            TextFont {
                font_size: size::SMALL_FONT,
            }
            template(|_| Ok(Placeholder::new("Filter components...")))
            on(details_filter_changed)
        ]
    }
}

pub(super) fn details_filter_status() -> impl Scene {
    bsn! {
        DetailsFilterStatus
        Text(String::new())
        TextFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: FontSize::Px(13.0),
            weight: FontWeight::NORMAL,
        }
        PropagateOver<TextFont>
        ThemeTextColor(tokens::LISTROW_TEXT_DISABLED)
        Node {
            display: Display::None,
            padding: UiRect::axes(px(8), px(0)),
        }
    }
}

pub(super) fn details_filter_changed(
    change: On<TextEditChange>,
    inputs: Query<&EditableText, With<DetailsFilterInput>>,
    mut filter: ResMut<DetailsFilter>,
) {
    let Ok(input) = inputs.get(change.event_target()) else {
        return;
    };
    let query = input.value();
    if filter.0 != query {
        filter.0 = query.to_string();
    }
}

pub(crate) fn sync_details_filter_input(
    filter: Res<DetailsFilter>,
    mut inputs: Query<(Ref<DetailsFilterInput>, &mut EditableText)>,
) {
    for (marker, mut input) in &mut inputs {
        if !(filter.is_changed() || marker.is_added()) || input.value() == filter.0 {
            continue;
        }
        if filter.0.is_empty() {
            input.clear();
        } else {
            input.queue_edit(TextEdit::SelectAll);
            input.queue_edit(TextEdit::Insert(filter.0.as_str().into()));
        }
    }
}

pub(super) fn filter_changed(world: &World) -> bool {
    let (Some(filter), Some(applied)) = (
        world.get_resource::<DetailsFilter>(),
        world.get_resource::<AppliedDetailsFilter>(),
    ) else {
        return false;
    };
    filter.0.trim() != applied.0
}

struct CardMatch {
    shown: bool,
    label: InspectorRowLabel,
}

fn match_card(pattern: &FuzzyPattern, key: &ComponentKey, name: &str) -> CardMatch {
    let label = |matched| InspectorRowLabel {
        text: name.to_string(),
        matched,
    };
    if pattern.is_empty() {
        return CardMatch {
            shown: true,
            label: label(Vec::new()),
        };
    }
    if let Some(matched) = pattern.match_str(name) {
        return CardMatch {
            shown: true,
            label: label(matched.indices),
        };
    }
    let section = key.0.starts_with(SECTION_PREFIX);
    CardMatch {
        shown: !section
            && pattern
                .score(&key.0)
                .is_some_and(|score| score >= PATH_MATCH_SCORE),
        label: label(Vec::new()),
    }
}

pub(super) fn apply_details_filter(world: &mut World, components: &[ComponentDetails]) {
    let query = world
        .get_resource::<DetailsFilter>()
        .map(|filter| filter.0.trim().to_string())
        .unwrap_or_default();
    if let Some(mut applied) = world.get_resource_mut::<AppliedDetailsFilter>()
        && applied.0 != query
    {
        applied.0 = query.clone();
    }
    let pattern = FuzzyPattern::new(&query);

    let names: HashMap<&ComponentKey, &str> = components
        .iter()
        .map(|component| (&component.key, component.name.as_str()))
        .collect();
    let groups: Vec<(ComponentKey, Entity)> = world
        .resource::<DetailsIndex>()
        .groups
        .iter()
        .map(|(key, group)| (key.clone(), group.entity))
        .collect();

    let (mut total, mut shown) = (0, 0);
    let mut any_shown = false;
    for (key, group) in groups {
        let Some(name) = names.get(&key) else {
            continue;
        };
        let card = match_card(&pattern, &key, name);
        if !key.0.starts_with(SECTION_PREFIX) {
            total += 1;
            shown += usize::from(card.shown);
        }
        any_shown |= card.shown;
        show_card(world, group, card);
    }

    let status = if pattern.is_empty() || total == 0 && !any_shown {
        None
    } else if !any_shown {
        Some("No component matches".to_string())
    } else {
        Some(format!("{shown} of {total} components"))
    };
    show_status(world, status);
}

fn show_card(world: &mut World, group: Entity, card: CardMatch) {
    let display = match card.shown {
        true => Display::Flex,
        false => Display::None,
    };
    if world
        .get::<Node>(group)
        .is_some_and(|node| node.display != display)
        && let Some(mut node) = world.get_mut::<Node>(group)
    {
        node.display = display;
    }
    let Some(title) = descendant_with::<InspectorDetailsName>(world, group) else {
        return;
    };
    let current = world.get::<InspectorRowLabel>(title);
    let unchanged = match current {
        Some(current) => *current == card.label,
        None => card.label.matched.is_empty(),
    };
    if !unchanged {
        write_label(world, title, card.label);
    }
}

fn show_status(world: &mut World, status: Option<String>) {
    let lines: Vec<Entity> = world
        .query_filtered::<Entity, With<DetailsFilterStatus>>()
        .iter(world)
        .collect();
    let display = match status {
        Some(_) => Display::Flex,
        None => Display::None,
    };
    for line in lines {
        if let Some(text) = &status {
            set_text(world, Some(line), text.clone());
        }
        if world
            .get::<Node>(line)
            .is_some_and(|node| node.display != display)
            && let Some(mut node) = world.get_mut::<Node>(line)
        {
            node.display = display;
        }
    }
}
