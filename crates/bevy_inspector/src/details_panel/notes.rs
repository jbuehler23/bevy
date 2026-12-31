//! A short text in the header of a component group.

use alloc::{string::String, vec::Vec};

use bevy_ecs::{component::Component, resource::Resource, world::World};
use bevy_feathers::{theme::ThemeTextColor, tokens};
use bevy_platform::collections::HashMap;
use bevy_scene::{bsn, Scene};
use bevy_text::{LineBreak, TextLayout};
use bevy_ui::{widget::Text, Display, Node};
use bevy_ui_widgets::popover::PopoverSide;

use super::{rows::descendant_with, ComponentKey, DetailsIndex};
use crate::{
    operation_tooltip::{described_tooltip, TooltipParts},
    InspectableEntity,
};

/// What an app has to say about a component, such as that its value was changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentNote {
    /// The text in the header of the component, one word if possible.
    pub text: String,
    /// The text of its tooltip.
    pub description: String,
}

/// The notes in the headers of the component groups of one entity.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentNotes {
    /// The entity that the notes are about. They show while it is selected.
    pub entity: Option<InspectableEntity>,
    /// The note of each component that has one.
    pub notes: HashMap<ComponentKey, ComponentNote>,
}

/// The node in the header of a component group that shows its note.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct ShownNote(ComponentNote);

pub(super) fn note_node() -> impl Scene {
    bsn! {
        ShownNote
        Text("")
        ThemeTextColor(tokens::TEXT_ACCENT)
        Node {
            display: Display::None,
            flex_shrink: 0.0,
        }
        TextLayout {
            linebreak: LineBreak::NoWrap,
        }
        @described_tooltip(PopoverSide::Bottom, |node, world| {
            let note = world.get::<ShownNote>(node);
            TooltipParts {
                label: note.map(|note| note.0.text.clone()),
                description: note.map(|note| note.0.description.clone()),
                ..Default::default()
            }
        })
    }
}

/// Brings the headers in line with the [`ComponentNotes`].
pub(super) fn show_notes(world: &mut World) {
    let index = world.resource::<DetailsIndex>();
    let notes = world.get_resource::<ComponentNotes>();
    let notes = notes.filter(|notes| notes.entity.is_some() && notes.entity == index.selection);
    let changed = index.groups.iter().filter_map(|(key, group)| {
        let node = descendant_with::<ShownNote>(world, group.header?)?;
        let note = notes.and_then(|notes| notes.notes.get(key));
        let note = note.cloned().unwrap_or_default();
        (world.get::<ShownNote>(node)?.0 != note).then_some((node, note))
    });
    for (node, note) in changed.collect::<Vec<_>>() {
        if let Some(mut layout) = world.get_mut::<Node>(node) {
            layout.display = match note.text.is_empty() {
                true => Display::None,
                false => Display::Flex,
            };
        }
        let text = Text(note.text.clone());
        world.entity_mut(node).insert((text, ShownNote(note)));
    }
}
